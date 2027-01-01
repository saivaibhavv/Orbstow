// Sends files from this computer, in pieces. Goes on by itself after a lost connection, as long as the page is open.
import { Away, busy as refusal, DayOver, Refused, SignedOut, web } from "./web";

const FILES = 3;
const PIECES = 4;
const TRIES = 8;

export type State = "waiting" | "sending" | "paused" | "done" | "failed" | "stopped";
export interface Job {
  id: number;
  drive: string;
  /** Where it goes. The service may give it a number. */
  path: string;
  file: File;
  state: State;
  sent: number;
  /** Why it waits or has failed. */
  why: string;
}
export type Same = "replace" | "keep-both" | "skip";

interface Running extends Job {
  stop: AbortController;
  same?: Same;
  ticket?: string;
  /** It is being sent, or is about to end. */
  live?: boolean;
}

const jobs: Running[] = [];
let next = 1;
let running = 0;
let free = PIECES;
const queue: (() => void)[] = [];

// ── Speed ───────────────────────────────────────────────────────────────────

const marks: [at: number, bytes: number][] = [];
let total = 0;
function moved(n: number) {
  total += n;
  const now = Date.now();
  if (now - (marks.at(-1)?.[0] ?? 0) < 250) return;
  marks.push([now, total]);
  while (marks.length > 2 && now - marks[0]![0] > 8_000) marks.shift();
}
/** Bytes in a second. */
export function speed(): number {
  const [a, b] = [marks[0], marks.at(-1)];
  return a && b && b[0] - a[0] > 1_000 && Date.now() - b[0] < 5_000 ? ((b[1] - a[1]) * 1000) / (b[0] - a[0]) : 0;
}

// ── What the page sees ──────────────────────────────────────────────────────

let told: ReturnType<typeof setTimeout> | undefined;
let listener = () => {};
/** Calls `f` a few times a second while something changes. */
export const onChange = (f: () => void) => void (listener = f);
const tell = () => {
  told ??= setTimeout(() => {
    told = undefined;
    listener();
  }, 200);
};

export const all = (): readonly Job[] => jobs;
export const busy = () => jobs.some((j) => ["waiting", "sending", "paused"].includes(j.state));

let asks: (j: Job, more: number) => Promise<{ same: Same; all: boolean } | null> = async () => null;
let signIn: () => Promise<void> = async () => {};
let finished: (j: Job) => void = () => {};
export function connect(on: { taken: typeof asks; signedOut: typeof signIn; done: typeof finished }) {
  [asks, signIn, finished] = [on.taken, on.signedOut, on.done];
}

export function add(drive: string, files: { path: string; file: File }[]) {
  for (const { path, file } of files) jobs.push({ id: next++, drive, path, file, state: "waiting", sent: 0, why: "", stop: new AbortController() });
  tell();
  work();
}

export function stop(id: number) {
  const j = jobs.find((x) => x.id === id);
  if (!j || j.state === "done" || j.state === "stopped") return;
  const began = j.ticket;
  [j.state, j.why] = ["stopped", ""];
  j.stop.abort();
  if (began) void web.stop(began);
  tell();
}

export function retry(id: number) {
  const j = jobs.find((x) => x.id === id);
  if (!j || j.live || !["failed", "stopped"].includes(j.state)) return;
  Object.assign(j, { state: "waiting", why: "", sent: 0, stop: new AbortController() });
  delete j.ticket;
  tell();
  work();
}

/** Takes finished ones off the list. */
export function clear() {
  for (let i = jobs.length - 1; i >= 0; i--) if (["done", "failed", "stopped"].includes(jobs[i]!.state)) jobs.splice(i, 1);
  tell();
}

// ── Sending ─────────────────────────────────────────────────────────────────

const over = (j: Running) => j.stop.signal.aborted;
class Stopped extends Error {}

function pause(j: Running, ms: number, why: string): Promise<void> {
  [j.state, j.why] = ["paused", why];
  tell();
  return new Promise((ok, bad) => {
    const go = () => {
      clearTimeout(t);
      removeEventListener("online", go);
      if (over(j)) return bad(new Stopped());
      [j.state, j.why] = ["sending", ""];
      tell();
      ok();
    };
    const t = setTimeout(go, ms);
    addEventListener("online", go);
    j.stop.signal.addEventListener("abort", go, { once: true });
  });
}

/** Does something until it works. A lost connection may last as long as it likes; other troubles may not. */
async function patiently<T>(j: Running, f: () => Promise<T>): Promise<T> {
  for (let tries = 0, offline = 0; ; ) {
    if (over(j)) throw new Stopped();
    try {
      return await f();
    } catch (e) {
      if (over(j)) throw new Stopped();
      if (e instanceof SignedOut) {
        [j.state, j.why] = ["paused", "Sign in again to go on"];
        tell();
        await signIn();
        [j.state, j.why] = ["sending", ""];
        continue;
      }
      if (!(e instanceof Away)) throw e;
      // A little chance, so pieces that failed together do not come back together.
      const spread = 1 + Math.random() / 4;
      if (e instanceof DayOver) await pause(j, e.seconds * 1_000, `${e.message} Leave this page open.`);
      else if (!e.seconds || !navigator.onLine) await pause(j, Math.min(30_000, 1_000 * 2 ** offline++) * spread, "No connection. It goes on by itself.");
      else if (++tries > TRIES) throw new Refused("Telegram does not take this file right now. Try again later.");
      else await pause(j, e.seconds * 1_000 * Math.min(4, tries) * spread, "Telegram asks for a short pause");
    }
  }
}

const slot = () => (free > 0 ? (free--, Promise.resolve()) : new Promise<void>((ok) => queue.push(ok)));
const leave = () => {
  const n = queue.shift();
  if (n) n();
  else free++;
};

/** `fetch` does not say how far it is, so this is the older way. */
function put(j: Running, url: string, ticket: string, data: Blob, progress: (n: number) => void): Promise<void> {
  return new Promise((ok, bad) => {
    const x = new XMLHttpRequest();
    const abort = () => x.abort();
    const end = (f: () => void) => () => {
      j.stop.signal.removeEventListener("abort", abort);
      f();
    };
    x.upload.onprogress = (e) => progress(e.loaded);
    x.onload = end(() => (x.status === 204 ? ok() : bad(x.status === 400 ? new Refused("This upload is too old. Start it again.") : x.status === 429 ? refusal(x.getResponseHeader("retry-after")) : new Away(3))));
    x.onerror = x.ontimeout = end(() => bad(new Away()));
    x.onabort = end(() => bad(new Stopped()));
    x.timeout = 180_000;
    x.open("PUT", url);
    x.setRequestHeader("x-ticket", ticket);
    j.stop.signal.addEventListener("abort", abort);
    x.send(data);
  });
}

async function send(j: Running) {
  let t = await patiently(j, () => web.begin({ drive: j.drive, path: j.path, size: j.file.size, mtime: j.file.lastModified, same: j.same }));
  if (!t) {
    const more = jobs.filter((x) => x.state === "waiting").length;
    const choice = await asks(j, more);
    if (over(j)) throw new Stopped();
    if (!choice || choice.same === "skip") throw new Stopped();
    j.same = choice.same;
    t = (await patiently(j, () => web.begin({ drive: j.drive, path: j.path, size: j.file.size, mtime: j.file.lastModified, same: j.same })))!;
  }
  const ticket = (j.ticket = t.ticket);
  j.path = t.path;
  let before = 0;
  for (const [n, size] of t.parts.entries()) {
    for (let again = 0; ; again++) {
      const loaded = new Map<number, number>();
      let last = 0;
      const show = () => {
        const now = [...loaded.values()].reduce((a, b) => a + b, 0);
        if (now > last) moved(now - last);
        last = now;
        j.sent = before + now;
        tell();
      };
      const pieces = Array.from({ length: Math.ceil(size / t.piece) }, (_, i) => i * t.piece);
      const one = async (at: number) => {
        await slot();
        try {
          const data = j.file.slice(before + at, before + Math.min(size, at + t.piece));
          // Read here, so a file that was changed or moved says so.
          const bytes = await data.arrayBuffer().catch(() => {
            throw new Refused("This file was changed or moved on this computer. Choose it again.");
          });
          await patiently(j, () => put(j, `/web/up/${n}/${at}`, ticket, new Blob([bytes]), (b) => (loaded.set(at, Math.min(b, bytes.byteLength)), show())));
          loaded.set(at, bytes.byteLength);
          show();
        } finally {
          leave();
        }
      };
      const lanes = Array.from({ length: Math.min(PIECES, pieces.length) }, async () => {
        for (let at = pieces.shift(); at !== undefined; at = pieces.shift()) await one(at);
      });
      const bad = (await Promise.allSettled(lanes)).find((r) => r.status === "rejected");
      if (bad) throw bad.reason;
      if (await patiently(j, () => web.part(ticket, n))) break;
      // Telegram keeps the pieces only for some time.
      if (again >= 2) throw new Refused("Telegram does not take this file right now. Try again later.");
    }
    before += size;
  }
  j.path = await patiently(j, () => web.end(ticket));
  j.sent = j.file.size;
}

function work() {
  while (running < FILES) {
    const j = jobs.find((x) => x.state === "waiting");
    if (!j) break;
    running++;
    [j.state, j.live] = ["sending", true];
    void awake();
    send(j)
      .then(() => {
        j.state = "done";
        finished(j);
      })
      .catch((e) => {
        if (e instanceof Stopped) j.state = "stopped";
        else {
          [j.state, j.why] = ["failed", e instanceof Refused ? e.message : "This file could not be sent"];
          if (!(e instanceof Refused)) console.warn(e);
          if (j.ticket) void web.stop(j.ticket);
        }
        // What runs beside it must end too.
        j.stop.abort();
      })
      .finally(() => {
        running--;
        j.live = false;
        tell();
        work();
      });
  }
  tell();
}

/** Applies an answer to all files that wait. */
export const answerAll = (same: Same) => {
  for (const j of jobs) if (j.state === "waiting") j.same = same;
};

/** The computer must not fall asleep during an upload. */
let lock: { release(): Promise<void> } | null = null;
async function awake() {
  if (lock || document.hidden) return;
  try {
    lock = await (navigator as unknown as { wakeLock: { request(t: string): Promise<typeof lock> } }).wakeLock.request("screen");
  } catch {
    return; // Not allowed or not known here.
  }
  const wait = setInterval(() => {
    if (busy()) return;
    clearInterval(wait);
    void lock?.release();
    lock = null;
  }, 2_000);
}
document.addEventListener("visibilitychange", () => {
  // The browser ends it when the tab goes to the background.
  if (!document.hidden && busy()) {
    lock = null;
    void awake();
  }
});

addEventListener("beforeunload", (e) => {
  if (busy()) e.preventDefault();
});

// ── What was dropped ────────────────────────────────────────────────────────

export interface Dropped {
  files: { path: string; file: File }[];
  /** Folders with nothing in them. */
  empty: string[];
}

/** Files and whole folders, with their places inside. Has to be called at once, because the browser forgets them. */
export async function dropped(data: DataTransfer): Promise<Dropped> {
  const entries = [...data.items].map((i) => (i.kind === "file" ? i.webkitGetAsEntry() : null)).filter((e) => e !== null);
  const out: Dropped = { files: [], empty: [] };
  if (!entries.length) return { files: [...data.files].map((file) => ({ path: file.name, file })), empty: [] };
  const walk = async (e: FileSystemEntry, as: string): Promise<void> => {
    if (e.isFile) {
      const file = await new Promise<File>((ok, bad) => (e as FileSystemFileEntry).file(ok, bad)).catch(() => null);
      if (file && !/^(desktop\.ini|thumbs\.db|\.ds_store)$/i.test(e.name)) out.files.push({ path: as, file });
      return;
    }
    const reader = (e as FileSystemDirectoryEntry).createReader();
    let some = false;
    for (;;) {
      // Gives at most 100 at a time.
      const batch = await new Promise<FileSystemEntry[]>((ok, bad) => reader.readEntries(ok, bad)).catch(() => []);
      if (!batch.length) break;
      some = true;
      for (const k of batch) await walk(k, `${as}/${k.name}`);
    }
    if (!some) out.empty.push(as);
  };
  for (const e of entries) await walk(e, e.name);
  return out;
}

export const picked = (list: FileList): Dropped => ({
  files: [...list].filter((f) => !/^(desktop\.ini|thumbs\.db|\.ds_store)$/i.test(f.name)).map((file) => ({ path: file.webkitRelativePath || file.name, file })),
  empty: [],
});
