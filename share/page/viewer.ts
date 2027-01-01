// Shows one file: the bar on top, the file, and the way to its neighbours in a folder.
import { bytes, clock, day, h, icon, moment, toast, tool, waiting, type Icon } from "./dom";
import { picture } from "./image";
import { badge, downloadOf, kindOf, last, typeName, urlOf, type Item, type Open } from "./model";
import { player, type Player } from "./player";
import { decode, showText } from "./text";

const TEXT_LIMIT = 1_000_000;
const AHEAD_LIMIT = 8_000_000;

/** Where the visitor was, when the same file is shown again. */
export interface Place {
  time: number;
  playing: boolean;
}

export interface Around {
  /** Closes the file, in a folder. */
  back?: () => void;
  /** All files of the same folder, in the order of the list. */
  among?: Item[];
  /** Every file of the link. */
  all?: () => Item[];
  go?: (f: Item) => void;
}

export interface Screen {
  /** Something else than the file changed, such as its name or the rules of the link. */
  rules(s: Open, f: Item, around: Around): void;
  /** To go on from there with a new version. */
  place(): Place | undefined;
  leave(): void;
}

let clicked = 0;
/** A download was started on this page a moment ago. */
export const tookOne = () => Date.now() - clicked < 60_000;

export const download = (href: string, label = "Download", name = label) =>
  h("a", { class: "button main", href, download: "", "aria-label": name, onclick: () => (clicked = Date.now()) }, icon("down"), h("span", {}, label));

const until = (s: Open) => (s.expires ? `Available until ${new Date(s.expires).toLocaleDateString(undefined, { day: "numeric", month: "long" })}` : null);

export function bar(lead: Node, title: string, info: (string | null)[], ...actions: (Node | null | false)[]) {
  return h("header", {}, lead, h("div", { class: "name" }, h("b", { title }, title), h("span", {}, info.filter(Boolean).join(" · "))), ...actions);
}

/** Name, size and date in the middle, for everything without a preview. */
const plain = (s: Open, f: Item, text: string, i: Icon | null = null) =>
  h(
    "div",
    { class: "plain" },
    i ? h("div", { class: "icon" }, icon(i)) : badge(kindOf(f), true),
    h("h1", {}, last(f.path)),
    h("p", {}, text),
    s.viewOnly ? null : download(downloadOf(f), `Download (${bytes(f.size)})`),
  );

/** Said openly, because visitors should know it. */
export const NOTE = "The sender can see when and on what kind of device this link is opened, and roughly where.";

/** One file. */
export function view(app: HTMLElement, first: Open, item: Item, near: Around, from?: Place, outer?: Screen): Screen {
  let [s, f, around] = [first, item, near];
  const k = kindOf(f);
  const page = document.documentElement;
  const stage = h("main", { class: "stage", "data-kind": k });
  const top = h("div", { class: "top" });
  const facts = new Map<string, string>();
  let over = false;
  let stop = () => {};
  let current: HTMLMediaElement | null = null;
  let book: { at(): number } | null = null;

  // Films, music and pictures are shown in the dark, as in a cinema.
  page.classList.toggle("dark", !s.limited && ["video", "audio", "image"].includes(k));
  page.classList.toggle("over", !s.limited && k === "video");

  const neighbour = (d: number) => {
    const all = around.among ?? [];
    const at = all.findIndex((i) => i.path === f.path);
    return at < 0 ? undefined : all[at + d];
  };
  const step = (d: number) => {
    const to = neighbour(d);
    if (to) around.go?.(to);
  };

  // ── Details ───────────────────────────────────────────────────────────────

  let side: HTMLElement | null = null;
  const details = () => {
    if (side) return close();
    const rows: [string, string | null | undefined][] = [
      ["Type", typeName(f)],
      ["Size", bytes(f.size)],
      ...facts,
      ["Changed", moment(f.mtime)],
      ["Folder", f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : null],
      ["Link ends", s.own ? null : s.expires ? moment(s.expires) : "Never"],
      ["Download", s.viewOnly ? "Not allowed" : null],
    ];
    const list = rows.filter((r) => r[1]).flatMap(([a, b]) => [h("dt", {}, a), h("dd", {}, b!)]);
    side = h("aside", { class: "side", "aria-label": "Details" }, h("div", { class: "side-top" }, h("h2", {}, "Details"), tool("close", "Close", () => close())), h("p", { class: "full-name" }, last(f.path)), h("dl", {}, ...list), s.own ? null : h("p", { class: "note" }, NOTE));
    app.append(side);
    side.querySelector("button")?.focus({ preventScroll: true });
  };
  const close = () => {
    const had = side?.contains(document.activeElement);
    side?.remove();
    side = null;
    if (had) top.querySelector<HTMLElement>(".about")?.focus({ preventScroll: true });
  };

  // ── Bar and arrows ────────────────────────────────────────────────────────

  const among = (around.among ?? []).length > 1;
  const arrows = h("nav", { class: "steps", "aria-label": "Files" });
  const paint = () => {
    const all = around.among ?? [];
    const at = all.findIndex((i) => i.path === f.path);
    const info = [bytes(f.size), all.length > 1 && at >= 0 ? `${at + 1} of ${all.length}` : day(f.mtime), until(s)];
    const lead = around.back
      ? h("span", { class: "lead" }, tool("back", "Back to the folder", around.back), badge(k))
      : badge(k);
    top.replaceChildren(
      bar(lead, last(f.path), info, tool("info", "Details", details, { class: "tool about" }), !s.viewOnly && (!s.limited || !!around.back) && download(downloadOf(f))),
    );
    const arrow = (d: number, i: Icon, label: string) => {
      const to = neighbour(d);
      return to ? tool(i, label, () => step(d), { class: `tool step ${i}`, title: last(to.path) }) : null;
    };
    arrows.replaceChildren(...[arrow(-1, "prev", "Previous file"), arrow(1, "next", "Next file")].filter((b) => b !== null));
    document.title = last(f.path);
  };
  paint();
  app.replaceChildren(top, stage, arrows);

  const keys = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey || e.target instanceof HTMLInputElement) return;
    if (e.key === "Escape") {
      if (side) close();
      else if (!document.fullscreenElement) around.back?.();
    } else if (e.key === "i") details();
    else if (current && e.key.startsWith("Arrow")) {
      if (!e.shiftKey || !["ArrowLeft", "ArrowRight"].includes(e.key)) return;
      e.preventDefault();
      step(e.key === "ArrowLeft" ? -1 : 1);
    }
    // In a film the arrows move within the film, so there they need Shift.
    else if (e.key === "ArrowLeft" || e.key === "PageUp") (e.key !== "PageUp" || k === "image") && step(-1);
    else if (e.key === "ArrowRight" || e.key === "PageDown") (e.key !== "PageDown" || k === "image") && step(1);
  };
  addEventListener("keydown", keys);

  const fill = (...parts: Node[]) => {
    stage.replaceChildren(...parts);
  };
  const nothing = (text: string) => {
    if (over) return;
    stop();
    stop = () => {};
    current = null;
    page.classList.remove("over", "idle");
    fill(plain(s, f, text));
  };

  // ── The file ──────────────────────────────────────────────────────────────

  if (s.limited) fill(plain(s, f, "Each download counts, so there is no preview."));
  else if (k === "image") {
    fill(waiting());
    const img = h("img", { alt: last(f.path) });
    img.onload = () => {
      if (over) return;
      if (img.naturalWidth) facts.set("Dimensions", `${img.naturalWidth} × ${img.naturalHeight}`);
      const p = picture(img, step);
      stop = p.stop;
      fill(p.root);
      // The next picture is ready before it is asked for.
      const next = neighbour(1);
      if (next && kindOf(next) === "image" && next.size < AHEAD_LIMIT) new Image().src = urlOf(next);
    };
    img.onerror = () => nothing("This browser can't show this picture.");
    img.src = urlOf(f);
  } else if (k === "video" || k === "audio") {
    fill(waiting());
    media(k).catch((e) => {
      console.warn(e);
      nothing(k === "video" ? "This browser can't play this film." : "This browser can't play this sound.");
    });
  } else if (k === "pdf") {
    fill(waiting());
    import("./pdf")
      .then((m) => m.showPdf(urlOf(f), stage, from?.time ?? 0, !s.viewOnly))
      .then((b) => {
        if (over) return b.stop();
        [stop, book] = [b.stop, b];
        facts.set("Pages", stage.querySelector(".count span")?.textContent?.replace("/ ", "") ?? "");
      })
      .catch((e) => {
        console.warn(e);
        nothing((e as Error).name === "PasswordException" ? "This PDF has a password of its own." : "This PDF can't be shown.");
      });
  } else if (k === "text" || k === "code" || k === "table") {
    fill(waiting());
    const part = f.size > TEXT_LIMIT;
    fetch(urlOf(f), { headers: part ? { range: `bytes=0-${TEXT_LIMIT - 1}` } : {} })
      .then(async (r) => {
        if (!r.ok) throw new Error(String(r.status));
        const text = decode(await r.arrayBuffer(), part);
        if (over) return;
        showText(stage, text, k, /\.tsv$/i.test(f.path), part, !s.viewOnly);
        const box = stage.firstElementChild;
        if (from && box) box.scrollTop = from.time;
      })
      .catch(() => nothing("This text can't be shown."));
  } else fill(plain(s, f, "There is no preview for this type of file."));

  async function media(k: "video" | "audio") {
    const el = h(k, { playsinline: true, preload: "metadata", ...(s.viewOnly ? { controlslist: "nodownload" } : {}) });
    el.addEventListener("contextmenu", (e) => s.viewOnly && e.preventDefault());
    let shown: Player | null = null;
    let sources = () => {};
    const close = () => {
      sources();
      shown?.stop();
      el.removeAttribute("src");
      el.load();
    };
    stop = close;
    const again = () => {
      const at = { time: el.currentTime, playing: true };
      leave();
      // The page keeps the first one, also after several tries.
      const kept = outer ?? screen;
      Object.assign(kept, view(app, s, f, around, at, kept));
    };
    const place = () => {
      if (over || shown) return;
      current = el;
      const [prev, next] = [neighbour(-1), neighbour(1)];
      const words = (around.all?.() ?? []).find((i) => /\.(srt|vtt)$/i.test(i.path) && i.path.replace(/\.[^./]+$/, "") === f.path.replace(/\.[^./]+$/, ""));
      const song = (i: Item | undefined) => k === "audio" && i && kindOf(i) === "audio";
      shown = player(el, {
        name: last(f.path),
        id: `${location.pathname}#${f.path}@${f.version}`,
        from,
        subtitles: words && urlOf(words),
        prev: song(prev) ? () => around.go?.(prev!) : undefined,
        next: song(next) ? () => around.go?.(next!) : undefined,
        retry: again,
      });
      fill(shown.root);
      if (Number.isFinite(el.duration)) facts.set("Length", clock(el.duration));
      if (k === "video" && (el as HTMLVideoElement).videoWidth) facts.set("Dimensions", `${(el as HTMLVideoElement).videoWidth} × ${(el as HTMLVideoElement).videoHeight}`);
      el.onerror = () => {
        // The connection broke, or the file is not there any more.
        if (over) return;
        const resume = h("button", { type: "button", class: "button main", onclick: again }, icon("refresh"), "Try again");
        shown?.root.append(h("div", { class: "broken", role: "alert" }, h("p", {}, "The playback stopped."), resume));
      };
    };
    const natively = (src: string) =>
      new Promise<boolean>((ok) => {
        el.onloadedmetadata = () => ok(k === "audio" || (el as HTMLVideoElement).videoWidth > 0);
        el.onerror = () => ok(false);
        el.src = src;
      });
    if (f.playable) {
      if (await natively(urlOf(f, "&play=1"))) return place();
      throw new Error("the prepared film does not play");
    }
    const container = ["video/mp4", "video/quicktime", "video/webm", "video/ogg"].includes(f.type) || k === "audio";
    // Ordinary files start at once. A look inside follows, because a browser says nothing when it
    // plays a film without its sound.
    const converter = import("./convert");
    converter.catch(() => {});
    const easy = container && (await natively(urlOf(f)));
    if (over) return;
    if (easy) {
      place();
      if (k === "audio") {
        const art = await (await converter).tagsOf(urlOf(f));
        if (over) return;
        const src = art.picture && URL.createObjectURL(art.picture);
        if (src) sources = () => URL.revokeObjectURL(src);
        if (art.artist) facts.set("Artist", art.artist);
        if (art.album) facts.set("Album", art.album);
        (shown as Player | null)?.tags(art.title, [art.artist, art.album].filter(Boolean).join(" · "), src);
        return;
      }
    }
    const { plan } = await converter;
    const p = await plan(urlOf(f), el, easy ? f.type.replace("quicktime", "mp4") : null).catch((e) => {
      if (easy) return null;
      throw e;
    });
    if (over) return p?.stop();
    if (!p || p.native) return;
    const [time, playing, broken] = [el.currentTime, !el.paused, el.onerror];
    el.onerror = null;
    sources = p.stop;
    if (!easy) el.addEventListener("loadeddata", place, { once: true });
    await p.play(el);
    if (over) return p.stop();
    if (time) el.currentTime = time;
    if (playing) void el.play().catch(() => {});
    place();
    el.onerror ??= broken;
    if (p.note) toast(p.note, "info");
  }

  const leave = () => {
    over = true;
    removeEventListener("keydown", keys);
    close();
    stop();
    stop = () => {};
    page.classList.remove("dark", "over", "idle");
  };
  const screen: Screen = {
    rules(next, now, near) {
      [s, f, around] = [next, now, near];
      paint();
      if (side) {
        close();
        details();
      }
    },
    place() {
      if (current) return { time: current.currentTime, playing: !current.paused };
      if (book) return { time: book.at(), playing: false };
      const box = stage.querySelector(".writing, .sheet");
      return box ? { time: box.scrollTop, playing: false } : undefined;
    },
    leave,
  };
  if (among) stage.classList.add("among");
  return screen;
}
