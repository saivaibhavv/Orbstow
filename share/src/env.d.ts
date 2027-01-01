interface Env {
  GATE: DurableObjectNamespace<import("./gate").Gate>;
  FILES: DurableObjectNamespace<import("./files").Files>;
  PIPE: DurableObjectNamespace<import("./pipe").Pipe>;
  ASSETS: Fetcher;
  LIMIT: RateLimit;
  /** The bot and the user's Telegram app, as JSON. */
  ACCESS: string;
  /** Only in tests: stands in for Telegram. */
  BOT_API?: string;
  /** What the app proves itself with. */
  KEY: string;
}
