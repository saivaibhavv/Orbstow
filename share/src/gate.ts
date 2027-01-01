// Knows all links and decides who gets in. One object with a small database.
import { DurableObject } from "cloudflare:workers";
import { checkPassword, hashPassword, same, sign, sum, typeOf } from "./http";
import type { Facts, Item, LinkInput, LinkState, Part, Progress, Shown, Visit } from "./types";
import { forgetTries, forgive, nameless, TRIES_TABLE, tryOnce } from "./tries";
import { newId } from "./visitors";

const DAY = 86_400_000;
const PASS_MS = 12 * 3_600_000;
const PAIR_MS = 10 * 60_000;
/** Codes that sign in another PC: how long one works, wrong tries, and how many are sent. */
const CODE_MS = 10 * 60_000;
const CODE_TRIES = 5;
const CODES = { hour: 3, day: 10 };
/** Open pages of one link that are told about changes. Others see them after a refresh. */
const WATCHERS = 2_000;
/** Visits that are kept for a link, for how long, and what one of them can note. */
const VISITS = 1_000;
const VISITS_MS = 90 * DAY;
const VISITS_SHOWN = 200;
const NOTES = 500;
/** A report that is older says nothing any more. */
const PROGRESS_MS = 30_000;
/** How often pages of a link with a password are told to ask for the progress. */
const HINT_MS = 10_000;

type Row = {
  token: string;
  kind: "file" | "folder";
  name: string;
  open: number;
  expires: number | null;
  max_downloads: number | null;
  view_only: number;
  password: string | null;
  source: string;
  created: number;
  opens: number;
  downloads: number;
  last_opened: number | null;
};

/** `resume` continues a download that was already counted. */
export type How = "view" | "download" | "resume";
export type Who = { visit: string | null; device: string; facts: Facts };
/** What an open page has told about itself. */
type Here = { visit: string; since: number; notes: number };
export type Access = { items: Item[]; name: string; limited: boolean } | { refused: "gone" | "password" | "used-up" | "view-only" };

const today = (now: number) => new Date(now).toISOString().slice(0, 10);

/** A short name for a text, for everything that is not about security. */
export function short(text: string): string {
  let [a, b] = [0xdeadbeef, 0x41c6ce57];
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    a = Math.imul(a ^ c, 2654435761);
    b = Math.imul(b ^ c, 1597334677);
  }
  return ((b >>> 0) * 2 ** 20 + (a >>> 12)).toString(36);
}

/** The mark of connections from PCs. No link has such a short one. */
const PC = "pc";

export class Gate extends DurableObject<Env> {
  sql = this.ctx.storage.sql;
  /** Only in memory: the app reports again in a moment. */
  #progress = new Map<string, Progress & { at: number }>();
  #hinted = new Map<string, number>();
  /** What the PCs hear in a moment. */
  #news = new Set<string>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    // Answered without waking this object, so open pages cost nothing.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS links (
        token TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, open INTEGER NOT NULL, expires INTEGER, max_downloads INTEGER,
        view_only INTEGER NOT NULL, password TEXT, source TEXT NOT NULL, created INTEGER NOT NULL,
        opens INTEGER NOT NULL DEFAULT 0, downloads INTEGER NOT NULL DEFAULT 0, last_opened INTEGER) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS items (
        token TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, parts TEXT NOT NULL, origin TEXT NOT NULL, playable TEXT,
        PRIMARY KEY (token, path)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS days (token TEXT NOT NULL, day TEXT NOT NULL, opens INTEGER NOT NULL, PRIMARY KEY (token, day)) WITHOUT ROWID;
      ${TRIES_TABLE}
      CREATE TABLE IF NOT EXISTS pairs (room TEXT PRIMARY KEY, offer TEXT NOT NULL, answer TEXT, until INTEGER NOT NULL) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS visits (
        id TEXT PRIMARY KEY, token TEXT NOT NULL, device TEXT NOT NULL, at INTEGER NOT NULL, last INTEGER NOT NULL, spent INTEGER NOT NULL DEFAULT 0,
        facts TEXT NOT NULL) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS visits_of ON visits (token, at);
      CREATE TABLE IF NOT EXISTS seen (
        visit TEXT NOT NULL, path TEXT NOT NULL, opened INTEGER NOT NULL, downloads INTEGER NOT NULL, at INTEGER NOT NULL,
        PRIMARY KEY (visit, path)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS owner (one INTEGER PRIMARY KEY CHECK (one = 1), chat INTEGER NOT NULL, setup TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS codes (at INTEGER PRIMARY KEY, mark TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, used INTEGER NOT NULL DEFAULT 0);
    `);
  }

  #row(token: string): Row | undefined {
    return this.sql.exec<Row>("SELECT * FROM links WHERE token = ?", token).toArray()[0];
  }

  // ── For the app ───────────────────────────────────────────────────────────

  list(): LinkState[] {
    const days = new Map<string, Record<string, number>>();
    for (const d of this.sql.exec<{ token: string; day: string; opens: number }>("SELECT * FROM days WHERE day > ?", today(Date.now() - 30 * DAY))) {
      const of = days.get(d.token) ?? {};
      of[d.day] = d.opens;
      days.set(d.token, of);
    }
    const q = `SELECT l.*, COUNT(i.path) AS files, COALESCE(SUM(i.size), 0) AS size, COALESCE(SUM(i.size > 0 AND i.parts = '[]'), 0) AS waiting
      FROM links l LEFT JOIN items i ON i.token = l.token GROUP BY l.token ORDER BY l.created DESC`;
    return [...this.sql.exec<Row & { files: number; size: number; waiting: number }>(q)].map((r) => ({
      token: r.token,
      kind: r.kind,
      name: r.name,
      open: !!r.open,
      expires: r.expires,
      maxDownloads: r.max_downloads,
      viewOnly: !!r.view_only,
      hasPassword: r.password !== null,
      source: r.source,
      created: r.created,
      opens: r.opens,
      downloads: r.downloads,
      lastOpened: r.last_opened,
      files: r.files,
      waiting: r.waiting,
      size: r.size,
      days: days.get(r.token) ?? {},
      watching: this.ctx.getWebSockets(r.token).length,
    }));
  }

  items(token: string): Item[] {
    const q = "SELECT path, size, mtime, parts, origin, playable FROM items WHERE token = ?";
    const rows = this.sql.exec<{ path: string; size: number; mtime: number; parts: string; origin: string; playable: string | null }>(q, token);
    return [...rows].map(({ path, size, mtime, parts, origin, playable }) => ({
      ...{ path, size, mtime, parts: JSON.parse(parts), from: origin },
      ...(playable ? { playable: JSON.parse(playable) } : {}),
    }));
  }

  /** Every message that a link needs, as `channel:message`. The app deletes other copies. */
  used(): string[] {
    const rows = this.sql.exec<{ parts: string; playable: string | null }>("SELECT parts, playable FROM items");
    const all = [...rows].flatMap((r) => [...(JSON.parse(r.parts) as Part[]), ...(r.playable ? (JSON.parse(r.playable) as { parts: Part[] }).parts : [])]);
    return [...new Set(all.map((p) => `${p.c}:${p.m}`))];
  }

  async put(token: string, l: LinkInput): Promise<void> {
    const old = this.#row(token);
    const password = l.password === undefined ? (old?.password ?? null) : l.password ? await hashPassword(l.password) : null;
    this.ctx.storage.transactionSync(() => {
      this.sql.exec(
        `INSERT INTO links (token, kind, name, open, expires, max_downloads, view_only, password, source, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (token) DO UPDATE SET kind = ?2, name = ?3, open = ?4, expires = ?5, max_downloads = ?6, view_only = ?7, password = ?8, source = ?9`,
        token, l.kind, l.name, l.open ? 1 : 0, l.expires, l.maxDownloads, l.viewOnly ? 1 : 0, password, l.source, Date.now(),
      );
      // A new limit counts from now on.
      if (old && old.max_downloads !== l.maxDownloads) this.sql.exec("UPDATE links SET downloads = 0 WHERE token = ?", token);
      this.sql.exec("DELETE FROM items WHERE token = ?", token);
      for (const i of l.open ? l.items : []) {
        this.sql.exec("INSERT INTO items VALUES (?, ?, ?, ?, ?, ?, ?)", token, i.path, i.size, i.mtime, JSON.stringify(i.parts), i.from, i.playable ? JSON.stringify(i.playable) : null);
      }
      this.sql.exec("DELETE FROM tries WHERE token = ?", token);
    });
    this.#tell(token);
    this.#call("links");
  }

  remove(token: string): void {
    this.sql.exec("DELETE FROM seen WHERE visit IN (SELECT id FROM visits WHERE token = ?)", token);
    for (const t of ["links", "items", "days", "tries", "visits"]) this.sql.exec(`DELETE FROM ${t} WHERE token = ?`, token);
    this.#tell(token);
    this.#call("links");
  }

  /** Once a day. Ended links stay in the app's list until the app removes the copies on Telegram. */
  clean(): void {
    this.sql.exec("DELETE FROM days WHERE day < ?", today(Date.now() - 90 * DAY));
    forgetTries(this.sql);
    this.sql.exec("DELETE FROM pairs WHERE until < ?", Date.now());
    this.sql.exec("DELETE FROM visits WHERE at < ?", Date.now() - VISITS_MS);
    this.sql.exec("DELETE FROM visits WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY token ORDER BY at DESC) AS n FROM visits) WHERE n > ?)", VISITS);
    this.sql.exec("DELETE FROM seen WHERE visit NOT IN (SELECT id FROM visits)");
  }

  // ── Visits ────────────────────────────────────────────────────────────────

  /** The newest visits of a link. */
  visits(token: string): Visit[] {
    const now = Date.now();
    const open = new Map<string, number>();
    for (const ws of this.ctx.getWebSockets(token)) {
      const here = ws.deserializeAttachment() as Here | null;
      if (here) open.set(here.visit, Math.min(here.since, open.get(here.visit) ?? now));
    }
    const q = "SELECT * FROM visits WHERE token = ? ORDER BY at DESC LIMIT ?";
    return [...this.sql.exec<{ id: string; device: string; at: number; last: number; spent: number; facts: string }>(q, token, VISITS_SHOWN)].map((v) => {
      const since = open.get(v.id);
      const files = this.sql.exec<Visit["files"][number]>("SELECT path, opened, downloads, at FROM seen WHERE visit = ? ORDER BY at DESC LIMIT 50", v.id).toArray();
      const spent = Math.min(v.spent + (since === undefined ? 0 : now - since), now - v.at);
      return { ...(JSON.parse(v.facts) as Facts), id: v.id, device: v.device, at: v.at, last: since === undefined ? v.last : now, spent, here: since !== undefined, files };
    });
  }

  #isVisit(token: string, id: string | null): id is string {
    return !!id && this.sql.exec("SELECT 1 FROM visits WHERE id = ? AND token = ?", id, token).toArray().length > 0;
  }

  #begin(token: string, who: Who): string {
    const [id, now] = [newId(), Date.now()];
    this.sql.exec("INSERT INTO visits VALUES (?, ?, ?, ?, ?, 0, ?)", id, token, who.device, now, now, JSON.stringify(who.facts));
    this.#call("visits");
    return id;
  }

  #note(visit: string, path: string, what: "opened" | "downloads"): void {
    const now = Date.now();
    this.sql.exec(`INSERT INTO seen VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO UPDATE SET ${what} = ${what} + 1, at = ?5`, visit, path, what === "opened" ? 1 : 0, what === "downloads" ? 1 : 0, now);
    this.sql.exec("UPDATE visits SET last = ? WHERE id = ?", now, visit);
    this.#call("visits");
  }

  // ── Messages between two PCs of the user ──────────────────────────────────
  // Locked with a code that this service never sees.

  offer(room: string, offer: string): void {
    this.sql.exec("DELETE FROM pairs WHERE until < ?", Date.now());
    this.sql.exec("INSERT OR REPLACE INTO pairs VALUES (?, ?, NULL, ?)", room, offer, Date.now() + PAIR_MS);
  }

  pair(room: string): { offer: string; answer: string | null } | undefined {
    return this.sql.exec<{ offer: string; answer: string | null }>("SELECT offer, answer FROM pairs WHERE room = ? AND until > ?", room, Date.now()).toArray()[0];
  }

  answer(room: string, answer: string): boolean {
    const there = this.sql.exec("UPDATE pairs SET answer = ? WHERE room = ? AND until > ?", answer, room, Date.now()).rowsWritten > 0;
    if (there) this.#call("pair");
    return there;
  }

  endPair(room: string): void {
    this.sql.exec("DELETE FROM pairs WHERE room = ?", room);
  }

  // ── A code for the owner's Telegram chat ──────────────────────────────────

  /**
   * `setup` is locked with the key of this service. `replaces` is the checksum of the one it was made from, or `null`
   * for none. Two PCs that save at the same moment must not undo each other, so only the first of them wins.
   */
  async setOwner(chat: number, setup: string, replaces?: string | null): Promise<boolean> {
    if (replaces !== undefined) {
      const old = this.setup();
      const mark = old === null ? null : await sum(old);
      if (mark !== replaces || this.setup() !== old) return false;
    }
    this.sql.exec("INSERT OR REPLACE INTO owner VALUES (1, ?, ?)", chat, setup);
    return true;
  }

  /** The owner went to another Cloudflare account. The links here end with that. */
  forgetOwner(): void {
    this.sql.exec("DELETE FROM owner");
    this.sql.exec("UPDATE codes SET used = 1");
    const open = this.sql.exec<{ token: string }>("SELECT token FROM links WHERE open = 1").toArray();
    this.sql.exec("UPDATE links SET open = 0");
    this.sql.exec("DELETE FROM items");
    for (const { token } of open) this.#tell(token);
  }

  /** The user's name in the address, if they have taken one. All PCs show it. */
  ownName(): string | null {
    return this.ctx.storage.kv.get<string>("name") ?? null;
  }

  setOwnName(name: string | null): void {
    if (name === null) this.ctx.storage.kv.delete("name");
    else this.ctx.storage.kv.put("name", name);
    this.#call("links");
  }

  ownerChat(): number | null {
    return this.sql.exec<{ chat: number }>("SELECT chat FROM owner").toArray()[0]?.chat ?? null;
  }

  setup(): string | null {
    return this.sql.exec<{ setup: string }>("SELECT setup FROM owner").toArray()[0]?.setup ?? null;
  }

  /** A new code ends the one before. */
  async newCode(): Promise<{ chat: number; code: string } | "nobody" | "too-many"> {
    const code = String(crypto.getRandomValues(new Uint32Array(1))[0]! % 1e8).padStart(8, "0");
    const mark = await sign(this.env.KEY, `code\n${code}`);
    const now = Date.now();
    const owner = this.sql.exec<{ chat: number }>("SELECT chat FROM owner").toArray()[0];
    if (!owner) return "nobody";
    this.sql.exec("DELETE FROM codes WHERE at < ?", now - DAY);
    const sent = this.sql.exec<{ hour: number; day: number }>("SELECT COALESCE(SUM(at > ?), 0) AS hour, COUNT(*) AS day FROM codes", now - 3_600_000).one();
    if (sent.hour >= CODES.hour || sent.day >= CODES.day) return "too-many";
    this.sql.exec("UPDATE codes SET used = 1");
    this.sql.exec("INSERT OR REPLACE INTO codes (at, mark) VALUES (?, ?)", now, mark);
    return { chat: owner.chat, code };
  }

  /** What the other PC needs, once for each code. */
  async redeem(code: string): Promise<string | null> {
    const mark = await sign(this.env.KEY, `code\n${code}`);
    // Counted before checking, so many guesses at the same moment do not help.
    const q = "UPDATE codes SET tries = tries + 1 WHERE used = 0 AND at > ? AND tries < ? RETURNING at, mark";
    const [asked] = this.sql.exec<{ at: number; mark: string }>(q, Date.now() - CODE_MS, CODE_TRIES).toArray();
    if (!asked || !(await same(mark, asked.mark))) return null;
    const won = this.sql.exec("UPDATE codes SET used = 1 WHERE at = ? AND used = 0", asked.at).rowsWritten > 0;
    return won ? this.setup() : null;
  }

  // ── Open pages ────────────────────────────────────────────────────────────

  /** A page or a PC that wants to know about changes. It learns only that there is one, and asks again. */
  async fetch(req: Request): Promise<Response> {
    const { pathname } = new URL(req.url);
    const token = pathname === "/pc" ? PC : pathname.split("/")[2]!;
    if (this.ctx.getWebSockets(token).length >= WATCHERS) return new Response(null, { status: 503 });
    const { 0: theirs, 1: ours } = new WebSocketPair();
    this.ctx.acceptWebSocket(ours, [token]);
    return new Response(null, { status: 101, webSocket: theirs });
  }

  /** A page says which visit it belongs to and which file it shows. */
  webSocketMessage(ws: WebSocket, text: string | ArrayBuffer): void {
    const token = this.ctx.getTags(ws)[0]!;
    if (token === PC) return; // PCs only listen.
    let said: { visit?: unknown; file?: unknown } | null = null;
    try {
      if (typeof text === "string" && text.length < 5_000) said = JSON.parse(text);
    } catch {
      // Not from our page.
    }
    let before = ws.deserializeAttachment() as Here | null;
    const notes = (before?.notes ?? 0) + 1;
    const visit = said?.visit ?? before?.visit;
    if (!said || notes > NOTES || typeof visit !== "string" || !this.#isVisit(token, visit)) return ws.close(1008);
    if (before && before.visit !== visit) {
      // The page was open for so long that a new visit has begun.
      this.webSocketClose(ws);
      before = null;
    }
    ws.serializeAttachment({ visit, since: before?.since ?? Date.now(), notes } satisfies Here);
    if (!before) this.#call("visits");
    const { file } = said;
    if (typeof file === "string" && this.sql.exec("SELECT 1 FROM items WHERE token = ? AND path = ?", token, file).toArray().length) this.#note(visit, file, "opened");
  }

  webSocketClose(ws: WebSocket): void {
    const here = ws.deserializeAttachment() as Here | null;
    if (!here) return;
    ws.serializeAttachment(null);
    this.#call("visits");
    const now = Date.now();
    // Two tabs of one visit count once: the one that stays goes on from where the first began.
    for (const other of this.ctx.getWebSockets(this.ctx.getTags(ws)[0]!)) {
      const its = other === ws ? null : (other.deserializeAttachment() as Here | null);
      if (its?.visit !== here.visit) continue;
      other.serializeAttachment({ ...its, since: Math.min(its.since, here.since) } satisfies Here);
      this.sql.exec("UPDATE visits SET last = ? WHERE id = ?", now, here.visit);
      return;
    }
    this.sql.exec("UPDATE visits SET spent = spent + ?, last = ? WHERE id = ?", now - here.since, now, here.visit);
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws);
  }

  /** The app is sending a file that visitors wait for. Returns how many pages are open. */
  report(token: string, p: Progress): number {
    const now = Date.now();
    this.#progress.set(token, { ...p, at: now });
    if (this.#row(token)?.password == null) return this.#tell(token, JSON.stringify(p));
    // Names and sizes are behind the password. These pages ask, and that is where it is checked.
    if (now - (this.#hinted.get(token) ?? 0) < HINT_MS) return this.ctx.getWebSockets(token).length;
    this.#hinted.set(token, now);
    return this.#tell(token);
  }

  #reported(token: string): Progress | null {
    const p = this.#progress.get(token);
    return p && Date.now() - p.at < PROGRESS_MS ? { path: p.path, done: p.done, total: p.total } : null;
  }

  /** Tells the PCs, so that none of them has to ask again and again. Several changes of one moment are one message. */
  #call(what: "links" | "visits" | "pair"): void {
    if (!this.#news.size) {
      setTimeout(() => {
        for (const n of this.#news) this.#tell(PC, n);
        this.#news.clear();
      }, 200);
    }
    this.#news.add(what);
  }

  #tell(token: string, what = "changed"): number {
    const open = this.ctx.getWebSockets(token);
    for (const ws of open) {
      try {
        ws.send(what);
      } catch {
        // It is closing.
      }
    }
    return open.length;
  }

  // ── For visitors ──────────────────────────────────────────────────────────

  #ended(r: Row | undefined): "gone" | "expired" | "used-up" | null {
    if (!r?.open) return "gone";
    if (r.expires !== null && r.expires <= Date.now()) return "expired";
    return r.max_downloads !== null && r.downloads >= r.max_downloads ? "used-up" : null;
  }

  /** Proof that the password was right. Changing the password ends it. */
  async #pass(r: Row, until: number): Promise<string> {
    return `${until}.${await sign(this.env.KEY, `${r.token}\n${r.password}\n${until}`)}`;
  }

  async #knows(r: Row, pass: string | undefined): Promise<boolean> {
    if (r.password === null) return true;
    const until = Number(pass?.split(".")[0]);
    return !!pass && until > Date.now() && same(pass, await this.#pass(r, until));
  }

  async show(token: string, pass: string | undefined, who: Who): Promise<Shown> {
    const r = this.#row(token);
    const ended = this.#ended(r);
    if (ended || !r) return { state: ended ?? "gone" };
    if (!(await this.#knows(r, pass))) return { state: "password" };
    const items = this.items(token);
    const progress = this.#reported(token);
    const isReady = (i: Item) => i.parts.length > 0 || !i.size;
    if (r.kind === "file") {
      const [only] = items;
      if (!only) return { state: "gone" };
      if (!isReady(only)) return { state: "soon", name: r.name, size: only.size, type: typeOf(only.path), progress };
    }
    let { visit } = who;
    if (!this.#isVisit(token, visit)) {
      const now = Date.now();
      visit = this.#begin(token, who);
      this.sql.exec("UPDATE links SET opens = opens + 1, last_opened = ? WHERE token = ?", now, token);
      this.sql.exec("INSERT INTO days VALUES (?, ?, 1) ON CONFLICT DO UPDATE SET opens = opens + 1", token, today(now));
    }
    return {
      state: "open",
      visit,
      kind: r.kind,
      name: r.name,
      viewOnly: !!r.view_only,
      limited: r.max_downloads !== null,
      expires: r.expires,
      progress: items.every(isReady) ? null : progress,
      items: items.map((i) => ({
        ...{ path: i.path, size: i.size, mtime: i.mtime, type: typeOf(i.path), playable: !!i.playable },
        version: `${i.mtime.toString(36)}-${short(JSON.stringify(i.parts.map((p) => [p.c, p.m])))}`,
        ready: isReady(i),
      })),
    };
  }

  /** The name for previews in chats. Nothing for protected links. */
  title(token: string): string | null {
    const r = this.#row(token);
    return !r || this.#ended(r) || r.password !== null ? null : r.name;
  }

  async unlock(token: string, password: string, address: string): Promise<{ pass: string; seconds: number } | Shown> {
    const who = await nameless(this.env.KEY, address);
    const r = this.#row(token);
    const ended = this.#ended(r);
    if (ended || !r) return { state: ended ?? "gone" };
    const wait = tryOnce(this.sql, token, who);
    if (wait) return { state: "password", wait };
    if (r.password !== null && !(await checkPassword(password, r.password))) return { state: "password", wrong: true };
    forgive(this.sql, token, who);
    return { pass: await this.#pass(r, Date.now() + PASS_MS), seconds: PASS_MS / 1000 };
  }

  /** May this visitor read this now? A download is counted here. */
  async access(token: string, path: string | null, pass: string | undefined, how: How, who: Who): Promise<Access> {
    const r = this.#row(token);
    const ended = this.#ended(r);
    if (ended || !r) return { refused: ended === "used-up" ? "used-up" : "gone" };
    if (!(await this.#knows(r, pass))) return { refused: "password" };
    if (how !== "view" && r.view_only) return { refused: "view-only" };
    const limited = r.max_downloads !== null;
    if (limited && how !== "download") return { refused: "view-only" };
    // Without a path: everything, as one archive.
    const items = this.items(token).filter((i) => (path === null || i.path === path) && (i.parts.length || !i.size));
    if (!items.length) return { refused: "gone" };
    if (how === "download") {
      const q = "UPDATE links SET downloads = downloads + 1 WHERE token = ? AND (max_downloads IS NULL OR downloads < max_downloads) RETURNING downloads";
      const [now] = this.sql.exec<{ downloads: number }>(q, token).toArray();
      if (!now) return { refused: "used-up" };
      if (now.downloads === r.max_downloads) this.#tell(token);
      // Programs download without opening the page first.
      this.#note(this.#isVisit(token, who.visit) ? who.visit : this.#begin(token, who), path ?? "", "downloads");
    }
    return { items, name: r.name, limited };
  }
}
