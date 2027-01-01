// Packs the built service into one file. The app installs it into the user's Cloudflare account from there.
import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { extname, join, relative } from "node:path";
import { gzipSync } from "node:zlib";

const here = import.meta.dirname;
const config = JSON.parse(readFileSync(join(here, "wrangler.json"), "utf8"));
const built = join(here, "../target/share");
const site = join(here, config.assets.directory);

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".wasm": "application/wasm",
  ".ttf": "font/ttf",
  ".woff2": "font/woff2",
};

const modules = readdirSync(built)
  .filter((n) => [".js", ".wasm"].includes(extname(n)))
  .map((n) => ({
    name: n,
    type: extname(n) === ".js" ? "application/javascript+module" : "application/wasm",
    data: readFileSync(join(built, n)).toString("base64"),
  }));
const assets = readdirSync(site, { recursive: true, withFileTypes: true })
  .filter((f) => f.isFile())
  .map((f) => {
    const path = join(f.parentPath, f.name);
    const raw = readFileSync(path);
    const data = raw.toString("base64");
    const hash = createHash("sha256").update(`${data}${extname(path)}`).digest("hex").slice(0, 32);
    return { path: `/${relative(site, path).replaceAll("\\", "/")}`, hash, size: raw.length, type: TYPES[extname(path)] ?? "application/octet-stream", data };
  })
  .sort((a, b) => (a.path < b.path ? -1 : 1));

const pack = {
  name: config.name,
  main: modules.find((m) => m.name === "worker.js").name,
  compatibility_date: config.compatibility_date,
  // Bindings as the interface of Cloudflare wants them. The app adds the two secrets.
  bindings: [
    ...config.durable_objects.bindings.map((b) => ({ type: "durable_object_namespace", ...b })),
    ...config.ratelimits.map((r) => ({ type: "ratelimit", ...r })),
    { type: "assets", name: config.assets.binding },
  ],
  migrations: config.migrations,
  run_worker_first: config.assets.run_worker_first,
  crons: config.triggers.crons,
  modules,
  assets,
};
const out = process.argv[2] ?? join(here, "../src-tauri/vendor/share.json.gz");
mkdirSync(join(out, ".."), { recursive: true });
writeFileSync(out, gzipSync(JSON.stringify(pack), { level: 9 }));
console.log(`${out}: ${modules.length} modules, ${assets.length} files`);
