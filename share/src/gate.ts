// Knows all links and decides who gets in. One object with a small database.
import { DurableObject } from "cloudflare:workers";
import { checkPassword, hashPassword, same, sign, typeOf } from "./http";
import type { Item, LinkInput, LinkState, Part, Shown } from "./types";

const DAY = 86_400_000;
const PASS_MS = 12 * 3_600_000;
const PAIR_MS = 10 * 60_000;
const TRIES = 8;
const TRIES_MS = 15 * 60_000;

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
export type Access = { items: Item[]; name: string; limited: boolean } | { refused: "gone" | "password" | "used-up" | "view-only" };

const today = (now: number) => new Date(now).toISOString().slice(0, 10);

export class Gate extends DurableObject<Env> {
  sql = this.ctx.storage.sql;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS links (
        token TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, open INTEGER NOT NULL, expires INTEGER, max_downloads INTEGER,
        view_only INTEGER NOT NULL, password TEXT, source TEXT NOT NULL, created INTEGER NOT NULL,
        opens INTEGER NOT NULL DEFAULT 0, downloads INTEGER NOT NULL DEFAULT 0, last_opened INTEGER) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS items (
        token TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, parts TEXT NOT NULL, origin TEXT NOT NULL, playable TEXT,
        PRIMARY KEY (token, path)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS days (token TEXT NOT NULL, day TEXT NOT NULL, opens INTEGER NOT NULL, PRIMARY KEY (token, day)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS tries (token TEXT NOT NULL, who TEXT NOT NULL, count INTEGER NOT NULL, since INTEGER NOT NULL, PRIMARY KEY (token, who)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS pairs (room TEXT PRIMARY KEY, offer TEXT NOT NULL, answer TEXT, until INTEGER NOT NULL) WITHOUT ROWID;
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
  }

  remove(token: string): void {
    for (const t of ["links", "items", "days", "tries"]) this.sql.exec(`DELETE FROM ${t} WHERE token = ?`, token);
  }

  /** Once a day. Ended links stay in the app's list until the app removes the copies on Telegram. */
  clean(): void {
    this.sql.exec("DELETE FROM days WHERE day < ?", today(Date.now() - 90 * DAY));
    this.sql.exec("DELETE FROM tries WHERE since < ?", Date.now() - TRIES_MS);
    this.sql.exec("DELETE FROM pairs WHERE until < ?", Date.now());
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
    return this.sql.exec("UPDATE pairs SET answer = ? WHERE room = ? AND until > ?", answer, room, Date.now()).rowsWritten > 0;
  }

  endPair(room: string): void {
    this.sql.exec("DELETE FROM pairs WHERE room = ?", room);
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

  async show(token: string, pass: string | undefined, firstVisit: boolean): Promise<Shown> {
    const r = this.#row(token);
    const ended = this.#ended(r);
    if (ended || !r) return { state: ended ?? "gone" };
    if (!(await this.#knows(r, pass))) return { state: "password" };
    const items = this.items(token);
    const ready = items.filter((i) => i.parts.length || !i.size);
    if (r.kind === "file" && !items.length) return { state: "gone" };
    if (items.length && !ready.length) return { state: "soon", name: r.name };
    if (firstVisit) {
      const now = Date.now();
      this.sql.exec("UPDATE links SET opens = opens + 1, last_opened = ? WHERE token = ?", now, token);
      this.sql.exec("INSERT INTO days VALUES (?, ?, 1) ON CONFLICT DO UPDATE SET opens = opens + 1", token, today(now));
    }
    return {
      state: "open",
      kind: r.kind,
      name: r.name,
      viewOnly: !!r.view_only,
      limited: r.max_downloads !== null,
      expires: r.expires,
      items: ready.map((i) => ({ path: i.path, size: i.size, mtime: i.mtime, type: typeOf(i.path), playable: !!i.playable })),
    };
  }

  /** The name for previews in chats. Nothing for protected links. */
  title(token: string): string | null {
    const r = this.#row(token);
    return !r || this.#ended(r) || r.password !== null ? null : r.name;
  }

  async unlock(token: string, password: string, who: string): Promise<{ pass: string; seconds: number } | Shown> {
    const r = this.#row(token);
    const ended = this.#ended(r);
    if (ended || !r) return { state: ended ?? "gone" };
    const now = Date.now();
    // Counted before checking, so many guesses at the same moment do not help.
    const count = (w: string) =>
      this.sql
        .exec<{ count: number; since: number }>(
          `INSERT INTO tries VALUES (?1, ?2, 1, ?3) ON CONFLICT DO UPDATE SET
             count = CASE WHEN since < ?4 THEN 1 ELSE count + 1 END, since = CASE WHEN since < ?4 THEN ?3 ELSE since END
           RETURNING count, since`,
          token, w, now, now - TRIES_MS,
        )
        .one();
    const [mine, all] = [count(who), count("*")];
    if (mine.count > TRIES || all.count > TRIES * 10) {
      const since = mine.count > TRIES ? mine.since : all.since;
      return { state: "password", wait: Math.ceil((since + TRIES_MS - now) / 1000) };
    }
    if (r.password !== null && !(await checkPassword(password, r.password))) return { state: "password", wrong: true };
    this.sql.exec("DELETE FROM tries WHERE token = ? AND who = ?", token, who);
    return { pass: await this.#pass(r, now + PASS_MS), seconds: PASS_MS / 1000 };
  }

  /** May this visitor read this now? A download is counted here. */
  async access(token: string, path: string | null, pass: string | undefined, how: How): Promise<Access> {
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
      if (!this.sql.exec(q, token).toArray().length) return { refused: "used-up" };
    }
    return { items, name: r.name, limited };
  }
}
