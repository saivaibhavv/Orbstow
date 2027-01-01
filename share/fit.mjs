// `npm run fit`: opens the page in Chrome at many window sizes and fails if a control is outside the window or under something else.
// Needs `npm run build` before. CHROME names another browser of the same family.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";

const here = import.meta.dirname;
const SIZES = [[1920, 950], [1920, 600], [1366, 640], [1100, 500], [1000, 700], [800, 400], [700, 900], [500, 800], [390, 760], [844, 340], [667, 320], [568, 270], [360, 640], [320, 480], [300, 420]];

// ── Files of each kind, and a service that only knows them ──────────────────

const wav = Buffer.alloc(44 + 80_000);
wav.write("RIFF"), wav.writeUInt32LE(wav.length - 8, 4), wav.write("WAVEfmt ", 8), wav.writeUInt32LE(16, 16), wav.writeUInt16LE(1, 20), wav.writeUInt16LE(1, 22);
wav.writeUInt32LE(8000, 24), wav.writeUInt32LE(8000, 28), wav.writeUInt16LE(1, 32), wav.writeUInt16LE(8, 34), wav.write("data", 36), wav.writeUInt32LE(80_000, 40);
/** Name, type, content, and what has to be on the page before it is measured. */
const FILES = [
  ["wide film with a rather long name that does not fit.webm", "video/webm", readFileSync(join(here, "test/wide.webm")), ".film .controls"],
  ["tall.webm", "video/webm", readFileSync(join(here, "test/tall.webm")), ".film .controls"],
  ["song.wav", "audio/wav", wav, ".deck .play"],
  ["picture.svg", "image/svg+xml", Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="3000" height="2000"><rect width="3000" height="2000"/></svg>'), ".canvas img"],
  ["table.csv", "text/csv", Buffer.from("a,b,c,d,e,f,g,h\n".repeat(200)), ".sheet"],
  ["code.py", "text/x-python", Buffer.from(`print("${"x".repeat(200)}")\n`.repeat(200)), ".writing"],
  ["other.bin", "application/octet-stream", Buffer.alloc(900), ".plain"],
];
const items = FILES.map(([path, type, data], i) => ({ path, type, size: data.length, mtime: 1.7e12, version: `v${i}`, ready: true }));
const info = { state: "open", kind: "folder", name: "A folder with a rather long name", size: 1, items, expires: null, viewOnly: false, limited: false, visit: "" };
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".wasm": "application/wasm" };
const server = createServer((req, res) => {
  const path = decodeURIComponent(req.url.split("?")[0]);
  const say = (type, data, status = 200, more = {}) => res.writeHead(status, { "content-type": type, "content-length": data.length, ...more }).end(data);
  if (path === "/s/fit/info") return say("application/json", Buffer.from(JSON.stringify(info)));
  const file = FILES.find(([name]) => path === `/s/fit/f/${name}`);
  if (file) {
    const range = /bytes=(\d+)-(\d*)/.exec(req.headers.range ?? "");
    if (!range) return say(file[1], file[2], 200, { "accept-ranges": "bytes" });
    const [from, to] = [Number(range[1]), Math.min(Number(range[2] || Infinity), file[2].length - 1)];
    return say(file[1], file[2].subarray(from, to + 1), 206, { "content-range": `bytes ${from}-${to}/${file[2].length}` });
  }
  const own = join(here, "dist", path === "/s/fit" ? "view.html" : path);
  if (!existsSync(own) || !extname(own)) return say("text/plain", Buffer.from(""), 404);
  say(TYPES[extname(own)] ?? "application/octet-stream", readFileSync(own));
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));

// ── The browser ─────────────────────────────────────────────────────────────

const chrome = [process.env.CHROME, "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "/usr/bin/google-chrome", "/usr/bin/chromium", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"].find((p) => p && existsSync(p));
if (!chrome) throw new Error("Chrome was not found. Name it with CHROME.");
const profile = mkdtempSync(join(tmpdir(), "orbstow-fit-"));
const browser = spawn(chrome, ["--headless=new", "--no-sandbox", "--no-first-run", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank"]);
const ended = new Promise((r) => browser.once("exit", r));
const port = await new Promise((ok, no) => {
  let text = "";
  browser.stderr.on("data", (d) => {
    const m = /ws:\/\/127\.0\.0\.1:(\d+)/.exec((text += d));
    if (m) ok(m[1]);
  });
  browser.once("exit", () => no(new Error(`The browser did not start: ${text.slice(0, 500)}`)));
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const target = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((t) => t.type === "page");
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let n = 0;
const waits = new Map();
ws.onmessage = (m) => {
  const d = JSON.parse(m.data);
  if (d.id) waits.get(d.id)?.(d);
};
const send = (method, params = {}) => new Promise((r) => (waits.set(++n, r), ws.send(JSON.stringify({ id: n, method, params }))));
const ev = async (expression) => {
  const { result, error } = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (error || result.exceptionDetails) throw new Error(error?.message ?? result.exceptionDetails.exception?.description);
  return result.result.value;
};
const until = async (selector) => {
  for (let i = 0; i < 150; i++, await sleep(100)) if (await ev(`!!document.querySelector(${JSON.stringify(selector)})`)) return;
  throw new Error(`${selector} did not appear`);
};

// ── What must be true at every size ─────────────────────────────────────────

/** Runs in the page. With a file open nothing may scroll but the content of the file itself. */
function measure(file) {
  const bad = [];
  const page = document.documentElement;
  if (page.scrollWidth > page.clientWidth) bad.push(`the page is ${page.scrollWidth} wide`);
  if (file && page.scrollHeight > page.clientHeight) bad.push(`the page is ${page.scrollHeight} high`);
  const deck = document.querySelector(".deck");
  if (deck && deck.scrollHeight > deck.clientHeight + 1) bad.push("the song has to be scrolled");
  let seen = 0;
  // What a film or a song is useless without.
  for (const e of document.querySelectorAll(".film .line-up, .film .track, .film .play, .deck .play, .deck .track")) {
    const r = e.getBoundingClientRect();
    if (!r.width || !r.height || getComputedStyle(e).visibility === "hidden") bad.push(`${e.className} is not seen`);
  }
  if (document.querySelector(".film, .deck") && !document.querySelector(".line-up button, .line-up .play")) bad.push("there are no controls");
  for (const e of document.querySelectorAll("button, a[href], input, select")) {
    if (!e.getClientRects().length || e.disabled || getComputedStyle(e).visibility === "hidden" || e.closest(".volume") !== null && e.matches(".loud")) continue;
    if (!file) e.scrollIntoView({ block: "center", behavior: "instant" });
    const r = e.getBoundingClientRect();
    const name = e.getAttribute("aria-label") ?? e.innerText.slice(0, 30);
    seen++;
    if (r.left < -1 || r.top < -1 || r.right > innerWidth + 1 || r.bottom > innerHeight + 1) bad.push(`${name} is outside (${[r.left, r.top, r.right, r.bottom].map(Math.round)})`);
    else {
      const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      if (!top || !e.contains(top)) bad.push(`${name} is covered by ${top?.className || top?.tagName}`);
    }
  }
  if (seen < 3) bad.push(`only ${seen} controls were found`);
  return bad;
}

let [checked, wrong] = [0, 0];
const check = async (what, file) => {
  for (const [width, height] of SIZES) {
    await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    // Moving the mouse shows the controls of a film again.
    await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: width / 2 + (checked % 9), y: height / 3 });
    await sleep(60);
    const bad = await ev(`(${measure})(${file})`);
    checked++;
    if (bad.length) wrong++, console.log(`${what} at ${width}×${height}: ${bad.join("; ")}`);
  }
};
try {
  await send("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/s/fit` });
  await until(".list");
  await check("folder", false);
  for (const [name, , , selector] of FILES) {
    await ev(`location.hash = ${JSON.stringify(encodeURIComponent(name))}`);
    await until(`.stage ${selector}`);
    await sleep(300);
    await check(name, true);
  }
  console.log(`${checked} checked, ${wrong} wrong`);
  process.exitCode = wrong ? 1 : 0;
} finally {
  await send("Browser.close");
  await ended;
  server.close();
  server.closeAllConnections();
  rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
