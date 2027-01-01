// The list of a shared folder.
import { bytes, day, h, icon, keep, retool, tool, waiting } from "./dom";
import { badge, downloadOf, here, kindOf, last, type Item, type Open } from "./model";
import { thumb } from "./thumb";
import { bar, download, NOTE } from "./viewer";
import type { Progress } from "../src/types";

type Sort = "name" | "date" | "size";
const SORTS: Record<Sort, string> = { name: "Name", date: "Date", size: "Size" };
const MANY = 8;

const order = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
let sort: Sort = (keep.get("sort") as Sort) in SORTS ? (keep.get("sort") as Sort) : "name";
let asked = "";

export function sorted(files: Item[]): Item[] {
  const by = (a: Item, b: Item) => (sort === "date" ? b.mtime - a.mtime : sort === "size" ? b.size - a.size : 0);
  return [...files].sort((a, b) => by(a, b) || order.compare(a.path, b.path));
}

export const inside = (s: Open, dir: string) => s.items.filter((i) => i.path.startsWith(dir) && !i.path.slice(dir.length).includes("/"));

const files = (n: number) => `${n} ${n === 1 ? "file" : "files"}`;

/** `dir` is empty or ends with a slash. */
export function folder(app: HTMLElement, s: Open, dir: string, go: (to: string) => void) {
  document.title = s.name;
  const below = s.items.filter((i) => i.path.startsWith(dir));
  const folders = new Map<string, Item[]>();
  for (const i of below) {
    const [first, ...rest] = i.path.slice(dir.length).split("/");
    if (!rest.length) continue;
    const of = folders.get(first!);
    if (of) of.push(i);
    else folders.set(first!, [i]);
  }
  const mine = inside(s, dir);
  const media = mine.filter((f) => ["image", "video"].includes(kindOf(f))).length;
  const chosen = keep.get("look");
  let grid = chosen ? chosen === "grid" : media > 3 && media > (mine.length + folders.size) / 2;

  const steps = dir.split("/").filter(Boolean);
  const trail = h(
    "nav",
    { class: "trail", "aria-label": "Folders" },
    ...[s.name, ...steps].flatMap((n, i, all) => [
      i ? icon("next") : null,
      i === all.length - 1 ? h("h1", { "aria-current": "page" }, n) : h("button", { type: "button", onclick: () => go(i ? `${steps.slice(0, i).join("/")}/` : "") }, n),
    ]).filter((x) => x !== null),
  );
  const field = h("input", { type: "search", placeholder: "Search", "aria-label": "Search in this folder", value: asked });
  const by = h("select", { "aria-label": "Sort by" }, ...(Object.keys(SORTS) as Sort[]).map((k) => h("option", { value: k, selected: k === sort }, SORTS[k])));
  const look = tool("grid", "Show as tiles", () => {
    grid = !grid;
    keep.set("look", grid ? "grid" : "list");
    fill();
  });
  const list = h("div", {});
  const none = h("p", { class: "none", hidden: true }, "Nothing found.");

  const fill = () => {
    retool(look, grid ? "list" : "grid", grid ? "Show as a list" : "Show as tiles");
    list.className = grid ? "tiles" : "rows";
    const part = (name: string, lines: Node[]) =>
      lines.length ? [h("section", {}, h("h2", { class: folders.size && mine.length && !word ? "" : "only" }, name), h("ul", {}, ...lines))] : [];
    const word = asked.trim().toLowerCase();
    // A search looks into the folders below as well.
    const found = word ? below.filter((i) => i.path.slice(dir.length).toLowerCase().includes(word)) : mine;
    const names = word ? [] : [...folders.keys()].sort(order.compare);
    const dirs = names.map((n) => {
      const of = folders.get(n)!;
      const info = `${files(of.length)} · ${bytes(of.reduce((a, i) => a + i.size, 0))}`;
      return h("li", { class: "dir" }, h("button", { type: "button", class: "item", onclick: () => go(`${dir}${n}/`) }, h("span", { class: "sign" }, badge("folder")), h("span", { class: "name" }, h("b", { title: n }, n), h("span", {}, info)), grid ? null : icon("next")));
    });
    const rows = sorted(found).map((f) => {
      const name = last(f.path);
      const where = word && f.path.slice(dir.length).includes("/") ? f.path.slice(dir.length, f.path.lastIndexOf("/")) : null;
      const sign = h("span", { class: "sign" }, badge(kindOf(f), grid));
      if (grid && f.ready && !s.limited) thumb(sign, f);
      if (!f.ready) {
        const so = h("span", { class: "so", "data-path": f.path }, "Getting ready");
        return h("li", { class: "waits" }, h("div", { class: "item" }, sign, h("span", { class: "name" }, h("b", { title: name }, name), so)), h("span", { class: "tool get" }, waiting()));
      }
      return h(
        "li",
        {},
        h("button", { type: "button", class: "item", onclick: () => go(f.path) }, sign, h("span", { class: "name" }, h("b", { title: name }, name), h("span", {}, [where, bytes(f.size), day(f.mtime)].filter(Boolean).join(" · "))), ...(grid ? [] : [h("span", { class: "col" }, where ?? day(f.mtime)), h("span", { class: "col size" }, bytes(f.size))])),
        s.viewOnly ? null : h("a", { class: "tool get", href: downloadOf(f), download: "", "aria-label": `Download ${name}`, title: "Download" }, icon("down")),
      );
    });
    list.replaceChildren(...part("Folders", dirs), ...part("Files", rows));
    none.hidden = list.childElementCount > 0;
    progress(s.progress);
  };
  field.addEventListener("input", () => {
    asked = field.value;
    fill();
  });
  by.addEventListener("change", () => {
    sort = by.value as Sort;
    keep.set("sort", sort);
    fill();
  });
  fill();

  const total = s.items.reduce((n, i) => n + i.size, 0);
  const left = s.items.filter((i) => !i.ready).length;
  const ends = s.expires ? `Available until ${new Date(s.expires).toLocaleDateString(undefined, { day: "numeric", month: "long" })}` : null;
  const empty = h("div", { class: "plain" }, badge("folder", true), h("h1", {}, "This folder is empty"));
  const lead = steps.length ? tool("back", "Back", () => go(steps.length > 1 ? `${steps.slice(0, -1).join("/")}/` : "")) : badge("folder");
  app.replaceChildren(
    bar(lead, s.name, [files(s.items.length), bytes(total), left ? `${left} still uploading` : ends], !s.viewOnly && left < s.items.length && download(`${here}/zip`, "Download all")),
    s.items.length
      ? h("main", { class: "list" }, h("div", { class: "head" }, trail, h("div", { class: "tools" }, below.length > MANY || asked ? h("label", { class: "search" }, icon("search"), field) : null, by, look)), list, none, h("p", { class: "note" }, NOTE))
      : h("main", { class: "stage" }, empty),
  );
  progress(s.progress);
}

/** Shows how far the sender is with one of the files. */
export function progress(p: Progress | null) {
  if (!p?.total) return;
  const at = document.querySelector(`.so[data-path="${CSS.escape(p.path)}"]`);
  if (at) at.textContent = `Uploading, ${Math.floor((p.done / p.total) * 100)} %`;
}

/** A search belongs to the folder in which it was made. */
export const forget = () => (asked = "");
