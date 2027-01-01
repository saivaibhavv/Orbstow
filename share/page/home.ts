// The page with all files of the user, at the address of the service itself.
import type { DriveShown, Home } from "../src/types";
import { dialog } from "./dialog";
import { bytes, clock, h, icon, keep, toast, tool, waiting, type Icon } from "./dom";
import { explorer, inOrder, itemOf, nameOf, parentOf, pickFolder, ROOT, TRASH, type Explorer } from "./explorer";
import { listen } from "./live";
import { badge, kindOf, serveFrom, type Item, type Open } from "./model";
import * as uploads from "./uploads";
import { view, type Screen } from "./viewer";
import { about } from "./visit";
import { at, Away, Refused, SignedOut, web } from "./web";

const app = document.getElementById("app")!;
const wait = (s: number) => (s > 90 ? `${Math.ceil(s / 60)} minutes` : `${s} seconds`);

let drives: DriveShown[] = [];
let inside = false;
let shown: Explorer | null = null;
let screen: Screen | null = null;
/** The list that a file was opened from, for the way to its neighbours. */
let around: { drive: string; dir: string; files: Item[] } | null = null;

// ── Signing in ──────────────────────────────────────────────────────────────

const center = (i: Icon | null, title: string, text: string, ...more: Node[]) =>
  h("main", { class: "stage" }, h("div", { class: "plain" }, i ? h("div", { class: "icon" }, icon(i)) : h("img", { src: "/icon.svg", alt: "", width: 64, height: 64 }), h("h1", {}, title), h("p", {}, text), ...more));

function signInForm(paused: number | undefined, done: () => void): HTMLFormElement {
  const field = h("input", { type: "password", name: "password", placeholder: "Password", "aria-label": "Password", autocomplete: "current-password", required: true });
  // Password managers look for a name.
  const who = h("input", { type: "text", name: "username", value: "Orbstow", autocomplete: "username", hidden: true });
  const stay = h("input", { type: "checkbox", name: "keep" });
  const error = h("p", { class: "error", role: "alert" }, paused ? `Too many tries. Wait ${wait(paused)}.` : "");
  const button = h("button", { class: "button main" }, "Sign in");
  const form = h("form", {}, who, field, h("label", { class: "stay" }, stay, h("span", {}, "Stay signed in. Only on a computer of your own.")), button, error);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    button.disabled = true;
    error.textContent = "";
    try {
      const r = await web.signIn(field.value, stay.checked, await about());
      if (r.state === "in") return done();
      if (r.state !== "locked") return void load();
      error.textContent = r.wait ? `Too many tries. Wait ${wait(r.wait)}.` : "That password is not right.";
      field.select();
    } catch (e) {
      error.textContent = e instanceof Away ? e.message : "No connection. Try again.";
    } finally {
      button.disabled = false;
    }
  });
  queueMicrotask(() => field.focus());
  return form;
}

let asking: Promise<void> | null = null;
/** The sign-in ended while the page is in use. Nothing stays visible, and uploads go on after it. */
function signInAgain(): Promise<void> {
  asking ??= new Promise<void>((ok) => {
    const box = h("dialog", { "aria-label": "Sign in again", class: "sign-in" }, h("h2", {}, "Sign in again"), h("p", {}, `Your sign-in has ended, or the password was changed.${uploads.busy() ? " Uploads go on after you sign in." : ""}`));
    box.append(
      signInForm(undefined, () => {
        box.close();
        box.remove();
        document.body.classList.remove("locked");
        asking = null;
        ok();
        void refresh();
      }),
    );
    box.addEventListener("cancel", (e) => e.preventDefault());
    for (const m of document.querySelectorAll<HTMLMediaElement>("video, audio")) m.pause();
    document.body.classList.add("locked");
    document.body.append(box);
    box.showModal();
  });
  return asking;
}

function failed(e: unknown) {
  if (e instanceof SignedOut) return void signInAgain();
  if (!(e instanceof Refused || e instanceof Away)) console.warn(e);
  toast(e instanceof Refused || e instanceof Away ? e.message : "This did not work. Try again.", "bad");
}

// ── Where the user is ───────────────────────────────────────────────────────

type Place = { page: "drop" | "files" | "trash" | "view"; drive: string; path: string };
/** `#files/<drive>/<folder>`, so Back works and a place can be kept as a bookmark. */
function place(): Place {
  const [page, drive, ...rest] = location.hash.slice(1).split("/");
  const safe = (s: string) => {
    try {
      return decodeURIComponent(s);
    } catch {
      return "";
    }
  };
  const known = ["files", "trash", "view"].includes(page!) ? (page as Place["page"]) : "drop";
  return { page: known, drive: safe(drive ?? ""), path: `/${rest.map(safe).filter(Boolean).join("/")}` };
}
const addressOf = (p: Place) => `#${p.page}/${encodeURIComponent(p.drive)}${p.path === ROOT ? "" : p.path.split("/").map(encodeURIComponent).join("/")}`;
const go = (page: Place["page"], drive: string, path = ROOT) => void (location.hash = addressOf({ page, drive, path }));

/** The drive that was used last, unless another one is asked for. */
function driveOf(p: Place): DriveShown | undefined {
  const d = drives.find((d) => d.id === p.drive) ?? drives.find((d) => d.id === keep.get("drive")) ?? drives.find((d) => !d.encrypted) ?? drives[0];
  if (d) keep.set("drive", d.id);
  return d;
}

// ── The frame ───────────────────────────────────────────────────────────────

const rail = h("nav", { class: "rail", "aria-label": "Orbstow" });
const tabs = h("div", { class: "drives", role: "tablist", "aria-label": "Drives" });
const state = h("div", { class: "state", role: "status" });
const body = h("main", { class: "body" });
const frame = h("div", { class: "home" }, rail, h("div", { class: "side-by" }, h("header", { class: "top-bar" }, tabs, state), body));
let painted = "";

function paintFrame(p: Place, d: DriveShown | undefined) {
  const text = JSON.stringify([p.page, p.path, d?.id, drives]);
  if (text === painted && frame.isConnected) return;
  painted = text;
  const item = (page: Place["page"], i: Icon, label: string) =>
    h("a", { href: addressOf({ page, drive: d?.id ?? "", path: page === "files" && p.page === "trash" ? ROOT : page === "files" ? p.path : ROOT }), "aria-current": p.page === page ? "page" : undefined }, icon(i), h("span", {}, label));
  rail.replaceChildren(
    h("a", { class: "brand", href: "#", "aria-label": "Orbstow" }, h("img", { src: "/icon.svg", alt: "", width: 30, height: 30 }), h("b", {}, "Orbstow")),
    item("drop", "upload", "Upload"),
    item("files", "folder", "Explorer"),
    item("trash", "bin", "Trash"),
    h("span", { class: "gap" }),
    h("button", { type: "button", onclick: () => void leave() }, icon("out"), h("span", {}, "Sign out")),
  );
  tabs.replaceChildren(
    ...drives.map((x) =>
      h(
        "button",
        { type: "button", role: "tab", "aria-selected": String(x.id === d?.id), "data-color": x.color ?? "emerald", onclick: () => go(p.page === "view" ? "files" : p.page, x.id) },
        x.encrypted ? icon("lock") : h("i", {}),
        h("span", {}, x.label),
      ),
    ),
  );
  tabs.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest", inline: "nearest" });
  if (app.firstElementChild !== frame) app.replaceChildren(frame);
}

/** Changes that no PC has made yet, said only when it takes a while. */
let since = 0;
let later: ReturnType<typeof setTimeout> | undefined;
function paintState() {
  const n = drives.reduce((a, d) => a + d.waiting, 0);
  clearTimeout(later);
  since = n ? since || Date.now() : 0;
  const old = n > 0 && Date.now() - since > 25_000;
  if (n && !old) later = setTimeout(paintState, 25_500 - (Date.now() - since));
  const text = `${n} ${n === 1 ? "change waits" : "changes wait"} for a PC`;
  state.replaceChildren(...(old ? [h("button", { type: "button", title: text, onclick: () => void dialog(text, [h("p", {}, "Everything is stored safely and already visible here. Your drives show it as soon as Orbstow runs on one of your PCs.")], [{ label: "OK", value: true, main: true }], () => true) }, icon("clock"), h("span", {}, text))] : []));
}

async function leave() {
  if (uploads.busy() && !(await dialog("Stop the uploads?", [h("p", {}, "Signing out stops the files that are still on their way.")], [{ label: "Cancel", value: false }, { label: "Sign out", value: true, main: true }], () => true))) return;
  for (const j of uploads.all()) uploads.stop(j.id);
  await web.signOut().catch(() => {});
  inside = false;
  location.hash = "";
  location.reload();
}

// ── Pages ───────────────────────────────────────────────────────────────────

let now = "";
function paint() {
  if (!inside) return;
  const p = place();
  const d = driveOf(p);
  const key = JSON.stringify([p, d?.id, d?.encrypted, d?.open]);
  if (key === now) {
    if (p.page !== "view") paintFrame(p, d);
    return;
  }
  now = key;
  screen?.leave();
  screen = null;
  if (p.page === "view" && shown) around = { drive: p.drive, dir: parentOf(p.path), files: shown.files() };
  shown?.leave();
  shown = null;
  paintUploads();
  if (!d) {
    paintFrame(p, d);
    document.title = "Orbstow";
    return body.replaceChildren(center("drive", "Your drives are on their way", "Orbstow on your PC sends the list of your files. This takes a moment the first time."));
  }
  if (p.page === "view" && d.id === p.drive && !d.encrypted) return void open(d, p.path);
  paintFrame(p, d);
  document.title = `${p.page === "drop" ? "Upload" : p.page === "trash" ? "Trash" : nameOf(p.path) || d.label} - Orbstow`;
  if (d.encrypted) return body.replaceChildren(center("lock", "This drive is encrypted", "It opens only in Orbstow on your PCs. This page does not have its key."));
  if (p.page === "drop") return body.replaceChildren(dropPage(d));
  const dir = p.page === "trash" ? TRASH : p.path;
  shown = explorer(body, d, dir, {
    go: (to) => go("files", d.id, to),
    open: (path) => go("view", d.id, path),
    upload: (to, what) => send(d, to, what),
    choose: (folder, to) => choose(folder, (what) => send(d, to, what)),
    failed,
  });
}

/** What the viewer needs to know about a file of one's own. */
const OWN: Open = { state: "open", visit: null, kind: "folder", name: "", viewOnly: false, limited: false, expires: null, items: [], progress: null, own: true };

async function open(d: DriveShown, path: string) {
  serveFrom(at(d.id));
  const mine = now;
  if (!around || around.drive !== d.id || !around.files.some((f) => f.path === path.slice(1))) {
    app.replaceChildren(h("main", { class: "stage" }, waiting()));
    const dir = parentOf(path);
    const all = await filesIn(d, dir).catch((e) => e as Error);
    if (now !== mine) return;
    if (all instanceof Error) {
      failed(all);
      return go("files", d.id, dir);
    }
    around = { drive: d.id, dir, files: all };
  }
  const files = around.files;
  const f = files.find((x) => x.path === path.slice(1));
  if (!f) {
    toast(`“${nameOf(path)}” is no longer there`, "info");
    return go("files", d.id, parentOf(path));
  }
  painted = "";
  opened = f;
  screen = view(app, OWN, f, near(d, path, files));
}

let opened: Item | null = null;
const filesIn = async (d: DriveShown, dir: string) => (await web.list(d.id, dir)).filter((e) => !e.dir && !e.closed).sort(inOrder).map((e) => itemOf(dir === ROOT ? `/${e.name}` : `${dir}/${e.name}`, e));
const near = (d: DriveShown, path: string, files: Item[]) => ({
  back: () => go("files", d.id, parentOf(path)),
  among: files,
  all: () => files,
  go: (to: Item) => history.replaceState(null, "", addressOf({ page: "view", drive: d.id, path: `/${to.path}` })) ?? paint(),
});

/** The file that is open, or its folder, may have changed on a PC. */
async function follow() {
  const [p, before] = [place(), screen];
  const d = driveOf(p);
  if (!before || p.page !== "view" || !d) return;
  const dir = parentOf(p.path);
  const files = await filesIn(d, dir);
  if (screen !== before) return;
  around = { drive: d.id, dir, files };
  const f = files.find((x) => x.path === p.path.slice(1));
  // One that was moved or deleted stays on the screen until the user leaves it.
  if (!f || !opened) return;
  if (f.version === opened.version) before.rules(OWN, f, near(d, p.path, files));
  else {
    const from = before.place();
    before.leave();
    screen = view(app, OWN, f, near(d, p.path, files), from);
  }
  opened = f;
}

// ── Sending files ───────────────────────────────────────────────────────────

const folderOf = (d: DriveShown) => keep.get(`folder-${d.id}`) ?? ROOT;

function choose(folder: boolean, then: (what: uploads.Dropped) => void) {
  const field = h("input", { type: "file", multiple: true, ...(folder ? { webkitdirectory: true } : {}), hidden: true });
  field.addEventListener("change", () => {
    if (field.files?.length) then(uploads.picked(field.files));
    field.remove();
  });
  field.addEventListener("cancel", () => field.remove());
  document.body.append(field);
  field.click();
}

/** Windows does not take every name that other systems allow. */
const fit = (path: string) =>
  path
    .split("/")
    .map((n) => n.normalize("NFC").replace(/[<>:"\\|?*\u0000-\u001f]/g, "_").replace(/\s+/g, " ").trim())
    .map((n) => (/^(con|prn|aux|nul|com\d|lpt\d)(\.|$)/i.test(n) ? `_${n}` : n))
    .map((n) => n.slice(0, 240).replace(/\p{Surrogate}/gu, "").replace(/[. ]+$/, "") || "_")
    .join("/");

function send(d: DriveShown, dir: string, what: uploads.Dropped) {
  const to = (p: string) => (dir === ROOT ? `/${fit(p)}` : `${dir}/${fit(p)}`);
  if (what.files.length) uploads.add(d.id, what.files.map((f) => ({ path: to(f.path), file: f.file })));
  if (what.empty.length) {
    // From the top down, and those that are there already stay as they are.
    const all = new Set(what.empty.flatMap((p) => p.split("/").map((_, i, a) => to(a.slice(0, i + 1).join("/")))));
    void (async () => {
      for (const path of [...all].sort((a, b) => a.length - b.length)) await web.change(d.id, [{ do: "mkdir", path }]).catch((e) => e instanceof Refused || failed(e));
    })();
  }
  const n = what.bad.length;
  if (n) toast(n === 1 ? `“${nameOf(what.bad[0]!)}” could not be read and was not sent` : `${n} files or folders could not be read and were not sent`, "bad");
  else if (!what.files.length && !what.empty.length) toast("There is nothing in it", "info");
}

function dropPage(d: DriveShown): HTMLElement {
  const to = folderOf(d);
  const where = h(
    "button",
    {
      type: "button", class: "where", title: "Choose a folder",
      onclick: async () => {
        const dir = await pickFolder(d, "Where to?", "Choose", folderOf(d)).catch(() => null);
        if (dir === null) return;
        keep.set(`folder-${d.id}`, dir);
        now = "";
        paint();
      },
    },
    icon("folder"),
    h("span", {}, to === ROOT ? d.label : `${d.label} / ${to.slice(1).replaceAll("/", " / ")}`),
    h("em", {}, "Change"),
  );
  const zone = h(
    "section",
    { class: "zone" },
    h("span", { class: "cloud" }, icon("cloud")),
    h("h1", {}, "Drop files here"),
    h("p", {}, `They are on all your PCs in ${d.label} as soon as they are sent.`),
    h(
      "div",
      { class: "choices" },
      h("button", { type: "button", class: "button main", onclick: () => choose(false, (w) => send(d, folderOf(d), w)) }, icon("plus"), "Choose files"),
      h("button", { type: "button", class: "button", onclick: () => choose(true, (w) => send(d, folderOf(d), w)) }, icon("folder"), "Choose a folder"),
    ),
  );
  let depth = 0;
  const page = h("div", { class: "drop-page" }, zone, h("div", { class: "goes-to" }, h("span", {}, "Goes to"), where), sends);
  page.addEventListener("dragenter", (e) => (e.preventDefault(), depth++, zone.classList.add("here")));
  page.addEventListener("dragleave", () => --depth <= 0 && ((depth = 0), zone.classList.remove("here")));
  page.addEventListener("dragover", (e) => e.preventDefault());
  page.addEventListener("drop", async (e) => {
    e.preventDefault();
    depth = 0;
    zone.classList.remove("here");
    if (e.dataTransfer?.types.includes("Files")) send(d, folderOf(d), await uploads.dropped(e.dataTransfer));
  });
  return page;
}
// A file that misses the target must not replace the page.
for (const t of ["dragover", "drop"]) addEventListener(t, (e) => (e as DragEvent).dataTransfer?.types.includes("Files") && e.preventDefault());

// ── The list of uploads ─────────────────────────────────────────────────────

const sends = h("section", { class: "sends", "aria-label": "Uploads", hidden: true });
/** On a small window the whole list would cover the files. */
let small = innerHeight < 520 || innerWidth < 560;
const lines = new Map<number, { root: HTMLElement; paint: () => void }>();

function lineFor(j: uploads.Job) {
  const text = h("span", {});
  const bar = h("i", {});
  const sign = h("span", { class: "sign" });
  const act = h("span", { class: "act" });
  const item = itemOf(j.path, { name: nameOf(j.path), size: j.file.size, mtime: j.file.lastModified });
  const root = h("li", {}, sign, h("span", { class: "name" }, h("b", {}, nameOf(j.path)), text, h("span", { class: "meter" }, bar)), act);
  let was = "";
  const paint = () => {
    const part = j.file.size ? j.sent / j.file.size : 0;
    const drive = drives.find((d) => d.id === j.drive)?.label ?? "";
    const dir = parentOf(j.path);
    text.textContent =
      j.state === "done" ? `${bytes(j.file.size)} · in ${dir === ROOT ? drive : nameOf(dir)}`
      : j.state === "failed" || (j.state === "paused" && j.why) ? j.why
      : j.state === "stopped" ? "Stopped"
      : j.state === "waiting" ? `${bytes(j.file.size)} · waiting`
      : part >= 1 || !j.file.size ? "Almost done"
      : `${Math.floor(part * 100)} % · ${bytes(j.sent)} of ${bytes(j.file.size)}`;
    bar.style.width = `${part * 100}%`;
    if (was === j.state) return;
    was = j.state;
    root.dataset.state = j.state;
    root.querySelector("b")!.textContent = nameOf(j.path);
    sign.replaceChildren(j.state === "done" ? icon("sent") : j.state === "failed" ? icon("bad") : badge(kindOf(item)));
    act.replaceChildren(
      j.state === "done" ? tool("folder", "Show in the folder", () => go("files", j.drive, parentOf(j.path)))
      : j.state === "failed" || j.state === "stopped" ? tool("again", "Try again", () => uploads.retry(j.id))
      : tool("close", "Stop", () => uploads.stop(j.id)),
    );
  };
  return { root, paint };
}

const headLine = h("div", { class: "sum" });
const ul = h("ul", {});
sends.append(headLine, ul);

/** On the upload page this is a part of the page, elsewhere a card at the lower edge. */
function paintUploads() {
  const all = uploads.all();
  const onPage = inside && place().page === "drop" && !drives.find((d) => d.id === driveOf(place())?.id)?.encrypted;
  sends.hidden = !all.length;
  sends.classList.toggle("card", !onPage);
  sends.classList.toggle("small", !onPage && small);
  if (!onPage && sends.parentElement !== document.body) document.body.append(sends);
  if (!all.length) return ul.replaceChildren();

  const open = all.filter((j) => ["waiting", "sending", "paused"].includes(j.state));
  const bad = all.filter((j) => j.state === "failed").length;
  const done = all.filter((j) => j.state === "done").length;
  const of = [...open, ...all.filter((j) => j.state === "done")];
  const [size, sent] = [of.reduce((n, j) => n + j.file.size, 0), of.reduce((n, j) => n + j.sent, 0)];
  const rate = uploads.speed();
  const left = rate > 0 ? (size - sent) / rate : 0;
  const title = open.length ? `Sending ${open.length} ${open.length === 1 ? "file" : "files"}` : bad ? `${bad} ${bad === 1 ? "file was" : "files were"} not sent` : done ? `${done} ${done === 1 ? "file" : "files"} sent` : "Stopped";
  const info = open.length ? [`${size ? Math.floor((sent / size) * 100) : 0} %`, rate ? `${bytes(rate)}/s` : null, left > 1 ? `${clock(left)} left` : null].filter(Boolean).join(" · ") : done ? "You can close this page" : "";
  headLine.replaceChildren(
    h("div", { class: "name" }, h("b", {}, title), h("span", {}, info)),
    ...(onPage ? [] : [tool(small ? "up" : "minus", small ? "Show all" : "Make small", () => ((small = !small), paintUploads()))]),
    ...(open.length ? [] : [tool("close", "Clear the list", () => uploads.clear())]),
  );
  // Finished ones go down, so what still runs is always in sight. Very long lists show their start.
  const rank = { sending: 0, paused: 0, failed: 1, waiting: 2, stopped: 3, done: 4 };
  const some = [...all].sort((a, b) => rank[a.state] - rank[b.state] || (a.state === "done" ? b.id - a.id : a.id - b.id)).slice(0, 100);
  for (const id of lines.keys()) if (!all.some((j) => j.id === id)) lines.delete(id);
  const want = some.map((j) => {
    const l = lines.get(j.id) ?? lineFor(j);
    lines.set(j.id, l);
    l.paint();
    return l.root;
  });
  if (want.length !== ul.children.length || want.some((r, i) => ul.children[i] !== r)) ul.replaceChildren(...want);
  ul.classList.toggle("more", all.length > some.length);
}

uploads.onChange(paintUploads);
uploads.connect({
  signedOut: signInAgain,
  done: () => {
    // The list hears about it from the service. This is for the time without that connection.
    if (!page?.ready()) void refresh();
  },
  taken: (() => {
    // One question at a time, and an answer can be for all.
    let last: Promise<unknown> = Promise.resolve();
    let always: uploads.Same | null = null;
    return (j: uploads.Job, more: number) => {
      const mine = last.then(async () => {
        if (always && uploads.busy() && more) return { same: always, all: true };
        always = null;
        const every = h("input", { type: "checkbox" });
        const d = drives.find((x) => x.id === j.drive);
        const dir = parentOf(j.path);
        const same = await dialog<uploads.Same>(
          `“${nameOf(j.path)}” is already there`,
          [h("p", {}, `In ${dir === ROOT ? d?.label : nameOf(dir)}. When you replace it, the old one is kept as an older version.`), more ? h("label", { class: "stay" }, every, h("span", {}, `Do this for all ${more + 1} files`)) : null],
          [{ label: "Skip", value: "skip" }, { label: "Replace", value: "replace" }, { label: "Keep both", value: "keep-both", main: true }],
          () => "keep-both",
        );
        if (same && every.checked) {
          always = same;
          uploads.answerAll(same);
        }
        return same ? { same, all: every.checked } : null;
      });
      last = mine;
      return mine;
    };
  })(),
});

// ── What the service says ───────────────────────────────────────────────────

let page: ReturnType<typeof listen> | null = null;

function take(s: Home): boolean {
  if (s.state !== "open") return false;
  drives = s.drives;
  const seen = Number(keep.get("notes") ?? 0);
  const fresh = s.notes.filter((n) => n.at > seen);
  if (fresh.length) {
    keep.set("notes", String(fresh.at(-1)!.at));
    if (seen || Date.now() - fresh.at(-1)!.at < 86_400_000) toast(fresh.at(-1)!.text, "bad");
  }
  paintState();
  return true;
}

async function load() {
  app.replaceChildren(h("main", { class: "stage" }, waiting()));
  try {
    const s = await web.me();
    if (s.state === "off") return app.replaceChildren(center(null, "Files are shared here", "Open the complete link you were sent."));
    if (!take(s)) return app.replaceChildren(center(null, "Your files", "Sign in with the password of your page.", signInForm(s.state === "locked" ? s.wait : undefined, () => void load())));
    inside = true;
    now = painted = "";
    page ??= listen(`${location.origin.replace(/^http/, "ws")}/web/live`, () => void refresh(), () => {}, () => null);
    paint();
  } catch (e) {
    app.replaceChildren(center("gone", "The page did not load", e instanceof Away ? e.message : "Check your connection.", h("button", { type: "button", class: "button", onclick: () => void load() }, icon("refresh"), "Try again")));
  }
}

let refreshing = false;
let again = false;
async function refresh() {
  if (!inside) return;
  if (refreshing) return void (again = true);
  refreshing = true;
  try {
    const s = await web.me();
    if (s.state === "off") return location.reload();
    if (!take(s)) return void signInAgain();
    paint();
    await shown?.refresh();
    await follow();
  } catch {
    // The next message or connection asks again.
  } finally {
    refreshing = false;
    if (again) {
      again = false;
      void refresh();
    }
  }
}

addEventListener("hashchange", paint);
addEventListener("vite:preloadError", () => {
  // A page that was open during an update asks for parts that no longer exist.
  if (uploads.busy() || Date.now() - Number(sessionStorage.getItem("reloaded") ?? 0) < 60_000) return;
  sessionStorage.setItem("reloaded", String(Date.now()));
  location.reload();
});
void load();
