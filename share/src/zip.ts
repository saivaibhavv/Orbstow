// Many files as one archive, made while it is sent. Nothing is compressed: films and photos already are.
import type { Item } from "./types";

const BIG = 0xffffffff;
const enc = new TextEncoder();

const TABLES = (() => {
  const t = Array.from({ length: 8 }, () => new Uint32Array(256));
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[0]![n] = c;
  }
  for (let n = 0; n < 256; n++) for (let k = 1; k < 8; k++) t[k]![n] = (t[k - 1]![n]! >>> 8) ^ t[0]![t[k - 1]![n]! & 255]!;
  return t as [Uint32Array, Uint32Array, Uint32Array, Uint32Array, Uint32Array, Uint32Array, Uint32Array, Uint32Array];
})();

/** Start with 0 and pass the result on for the next piece. */
export function crc32(data: Uint8Array, before = 0): number {
  const [a, b, c, d, e, f, g, h] = TABLES;
  let crc = ~before;
  let i = 0;
  for (; i + 8 <= data.length; i += 8) {
    const x = crc ^ (data[i]! | (data[i + 1]! << 8) | (data[i + 2]! << 16) | (data[i + 3]! << 24));
    crc =
      h[x & 255]! ^ g[(x >>> 8) & 255]! ^ f[(x >>> 16) & 255]! ^ e[x >>> 24]! ^ d[data[i + 4]!]! ^ c[data[i + 5]!]! ^ b[data[i + 6]!]! ^ a[data[i + 7]!]!;
  }
  for (; i < data.length; i++) crc = a[(crc ^ data[i]!) & 255]! ^ (crc >>> 8);
  return ~crc >>> 0;
}

/** Little-endian numbers: pairs of width in bytes and value. */
function pack(...fields: [2 | 4 | 8, number][]): Uint8Array {
  const out = new DataView(new ArrayBuffer(fields.reduce((n, [w]) => n + w, 0)));
  let at = 0;
  for (const [w, v] of fields) {
    if (w === 2) out.setUint16(at, v, true);
    else if (w === 4) out.setUint32(at, v, true);
    else out.setBigUint64(at, BigInt(v), true);
    at += w;
  }
  return new Uint8Array(out.buffer);
}

function join(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const dosTime = (ms: number): [2 | 4, number][] => {
  const d = new Date(Math.max(ms, Date.UTC(1980, 0, 1)));
  return [
    [2, (d.getUTCHours() << 11) | (d.getUTCMinutes() << 5) | (d.getUTCSeconds() >> 1)],
    [2, (Math.min(127, d.getUTCFullYear() - 1980) << 9) | ((d.getUTCMonth() + 1) << 5) | d.getUTCDate()],
  ];
};

const head = (i: Item) => {
  const name = enc.encode(i.path);
  const big = i.size >= BIG;
  // Sizes follow after the data, names are UTF-8.
  const common: [2 | 4, number][] = [[2, big ? 45 : 20], [2, 0x0808], [2, 0], ...dosTime(i.mtime)];
  return { name, big, common };
};

const local = (i: Item) => {
  const { name, big, common } = head(i);
  const extra = big ? pack([2, 1], [2, 16], [8, 0], [8, 0]) : new Uint8Array(0);
  return join(pack([4, 0x04034b50], ...common, [4, 0], [4, big ? BIG : 0], [4, big ? BIG : 0], [2, name.length], [2, extra.length]), name, extra);
};

const after = (i: Item, crc: number) => {
  const w = i.size >= BIG ? 8 : 4;
  return pack([4, 0x08074b50], [4, crc], [w, i.size], [w, i.size]);
};

const central = (i: Item, crc: number, at: number) => {
  const { name, big, common } = head(i);
  const far = at >= BIG;
  const wide: [2 | 8, number][] = [...(big ? ([[8, i.size], [8, i.size]] as [8, number][]) : []), ...(far ? ([[8, at]] as [8, number][]) : [])];
  const extra = wide.length ? join(pack([2, 1], [2, wide.length * 8]), pack(...wide)) : new Uint8Array(0);
  if (far) common[0] = [2, 45];
  const size = big ? BIG : i.size;
  return join(
    pack([4, 0x02014b50], [2, 45], ...common, [4, crc], [4, size], [4, size], [2, name.length], [2, extra.length], [2, 0], [2, 0], [2, 0], [4, 0], [4, far ? BIG : at]),
    name,
    extra,
  );
};

const end = (count: number, size: number, at: number) => {
  const wide = count >= 0xffff || size >= BIG || at >= BIG;
  const z64 = pack([4, 0x06064b50], [8, 44], [2, 45], [2, 45], [4, 0], [4, 0], [8, count], [8, count], [8, size], [8, at]);
  const locator = pack([4, 0x07064b50], [4, 0], [8, at + size], [4, 1]);
  const n = Math.min(count, 0xffff);
  const last = pack([4, 0x06054b50], [2, 0], [2, 0], [2, n], [2, n], [4, Math.min(size, BIG)], [4, Math.min(at, BIG)], [2, 0]);
  return wide ? join(z64, locator, last) : last;
};

/** The exact size of the archive, so browsers can show how much is left. */
export function zipSize(items: Item[]): number {
  let at = 0;
  let dir = 0;
  for (const i of items) {
    dir += central(i, 0, at).length;
    at += local(i).length + i.size + after(i, 0).length;
  }
  return at + dir + end(items.length, dir, at).length;
}

export async function* zip(items: Item[], read: (i: Item) => ReadableStream<Uint8Array>): AsyncGenerator<Uint8Array> {
  const dir: Uint8Array[] = [];
  let at = 0;
  for (const i of items) {
    const start = local(i);
    yield start;
    let crc = 0;
    for await (const piece of read(i)) {
      crc = crc32(piece, crc);
      yield piece;
    }
    const tail = after(i, crc);
    yield tail;
    dir.push(central(i, crc, at));
    at += start.length + i.size + tail.length;
  }
  const all = join(...dir);
  yield all;
  yield end(items.length, all.length, at);
}
