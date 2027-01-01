// The share service: /s/<token> is the page of a link, / the one with all files of the user, /api is for the app.
import { unwrap } from "./front";
import type { How, Who } from "./gate";
import { same } from "./http";
import { cookie, empty, json, patiently, pipe, pipes, SAFE, sendFile, sendZip } from "./send";
import { visitor } from "./tries";
import type { LinkInput, Progress } from "./types";
import { factsOf, isId, newId } from "./visitors";
import { cleanWeb, files, web, webApi } from "./web";

export { Files } from "./files";
export { Gate } from "./gate";
export { Pipe } from "./pipe";

/** Raised with every change that the app has to know about. */
const VERSION = 1;
const PAIR_MAX = 500_000;
const TOKEN = /^[A-Za-z0-9_-]{16,64}$/;

/** Every refusal names a time. One without comes from Cloudflare: the free requests of the day are used up. */
const SOON = { "retry-after": "60" };
const gate = (env: Env) => env.GATE.get(env.GATE.idFromName("gate"));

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
  if (what === "web") return webApi(req, env, path.slice(1));
  if (what === "live") return req.headers.get("upgrade") === "websocket" ? g.fetch(new Request("https://gate/pc", req)) : empty(426, { upgrade: "websocket" });
  if (what === "state" && req.method === "GET") return json({ version: VERSION, bot: JSON.parse(env.ACCESS).username, links: await g.list(), name: await g.ownName(), web: { on: await files(env).isOn() } });
  if (what === "used" && req.method === "GET") return json(await g.used());
  if (what === "check" && req.method === "GET") {
    try {
      await pipe(env, "check").check();
      return json({ ok: true });
    } catch (e) {
      return json({ ok: false, why: (e as Error).message });
    }
  }
  if (what === "name" && req.method === "PUT") {
    const { name } = await req.json<{ name?: string | null }>();
    if (name !== null && !/^[a-z0-9-]{1,63}$/.test(String(name))) return empty(400);
    return await g.setOwnName(name ?? null), empty(204);
  }
  if (what === "owner" && req.method === "GET") return json({ setup: await g.setup() });
  if (what === "owner" && req.method === "DELETE") return await Promise.all([g.forgetOwner(), files(env).turnOff()]), empty(204);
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

async function tellOwner(env: Env, text: string) {
  const chat = await gate(env).ownerChat();
  if (chat) await bot(env, "sendMessage", { chat_id: chat, text });
}

/** Signs in another PC with a code that the bot sends to the owner's own chat. */
async function login(req: Request, env: Env): Promise<Response> {
  const who = visitor(req);
  if (!(await env.LIMIT.limit({ key: `${who} login` })).success) return empty(429, SOON);
  const g = gate(env);
  if (req.method === "POST") {
    const c = await g.newCode();
    if (c === "nobody") return empty(404);
    if (c === "too-many") return empty(429, { "retry-after": "600" });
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
  const who = visitor(req);
  if (!(await env.LIMIT.limit({ key: `${who} pair` })).success) return empty(429, SOON);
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

/** The page of a link, or with all files of the user when there is no link. */
async function page(req: Request, env: Env, token: string | null): Promise<Response> {
  const [html, title] = await Promise.all([env.ASSETS.fetch(new URL(token ? "/view" : "/home", req.url)), token ? gate(env).title(token) : null]);
  const headers = {
    ...SAFE,
    "content-type": "text/html; charset=utf-8",
    "cache-control": "no-store",
    // Scripts only from here. Media may come from memory, where the player puts converted video.
    "content-security-policy":
      `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self' blob: ${new URL(req.url).origin.replace(/^http/, "ws")}; form-action ${token ? "'none'" : "'self'"}; base-uri 'none'; frame-ancestors 'none'`,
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
  if (path === null) return sendZip(req, to, a.items, a.name);
  return sendFile(req, to, { ...a.items[0]!, path }, { download: wantsDownload, limited: a.limited, play: !wantsDownload && url.searchParams.has("play") });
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
  const who = visitor(req);
  if (rest === "live") {
    if (req.headers.get("upgrade") !== "websocket") return empty(426, { upgrade: "websocket" });
    if (req.headers.get("origin") !== url.origin) return empty(403);
    return (await env.LIMIT.limit({ key: `${who} live` })).success ? gate(env).fetch(req) : empty(429, SOON);
  }
  if (!(await env.LIMIT.limit({ key: `${who} ${token}` })).success) return json({ state: "password", wait: 60 }, { status: 429, headers: SOON });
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

async function answer(asked: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
  const through = await unwrap(asked, env);
  const req = through ?? asked;
  const url = new URL(req.url);
  const [, first, second, ...rest] = url.pathname.split("/");
  // Asked before a name leads here, and to see whether it does.
  if (first === "name-check" && second === undefined) return empty(through ? 204 : 404);
  if (first === "api") return api(req, env, ctx, [second ?? "", ...rest]);
  if (first === "s" && second && TOKEN.test(second)) return link(req, env, second, rest.join("/"), url);
  if (first === "web") return web(req, env, ctx, url, (text) => tellOwner(env, text));
  if (first === "" && (req.method === "GET" || req.method === "HEAD")) return page(req, env, null);
  if (first === "pair" && second && TOKEN.test(second) && !rest.length) return pair(req, env, second);
  if (first === "login" && second === undefined) return login(req, env);
  return env.ASSETS.fetch(req);
}

/** Everything to do with the files of a link can count as a download. */
const isCounted = (req: Request) => /^\/s\/[^/]+\/(f\/|zip$)/.test(new URL(req.url).pathname);

export default {
  fetch: (req, env, ctx) => patiently(req, () => answer(req, env, ctx), isCounted(req)),
  async scheduled(_event, env) {
    await gate(env).clean();
    await cleanWeb(env);
    await Promise.all(pipes(env).map((p) => p.forget()));
  },
} satisfies ExportedHandler<Env>;
