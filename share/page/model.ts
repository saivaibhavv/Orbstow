import type { Shown } from "../src/types";
import { h, icon, type Icon } from "./dom";

export type Open = Extract<Shown, { state: "open" }>;
export type Item = Open["items"][number];
export type Kind = "video" | "audio" | "image" | "pdf" | "text" | "code" | "table" | "archive" | "other";

/** Where the files come from: a link, or a drive on the page with all files. */
export let here = location.pathname.replace(/\/$/, "");
export const serveFrom = (place: string) => void (here = place);
export const last = (path: string) => path.slice(path.lastIndexOf("/") + 1);
/** The version keeps a browser from mixing pieces of an old and a new file. */
export const urlOf = (f: Item, q = "") => `${here}/f/${encodeURIComponent(f.path)}?v=${encodeURIComponent(f.version)}${q}`;
export const downloadOf = (f: Item) => `${here}/f/${encodeURIComponent(f.path)}?dl=1`;

const PROSE = /\.(txt|md|log|srt|vtt)$/i;
const ARCHIVE = /\.(zip|rar|7z|tar|gz|tgz|xz|bz2|iso)$/i;

export function kindOf(f: Item): Kind {
  const t = f.type.split("/")[0];
  if (t === "video" || t === "audio" || t === "image") return t;
  if (f.type === "application/pdf") return "pdf";
  if (t === "text") return /\.(csv|tsv)$/i.test(f.path) ? "table" : PROSE.test(f.path) ? "text" : "code";
  return ARCHIVE.test(f.path) ? "archive" : "other";
}

const ICON: Record<Kind | "folder", Icon> = {
  video: "film", audio: "sound", image: "image", pdf: "text", text: "text", code: "code", table: "sheet", archive: "archive", other: "file", folder: "folder",
};
const WORD: Record<Kind, string> = {
  video: "Video", audio: "Audio", image: "Picture", pdf: "PDF", text: "Text", code: "Text", table: "Table", archive: "Archive", other: "File",
};

/** `MP4 video` */
export function typeName(f: Item): string {
  const name = last(f.path);
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1).toUpperCase() : "";
  const word = WORD[kindOf(f)];
  return !ext || ext === word || ext.length > 6 ? word : `${ext} ${word.toLowerCase()}`;
}

/** The coloured sign of a type. */
export const badge = (k: Kind | "folder", big = false) => h("span", { class: big ? "badge big" : "badge", "data-kind": k }, icon(ICON[k]));
