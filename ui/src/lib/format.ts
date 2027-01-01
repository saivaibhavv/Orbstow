const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

export function bytes(n: number): string {
  let i = 0;
  while (n >= 1000 && i < UNITS.length - 1) {
    n /= 1024;
    i++;
  }
  return `${i === 0 || n >= 100 ? Math.round(n) : n.toFixed(1)} ${UNITS[i]}`;
}

export const speed = (bps: number) => `${bytes(bps)}/s`;

export const count = (n: number) => n.toLocaleString("en-US");

export const plural = (n: number, one: string, many = `${one}s`) => `${count(n)} ${n === 1 ? one : many}`;

export function duration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const [h, m] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60)];
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

/** A wait in words, e.g. "40 seconds" or "18 hours". */
export const waitFor = (s: number) => (s < 120 ? plural(Math.ceil(s), "second") : s < 7200 ? plural(Math.ceil(s / 60), "minute") : plural(Math.ceil(s / 3600), "hour"));

/** Remaining time in words, e.g. "3 min left". */
export function remaining(bytesLeft: number, bps: number): string | null {
  if (bps < 1000 || bytesLeft <= 0) return null;
  const s = bytesLeft / bps;
  if (s < 60) return `${Math.max(1, Math.round(s))} s left`;
  if (s < 3600) return `${Math.round(s / 60)} min left`;
  return `${(s / 3600).toFixed(1)} h left`;
}

export function ago(ms: number | null | undefined): string {
  if (!ms) return "never";
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

export const dateTime = (ms: number) =>
  new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });

/** Labels the time axis of a live chart with the age of each point. */
export const age = (points: { ts_ms: number }[]) => (ts: string) => {
  const s = Math.round(((points.at(-1)?.ts_ms ?? 0) - Number(ts)) / 1000);
  return s < 1 ? "now" : `-${s} s`;
};

export const baseName = (path: string) => path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
export const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
export const joinPath = (dir: string, name: string) => (dir === "/" ? `/${name}` : `${dir}/${name}`);
