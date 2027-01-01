// Visits through the user's own name, such as anna.orbstow-share.workers.dev (`names/`). They come from
// another Worker, so what is known about the visitor is in a header.
import { same, sign } from "./http";

const FRONT = "x-orbstow-front";
const VISITOR = "x-orbstow-visitor";

interface Visitor {
  name: string;
  origin: string;
  ip: string;
  cf: Record<string, unknown>;
}

/** Only this service and the owner's PCs can make it. `sharing/address.rs` does the same. */
export const frontKey = (key: string, name: string) => sign(key, `front\n${name}`);

/** The visit as if there were nothing in between, or `null` when it does not come from there. */
export async function unwrap(req: Request, env: Env): Promise<Request | null> {
  const [front, about] = [req.headers.get(FRONT), req.headers.get(VISITOR)];
  if (!front || !about) return null;
  let v: Visitor;
  let url: URL;
  try {
    v = JSON.parse(decodeURIComponent(about)) as Visitor;
    url = new URL(req.url);
    const origin = new URL(v.origin);
    url.protocol = origin.protocol;
    url.host = origin.host;
  } catch {
    return null;
  }
  // Anybody can write such a header, but not this key.
  if (typeof v.name !== "string" || !(await same(front, await frontKey(env.KEY, v.name)))) return null;
  const headers = new Headers(req.headers);
  headers.delete(FRONT);
  headers.delete(VISITOR);
  headers.set("cf-connecting-ip", String(v.ip));
  return new Request(new Request(url, req), { headers, cf: v.cf } as RequestInit);
}
