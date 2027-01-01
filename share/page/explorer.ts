// The files of a drive, with the keys and the mouse as in the Explorer of Windows.
import { typeOf } from "../src/kinds";
import type { DriveShown, Entry } from "../src/types";
import { askName, closeMenu, dialog, menu, menuBelow, type Action } from "./dialog";
import { bytes, day, h, icon, keep, moment, retool, toast, tool, waiting } from "./dom";
import { badge, kindOf, serveFrom, typeName, type Item } from "./model";
import { thumb } from "./thumb";
import { dropped, type Dropped } from "./uploads";
import { at, Refused, web, type Wish } from "./web";

export const ROOT = "/";
export const TRASH = "/.Trash";
export const join = (dir: string, name: string) => (dir === ROOT ? `/${name}` : `${dir}/${name}`);
export const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || ROOT;
export const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const inside = (path: string, dir: string) => `${path.toLowerCase()}/`.startsWith(`${dir.toLowerCase()}/`);

type Sort = "name" | "date" | "size" | "type";
const SORTS: Record<Sort, string> = { name: "Name", date: "Date", type: "Type", size: "Size" };
const order = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
/** Lines that are put on the page at once. More follow when the user scrolls. */
const CHUNK = 300;
const OURS = "application/x-orbstow";
const CLOSED = { soon: "Still on its way from a PC", pc: "Opens only on your PC" };

/** One line of the list. In search results each has a path of its own. */
interface Line {
  e: Entry;
  path: string;
  item: Item;
}

export const itemOf = (path: string, e: Entry): Item => ({
  ...{ path: path.slice(1), size: e.size ?? 0, mtime: e.mtime, type: e.dir ? "" : typeOf(e.name), playable: false },
  ...{ version: e.version ?? "", ready: !e.closed },
});

const count = (n: number, one: string) => `${n.toLocaleString()} ${one}${n === 1 ? "" : "s"}`;
const named = (lines: Line[]) => (lines.length === 1 ? `“${lines[0]!.e.name}”` : count(lines.length, "item"));

export interface Ways {
  /** Shows another folder. */
  go(path: string): void;
  /** Shows a file. */
  open(path: string): void;
  upload(dir: string, what: Dropped): void;
  choose(folder: boolean, dir: string): void;
  /** Something did not work. */
  failed(e: unknown): void;
}

/** What was cut or copied. Stays when the user goes to another folder. */
let clip: { drive: string; paths: string[]; cut: boolean } | null = null;
let sort = (keep.get("files-sort") ?? "name") as Sort;
if (!(sort in SORTS)) sort = "name";
let down = keep.get("files-down") === "yes";
/** The order that the user chose, for the list and for the way from file to file. */
export function inOrder(a: Entry, b: Entry, trash: unknown = false): number {
  if (!a.dir !== !b.dir) return a.dir ? -1 : 1;
  const type = (e: Entry) => typeName(itemOf(`/${e.name}`, e));
  const d =
    sort === "date" ? (trash === true ? (a.deleted ?? 0) - (b.deleted ?? 0) : a.mtime - b.mtime)
    : sort === "size" ? (a.size ?? 0) - (b.size ?? 0)
    : sort === "type" && !a.dir ? order.compare(type(a), type(b))
    : 0;
  return (d || order.compare(a.name, b.name)) * (down ? -1 : 1);
}
/** What was chosen when the user opened a file, to go on from there. */
let last: { where: string; name: string; y: number } | null = null;

export interface Explorer {
  refresh(): Promise<void>;
  leave(): void;
  /** For the viewer: the files of this folder in the order of the list. */
  files(): Item[];
}

export function explorer(into: HTMLElement, drive: DriveShown, path: string, ways: Ways): Explorer {
  const trash = path === TRASH;
  const where = `${drive.id}${path}`;
  serveFrom(at(drive.id));
  let entries: Entry[] = [];
  let lines: Line[] = [];
  let found: { text: string; lines: Line[]; more: boolean } | null = null;
  const chosen = new Set<string>();
  /** The line with the focus, and where a choice with Shift begins. */
  let [focus, anchor] = ["", ""];
  let over = false;
  let busy = false;
  let turn = 0;
  let shown = 0;
  const grid = () => !trash && keep.get("files-look") === "grid";

  // ── Parts of the page ─────────────────────────────────────────────────────

  const steps = trash ? [] : path.split("/").filter(Boolean);
  const trail = h(
    "nav",
    { class: "trail", "aria-label": "Folders" },
    ...[trash ? "Trash" : drive.label, ...steps].flatMap((n, i, all) => {
      const to = `/${steps.slice(0, i).join("/")}`;
      const step = i === all.length - 1 ? h("h1", { "aria-current": "page", title: n }, n) : h("button", { type: "button", title: n, onclick: () => ways.go(to) }, n);
      if (i < all.length - 1) target(step, to);
      return [i ? icon("next") : null, step];
    }).filter((x) => x !== null),
  );
  const field = h("input", { type: "search", placeholder: "Search", "aria-label": `Search in ${steps.at(-1) ?? drive.label}` });
  const look = tool("grid", "Show as tiles", () => {
    keep.set("files-look", grid() ? "list" : "grid");
    paint();
  });
  const sorting = tool("sort", "Sort", () =>
    menuBelow(sorting, [
      ...(Object.keys(SORTS) as Sort[]).map((k): Action => ({ label: SORTS[k], icon: k === sort ? "check" : "blank", run: () => setSort(k, k === "date" || k === "size") })),
      { label: down ? "Smallest first" : "Largest first", icon: "blank", apart: true, run: () => setSort(sort, !down) },
    ]),
  );
  const fresh = h("button", { type: "button", class: "button main", onclick: () => menuBelow(fresh, adding()) }, icon("plus"), h("span", {}, "New"));
  const empty = h("button", { type: "button", class: "button", onclick: () => void restore(lines) }, icon("undo"), h("span", {}, "Restore all"));
  const normal = h("div", { class: "tools" }, h("label", { class: "search" }, icon("search"), field), sorting, look, trash ? null : fresh);
  const acts = h("div", { class: "tools acts", role: "toolbar", "aria-label": "Chosen files" });
  const head = h("div", { class: "head" }, trail, trash ? h("div", { class: "tools" }, empty) : normal, acts);
  const columns = h("div", { class: "columns", "aria-hidden": "true" });
  const list = h("div", { class: "files", role: "listbox", "aria-multiselectable": "true", "aria-label": trash ? "Trash" : (steps.at(-1) ?? drive.label), tabindex: -1 });
  const end = h("div", { class: "end" });
  const note = h("p", { class: "none", hidden: true });
  const root = h("section", { class: "explorer" }, head, columns, list, note, end);
  into.replaceChildren(root);
  const wait = setTimeout(() => lines.length || list.replaceChildren(h("div", { class: "busy-list" }, waiting())), 250);

  function setSort(k: Sort, d: boolean) {
    [sort, down] = [k, d];
    keep.set("files-sort", k);
    keep.set("files-down", d ? "yes" : "no");
    arrange();
    paint();
  }

  function arrange() {
    const all = found ? found.lines : entries.map((e): Line => ({ e, path: join(path, e.name), item: itemOf(join(path, e.name), e) }));
    lines = [...all].sort((a, b) => inOrder(a.e, b.e, trash));
    const there = new Set(lines.map((l) => l.path));
    for (const p of chosen) if (!there.has(p)) chosen.delete(p);
    if (!there.has(focus)) focus = "";
  }

  // ── The list ──────────────────────────────────────────────────────────────

  const row = new Map<string, HTMLElement>();
  const more = new IntersectionObserver((e) => e.some((x) => x.isIntersecting) && append(), { rootMargin: "800px" });
  more.observe(end);

  function paint() {
    clearTimeout(wait);
    row.clear();
    shown = 0;
    retool(look, grid() ? "list" : "grid", grid() ? "Show as a list" : "Show as tiles");
    sorting.hidden = look.hidden = trash;
    list.className = `files ${grid() ? "as-tiles" : "as-rows"}`;
    list.replaceChildren();
    const head = (k: Sort, label: string, kind = "") =>
      h("button", { type: "button", tabindex: -1, class: kind, onclick: () => setSort(k, sort === k ? !down : k === "date" || k === "size") }, label, sort === k ? icon(down ? "down2" : "up") : null);
    columns.replaceChildren(head("name", "Name", "wide"), head("date", trash ? "Deleted" : "Changed"), head("type", "Type"), head("size", "Size", "size"), h("span", { class: "dots" }));
    columns.hidden = grid() || !lines.length;
    empty.hidden = !lines.length;
    append();
    note.hidden = lines.length > 0;
    note.replaceChildren(
      ...(found ? [`Nothing with “${found.text}” in this folder.`]
      : trash ? [icon("bin"), h("b", {}, "The Trash is empty"), "Files you delete can be restored from here."]
      : [icon("cloud"), h("b", {}, "This folder is empty"), "Drop files here, or use New."]),
    );
    if (found?.more) list.append(h("p", { class: "none" }, "Only the first results are shown."));
    choose();
  }

  function append() {
    const from = shown;
    shown = Math.min(lines.length, shown + CHUNK);
    for (const l of lines.slice(from, shown)) {
      const r = draw(l);
      row.set(l.path, r);
      list.append(r);
    }
    mark();
  }

  function draw(l: Line): HTMLElement {
    const { e, item } = l;
    const sign = h("span", { class: "sign" }, badge(e.dir ? "folder" : kindOf(item), grid() && !e.dir));
    if (grid() && !e.dir && !e.closed && e.size) thumb(sign, item);
    const at = trash ? parentOf(e.from ?? ROOT) : found ? parentOf(l.path) : null;
    const date = trash ? (e.deleted ?? e.mtime) : e.mtime;
    const place = at ? (at === ROOT ? drive.label : at.slice(1)) : null;
    const info = [place, e.closed ? CLOSED[e.closed] : e.dir ? null : bytes(e.size ?? 0), e.dir && !trash ? null : day(date)];
    const dots = tool("more", `More for ${e.name}`, () => {}, { class: "tool dots", tabindex: -1, onclick: (ev: Event) => (ev.stopPropagation(), only(l), menuBelow(dots, actions())) });
    const line = h(
      "div",
      { class: `line${e.dir ? " dir" : ""}${e.closed ? " closed" : ""}`, role: "option", tabindex: -1, draggable: trash ? undefined : "true", "data-path": l.path },
      h("span", { class: "pick", "aria-hidden": "true", onclick: (ev: MouseEvent) => (ev.stopPropagation(), toggle(l)) }, icon("check")),
      sign,
      h("span", { class: "name" }, h("b", { title: e.name }, e.name), h("span", {}, info.filter(Boolean).join(" · ")), place ? h("span", { class: "place" }, place) : null),
      h("span", { class: "col", title: moment(date) }, day(date)),
      h("span", { class: "col" }, e.dir ? "Folder" : typeName(item)),
      h("span", { class: "col size" }, e.dir ? "" : e.closed === "soon" ? "…" : bytes(e.size ?? 0)),
      dots,
    );
    line.addEventListener("click", (ev) => click(l, ev));
    line.addEventListener("dblclick", (ev) => !ev.ctrlKey && !ev.shiftKey && !touched && openLine(l));
    line.addEventListener("dragstart", (ev) => drag(l, ev));
    line.addEventListener("dragend", () => root.classList.remove("moving"));
    if (e.dir && !trash) target(line, l.path);
    return line;
  }

  /** Shows what is chosen, cut and in focus. */
  function mark() {
    const cut = clip?.cut && clip.drive === drive.id ? new Set(clip.paths) : null;
    const first = focus || lines[0]?.path;
    for (const [p, r] of row) {
      r.setAttribute("aria-selected", String(chosen.has(p)));
      r.classList.toggle("cut-out", !!cut?.has(p));
      r.tabIndex = p === first ? 0 : -1;
    }
  }

  function choose() {
    wanted = [];
    mark();
    const some = picked();
    root.classList.toggle("choosing", some.length > 0);
    const sum = some.reduce((n, l) => n + (l.e.size ?? 0), 0);
    const button = (a: Action) => tool(a.icon, a.label, a.run, a.danger ? { class: "tool danger" } : {});
    acts.replaceChildren(
      tool("close", "Choose nothing", () => (chosen.clear(), choose())),
      h("span", { class: "how-many", role: "status" }, [some.length.toLocaleString(), some.every((l) => l.e.dir) ? null : bytes(sum)].filter(Boolean).join(" · ")),
      ...actions().filter((a) => a.label !== "Open" && !a.label.startsWith("Paste")).map(button),
    );
  }

  const picked = () => lines.filter((l) => chosen.has(l.path));
  const only = (l: Line) => {
    // A menu on something that is chosen is for all that is chosen.
    if (!chosen.has(l.path)) {
      chosen.clear();
      chosen.add(l.path);
    }
    focus = anchor = l.path;
    choose();
  };
  const toggle = (l: Line) => {
    if (!chosen.delete(l.path)) chosen.add(l.path);
    focus = anchor = l.path;
    choose();
  };
  const range = (to: Line, add: boolean) => {
    const a = Math.max(0, lines.findIndex((l) => l.path === anchor));
    const b = lines.indexOf(to);
    if (!add) chosen.clear();
    for (const l of lines.slice(Math.min(a, b), Math.max(a, b) + 1)) chosen.add(l.path);
    focus = to.path;
    choose();
  };

  let touched = false;
  let held: ReturnType<typeof setTimeout> | undefined;
  root.addEventListener("pointerdown", (e) => {
    touched = e.pointerType === "touch";
    clearTimeout(held);
    const l = touched ? lineOf(e.target) : null;
    if (!l) return;
    // A long touch chooses, as on every phone.
    held = setTimeout(() => {
      held = undefined;
      toggle(l);
      navigator.vibrate?.(10);
    }, 450);
  });
  for (const t of ["pointerup", "pointercancel", "pointermove"] as const) {
    root.addEventListener(t, (e) => {
      if (t === "pointermove" && Math.hypot(e.movementX, e.movementY) < 4) return;
      if (held) clearTimeout(held);
    });
  }
  const lineOf = (t: EventTarget | null): Line | null => {
    const p = (t as HTMLElement | null)?.closest?.<HTMLElement>("[data-path]")?.dataset.path;
    return p === undefined ? null : (lines.find((l) => l.path === p) ?? null);
  };

  function click(l: Line, e: MouseEvent) {
    if (touched) {
      if (held === undefined) return; // That was a long one.
      held = undefined;
      return chosen.size ? toggle(l) : openLine(l);
    }
    if (e.shiftKey) return range(l, e.ctrlKey || e.metaKey);
    if (e.ctrlKey || e.metaKey) return toggle(l);
    chosen.clear();
    chosen.add(l.path);
    focus = anchor = l.path;
    choose();
    row.get(l.path)?.focus({ preventScroll: true });
  }

  function openLine(l: Line) {
    if (trash) return void toast("Restore it to open it", "info");
    if (l.e.dir) return ways.go(l.path);
    if (l.e.closed) return void toast(CLOSED[l.e.closed], "info");
    last = { where, name: l.path, y: scrollY };
    ways.open(l.path);
  }

  // ── What can be done ──────────────────────────────────────────────────────

  async function change(wishes: Wish[], said?: string): Promise<string[] | null> {
    if (busy || !wishes.length) return null;
    busy = true;
    try {
      const paths = await web.change(drive.id, wishes);
      if (said) toast(said);
      return paths;
    } catch (e) {
      ways.failed(e);
      return null;
    } finally {
      busy = false;
      await refresh();
    }
  }

  const ok = (name: string, except?: string): string | null =>
    !name ? "Enter a name"
    : /[<>:"/\\|?*]/.test(name) || /\.$/.test(name) ? 'Windows does not allow \\ / : * ? " < > | or a dot at the end'
    : entries.some((e) => e.name.toLowerCase() === name.toLowerCase() && e.name.toLowerCase() !== except?.toLowerCase()) ? "This name is taken"
    : null;

  async function rename(l: Line) {
    const dot = l.e.dir ? -1 : l.e.name.lastIndexOf(".");
    const name = await askName("Rename", "Rename", l.e.name, dot > 0 ? dot : l.e.name.length, (n) => (found ? (n ? null : "Enter a name") : ok(n, l.e.name)));
    if (!name || name === l.e.name) return;
    const [to] = (await change([{ do: "rename", from: l.path, to: join(parentOf(l.path), name) }])) ?? [];
    if (to) show(to);
  }

  async function newFolder() {
    const name = await askName("New folder", "Create", "", 0, (n) => ok(n));
    if (!name) return;
    const [to] = (await change([{ do: "mkdir", path: join(path, name) }])) ?? [];
    if (to) show(to);
  }

  async function remove(some: Line[]) {
    const sure = await dialog(`Delete ${named(some)}?`, [h("p", {}, "You can restore it from the Trash, here and in Orbstow.")], [{ label: "Cancel", value: false }, { label: "Delete", value: true, main: true, danger: true }], () => true);
    if (sure) await change(some.map((l) => ({ do: "delete", path: l.path })), `${named(some)} deleted`);
  }

  const restore = (some: Line[]) => change(some.map((l) => ({ do: "restore", path: l.path })), `${named(some)} restored`);

  function copy(some: Line[], cut: boolean) {
    clip = { drive: drive.id, paths: some.map((l) => l.path), cut };
    toast(`${named(some)} ${cut ? "cut" : "copied"}. Paste it in another folder.`, cut ? "cutout" : "copy");
    choose();
  }

  async function paste(into = path) {
    const c = clip;
    if (!c || trash) return;
    if (c.drive !== drive.id) return void toast("Files can be pasted only in the same drive", "info");
    if (c.cut) clip = null;
    await bring(c.paths, into, !c.cut);
  }

  /** Moves or copies to a folder. */
  async function bring(paths: string[], to: string, twice: boolean) {
    const some = paths.filter((p) => twice || parentOf(p).toLowerCase() !== to.toLowerCase());
    const done = await change(some.map((p) => ({ do: twice ? "copy" : "move", from: p, to: join(to, nameOf(p)) })), to === path ? undefined : `${count(some.length, "item")} ${twice ? "copied" : "moved"} to “${nameOf(to) || drive.label}”`);
    if (done && to === path) show(...done);
  }

  async function send(some: Line[]) {
    const to = await pickFolder(drive, "Move to", "Move here", path, some.filter((l) => l.e.dir).map((l) => l.path));
    if (to !== null) await bring(some.map((l) => l.path), to, false);
  }

  function download(some: Line[]) {
    const [one] = some;
    if (some.length === 1 && !one!.e.dir) {
      const a = h("a", { href: `${at(drive.id)}/f/${encodeURIComponent(one!.path.slice(1))}?dl=1`, download: "" });
      document.body.append(a);
      a.click();
      return a.remove();
    }
    // Several ones come as one archive. Their names can be too long for an address.
    const form = h("form", { method: "post", action: `${at(drive.id)}/zip`, hidden: true }, ...some.map((l) => h("input", { name: "p", value: l.path })));
    document.body.append(form);
    form.submit();
    form.remove();
    toast("The archive is on its way", "down");
  }

  function actions(): Action[] {
    const some = picked();
    if (!some.length) return [];
    if (trash) return [{ label: "Restore", icon: "undo", run: () => void restore(some) }];
    const [one] = some;
    const ready = some.some((l) => l.e.dir || !l.e.closed);
    return [
      ...(some.length === 1 ? [{ label: "Open", icon: one!.e.dir ? "folder" : "eye", keys: "Enter", run: () => openLine(one!) } satisfies Action] : []),
      ...(ready ? [{ label: "Download", icon: "down", run: () => download(some) } satisfies Action] : []),
      { label: "Cut", icon: "cutout", keys: "Ctrl+X", apart: true, run: () => copy(some, true) },
      { label: "Copy", icon: "copy", keys: "Ctrl+C", run: () => copy(some, false) },
      ...(some.length === 1 && one!.e.dir && clip?.drive === drive.id ? [{ label: "Paste into it", icon: "paste", run: () => void paste(one!.path) } satisfies Action] : []),
      { label: "Move to", icon: "send", run: () => void send(some) },
      ...(some.length === 1 ? [{ label: "Rename", icon: "pen", keys: "F2", run: () => void rename(one!) } satisfies Action] : []),
      { label: "Delete", icon: "bin", keys: "Del", danger: true, apart: true, run: () => void remove(some) },
    ];
  }

  const adding = (): Action[] => [
    { label: "New folder", icon: "newfolder", run: () => void newFolder() },
    { label: "Upload files", icon: "upload", apart: true, run: () => ways.choose(false, path) },
    { label: "Upload a folder", icon: "folder", run: () => ways.choose(true, path) },
    ...(clip?.drive === drive.id ? [{ label: "Paste", icon: "paste", keys: "Ctrl+V", apart: true, run: () => void paste() } satisfies Action] : []),
  ];

  root.addEventListener("contextmenu", (e) => {
    if ((e.target as HTMLElement).closest("input, .head")) return;
    e.preventDefault();
    clearTimeout(held);
    const l = lineOf(e.target);
    if (l) {
      if (touched) return; // The long touch has chosen it.
      only(l);
      return menu({ x: e.clientX, y: e.clientY }, actions());
    }
    if (trash) return;
    chosen.clear();
    choose();
    menu({ x: e.clientX, y: e.clientY }, [
      ...adding(),
      { label: "Refresh", icon: "refresh", apart: true, run: () => void refresh() },
    ]);
  });
  root.addEventListener("click", (e) => {
    if ((e.target as HTMLElement).closest(".line, .head, .columns") || !chosen.size) return;
    chosen.clear();
    choose();
  });

  // ── Keys ──────────────────────────────────────────────────────────────────

  let typed = { text: "", at: 0 };
  const perLine = () => {
    if (!grid()) return 1;
    const all = [...row.values()];
    const top = all[0]?.offsetTop;
    return Math.max(1, all.findIndex((r) => r.offsetTop !== top));
  };
  function keys(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (e.defaultPrevented || t.closest("input, dialog, .popup, .sends")) return;
    const ctrl = e.ctrlKey || e.metaKey;
    const some = picked();
    const i = lines.findIndex((l) => l.path === focus);
    const on = t.closest("button, a") !== null;
    const step = { ArrowDown: perLine(), ArrowUp: -perLine(), ArrowRight: grid() ? 1 : 0, ArrowLeft: grid() ? -1 : 0, PageDown: 10, PageUp: -10 }[e.key];
    const to = step ? Math.min(lines.length - 1, Math.max(0, i < 0 ? 0 : i + step)) : e.key === "Home" ? 0 : e.key === "End" ? lines.length - 1 : -1;
    const key = e.key.toLowerCase();
    if (to >= 0 && to < lines.length && !e.altKey) {
      const l = lines[to]!;
      while (shown <= to) append();
      if (e.shiftKey) range(l, ctrl);
      else {
        if (!ctrl) {
          chosen.clear();
          chosen.add(l.path);
        }
        focus = anchor = l.path;
        choose();
      }
      row.get(l.path)?.focus();
    } else if (e.key === "Enter" && !on && some.length === 1) openLine(some[0]!);
    else if (e.key === " " && !on && i >= 0) toggle(lines[i]!);
    else if (e.key === "Escape" && (chosen.size || clip?.cut)) (chosen.clear(), clip?.cut && (clip = null), choose());
    else if ((e.key === "Backspace" || (e.altKey && e.key === "ArrowUp")) && path !== ROOT && !trash) ways.go(parentOf(path));
    else if (ctrl && key === "a") (lines.forEach((l) => chosen.add(l.path)), choose());
    else if (ctrl && key === "f") field.focus();
    else if (e.key === "F5" && !ctrl) void refresh();
    else if (trash) return;
    else if (ctrl && key === "v") void paste();
    else if (some.length && e.key === "Delete") void remove(some);
    else if (some.length === 1 && e.key === "F2") void rename(some[0]!);
    else if (some.length && ctrl && (key === "c" || key === "x") && !getSelection()?.toString()) copy(some, key === "x");
    else if (e.key.length === 1 && !ctrl && !e.altKey && !on) {
      // Jumps to a name, as in Windows.
      typed = { text: Date.now() - typed.at < 900 ? typed.text + key : key, at: Date.now() };
      const from = typed.text.length === 1 ? i + 1 : Math.max(0, i);
      const hit = [...lines.slice(from), ...lines.slice(0, from)].find((l) => l.e.name.toLowerCase().startsWith(typed.text));
      if (!hit) return;
      while (!row.has(hit.path)) append();
      chosen.clear();
      only(hit);
      row.get(hit.path)?.focus();
    } else return;
    e.preventDefault();
  }
  document.addEventListener("keydown", keys);

  let asked: ReturnType<typeof setTimeout> | undefined;
  field.addEventListener("input", () => {
    clearTimeout(asked);
    asked = setTimeout(() => void search(), 220);
  });
  field.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      field.value = "";
      void search();
      field.blur();
    } else if (e.key === "ArrowDown" && lines[0]) {
      e.preventDefault();
      only(lines[0]);
      row.get(lines[0].path)?.focus();
    }
  });
  async function search() {
    const text = field.value.trim();
    const mine = ++turn;
    try {
      const r = text ? await web.find(drive.id, path, text) : null;
      if (over || mine !== turn) return;
      found = r && { text, more: r.more, lines: r.entries.map((e) => ({ e, path: e.path!, item: itemOf(e.path!, e) })) };
      chosen.clear();
      arrange();
      paint();
      // The folder may have changed during the search.
      if (!text) void refresh();
    } catch (e) {
      if (!over && mine === turn) ways.failed(e);
    }
  }

  // ── Dragging ──────────────────────────────────────────────────────────────

  function drag(l: Line, e: DragEvent) {
    only(l);
    const some = picked();
    e.dataTransfer!.setData(OURS, JSON.stringify({ drive: drive.id, paths: some.map((x) => x.path) }));
    e.dataTransfer!.effectAllowed = "copyMove";
    const ghost = h("div", { class: "ghost" }, badge(l.e.dir ? "folder" : kindOf(l.item)), h("b", {}, some.length > 1 ? count(some.length, "item") : l.e.name));
    document.body.append(ghost);
    e.dataTransfer!.setDragImage(ghost, 16, 16);
    setTimeout(() => ghost.remove());
    root.classList.add("moving");
  }

  /** Makes a folder take what is dropped on it. */
  function target(el: HTMLElement, to: string) {
    let depth = 0;
    const off = () => ((depth = 0), el.classList.remove("here"));
    el.addEventListener("dragenter", (e) => {
      if (!fits(e, to)) return;
      depth++;
      el.classList.add("here");
      e.preventDefault();
    });
    el.addEventListener("dragover", (e) => {
      if (!fits(e, to)) return;
      e.preventDefault();
      e.stopPropagation();
      e.dataTransfer!.dropEffect = e.dataTransfer!.types.includes(OURS) && !e.ctrlKey ? "move" : "copy";
    });
    el.addEventListener("dragleave", () => --depth <= 0 && off());
    el.addEventListener("drop", (e) => {
      off();
      if (!fits(e, to)) return;
      e.preventDefault();
      e.stopPropagation();
      void take(e, to);
    });
  }
  const fits = (e: DragEvent, to: string) => {
    const kinds = e.dataTransfer?.types ?? [];
    if (kinds.includes(OURS)) return !(chosen.has(to) || [...chosen].some((p) => inside(to, p)));
    return kinds.includes("Files") && drive.open;
  };
  async function take(e: DragEvent, to: string) {
    const ours = e.dataTransfer!.getData(OURS);
    if (!ours) return ways.upload(to, await dropped(e.dataTransfer!));
    const { drive: from, paths } = JSON.parse(ours) as { drive: string; paths: string[] };
    if (from !== drive.id) return void toast("Files can be moved only in the same drive", "info");
    await bring(paths, to, e.ctrlKey);
  }
  if (!trash) target(root, path);

  // ── Staying up to date ────────────────────────────────────────────────────

  /** Chooses these. If the list does not have them yet, as soon as it does. */
  let wanted: string[] = [];
  function show(...paths: string[]) {
    const there = lines.filter((l) => paths.includes(l.path));
    wanted = there.length ? [] : paths;
    if (!there.length) return;
    chosen.clear();
    for (const l of there) chosen.add(l.path);
    focus = anchor = there[0]!.path;
    while (!row.has(focus)) append();
    choose();
    row.get(focus)?.scrollIntoView({ block: "nearest" });
    row.get(focus)?.focus({ preventScroll: true });
  }

  let known = "";
  async function refresh() {
    if (found) return search();
    const mine = ++turn;
    const all = await web.list(drive.id, path).catch((e) => e as Error);
    if (over || mine !== turn) return;
    if (all instanceof Error) {
      clearTimeout(wait);
      if (all instanceof Refused && path !== ROOT) {
        toast("This folder is no longer there", "info");
        return ways.go(parentOf(path));
      }
      if (!entries.length) list.replaceChildren();
      return ways.failed(all);
    }
    const text = JSON.stringify(all);
    if (text === known) return;
    const first = !known;
    const had = row.get(focus) === document.activeElement;
    const y = scrollY;
    const much = shown;
    [known, entries] = [text, all];
    const then = wanted;
    arrange();
    paint();
    wanted = then;
    while (!first && shown < Math.min(much, lines.length)) append();
    if (first && last?.where === where) {
      const back = last;
      last = null;
      show(back.name);
      scrollTo(0, back.y);
    } else if (!first) {
      scrollTo(0, y);
      if (had) row.get(focus)?.focus({ preventScroll: true });
    }
    if (wanted.length) show(...wanted);
  }
  void refresh();

  return {
    refresh,
    files: () => lines.filter((l) => !l.e.dir && !l.e.closed).map((l) => l.item),
    leave: () => {
      over = true;
      closeMenu();
      clearTimeout(wait);
      more.disconnect();
      document.removeEventListener("keydown", keys);
    },
  };
}

/** Lets the user choose a folder. `not`: these and what is in them cannot be chosen. */
export async function pickFolder(drive: DriveShown, title: string, label: string, start: string, not: string[] = []): Promise<string | null> {
  let path = start;
  const trail = h("nav", { class: "trail", "aria-label": "Folders" });
  const list = h("div", { class: "folders", "data-first": true, tabindex: -1 });
  const show = async (to: string) => {
    path = to;
    const steps = to.split("/").filter(Boolean);
    trail.replaceChildren(
      ...[drive.label, ...steps].flatMap((n, i, all) => [
        i ? icon("next") : null,
        i === all.length - 1 ? h("h1", {}, n) : h("button", { type: "button", onclick: () => void show(`/${steps.slice(0, i).join("/")}`) }, n),
      ]).filter((x) => x !== null),
    );
    list.replaceChildren(waiting());
    const all = await web.list(drive.id, to).catch((e) => e as Error);
    if (path !== to) return;
    if (all instanceof Error) return list.replaceChildren(h("p", { class: "none" }, all.message));
    const dirs = all.filter((e) => e.dir).sort((a, b) => order.compare(a.name, b.name));
    const add = h("button", { type: "button", class: "new", onclick: () => void make() }, icon("newfolder"), h("span", {}, "New folder"));
    list.replaceChildren(
      ...dirs.map((e) => {
        const p = join(to, e.name);
        return h("button", { type: "button", disabled: not.some((n) => inside(p, n)), onclick: () => void show(p) }, badge("folder"), h("span", {}, e.name), icon("next"));
      }),
      add,
    );
  };
  const make = async () => {
    const at = path;
    const name = await askName("New folder", "Create", "", 0, (n) => (n ? null : "Enter a name"));
    if (!name) return;
    const r = await web.change(drive.id, [{ do: "mkdir", path: join(at, name) }]).catch((e) => e as Error);
    if (r instanceof Error) toast(r.message, "bad");
    else await show(r[0]!);
  };
  void show(path);
  return dialog<string>(title, [trail, list], [{ label: "Cancel", value: null as unknown as string }, { label, value: "", main: true }], () => path);
}
