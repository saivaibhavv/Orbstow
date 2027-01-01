import type { Shown } from "../src/types";
import { bytes, h, icon, type Icon } from "./dom";

type Open = Extract<Shown, { state: "open" }>;
type File = Open["items"][number];

const app = document.getElementById("app")!;
const here = location.pathname.replace(/\/$/, "");
const TEXT_LIMIT = 1_000_000;

const last = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const urlOf = (f: File, q = "") => `${here}/f/${encodeURIComponent(f.path)}${q}`;
const kind = (f: File): "video" | "audio" | "image" | "pdf" | "text" | "other" => {
  const t = f.type.split("/")[0]!;
  if (t === "video" || t === "audio" || t === "image" || t === "text") return t;
  return f.type === "application/pdf" ? "pdf" : "other";
};
const ICON: Record<ReturnType<typeof kind>, Icon> = { video: "film", audio: "sound", image: "image", pdf: "text", text: "text", other: "file" };

const center = (i: Icon, title: string, text?: string, ...more: Node[]) =>
  h("main", { class: "center" }, h("div", { class: "icon" }, icon(i)), h("h1", {}, title), text ? h("p", {}, text) : null, ...more);
const waiting = () => h("div", { class: "spin", role: "status", "aria-label": "Loading" });
const wait = (s: number) => (s > 90 ? `${Math.ceil(s / 60)} minutes` : `${s} seconds`);

async function load() {
  app.replaceChildren(h("main", { class: "center" }, waiting()));
  try {
    const r = await fetch(`${here}/info`);
    if (!r.ok && r.status !== 429) throw new Error(String(r.status));
    show((await r.json()) as Shown);
  } catch {
    const again = h("button", { onclick: () => void load() }, "Try again");
    app.replaceChildren(center("gone", "The page did not load", "Check your connection.", again));
  }
}

function show(s: Shown) {
  if (s.state === "gone") return app.replaceChildren(center("gone", "This link does not work", "It was turned off, or the address is not complete."));
  if (s.state === "expired") return app.replaceChildren(center("gone", "This link has expired", "Ask for a new one."));
  if (s.state === "used-up") return app.replaceChildren(center("gone", "This file was downloaded as often as allowed", "Ask for a new link."));
  if (s.state === "soon") {
    setTimeout(() => void load(), 15_000);
    return app.replaceChildren(center("file", `“${s.name}” is almost ready`, "The sender's PC is still preparing this file. The page opens it on its own."));
  }
  if (s.state === "password") return app.replaceChildren(ask(s.wait));
  document.title = s.name;
  if (s.kind === "folder") folder(s);
  else if (s.items[0]) view(s, s.items[0]);
}

function ask(paused?: number): Node {
  const field = h("input", { type: "password", name: "password", placeholder: "Password", "aria-label": "Password", autocomplete: "current-password", required: true });
  const error = h("p", { class: "error", role: "alert" }, paused ? `Too many tries. Wait ${wait(paused)}.` : "");
  const button = h("button", { class: "main" }, "Open");
  const form = h("form", {}, field, button, error);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    button.disabled = true;
    error.textContent = "";
    try {
      const r = await fetch(`${here}/unlock`, { method: "POST", body: JSON.stringify({ password: field.value }) });
      const s = (await r.json()) as Shown | { state: "unlocked" };
      if (s.state === "unlocked") return void load();
      if (s.state !== "password") return show(s);
      error.textContent = s.wait ? `Too many tries. Wait ${wait(s.wait)}.` : "That password is not right.";
      field.select();
    } catch {
      error.textContent = "No connection. Try again.";
    } finally {
      button.disabled = false;
    }
  });
  queueMicrotask(() => field.focus());
  return center("lock", "This link has a password", undefined, form);
}

const download = (href: string, label = "Download") => h("a", { class: "button main", href, download: "", "aria-label": label }, icon("down"), h("span", {}, label));

const until = (s: Open) => (s.expires ? `until ${new Date(s.expires).toLocaleDateString(undefined, { day: "numeric", month: "long" })}` : null);

function header(s: Open, title: string, info: string, href: string | null, back?: () => void) {
  return h(
    "header",
    {},
    back ? h("button", { class: "round bare", "aria-label": "Back to the folder", onclick: back }, icon("back")) : h("img", { src: "/icon.svg", alt: "" }),
    h("div", { class: "name" }, h("b", { title }, title), h("span", {}, [info, until(s)].filter(Boolean).join(" · "))),
    href && !s.viewOnly ? download(href) : null,
  );
}

let leave = () => {};

/** One file. In a folder the neighbours can be reached with the arrows. */
function view(s: Open, f: File, back?: () => void, among: File[] = []) {
  leave();
  const name = last(f.path);
  const stage = h("main", { class: "stage" });
  const k = kind(f);
  app.replaceChildren(header(s, name, bytes(f.size), s.limited && !back ? null : urlOf(f, "?dl=1"), back), stage);
  if (s.limited) return stage.replaceWith(center(ICON[k], name, `${bytes(f.size)}. Each download counts, so there is no preview.`, download(urlOf(f, "?dl=1"))));

  let over = false;
  let stop = () => {};
  const at = among.indexOf(f);
  const step = (d: number) => {
    const to = among[at + d];
    if (to) view(s, to, back, among);
  };
  const keys = (e: KeyboardEvent) => {
    if (e.key === "Escape" && back && !document.fullscreenElement) back();
    // In a film the arrows move within the film.
    if (e.target instanceof HTMLMediaElement || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === "ArrowLeft") step(-1);
    if (e.key === "ArrowRight") step(1);
  };
  addEventListener("keydown", keys);
  leave = () => {
    over = true;
    removeEventListener("keydown", keys);
    stop();
    leave = () => {};
  };

  const arrows = () => {
    if (at > 0) stage.append(h("button", { class: "round step prev", "aria-label": "Previous", onclick: () => step(-1) }, icon("prev")));
    if (at >= 0 && at < among.length - 1) stage.append(h("button", { class: "round step next", "aria-label": "Next", onclick: () => step(1) }, icon("next")));
  };
  const nothing = (text: string) => {
    if (over) return;
    stop();
    stage.replaceChildren(center(ICON[k], name, text, ...(s.viewOnly ? [] : [download(urlOf(f, "?dl=1"))])));
    arrows();
  };
  const note = (text: string) => stage.append(h("div", { class: "note", role: "status" }, text));

  stage.append(waiting());
  arrows();
  if (k === "image") {
    const img = h("img", { class: "photo", alt: name });
    img.onload = () => !over && (stage.replaceChildren(img), arrows());
    img.onerror = () => nothing("Your browser can't show this picture.");
    img.src = urlOf(f);
  } else if (k === "video" || k === "audio") {
    media(f, k).catch((e) => {
      console.warn(e);
      nothing(k === "video" ? "Your browser can't play this film." : "Your browser can't play this sound.");
    });
  } else if (k === "pdf") {
    import("./pdf")
      .then((m) => m.showPdf(urlOf(f), stage))
      .then((end) => {
        if (over) return end();
        stop = end;
        arrows();
      })
      .catch((e) => {
        console.warn(e);
        nothing((e as Error).name === "PasswordException" ? "This PDF has a password." : "This PDF can't be shown.");
      });
  } else if (k === "text") {
    fetch(urlOf(f), { headers: f.size > TEXT_LIMIT ? { range: `bytes=0-${TEXT_LIMIT - 1}` } : {} })
      .then(async (r) => {
        if (!r.ok) throw new Error(String(r.status));
        const text = decode(await r.arrayBuffer());
        if (over) return;
        stage.replaceChildren(h("pre", { tabindex: 0 }, text));
        if (f.size > TEXT_LIMIT) note("This is the beginning. Download the file to see all of it.");
        arrows();
      })
      .catch(() => nothing("This text can't be shown."));
  } else {
    nothing(`${bytes(f.size)}. There is no preview for this type of file.`);
  }

  async function media(f: File, k: "video" | "audio") {
    const el = h(k, { controls: true, playsinline: true, preload: "metadata", ...(s.viewOnly ? { controlslist: "nodownload" } : {}) });
    if (s.viewOnly) el.addEventListener("contextmenu", (e) => e.preventDefault());
    const place = () => {
      if (over) return;
      stage.replaceChildren(k === "video" ? el : h("div", { class: "sound" }, h("div", { class: "icon" }, icon("sound")), h("h1", {}, name), el));
      arrows();
      if (k === "video") el.focus({ preventScroll: true });
    };
    const natively = (src: string) =>
      new Promise<boolean>((ok) => {
        el.onloadedmetadata = () => ok(k === "audio" || (el as HTMLVideoElement).videoWidth > 0);
        el.onerror = () => ok(false);
        el.src = src;
      });
    stop = () => {
      el.removeAttribute("src");
      el.load();
    };
    if (f.playable) {
      if (await natively(urlOf(f, "?play=1"))) return place();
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
      if (k === "audio") return;
    }
    const { plan } = await converter;
    const p = await plan(urlOf(f), el, easy ? f.type.replace("quicktime", "mp4") : null).catch((e) => {
      if (easy) return null;
      throw e;
    });
    if (over) return p?.stop();
    if (!p || p.native) return;
    const [time, playing] = [el.currentTime, !el.paused];
    el.onerror = null;
    stop = () => {
      p.stop();
      el.removeAttribute("src");
      el.load();
    };
    if (!easy) el.addEventListener("loadeddata", place, { once: true });
    await p.play(el);
    el.onerror = () => nothing("Your browser can't play this film.");
    if (time) el.currentTime = time;
    if (playing) void el.play().catch(() => {});
    if (over) return p.stop();
    place();
    if (p.note) note(p.note);
  }
}

/** Old text files from Windows are not UTF-8. */
function decode(data: ArrayBuffer): string {
  const b = new Uint8Array(data);
  if (b[0] === 0xff && b[1] === 0xfe) return new TextDecoder("utf-16le").decode(data);
  const text = new TextDecoder().decode(data);
  return text.slice(0, -4).includes("\ufffd") ? new TextDecoder("windows-1252").decode(data) : text;
}

/** A shared folder. The place inside it is kept in the address, so Back works. */
function folder(s: Open) {
  const total = s.items.reduce((n, i) => n + i.size, 0);
  const order = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
  const paint = () => {
    leave();
    let at = "";
    try {
      at = decodeURIComponent(location.hash.slice(1));
    } catch {
      // A damaged address shows the top of the folder.
    }
    const open = s.items.find((i) => i.path === at);
    const dir = open ? at.slice(0, at.lastIndexOf("/") + 1) : at.endsWith("/") ? at : "";
    const inside = s.items.filter((i) => i.path.startsWith(dir));
    const files = inside.filter((i) => !i.path.slice(dir.length).includes("/")).sort((a, b) => order.compare(a.path, b.path));
    if (open) return view(s, open, () => go(dir), files);

    const folders = new Map<string, File[]>();
    for (const i of inside) {
      const [first, ...rest] = i.path.slice(dir.length).split("/");
      if (rest.length) folders.set(first!, [...(folders.get(first!) ?? []), i]);
    }
    const names = [...folders.keys()].sort(order.compare);
    const steps = dir.split("/").filter(Boolean);
    const trail = h(
      "nav",
      { class: "trail", "aria-label": "Folders" },
      h("button", { onclick: () => go("") }, s.name),
      ...steps.flatMap((n, k) => [h("button", { onclick: () => go(`${steps.slice(0, k + 1).join("/")}/`) }, `/ ${n}`)]),
    );
    const list = h(
      "ul",
      {},
      ...names.map((n) => {
        const of = folders.get(n)!;
        const info = `${of.length} ${of.length === 1 ? "file" : "files"} · ${bytes(of.reduce((a, i) => a + i.size, 0))}`;
        return h("li", {}, h("button", { class: "row", onclick: () => go(`${dir}${n}/`) }, icon("folder"), h("div", { class: "name" }, h("b", {}, n), h("span", {}, info))));
      }),
      ...files.map((f) =>
        h(
          "li",
          {},
          h("button", { class: "row", onclick: () => go(f.path) }, icon(ICON[kind(f)]), h("div", { class: "name" }, h("b", {}, last(f.path)), h("span", {}, bytes(f.size)))),
          s.viewOnly ? null : h("a", { class: "button round bare", href: urlOf(f, "?dl=1"), download: "", "aria-label": `Download ${last(f.path)}` }, icon("down")),
        ),
      ),
    );
    const n = s.items.length;
    app.replaceChildren(
      header(s, s.name, `${n} ${n === 1 ? "file" : "files"} · ${bytes(total)}`, n ? `${here}/zip` : null),
      n ? h("main", { class: "list" }, steps.length ? trail : null, list) : center("folder", "This folder is empty"),
    );
  };
  const go = (to: string) => {
    if (decodeURIComponent(location.hash.slice(1)) !== to) location.hash = encodeURIComponent(to).replaceAll("%2F", "/");
  };
  addEventListener("hashchange", paint);
  paint();
}

// A page that was open during an update asks for parts that no longer exist.
addEventListener("vite:preloadError", () => {
  if (Date.now() - Number(sessionStorage.getItem("reloaded") ?? 0) < 60_000) return;
  sessionStorage.setItem("reloaded", String(Date.now()));
  location.reload();
});

void load();
