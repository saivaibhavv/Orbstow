import { SELF } from "cloudflare:test";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { frontKey } from "../src/front";
import type { DriveInput, Entry, Home, Ticket } from "../src/types";
import type { Body, Op } from "../src/tree";
import { content, plan, sent } from "./telegram.fake";

const AT = "https://share.test";
const auth = { authorization: "Bearer test-key" };
const TAG = "#td-abc";
const PIECE = 4 * 1024 * 1024;
const D = encodeURIComponent(TAG);

const api = (method: string, path: string, body?: unknown, headers: Record<string, string> = auth) => SELF.fetch(`${AT}/api/web${path}`, { method, headers, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
let pass = "";
let address = 0;
const page = (method: string, path: string, body?: unknown, headers: Record<string, string> = {}) =>
  SELF.fetch(`${AT}/web/${path}`, {
    method,
    headers: { cookie: pass, origin: AT, ...headers },
    ...(body === undefined ? {} : { body: body instanceof Uint8Array || body instanceof FormData ? body : JSON.stringify(body) }),
  });
const signIn = async (password = "correct horse", keep = false, cookie = "") => {
  const r = await page("POST", "in", { password, keep }, { cookie, "cf-connecting-ip": `10.0.0.${address}` });
  const set = r.headers.getSetCookie();
  return { ...(await r.json<Record<string, any>>()), set, pass: set[0]?.split(";")[0] ?? "" };
};
const me = async () => (await page("GET", "me")).json<Home>();
const names = async (p: string) => {
  const r = await (await page("GET", `d/${D}/list?p=${encodeURIComponent(p)}`)).json<{ entries?: Entry[]; error?: string }>();
  return r.entries ? r.entries.map((e) => (e.dir ? `${e.name}/` : e.name)).sort() : r.error;
};
const entry = async (p: string, name: string) => {
  const r = await (await page("GET", `d/${D}/list?p=${encodeURIComponent(p)}`)).json<{ entries: Entry[] }>();
  return r.entries.find((e) => e.name === name)!;
};
const act = async (...wishes: unknown[]) => (await page("POST", `d/${D}/do`, wishes)).json<{ paths?: string[]; error?: string }>();
const poll = async (device = "pc1", drives = [TAG]) => (await api("POST", "/poll", { device, drives })).json<{ on: boolean; active: boolean; drives: Record<string, { at: number; sum: string; ops: [number, Op][] }> }>();

const file = (name: string, m: number, size = 1000): Body["f"][number] => [name, size, 1_700_000_000_000, [["77", m, size]]];
const start: Record<string, Body> = {
  "/": { d: [["Photos", 1], ["Empty", 1], [".Trash", 1]], f: [file("Readme.txt", 1)] },
  "/photos": { d: [["Goa Trip", 1]], f: [file("a.jpg", 2), ["pending.jpg", 5, 1, null], ["from a chat.jpg", 6, 1, []]] },
  "/photos/goa trip": { d: [], f: [file("Sunset.jpg", 3), file("Übung.jpg", 4)] },
  "/empty": { d: [], f: [] },
  "/.trash": { d: [], f: [[...file("old.txt", 9), ["/Photos/old.txt", 5]] as unknown as Body["f"][number]] },
};
const hash = (b: Body) => `h${[...JSON.stringify(b)].reduce((n, c) => (Math.imul(n, 31) + c.charCodeAt(0)) >>> 0, 7).toString(16)}`;
async function put(bodies: Record<string, Body>, more: Partial<DriveInput> = {}) {
  const d: DriveInput = {
    ...{ label: "My Drive", color: "blue", encrypted: false, home: "70", at: 1, op: 0, rooms: { "/": "70", "/photos": "77" } },
    ...{ dirs: Object.fromEntries(Object.entries(bodies).map(([k, b]) => [k, hash(b)])), sum: String(Math.random()) },
    ...more,
  };
  const send = async () => (await api("PUT", `/drives/${D}`, d)).json<{ need?: string[]; stale?: true }>();
  const r = await send();
  if (!r.need?.length) return r;
  await api("PUT", "/bodies", Object.fromEntries(Object.values(bodies).map((b) => [hash(b), b]).filter(([h]) => r.need!.includes(h as string))));
  return send();
}

async function upload(path: string, data: Uint8Array, same?: string, size = data.length) {
  const r = await page("POST", "up", { drive: TAG, path, size, mtime: 1_690_000_000_000, same });
  const t = await r.json<Ticket & { error?: string; taken?: boolean }>();
  if (!r.ok) return t;
  for (const [n, part] of t.parts.entries()) {
    for (let at = 0; at < part; at += t.piece) {
      const r = await page("PUT", `up/${n}/${at}`, data.subarray(at, Math.min(part, at + t.piece)), { "x-ticket": t.ticket, cookie: "" });
      expect(r.status).toBe(204);
    }
    expect((await page("POST", "up/part", { ticket: t.ticket, n })).status).toBe(200);
  }
  return { ...(await (await page("POST", "up/end", { ticket: t.ticket })).json<{ path?: string; error?: string }>()), ticket: t.ticket };
}

beforeEach(async () => {
  pass = "";
  address++; // only so many tries a minute
  await api("DELETE", "");
  await api("PUT", "/done", { drive: TAG, op: Number.MAX_SAFE_INTEGER });
  await api("PUT", "", { password: "correct horse" });
  await poll();
  await put(start);
  pass = (await signIn()).pass;
});

describe("signing in", () => {
  it("needs the password, and nothing is shown before", async () => {
    pass = "";
    expect(await me()).toEqual({ state: "locked" });
    expect(await signIn("wrong one")).toMatchObject({ state: "locked", wrong: true });
    for (const path of [`d/${D}/list?p=/`, `d/${D}/f/Readme.txt`, `d/${D}/find?p=/&q=a`, "live"]) expect((await page("GET", path)).status, path).toBe(401);
    expect((await page("POST", `d/${D}/do`, [{ do: "delete", path: "/Photos" }])).status).toBe(401);
    expect((await page("POST", "up", { drive: TAG, path: "/x", size: 1 })).status).toBe(401);
    const s = await signIn();
    expect(s.set[0]).toMatch(/HttpOnly; SameSite=Strict$/);
    expect(s.set[0]).not.toContain("Max-Age"); // ends with the browser
    expect((await signIn("correct horse", true)).set[0]).toContain("Max-Age=2592000");
    pass = s.pass;
    expect(await me()).toMatchObject({ state: "open", drives: [{ id: TAG, label: "My Drive", open: true, waiting: 0 }] });
    pass = `${s.pass.slice(0, -2)}xx`;
    expect(await me()).toEqual({ state: "locked" });
  });

  it("does not let anybody guess", async () => {
    for (let i = 0; i < 8; i++) await signIn("wrong one");
    expect((await signIn()).wait).toBeGreaterThan(0);
  });

  it("ends for everybody with a new password, and for one with signing out", async () => {
    const other = (await signIn()).pass;
    expect((await page("POST", "out")).status).toBe(204);
    expect(await me()).toEqual({ state: "locked" });
    pass = other;
    expect((await me()).state).toBe("open");
    expect((await api("PUT", "", { password: "short" })).status).toBe(400);
    await api("PUT", "", { password: "another horse" });
    expect((await me()).state).toBe("locked");
    expect((await signIn()).wrong).toBe(true);
    pass = (await signIn("another horse")).pass;
    expect((await me()).state).toBe("open");
    const seen = await (await api("GET", "/visits")).json<{ active: boolean }[]>();
    expect(seen.map((v) => v.active)).toEqual([true, false, false]);
    await api("DELETE", "");
    expect(await me()).toEqual({ state: "off" });
    expect((await poll()).on).toBe(false);
  });

  it("is refused from other sites, and the app needs its key", async () => {
    expect((await page("POST", `d/${D}/do`, [{ do: "delete", path: "/Photos" }], { origin: "https://evil.test" })).status).toBe(403);
    expect((await api("PUT", "", { password: "correct horse" }, {})).status).toBe(404);
    expect((await api("POST", "/poll", { device: "x", drives: [] }, { authorization: "Bearer no" })).status).toBe(404);
  });

  it("tells the owner about an unknown device once", async () => {
    const said: string[] = [];
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation(async (_, init) => (said.push(JSON.parse(String(init?.body)).text ?? ""), new Response("{}")));
    await SELF.fetch(`${AT}/api/owner`, { method: "PUT", headers: auth, body: JSON.stringify({ chat: 42, setup: "locked" }) });
    const s = await signIn();
    await vi.waitFor(() => expect(said.at(-1)).toContain("signed in"));
    const n = said.length;
    expect((await signIn("correct horse", false, s.set[1]!.split(";")[0])).set).toHaveLength(1);
    expect(said).toHaveLength(n);
    spy.mockRestore();
  });
});

describe("the files", () => {
  it("are listed, found and read", async () => {
    expect(await names("/")).toEqual(["Empty/", "Photos/", "Readme.txt"]);
    expect(await names("/photos/GOA trip")).toEqual(["Sunset.jpg", "Übung.jpg"]);
    expect(await names("/Nowhere")).toMatch(/no longer/);
    expect(await entry("/Photos", "pending.jpg")).toMatchObject({ closed: "soon" });
    expect(await entry("/Photos", "from a chat.jpg")).toMatchObject({ closed: "pc" });
    expect(await names("/.Trash")).toEqual(["old.txt"]);
    const find = async (q: string, p = "/") => (await (await page("GET", `d/${D}/find?p=${encodeURIComponent(p)}&q=${encodeURIComponent(q)}`)).json<{ entries: Entry[] }>()).entries.map((e) => e.path);
    expect(await find("SUN")).toEqual(["/Photos/Goa Trip/Sunset.jpg"]);
    expect(await find("übung jpg")).toEqual(["/Photos/Goa Trip/Übung.jpg"]);
    expect(await find("trip")).toEqual(["/Photos/Goa Trip"]);
    expect(await find("old")).toEqual([]); // in the Trash
    await act({ do: "move", from: "/Photos", to: "/Empty/Pictures" });
    expect(await find("sunset")).toEqual(["/Empty/Pictures/Goa Trip/Sunset.jpg"]);

    const r = await page("GET", `d/${D}/f/${encodeURIComponent("Empty/Pictures/a.jpg")}`, undefined, { range: "bytes=10-19" });
    expect([r.status, r.headers.get("content-type")]).toEqual([206, "image/jpeg"]);
    expect(new Uint8Array(await r.arrayBuffer())).toEqual(content(2, 1000).subarray(10, 20));
    const dl = await page("GET", `d/${D}/f/Readme.txt?dl=1`);
    expect(dl.headers.get("content-disposition")).toMatch(/^attachment/);
    await dl.arrayBuffer();
    expect((await page("GET", `d/${D}/f/${encodeURIComponent("Empty/Pictures/pending.jpg")}`)).status).toBe(404);
  });

  it("come as one archive", async () => {
    const form = new FormData();
    form.append("p", "/Photos");
    form.append("p", "/Readme.txt");
    const r = await page("POST", `d/${D}/zip`, form);
    const got = new Uint8Array(await r.arrayBuffer());
    expect(r.headers.get("content-length")).toBe(String(got.length));
    expect(r.headers.get("content-disposition")).toContain("My Drive.zip");
    const text = new TextDecoder().decode(got);
    for (const n of ["Photos/a.jpg", "Photos/Goa Trip/Sunset.jpg", "Readme.txt"]) expect(text).toContain(n);
    expect(text).not.toContain("pending");
  });

  it("of an encrypted drive stay closed", async () => {
    await put({}, { at: 2, encrypted: true, rooms: {} });
    expect(await me()).toMatchObject({ drives: [{ encrypted: true, open: false }] });
    expect(await names("/")).toMatch(/no longer/);
  });
});

describe("changes", () => {
  it("are shown at once and carried out by one PC", async () => {
    expect(await act({ do: "mkdir", path: "/Work" }, { do: "rename", from: "/Readme.txt", to: "/Work/Notes.txt" })).toEqual({ paths: ["/Work", "/Work/Notes.txt"] });
    await act({ do: "copy", from: "/Photos", to: "/Work/Photos" }, { do: "delete", path: "/Photos/a.jpg" }, { do: "delete", path: "/Empty" });
    expect(await names("/")).toEqual(["Photos/", "Work/"]);
    expect(await names("/Work")).toEqual(["Notes.txt", "Photos/"]);
    expect(await names("/Work/Photos")).toEqual(["Goa Trip/", "a.jpg", "from a chat.jpg", "pending.jpg"]);
    expect(await names("/Work/Photos/Goa Trip")).toEqual(["Sunset.jpg", "Übung.jpg"]);
    expect(await names("/Photos")).toEqual(["Goa Trip/", "from a chat.jpg", "pending.jpg"]);
    expect(await entry("/.Trash", "a.jpg")).toMatchObject({ from: "/Photos/a.jpg" });
    expect(await act({ do: "restore", path: "/.Trash/a.jpg" })).toEqual({ paths: ["/Photos/a.jpg"] });
    expect(await act({ do: "restore", path: "/.Trash/old.txt" })).toEqual({ paths: ["/Photos/old.txt"] });
    expect(await names("/.Trash")).toEqual([]);

    expect((await me())).toMatchObject({ drives: [{ waiting: 7 }] });
    const first = (await poll()).drives[TAG]!;
    expect(first.ops.map(([, o]) => o.do)).toEqual(["mkdir", "move", "copy", "delete", "delete", "restore", "restore"]);
    expect(first.ops[1]![1]).toMatchObject({ is: [1000, 1_700_000_000_000, "77:1"] });
    expect((await poll("pc2")).drives[TAG]!.ops).toEqual([]); // the other one is at it
    expect((await poll()).drives[TAG]!.ops).toHaveLength(7);
    expect((await poll()).active).toBe(true);

    // The PC has done the first two and sends the new state. The others are still on top of it.
    const now: Record<string, Body> = {
      ...start,
      "/": { d: [["Photos", 1], ["Empty", 1], [".Trash", 1], ["Work", 1]], f: [] },
      "/work": { d: [], f: [file("Notes.txt", 1)] },
    };
    expect(await put(now, { at: 2, op: first.ops[1]![0], failed: [[first.ops[0]![0], "“x” was changed"]] })).toEqual({ need: [] });
    expect(await me()).toMatchObject({ drives: [{ waiting: 5 }], notes: [{ text: "“x” was changed" }] });
    expect(await names("/Work")).toEqual(["Notes.txt", "Photos/"]);
    expect(await put(start, { at: 1 })).toEqual({ stale: true });
    expect(await names("/")).toEqual(["Photos/", "Work/"]);
  });

  it("that make no sense are refused", async () => {
    const bad: [unknown, RegExp][] = [
      [{ do: "mkdir", path: "/photos" }, /already/],
      [{ do: "mkdir", path: "/a:b" }, /Windows/],
      [{ do: "mkdir", path: "/con.txt" }, /Windows/],
      [{ do: "mkdir", path: "/.Trash/x" }, /Windows/],
      [{ do: "rename", from: "/Readme.txt", to: "/Photos" }, /already/],
      [{ do: "move", from: "/Photos", to: "/Photos/Goa Trip/Photos" }, /inside itself/],
      [{ do: "delete", path: "/gone" }, /no longer/],
      [{ do: "delete", path: "/" }, /no longer/],
      [{ do: "restore", path: "/Readme.txt" }, /Trash/],
    ];
    for (const [w, why] of bad) expect((await act(w)).error, JSON.stringify(w)).toMatch(why);
    for (const w of [{ do: "move", from: "/a/../b", to: "/c" }, { do: "drop", path: "/a" }, { do: "delete" }, null]) expect((await page("POST", `d/${D}/do`, [w])).status).toBe(400);
    expect(await act({ do: "move", from: "/Photos/a.jpg", to: "/Photos/Goa Trip/a.jpg" }, { do: "copy", from: "/Photos/Goa Trip/a.jpg", to: "/Photos/Goa Trip/a.jpg" })).toEqual({
      paths: ["/Photos/Goa Trip/a.jpg", "/Photos/Goa Trip/a (2).jpg"],
    });
    // A name may change only its letters.
    expect(await act({ do: "rename", from: "/Photos", to: "/PHOTOS" })).toEqual({ paths: ["/PHOTOS"] });
    expect(await names("/")).toEqual(["Empty/", "PHOTOS/", "Readme.txt"]);
    expect(await names("/PHOTOS/Goa Trip")).toHaveLength(4);
  });
});

describe("uploads", () => {
  it("go to the channel of the folder and open at once", async () => {
    const data = content(5, 9_000_000);
    const r = await upload("/Photos/New/Film.mp4", data);
    expect(r).toMatchObject({ path: "/Photos/New/Film.mp4" });
    expect(await names("/Photos/New")).toEqual(["Film.mp4"]);
    const got = await page("GET", `d/${D}/f/${encodeURIComponent("Photos/New/Film.mp4")}`);
    expect(new Uint8Array(await got.arrayBuffer())).toEqual(data);
    const [, op] = (await poll()).drives[TAG]!.ops[0]!;
    expect(op).toMatchObject({ do: "add", path: "/Photos/New/Film.mp4", size: data.length, mtime: 1_690_000_000_000, replace: false });
    const [part] = (op as Extract<Op, { do: "add" }>).parts;
    expect(part).toMatchObject({ c: "77", size: data.length });
    expect(sent(part!.c, part!.m)).toMatchObject({ name: "Film.mp4", type: "video/mp4", caption: expect.stringMatching(/^td\|v2\|id=\w+\|enc=0\|part=1\/1\|size=9000000\|total=9000000\|mtime=1690000000000\|path=\/Photos\/New\/Film.mp4$/) });
    // The end was reported, but the answer got lost.
    expect(await (await page("POST", "up/end", { ticket: (r as { ticket: string }).ticket })).json()).toEqual({ path: "/Photos/New/Film.mp4" });
    expect((await poll()).drives[TAG]!.ops).toHaveLength(1);
    expect((await (await api("GET", "/visits")).json<{ uploads: number }[]>())[0]!.uploads).toBe(1);
  });

  it("ask before they replace something", async () => {
    const data = content(1, 10);
    expect(await upload("/Photos/A.JPG", data)).toMatchObject({ taken: true });
    expect(await upload("/Photos/a.jpg", data, "keep-both")).toMatchObject({ path: "/Photos/a (2).jpg" });
    expect(await upload("/Photos/a.jpg", data, "replace")).toMatchObject({ path: "/Photos/a.jpg" });
    expect(await entry("/Photos", "a.jpg")).toMatchObject({ size: 10 });
    expect(await upload("/empty.txt", new Uint8Array(0))).toMatchObject({ path: "/empty.txt" });
    expect((await upload("/Readme.txt/x", data)).error).toMatch(/is a file/);
    expect((await upload("/a?.txt", data)).error).toMatch(/Windows/);
  });

  it("go on after a pause, and leave nothing behind when they are stopped", async () => {
    const t = await (await page("POST", "up", { drive: TAG, path: "/big.bin", size: PIECE + 5 })).json<Ticket>();
    const send = (at: number, n: number, ticket = t.ticket, where = at) => page("PUT", `up/0/${where}`, content(1, n), { "x-ticket": ticket });
    plan.slow = 1;
    const wait = await send(0, PIECE);
    expect([wait.status, wait.headers.get("retry-after")]).toEqual([429, "1"]);
    expect((await send(0, PIECE)).status).toBe(204);
    expect((await send(PIECE, 4)).status).toBe(400); // too short
    expect((await send(0, 5, t.ticket, 7)).status).toBe(400);
    expect((await send(PIECE, 5, `${t.ticket}x`)).status).toBe(400);
    const early = await page("POST", "up/part", { ticket: t.ticket, n: 0 });
    expect([early.status, await early.json()]).toEqual([502, { lost: true }]);
    expect((await (await page("POST", "up/end", { ticket: t.ticket })).json<{ error: string }>()).error).toMatch(/not complete/);
    expect((await send(PIECE, 5)).status).toBe(204);
    expect((await page("POST", "up/part", { ticket: t.ticket, n: 0 })).status).toBe(200);
    expect((await page("POST", "up/stop", { ticket: t.ticket })).status).toBe(204);
    expect((await (await page("POST", "up/end", { ticket: t.ticket })).json<{ error: string }>()).error).toMatch(/stopped/);
    // A part that was on its way when the user stopped is taken back.
    expect((await send(0, PIECE)).status).toBe(204);
    expect((await send(PIECE, 5)).status).toBe(204);
    expect((await page("POST", "up/part", { ticket: t.ticket, n: 0 })).status).toBe(409);
    expect(await names("/")).not.toContain("big.bin");
  });

  it("keep their messages when the same request comes twice", async () => {
    const data = content(1, 10);
    const t = await (await page("POST", "up", { drive: TAG, path: "/twice.bin", size: 10 })).json<Ticket>();
    await page("PUT", "up/0/0", data, { "x-ticket": t.ticket });
    expect((await page("POST", "up/part", { ticket: t.ticket, n: 0 })).status).toBe(200);
    expect((await page("POST", "up/end", { ticket: t.ticket })).status).toBe(200);
    expect((await page("POST", "up/part", { ticket: t.ticket, n: 0 })).status).toBe(200);
    const [, op] = (await poll()).drives[TAG]!.ops.find(([, o]) => o.do === "add" && o.path === "/twice.bin")!;
    const part = (op as Extract<Op, { do: "add" }>).parts[0]!;
    expect(sent(part.c, part.m)?.data).toEqual(data);
  });

  it("work with every name that Windows allows", async () => {
    const long = `/${"a".repeat(236)}.txt`;
    const data = content(1, 10);
    for (const path of ["/x.constructor", "/x.__proto__", long]) expect(await upload(path, data), path).toMatchObject({ path });
    expect(await upload(long, data, "keep-both")).toMatchObject({ path: `/${"a".repeat(232)} (2).txt` });
    // An emoji at the place where the name is shortened goes as a whole, and half of one is no name.
    const smile = `/${"a".repeat(231)}😀xyz.txt`;
    expect(await upload(smile, data)).toMatchObject({ path: smile });
    expect(await upload(smile, data, "keep-both")).toMatchObject({ path: `/${"a".repeat(231)} (2).txt` });
    expect((await page("POST", "up", { drive: TAG, path: "/a\ud83d.txt", size: 10 })).status).toBe(400);
    expect((await page("POST", `d/${D}/do`, [{ do: "mkdir", path: "/a\ud83d" }])).ok).toBe(false);
  });
});

it("turns off at once, but keeps the changes until a PC has made them", async () => {
  await act({ do: "mkdir", path: "/Last" });
  const [[id]] = (await poll()).drives[TAG]!.ops as [[number, Op]];
  await api("DELETE", "");
  expect(await me()).toEqual({ state: "off" });
  const left = await poll();
  expect(left).toMatchObject({ on: false, closing: true, waiting: true });
  expect(left.drives[TAG]!.ops).toHaveLength(1);
  await api("PUT", "/done", { drive: TAG, op: id });
  expect(await poll()).toMatchObject({ on: false, closing: false, drives: {} });

  // Turned on again before that, nothing is lost either, and the PC sends all of its list.
  await api("PUT", "", { password: "correct horse" });
  await poll();
  await put(start);
  pass = (await signIn()).pass;
  await act({ do: "mkdir", path: "/Later" });
  await api("DELETE", "");
  await api("PUT", "", { password: "correct horse" });
  expect(await poll()).toMatchObject({ on: true, closing: false, drives: { [TAG]: { at: 0, sum: "", ops: [[expect.any(Number), { path: "/Later" }]] } } });
});

it("does not show a file that is another one now", async () => {
  await act({ do: "rename", from: "/Readme.txt", to: "/Mine.txt" }, { do: "delete", path: "/Photos/a.jpg" });
  const now = { ...start, "/": { ...start["/"]!, f: [file("Readme.txt", 50, 9)] } };
  expect(await put(now, { at: 2 })).toEqual({ need: [] });
  expect(await names("/")).toEqual(["Empty/", "Photos/", "Readme.txt"]);
  expect(await names("/Photos")).not.toContain("a.jpg");
});

it("waits for a PC that knows the last changes", async () => {
  await act({ do: "mkdir", path: "/New" });
  const [[id]] = (await poll()).drives[TAG]!.ops as [[number, Op]];
  const done = { ...start, "/": { ...start["/"]!, d: [...start["/"]!.d, ["New", 1] as [string, number]] }, "/new": { d: [], f: [] } };
  expect(await put(done, { at: 2, op: id })).toEqual({ need: [] });
  expect(await put(start, { at: 3, op: 0 })).toEqual({ stale: true });
  expect(await names("/")).toContain("New/");
});

it("finds what is in a restored folder", async () => {
  const was = ["/Trip", 5] as [string, number];
  const gone = { "/.trash": { d: [["Trip", 1, was]], f: [] } as unknown as Body, "/.trash/trip": { d: [], f: [file("needle.txt", 8)] } };
  await put({ ...start, ...gone }, { at: 2 });
  await act({ do: "restore", path: "/.Trash/Trip" });
  const r = await (await page("GET", `d/${D}/find?p=/&q=needle`)).json<{ entries: { path: string }[] }>();
  expect(r.entries.map((e) => e.path)).toEqual(["/Trip/needle.txt"]);
});

describe("open pages", () => {
  it("hear about every change", async () => {
    const r = await page("GET", "live", undefined, { upgrade: "websocket" });
    const ws = r.webSocket!;
    const heard: string[] = [];
    ws.accept();
    ws.addEventListener("message", (e) => void heard.push(String(e.data)));
    await act({ do: "mkdir", path: "/X" });
    await vi.waitFor(() => expect(heard).toEqual(["changed"]));
    await put(start, { at: 5 });
    await vi.waitFor(() => expect(heard).toHaveLength(2));
    ws.close();
  });

  it("are served with strict rules", async () => {
    const r = await SELF.fetch(`${AT}/`);
    expect(r.headers.get("content-security-policy")).toContain("frame-ancestors 'none'");
    expect(await r.text()).toContain("<title>Orbstow</title>");
  });
});

it("hides a drive that no PC has any more, and shows it again with its changes", async () => {
  await act({ do: "mkdir", path: "/New" });
  await poll("pc2");
  await poll("pc1", []);
  expect(await me()).toMatchObject({ drives: [{ id: TAG }] }); // pc2 still has it
  await poll("pc2", []);
  expect(await me()).toMatchObject({ drives: [] });
  expect(await names("/")).toBe("This drive is no longer here");
  await poll("pc2");
  expect(await names("/")).toContain("New/");
});

it("locks out only the one who guesses, also with many addresses of one network", async () => {
  const guess = async (ip: string, password = "wrong one") => (await page("POST", "in", { password }, { cookie: "", "cf-connecting-ip": ip })).json<{ state: string; wait?: number }>();
  let locked = 0;
  for (let n = 0; n < 12; n++) if ((await guess(`2001:db8:${address}:1::${n}`)).wait) locked++;
  expect(locked).toBe(4);
  expect(await guess(`2001:db8:${address}:2::1`, "correct horse")).toEqual({ state: "in" });
});

it("leaves no copy of a file in a browser that is not the user's own", async () => {
  await upload("/Note.txt", new TextEncoder().encode("hi"));
  const cache = async () => (await page("GET", `d/${D}/f/Note.txt`)).headers.get("cache-control");
  expect(await cache()).toBe("no-store");
  pass = (await signIn("correct horse", true)).pass;
  expect(await cache()).toBe("private, no-cache");
  expect((await page("POST", "out")).headers.get("clear-site-data")).toBe('"cache"');
});

it("calls the PCs when there is something to do, so that they need not ask", async () => {
  const live = (headers: Record<string, string>) => api("GET", "/live", undefined, { ...headers, upgrade: "websocket" });
  expect((await live({})).status).toBe(404);
  const ws = (await live(auth)).webSocket!;
  ws.accept();
  const heard: unknown[] = [];
  ws.addEventListener("message", (e) => void heard.push(e.data));
  await new Promise((r) => setTimeout(r, 50));
  heard.length = 0; // the sign-in was news too
  await act({ do: "mkdir", path: "/Called" });
  await vi.waitFor(() => expect(heard).toEqual(["work"]));
  expect(await poll()).toMatchObject({ waiting: true });
  await put(start); // what a PC sends is news for the page only
  await poll("pc2");
  expect(heard).toEqual(["work"]);
  ws.close();
});

it("works the same through a name of the user's own", async () => {
  await put(start);
  const origin = "https://anna.names.test";
  const about = encodeURIComponent(JSON.stringify({ name: "anna", origin, ip: "203.0.113.9", cf: {} }));
  const front = { origin, "x-orbstow-front": await frontKey("test-key", "anna"), "x-orbstow-visitor": about, "cf-connecting-ip": "198.51.100.1" };
  const cookie = { cookie: "" };
  expect(await (await page("POST", "in", { password: "not this one", keep: false }, { ...front, ...cookie })).json()).toMatchObject({ wrong: true });
  const r = await page("POST", "in", { password: "correct horse", keep: false }, { ...front, ...cookie });
  expect(r.status).toBe(200);
  cookie.cookie = r.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  const list = await page("GET", `d/${D}/list?p=/Photos`, undefined, { ...front, ...cookie });
  expect(((await list.json()) as { entries: Entry[] }).entries.length).toBe(4);
  const up = await page("POST", "up", { drive: TAG, path: "/Photos/new.bin", size: 3, mtime: 1 }, { ...front, ...cookie });
  expect(up.status).toBe(200);
  const t = await up.json<Ticket>();
  expect((await page("PUT", "up/0/0", new Uint8Array([1, 2, 3]), { ...front, "x-ticket": t.ticket, cookie: "" })).status).toBe(204);
  // A page of somebody else with a name cannot use it.
  expect((await page("POST", "up", { drive: TAG }, { ...front, ...cookie, origin: "https://bert.names.test" })).status).toBe(403);
});
