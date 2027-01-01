// The share service: /s/<token> is the page of a link, /api is for the app.
import type { How, Who } from "./gate";
import { baseName, disposition, parseRange, same, typeOf } from "./http";
import type { Wanted } from "./pipe";
import type { LinkInput, Progress } from "./types";
import { factsOf, isId, newId } from "./visitors";
import { zipSize } from "./zip";

export { Gate } from "./gate";
export { Pipe } from "./pipe";

/** Raised with every change that the app has to know about. */
const VERSION = 1;
const PIPES = 4;
const PAIR_MAX = 500_000;
const TOKEN = /^[A-Za-z0-9_-]{16,64}$/;

const gate = (env: Env) => env.GATE.get(env.GATE.idFromName("gate"));

function pipe(env: Env, token: string) {
  let n = 0;
  for (const c of token) n = (n * 31 + c.charCodeAt(0)) >>> 0;
  return env.PIPE.get(env.PIPE.idFromName(`pipe-${n % PIPES}`));
}

const SAFE = { "x-content-type-options": "nosniff", "referrer-policy": "no-referrer", "x-robots-tag": "noindex, nofollow" };
const json = (data: unknown, init: ResponseInit = {}) =>
  Response.json(data, { ...init, headers: { ...SAFE, "cache-control": "no-store", ...(init.headers as Record<string, string>) } });
const empty = (status: number, headers: Record<string, string> = {}) => new Response(null, { status, headers: { ...SAFE, ...headers } });

const cookie = (req: Request, name: string) =>
  req.headers
    .get("cookie")
    ?.split(/;\s*/)
    .find((c) => c.startsWith(`${name}=`))
    ?.slice(name.length + 1);

/** Two marks that only this link gets: one for the visit, one to know the browser again. */
function whoOf(req: Request, token: string): Who {
  const [visit, device] = [cookie(req, `v_${token}`), cookie(req, `d_${token}`)];
  return { visit: isId(visit) ? visit : null, device: isId(device) ? device : newId(), facts: factsOf(req) };
}

async function api(req: Request, env: Env, ctx: ExecutionContext, path: string[]): Promise<Response> {
  const key = req.headers.get("authorization")?.replace(/^Bearer /, "") ?? "";
  if (!(await same(key, env.KEY))) return empty(404);
  const [what, token] = path;
  const g = gate(env);
  if (what === "state" && req.method === "GET") return json({ version: VERSION, bot: JSON.parse(env.ACCESS).username, links: await g.list() });
  if (what === "used" && req.method === "GET") return json(await g.used());
  if (what === "check" && req.method === "GET") {
    try {
      await pipe(env, "check").check();
      return json({ ok: true });
    } catch (e) {
      return json({ ok: false, why: (e as Error).message });
    }
  }
  if (what === "owner" && req.method === "GET") return json({ setup: await g.setup() });
  if (what === "owner" && req.method === "DELETE") return await g.forgetOwner(), empty(204);
  if (what === "owner" && req.method === "PUT") {
    const { chat, setup, replaces } = await req.json<{ chat?: number; setup?: string; replaces?: string | null }>();
    if (!Number.isSafeInteger(chat) || typeof setup !== "string" || setup.length > PAIR_MAX) return empty(400);
    if (!(await g.setOwner(chat!, setup, replaces))) return empty(409);
    // A bot may write only to people who have started it.
    return json({ reachable: await bot(env, "sendChatAction", { chat_id: chat, action: "typing" }) });
  }
  if (what === "links" && token && TOKEN.test(token)) {
    if (req.method === "PUT" && path[2] === "progress") return json({ watching: await g.report(token, await req.json<Progress>()) });
    if (req.method === "GET" && path[2] === "visits") return json(await g.visits(token));
    if (req.method === "PUT") {
      const l = await req.json<LinkInput>();
      await g.put(token, l);
      const part = l.open && l.items.find((i) => i.parts.length)?.parts[0];
      if (part) ctx.waitUntil(pipe(env, token).warm(part).catch((e) => console.warn(`Not warm: ${(e as Error).message}`)));
      return empty(204);
    }
    if (req.method === "DELETE") return await g.remove(token), empty(204);
    if (req.method === "GET") return json(await g.items(token));
  }
  if (what === "pair" && token && TOKEN.test(token)) {
    if (req.method === "PUT") {
      const { offer } = await req.json<{ offer?: string }>();
      if (typeof offer !== "string" || offer.length > PAIR_MAX) return empty(400);
      return await g.offer(token, offer), empty(204);
    }
    if (req.method === "GET") return json({ answer: (await g.pair(token))?.answer ?? null });
    if (req.method === "DELETE") return await g.endPair(token), empty(204);
  }
  return empty(404);
}

/** Writes as the user's bot. */
async function bot(env: Env, method: string, data: object): Promise<boolean> {
  const { token } = JSON.parse(env.ACCESS) as { token?: string };
  const headers = { "content-type": "application/json" };
  const r = await fetch(`${env.BOT_API ?? "https://api.telegram.org"}/bot${token}/${method}`, { method: "POST", headers, body: JSON.stringify(data) }).catch(() => null);
  await r?.body?.cancel();
  return !!r?.ok;
}

/** Signs in another PC with a code that the bot sends to the owner's own chat. */
async function login(req: Request, env: Env): Promise<Response> {
  const who = req.headers.get("cf-connecting-ip") ?? "";
  if (!(await env.LIMIT.limit({ key: `${who} login` })).success) return empty(429);
  const g = gate(env);
  if (req.method === "POST") {
    const c = await g.newCode();
    if (c === "nobody") return empty(404);
    if (c === "too-many") return empty(429);
    const { city, country } = (req.cf ?? {}) as Partial<IncomingRequestCfProperties>;
    const place = [city, country].filter(Boolean).join(", ");
    const text = [
      `Your Orbstow code: ${c.code.slice(0, 4)} ${c.code.slice(4)}`,
      `It signs in another PC and works for 10 minutes.${place ? ` It was asked for near ${place}.` : ""}`,
      "Nobody from Orbstow will ask you for it. If this was not you, do nothing.",
    ].join("\n\n");
    return empty((await bot(env, "sendMessage", { chat_id: c.chat, text, protect_content: true })) ? 204 : 502);
  }
  if (req.method === "PUT") {
    const { code } = await req.json<{ code?: string }>().catch(() => ({ code: undefined }));
    const setup = typeof code === "string" && /^\d{8}$/.test(code) ? await g.redeem(code) : null;
    return setup ? json({ key: env.KEY, setup }) : empty(404);
  }
  return empty(405);
}

/** For a PC that is not signed in yet. It knows the room only if it knows the code. */
async function pair(req: Request, env: Env, room: string): Promise<Response> {
  const who = req.headers.get("cf-connecting-ip") ?? "";
  if (!(await env.LIMIT.limit({ key: `${who} pair` })).success) return empty(429);
  if (req.method === "GET") {
    const p = await gate(env).pair(room);
    return p ? json({ offer: p.offer }) : empty(404);
  }
  if (req.method === "PUT") {
    const { answer } = await req.json<{ answer?: string }>().catch(() => ({ answer: undefined }));
    if (typeof answer !== "string" || answer.length > 4_000) return empty(400);
    return empty((await gate(env).answer(room, answer)) ? 204 : 404);
  }
  return empty(405);
}

async function page(req: Request, env: Env, token: string): Promise<Response> {
  const [html, title] = await Promise.all([env.ASSETS.fetch(new URL("/view", req.url)), gate(env).title(token)]);
  const headers = {
    ...SAFE,
    "content-type": "text/html; charset=utf-8",
    "cache-control": "no-store",
    // Scripts only from here. Media may come from memory, where the player puts converted video.
    "content-security-policy":
      `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self' blob: ${new URL(req.url).origin.replace(/^http/, "ws")}; form-action 'none'; base-uri 'none'; frame-ancestors 'none'`,
  };
  const res = new Response(html.body, { headers });
  if (!title) return res;
  return new HTMLRewriter()
    .on("title", { element: (e) => void e.setInnerContent(title) })
    .on('meta[property="og:title"]', { element: (e) => void e.setAttribute("content", title) })
    .transform(res);
}

async function file(req: Request, env: Env, token: string, path: string | null, url: URL): Promise<Response> {
  if (req.method !== "GET" && req.method !== "HEAD") return empty(405, { allow: "GET, HEAD" });
  const asked = req.headers.get("range");
  const wantsDownload = path === null || url.searchParams.has("dl");
  const resumes = !!asked && !/^bytes=0-/.test(asked.trim());
  // Looking at the headers only is not a download.
  const how: How = !wantsDownload ? "view" : resumes || req.method === "HEAD" ? "resume" : "download";
  const who = whoOf(req, token);
  let a = await gate(env).access(token, path, cookie(req, `p_${token}`), how, who);
  if ("refused" in a && how === "resume" && a.refused === "view-only" && req.method === "GET") {
    // With a limit a download can't be continued, so it starts again and counts.
    a = await gate(env).access(token, path, cookie(req, `p_${token}`), "download", who);
  }
  if ("refused" in a) return empty(a.refused === "password" ? 401 : a.refused === "view-only" ? 403 : 404);

  const to = pipe(env, token);
  const fetchBody = (w: Wanted) => to.fetch("https://pipe/", { method: "POST", body: JSON.stringify(w), signal: req.signal });
  const common = { ...SAFE, "cache-control": "private, no-cache", "content-security-policy": "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'" };

  if (path === null) {
    const size = zipSize(a.items);
    const headers = { ...common, "content-type": "application/zip", "content-length": String(size), "content-disposition": disposition("attachment", `${a.name}.zip`) };
    if (req.method === "HEAD") return new Response(null, { headers });
    const { body } = await fetchBody({ zip: a.items });
    return new Response(body!.pipeThrough(new FixedLengthStream(size)), { headers });
  }

  const found = a.items[0]!;
  const play = !wantsDownload && url.searchParams.has("play") ? found.playable : undefined;
  const item = { ...found, ...play };
  const type = play ? "video/mp4" : typeOf(path);
  const inline = !wantsDownload && type !== "application/octet-stream";
  // Names every part: a download that goes on must never mix two versions of a large file.
  const mark = new TextEncoder().encode(JSON.stringify([item.size, item.parts.map((p) => [p.c, p.m])]));
  const sum = new Uint8Array(await crypto.subtle.digest("SHA-256", mark), 0, 16);
  const etag = `"${[...sum].map((b) => b.toString(16).padStart(2, "0")).join("")}"`;
  const headers: Record<string, string> = {
    ...common,
    "content-type": type,
    "content-disposition": disposition(inline ? "inline" : "attachment", baseName(path)),
    "last-modified": new Date(item.mtime).toUTCString(),
    etag,
  };
  if (!a.limited) headers["accept-ranges"] = "bytes";
  if (how === "view" && req.headers.get("if-none-match") === etag) return new Response(null, { status: 304, headers });
  const ifRange = req.headers.get("if-range");
  const range = a.limited || (ifRange && ifRange !== etag) ? null : parseRange(asked, item.size);
  if (range === "bad") return empty(416, { "content-range": `bytes */${item.size}` });
  const { start, end } = range ?? { start: 0, end: item.size };
  headers["content-length"] = String(end - start);
  if (range) headers["content-range"] = `bytes ${start}-${end - 1}/${item.size}`;
  const status = range ? 206 : 200;
  if (req.method === "HEAD" || start === end) return new Response(null, { status, headers });
  const got = await fetchBody({ parts: item.parts, start, end });
  if (!got.ok) return empty(502);
  return new Response(got.body!.pipeThrough(new FixedLengthStream(end - start)), { status, headers });
}

async function link(req: Request, env: Env, token: string, rest: string, url: URL): Promise<Response> {
  const secure = `Path=/s/${token}; Secure; HttpOnly; SameSite=Lax`;
  if (rest === "") return page(req, env, token);
  if (rest === "zip") return file(req, env, token, null, url);
  if (rest.startsWith("f/")) {
    let path;
    try {
      path = decodeURIComponent(rest.slice(2));
    } catch {
      return empty(400);
    }
    return file(req, env, token, path, url);
  }
  const who = req.headers.get("cf-connecting-ip") ?? "";
  if (rest === "live") {
    if (req.headers.get("upgrade") !== "websocket") return empty(426, { upgrade: "websocket" });
    if (req.headers.get("origin") !== url.origin) return empty(403);
    return (await env.LIMIT.limit({ key: `${who} live` })).success ? gate(env).fetch(req) : empty(429);
  }
  if (!(await env.LIMIT.limit({ key: `${who} ${token}` })).success) return json({ state: "password", wait: 60 }, { status: 429 });
  if (rest === "info" && req.method === "GET") {
    const who = whoOf(req, token);
    const shown = await gate(env).show(token, cookie(req, `p_${token}`), who);
    const res = json(shown);
    if (shown.state === "open") {
      // A visit ends an hour after the page has asked for the last time.
      res.headers.append("set-cookie", `v_${token}=${shown.visit}; Max-Age=3600; ${secure}`);
      res.headers.append("set-cookie", `d_${token}=${who.device}; Max-Age=7776000; ${secure}`);
    }
    return res;
  }
  if (rest === "unlock" && req.method === "POST") {
    const { password } = await req.json<{ password?: string }>().catch(() => ({ password: undefined }));
    if (typeof password !== "string" || password.length > 1000) return empty(400);
    const r = await gate(env).unlock(token, password, who);
    return "pass" in r ? json({ state: "unlocked" }, { headers: { "set-cookie": `p_${token}=${r.pass}; Max-Age=${r.seconds}; ${secure}` } }) : json(r);
  }
  return empty(404);
}

export default {
  async fetch(req, env, ctx) {
    const url = new URL(req.url);
    const [, first, second, ...rest] = url.pathname.split("/");
    if (first === "api") return api(req, env, ctx, [second ?? "", ...rest]);
    if (first === "s" && second && TOKEN.test(second)) return link(req, env, second, rest.join("/"), url);
    if (first === "pair" && second && TOKEN.test(second) && !rest.length) return pair(req, env, second);
    if (first === "login" && second === undefined) return login(req, env);
    return env.ASSETS.fetch(req);
  },
  async scheduled(_event, env) {
    await gate(env).clean();
  },
} satisfies ExportedHandler<Env>;
