import type { Part } from "../src/types";
import { blocks } from "../src/telegram";

/** What message `m` holds: every byte follows from its place. */
export const content = (m: number, size: number) => Uint8Array.from({ length: size }, (_, i) => (i * 7 + m * 31 + (i >> 8)) & 255);

export class Telegram {
  async check(part?: Part) {
    if (part?.m === 404) throw new Error("This file is no longer on Telegram");
    return part?.size ?? 0;
  }
  read(parts: Part[], start: number, end: number): ReadableStream<Uint8Array> {
    const todo = blocks(parts, start, end);
    return new ReadableStream({
      pull(c) {
        const n = todo.next().value;
        if (!n) return c.close();
        c.enqueue(content(n.part.m, n.part.size).subarray(n.at + n.from, n.at + n.to));
      },
    });
  }
}
