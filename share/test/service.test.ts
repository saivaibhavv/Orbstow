import { SELF } from "cloudflare:test";
import { afterEach, describe, expect, it, vi } from "vitest";
import { frontKey } from "../src/front";
import type { Item, LinkInput, LinkState, Visit } from "../src/types";
import { zip, zipSize } from "../src/zip";
import { content } from "./telegram.fake";

const AT = "https://share.test";
const auth = { authorization: "Bearer test-key" };
const token = () => crypto.randomUUID().replaceAll("-", "");
const size = 1_200_000;
const film: Item = { path: "Film ü 'a'.mp4", size, mtime: 1_700_000_000_000, parts: [{ c: "1", m: 1, size: 700_000 }, { c: "1", m: 2, size: 500_000 }], from: "c9:1,c9:2" };
const whole = () => {
  const out = new Uint8Array(size);
  out.set(content(1, 700_000));
  out.set(content(2, 500_000), 700_000);
  return out;
};

async function share(change: Partial<LinkInput> = {}, t = token()) {
  const l: LinkInput = { kind: "file", name: film.path, open: true, items: [film], expires: null, maxDownloads: null, viewOnly: false, source: "x", ...change };
  const r = await SELF.fetch(`${AT}/api/links/${t}`, { method: "PUT", headers: auth, body: JSON.stringify(l) });
  expect(r.status).toBe(204);
  return t;
}
const info = async (t: string, cookie = "") => {
  const r = await SELF.fetch(`${AT}/s/${t}/info`, { headers: { cookie } });
  return { ...(await r.json<Record<string, any>>()), cookie: r.headers.get("set-cookie") };
};
const get = (t: string, path = film.path, q = "", headers: Record<string, string> = {}, method = "GET") =>
  SELF.fetch(`${AT}/s/${t}/f/${encodeURIComponent(path)}${q}`, { headers, method });
const state = async (t: string) => {
  const r = await SELF.fetch(`${AT}/api/state`, { headers: auth });
  return (await r.json<{ links: LinkState[] }>()).links.find((l) => l.token === t);
};

describe("a visit through the user's name", () => {
  const about = (name: string) => encodeURIComponent(JSON.stringify({ name, origin: "https://anna.names.test", ip: "203.0.113.7", cf: { country: "IN", city: "Pune" } }));
  it("looks as if there were nothing in between", async () => {
    const t = await share();
    const headers = { "x-orbstow-front": await frontKey("test-key", "anna"), "x-orbstow-visitor": about("anna") };
    expect((await SELF.fetch(`${AT}/name-check`, { headers })).status).toBe(204);
    const r = await SELF.fetch(`${AT}/s/${t}/info`, { headers });
    expect(r.status).toBe(200);
    await r.body?.cancel();
    const page = await SELF.fetch(`${AT}/s/${t}`, { headers });
    expect(page.headers.get("content-security-policy")).toContain("wss://anna.names.test");
    await page.body?.cancel();
    const live = (origin: string) => SELF.fetch(`${AT}/s/${t}/live`, { headers: { ...headers, upgrade: "websocket", origin } });
    const ok = await live("https://anna.names.test");
    expect(ok.status).toBe(101);
    ok.webSocket!.accept();
    ok.webSocket!.close();
    expect((await live("https://elsewhere.test")).status).toBe(403);
    const visits = (await (await SELF.fetch(`${AT}/api/links/${t}/visits`, { headers: auth })).json()) as Visit[];
    expect(visits[0]).toMatchObject({ country: "IN", city: "Pune", ip: "203.0.113.x" });
  });
  it("is believed only with the right key", async () => {
    // The PCs make the same one, see `sharing/names.rs`.
    expect(await frontKey("test-key", "anna")).toBe("Ij7OMjaHmCdkrj-QOMkaLFy0zQMfLvfoAxsEi9EECBc");
    for (const front of ["x".repeat(43), await frontKey("test-key", "bert"), await frontKey("other", "anna")]) {
      const r = await SELF.fetch(`${AT}/name-check`, { headers: { "x-orbstow-front": front, "x-orbstow-visitor": about("anna") } });
      expect(r.status).toBe(404);
    }
    expect((await SELF.fetch(`${AT}/name-check`)).status).toBe(404);
  });
  it("is told to all PCs", async () => {
    const set = (name: unknown) => SELF.fetch(`${AT}/api/name`, { method: "PUT", headers: auth, body: JSON.stringify({ name }) });
    const now = async () => ((await (await SELF.fetch(`${AT}/api/state`, { headers: auth })).json()) as { name: string | null }).name;
    expect(await now()).toBe(null);
    expect((await set("anna")).status).toBe(204);
    expect(await now()).toBe("anna");
    expect((await set("a.b")).status).toBe(400);
    expect((await set(null)).status).toBe(204);
    expect(await now()).toBe(null);
  });
});

it("a short trouble of an object is tried again, an overloaded one is left alone", async () => {
  const { patiently } = await import("../src/send");
  const run = async (method: string, e: object, times: number) => {
    let asked = 0;
    const r = await patiently(new Request(AT, { method }), async () => {
      if (++asked <= times) throw Object.assign(new Error("away"), e);
      return new Response("here");
    });
    return [r.status, asked, r.headers.get("retry-after")];
  };
  expect(await run("GET", { retryable: true }, 2)).toEqual([200, 3, null]);
  expect(await run("GET", { retryable: true }, 9)).toEqual([503, 3, "5"]);
  expect(await run("POST", { retryable: true }, 1)).toEqual([503, 1, "5"]);
  expect(await run("GET", { retryable: true, overloaded: true }, 1)).toEqual([503, 1, "30"]);
  expect(await run("GET", {}, 1)).toEqual([503, 1, "5"]);
});

describe("the app's side", () => {
  it("needs the key", async () => {
    for (const headers of [{}, { authorization: "Bearer wrong" }] as Record<string, string>[]) {
      expect((await SELF.fetch(`${AT}/api/state`, { headers })).status).toBe(404);
    }
  });

  it("passes one offer and one answer between two PCs", async () => {
    const room = token();
    const own = (method: string, body?: unknown) => SELF.fetch(`${AT}/api/pair/${room}`, { method, headers: auth, body: body ? JSON.stringify(body) : undefined });
    const other = (method: string, body?: unknown) => SELF.fetch(`${AT}/pair/${room}`, { method, body: body ? JSON.stringify(body) : undefined });
    expect((await other("GET")).status).toBe(404);
    expect((await other("PUT", { answer: "too early" })).status).toBe(404);
    expect((await own("PUT", { offer: "locked" })).status).toBe(204);
    expect(await (await other("GET")).json()).toEqual({ offer: "locked" });
    expect(await (await own("GET")).json()).toEqual({ answer: null });
    expect((await other("PUT", { answer: "request" })).status).toBe(204);
    expect(await (await own("GET")).json()).toEqual({ answer: "request" });
    await own("DELETE");
    expect((await other("GET")).status).toBe(404);
  });

  it("calls connected PCs, so that they need not ask", async () => {
    const live = (headers: Record<string, string>) => SELF.fetch(`${AT}/api/live`, { headers: { ...headers, upgrade: "websocket" } });
    expect((await live({})).status).toBe(404);
    const ws = (await live(auth)).webSocket!;
    const heard: unknown[] = [];
    ws.accept();
    ws.addEventListener("message", (e) => void heard.push(e.data));
    await new Promise((r) => setTimeout(r, 300));
    heard.length = 0; // from the test before
    const t = await share();
    await expect.poll(() => heard).toEqual(["links"]);
    await share({ viewOnly: true }, t);
    await share({ viewOnly: false }, t); // two at once are one call
    await expect.poll(() => heard).toEqual(["links", "links"]);
    await info(t);
    await expect.poll(() => heard.at(-1)).toBe("visits");
    const room = token();
    await SELF.fetch(`${AT}/api/pair/${room}`, { method: "PUT", headers: auth, body: JSON.stringify({ offer: "locked" }) });
    await SELF.fetch(`${AT}/pair/${room}`, { method: "PUT", body: JSON.stringify({ answer: "request" }) });
    await expect.poll(() => heard.at(-1)).toBe("pair");
    ws.send("nonsense");
    await state(t);
    ws.close();
  });

  it("keeps the address and the counters when a link changes", async () => {
    const t = await share({ password: "secret" });
    await info(t);
    await share({ name: "New.mp4", items: [{ ...film, path: "New.mp4" }] }, t);
    expect(await state(t)).toMatchObject({ name: "New.mp4", hasPassword: true, files: 1, size });
    await share({ password: null }, t);
    expect((await state(t))!.hasPassword).toBe(false);
    await SELF.fetch(`${AT}/api/links/${t}`, { method: "DELETE", headers: auth });
    expect(await state(t)).toBeUndefined();
    expect((await info(t)).state).toBe("gone");
  });
});

describe("files that are not ready", () => {
  it("are announced, and appear when the app has prepared them", async () => {
    const t = await share({ items: [{ ...film, parts: [] }] });
    expect(await state(t)).toMatchObject({ files: 1, waiting: 1 });
    expect(await info(t)).toMatchObject({ state: "soon", name: film.path });
    expect((await get(t)).status).toBe(404);
    await share({}, t);
    expect(await state(t)).toMatchObject({ files: 1, waiting: 0 });
    expect((await info(t)).state).toBe("open");

    const folder = await share({ kind: "folder", name: "F", items: [film, { ...film, path: "b.mp4", parts: [] }] });
    expect((await info(folder)).items.map((i: { ready: boolean }) => i.ready)).toEqual([true, false]);
    expect((await get(folder, "b.mp4")).status).toBe(404);
    const deleted = await share({ items: [] });
    expect((await info(deleted)).state).toBe("gone");
  });

  it("only messages of open links are in use", async () => {
    const parts = [{ c: "77", m: 5, size }];
    const t = await share({ items: [{ ...film, parts, playable: { size: 1, parts: [{ c: "77", m: 6, size: 1 }] } }] });
    const used = async () => (await (await SELF.fetch(`${AT}/api/used`, { headers: auth })).json<string[]>()).filter((p) => p.startsWith("77:"));
    expect((await used()).sort()).toEqual(["77:5", "77:6"]);
    const r = await SELF.fetch(`${AT}/api/links/${t}`, { headers: auth });
    expect((await r.json<Item[]>())[0]).toMatchObject({ from: film.from, parts });
    await share({ open: false }, t);
    expect(await used()).toEqual([]);
  });
});

describe("a visitor", () => {
  it("gets the file, whole and in pieces", async () => {
    const t = await share();
    const r = await get(t);
    expect(r.headers.get("content-length")).toBe(String(size));
    expect(r.headers.get("content-type")).toBe("video/mp4");
    expect(r.headers.get("content-disposition")).toBe(`inline; filename="Film _ 'a'.mp4"; filename*=UTF-8''Film%20%C3%BC%20%27a%27.mp4`);
    expect(new Uint8Array(await r.arrayBuffer())).toEqual(whole());
    for (const [range, from, to] of [["bytes=699990-700009", 699_990, 700_010], ["bytes=-5", size - 5, size], ["bytes=1199999-", size - 1, size]] as const) {
      const p = await get(t, film.path, "", { range });
      expect([p.status, p.headers.get("content-range")]).toEqual([206, `bytes ${from}-${to - 1}/${size}`]);
      expect(new Uint8Array(await p.arrayBuffer())).toEqual(whole().subarray(from, to));
    }
    expect((await get(t, film.path, "", { range: `bytes=${size}-` })).status).toBe(416);
    expect((await get(t, "other.mp4")).status).toBe(404);
    const etag = r.headers.get("etag")!;
    expect((await get(t, film.path, "", { "if-none-match": etag })).status).toBe(304);
    expect((await get(t, film.path, "", { range: "bytes=0-1", "if-range": '"old"' })).status).toBe(200);
  });

  it("never mixes two versions of a large file", async () => {
    // Twenty parts, and only the last one is new.
    const parts = Array.from({ length: 20 }, (_, i) => ({ c: `-100123456789${i}`, m: 1000 + i, size: 50_000 }));
    const big = { ...film, size: 1_000_000, parts };
    const t = await share({ items: [big] });
    const old = await get(t);
    const etag = old.headers.get("etag")!;
    const middle = await get(t, film.path, "", { range: "bytes=949990-950009", "if-range": etag });
    expect(middle.status).toBe(206);
    expect(new Uint8Array(await middle.arrayBuffer())).toEqual(new Uint8Array(await old.arrayBuffer()).subarray(949_990, 950_010));
    const last = { ...parts[19]!, m: 5000 };
    await share({ items: [{ ...big, parts: [...parts.slice(0, 19), last] }] }, t);
    const now = await get(t, film.path, "", { range: "bytes=900000-", "if-range": etag });
    expect([now.status, now.headers.get("content-length")]).toEqual([200, "1000000"]);
  });

  it("is counted once an hour, and per download", async () => {
    const t = await share();
    const first = await info(t);
    expect(first.state).toBe("open");
    await info(t, first.cookie!.split(";")[0]);
    await (await get(t, film.path, "?dl=1")).arrayBuffer();
    await (await get(t, film.path, "?dl=1", { range: "bytes=100-" })).arrayBuffer();
    await get(t, film.path, "?dl=1", {}, "HEAD");
    const s = (await state(t))!;
    expect([s.opens, s.downloads, Object.values(s.days)]).toEqual([1, 1, [1]]);
  });

  it("can't pass the download limit", async () => {
    const t = await share({ maxDownloads: 2 });
    expect((await info(t)).limited).toBe(true);
    expect((await get(t)).status).toBe(403);
    const r = await get(t, film.path, "?dl=1", { range: "bytes=5-" });
    expect([r.status, (await r.arrayBuffer()).byteLength]).toEqual([200, size]);
    const more = await Promise.all([1, 2, 3].map(() => get(t, film.path, "?dl=1")));
    expect(more.map((r) => r.status).sort()).toEqual([200, 404, 404]);
    await Promise.all(more.map((r) => r.body?.cancel()));
    expect((await info(t)).state).toBe("used-up");
    await share({ maxDownloads: 3 }, t);
    expect((await info(t)).state).toBe("open");
  });

  it("can only look at a view-only file", async () => {
    const t = await share({ viewOnly: true });
    expect((await get(t, film.path, "?dl=1")).status).toBe(403);
    expect((await SELF.fetch(`${AT}/s/${t}/zip`)).status).toBe(403);
    const r = await get(t, film.path, "", { range: "bytes=0-9" });
    expect(r.status).toBe(206);
    await r.arrayBuffer();
  });

  it("finds ended links closed", async () => {
    expect((await info(await share({ expires: Date.now() - 1 }))).state).toBe("expired");
    const t = await share({ open: false });
    expect((await info(t)).state).toBe("gone");
    expect((await get(t)).status).toBe(404);
    const html = await (await SELF.fetch(`${AT}/s/${t}`)).text();
    expect(html).not.toContain("Film");
  });

  it("needs the password, and can't guess it", async () => {
    const t = await share({ password: "correct horse" });
    expect((await info(t)).state).toBe("password");
    expect((await get(t)).status).toBe(401);
    const unlock = (password: string, ip = "1.1.1.1") =>
      SELF.fetch(`${AT}/s/${t}/unlock`, { method: "POST", body: JSON.stringify({ password }), headers: { "cf-connecting-ip": ip } });
    expect(await (await unlock("wrong")).json()).toEqual({ state: "password", wrong: true });
    const ok = await unlock("correct horse");
    const pass = ok.headers.get("set-cookie")!.split(";")[0]!;
    expect((await info(t, pass)).state).toBe("open");
    expect((await get(t, film.path, "", { cookie: pass, range: "bytes=0-1" })).status).toBe(206);
    expect((await info(t, pass.slice(0, -2) + "xx")).state).toBe("password");
    for (let i = 0; i < 9; i++) await unlock("wrong", "2.2.2.2");
    expect(((await (await unlock("correct horse", "2.2.2.2")).json()) as { wait: number }).wait).toBeGreaterThan(0);
    await share({ password: "another" }, t);
    expect((await info(t, pass)).state).toBe("password");
  });

  it("is told when Telegram no longer has the file", async () => {
    const t = await share({ items: [{ ...film, parts: [{ c: "1", m: 404, size }] }] });
    expect((await get(t)).status).toBe(502);
  });

  it("never gets a page that could run scripts from a shared file", async () => {
    for (const path of ["a.html", "b.svg", "c.js"]) {
      const t = await share({ items: [{ ...film, path }] });
      const r = await get(t, path, "", { range: "bytes=0-9" });
      expect(r.headers.get("content-type")).toMatch(/^(text\/plain|application\/octet-stream)/);
      expect(r.headers.get("content-security-policy")).toContain("sandbox");
      await r.arrayBuffer();
    }
  });
});

describe("an open page", () => {
  const open = async (t: string, origin = AT) => {
    const r = await SELF.fetch(`${AT}/s/${t}/live`, { headers: { upgrade: "websocket", origin } });
    const got: string[] = [];
    r.webSocket?.accept();
    r.webSocket?.addEventListener("message", (e) => void got.push(e.data as string));
    return { status: r.status, ws: r.webSocket!, got };
  };

  it("is told about every change of its link, and of no other", async () => {
    const [t, other] = [await share(), await share()];
    const page = await open(t);
    expect(page.status).toBe(101);
    expect((await state(t))!.watching).toBe(1);
    await share({}, other);
    await share({ viewOnly: true }, t);
    await expect.poll(() => page.got).toEqual(["changed"]);
    const before = (await info(t)).items[0].version;
    await share({ items: [{ ...film, parts: [{ c: "1", m: 9, size }] }] }, t);
    expect((await info(t)).items[0].version).not.toBe(before);
    await SELF.fetch(`${AT}/api/links/${t}`, { method: "DELETE", headers: auth });
    await expect.poll(() => page.got).toHaveLength(3);
    page.ws.send("ping");
    await expect.poll(() => page.got.at(-1)).toBe("pong");
    page.ws.close();
    await expect.poll(async () => (await share({}, t), (await state(t))!.watching)).toBe(0);
  });

  it("sees how far the app is", async () => {
    const t = await share({ items: [{ ...film, parts: [] }] });
    const report = (body: object) => SELF.fetch(`${AT}/api/links/${t}/progress`, { method: "PUT", headers: auth, body: JSON.stringify(body) });
    const step = { path: film.path, done: 5, total: 10 };
    expect((await info(t)).progress).toBeNull();
    const page = await open(t);
    expect(await (await report(step)).json()).toEqual({ watching: 1 });
    await expect.poll(() => page.got.map((m) => JSON.parse(m))).toEqual([step]);
    expect(await info(t)).toMatchObject({ state: "soon", size, type: "video/mp4", progress: step });
    await share({}, t);
    await expect.poll(() => page.got.at(-1)).toBe("changed");
    expect(await info(t)).toMatchObject({ state: "open", progress: null });
    page.ws.close();
  });

  it("does not tell names before the password", async () => {
    const t = await share({ password: "secret", items: [{ ...film, parts: [] }] });
    const page = await open(t);
    const report = () => SELF.fetch(`${AT}/api/links/${t}/progress`, { method: "PUT", headers: auth, body: JSON.stringify({ path: film.path, done: 5, total: 10 }) });
    expect(await (await report()).json()).toEqual({ watching: 1 });
    expect(await (await report()).json()).toEqual({ watching: 1 });
    await expect.poll(() => page.got).toEqual(["changed"]); // and not with every report
    expect(Object.keys(await info(t)).sort()).toEqual(["cookie", "state"]);
    page.ws.close();
  });

  it("gets another version when any part is replaced", async () => {
    const t = await share();
    const before = (await info(t)).items[0].version;
    expect((await info(t)).items[0].version).toBe(before);
    await share({ items: [{ ...film, parts: [film.parts[0]!, { c: "1", m: 9, size: 500_000 }] }] }, t);
    expect((await info(t)).items[0].version).not.toBe(before);
  });

  it("is told when the last allowed download starts", async () => {
    const t = await share({ maxDownloads: 1 });
    const page = await open(t);
    await (await get(t, film.path, "?dl=1")).body?.cancel();
    await expect.poll(() => page.got).toEqual(["changed"]);
    page.ws.close();
  });

  it("is only served to its own address", async () => {
    const t = await share();
    expect((await open(t, "https://elsewhere.test")).status).toBe(403);
    expect((await SELF.fetch(`${AT}/s/${t}/live`)).status).toBe(426);
  });
});

describe("visits", () => {
  const visits = async (t: string) => (await SELF.fetch(`${AT}/api/links/${t}/visits`, { headers: auth })).json<Visit[]>();
  const come = async (t: string, cookie = "", agent = "Phone") => {
    const r = await SELF.fetch(`${AT}/s/${t}/info?screen=1080x2400&model=Pixel%209&from=chat.example`, {
      headers: { cookie, "user-agent": agent, "accept-language": "de-DE,de;q=0.9", "cf-connecting-ip": "203.0.113.77" },
    });
    const cookies = r.headers.getSetCookie().map((c) => c.split(";")[0]!);
    return { ...(await r.json<Record<string, any>>()), cookies };
  };

  it("show the app who came with which device, and what was opened and downloaded", async () => {
    const t = await share();
    const first = await come(t);
    expect(first.visit).toMatch(/^\w{32}$/);
    const again = await come(t, first.cookies.join("; "));
    expect(again.visit).toBe(first.visit);
    const later = await come(t, first.cookies.find((c) => c.startsWith("d_"))!);
    expect(later.visit).not.toBe(first.visit);

    const r = await SELF.fetch(`${AT}/s/${t}/live`, { headers: { upgrade: "websocket", origin: AT } });
    const ws = r.webSocket!;
    ws.accept();
    ws.send(JSON.stringify({ visit: first.visit, file: film.path }));
    ws.send(JSON.stringify({ file: "not in the link" }));
    const mine = async () => (await visits(t)).find((v) => v.id === first.visit)!;
    await expect.poll(async () => (await mine()).here).toBe(true);
    await new Promise((d) => setTimeout(d, 60));
    await (await get(t, film.path, "?dl", { cookie: first.cookies.join("; ") })).arrayBuffer();
    ws.close();
    await expect.poll(async () => (await mine()).here).toBe(false);
    const v = await mine();
    expect(v).toMatchObject({ model: "Pixel 9", agent: "Phone", screen: "1080x2400", from: "chat.example", language: "de-DE", ip: "203.0.113.x" });
    expect(v.spent).toBeGreaterThan(40);
    expect(v.files).toMatchObject([{ path: film.path, opened: 1, downloads: 1 }]);

    const all = await visits(t);
    expect(all).toHaveLength(2);
    expect(new Set(all.map((x) => x.device)).size).toBe(1);
    expect(await state(t)).toMatchObject({ opens: 2, downloads: 1 });
  });

  it("count two tabs of one visitor once, and go on with the next visit", async () => {
    const t = await share();
    const [one, two] = [await come(t), await come(t)];
    const tab = async (visit: string) => {
      const ws = (await SELF.fetch(`${AT}/s/${t}/live`, { headers: { upgrade: "websocket", origin: AT } })).webSocket!;
      ws.accept();
      ws.send(JSON.stringify({ visit }));
      return ws;
    };
    const of = async (id: string) => (await visits(t)).find((v) => v.id === id)!;
    const rest = (ms: number) => new Promise((d) => setTimeout(d, ms));
    const tabs = [await tab(one.visit), await tab(one.visit)];
    await expect.poll(async () => (await of(one.visit)).here).toBe(true);
    await rest(300);
    tabs[0]!.close();
    await rest(50);
    expect((await of(one.visit)).here).toBe(true);
    // The page stayed open until its visit was over.
    tabs[1]!.send(JSON.stringify({ visit: two.visit, file: film.path }));
    await expect.poll(async () => (await of(two.visit)).files.length).toBe(1);
    const first = await of(one.visit);
    expect(first.here).toBe(false);
    expect(first.spent).toBeGreaterThan(290);
    await rest(700);
    expect((await of(one.visit)).spent).toBe(first.spent); // twice the time would show only now
    expect(first.spent).toBeLessThan(600);
    tabs[1]!.close();
  });

  it("count programs that download directly, and go with the link", async () => {
    const t = await share();
    await (await get(t, film.path, "?dl", { "user-agent": "curl/8" })).arrayBuffer();
    expect(await visits(t)).toMatchObject([{ agent: "curl/8", files: [{ downloads: 1, opened: 0 }] }]);
    await SELF.fetch(`${AT}/api/links/${t}`, { method: "DELETE", headers: auth });
    expect(await visits(t)).toEqual([]);
    expect((await SELF.fetch(`${AT}/api/links/${t}/visits`)).status).toBe(404);
  });

  it("cannot be read or changed with the number of another link's visit", async () => {
    const [t, other] = [await share(), await share()];
    const foreign = await come(other);
    const r = await SELF.fetch(`${AT}/s/${t}/live`, { headers: { upgrade: "websocket", origin: AT } });
    const ws = r.webSocket!;
    let closed = false;
    ws.accept();
    ws.addEventListener("close", () => void (closed = true));
    ws.send(JSON.stringify({ visit: foreign.visit, file: film.path }));
    await expect.poll(() => closed).toBe(true);
    expect((await visits(other))[0]!.files).toEqual([]);
    expect((await come(t, `v_${t}=${foreign.visit}`)).visit).not.toBe(foreign.visit);
  });
});

describe("a code in the owner's chat", () => {
  const said: { method: string; body: Record<string, any> }[] = [];
  const real = globalThis.fetch;
  const telegram = () =>
    vi.spyOn(globalThis, "fetch").mockImplementation(async (to, init) => {
      if (!String(to).startsWith("https://api.telegram.org/")) return real(to as RequestInfo, init);
      said.push({ method: String(to).split("/").at(-1)!, body: JSON.parse(init!.body as string) });
      return Response.json({ ok: true });
    });
  afterEach(() => vi.restoreAllMocks());
  const own = () => SELF.fetch(`${AT}/api/owner`, { method: "PUT", headers: auth, body: JSON.stringify({ chat: 42, setup: "locked" }) });
  const ask = () => SELF.fetch(`${AT}/login`, { method: "POST" });
  const enter = (code: string) => SELF.fetch(`${AT}/login`, { method: "PUT", body: JSON.stringify({ code }) });
  const last = () => (said.at(-1)!.body.text as string).match(/(\d{4}) (\d{4})/)!.slice(1).join("");

  it("lets one PC in, and not for guessing", async () => {
    telegram();
    expect((await ask()).status).toBe(404);
    expect((await SELF.fetch(`${AT}/api/owner`, { method: "PUT", body: "{}" })).status).toBe(404);
    const kept = (headers = {}) => SELF.fetch(`${AT}/api/owner`, { headers });
    expect(await (await kept(auth)).json()).toEqual({ setup: null });
    expect(await (await own()).json()).toEqual({ reachable: true });
    expect(await (await kept(auth)).json()).toEqual({ setup: "locked" });
    expect((await kept()).status).toBe(404);
    expect((await ask()).status).toBe(204);
    expect(said.at(-1)).toMatchObject({ method: "sendMessage", body: { chat_id: 42 } });
    const first = last();
    expect((await ask()).status).toBe(204);
    const second = last();
    expect((await enter(first)).status).toBe(404); // the newer one counts
    expect(await (await enter(second)).json()).toEqual({ key: "test-key", setup: "locked" });
    expect((await enter(second)).status).toBe(404);

    expect((await ask()).status).toBe(204);
    const third = last();
    const wrong = third === "00000000" ? "11111111" : "00000000";
    for (let i = 0; i < 5; i++) expect((await enter(wrong)).status).toBe(404);
    expect((await enter(third)).status).toBe(404); // too many wrong ones
    expect((await ask()).status).toBe(429); // three an hour

    expect((await SELF.fetch(`${AT}/api/owner`, { method: "DELETE" })).status).toBe(404);
    expect((await SELF.fetch(`${AT}/api/owner`, { method: "DELETE", headers: auth })).status).toBe(204);
    expect(await (await kept(auth)).json()).toEqual({ setup: null });
    expect((await ask()).status).toBe(404);
  });

  it("lets only the first of two PCs save, and ends the links when the owner leaves", async () => {
    telegram();
    const save = (setup: string, replaces?: string | null) =>
      SELF.fetch(`${AT}/api/owner`, { method: "PUT", headers: auth, body: JSON.stringify({ chat: 42, setup, replaces }) });
    const mark = async (s: string) => [...new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)))].map((b) => b.toString(16).padStart(2, "0")).join("");
    expect((await save("first", "00")).status).toBe(409);
    expect((await save("first", null)).status).toBe(200);
    expect((await save("second", null)).status).toBe(409);
    expect((await save("second", await mark("first"))).status).toBe(200);
    expect((await save("late", await mark("first"))).status).toBe(409);
    expect(await (await SELF.fetch(`${AT}/api/owner`, { headers: auth })).json()).toEqual({ setup: "second" });

    const t = await share();
    expect((await info(t)).state).toBe("open");
    await SELF.fetch(`${AT}/api/owner`, { method: "DELETE", headers: auth });
    expect((await info(t)).state).toBe("gone");
    expect(await state(t)).toMatchObject({ open: false, files: 0 });
  });
});

describe("archives", () => {
  const items: Item[] = [
    { path: "a/Füller.txt", size: 1000, mtime: 1_700_000_000_000, parts: [{ c: "1", m: 3, size: 1000 }], from: "" },
    { path: "empty", size: 0, mtime: 0, parts: [], from: "" },
    film,
  ];

  it("arrive complete and with the promised size", async () => {
    const t = await share({ kind: "folder", name: "Trip", items });
    const r = await SELF.fetch(`${AT}/s/${t}/zip`);
    const got = new Uint8Array(await r.arrayBuffer());
    expect(r.headers.get("content-length")).toBe(String(got.length));
    expect(r.headers.get("content-disposition")).toContain('filename="Trip.zip"');
    expect((await state(t))!.downloads).toBe(1);
  });

  it("announce the right size beyond 4 GB too", async () => {
    const big = [{ ...film, size: 5 * 2 ** 30 }, film];
    let n = 0;
    const fake = zip(big, (i) => new ReadableStream({ start: (c) => (c.enqueue(new Uint8Array(0)), (n += i.size), c.close()) }));
    for await (const p of fake) n += p.length;
    expect(zipSize(big)).toBe(n);
  });
});
