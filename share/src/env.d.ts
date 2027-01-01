interface Env {
  GATE: DurableObjectNamespace<import("./gate").Gate>;
  PIPE: DurableObjectNamespace<import("./pipe").Pipe>;
  ASSETS: Fetcher;
  LIMIT: RateLimit;
  /** The bot and the user's Telegram app, as JSON. */
  ACCESS: string;
  /** What the app proves itself with. */
  KEY: string;
}
