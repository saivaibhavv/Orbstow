import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  test: { include: ["test/**/*.test.ts"] },
  plugins: [
    {
      // Telegram is replaced by memory. Everything else is the real service.
      name: "fake-telegram",
      enforce: "pre",
      resolveId(id, from) {
        if (id === "./telegram" && from?.endsWith("pipe.ts")) return fileURLToPath(new URL("./test/telegram.fake.ts", import.meta.url));
      },
    },
    cloudflareTest({
      main: "./src/worker.ts",
      wrangler: { configPath: "./wrangler.json" },
      miniflare: { compatibilityFlags: ["nodejs_compat"], bindings: { KEY: "test-key", ACCESS: '{"username":"test_bot"}' } },
    }),
  ],
});
