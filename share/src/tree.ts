// The files of a drive as the web page shows them: what a PC has sent, with the changes made on the page on top.
// Folders are read only when somebody looks into them. Nothing here touches the real drive; a PC does that.
import type { Part } from "./types";

export const TRASH = "/.Trash";
const ROOT = "/";

/** Where a deleted file was, and when it was deleted. */
type Was = [from: string, at: number];
/** One folder as the app sends it. Parts are `null` while a PC still sends the file, and empty when the page cannot read it. */
export interface Body {
  d: [name: string, mtime: number, was?: Was][];
  f: [name: string, size: number, mtime: number, parts: [chat: string, message: number, size: number][] | null, was?: Was][];
}

/**
 * What was there when the user made the change, so nobody touches another file with the same name. `mark` names all its
 * messages: a PC may store an upload with another time, and may move a file to another channel, but never both.
 */
export type Seen = [size: number, mtime: number, mark: string | null];
export type Op =
  | { do: "mkdir"; path: string; at: number }
  | { do: "add"; path: string; size: number; mtime: number; parts: Part[]; replace: boolean; at: number }
  | { do: "move"; from: string; to: string; is?: Seen }
  | { do: "copy"; from: string; to: string; is?: Seen }
  /** `to` is the place in the Trash. Empty things are not kept there. */
  | { do: "delete"; path: string; to: string | null; is?: Seen; at: number }
  /** `was` finds the item even when the PC gave it another name in the Trash. */
  | { do: "restore"; path: string; to: string; was: Was };

export interface Node {
  name: string;
  dir: boolean;
  size: number;
  mtime: number;
  parts: Part[] | null;
  was?: Was | undefined;
  /** The folder of the PC's list that holds the content, until it is read. */
  base: string | null;
  kids: Map<string, Node> | null;
}

export const keyOf = (path: string) => path.toLowerCase();
export const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || ROOT;
export const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
export const join = (dir: string, name: string) => (dir === ROOT ? `/${name}` : `${dir}/${name}`);
export const inTrash = (path: string) => `${keyOf(path)}/`.startsWith(`${keyOf(TRASH)}/`);
const markOf = (n: Node) => n.parts?.map((p) => `${p.c}:${p.m}`).join() || null;
/** Whether this is still what the user saw. Folders have no `is`. */
const fits = (n: Node, is: Seen | undefined) => (is ? !n.dir && n.size === is[0] && (n.mtime === is[1] || (is[2] !== null && is[2] === markOf(n))) : n.dir);
const within = (path: string, dir: string) => `${keyOf(path)}/`.startsWith(dir === ROOT ? ROOT : `${keyOf(dir)}/`);

const LONGEST = 240;
const RESERVED = /^(con|prn|aux|nul|com\d|lpt\d)(\.|$)/i;
const SYSTEM = /^(\$recycle\.bin|system volume information|recycler|\$extend|found\.000|\.trash)$/i;

/** Half an emoji. No PC can read a change with such a name, and every later change would wait behind it. */
const BROKEN = /\p{Surrogate}/u;

/** The same rules as in Windows, because the file ends up on a drive there. */
export function isName(name: string): boolean {
  return !!name && name.length <= LONGEST && !BROKEN.test(name) && !/[<>:"/\\|?*\u0000-\u001f]/.test(name) && !/[. ]$|^ | {2}/.test(name) && !RESERVED.test(name);
}

/** `/A/b.txt`, without tricks. */
export function isPath(path: unknown): path is string {
  return typeof path === "string" && path.length <= 4_000 && !BROKEN.test(path) && path.startsWith("/") && (path === ROOT || path.slice(1).split("/").every((n) => !!n && n !== "." && n !== ".."));
}

/** May the page write here? */
export const isWritable = (path: string) => isPath(path) && path !== ROOT && path.slice(1).split("/").every(isName) && !SYSTEM.test(path.split("/")[1]!);

export class Refused extends Error {}

const node = (name: string, dir: boolean, more: Partial<Node> = {}): Node => ({ name, dir, size: 0, mtime: 0, parts: null, base: null, kids: dir ? new Map() : null, ...more });

export class Tree {
  #root = node("", true, { base: ROOT, kids: null });
  /** Folders and files that are in memory. */
  loaded = 0;

  constructor(private body: (key: string) => Body | null) {}

  kids(of: Node): Map<string, Node> {
    if (of.kids) return of.kids;
    const b = this.body(of.base!);
    const all = new Map<string, Node>();
    for (const [name, mtime, was] of b?.d ?? []) all.set(keyOf(name), node(name, true, { mtime, was, base: join(of.base!, keyOf(name)), kids: null }));
    for (const [name, size, mtime, parts, was] of b?.f ?? []) {
      all.set(keyOf(name), node(name, false, { size, mtime, was, parts: parts?.map(([c, m, size]) => ({ c, m, size })) ?? null }));
    }
    this.loaded += all.size;
    return (of.kids = all);
  }

  get(path: string): Node | null {
    let at: Node | undefined = this.#root;
    for (const name of path.split("/").filter(Boolean)) {
      if (!at?.dir) return null;
      at = this.kids(at).get(keyOf(name));
    }
    return at ?? null;
  }

  /** `/A/b (2).txt` when `/A/b.txt` is taken, as the app names it. */
  free(path: string): string {
    if (!this.get(path)) return path;
    const name = nameOf(path);
    const dot = name.lastIndexOf(".");
    const [stem, ext] = dot > 0 && name.length - dot < 40 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
    for (let i = 2; ; i++) {
      const more = ` (${i})${ext}`;
      const short = stem.slice(0, Math.max(1, LONGEST - more.length)).replace(/\p{Surrogate}$/u, "");
      const next = join(parentOf(path), short.trimEnd() + more);
      if (!this.get(next)) return next;
    }
  }

  #dirs(path: string, mtime: number): Node {
    let at = this.#root;
    for (const name of path.split("/").filter(Boolean)) {
      const all = this.kids(at);
      let next = all.get(keyOf(name));
      if (!next) all.set(keyOf(name), (next = node(name, true, { mtime })));
      if (!next.dir) throw new Refused(`“${name}” is a file`);
      at = next;
    }
    return at;
  }

  #place(path: string, n: Node, at: number) {
    this.kids(this.#dirs(parentOf(path), at)).set(keyOf(nameOf(path)), { ...n, name: nameOf(path) });
  }

  #take(path: string): Node | null {
    const all = this.get(parentOf(path));
    const n = all?.dir ? this.kids(all).get(keyOf(nameOf(path))) : undefined;
    if (!n) return null;
    this.kids(all!).delete(keyOf(nameOf(path)));
    return n;
  }

  #twin(n: Node): Node {
    return { ...n, was: undefined, kids: n.kids && new Map([...n.kids].map(([k, v]) => [k, this.#twin(v)])) };
  }

  /** Shows a change. One that no longer fits, because a PC was faster, changes nothing. */
  apply(op: Op): void {
    if (op.do === "mkdir") {
      if (!this.get(op.path)) this.#place(op.path, node("", true, { mtime: op.at }), op.at);
      return;
    }
    if (op.do === "add") return this.#place(op.path, node("", false, { size: op.size, mtime: op.mtime, parts: op.parts }), op.at);
    const from = op.do === "delete" || op.do === "restore" ? op.path : op.from;
    const there = this.get(from);
    if (!there || (op.do !== "restore" && !fits(there, op.is))) return;
    if (op.do === "copy") {
      return this.#place(op.to, this.#twin(there), there.mtime);
    }
    const n = this.#take(from);
    if (!n || op.to === null) return;
    this.#place(op.to, { ...n, was: op.do === "delete" ? [from, op.at] : undefined }, op.do === "delete" ? op.at : n.mtime);
  }

  /** Names below `dir` with all the words in them. `search` finds folders of the PC's list without reading the others. */
  find(dir: string, words: string[], limit: number, search: (base: string, word: string) => Iterable<[key: string, body: Body]>): { path: string; node: Node }[] {
    const out: { path: string; node: Node }[] = [];
    const fits = (name: string) => words.every((w) => name.toLowerCase().includes(w));
    const look = (at: Node, path: string) => {
      if (out.length >= limit) return;
      if (at.kids) {
        for (const n of at.kids.values()) {
          const p = join(path, n.name);
          if (inTrash(p)) continue;
          if (fits(n.name) && out.length < limit) out.push({ path: p, node: n });
          if (n.dir) look(n, p);
        }
        return;
      }
      for (const [key, body] of search(at.base!, words[0] ?? "")) {
        // Names of the folders in between are only known in small letters here, see `#spelled`.
        const p = key === at.base ? path : path + key.slice(at.base === ROOT ? 0 : at.base!.length);
        if (inTrash(p)) continue;
        const here = this.#shallow(body);
        for (const n of here) if (fits(n.name) && out.length < limit) out.push({ path: join(p, n.name), node: n });
        if (out.length >= limit) return;
      }
    };
    const start = this.get(dir);
    if (start?.dir) look(start, dir);
    return out.map((f) => ({ ...f, path: this.#spelled(f.path) }));
  }

  /** The same path with the names as the user wrote them. */
  #spelled(path: string): string {
    let [at, out]: [Node | undefined, string] = [this.#root, ""];
    for (const name of path.split("/").filter(Boolean)) {
      at = at?.dir ? this.kids(at).get(keyOf(name)) : undefined;
      out += `/${at?.name ?? name}`;
    }
    return out;
  }

  #shallow(b: Body): Node[] {
    return [
      ...b.d.map(([name, mtime]) => node(name, true, { mtime })),
      ...b.f.map(([name, size, mtime, parts]) => node(name, false, { size, mtime, parts: parts?.map(([c, m, size]) => ({ c, m, size })) ?? null })),
    ];
  }

  // ── What the user asks for ────────────────────────────────────────────────

  #seen = (n: Node): { is?: Seen } => (n.dir ? {} : { is: [n.size, n.mtime, markOf(n)] });

  #need(path: string): Node {
    const n = isPath(path) && path !== ROOT ? this.get(path) : null;
    if (!n) throw new Refused(`“${nameOf(String(path))}” is no longer there`);
    return n;
  }

  #dir(path: string) {
    if (!isPath(path) || !this.get(path)?.dir) throw new Refused("This folder is no longer there");
  }

  mkdir(path: string, at: number): Op {
    this.#writable(path);
    this.#dir(parentOf(path));
    if (this.get(path)) throw new Refused(`“${nameOf(path)}” is already there`);
    return { do: "mkdir", path, at };
  }

  #writable(path: string) {
    if (!isWritable(path)) throw new Refused('This name does not work in Windows. Avoid \\ / : * ? " < > | and a dot or space at the end.');
  }

  /** `exact` refuses a name that is taken, for renaming. Otherwise the new one gets a number. */
  move(from: string, to: string, exact: boolean): Op {
    const n = this.#need(from);
    this.#writable(from);
    this.#writable(to);
    this.#dir(parentOf(to));
    if (n.dir && within(to, from) && keyOf(to) !== keyOf(from)) throw new Refused("A folder cannot be placed inside itself");
    const other = keyOf(from) !== keyOf(to) && this.get(to);
    if (other && exact) throw new Refused(`“${nameOf(to)}” is already there`);
    return { do: "move", from, to: other ? this.free(to) : to, ...this.#seen(n) };
  }

  copy(from: string, to: string): Op {
    const n = this.#need(from);
    this.#writable(from);
    this.#writable(to);
    this.#dir(parentOf(to));
    if (n.dir && within(to, from) && keyOf(to) !== keyOf(from)) throw new Refused("A folder cannot be placed inside itself");
    return { do: "copy", from, to: this.free(to), ...this.#seen(n) };
  }

  delete(path: string, at: number): Op {
    const n = this.#need(path);
    this.#writable(path);
    const empty = n.dir ? this.kids(n).size === 0 : n.size === 0;
    return { do: "delete", path, to: empty ? null : this.free(join(TRASH, n.name)), ...this.#seen(n), at };
  }

  restore(path: string): Op {
    const n = this.#need(path);
    if (keyOf(parentOf(path)) !== keyOf(TRASH) || !n.was) throw new Refused("Only items in the Trash can be restored");
    return { do: "restore", path, to: this.free(n.was[0]), was: n.was };
  }

  /** Where an upload goes. `null`: the name is taken and the user has to choose. */
  upload(path: string, same: "ask" | "keep-both" | "replace"): { path: string; replace: boolean } | null {
    this.#writable(path);
    for (let d = parentOf(path); d !== ROOT; d = parentOf(d)) {
      const n = this.get(d);
      if (n && !n.dir) throw new Refused(`“${nameOf(d)}” is a file`);
    }
    const there = this.get(path);
    if (!there) return { path, replace: false };
    if (same === "ask") return null;
    return same === "replace" && !there.dir ? { path, replace: true } : { path: this.free(path), replace: false };
  }

  /** Every file below some places, named relative to the folder they are in. */
  files(paths: string[], limit: number): { path: string; node: Node }[] {
    const out: { path: string; node: Node }[] = [];
    const walk = (n: Node, as: string) => {
      if (!n.dir) {
        if (out.length >= limit) throw new Refused(`An archive can hold up to ${limit.toLocaleString("en")} files. Choose fewer.`);
        return void out.push({ path: as, node: n });
      }
      for (const k of this.kids(n).values()) walk(k, `${as}/${k.name}`);
    };
    for (const p of paths) {
      const n = this.#need(p);
      walk(n, n.name);
    }
    return out;
  }
}
