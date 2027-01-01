// What the page with all files asks the service.
import type { Entry, Home, Ticket } from "../src/types";

/** The password was changed, or the sign-in is over. */
export class SignedOut extends Error {}
/** With words for the user. */
export class Refused extends Error {}
export class Away extends Error {
  constructor(
    readonly seconds = 0,
    message = "No connection. Try again.",
  ) {
    super(message);
  }
}
/** The free requests of the day are used up. Cloudflare counts anew at midnight UTC. */
export class DayOver extends Away {
  constructor() {
    const until = new Date().setUTCHours(24, 0, 0, 0);
    const time = new Date(until).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    // Not all pages come back in the same second.
    super((until - Date.now()) / 1000 + 120 * Math.random(), `The free requests of today are used up. It works again at ${time}.`);
  }
}
/** The service names a time with every refusal of its own. */
export const busy = (after: string | null): Away => (Number(after) ? new Away(Number(after), "Too many requests. Wait a moment.") : new DayOver());

export const at = (drive: string) => `/web/d/${encodeURIComponent(drive)}`;

async function ask(path: string, init?: RequestInit): Promise<Response> {
  const r = await fetch(path, init).catch(() => {
    throw new Away();
  });
  if (r.status === 401) throw new SignedOut("Sign in again");
  if (r.status === 429) throw busy(r.headers.get("retry-after"));
  if (r.status === 409) throw new Refused((await read<{ error?: string }>(r)).error ?? "taken");
  if (r.status >= 500) throw new Away(3);
  if (!r.ok) throw new Refused("This did not work. Load the page again.");
  return r;
}
/** An answer can break off in the middle. Then it is a lost connection like any other. */
const read = <T>(r: Response): Promise<T> =>
  r.json().catch(() => {
    throw new Away();
  });
const post = (path: string, body: unknown) => ask(path, { method: "POST", body: JSON.stringify(body) });

export type Wish = { do: "mkdir" | "delete" | "restore"; path: string } | { do: "rename" | "move" | "copy"; from: string; to: string };

export const web = {
  me: async () => read<Home>(await ask("/web/me")),
  /** A sign-in can be refused without an error. */
  signIn: async (password: string, keep: boolean, about: string) => {
    const r = await fetch(`/web/in${about}`, { method: "POST", body: JSON.stringify({ password, keep }) }).catch(() => {
      throw new Away();
    });
    if (r.status === 429 && !r.headers.get("retry-after")) throw new DayOver();
    if (!r.ok && r.status !== 429) throw new Away();
    if (r.ok) return read<Home | { state: "in" }>(r);
    return r.json().catch(() => ({ state: "locked", wait: 60 })) as Promise<Home>;
  },
  signOut: () => post("/web/out", {}),
  list: async (drive: string, path: string) => (await read<{ entries: Entry[] }>(await ask(`${at(drive)}/list?p=${encodeURIComponent(path)}`))).entries,
  find: async (drive: string, path: string, q: string) => read<{ entries: Entry[]; more: boolean }>(await ask(`${at(drive)}/find?p=${encodeURIComponent(path)}&q=${encodeURIComponent(q)}`)),
  change: async (drive: string, wishes: Wish[]) => (await read<{ paths: string[] }>(await post(`${at(drive)}/do`, wishes))).paths,
  /** `null`: the name is taken. */
  begin: async (what: { drive: string; path: string; size: number; mtime: number; same?: string | undefined }) => {
    try {
      return await read<Ticket>(await post("/web/up", what));
    } catch (e) {
      if (e instanceof Refused && e.message === "taken") return null;
      throw e;
    }
  },
  /** Posts a part whose pieces are all there. `false`: Telegram has lost them. */
  part: async (ticket: string, n: number) => {
    const r = await fetch("/web/up/part", { method: "POST", body: JSON.stringify({ ticket, n }) }).catch(() => {
      throw new Away();
    });
    if (r.status === 502 && ((await r.json().catch(() => ({}))) as { lost?: boolean }).lost) return false;
    if (r.status === 401) throw new SignedOut();
    if (r.status === 429) throw busy(r.headers.get("retry-after"));
    if (r.status === 409) throw new Refused((await read<{ error: string }>(r)).error);
    if (!r.ok) throw new Away(3);
    return true;
  },
  end: async (ticket: string) => (await read<{ path: string }>(await post("/web/up/end", { ticket }))).path,
  stop: (ticket: string) => post("/web/up/stop", { ticket }).catch(() => {}),
};
