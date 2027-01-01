import { env, runInDurableObject, SELF } from "cloudflare:test";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AWAY, type Names, QUIET } from "./book";

const ROOT = "orbstow-share.workers.dev";
const at = (name: string) => `https://${name}.${ROOT}`;
const ANNA = { target: "orbstow-share.anna-account.workers.dev", front: "a".repeat(43) };
const BERT = { target: "orbstow-share.bert-account.workers.dev", front: "b".repeat(43) };

/** Everything outside: users' services, which know their own proof, and Cloudflare. */
let seen: { method: string; url: string; headers: Headers }[] = [];
let away = new Set<string>();
let broken = false;
/** A kind of request that Cloudflare does not carry out, or "throws". */
let stuck = "";
beforeEach(async () => {
  await inBook((b) => b.sql.exec("DELETE FROM names; DELETE FROM doors"));
  seen = [];
  away = new Set();
  broken = false;
  stuck = "";
  vi.stubGlobal("fetch", async (to: string, init: RequestInit = {}) => {
    const url = new URL(to);
    const headers = new Headers(init.headers);
    seen.push({ method: init.method ?? "GET", url: to, headers });
    if (url.host === "api.cloudflare.com") {
      expect(headers.get("authorization")).toBe("Bearer test-token");
      if (stuck === "throws") throw new Error("no connection");
      if (stuck === init.method) return Response.json({}, { status: 500 });
      return Response.json({}, { status: broken ? 500 : 200 });
    }
    if (away.has(url.host)) return new Response(null, { status: 404 });
    const owner = [ANNA, BERT].find((o) => o.target === url.host);
    if (!owner) return new Response(null, { status: url.host === "orbstow-share.settled.workers.dev" ? 200 : 404 });
    if (url.pathname === "/name-check") return new Response(null, { status: headers.get("x-orbstow-front") === owner.front ? 204 : 404 });
    return new Response(`${init.method} ${url.pathname}${url.search}`);
  });
});
afterEach(() => vi.unstubAllGlobals());

let ip = 0;
async function ask(method: string, name: string, body?: unknown, q = "") {
  // Each request from another place, because of the limit.
  const headers = { "cf-connecting-ip": `198.51.100.${++ip}` };
  const r = await SELF.fetch(`${at("names")}/names/${name}${q}`, { method, headers, ...(body ? { body: JSON.stringify(body) } : {}) });
  return { status: r.status, ...(await r.json<{ state?: string; target?: string }>()) };
}
const doors = () => seen.filter((s) => s.url.includes("api.cloudflare.com")).map((s) => `${s.method} ${s.url.split("/scripts/")[1]}`);
const inBook = <T>(f: (b: Names) => T) => runInDurableObject(env.NAMES.getByName("all"), (b: Names) => f(b));

it("gives a free name to a service that proves itself", async () => {
  expect(await ask("GET", "anna")).toMatchObject({ state: "free" });
  expect(await ask("PUT", "anna", { ...ANNA, front: BERT.front })).toMatchObject({ status: 403 });
  expect(await ask("PUT", "anna", ANNA)).toMatchObject({ status: 200, state: "yours" });
  expect(doors()).toEqual(["PUT anna", "POST anna/subdomain"]);
  expect(await ask("GET", "anna")).toMatchObject({ state: "taken", target: ANNA.target });
  // Once more changes nothing, and nobody else gets it.
  expect(await ask("PUT", "anna", ANNA)).toMatchObject({ status: 200 });
  expect(doors()).toHaveLength(2);
  expect(await ask("PUT", "anna", BERT)).toMatchObject({ status: 409, state: "taken" });
  expect(await ask("DELETE", "anna", BERT)).toMatchObject({ status: 403 });
});

it("refuses names that mislead, and places that are no service", async () => {
  for (const name of ["ab", "-anna", "anna-", "a--b", "x".repeat(31), "Anna", "a_b"]) expect(await ask("GET", name), name).toMatchObject({ state: "invalid" });
  for (const name of ["telegram", "login", "names"]) {
    expect(await ask("GET", name)).toMatchObject({ state: "taken" });
    expect(await ask("PUT", name, ANNA)).toMatchObject({ status: 409 });
  }
  for (const target of ["evil.test", "orbstow-share.a.workers.dev.evil.test", "other.anna.workers.dev", "orbstow-share.a.workers.dev/x", ROOT])
    expect(await ask("PUT", "anna", { ...ANNA, target }), target).toMatchObject({ status: 400 });
});

it("keeps a name that is the address of somebody's service", async () => {
  expect(await ask("GET", "settled")).toMatchObject({ state: "taken" });
  expect(await ask("PUT", "settled", ANNA)).toMatchObject({ status: 409 });
  expect(await ask("GET", "settled", undefined, "?for=orbstow-share.settled.workers.dev")).toMatchObject({ state: "free" });
});

it("leads visitors on, with what is known about them, but not to what belongs to the PCs", async () => {
  await ask("PUT", "anna", ANNA);
  const r = await SELF.fetch(`${at("anna")}/s/abc?x=1`, { headers: { "cf-connecting-ip": "203.0.113.7", "x-orbstow-front": "mine", "x-orbstow-visitor": "mine", cookie: "a=b" } });
  expect(await r.text()).toBe("GET /s/abc?x=1");
  const { url, headers } = seen.at(-1)!;
  expect(url).toBe(`https://${ANNA.target}/s/abc?x=1`);
  expect(headers.get("x-orbstow-front")).toBe(ANNA.front);
  expect(headers.get("cookie")).toBe("a=b");
  expect(JSON.parse(decodeURIComponent(headers.get("x-orbstow-visitor")!))).toMatchObject({ name: "anna", origin: at("anna"), ip: "203.0.113.7" });
  for (const path of ["/api/state", "/login", "/pair/abc"]) expect((await SELF.fetch(at("anna") + path)).status).toBe(404);
  expect((await SELF.fetch(at("nobody"))).status).toBe(404);
});

it("ends the old name with a new one, and keeps it for a while", async () => {
  await ask("PUT", "anna", ANNA);
  seen = [];
  expect(await ask("PUT", "anna-b", ANNA)).toMatchObject({ status: 200 });
  expect(doors()).toEqual(["PUT anna-b", "POST anna-b/subdomain", "DELETE anna?force=true"]);
  expect(await ask("PUT", "anna", BERT)).toMatchObject({ status: 409 });
  // Its owner may come back at once, others after some time.
  expect(await ask("PUT", "anna", ANNA)).toMatchObject({ status: 200 });
  expect(await ask("DELETE", "anna", ANNA)).toMatchObject({ status: 200, state: "free" });
  expect(await ask("PUT", "anna", BERT)).toMatchObject({ status: 409 });
  await inBook((b) => b.sql.exec("UPDATE names SET given_up = given_up - ?", QUIET + 1));
  expect(await ask("PUT", "anna", BERT)).toMatchObject({ status: 200 });
});

it("follows a service to its new address", async () => {
  await ask("PUT", "anna", { ...ANNA });
  const front = ANNA.front;
  const before = ANNA.target;
  ANNA.target = "orbstow-share.anna-moved.workers.dev";
  try {
    expect(await ask("PUT", "anna", { target: ANNA.target, front })).toMatchObject({ status: 200 });
    expect(await ask("GET", "anna")).toMatchObject({ target: ANNA.target });
  } finally {
    ANNA.target = before;
  }
});

it("does not keep a name whose door could not be made", async () => {
  broken = true;
  expect(await ask("PUT", "anna", ANNA)).toMatchObject({ status: 502, state: "away" });
  broken = false;
  expect(await ask("GET", "anna")).toMatchObject({ state: "free" });
});

it("frees names of services that stay away", async () => {
  await ask("PUT", "anna", ANNA);
  await ask("PUT", "bert", BERT);
  const night = () => inBook(async (b) => b.toCheck(40)).then(async (list) => {
    for (const { name, target } of list) await inBook((b) => b.checked(name, !away.has(target)));
  });
  away.add(ANNA.target);
  await night();
  expect(await ask("GET", "anna")).toMatchObject({ target: ANNA.target });
  await inBook((b) => b.sql.exec("UPDATE names SET away = away - ? WHERE away IS NOT NULL", AWAY + 1));
  seen = [];
  await night();
  expect(doors()).toEqual(["DELETE anna?force=true"]);
  expect((await SELF.fetch(at("bert"))).status).toBe(200);
  expect(await inBook((b) => [b.find("anna"), b.find("bert")?.target])).toEqual([null, BERT.target]);
});

it("ends the old name at once, also when Cloudflare does not remove its Worker yet", async () => {
  await ask("PUT", "anna", ANNA);
  stuck = "DELETE";
  expect(await ask("PUT", "anna-b", ANNA)).toMatchObject({ status: 200 });
  expect(await inBook((b) => b.find("anna"))).toBeNull();
  stuck = "";
  seen = [];
  await inBook((b) => b.tidy());
  expect(doors()).toEqual(["DELETE anna?force=true"]);
  await inBook((b) => b.tidy());
  expect(doors()).toHaveLength(1);
});

it("takes back a Worker that was made only in part", async () => {
  for (const how of ["POST", "throws"]) {
    stuck = how;
    expect(await ask("PUT", "anna", ANNA)).toMatchObject({ status: 502, state: "away" });
    stuck = "";
    expect(await ask("GET", "anna")).toMatchObject({ state: "free" });
  }
  seen = [];
  expect(await ask("PUT", "anna", ANNA)).toMatchObject({ state: "yours" });
  expect(doors()).toEqual(["PUT anna", "POST anna/subdomain"]);
});

it("leaves one name when two PCs choose at the same moment", async () => {
  await Promise.all([ask("PUT", "anna", ANNA), ask("PUT", "anna-b", ANNA)]);
  const all = await inBook((b) => b.sql.exec("SELECT name FROM names WHERE given_up IS NULL").toArray());
  const open = await inBook((b) => b.sql.exec("SELECT name FROM doors WHERE ready = 1").toArray());
  expect(all).toHaveLength(1);
  expect(open).toEqual(all);
});

it("slows down who asks too often", async () => {
  const headers = { "cf-connecting-ip": "192.0.2.1" };
  const all = [];
  for (let n = 0; n < 25; n++) all.push((await SELF.fetch(`${at("names")}/names/free-one`, { headers })).status);
  expect(all.at(-1)).toBe(429);
});
