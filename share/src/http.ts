/** Types a browser may show on this address. Everything else is only ever downloaded. */
const TYPES: Record<string, string> = {
  mp4: "video/mp4", m4v: "video/mp4", webm: "video/webm", mov: "video/quicktime", mkv: "video/x-matroska", avi: "video/x-msvideo",
  ts: "video/mp2t", m2ts: "video/mp2t", mts: "video/mp2t", wmv: "video/x-ms-wmv", flv: "video/x-flv", "3gp": "video/3gpp", mpg: "video/mpeg", mpeg: "video/mpeg", ogv: "video/ogg",
  mp3: "audio/mpeg", m4a: "audio/mp4", aac: "audio/aac", wav: "audio/wav", flac: "audio/flac", ogg: "audio/ogg", oga: "audio/ogg", opus: "audio/ogg",
  jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp", avif: "image/avif", bmp: "image/bmp", ico: "image/x-icon",
  pdf: "application/pdf",
};
const TEXT = /\.(txt|md|csv|tsv|log|json|xml|ya?ml|ini|cfg|toml|srt|vtt|js|ts|tsx|jsx|css|html?|py|rs|go|java|c|h|cpp|cs|sh|ps1|bat|sql)$/i;

export const typeOf = (name: string): string => {
  const ext = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  // Code and web pages are text here, never something that runs.
  return TYPES[ext] ?? (TEXT.test(name) ? "text/plain; charset=utf-8" : "application/octet-stream");
};

export const baseName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

export function disposition(kind: "inline" | "attachment", name: string): string {
  const plain = name.replace(/[^\x20-\x7e]|["\\%]/g, "_");
  const full = encodeURIComponent(name).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  return `${kind}; filename="${plain}"; filename*=UTF-8''${full}`;
}

/** `null`: the whole file. `"bad"`: outside the file. Several ranges at once are answered with the whole file. */
export function parseRange(header: string | null, size: number): { start: number; end: number } | null | "bad" {
  const m = header?.trim().match(/^bytes=(\d*)-(\d*)$/);
  if (!m || (!m[1] && !m[2])) return null;
  if (!m[1]) {
    const n = Number(m[2]);
    return n === 0 || size === 0 ? "bad" : { start: Math.max(0, size - n), end: size };
  }
  const start = Number(m[1]);
  const end = m[2] ? Math.min(size, Number(m[2]) + 1) : size;
  return start >= size ? "bad" : end <= start ? null : { start, end };
}

const enc = new TextEncoder();
const b64 = (b: ArrayBuffer | Uint8Array) =>
  btoa(String.fromCharCode(...new Uint8Array(b as ArrayBuffer))).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
const unb64 = (s: string) => Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

export async function sign(secret: string, text: string): Promise<string> {
  const key = await crypto.subtle.importKey("raw", enc.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return b64(await crypto.subtle.sign("HMAC", key, enc.encode(text)));
}

export async function sum(text: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(text)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Takes the same time wherever the two differ. */
export async function same(a: string, b: string): Promise<boolean> {
  const [x, y] = await Promise.all([a, b].map((s) => crypto.subtle.digest("SHA-256", enc.encode(s))));
  return crypto.subtle.timingSafeEqual(x!, y!);
}

async function stretch(password: string, salt: Uint8Array): Promise<string> {
  const key = await crypto.subtle.importKey("raw", enc.encode(password.normalize("NFKC")), "PBKDF2", false, ["deriveBits"]);
  return b64(await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt, iterations: 100_000 }, key, 256));
}

export async function hashPassword(password: string): Promise<string> {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  return `${b64(salt)}.${await stretch(password, salt)}`;
}

export async function checkPassword(password: string, stored: string): Promise<boolean> {
  const [salt, hash] = stored.split(".");
  return same(await stretch(password, unb64(salt!)), hash!);
}
