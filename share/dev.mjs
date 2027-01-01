// `node dev.mjs`: the real service on this PC, with Telegram replaced by memory. Address http://127.0.0.1:8799, key test-key.
// Connect the sandbox of the app to it under Settings, Sharing. Needs `npm run build` before. After a restart its message numbers
// begin again, so start the sandbox with an empty data folder then.
// Names for the address are given out in memory on port 8798: start the sandbox with ORBSTOW_NAMES=http://127.0.0.1:8798/{}.
import { spawn } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { build } from "esbuild";

const here = import.meta.dirname;
const out = join(here, "../target/share-dev");
mkdirSync(out, { recursive: true });
await build({
  entryPoints: [join(here, "src/worker.ts")],
  outfile: join(out, "worker.js"),
  bundle: true,
  format: "esm",
  target: "es2024",
  external: ["cloudflare:*", "node:*", "*.wasm"],
  conditions: ["workerd", "worker", "browser"],
  plugins: [
    {
      name: "memory-telegram",
      setup: (b) => b.onResolve({ filter: /^\.\/telegram$/ }, (a) => (a.importer.endsWith("pipe.ts") ? { path: join(here, "test/telegram.fake.ts") } : undefined)),
    },
    {
      name: "wasm",
      setup: (b) =>
        b.onResolve({ filter: /\.wasm$/ }, (a) => {
          copyFileSync(join(here, "node_modules", a.path), join(out, "mtcute.wasm"));
          return { path: "./mtcute.wasm", external: true };
        }),
    },
  ],
});
const config = JSON.parse(readFileSync(join(here, "wrangler.json"), "utf8"));
delete config.$schema;
writeFileSync(join(out, "wrangler.json"), JSON.stringify({ ...config, main: "worker.js", no_bundle: true, assets: { ...config.assets, directory: join(here, "dist") }, vars: { KEY: "test-key", ACCESS: '{"username":"test_bot"}' } }));
spawn("npx", ["wrangler", "dev", "--config", join(out, "wrangler.json"), "--port", process.env.PORT ?? "8799", "--persist-to", join(here, "../target/share-state")], { stdio: "inherit", shell: true });

const names = new Map([["taken", { target: "127.0.0.1:1", front: "" }]]);
createServer(async (req, res) => {
  const say = (state, target) => res.setHeader("content-type", "application/json").end(JSON.stringify({ state, target }));
  const wanted = req.url.split("?")[0].split("/").at(-1);
  if (wanted === "name-check") return res.writeHead(204).end();
  const has = names.get(wanted);
  if (req.method === "GET") return say(has ? "taken" : "free", has && `http://${has.target}`);
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const owner = JSON.parse(Buffer.concat(chunks));
  if (has && has.front !== owner.front && has.target !== owner.target) return say("taken");
  for (const [n, o] of names) if (o.target === owner.target) names.delete(n);
  if (req.method === "DELETE") return say("free");
  names.set(wanted, owner);
  say("yours");
}).listen(8798, "127.0.0.1");
