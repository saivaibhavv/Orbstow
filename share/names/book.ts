// The list of names, and who has them.
import { DurableObject } from "cloudflare:workers";
import { closeDoor, openDoor } from "./doors";
import type { Env } from "./worker";

const DAY = 86_400_000;
/** An account may have 100 Workers. Some room is left for changes. */
export const MOST = 95;
/** Others cannot take a name that was given up as long as old links may still lead to it. */
export const QUIET = 30 * DAY;
/** So long a service may be away before its name is free again. */
export const AWAY = 30 * DAY;

export interface Owner {
  /** Where the user's own service is. */
  target: string;
  /** What only that service and the owner's PCs know. It makes visits through this door believable. */
  front: string;
}
type Row = Owner & { name: string; given_up: number | null; checked: number; away: number | null };

export class Names extends DurableObject<Env> {
  sql = this.ctx.storage.sql;
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql.exec(`CREATE TABLE IF NOT EXISTS names (
      name TEXT PRIMARY KEY, target TEXT NOT NULL, front TEXT NOT NULL,
      given_up INTEGER, checked INTEGER NOT NULL, away INTEGER) WITHOUT ROWID`);
    // Workers that exist, or that may exist because something went wrong on the way.
    this.sql.exec("CREATE TABLE IF NOT EXISTS doors (name TEXT PRIMARY KEY, ready INTEGER NOT NULL) WITHOUT ROWID");
  }

  #last: Promise<unknown> = Promise.resolve();
  /** One change after the other, because each takes several steps at Cloudflare. */
  #inTurn<T>(f: () => Promise<T>): Promise<T> {
    const next = this.#last.then(f);
    this.#last = next.catch(() => {});
    return next;
  }

  #row(name: string): Row | undefined {
    return this.sql.exec<Row & Record<string, SqlStorageValue>>("SELECT * FROM names WHERE name = ?", name).toArray()[0];
  }

  find(name: string): Owner | null {
    const r = this.#row(name);
    return r && r.given_up === null ? { target: r.target, front: r.front } : null;
  }

  state(name: string): "taken" | "free" {
    const r = this.#row(name);
    return r && (r.given_up === null || r.given_up > Date.now() - QUIET) ? "taken" : "free";
  }

  /** Gives the name to this owner, instead of the one before. */
  take(name: string, o: Owner): Promise<"yours" | "taken" | "full" | "away"> {
    return this.#inTurn(async () => {
      const old = this.#write(name, o);
      if (typeof old === "string") return old;
      const isReady = this.sql.exec("SELECT 1 FROM doors WHERE name = ? AND ready = 1", name).toArray().length > 0;
      if (!isReady) {
        this.#door(name, false);
        if (!(await openDoor(this.env, name))) {
          this.sql.exec("DELETE FROM names WHERE name = ?", name);
          await this.#close(name);
          return "away";
        }
        this.#door(name, true);
      }
      for (const n of old) await this.#end(n);
      return "yours";
    });
  }

  /** False when it belongs to somebody else. */
  leave(name: string, o: Owner): Promise<boolean> {
    return this.#inTurn(async () => {
      const now = this.find(name);
      if (now && now.target !== o.target && now.front !== o.front) return false;
      if (now) await this.#end(name);
      return true;
    });
  }

  #door(name: string, ready: boolean): void {
    this.sql.exec("INSERT OR REPLACE INTO doors VALUES (?, ?)", name, ready ? 1 : 0);
  }

  /** From now on nobody is led on. The Worker goes too, if need be another day. */
  async #end(name: string): Promise<void> {
    this.sql.exec("UPDATE names SET given_up = ? WHERE name = ?", Date.now(), name);
    await this.#close(name);
  }

  async #close(name: string): Promise<void> {
    this.#door(name, false);
    if (await closeDoor(this.env, name)) this.sql.exec("DELETE FROM doors WHERE name = ?", name);
  }

  /** Workers that should be gone already. */
  tidy(): Promise<void> {
    return this.#inTurn(async () => {
      const q = "SELECT name FROM doors WHERE name NOT IN (SELECT name FROM names WHERE given_up IS NULL) LIMIT 40";
      for (const { name } of this.sql.exec<{ name: string }>(q).toArray()) await this.#close(name);
    });
  }

  /** Writes the name down. Returns the names that the same service had before. */
  #write(name: string, o: Owner): string[] | "taken" | "full" {
    const r = this.#row(name);
    const mine = r && (r.target === o.target || r.front === o.front);
    if (r && !mine && this.state(name) === "taken") return "taken";
    const old = this.sql
      .exec<{ name: string }>("SELECT name FROM names WHERE target = ? AND name <> ? AND given_up IS NULL", o.target, name)
      .toArray()
      .map((x) => x.name);
    const all = "SELECT name FROM names WHERE given_up IS NULL UNION SELECT name FROM doors";
    const used = this.sql.exec<{ n: number }>(`SELECT count(*) AS n FROM (${all}) WHERE name <> ?`, name).one().n;
    if (used - old.length >= MOST) return "full";
    this.sql.exec("INSERT OR REPLACE INTO names VALUES (?, ?, ?, NULL, ?, NULL)", name, o.target, o.front, Date.now());
    return old;
  }

  /** Those that were not looked at for the longest time. */
  toCheck(n: number): (Owner & { name: string })[] {
    this.sql.exec("DELETE FROM names WHERE given_up < ?", Date.now() - QUIET);
    return this.sql.exec<Owner & { name: string } & Record<string, SqlStorageValue>>("SELECT name, target, front FROM names WHERE given_up IS NULL ORDER BY checked LIMIT ?", n).toArray();
  }

  /** Ends a name whose service has been away for too long. */
  checked(name: string, there: boolean): Promise<void> {
    return this.#inTurn(async () => {
      const now = Date.now();
      this.sql.exec("UPDATE names SET checked = ?1, away = CASE WHEN ?2 THEN NULL ELSE coalesce(away, ?1) END WHERE name = ?3", now, there ? 1 : 0, name);
      const r = this.#row(name);
      if (r?.away && r.given_up === null && r.away < now - AWAY) await this.#end(name);
    });
  }
}
