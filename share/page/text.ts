// Text, code and tables.
import { h, icon, keep, toast, tool } from "./dom";
import type { Kind } from "./model";

const [ROWS, COLUMNS] = [2_000, 60];

/** Old text files from Windows are not UTF-8. `part`: the last letter may be cut in the middle. */
export function decode(data: ArrayBuffer, part: boolean): string {
  const b = new Uint8Array(data);
  if (b[0] === 0xff && b[1] === 0xfe) return new TextDecoder("utf-16le").decode(data);
  if (b[0] === 0xfe && b[1] === 0xff) return new TextDecoder("utf-16be").decode(data);
  const text = new TextDecoder().decode(data);
  return (part ? text.slice(0, -4) : text).includes("\ufffd") ? new TextDecoder("windows-1252").decode(data) : text;
}

/** Rows and fields of a CSV file, with the separator it uses. */
export function table(text: string, tabs: boolean): string[][] {
  // Separators inside of quotes belong to the text.
  const head = text.slice(0, 20_000).replace(/"(?:[^"]|"")*"/g, "").split(/[\r\n]/, 1)[0]!;
  const count = (c: string) => head.split(c).length;
  const cut = tabs ? "\t" : ([",", ";", "\t", "|"] as const).reduce((a, b) => (count(b) > count(a) ? b : a));
  const rows: string[][] = [];
  let [row, field, quoted]: [string[], string, boolean] = [[], "", false];
  for (let i = 0; i < text.length && rows.length <= ROWS; i++) {
    const c = text[i]!;
    if (quoted) {
      if (c !== '"') field += c;
      else if (text[i + 1] === '"') (field += c), i++;
      else quoted = false;
    } else if (c === '"' && !field) quoted = true;
    else if (c === cut) row.push(field), (field = "");
    else if (c === "\n") rows.push([...row, field]), (row = []), (field = "");
    else if (c !== "\r") field += c;
  }
  if (field || row.length) rows.push([...row, field]);
  return rows;
}

export function showText(into: HTMLElement, text: string, kind: Kind, tabs: boolean, part: boolean, copy: boolean) {
  const cut = (what: string) => toast(`${what} Download the file to see all of it.`, "info");
  if (kind === "table") {
    const rows = table(text, tabs);
    const wide = Math.min(COLUMNS, Math.max(0, ...rows.slice(0, 50).map((r) => r.length)));
    if (wide > 1) {
      const line = (r: string[], tag: "td" | "th") => Array.from({ length: wide }, (_, i) => h(tag, tag === "th" ? { scope: "col" } : {}, r[i] ?? ""));
      const body = rows.slice(1, ROWS).map((r, i) => h("tr", {}, h("th", { scope: "row" }, String(i + 2)), ...line(r, "td")));
      into.replaceChildren(h("div", { class: "sheet", tabindex: 0 }, h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, "1"), ...line(rows[0]!, "th"))), h("tbody", {}, ...body))));
      if (part || rows.length > ROWS) cut("These are the first rows.");
      return;
    }
  }
  const lines = text.split("\n").length;
  const numbers = h("pre", { class: "numbers", "aria-hidden": "true" }, Array.from({ length: lines }, (_, i) => i + 1).join("\n"));
  const words = h("pre", { class: "text" }, text);
  const box = h("div", { class: "writing", tabindex: 0 }, numbers, words);
  const name = `wrap-${kind === "text" ? "text" : "code"}`;
  const wrap = tool("wrap", "Wrap long lines", () => set(!box.classList.contains("wrap")));
  const set = (on: boolean) => {
    box.classList.toggle("wrap", on);
    wrap.setAttribute("aria-pressed", String(on));
    keep.set(name, on ? "on" : "off");
  };
  set((keep.get(name) ?? (kind === "text" ? "on" : "off")) === "on");
  const all = h(
    "button",
    {
      type: "button", class: "tool wide",
      onclick: () =>
        navigator.clipboard.writeText(text).then(
          () => toast("Copied"),
          () => toast("This browser does not allow copying", "info"),
        ),
    },
    icon("copy"),
    "Copy",
  );
  into.replaceChildren(box, h("div", { class: "pill", role: "toolbar", "aria-label": "Text" }, wrap, copy ? all : null));
  if (part) cut("This is the beginning.");
  box.focus({ preventScroll: true });
}
