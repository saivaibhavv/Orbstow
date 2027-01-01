// Answers that the links and the page with all files have in common.
import { baseName, disposition, parseRange, typeOf } from "./http";
import type { Wanted } from "./pipe";
import type { Item } from "./types";
import { zipSize } from "./zip";

export const SAFE = { "x-content-type-options": "nosniff", "referrer-policy": "no-referrer", "x-robots-tag": "noindex, nofollow" };
export const json = (data: unknown, init: ResponseInit = {}) =>
  Response.json(data, { ...init, headers: { ...SAFE, "cache-control": "no-store", ...(init.headers as Record<string, string>) } });
export const empty = (status: number, headers: Record<string, string> = {}) => new Response(null, { status, headers: { ...SAFE, ...headers } });

const TRIES = 3;
type Trouble = Error & { retryable?: boolean; overloaded?: boolean };
/** An object can be away for a moment, for example while a new version starts. An overloaded one is not asked again. */
async function again<T>(f: () => Promise<T>): Promise<T> {
  for (let n = 1; ; n++) {
    try {
      return await f();
    } catch (e) {
      const { retryable, overloaded } = e as Trouble;
      if (!retryable || overloaded || n >= TRIES) throw e;
      await scheduler.wait(100 * 2 ** n * (0.5 + Math.random()));
    }
  }
}

/** `counts`: the answer uses up something, such as a download of a link, so it is not simply made again. */
export async function patiently(req: Request, f: () => Promise<Response>, counts = false): Promise<Response> {
  const safe = !counts && (req.method === "GET" || req.method === "HEAD") && !req.headers.has("upgrade");
  try {
    return await (safe ? again(f) : f());
  } catch (e) {
    const { overloaded, message } = e as Trouble;
    console.error(`${req.method} failed: ${message}`);
    return empty(503, { "retry-after": overloaded ? "30" : "5", "cache-control": "no-store" });
  }
}

export const cookie = (req: Request, name: string) =>
  req.headers
    .get("cookie")
    ?.split(/;\s*/)
    .find((c) => c.startsWith(`${name}=`))
    ?.slice(name.length + 1);

const PIPES = 4;
/** One of a few objects that talk to Telegram. The same name always gets the same one. */
export function pipe(env: Env, name: string) {
  let n = 0;
  for (const c of name) n = (n * 31 + c.charCodeAt(0)) >>> 0;
  return env.PIPE.get(env.PIPE.idFromName(`pipe-${n % PIPES}`));
}
/** All of them, for the daily clean-up. */
export const pipes = (env: Env) => Array.from({ length: PIPES }, (_, n) => env.PIPE.get(env.PIPE.idFromName(`pipe-${n}`)));
type Pipe = ReturnType<typeof pipe>;
const ask = (req: Request, to: Pipe, w: Wanted) => again(() => to.fetch("https://pipe/", { method: "POST", body: JSON.stringify(w), signal: req.signal }));

const COMMON = { ...SAFE, "cache-control": "private, no-cache", "content-security-policy": "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'" };

export async function sendZip(req: Request, to: Pipe, items: Item[], name: string): Promise<Response> {
  const size = zipSize(items);
  const headers = { ...COMMON, "content-type": "application/zip", "content-length": String(size), "content-disposition": disposition("attachment", `${name}.zip`) };
  if (req.method === "HEAD") return new Response(null, { headers });
  const { body } = await ask(req, to, { zip: items });
  return new Response(body!.pipeThrough(new FixedLengthStream(size)), { headers });
}

/** `secret`: the browser keeps no copy. `download` saves it. `limited`: only as a whole, because each answer counts. `play`: the form that every browser plays. */
export async function sendFile(req: Request, to: Pipe, found: Item, { download = false, limited = false, play = false, secret = false }): Promise<Response> {
  const film = play ? found.playable : undefined;
  const item = { ...found, ...film };
  const type = film ? "video/mp4" : typeOf(item.path);
  const inline = !download && type !== "application/octet-stream";
  // Names every part: a download that goes on must never mix two versions of a large file.
  const mark = new TextEncoder().encode(JSON.stringify([item.size, item.parts.map((p) => [p.c, p.m])]));
  const sum = new Uint8Array(await crypto.subtle.digest("SHA-256", mark), 0, 16);
  const etag = `"${[...sum].map((b) => b.toString(16).padStart(2, "0")).join("")}"`;
  const headers: Record<string, string> = {
    ...COMMON,
    "content-type": type,
    "content-disposition": disposition(inline ? "inline" : "attachment", baseName(item.path)),
    "last-modified": new Date(item.mtime).toUTCString(),
    etag,
    ...(secret ? { "cache-control": "no-store" } : {}),
  };
  if (!limited) headers["accept-ranges"] = "bytes";
  if (!download && req.headers.get("if-none-match") === etag) return new Response(null, { status: 304, headers });
  const ifRange = req.headers.get("if-range");
  const range = limited || (ifRange && ifRange !== etag) ? null : parseRange(req.headers.get("range"), item.size);
  if (range === "bad") return empty(416, { "content-range": `bytes */${item.size}` });
  const { start, end } = range ?? { start: 0, end: item.size };
  headers["content-length"] = String(end - start);
  if (range) headers["content-range"] = `bytes ${start}-${end - 1}/${item.size}`;
  const status = range ? 206 : 200;
  if (req.method === "HEAD" || start === end) return new Response(null, { status, headers });
  const got = await ask(req, to, { parts: item.parts, start, end });
  if (!got.ok) return empty(502);
  return new Response(got.body!.pipeThrough(new FixedLengthStream(end - start)), { status, headers });
}
