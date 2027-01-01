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
  if (r.status === 409) throw new Refused(((await r.json()) as { error?: string }).error ?? "taken");
  if (r.status >= 500) throw new Away(3);
  if (!r.ok) throw new Refused("This did not work. Load the page again.");
  return r;
}
const post = (path: string, body: unknown) => ask(path, { method: "POST", body: JSON.stringify(body) });

export type Wish = { do: "mkdir" | "delete" | "restore"; path: string } | { do: "rename" | "move" | "copy"; from: string; to: string };

export const web = {
  me: async () => (await ask("/web/me")).json() as Promise<Home>,
  /** A sign-in can be refused without an error. */
  signIn: async (password: string, keep: boolean, about: string) => {
    const r = await fetch(`/web/in${about}`, { method: "POST", body: JSON.stringify({ password, keep }) }).catch(() => {
      throw new Away();
    });
    if (r.status === 429 && !r.headers.get("retry-after")) throw new DayOver();
    if (!r.ok && r.status !== 429) throw new Away();
    return r.json().catch(() => ({ state: "locked", wait: 60 })) as Promise<Home | { state: "in" }>;
  },
  signOut: () => post("/web/out", {}),
  list: async (drive: string, path: string) => ((await (await ask(`${at(drive)}/list?p=${encodeURIComponent(path)}`)).json()) as { entries: Entry[] }).entries,
  find: async (drive: string, path: string, q: string) => (await (await ask(`${at(drive)}/find?p=${encodeURIComponent(path)}&q=${encodeURIComponent(q)}`)).json()) as { entries: Entry[]; more: boolean },
  change: async (drive: string, wishes: Wish[]) => ((await (await post(`${at(drive)}/do`, wishes)).json()) as { paths: string[] }).paths,
  /** `null`: the name is taken. */
  begin: async (what: { drive: string; path: string; size: number; mtime: number; same?: string | undefined }) => {
    try {
      return (await (await post("/web/up", what)).json()) as Ticket;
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
    if (r.status === 409) throw new Refused(((await r.json()) as { error: string }).error);
    if (!r.ok) throw new Away(3);
    return true;
  },
  end: async (ticket: string) => ((await (await post("/web/up/end", { ticket })).json()) as { path: string }).path,
  stop: (ticket: string) => post("/web/up/stop", { ticket }).catch(() => {}),
};
