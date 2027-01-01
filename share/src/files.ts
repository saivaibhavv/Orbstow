// The page with all files of the user, behind a password. Holds what the drives looked like when a PC last said so,
// and the changes made on the page since then. A PC carries them out and sends the new state.
import { DurableObject } from "cloudflare:workers";
import { short } from "./gate";
import { checkPassword, hashPassword, same, sign } from "./http";
import { inTrash, keyOf, nameOf, Refused, TRASH, Tree, type Body, type Node, type Op } from "./tree";
import { forgetTries, forgive, nameless, TRIES_TABLE, tryOnce } from "./tries";
import type { DriveInput, DriveShown, Entry, Facts, Home, Item, Part, SignIn } from "./types";
import { newId } from "./visitors";

const DAY = 86_400_000;
export const PASS_MS = 12 * 3_600_000;
const KEEP_MS = 30 * DAY;
/** One row of the database holds 2 MB, and a character up to 4 bytes of it. */
const ROW = 400_000;
/** The PC that carries out changes, until another one may. */
const LEASE_MS = 90_000;
/** A page was used a moment ago, so PCs ask more often. */
const ACTIVE_MS = 3 * 60_000;
/** An open page that nobody touches is not worth a question every few seconds. */
const WATCHED_MS = 30 * 60_000;
const BEHIND_MS = 10 * 60_000;
/** No PC has the drive any more. */
const DRIVE_MS = 45 * DAY;
const PAGE = "page";
const PC = "pc";
const SIGN_INS = 200;
const FOUND = 300;
const WAITING = 5_000;
const ZIP = 5_000;
/** Entries kept in memory for one drive. */
const LOADED = 150_000;

type Drive = { tag: string; label: string; color: string | null; encrypted: number; home: string | null; at: number; op: number; rooms: string; sum: string; seen: number; lease: string | null; until: number };
/** A message of an upload that is not finished. */
export type Posted = Part & { up: string };
export type Wish =
  | { do: "mkdir"; path: string }
  | { do: "rename"; from: string; to: string }
  | { do: "move" | "copy"; from: string; to: string }
  | { do: "delete"; path: string }
  | { do: "restore"; path: string };
type Answer<T> = T | { error: string };

const answer = <T>(f: () => T): Answer<T> => {
  try {
    return f();
  } catch (e) {
    if (e instanceof Refused) return { error: e.message };
    throw e;
  }
};

export class Files extends DurableObject<Env> {
  sql = this.ctx.storage.sql;
  #trees = new Map<string, Tree>();
  #active = 0;
  /** When the PCs last heard that somebody is here. */
  #told = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS drives (
        tag TEXT PRIMARY KEY, label TEXT NOT NULL, color TEXT, encrypted INTEGER NOT NULL, home TEXT, at INTEGER NOT NULL, op INTEGER NOT NULL,
        rooms TEXT NOT NULL, sum TEXT NOT NULL, seen INTEGER NOT NULL, lease TEXT, until INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS holders (device TEXT NOT NULL, tag TEXT NOT NULL, PRIMARY KEY (device, tag)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS dirs (tag TEXT NOT NULL, key TEXT NOT NULL, hash TEXT NOT NULL, PRIMARY KEY (tag, key)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS bodies (hash TEXT NOT NULL, n INTEGER NOT NULL, data TEXT NOT NULL, names TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (hash, n)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS ops (id INTEGER PRIMARY KEY, tag TEXT NOT NULL, op TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS notes (at INTEGER PRIMARY KEY, text TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS posted (up TEXT NOT NULL, n INTEGER NOT NULL, c TEXT NOT NULL, m INTEGER NOT NULL, size INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (up, n)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS finished (up TEXT PRIMARY KEY, path TEXT NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS visits (id TEXT PRIMARY KEY, at INTEGER NOT NULL, last INTEGER NOT NULL, until INTEGER NOT NULL, uploads INTEGER NOT NULL DEFAULT 0, facts TEXT NOT NULL) WITHOUT ROWID;
      ${TRIES_TABLE}
    `);
  }

  #setting(name: string): string | null {
    return this.sql.exec<{ value: string }>("SELECT value FROM settings WHERE name = ?", name).toArray()[0]?.value ?? null;
  }

  #drive(tag: string): Drive | undefined {
    return this.sql.exec<Drive>("SELECT * FROM drives WHERE tag = ?", tag).toArray()[0];
  }

  // ── For the app ───────────────────────────────────────────────────────────

  isOn(): boolean {
    return this.#setting("password") !== null;
  }

  /** Turns the page on, or changes the password. Everybody has to sign in again. */
  async setPassword(password: string): Promise<void> {
    const hash = await hashPassword(password);
    this.sql.exec("INSERT OR REPLACE INTO settings VALUES ('password', ?)", hash);
    this.sql.exec("DELETE FROM tries");
    if (this.#isClosing()) {
      // The PCs send everything again. What they still have to do stays.
      this.sql.exec("DELETE FROM settings WHERE name = 'closing'");
      this.sql.exec("UPDATE drives SET sum = '', at = 0");
    }
    this.endSessions();
  }

  endSessions(): void {
    this.sql.exec("UPDATE visits SET until = 0");
    this.#send(PC, "visits");
    this.#tell();
    this.#call();
  }

  /** Nobody gets in any more. Nothing about the drives stays here, once the PCs have made all changes. */
  turnOff(): void {
    for (const t of ["settings", "dirs", "bodies", "notes", "visits", "tries"]) this.sql.exec(`DELETE FROM ${t}`);
    this.sql.exec("INSERT INTO settings VALUES ('closing', ?)", String(Date.now()));
    this.#trees.clear();
    this.#close();
    this.#tell();
    this.#call();
  }

  /** The last step, when no change waits for a PC that is still there. */
  #close(): void {
    const q = "SELECT 1 FROM ops o JOIN drives d ON d.tag = o.tag WHERE o.id > d.op AND o.tag IN (SELECT tag FROM holders) LIMIT 1";
    if (!this.#isClosing() || this.sql.exec(q).toArray().length) return;
    for (const t of ["settings", "drives", "holders", "ops"]) this.sql.exec(`DELETE FROM ${t}`);
  }

  #isClosing(): boolean {
    return this.#setting("closing") !== null;
  }

  /** A PC has made the changes up to this one, and the page is off. */
  done(tag: string, op: number): void {
    if (!this.#isClosing()) return;
    this.sql.exec("DELETE FROM ops WHERE tag = ? AND id <= ?", tag, op);
    this.#close();
  }

  signIns(): SignIn[] {
    const now = Date.now();
    const q = "SELECT * FROM visits ORDER BY at DESC LIMIT 50";
    return [...this.sql.exec<{ id: string; at: number; last: number; until: number; uploads: number; facts: string }>(q)].map((v) => ({
      ...(JSON.parse(v.facts) as Facts),
      ...{ id: v.id, at: v.at, last: v.last, uploads: v.uploads, active: v.until > now },
    }));
  }

  /**
   * A PC asks what there is to do. `tags` are the drives it has. Changes go to one PC at a time,
   * because two that carry out the same ones could make two copies. `all` has also the drives that
   * are not open there at the moment.
   */
  poll(device: string, tags: string[], all = tags) {
    const now = Date.now();
    this.#checkBot();
    if (this.isOn() || this.#isClosing()) this.#hold(device, new Set(all));
    this.#close();
    let waiting = false;
    const drives: Record<string, { at: number; op: number; sum: string; rooms: Record<string, string>; ops: [number, Op][] }> = {};
    for (const tag of tags) {
      const d = this.#drive(tag);
      if (!d) continue;
      if (now - d.seen > DAY) this.sql.exec("UPDATE drives SET seen = ? WHERE tag = ?", now, tag);
      let ops = this.#ops(d).slice(0, 200);
      if (ops.length) {
        waiting = true;
        if (d.lease !== device && d.until > now) ops = [];
        else if (d.lease !== device || d.until - now < LEASE_MS / 2) this.sql.exec("UPDATE drives SET lease = ?, until = ? WHERE tag = ?", device, now + LEASE_MS, tag);
      }
      drives[tag] = { at: d.at, op: d.op, sum: d.sum, rooms: JSON.parse(d.rooms), ops };
    }
    const active = now - this.#active < ACTIVE_MS || (this.ctx.getWebSockets(PAGE).length > 0 && now - this.#lastSeen() < WATCHED_MS);
    return { on: this.isOn(), closing: this.#isClosing(), bot: this.#bot(), active, waiting, drives };
  }

  #bot(): string {
    return String((JSON.parse(this.env.ACCESS) as { username?: string }).username);
  }

  /** A new bot has to be let into the channels first, whatever the PCs did for the one before. */
  #checkBot(): void {
    const bot = this.#bot();
    const before = this.#setting("bot");
    if (before === bot || !this.isOn()) return;
    if (before !== null) this.sql.exec("UPDATE drives SET rooms = '{}', sum = ''");
    this.sql.exec("INSERT OR REPLACE INTO settings VALUES ('bot', ?)", bot);
  }

  /** A drive that the user has removed from every PC is no longer shown. Changes that wait for it stay until it is back. */
  #hold(device: string, all: Set<string>): void {
    const was = new Set([...this.sql.exec<{ tag: string }>("SELECT tag FROM holders WHERE device = ?", device)].map((r) => r.tag));
    const added = [...all].filter((t) => !was.has(t));
    const removed = [...was].filter((t) => !all.has(t));
    for (const t of added) this.sql.exec("INSERT INTO holders VALUES (?, ?)", device, t);
    for (const t of removed) this.sql.exec("DELETE FROM holders WHERE device = ? AND tag = ?", device, t);
    if (added.length || removed.length) this.#tell();
  }

  #lastSeen(): number {
    return this.sql.exec<{ last: number | null }>("SELECT MAX(last) AS last FROM visits WHERE until > 0").one().last ?? 0;
  }

  #held(tag: string): boolean {
    return this.sql.exec("SELECT 1 FROM holders WHERE tag = ? LIMIT 1", tag).toArray().length > 0;
  }

  #ops(d: Drive): [number, Op][] {
    return [...this.sql.exec<{ id: number; op: string }>("SELECT id, op FROM ops WHERE tag = ? AND id > ? ORDER BY id", d.tag, d.op)].map((r) => [r.id, JSON.parse(r.op)]);
  }

  /** The new state of a drive. Nothing changes before the content of all its folders is here: `need` names what is missing. */
  putDrive(tag: string, d: DriveInput): { need: string[] } | { stale: true } {
    if (!this.isOn()) return { stale: true };
    const old = this.#drive(tag);
    const now = Date.now();
    // A PC that has slept must not show an older state. One that does not know the last changes yet waits for them, but
    // not forever, because the drive may have been restored from an older backup.
    const behind = (o: Drive) => d.op < o.op && (d.at === o.at || now - o.seen < BEHIND_MS);
    if (old && old.home === d.home && (d.at < old.at || behind(old))) return { stale: true };
    const have = new Set([...this.sql.exec<{ hash: string }>("SELECT DISTINCT hash FROM bodies")].map((r) => r.hash));
    const need = [...new Set(Object.values(d.dirs))].filter((h) => !have.has(h));
    if (need.length) return { need };
    this.ctx.storage.transactionSync(() => {
      const was = new Map([...this.sql.exec<{ key: string; hash: string }>("SELECT key, hash FROM dirs WHERE tag = ?", tag)].map((r) => [r.key, r.hash]));
      for (const [key, hash] of Object.entries(d.dirs)) if (was.get(key) !== hash) this.sql.exec("INSERT OR REPLACE INTO dirs VALUES (?, ?, ?)", tag, key, hash);
      for (const key of was.keys()) if (!Object.hasOwn(d.dirs, key)) this.sql.exec("DELETE FROM dirs WHERE tag = ? AND key = ?", tag, key);
      this.sql.exec(
        `INSERT INTO drives (tag, label, color, encrypted, home, at, op, rooms, sum, seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT DO UPDATE SET label = ?2, color = ?3, encrypted = ?4, home = ?5, at = ?6, op = MAX(op, ?7), rooms = ?8, sum = ?9, seen = ?10`,
        tag, d.label, d.color, d.encrypted ? 1 : 0, d.home, d.at, d.op, JSON.stringify(d.rooms), d.sum, now,
      );
      this.sql.exec("DELETE FROM ops WHERE tag = ? AND id <= ?", tag, d.op);
      for (const [op, why] of d.failed ?? []) this.sql.exec("INSERT OR REPLACE INTO notes VALUES (?, ?)", op, String(why).slice(0, 300));
      // What another PC or drive sends right now is not in use yet.
      this.sql.exec("DELETE FROM bodies WHERE at < ? AND hash NOT IN (SELECT hash FROM dirs)", now - 3_600_000);
    });
    this.#trees.delete(tag);
    this.#tell();
    return { need: [] };
  }

  putBodies(all: Record<string, Body>): void {
    if (!this.isOn()) return;
    const now = Date.now();
    for (const [hash, body] of Object.entries(all)) {
      const data = JSON.stringify(body);
      const names = [...body.d, ...body.f].map(([name]) => keyOf(name)).join("\n");
      for (let n = 0; n * ROW < data.length; n++) {
        this.sql.exec("INSERT OR REPLACE INTO bodies VALUES (?, ?, ?, ?, ?)", hash, n, data.slice(n * ROW, (n + 1) * ROW), names.slice(n * ROW, (n + 1) * ROW), now);
      }
    }
  }

  /** Once a day. Returns the messages of uploads that nobody finished. */
  clean(): Posted[] {
    const now = Date.now();
    forgetTries(this.sql);
    const closing = this.#setting("closing");
    if (closing && Number(closing) < now - 30 * DAY) this.sql.exec("DELETE FROM ops");
    this.#close();
    this.sql.exec("DELETE FROM notes WHERE at < ?", now - 7 * DAY);
    this.sql.exec("DELETE FROM finished WHERE at < ?", now - 2 * DAY);
    this.sql.exec("DELETE FROM visits WHERE at < ? AND until < ?", now - 90 * DAY, now);
    for (const { tag } of this.sql.exec<{ tag: string }>("SELECT tag FROM drives WHERE seen < ?", now - DRIVE_MS).toArray()) {
      for (const t of ["drives", "holders", "dirs", "ops"]) this.sql.exec(`DELETE FROM ${t} WHERE tag = ?`, tag);
      this.#trees.delete(tag);
    }
    return this.sql.exec<Posted & Record<string, SqlStorageValue>>("SELECT up, c, m, size FROM posted WHERE at < ?", now - 2 * DAY).toArray();
  }

  // ── Signing in ────────────────────────────────────────────────────────────

  async #pass(visit: string, until: number): Promise<string> {
    return `${visit}.${until}.${await sign(this.env.KEY, `files\n${visit}\n${until}\n${this.#setting("password")}`)}`;
  }

  /** The visit a pass belongs to. */
  async knows(pass: string | undefined): Promise<string | null> {
    const [visit, until] = pass?.split(".") ?? [];
    if (!visit || !(Number(until) > Date.now()) || !(await same(pass!, await this.#pass(visit, Number(until))))) return null;
    const now = Date.now();
    const v = this.sql.exec<{ last: number }>("SELECT last FROM visits WHERE id = ? AND until > ?", visit, now).toArray()[0];
    if (!v) return null;
    if (now - v.last > 5 * 60_000) this.sql.exec("UPDATE visits SET last = ? WHERE id = ?", now, visit);
    this.#seen();
    return visit;
  }

  async signIn(password: string, address: string, keep: boolean, facts: Facts): Promise<{ pass: string; seconds: number | null } | Home> {
    const who = await nameless(this.env.KEY, address);
    const stored = this.#setting("password");
    if (stored === null) return { state: "off" };
    const wait = tryOnce(this.sql, "files", who);
    if (wait) return { state: "locked", wait };
    if (!(await checkPassword(password, stored)) || this.#setting("password") !== stored) return { state: "locked", wrong: true };
    forgive(this.sql, "files", who);
    const [visit, now] = [newId(), Date.now()];
    const until = now + (keep ? KEEP_MS : PASS_MS);
    this.sql.exec("INSERT INTO visits VALUES (?, ?, ?, ?, 0, ?)", visit, now, now, until, JSON.stringify(facts));
    this.sql.exec("DELETE FROM visits WHERE id IN (SELECT id FROM visits ORDER BY at DESC LIMIT -1 OFFSET ?)", SIGN_INS);
    this.#seen();
    this.#send(PC, "visits");
    return { pass: await this.#pass(visit, until), seconds: keep ? KEEP_MS / 1000 : null };
  }

  signOut(visit: string): void {
    this.sql.exec("UPDATE visits SET until = 0 WHERE id = ?", visit);
    this.#send(PC, "visits");
  }

  // ── The page ──────────────────────────────────────────────────────────────

  /** A page that wants to hear about changes, or a PC that wants to hear about work. Nobody has to ask again and again. */
  async fetch(req: Request): Promise<Response> {
    const kind = new URL(req.url).pathname === "/pc" ? PC : PAGE;
    if (this.ctx.getWebSockets(kind).length >= 200) return new Response(null, { status: 503 });
    const { 0: theirs, 1: ours } = new WebSocketPair();
    this.ctx.acceptWebSocket(ours, [kind]);
    return new Response(null, { status: 101, webSocket: theirs });
  }

  webSocketMessage(ws: WebSocket): void {
    ws.close(1008); // Only "ping", which is answered without waking this object.
  }

  #seen(): void {
    const now = Date.now();
    this.#active = now;
    if (now - this.#told < ACTIVE_MS) return;
    this.#told = now;
    this.#call();
  }

  /** The pages have something to show. */
  #tell(): void {
    this.#send(PAGE, "changed");
  }

  /** The PCs have something to do. */
  #call(): void {
    this.#send(PC, "work");
  }

  #send(to: string, text: string): void {
    for (const ws of this.ctx.getWebSockets(to)) {
      try {
        ws.send(text);
      } catch {
        // It is closing.
      }
    }
  }

  home(): Home {
    if (!this.isOn()) return { state: "off" };
    const q = "SELECT d.*, (SELECT COUNT(*) FROM ops o WHERE o.tag = d.tag) AS waiting FROM drives d WHERE d.tag IN (SELECT tag FROM holders) ORDER BY d.label COLLATE NOCASE";
    const drives: DriveShown[] = [...this.sql.exec<Drive & { waiting: number }>(q)].map((d) => ({
      ...{ id: d.tag, label: d.label, color: d.color, encrypted: !!d.encrypted, waiting: d.waiting },
      open: !d.encrypted && Object.keys(JSON.parse(d.rooms)).length > 0,
    }));
    return { state: "open", drives, notes: this.sql.exec<{ at: number; text: string }>("SELECT at, text FROM notes ORDER BY at").toArray() };
  }

  #body(hash: string): Body {
    const rows = this.sql.exec<{ data: string }>("SELECT data FROM bodies WHERE hash = ? ORDER BY n", hash);
    return JSON.parse([...rows].map((r) => r.data).join("") || '{"d":[],"f":[]}');
  }

  #tree(tag: string): Tree {
    const d = this.#drive(tag);
    if (!d || d.encrypted || !this.#held(tag)) throw new Refused("This drive is no longer here");
    let t = this.#trees.get(tag);
    if (t && t.loaded < LOADED) return t;
    t = new Tree((key) => {
      const r = this.sql.exec<{ hash: string }>("SELECT hash FROM dirs WHERE tag = ? AND key = ?", tag, key).toArray()[0];
      return r ? this.#body(r.hash) : null;
    });
    for (const [, op] of this.#ops(d)) this.#show(t, op);
    this.#trees.set(tag, t);
    return t;
  }

  #show(t: Tree, op: Op) {
    try {
      t.apply(op);
    } catch (e) {
      if (!(e instanceof Refused)) throw e;
    }
  }

  #entry(n: Node): Entry {
    const more = n.was ? { from: n.was[0], deleted: n.was[1] } : {};
    if (n.dir) return { name: n.name, dir: true, mtime: n.mtime, ...more };
    const version = `${n.mtime.toString(36)}-${short(JSON.stringify([n.size, n.parts?.map((p) => [p.c, p.m])]))}`;
    return { name: n.name, size: n.size, mtime: n.mtime, version, ...(n.parts?.length || !n.size ? {} : { closed: n.parts ? "pc" : "soon" }), ...more };
  }

  list(tag: string, path: string): Answer<{ path: string; entries: Entry[] }> {
    return answer(() => {
      const t = this.#tree(tag);
      const at = t.get(path);
      if (!at?.dir) {
        // Without anything in it there is no such folder yet.
        if (keyOf(path) === keyOf(TRASH)) return { path: TRASH, entries: [] };
        throw new Refused("This folder is no longer there");
      }
      const all = [...t.kids(at).values()];
      return { path, entries: all.filter((n) => path !== "/" || !inTrash(`/${n.name}`)).map((n) => this.#entry(n)) };
    });
  }

  find(tag: string, dir: string, text: string): Answer<{ entries: Entry[]; more: boolean }> {
    return answer(() => {
      const words = keyOf(text).split(/\s+/).filter(Boolean);
      const search = (base: string, word: string) => this.#search(tag, base, word);
      const found = this.#tree(tag).find(dir, words, FOUND, search);
      return { entries: found.map((f) => ({ ...this.#entry(f.node), path: f.path })), more: found.length >= FOUND };
    });
  }

  *#search(tag: string, base: string, word: string): Iterable<[string, Body]> {
    const below = base === "/" ? "/" : `${base}/`;
    const q = `SELECT DISTINCT d.key, d.hash FROM dirs d JOIN bodies b ON b.hash = d.hash
      WHERE d.tag = ? AND (d.key = ? OR (d.key >= ? AND d.key < ?)) AND instr(b.names, ?) ORDER BY d.key`;
    // "0" comes right after "/".
    for (const r of this.sql.exec<{ key: string; hash: string }>(q, tag, base, below, `${below.slice(0, -1)}0`, word).toArray()) yield [r.key, this.#body(r.hash)];
  }

  /** One file, or several files and folders for an archive. */
  items(tag: string, paths: string[], archive: boolean): Answer<{ items: Item[]; name: string }> {
    return answer(() => {
      const t = this.#tree(tag);
      const one = archive ? null : t.get(paths[0]!);
      if (!archive && (!one || one.dir)) throw new Refused("This file is no longer there");
      const found = archive ? t.files(paths, ZIP) : [{ path: nameOf(paths[0]!), node: one! }];
      const items = found.filter((f) => f.node.parts?.length || !f.node.size).map(({ path, node: n }) => ({ path, size: n.size, mtime: n.mtime, parts: n.parts ?? [], from: "" }));
      if (!items.length) throw new Refused(archive ? "There is nothing to download in it" : "This file opens only on your PC");
      return { items, name: paths.length === 1 ? nameOf(paths[0]!) : this.#drive(tag)!.label };
    });
  }

  /** Makes the changes here, and notes them for a PC. Stops at the first that does not work. */
  change(tag: string, wishes: Wish[]): Answer<{ paths: string[] }> {
    const paths: string[] = [];
    let refused: string | null = null;
    const r = answer(() => {
      const t = this.#tree(tag);
      for (const w of wishes) {
        try {
          const now = Date.now();
          const op =
            w.do === "mkdir" ? t.mkdir(w.path, now)
            : w.do === "delete" ? t.delete(w.path, now)
            : w.do === "restore" ? t.restore(w.path)
            : w.do === "copy" ? t.copy(w.from, w.to)
            : t.move(w.from, w.to, w.do === "rename");
          this.#note(tag, t, op);
          paths.push("to" in op ? (op.to ?? "") : op.path);
        } catch (e) {
          if (!(e instanceof Refused)) throw e;
          refused ??= e.message;
        }
      }
      return { paths };
    });
    if (paths.length) {
      this.#tell();
      this.#call();
    }
    return refused ? { error: refused } : r;
  }

  #note(tag: string, t: Tree, op: Op) {
    const { n, last } = this.sql.exec<{ n: number; last: number | null }>("SELECT COUNT(*) AS n, MAX(id) AS last FROM ops").one();
    if (n >= WAITING) throw new Refused("Too many changes are waiting. Start Orbstow on one of your PCs first.");
    // Goes up even after this object was emptied or the clock was set back.
    const before = Math.max(last ?? 0, this.sql.exec<{ op: number | null }>("SELECT MAX(op) AS op FROM drives").one().op ?? 0);
    this.sql.exec("INSERT INTO ops VALUES (?, ?, ?)", Math.max(Date.now(), before + 1), tag, JSON.stringify(op));
    this.#show(t, op);
  }

  // ── Uploads ───────────────────────────────────────────────────────────────

  /** The place for a new file and the channel for it. `taken`: the user has to choose what happens to the other file. */
  place(tag: string, path: string, same: "ask" | "keep-both" | "replace"): Answer<{ path: string; replace: boolean; chat: string } | { taken: true }> {
    return answer(() => {
      const to = this.#tree(tag).upload(path, same);
      if (!to) return { taken: true as const };
      const rooms = JSON.parse(this.#drive(tag)!.rooms) as Record<string, string>;
      const [, first, rest] = to.path.split("/");
      // A folder that is new gets its channel from a PC, which then moves the file there.
      const chat = (rest !== undefined ? rooms[`/${keyOf(first!)}`] : undefined) ?? rooms["/"];
      if (!chat) throw new Refused("This drive is not ready yet. Try again in a moment, with Orbstow running on one of your PCs.");
      return { ...to, chat };
    });
  }

  /** The file is complete, or this part of it is there. */
  posted(up: string, n: number): boolean {
    return this.#isDone(up) === true || this.sql.exec("SELECT 1 FROM posted WHERE up = ? AND n = ?", up, n).toArray().length > 0;
  }

  /** True for a complete upload, false for one that was stopped. */
  #isDone(up: string): boolean | null {
    const [f] = this.sql.exec<{ path: string }>("SELECT path FROM finished WHERE up = ?", up).toArray();
    return f ? !!f.path : null;
  }

  /** Notes a message of an upload. False when the upload was stopped meanwhile, and the message is not needed. */
  keep(up: string, n: number, p: Part): boolean {
    // A request that came twice: the file may have this very message, so it must stay.
    const done = this.#isDone(up);
    if (done !== null) return done;
    this.sql.exec("INSERT OR REPLACE INTO posted VALUES (?, ?, ?, ?, ?, ?)", up, n, p.c, p.m, p.size, Date.now());
    return true;
  }

  /** Nothing more is accepted for this upload. Returns the messages it has sent. */
  stop(up: string): Part[] {
    this.sql.exec("INSERT OR IGNORE INTO finished VALUES (?, '', ?)", up, Date.now());
    return this.sql.exec<Part & Record<string, SqlStorageValue>>("SELECT c, m, size FROM posted WHERE up = ?", up).toArray();
  }

  /** These messages are gone. */
  forget(up: string, messages: number[]): void {
    for (const m of messages) this.sql.exec("DELETE FROM posted WHERE up = ? AND m = ?", up, m);
  }

  /** All parts are on Telegram. Returns where the file is now. Asking twice gives the same answer. */
  finish(up: string, tag: string, path: string, replace: boolean, size: number, mtime: number, count: number, visit: string): Answer<{ path: string }> {
    return answer(() => {
      const [done] = this.sql.exec<{ path: string }>("SELECT path FROM finished WHERE up = ?", up).toArray();
      if (done?.path) return done;
      if (done) throw new Refused("This upload was stopped");
      const parts = this.sql.exec<Part & Record<string, SqlStorageValue>>("SELECT c, m, size FROM posted WHERE up = ? ORDER BY n", up).toArray();
      if (parts.length !== count || parts.reduce((n, p) => n + p.size, 0) !== size) throw new Refused("The upload is not complete");
      const t = this.#tree(tag);
      // Somebody else may have taken the name during the upload.
      const to = t.upload(path, replace ? "replace" : "keep-both")!;
      this.#note(tag, t, { do: "add", path: to.path, size, mtime, parts, replace: to.replace, at: Date.now() });
      this.sql.exec("DELETE FROM posted WHERE up = ?", up);
      this.sql.exec("INSERT INTO finished VALUES (?, ?, ?)", up, to.path, Date.now());
      this.sql.exec("UPDATE visits SET uploads = uploads + 1 WHERE id = ?", visit);
      this.#tell();
      this.#call();
      return { path: to.path };
    });
  }
}
