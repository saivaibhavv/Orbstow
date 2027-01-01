import type { Progress, Shown } from "../src/types";
import { bytes, h, icon, toast, waiting, type Icon } from "./dom";
import { folder, forget, inside, progress, sorted } from "./folder";
import { listen } from "./live";
import { badge, here, kindOf, last, type Item, type Open } from "./model";
import { tookOne, view, type Around, type Screen } from "./viewer";
import { about } from "./visit";

const app = document.getElementById("app")!;
const wait = (s: number) => (s > 90 ? `${Math.ceil(s / 60)} minutes` : `${s} seconds`);

// ── Pages without a file ────────────────────────────────────────────────────

const center = (i: Icon, title: string, text?: string, ...more: Node[]) =>
  h("main", { class: "stage" }, h("div", { class: "plain" }, h("div", { class: "icon" }, icon(i)), h("h1", {}, title), text ? h("p", {}, text) : null, ...more));

function ask(paused?: number): Node {
  const field = h("input", { type: "password", name: "password", placeholder: "Password", "aria-label": "Password", autocomplete: "current-password", required: true });
  const error = h("p", { class: "error", role: "alert" }, paused ? `Too many tries. Wait ${wait(paused)}.` : "");
  const button = h("button", { class: "button main" }, "Open");
  const form = h("form", {}, field, button, error);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    button.disabled = true;
    error.textContent = "";
    const turn = ++sent;
    try {
      const r = await fetch(`${here}/unlock`, { method: "POST", body: JSON.stringify({ password: field.value }) });
      const s = (await r.json()) as Shown | { state: "unlocked" };
      if (s.state === "unlocked") return void load();
      if (s.state !== "password") return apply(s, turn);
      error.textContent = s.wait ? `Too many tries. Wait ${wait(s.wait)}.` : "That password is not right.";
      field.select();
    } catch {
      error.textContent = "No connection. Try again.";
    } finally {
      button.disabled = false;
    }
  });
  queueMicrotask(() => field.focus());
  return center("lock", "This link has a password", "Enter it to see what was shared with you.", form);
}

/** The sender's PC still uploads the file. The page opens it on its own. */
type Soon = Extract<Shown, { state: "soon" }>;
let heard: ReturnType<typeof setTimeout> | undefined;
function soon(s: Soon): Node {
  const text = h("p", { class: "so", role: "status" });
  const bar = h("div", { class: "meter", role: "progressbar", "aria-label": "Upload", "aria-valuemin": 0, "aria-valuemax": 100 }, h("i", {}));
  const show = (p: Progress | null) => {
    const part = p?.total ? Math.min(1, p.done / p.total) : null;
    bar.classList.toggle("unknown", part === null);
    bar.style.setProperty("--at", `${(part ?? 0) * 100}%`);
    if (part === null) bar.removeAttribute("aria-valuenow");
    else bar.setAttribute("aria-valuenow", String(Math.floor(part * 100)));
    text.textContent = p && part !== null ? (part < 1 ? `${Math.floor(part * 100)} % · ${bytes(p.done)} of ${bytes(p.total)}` : "Almost there") : "Waiting for the sender's PC";
    clearTimeout(heard);
    // The PC went offline or to sleep. It continues later.
    if (p) heard = setTimeout(() => show(null), 30_000);
  };
  told = (p) => show(p);
  show(s.progress);
  const f = { path: s.name, size: s.size, type: s.type, mtime: 0, version: "", playable: false, ready: false };
  return h("main", { class: "stage" }, h("div", { class: "plain" }, badge(kindOf(f), true), h("h1", {}, s.name), h("p", {}, `${bytes(s.size)}. This file is still being uploaded. It opens here as soon as it is ready.`), bar, text));
}
let told: (p: Progress) => void = progress;

// ── What the service says ───────────────────────────────────────────────────

let known = "";
let now: Shown | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let asking = false;
let askAgain = false;
/** Answers can overtake each other. An older one never replaces a newer one. */
let sent = 0;
let taken = 0;

async function load() {
  app.replaceChildren(h("main", { class: "stage" }, waiting()));
  known = "";
  const device = await about();
  const turn = ++sent;
  try {
    const r = await fetch(`${here}/info${device}`);
    if (!r.ok && r.status !== 429) throw new Error(String(r.status));
    apply((await r.json()) as Shown, turn);
  } catch {
    if (taken > turn) return;
    const again = h("button", { type: "button", class: "button", onclick: () => void load() }, icon("refresh"), "Try again");
    app.replaceChildren(center("gone", "The page did not load", "Check your connection.", again));
  }
}

/** Asks once more while the page stays as it is. */
async function check() {
  if (asking) return void (askAgain = true);
  asking = true;
  const turn = ++sent;
  try {
    const r = await fetch(`${here}/info`);
    if (r.ok) apply((await r.json()) as Shown, turn);
    else if (r.status === 429) setTimeout(() => void check(), 15_000);
  } catch {
    // The next connection asks again.
  } finally {
    asking = false;
    if (askAgain) {
      askAgain = false;
      void check();
    }
  }
}

function apply(s: Shown, turn: number) {
  if (turn < taken) return;
  taken = turn;
  const text = JSON.stringify(s);
  if (text === known) {
    if (s.state === "soon") {
      clearTimeout(timer);
      timer = setTimeout(() => void check(), 30_000);
    }
    return;
  }
  known = text;
  const before = now;
  now = s;
  clearTimeout(timer);
  clearTimeout(heard);
  told = progress;
  if (s.state === "open" && s.expires) timer = setTimeout(() => void check(), Math.min(2 ** 31 - 1, Math.max(0, s.expires - Date.now()) + 800));
  if (s.state === "soon") timer = setTimeout(() => void check(), 30_000);
  if (s.state === "open") page.say(JSON.stringify({ visit: s.visit }));
  if (s.state === "open") return s.kind === "folder" ? paintFolder(s) : paintFile(s, before?.state === "open");

  screen?.leave();
  screen = null;
  shown = null;
  document.title = s.state === "soon" ? s.name : "Shared file";
  document.querySelector(".toast")?.remove();
  app.replaceChildren(
    s.state === "password"
      ? ask(s.wait)
      : s.state === "expired"
        ? center("clock", "This link has expired", "Ask for a new one.")
        : s.state === "used-up"
          ? tookOne()
            ? center("check", "Your download has started", "It was the last one that this link allows.")
            : center("gone", "This file was downloaded as often as allowed", "Ask for a new link.")
          : s.state === "soon"
            ? soon(s)
            : before && before.state !== "gone"
              ? center("gone", "This link was turned off", "The sender has just stopped sharing it.")
              : center("gone", "This link does not work", "It was turned off, or the address is not complete."),
  );
}

// ── Files ───────────────────────────────────────────────────────────────────

let screen: Screen | null = null;
/** The file on the page, and what has to be shown anew when it changes. */
let shown: Item | null = null;
const same = (a: Item, b: Item, s: Open, old: Open | null) => a.path === b.path && a.version === b.version && a.playable === b.playable && s.limited === old?.limited && s.viewOnly === old.viewOnly;
let rules: Open | null = null;

function show(s: Open, f: Item, around: Around) {
  if (screen && shown && same(f, shown, s, rules)) screen.rules(s, f, around);
  else {
    // The same file with new content or a new name goes on where the visitor was.
    const follows = shown && (f.path === shown.path || f.version === shown.version);
    const from = follows ? screen?.place() : playing() ? { time: 0, playing: true } : undefined;
    if (follows && shown && f.version !== shown.version) toast("This is the newest version", "refresh");
    screen?.leave();
    screen = view(app, s, f, around, from);
  }
  const other = shown?.path !== f.path;
  [shown, rules] = [f, s];
  if (other) page.say(hello());
}
/** After one song comes the next. */
const playing = () => !!app.querySelector(".song") && (!!app.querySelector(".song.playing") || (app.querySelector("audio")?.ended ?? false));

function paintFile(s: Open, _again: boolean) {
  if (s.items[0]) show(s, s.items[0], {});
}

const place = () => {
  try {
    return decodeURIComponent(location.hash.slice(1));
  } catch {
    return ""; // A damaged address shows the top of the folder.
  }
};
const go = (to: string) => {
  if (place() !== to) location.hash = encodeURIComponent(to).replaceAll("%2F", "/");
};
let dirShown: string | null = null;

/** The place inside the folder is kept in the address, so Back works. */
function paintFolder(s: Open) {
  const at = place();
  let open = s.items.find((i) => i.path === at && i.ready);
  if (!open && at && !at.endsWith("/") && shown?.path === at) {
    // Renamed while it was on the page?
    open = s.items.find((i) => i.version === shown!.version && i.size === shown!.size);
    if (open) history.replaceState(null, "", `#${encodeURIComponent(open.path).replaceAll("%2F", "/")}`);
    else toast(`“${last(at)}” was removed`, "info");
  }
  const end = (open?.path ?? at).lastIndexOf("/") + 1;
  let dir = (open?.path ?? at).slice(0, end);
  while (dir && !s.items.some((i) => i.path.startsWith(dir))) dir = dir.slice(0, dir.slice(0, -1).lastIndexOf("/") + 1);
  if (open) {
    dirShown = null;
    return show(s, open, { back: () => go(dir), among: sorted(inside(s, dir)).filter((i) => i.ready), all: () => s.items, go: (f) => go(f.path) });
  }
  screen?.leave();
  screen = null;
  shown = null;
  said = undefined;
  if (dirShown !== dir) {
    // The same folder with another file in it keeps the search and the place.
    if (dirShown !== null) forget();
    window.scrollTo(0, 0);
  }
  const y = window.scrollY;
  const typing = document.activeElement instanceof HTMLInputElement;
  folder(app, s, dir, go);
  if (dirShown === dir) window.scrollTo(0, y);
  if (typing) {
    const field = app.querySelector<HTMLInputElement>(".search input");
    field?.focus();
    field?.setSelectionRange(field.value.length, field.value.length);
  }
  dirShown = dir;
}

addEventListener("hashchange", () => {
  if (now?.state === "open" && now.kind === "folder") paintFolder(now);
});

// A page that was open during an update asks for parts that no longer exist.
addEventListener("vite:preloadError", () => {
  if (Date.now() - Number(sessionStorage.getItem("reloaded") ?? 0) < 60_000) return;
  sessionStorage.setItem("reloaded", String(Date.now()));
  location.reload();
});

/** Which visit this is, and what is on the page. */
let said: string | undefined;
const hello = () => {
  if (now?.state !== "open" || !now.visit) return null;
  // After a lost connection the same file is not opened once more.
  const file = shown?.path === said ? undefined : shown?.path;
  if (page.ready()) said = shown?.path;
  return JSON.stringify({ visit: now.visit, file });
};
const page = listen(`${location.origin.replace(/^http/, "ws")}${here}/live`, () => void check(), (p) => told(p), hello);
void load();
