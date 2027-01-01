// Brings the bytes from Telegram. Holds one connection while somebody reads.
import { DurableObject } from "cloudflare:workers";
import { Telegram } from "./telegram";
import type { Item, Part } from "./types";
import { zip } from "./zip";

export type Wanted = { parts: Part[]; start: number; end: number } | { zip: Item[] };

export class Pipe extends DurableObject<Env> {
  #telegram = new Telegram(this.ctx.storage.kv, JSON.parse(this.env.ACCESS));

  async check(): Promise<void> {
    await this.#telegram.check();
  }

  /** Meets Telegram for the first time, which takes seconds, before a visitor has to wait for it. */
  async warm(part: Part): Promise<void> {
    await this.#telegram.read([part], 0, Math.min(1, part.size)).pipeTo(new WritableStream());
  }

  override async fetch(req: Request): Promise<Response> {
    const w = (await req.json()) as Wanted;
    const t = this.#telegram;
    if ("zip" in w) {
      const pieces = zip(w.zip, (i) => t.read(i.parts, 0, i.size));
      const body = new ReadableStream<Uint8Array>(
        {
          pull: async (c) => {
            const { value, done } = await pieces.next();
            if (done) c.close();
            else c.enqueue(value);
          },
          cancel: () => void pieces.return(undefined),
        },
        { highWaterMark: 1, size: () => 1 },
      );
      return new Response(body);
    }
    // Looked up first, so a missing file is an answer and not a download that breaks off.
    try {
      if (w.parts[0]) await t.check(w.parts[0]);
    } catch (e) {
      console.warn(`Not readable: ${(e as Error).message}`);
      return new Response(null, { status: 502 });
    }
    return new Response(t.read(w.parts, w.start, w.end));
  }
}
