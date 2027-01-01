// The list of names, and who has them.
import { DurableObject } from "cloudflare:workers";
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

  /** Writes the name down for this owner. Also tells which names the same service had before. */
  take(name: string, o: Owner): { old: string[]; isNew: boolean } | "taken" | "full" {
    const r = this.#row(name);
    const mine = r && (r.target === o.target || r.front === o.front);
    if (r && !mine && this.state(name) === "taken") return "taken";
    const old = this.sql
      .exec<{ name: string }>("SELECT name FROM names WHERE target = ? AND name <> ? AND given_up IS NULL", o.target, name)
      .toArray()
      .map((x) => x.name);
    const used = this.sql.exec<{ n: number }>("SELECT count(*) AS n FROM names WHERE given_up IS NULL AND name <> ?", name).one().n;
    if (used - old.length >= MOST) return "full";
    const isNew = !mine || r.given_up !== null;
    this.sql.exec("INSERT OR REPLACE INTO names VALUES (?, ?, ?, NULL, ?, NULL)", name, o.target, o.front, Date.now());
    return { old, isNew };
  }

  giveUp(name: string): void {
    this.sql.exec("UPDATE names SET given_up = ? WHERE name = ?", Date.now(), name);
  }

  /** As if it had never been taken. */
  drop(name: string): void {
    this.sql.exec("DELETE FROM names WHERE name = ?", name);
  }

  /** Those that were not looked at for the longest time. */
  toCheck(n: number): (Owner & { name: string })[] {
    this.sql.exec("DELETE FROM names WHERE given_up < ?", Date.now() - QUIET);
    return this.sql.exec<Owner & { name: string } & Record<string, SqlStorageValue>>("SELECT name, target, front FROM names WHERE given_up IS NULL ORDER BY checked LIMIT ?", n).toArray();
  }

  /** Returns whether its service has been away for so long that the name ends. */
  checked(name: string, there: boolean): boolean {
    const now = Date.now();
    this.sql.exec("UPDATE names SET checked = ?1, away = CASE WHEN ?2 THEN NULL ELSE coalesce(away, ?1) END WHERE name = ?3", now, there ? 1 : 0, name);
    const r = this.#row(name);
    return !!r?.away && r.away < now - AWAY;
  }
}
