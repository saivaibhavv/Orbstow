// Gives every user who wants one an address such as anna.orbstow-share.workers.dev.
//
// `workers.dev` knows no wildcards, so each name is a tiny Worker that hands its visitors to this one.
// From here they go on to the user's own service, in the user's own Cloudflare account. Nothing of it is kept.
import { Names, type Owner } from "./book";

export { Names };

export interface Env {
  NAMES: DurableObjectNamespace<Names>;
  LIMIT: RateLimit;
  ROOT: string;
  /** The account that has all the names, and a token for its Workers. */
  ACCOUNT: string;
  TOKEN: string;
}

const US = "names";
const NAME = /^[a-z0-9](?:[a-z0-9-]{1,28})[a-z0-9]$/;
const TARGET = /^orbstow-share\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.workers\.dev$/;
const FRONT = /^[\w-]{43}$/;
const PER_DAY = 40;
/** Names that visitors would take for somebody else, or that are needed here. */
const KEPT = new Set(
  `names www web api app admin administrator root system orbstow official support help contact info mail email login signin signup account accounts
   auth oauth secure security verify verification password wallet pay payment payments billing bank banking invoice
   telegram telegram-official cloudflare google gmail youtube microsoft windows office outlook onedrive apple icloud amazon aws paypal
   facebook instagram whatsapp meta netflix github gitlab dropbox twitter linkedin tiktok discord steam binance coinbase`.split(/\s+/),
);

const SAFE = { "x-content-type-options": "nosniff", "referrer-policy": "no-referrer", "x-robots-tag": "noindex, nofollow", "cache-control": "no-store" };
const json = (data: unknown, status = 200, more: Record<string, string> = {}) => Response.json(data, { status, headers: { ...SAFE, ...more } });
const book = (env: Env) => env.NAMES.getByName("all");

const isFine = (name: string) => NAME.test(name) && !name.includes("--");

// ── Names as Workers ────────────────────────────────────────────────────────

async function cloudflare(env: Env, method: string, path: string, body?: BodyInit, type?: string): Promise<boolean> {
  const headers: Record<string, string> = { authorization: `Bearer ${env.TOKEN}`, ...(type ? { "content-type": type } : {}) };
  const r = await fetch(`https://api.cloudflare.com/client/v4/accounts/${env.ACCOUNT}/workers/scripts/${path}`, { method, headers, ...(body ? { body } : {}) });
  if (!r.ok) console.warn(`Cloudflare answers ${r.status} to ${method}`);
  await r.body?.cancel();
  return r.ok || (method === "DELETE" && r.status === 404);
}

async function openDoor(env: Env, name: string): Promise<boolean> {
  const form = new FormData();
  const about = { main_module: "door.js", compatibility_date: "2026-12-01", bindings: [{ type: "service", name: "NAMES", service: US }], observability: { enabled: false } };
  form.set("metadata", new Blob([JSON.stringify(about)], { type: "application/json" }));
  const code = "export default { fetch: (req, env) => env.NAMES.fetch(req) };";
  form.set("door.js", new File([code], "door.js", { type: "application/javascript+module" }));
  if (!(await cloudflare(env, "PUT", name, form))) return false;
  const on = JSON.stringify({ enabled: true, previews_enabled: false });
  return cloudflare(env, "POST", `${name}/subdomain`, on, "application/json");
}

const closeDoor = (env: Env, name: string) => cloudflare(env, "DELETE", `${name}?force=true`);

// ── Visits ──────────────────────────────────────────────────────────────────

/** What the service wants to know about a visitor. It sees only this Worker. */
function facts(req: Request, name: string, origin: string): string {
  const cf = (req.cf ?? {}) as Partial<IncomingRequestCfProperties>;
  const { country, region, city, timezone, asOrganization, colo, httpProtocol, tlsVersion } = cf;
  const all = { name, origin, ip: req.headers.get("cf-connecting-ip") ?? "", cf: { country, region, city, timezone, asOrganization, colo, httpProtocol, tlsVersion } };
  return encodeURIComponent(JSON.stringify(all));
}

const known = new Map<string, { owner: Owner | null; until: number }>();
/** Kept for a minute, because a page asks for many things at once. */
async function ownerOf(env: Env, name: string): Promise<Owner | null> {
  const k = known.get(name);
  if (k && k.until > Date.now()) return k.owner;
  const owner = await book(env).find(name);
  if (known.size > 500) known.clear();
  known.set(name, { owner, until: Date.now() + (owner ? 60_000 : 5_000) });
  return owner;
}

async function visit(req: Request, env: Env, url: URL, name: string): Promise<Response> {
  // Keys and codes of the user's PCs go straight to their own service.
  if (/^\/(api|login|pair)(\/|$)/.test(url.pathname)) return new Response(null, { status: 404, headers: SAFE });
  const owner = await ownerOf(env, name);
  if (!owner) return new Response("There is nothing at this address.", { status: 404, headers: { ...SAFE, "content-type": "text/plain; charset=utf-8" } });
  const headers = new Headers(req.headers);
  headers.set("x-orbstow-front", owner.front);
  headers.set("x-orbstow-visitor", facts(req, name, url.origin));
  const { method, body } = req;
  return fetch(`https://${owner.target}${url.pathname}${url.search}`, { method, headers, body, redirect: "manual", signal: req.signal });
}

// ── Taking and giving up ────────────────────────────────────────────────────

/** Asks the service itself, which knows what belongs to this name. So nobody can lead a name to a place that is not theirs. */
async function belongs(name: string, o: Owner): Promise<boolean> {
  const headers = { "x-orbstow-front": o.front, "x-orbstow-visitor": encodeURIComponent(JSON.stringify({ name, origin: "https://check", ip: "", cf: {} })) };
  const r = await fetch(`https://${o.target}/name-check`, { headers, redirect: "manual", signal: AbortSignal.timeout(15_000) }).catch(() => null);
  await r?.body?.cancel();
  return r?.status === 204;
}

/**
 * Somebody's service may be at `orbstow-share.<name>.workers.dev`. At sign-in people type only the name,
 * so nobody else may have it here.
 */
async function isAddress(name: string, target: string): Promise<boolean> {
  const host = `orbstow-share.${name}.workers.dev`;
  if (host === target) return false;
  const r = await fetch(`https://${host}/`, { redirect: "manual", signal: AbortSignal.timeout(10_000) }).catch(() => null);
  await r?.body?.cancel();
  return r?.status === 200;
}

async function names(req: Request, env: Env, name: string): Promise<Response> {
  const who = req.headers.get("cf-connecting-ip") ?? "";
  if (!(await env.LIMIT.limit({ key: who })).success) return json({ state: "busy" }, 429, { "retry-after": "60" });
  if (!isFine(name)) return json({ state: "invalid" }, req.method === "GET" ? 200 : 400);
  const b = book(env);
  if (req.method === "GET") {
    const owner = await b.find(name);
    if (owner) return json({ state: "taken", target: owner.target });
    const target = new URL(req.url).searchParams.get("for") ?? "";
    const isTaken = KEPT.has(name) || (await b.state(name)) === "taken" || (await isAddress(name, target));
    return json({ state: isTaken ? "taken" : "free" });
  }
  if (req.method !== "PUT" && req.method !== "DELETE") return json({}, 405);
  const { target = "", front = "" } = await req.json<Partial<Owner>>().catch((): Partial<Owner> => ({}));
  const o = { target: String(target), front: String(front) };
  if (!TARGET.test(o.target) || !FRONT.test(o.front)) return json({ state: "invalid" }, 400);
  if (KEPT.has(name)) return json({ state: "taken" }, 409);
  if (!(await belongs(name, o))) return json({ state: "unknown" }, 403);
  if (req.method === "DELETE") {
    const now = await b.find(name);
    if (now && now.target !== o.target && now.front !== o.front) return json({ state: "taken" }, 403);
    if (now && !(await closeDoor(env, name))) return json({ state: "away" }, 502);
    if (now) await b.giveUp(name);
    known.delete(name);
    return json({ state: "free" });
  }
  if (!(await b.find(name)) && (await isAddress(name, o.target))) return json({ state: "taken" }, 409);
  const r = await b.take(name, o);
  if (typeof r === "string") return json({ state: r }, 409);
  if (r.isNew && !(await openDoor(env, name))) {
    await b.drop(name);
    return json({ state: "away" }, 502);
  }
  for (const old of r.old) if (await closeDoor(env, old)) await b.giveUp(old);
  known.delete(name);
  return json({ state: "yours" });
}

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    const name = url.hostname.endsWith(`.${env.ROOT}`) ? url.hostname.slice(0, -env.ROOT.length - 1) : "";
    if (name !== US) return visit(req, env, url, name);
    const [, what, which, ...more] = url.pathname.split("/");
    if (what === "names" && which && !more.length) return names(req, env, which);
    if (!what) return Response.redirect("https://saivaibhavv.github.io/Orbstow/", 302);
    return json({}, 404);
  },
  /** Names whose service is gone for good become free again. */
  async scheduled(_event, env) {
    const b = book(env);
    for (const { name, target, front } of await b.toCheck(PER_DAY)) {
      const there = await belongs(name, { target, front });
      if ((await b.checked(name, there)) && (await closeDoor(env, name))) await b.giveUp(name);
    }
  },
} satisfies ExportedHandler<Env>;
