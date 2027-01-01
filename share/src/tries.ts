// Counts wrong passwords, so nobody can guess one.
import { sign } from "./http";

const TRIES = 8;
const TRIES_MS = 15 * 60_000;

export const TRIES_TABLE =
  "CREATE TABLE IF NOT EXISTS tries (token TEXT NOT NULL, who TEXT NOT NULL, count INTEGER NOT NULL, since INTEGER NOT NULL, PRIMARY KEY (token, who)) WITHOUT ROWID;";

/** Who counts as one visitor. With IPv6 that is the whole network, because everybody can use any address in theirs. */
export function network(address: string): string {
  if (!address.includes(":")) return address;
  const [start = [], end = []] = address.split("::").map((s) => s.split(":").filter(Boolean));
  return [...start, ...Array<string>(Math.max(0, 8 - start.length - end.length)).fill("0"), ...end].slice(0, 4).join(":");
}
export const visitor = (req: Request) => network(req.headers.get("cf-connecting-ip") ?? "");

/** Enough to count the tries of one visitor, without keeping the address. */
export const nameless = (key: string, address: string) => sign(key, `try\n${network(address)}`);

/** Counts a try before the password is checked, so many guesses at the same moment do not help. Returns the seconds to wait. */
export function tryOnce(sql: SqlStorage, token: string, who: string): number {
  const now = Date.now();
  const count = (w: string) =>
    sql
      .exec<{ count: number; since: number }>(
        `INSERT INTO tries VALUES (?1, ?2, 1, ?3) ON CONFLICT DO UPDATE SET
           count = CASE WHEN since < ?4 THEN 1 ELSE count + 1 END, since = CASE WHEN since < ?4 THEN ?3 ELSE since END
         RETURNING count, since`,
        token, w, now, now - TRIES_MS,
      )
      .one();
  const wait = (since: number) => Math.ceil((since + TRIES_MS - now) / 1000);
  const mine = count(who);
  // Does not count for the others, or one visitor could lock everybody out.
  if (mine.count > TRIES) return wait(mine.since);
  const all = count("*");
  return all.count > TRIES * 10 ? wait(all.since) : 0;
}

export const forgive = (sql: SqlStorage, token: string, who: string) => void sql.exec("DELETE FROM tries WHERE token = ? AND who = ?", token, who);
export const forgetTries = (sql: SqlStorage) => void sql.exec("DELETE FROM tries WHERE since < ?", Date.now() - TRIES_MS);
