// Brings the bytes from Telegram. Holds one connection while somebody reads.
import { DurableObject } from "cloudflare:workers";
import { Slower, Telegram, type Sending } from "./telegram";
import type { Item, Part } from "./types";
import { zip } from "./zip";

export type Wanted = { parts: Part[]; start: number; end: number } | { zip: Item[] };

/** A file that an upload has posted. */
type Sent = { m: number; at: number };

export class Pipe extends DurableObject<Env> {
  #telegram = new Telegram(this.ctx.storage.kv, JSON.parse(this.env.ACCESS));

  async check(): Promise<void> {
    await this.#telegram.check();
  }

  /** Meets Telegram for the first time, which takes seconds, before a visitor has to wait for it. */
  async warm(part: Part): Promise<void> {
    await this.#telegram.read([part], 0, Math.min(1, part.size)).pipeTo(new WritableStream());
  }

  /** Stores a piece of an upload. A number is how many seconds to wait before trying again. */
  async #save(req: Request, f: Sending, at: number): Promise<Response> {
    try {
      await this.#telegram.save(f, at, new Uint8Array(await req.arrayBuffer()));
      return new Response(null, { status: 204 });
    } catch (e) {
      if (e instanceof Slower) return new Response(null, { status: 429, headers: { "retry-after": String(e.seconds) } });
      console.warn(`Not stored: ${(e as Error).message}`);
      return new Response(null, { status: 502 });
    }
  }

  async post(chat: string, f: Sending, name: string, type: string, caption: string): Promise<{ m: number } | { wait: number } | { why: string }> {
    // After a lost answer the page asks again.
    const key = `sent:${f.id}`;
    const before = this.ctx.storage.kv.get<Sent>(key);
    if (before) return { m: before.m };
    try {
      const m = await this.#telegram.post(chat, f, name, type, caption);
      this.ctx.storage.kv.put(key, { m, at: Date.now() } satisfies Sent);
      return { m };
    } catch (e) {
      if (e instanceof Slower) return { wait: e.seconds };
      console.warn(`Not posted: ${(e as Error).message}`);
      return { why: (e as Error).message };
    }
  }

  async delete(chat: string, ids: number[]): Promise<void> {
    await this.#telegram.delete(chat, ids);
  }

  /** Once a day. What was posted just now may still be asked for. */
  forget(): void {
    const old = Date.now() - 86_400_000;
    for (const [k, v] of [...this.ctx.storage.kv.list<Sent>({ prefix: "sent:" })]) if (!(v.at > old)) this.ctx.storage.kv.delete(k);
  }

  override async fetch(req: Request): Promise<Response> {
    const q = new URL(req.url).searchParams;
    if (req.method === "PUT") return this.#save(req, { id: q.get("id")!, size: Number(q.get("size")) }, Number(q.get("at")));
    const w = (await req.json()) as Wanted;
    const t = this.#telegram;
    if ("zip" in w) {
      const pieces = zip(w.zip, (i) => t.read(i.parts, 0, i.size));
      const body = new ReadableStream<Uint8Array>(
        {
          pull: async (c) => {
            const { value, done } = await pieces.next();
            if (done) c.close();
            else c.enqueue(value);
          },
          cancel: () => void pieces.return(undefined),
        },
        { highWaterMark: 1, size: () => 1 },
      );
      return new Response(body);
    }
    // Looked up first, so a missing file is an answer and not a download that breaks off.
    try {
      if (w.parts[0]) await t.check(w.parts[0]);
    } catch (e) {
      console.warn(`Not readable: ${(e as Error).message}`);
      return new Response(null, { status: 502 });
    }
    return new Response(t.read(w.parts, w.start, w.end));
  }
}
