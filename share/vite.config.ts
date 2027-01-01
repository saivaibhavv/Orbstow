import { cpSync, createReadStream, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin, type ViteDevServer } from "vite";
import { parseRange, typeOf } from "./src/http.ts";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

/** `SHARE_DEV=<folder> npx vite`: shows the files of a folder on this PC as shared links, /s/<file> or /s/all. */
function localFiles(folder: string): Plugin {
  const items = (only: string) =>
    (readdirSync(folder, { recursive: true }) as string[])
      .map((f) => f.replaceAll("\\", "/"))
      .filter((f) => statSync(join(folder, f)).isFile() && (only === "all" || f === only))
      .map((path) => ({ path, size: statSync(join(folder, path)).size, mtime: statSync(join(folder, path)).mtimeMs, type: typeOf(path) }));
  const serve = (server: { middlewares: ViteDevServer["middlewares"] }) => {
      server.middlewares.use((req, res, next) => {
        const url = new URL(req.url!, "http://x");
        const m = url.pathname.match(/^\/s\/([^/]+)(?:\/(info|f)(?:\/(.*))?)?$/);
        if (!m) return next();
        const token = decodeURIComponent(m[1]!);
        if (!m[2]) {
          req.url = "/view.html";
          return next();
        }
        if (m[2] === "info") {
          res.setHeader("content-type", "application/json");
          const state = ["gone", "expired", "used-up", "password"].includes(token) ? { state: token } : null;
          const open = { state: "open", kind: token === "all" ? "folder" : "file", name: token === "all" ? "Shared folder" : token, viewOnly: url.searchParams.has("v"), limited: token.startsWith("limited"), expires: null, items: items(token) };
          return res.end(JSON.stringify(state ?? open));
        }
        const file = join(folder, decodeURIComponent(m[3]!));
        const size = statSync(file).size;
        const r = parseRange(req.headers.range ?? null, size);
        if (r === "bad") return res.writeHead(416).end();
        const { start, end } = r ?? { start: 0, end: size };
        res.writeHead(r ? 206 : 200, {
          "content-type": typeOf(file),
          "content-length": end - start,
          "accept-ranges": "bytes",
          ...(r ? { "content-range": `bytes ${start}-${end - 1}/${size}` } : {}),
        });
        if (end === start) return res.end();
        createReadStream(file, { start, end: end - 1 }).pipe(res);
      });
  };
  return { name: "local-files", configureServer: serve, configurePreviewServer: serve };
}

/** What the PDF viewer loads for unusual files: old fonts, Asian text, special images. */
const pdfExtras: Plugin = {
  name: "pdf-extras",
  apply: "build",
  closeBundle() {
    const from = here("./node_modules/pdfjs-dist/");
    const want = /(\.(wasm|pfb|ttf|bcmap|icc)|LICENSE[^/\\]*)$/;
    for (const d of ["wasm", "standard_fonts", "cmaps", "iccs"]) {
      cpSync(from + d, here(`./dist/pdf/${d}`), { recursive: true, filter: (f) => statSync(f).isDirectory() || (want.test(f) && !f.includes("quickjs")) });
    }
  },
};

export default defineConfig({
  root: here("./page"),
  publicDir: here("./page/public"),
  build: {
    outDir: here("./dist"),
    emptyOutDir: true,
    target: "es2022",
    modulePreload: { polyfill: false },
    chunkSizeWarningLimit: 1400,
    rollupOptions: { input: [here("./page/view.html"), here("./page/index.html")] },
  },
  plugins: [pdfExtras, ...(process.env.SHARE_DEV ? [localFiles(process.env.SHARE_DEV)] : [])],
});
