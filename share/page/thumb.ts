// Small pictures for the tiles of a folder, with as little data as possible.
import { h } from "./dom";
import { kindOf, urlOf, type Item } from "./model";

const SMALL = 700_000;
const HEAD = 128 * 1024;
/** Films are looked into one after the other. */
const AT_ONCE = 2;
const KEPT = 400;

/** With the address at that time, because the page may show another drive when its turn comes. */
const wanted = new WeakMap<Element, { f: Item; url: string }>();
type Small = { src: string; turn: number } | null;
/** What was found, so that a new order of the list asks for nothing again. */
const found = new Map<string, Small>();
/** What is on its way, so two tiles of the same file ask once. */
const coming = new Map<string, Promise<Small>>();
const films: (() => Promise<void>)[] = [];
let running = 0;

const looking = new IntersectionObserver(
  (list) => {
    for (const { target, isIntersecting } of list) {
      const w = wanted.get(target);
      if (!isIntersecting || !w) continue;
      const { f, url } = w;
      looking.unobserve(target);
      const show = async (get: () => Promise<Small>) => {
        // Scrolled past, or the folder was left.
        if (!target.isConnected) return;
        if (!found.has(url)) {
          const one = coming.get(url) ?? get();
          coming.set(url, one);
          try {
            const p = await one;
            if (coming.get(url) === one) {
              found.set(url, p);
              tidy();
            }
          } catch {
            return; // Maybe the connection. The next time it is shown, it is tried again.
          } finally {
            if (coming.get(url) === one) coming.delete(url);
          }
        }
        const p = found.get(url);
        if (p) put(target, p);
      };
      if (kindOf(f) === "image") void show(() => image(f, url));
      else {
        films.push(() => show(() => film(f, url)));
        void work();
      }
    }
  },
  { rootMargin: "200px" },
);

/** Forgets the oldest ones. Pictures that are on the page stay there. */
function tidy() {
  for (const [key, p] of found) {
    if (found.size <= KEPT) return;
    if (p?.src.startsWith("blob:")) URL.revokeObjectURL(p.src);
    found.delete(key);
  }
}

async function work() {
  if (running >= AT_ONCE) return;
  running++;
  // The newest first: that is where the visitor has scrolled to.
  for (let f = films.pop(); f; f = films.pop()) await f().catch(() => {});
  running--;
}

/** Puts a small picture over the sign of the type when it comes into view. */
export function thumb(into: HTMLElement, f: Item) {
  const k = kindOf(f);
  const saving = (navigator as { connection?: { saveData?: boolean } }).connection?.saveData || matchMedia("(hover: none)").matches;
  if (k === "image" ? f.size > SMALL && f.type !== "image/jpeg" : k !== "video" || saving) return;
  wanted.set(into, { f, url: urlOf(f) });
  looking.observe(into);
}

function put(into: Element, p: { src: string; turn: number }) {
  const img = h("img", { alt: "", decoding: "async" });
  img.onload = () => into.classList.add("seen");
  if (p.turn) img.style.rotate = `${p.turn}deg`;
  img.src = p.src;
  into.append(img);
}

async function film(f: Item, url: string) {
  const { frameOf } = await import("./convert");
  const src = await frameOf(url + (f.playable ? "&play=1" : ""));
  return src ? { src, turn: 0 } : null;
}

/** Photos from cameras carry a small one inside. */
async function image(f: Item, url: string) {
  if (f.size <= SMALL) {
    // Kept here, because the browser may not keep files of the page with all files.
    const r = await fetch(url);
    if (!r.ok) throw new Error(`${r.status}`);
    return { src: URL.createObjectURL(await r.blob()), turn: 0 };
  }
  const r = await fetch(url, { headers: { range: `bytes=0-${HEAD - 1}` } });
  if (r.status !== 206) {
    void r.body?.cancel();
    if (!r.ok) throw new Error(`${r.status}`);
    return null;
  }
  const p = inside(new DataView(await r.arrayBuffer()));
  return p && { src: URL.createObjectURL(new Blob([p.data], { type: "image/jpeg" })), turn: p.turn };
}

/** The picture inside the Exif data of a JPEG, and how far it has to be turned. */
function inside(d: DataView): { data: ArrayBuffer; turn: number } | null {
  if (d.getUint16(0) !== 0xffd8) return null;
  for (let at = 2; at + 12 < d.byteLength; at += 2 + d.getUint16(at + 2)) {
    if (d.getUint8(at) !== 0xff) return null;
    if (d.getUint16(at) !== 0xffe1 || d.getUint32(at + 4) !== 0x45786966) continue;
    const base = at + 10;
    const little = d.getUint16(base) === 0x4949;
    const [u16, u32] = [(p: number) => d.getUint16(base + p, little), (p: number) => d.getUint32(base + p, little)];
    const read = (dir: number) => {
      const n = u16(dir);
      const tags = new Map<number, number>();
      for (let i = 0; i < n; i++) {
        const e = dir + 2 + i * 12;
        tags.set(u16(e), u16(e + 2) === 3 ? u16(e + 8) : u32(e + 8));
      }
      return { tags, next: u32(dir + 2 + n * 12) };
    };
    const main = read(u32(4));
    if (!main.next) return null;
    const small = read(main.next).tags;
    const [start, size] = [small.get(0x0201), small.get(0x0202)];
    if (!start || !size || base + start + size > d.byteLength) return null;
    const turn = { 3: 180, 6: 90, 8: 270 }[main.tags.get(0x0112) ?? 1] ?? 0;
    return { data: d.buffer.slice(base + start, base + start + size) as ArrayBuffer, turn };
  }
  return null;
}
