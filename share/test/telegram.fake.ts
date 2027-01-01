import type { Part } from "../src/types";
import { blocks, type Sending } from "../src/telegram";

/** What message `m` holds: every byte follows from its place. */
export const content = (m: number, size: number) => Uint8Array.from({ length: size }, (_, i) => (i * 7 + m * 31 + (i >> 8)) & 255);

export class Slower extends Error {
  constructor(readonly seconds: number) {
    super();
  }
}

export interface Message {
  chat: string;
  name: string;
  type: string;
  caption: string;
  data: Uint8Array;
}
/** Everything that was uploaded. Shared by all objects, as on Telegram. */
const pieces = new Map<string, Map<number, Uint8Array>>();
const messages = new Map<string, Message>();
let next = 10_000;
/** For tests: what happens with the next requests. */
export const plan = { slow: 0, lose: 0 };
export const sent = (c: string, m: number) => messages.get(`${c}:${m}`);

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
        const data = messages.get(`${n.part.c}:${n.part.m}`)?.data ?? content(n.part.m, n.part.size);
        c.enqueue(data.subarray(n.at + n.from, n.at + n.to));
      },
    });
  }
  async save(f: Sending, at: number, data: Uint8Array) {
    if (plan.slow-- > 0) throw new Slower(1);
    const of = pieces.get(f.id) ?? new Map<number, Uint8Array>();
    pieces.set(f.id, of.set(at, data.slice()));
  }
  async post(chat: string, f: Sending, name: string, type: string, caption: string) {
    const of = [...(pieces.get(f.id) ?? [])].sort(([a], [b]) => a - b);
    const data = new Uint8Array(f.size);
    let have = 0;
    for (const [at, d] of of) {
      data.set(d, at);
      have += d.length;
    }
    if (have !== f.size || plan.lose-- > 0) throw new Error("FILE_PART_0_MISSING");
    messages.set(`${chat}:${++next}`, { chat, name, type, caption, data });
    return next;
  }
  async delete(chat: string, ids: number[]) {
    for (const id of ids) messages.delete(`${chat}:${id}`);
  }
}
