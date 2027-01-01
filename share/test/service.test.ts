import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { Item, LinkInput, LinkState } from "../src/types";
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
    expect((await info(folder)).items).toHaveLength(1);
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
