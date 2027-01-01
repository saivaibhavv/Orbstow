// Reads files from Telegram with the user's own bot, over MTProto: the plain bot interface stops at 20 MB.
import { connect } from "cloudflare:sockets";
import { IntermediatePacketCodec, Long, type ITelegramConnection, type tl } from "@mtcute/core";
import { BaseTelegramClient } from "@mtcute/core/client.js";
import { MemoryStorage } from "@mtcute/core";
import { BaseCryptoProvider } from "@mtcute/core/utils.js";
import { createCtr256, ctr256, deflateMaxSize, freeCtr256, gunzip, ige256Decrypt, ige256Encrypt, inflate, initSync, sha1, sha256 } from "@mtcute/wasm";

import type { Part } from "./types";
import wasm from "@mtcute/wasm/mtcute-simd.wasm";

/** What one request to Telegram returns at most. Offsets must be multiples of it. */
export const BLOCK = 512 * 1024;
// Telegram gives a bot about 5 MiB/s; more connections or requests do not change that.
const CONNECTIONS = 2;
const AHEAD = 8;
const IDLE_MS = 20_000;
/** Cloudflare cuts a connection that gets too much in one piece. 64 KiB worked, 256 KiB did not. */
const WRITE = 32 * 1024;
/** Blocks kept in memory: players ask for many small pieces that lie next to each other. */
const KEEP = 32;

export interface BotAccess {
  apiId: number;
  apiHash: string;
  token: string;
  username: string;
}

const bytes = (b: BufferSource | ArrayBuffer) => new Uint8Array(b as ArrayBuffer);

class Crypto extends BaseCryptoProvider {
  initialize() {
    initSync(wasm);
  }
  sha1 = sha1;
  sha256 = sha256;
  gzip = deflateMaxSize;
  gunzip = gunzip;
  inflate = inflate;
  createAesCtr(key: Uint8Array, iv: Uint8Array) {
    const ctx = createCtr256(key, iv);
    return { process: (data: Uint8Array) => ctr256(ctx, data), close: () => freeCtr256(ctx) };
  }
  createAesIge(key: Uint8Array, iv: Uint8Array) {
    return { encrypt: (d: Uint8Array) => ige256Encrypt(d, key, iv), decrypt: (d: Uint8Array) => ige256Decrypt(d, key, iv) };
  }
  async pbkdf2(password: Uint8Array, salt: Uint8Array, iterations: number, keylen = 64, algo = "sha512") {
    const key = await crypto.subtle.importKey("raw", password, "PBKDF2", false, ["deriveBits"]);
    const hash = { sha1: "SHA-1", sha256: "SHA-256", sha512: "SHA-512" }[algo]!;
    return bytes(await crypto.subtle.deriveBits({ name: "PBKDF2", salt, iterations, hash }, key, keylen * 8));
  }
  async hmacSha256(data: Uint8Array, key: Uint8Array) {
    const k = await crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
    return bytes(await crypto.subtle.sign("HMAC", k, data));
  }
  randomFill(buf: Uint8Array) {
    for (let i = 0; i < buf.length; i += 65536) crypto.getRandomValues(buf.subarray(i, i + 65536));
  }
}

/** A TCP connection in the shape mtcute wants. */
class Connection implements ITelegramConnection {
  readonly localAddress = null;
  #reader;
  #writer;
  #rest: Uint8Array = new Uint8Array(0);
  constructor(
    private socket: Socket,
    readonly remoteAddress: string,
  ) {
    this.#reader = socket.readable.getReader();
    this.#writer = socket.writable.getWriter();
    socket.closed.catch(() => {});
  }
  async read(into: Uint8Array) {
    if (!this.#rest.length) {
      const { value, done } = await this.#reader.read();
      if (done) return 0;
      this.#rest = value;
    }
    const n = Math.min(into.length, this.#rest.length);
    into.set(this.#rest.subarray(0, n));
    this.#rest = this.#rest.subarray(n);
    return n;
  }
  async write(data: Uint8Array) {
    // All at once and as copies: the next message must not get in between, and mtcute uses its buffer again.
    const all = Array.from({ length: Math.ceil(data.length / WRITE) }, (_, i) => this.#writer.write(data.slice(i * WRITE, (i + 1) * WRITE)));
    await Promise.all(all);
  }
  close() {
    this.socket.close().catch(() => {});
  }
}

/** Keeps the keys that were agreed with Telegram, so a new start takes one round trip instead of ten. */
function storage(kv: SyncKvStorage) {
  const mem = new MemoryStorage();
  const wipe = (prefix: string) => [...kv.list({ prefix })].forEach(([k]) => kv.delete(k));
  return {
    driver: mem.driver,
    peers: mem.peers,
    refMessages: mem.refMessages,
    kv: {
      get: (k: string) => kv.get<Uint8Array>(`kv:${k}`) ?? null,
      set: (k: string, v: Uint8Array) => kv.put(`kv:${k}`, v),
      delete: (k: string) => void kv.delete(`kv:${k}`),
      deleteAll: () => wipe("kv:"),
    },
    authKeys: {
      get: (dc: number) => kv.get<Uint8Array>(`key:${dc}`) ?? null,
      set: (dc: number, key: Uint8Array | null) => void (key ? kv.put(`key:${dc}`, key) : kv.delete(`key:${dc}`)),
      getTemp: () => null,
      setTemp: () => {},
      deleteByDc: (dc: number) => void kv.delete(`key:${dc}`),
      deleteAll: () => wipe("key:"),
    },
  };
}

interface Located {
  dc: number;
  size: number;
  location: tl.RawInputDocumentFileLocation;
}

export class NotThere extends Error {}
/** Telegram wants a pause. */
export class Slower extends Error {
  constructor(readonly seconds: number) {
    super(`Telegram asks to wait ${seconds} seconds`);
  }
}

/** A file on its way to Telegram. */
export interface Sending {
  id: string;
  size: number;
}
const BIG_FILE = 10 * 1024 * 1024;

const isError = (e: unknown, name: string) => e instanceof Error && (e as { text?: string }).text?.startsWith(name);

const slower = (e: unknown) => {
  const wait = e instanceof Error && (e as { text?: string }).text?.match(/^FLOOD(?:_PREMIUM)?_WAIT_(\d+|%d)/);
  return wait ? new Slower(Number(wait[1]) || Number((e as { seconds?: number }).seconds) || 5) : e;
};

export class Telegram {
  #client: Promise<BaseTelegramClient> | null = null;
  #files = new Map<string, Promise<Located>>();
  #blocks = new Map<string, Promise<Uint8Array>>();
  #busy = 0;
  #closing: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private kv: SyncKvStorage,
    private access: BotAccess,
  ) {}

  #open(): Promise<BaseTelegramClient> {
    this.#client ??= this.#connect().catch((e) => {
      this.#client = null;
      throw e;
    });
    return this.#client;
  }

  async #connect() {
    const { apiId, apiHash, token } = this.access;
    const client = new BaseTelegramClient({
      apiId,
      apiHash,
      storage: storage(this.kv),
      crypto: new Crypto(),
      platform: {
        log: () => {},
        beforeExit: () => () => {},
        getDeviceModel: () => "Orbstow sharing",
        getDefaultLogLevel: () => 0,
        onNetworkChanged: () => () => {},
        isOnline: () => true,
      },
      transport: {
        connect: async (dc) => {
          const socket = connect({ hostname: dc.ipAddress, port: dc.port });
          await socket.opened;
          return new Connection(socket, dc.ipAddress);
        },
        packetCodec: () => new IntermediatePacketCodec(),
      },
      updates: false,
      disableUpdates: true,
      network: { connectionCount: (kind) => (kind === "main" ? 1 : CONNECTIONS) },
    });
    await client.connect();
    // A session belongs to one bot. Another token needs a new one.
    if (this.kv.get("bot") !== token) {
      const auth = await client.call({ _: "auth.importBotAuthorization", flags: 0, apiId, apiHash, botAuthToken: token });
      await client.notifyLoggedIn(auth);
      // The keys to channels were those of the other bot.
      for (const [k] of [...this.kv.list({ prefix: "peer:" })]) this.kv.delete(k);
      this.kv.put("bot", token);
    }
    return client;
  }

  /** Telegram is left alone while nobody reads. An open connection would keep the object, and its cost, alive. */
  async #use<T>(f: (c: BaseTelegramClient) => Promise<T>): Promise<T> {
    if (this.#closing) clearTimeout(this.#closing);
    this.#busy++;
    try {
      return await f(await this.#open());
    } finally {
      if (--this.#busy === 0) this.#closing = setTimeout(() => void this.close(), IDLE_MS);
    }
  }

  async close() {
    const c = this.#client;
    this.#client = null;
    this.#blocks.clear();
    await (await c?.catch(() => null))?.destroy().catch(() => {});
  }

  /** Does something in a channel. Telegram may refuse a key that was kept for long, so it is asked for once more. */
  async #in<T>(client: BaseTelegramClient, id: string, f: (c: tl.RawInputChannel) => Promise<T>): Promise<T> {
    const kept = this.kv.get<string>(`peer:${id}`) !== undefined;
    try {
      return await f(await this.#channel(client, id));
    } catch (e) {
      if (!kept || !(isError(e, "CHANNEL_INVALID") || isError(e, "PEER_ID_INVALID"))) throw e;
      this.kv.delete(`peer:${id}`);
      return f(await this.#channel(client, id));
    }
  }

  /** Each account has its own key to a channel. A bot may ask for its key by number. */
  async #channel(client: BaseTelegramClient, id: string): Promise<tl.RawInputChannel> {
    const name = `peer:${id}`;
    const channelId = Number(id);
    let hash = this.kv.get<string>(name);
    if (!hash) {
      const r = await client.call({ _: "channels.getChannels", id: [{ _: "inputChannel", channelId, accessHash: Long.ZERO }] });
      const c = r.chats.find((c) => c._ === "channel" && c.id === channelId);
      if (c?._ !== "channel" || !c.accessHash) throw new NotThere("The channel with the shared files is gone");
      hash = c.accessHash.toString();
      this.kv.put(name, hash);
    }
    return { _: "inputChannel", channelId, accessHash: Long.fromString(hash) };
  }

  #locate(client: BaseTelegramClient, part: Part): Promise<Located> {
    const key = `${part.c}:${part.m}`;
    let found = this.#files.get(key);
    if (!found) {
      found = (async () => {
        const r = await this.#in(client, part.c, (channel) => client.call({ _: "channels.getMessages", channel, id: [{ _: "inputMessageID", id: part.m }] }));
        const m = "messages" in r ? r.messages[0] : undefined;
        const d = m?._ === "message" && m.media?._ === "messageMediaDocument" ? m.media.document : undefined;
        if (d?._ !== "document") throw new NotThere("This file is no longer on Telegram");
        return {
          dc: d.dcId,
          size: d.size,
          location: { _: "inputDocumentFileLocation", id: d.id, accessHash: d.accessHash, fileReference: d.fileReference, thumbSize: "" },
        } as Located;
      })();
      this.#files.set(key, found);
      found.catch(() => this.#files.delete(key));
    }
    return found;
  }

  #block(part: Part, offset: number): Promise<Uint8Array> {
    const key = `${part.c}:${part.m}:${offset}`;
    const data = this.#blocks.get(key) ?? this.#fetch(part, offset);
    // Used last, dropped last.
    this.#blocks.delete(key);
    this.#blocks.set(key, data);
    if (this.#blocks.size > KEEP) this.#blocks.delete(this.#blocks.keys().next().value!);
    data.catch(() => this.#blocks.delete(key));
    return data;
  }

  #fetch(part: Part, offset: number): Promise<Uint8Array> {
    return this.#use(async (client) => {
      for (let attempt = 0; ; attempt++) {
        const file = await this.#locate(client, part);
        try {
          const r = await client.call(
            { _: "upload.getFile", location: file.location, offset, limit: BLOCK },
            { dcId: file.dc, kind: "download", timeout: 30_000, maxRetryCount: 3 },
          );
          if (r._ !== "upload.file") throw new Error("Telegram sent this file elsewhere");
          return r.bytes;
        } catch (e) {
          // The permission to read a file ends after some hours. Looking the message up renews it.
          if (attempt > 0 || !isError(e, "FILE_REFERENCE")) throw e;
          this.#files.delete(`${part.c}:${part.m}`);
        }
      }
    });
  }

  /** Signs in and looks a file up. Fails when the bot, its channel or the message is gone. */
  check(part?: Part): Promise<number> {
    return this.#use(async (c) => (part ? (await this.#locate(c, part)).size : 0));
  }

  /** Sends blocks that lie next to each other. `at` is where they begin in the file. */
  async save(f: Sending, at: number, data: Uint8Array): Promise<void> {
    const [count, fileId] = [Math.ceil(f.size / BLOCK), Long.fromString(f.id)];
    await this.#use(async (client) => {
      const send = async (n: number) => {
        const bytes = data.subarray(n * BLOCK - at, (n + 1) * BLOCK - at);
        const part = { fileId, filePart: n, bytes };
        const ok = await client.call(f.size > BIG_FILE ? { _: "upload.saveBigFilePart", ...part, fileTotalParts: count } : { _: "upload.saveFilePart", ...part }, { kind: "upload", timeout: 60_000, maxRetryCount: 3 });
        if (!ok) throw new Error("Telegram did not store a part of the file");
      };
      const all = Array.from({ length: Math.ceil(data.length / BLOCK) }, (_, i) => send(at / BLOCK + i));
      const bad = (await Promise.allSettled(all)).find((r) => r.status === "rejected");
      if (bad) throw slower(bad.reason);
    });
  }

  /** Posts a file whose blocks are all there. Returns the number of the message. */
  post(chat: string, f: Sending, name: string, type: string, caption: string): Promise<number> {
    return this.#use(async (client) => {
      const parts = Math.ceil(f.size / BLOCK);
      const id = Long.fromString(f.id);
      const r = await this.#in(client, chat, (channel) =>
        client.call({
          _: "messages.sendMedia",
          silent: true,
          peer: { ...channel, _: "inputPeerChannel" },
          media: {
            _: "inputMediaUploadedDocument",
            forceFile: true,
            file: f.size > BIG_FILE ? { _: "inputFileBig", id, parts, name } : { _: "inputFile", id, parts, name, md5Checksum: "" },
            mimeType: type,
            attributes: [{ _: "documentAttributeFilename", fileName: name }],
          },
          message: caption,
          // The same number for the same file, so it is never posted twice.
          randomId: id,
        }),
      ).catch((e) => {
        throw slower(e);
      });
      const sent = "updates" in r ? r.updates.find((u) => u._ === "updateNewChannelMessage") : undefined;
      const m = sent?._ === "updateNewChannelMessage" && sent.message._ === "message" ? sent.message : undefined;
      const d = m?.media?._ === "messageMediaDocument" ? m.media.document : undefined;
      if (!m || d?._ !== "document") throw new Error("Telegram did not confirm the file");
      if (d.size !== f.size) {
        await this.#delete(client, chat, [m.id]);
        throw new Error("Telegram stored an incomplete file");
      }
      return m.id;
    });
  }

  async #delete(client: BaseTelegramClient, chat: string, ids: number[]) {
    await this.#in(client, chat, (channel) => client.call({ _: "channels.deleteMessages", channel, id: ids }));
  }

  /** Only messages of this bot can be deleted. */
  delete(chat: string, ids: number[]): Promise<void> {
    return this.#use((client) => this.#delete(client, chat, ids));
  }

  /** Streams bytes `[start, end)` of a file in parts. Stops asking when the reader goes away. */
  read(parts: Part[], start: number, end: number): ReadableStream<Uint8Array> {
    const todo = blocks(parts, start, end);
    const waiting: { from: number; to: number; data: Promise<Uint8Array> }[] = [];
    // Starts small: a player often reads a little and then jumps.
    let window = 2;
    let gone = false;
    const fill = () => {
      while (!gone && waiting.length < window) {
        const next = todo.next().value;
        if (!next) return;
        const data = this.#block(next.part, next.at);
        data.catch(() => {});
        waiting.push({ ...next, data });
      }
    };
    return new ReadableStream<Uint8Array>(
      {
        pull: async (c) => {
          fill();
          const first = waiting.shift();
          if (!first) return c.close();
          const data = await first.data;
          if (data.length < first.to) throw new Error("Telegram returned an incomplete file");
          window = Math.min(AHEAD, window + 1);
          fill();
          c.enqueue(data.subarray(first.from, first.to));
        },
        cancel: () => {
          gone = true;
          waiting.length = 0;
        },
      },
      { highWaterMark: 1, size: () => 1 },
    );
  }
}

/** The blocks that hold bytes `[start, end)`, and which bytes of each are wanted. */
export function* blocks(parts: Part[], start: number, end: number) {
  let base = 0;
  for (const part of parts) {
    const [a, b] = [Math.max(start, base) - base, Math.min(end, base + part.size) - base];
    for (let at = Math.floor(a / BLOCK) * BLOCK; at < b; at += BLOCK) {
      yield { part, at, from: Math.max(0, a - at), to: Math.min(BLOCK, b - at) };
    }
    base += part.size;
  }
}
