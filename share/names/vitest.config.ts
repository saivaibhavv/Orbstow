import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

export default defineConfig({
  root: import.meta.dirname,
  plugins: [
    cloudflareTest({
      main: "./worker.ts",
      wrangler: { configPath: "./wrangler.json" },
      miniflare: { compatibilityFlags: ["nodejs_compat"], bindings: { ACCOUNT: "acc", TOKEN: "test-token" } },
    }),
  ],
});
