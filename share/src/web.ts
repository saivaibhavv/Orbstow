// The page with all files of the user: /web is for the page, /api/web for the app.
import { PASS_MS, type Wish } from "./files";
import { baseName, sign, same, typeOf } from "./http";
import { cookie, empty, json, pipe, sendFile, sendZip } from "./send";
import { BLOCK } from "./telegram";
import { isPath, type Body } from "./tree";
import { visitor } from "./tries";
import type { DriveInput, Ticket } from "./types";
import { factsOf, isId, newId } from "./visitors";

/** Telegram ends a file at 2000 MiB. The app uses the same size. */
const PART = 1900 * 1024 * 1024;
const PIECE = 8 * BLOCK;
const BIGGEST = 2 ** 40;
const TICKET_MS = 2 * 86_400_000;
/** A file of 1 TB with a long path in any script. */
const LONGEST_TICKET = 40_000;
const TAG = /^[\w#-]{1,80}$/;
// All users' names share one parent address, and with this prefix no other name can set them.
const COOKIE = "__Host-orbstow";
const DEVICE = "__Host-orbstow-device";

export const files = (env: Env) => env.FILES.get(env.FILES.idFromName("files"));

/** What an upload may do. Signed, so the pieces need no look into the database. */
type Pass = { up: string; tag: string; path: string; replace: boolean; chat: string; size: number; mtime: number; ids: string[]; until: number };

const b64 = (s: string) => btoa(String.fromCharCode(...new TextEncoder().encode(s))).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
const unb64 = (s: string) => new TextDecoder().decode(Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0)));

async function seal(env: Env, p: Pass): Promise<string> {
  const text = b64(JSON.stringify(p));
  return `${text}.${await sign(env.KEY, `upload\n${text}`)}`;
}

async function unseal(env: Env, ticket: unknown): Promise<Pass | null> {
  if (typeof ticket !== "string" || ticket.length > LONGEST_TICKET) return null;
  const [text, mark] = ticket.split(".");
  if (!text || !mark || !(await same(mark, await sign(env.KEY, `upload\n${text}`)))) return null;
  const p = JSON.parse(unb64(text)) as Pass;
  return p.until > Date.now() ? p : null;
}

const sizes = (size: number) => Array.from({ length: Math.ceil(size / PART) }, (_, i) => Math.min(PART, size - i * PART));
/** A number for Telegram: 62 random bits. */
const fileId = () => String(crypto.getRandomValues(new BigUint64Array(1))[0]! >> 2n);

/** The message describes itself like those of the app, so a drive can be rebuilt from Telegram alone. */
export function caption(p: { up: string; path: string; size: number; mtime: number }, n: number, parts: number[]): string {
  let { path } = p;
  for (;;) {
    const text = `td|v2|id=${p.up}|enc=0|part=${n + 1}/${parts.length}|size=${parts[n]}|total=${p.size}|mtime=${p.mtime}|path=${path}`;
    if (text.length <= 1000) return text;
    const next = path.indexOf("/", 1);
    if (next < 0) return `td|v2|id=${p.up}|enc=0|`;
    path = path.slice(next);
  }
}

// ── For the app ─────────────────────────────────────────────────────────────

export async function webApi(req: Request, env: Env, path: string[]): Promise<Response> {
  const f = files(env);
  const [what, tag] = path.map((p) => decodeURIComponent(p));
  if (what === undefined) {
    if (req.method === "PUT") {
      const { password } = await req.json<{ password?: string }>();
      if (typeof password !== "string" || password.length < 8 || password.length > 1000) return empty(400);
      return await f.setPassword(password), empty(204);
    }
    if (req.method === "DELETE") return await f.turnOff(), empty(204);
  }
  if (what === "visits" && req.method === "GET") return json(await f.signIns());
  if (what === "visits" && req.method === "DELETE") return await f.endSessions(), empty(204);
  if (what === "poll" && req.method === "POST") {
    const { device, drives, all } = await req.json<{ device?: string; drives?: string[]; all?: string[] }>();
    if (typeof device !== "string" || !Array.isArray(drives)) return empty(400);
    const known = (tags: string[]) => tags.filter((t) => TAG.test(t));
    return json(await f.poll(device, known(drives), known(Array.isArray(all) ? all : drives)));
  }
  if (what === "done" && req.method === "PUT") {
    const { drive, op } = await req.json<{ drive?: string; op?: number }>();
    if (!drive || !TAG.test(drive) || !Number.isSafeInteger(op)) return empty(400);
    return await f.done(drive, op!), empty(204);
  }
  if (what === "live") {
    if (req.headers.get("upgrade") !== "websocket") return empty(426, { upgrade: "websocket" });
    return f.fetch(new Request("https://files/pc", req));
  }
  if (what === "bodies" && req.method === "PUT") return await f.putBodies(await req.json<Record<string, Body>>()), empty(204);
  if (what === "drives" && tag && TAG.test(tag) && req.method === "PUT") return json(await f.putDrive(tag, await req.json<DriveInput>()));
  return empty(404);
}

// ── For the page ────────────────────────────────────────────────────────────

const PLACE = "Path=/; Secure; HttpOnly; SameSite=Strict";

async function signIn(req: Request, env: Env, ctx: ExecutionContext, notify: (text: string) => Promise<unknown>): Promise<Response> {
  const { password, keep } = await req.json<{ password?: string; keep?: boolean }>().catch(() => ({ password: undefined, keep: false }));
  if (typeof password !== "string" || password.length > 1000) return empty(400);
  const facts = factsOf(req);
  const r = await files(env).signIn(password, req.headers.get("cf-connecting-ip") ?? "", keep === true, facts);
  if (!("pass" in r)) return json(r);
  const res = json({ state: "in" });
  res.headers.append("set-cookie", `${COOKIE}=${r.pass}; ${r.seconds ? `Max-Age=${r.seconds}; ` : ""}${PLACE}`);
  const known = cookie(req, DEVICE);
  if (!isId(known) || !(await same(known, await deviceMark(env, known)))) {
    res.headers.append("set-cookie", `${DEVICE}=${await deviceMark(env, newId())}; Max-Age=31536000; ${PLACE}`);
    const where = [facts.city, facts.country].filter(Boolean).join(", ");
    const text = `Somebody signed in to the page with your files${where ? ` near ${where}` : ""}.\n\nIf this was not you, change the password in Orbstow under Settings, Sharing.`;
    ctx.waitUntil(notify(text));
  }
  return res;
}
/** A mark that only this service can give: 16 letters by chance, and proof. */
async function deviceMark(env: Env, mark: string): Promise<string> {
  const start = mark.slice(0, 16);
  return start + (await sign(env.KEY, `device\n${start}`)).slice(0, 24);
}

const refused = (r: { error: string }) => json(r, { status: 409 });

async function startUpload(req: Request, env: Env): Promise<Response> {
  const { drive, path, size, mtime, same: choice } = await req.json<{ drive?: string; path?: string; size?: number; mtime?: number; same?: string }>();
  if (!drive || !TAG.test(drive) || !isPath(path) || !Number.isSafeInteger(size) || size! < 0 || size! > BIGGEST) return empty(400);
  const how = choice === "replace" || choice === "keep-both" ? choice : "ask";
  const to = await files(env).place(drive, path, how);
  if ("error" in to) return refused(to);
  if ("taken" in to) return json({ taken: true }, { status: 409 });
  const parts = sizes(size!);
  const time = Number.isSafeInteger(mtime) && mtime! > 0 ? mtime! : Date.now();
  const pass: Pass = { up: newId().slice(0, 20), tag: drive, path: to.path, replace: to.replace, chat: to.chat, size: size!, mtime: time, ids: parts.map(fileId), until: Date.now() + TICKET_MS };
  return json({ ticket: await seal(env, pass), path: to.path, piece: PIECE, parts } satisfies Ticket);
}

async function upload(req: Request, env: Env, what: string, visit: string | null): Promise<Response> {
  if (req.method === "PUT") {
    // Each piece: which part, and where in it. The ticket is proof enough.
    const p = await unseal(env, req.headers.get("x-ticket"));
    const [n, at] = what.split("/").map(Number) as [number, number];
    const size = p && sizes(p.size)[n];
    if (!p || !size || !Number.isSafeInteger(at) || at < 0 || at % PIECE || at >= size) return empty(400);
    if (Number(req.headers.get("content-length")) !== Math.min(PIECE, size - at)) return empty(400);
    const q = new URLSearchParams({ id: p.ids[n]!, size: String(size), at: String(at) });
    return pipe(env, p.up).fetch(`https://pipe/?${q}`, { method: "PUT", body: req.body, signal: req.signal });
  }
  if (req.method !== "POST" || !visit) return empty(visit ? 405 : 401);
  if (what === "") return startUpload(req, env);
  const body = await req.json<{ ticket?: string; n?: number }>();
  const p = await unseal(env, body.ticket);
  if (!p) return refused({ error: "This upload is too old. Start it again." });
  const [f, to] = [files(env), pipe(env, p.up)];
  if (what === "part") {
    const all = sizes(p.size);
    const size = all[body.n!];
    if (!size) return empty(400);
    if (await f.posted(p.up, body.n!)) return json({ ok: true });
    const r = await to.post(p.chat, { id: p.ids[body.n!]!, size }, baseName(p.path), typeOf(p.path).split(";")[0]!, caption(p, body.n!, all));
    if ("wait" in r) return json({}, { status: 429, headers: { "retry-after": String(r.wait) } });
    if ("why" in r) return json({ lost: /FILE_PART|FILE_ID|incomplete/.test(r.why) }, { status: 502 });
    if (await f.keep(p.up, body.n!, { c: p.chat, m: r.m, size })) return json({ ok: true });
    await to.delete(p.chat, [r.m]);
    return refused({ error: "This upload was stopped" });
  }
  if (what === "end") {
    const r = await f.finish(p.up, p.tag, p.path, p.replace, p.size, p.mtime, p.ids.length, visit);
    return "error" in r ? refused(r) : json(r);
  }
  if (what === "stop") {
    const gone = (await f.stop(p.up)).map((g) => g.m);
    if (gone.length) {
      await to.delete(p.chat, gone);
      await f.forget(p.up, gone);
    }
    return empty(204);
  }
  return empty(404);
}

/** "Stay signed in" was chosen, so this is a computer of the user. */
const staysIn = (pass: string) => Number(pass.split(".")[1]) - Date.now() > PASS_MS;

const isWish = (w: Wish) => w && ("from" in w ? ["move", "copy", "rename"].includes(w.do) && isPath(w.from) && isPath(w.to) : ["mkdir", "delete", "restore"].includes(w.do) && isPath(w.path));

export async function web(req: Request, env: Env, ctx: ExecutionContext, url: URL, notify: (text: string) => Promise<unknown>): Promise<Response> {
  const path = url.pathname.slice("/web/".length);
  const f = files(env);
  // Another site must not act in the name of somebody who is signed in here.
  if (req.method !== "GET" && req.method !== "HEAD" && req.headers.get("origin") !== url.origin) return empty(403);
  const who = visitor(req);
  if (path === "in" && req.method === "POST") {
    if (!(await env.LIMIT.limit({ key: `${who} web` })).success) return json({ state: "locked", wait: 60 }, { status: 429, headers: { "retry-after": "60" } });
    return signIn(req, env, ctx, notify);
  }
  if (req.method === "PUT" && path.startsWith("up/")) return upload(req, env, path.slice(3), null);

  const pass = cookie(req, COOKIE);
  const visit = await f.knows(pass);
  if (path === "me" && req.method === "GET") return json(visit ? await f.home() : { state: (await f.isOn()) ? "locked" : "off" });
  if (!visit) return empty(401);
  if (path === "out" && req.method === "POST") {
    await f.signOut(visit);
    return empty(204, { "set-cookie": `${COOKIE}=; Max-Age=0; ${PLACE}`, "clear-site-data": '"cache"' });
  }
  if (path === "live") {
    if (req.headers.get("upgrade") !== "websocket") return empty(426, { upgrade: "websocket" });
    return req.headers.get("origin") === url.origin ? f.fetch(req) : empty(403);
  }
  if (path === "up" || path.startsWith("up/")) return upload(req, env, path.slice(3), visit);

  const [, drive, what, rest] = path.match(/^d\/([^/]+)\/([a-z]+)(?:\/(.*))?$/) ?? [];
  const tag = drive && decodeURIComponent(drive);
  if (!tag || !TAG.test(tag)) return empty(404);
  const reading = req.method === "GET" || req.method === "HEAD";
  if (what === "list" && reading) {
    const at = url.searchParams.get("p");
    if (!isPath(at)) return empty(400);
    const r = await f.list(tag, at);
    return "error" in r ? refused(r) : json(r);
  }
  if (what === "find" && reading) {
    const [dir, text] = [url.searchParams.get("p"), url.searchParams.get("q") ?? ""];
    if (!isPath(dir) || !text.trim() || text.length > 200) return empty(400);
    const r = await f.find(tag, dir, text);
    return "error" in r ? refused(r) : json(r);
  }
  if (what === "do" && req.method === "POST") {
    const wishes = await req.json<Wish[]>();
    if (!Array.isArray(wishes) || wishes.length > 1_000 || !wishes.every(isWish)) return empty(400);
    const r = await f.change(tag, wishes);
    return "error" in r ? refused(r) : json(r);
  }
  if (what === "f" && reading && rest) {
    let at: string;
    try {
      at = `/${decodeURIComponent(rest)}`;
    } catch {
      return empty(400);
    }
    if (!isPath(at)) return empty(400);
    const r = await f.items(tag, [at], false);
    if ("error" in r) return empty(404);
    return sendFile(req, pipe(env, `${tag}${at}`), r.items[0]!, { download: url.searchParams.has("dl"), secret: !staysIn(pass!) });
  }
  if (what === "zip" && req.method === "POST") {
    const paths = (await req.formData()).getAll("p").filter((p): p is string => isPath(p) && p !== "/");
    if (!paths.length) return empty(400);
    const r = await f.items(tag, paths, true);
    return "error" in r ? new Response(r.error, { status: 409 }) : sendZip(req, pipe(env, tag), r.items, r.name);
  }
  return empty(404);
}

/** Once a day. Messages of uploads that nobody finished are deleted on Telegram. */
export async function cleanWeb(env: Env): Promise<void> {
  const f = files(env);
  for (const { up, c, m } of await f.clean()) {
    try {
      await pipe(env, up).delete(c, [m]);
      await f.forget(up, [m]);
    } catch (e) {
      console.warn(`Not deleted, tomorrow again: ${(e as Error).message}`);
    }
  }
}
