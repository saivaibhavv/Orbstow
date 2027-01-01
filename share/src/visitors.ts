// What a request tells about the device and the place it comes from.
import type { Facts } from "./types";

const ID = /^[\w-]{20,40}$/;
export const isId = (s: string | undefined): s is string => !!s && ID.test(s);
export const newId = () => crypto.randomUUID().replaceAll("-", "");

const cut = (s: unknown, max = 100) => (typeof s === "string" && s ? s.slice(0, max) : null);

/** Without its end an address still names the network, but no longer one line in it. */
export function shortIp(ip: string): string {
  if (!ip.includes(":")) return ip.replace(/\.\d+$/, ".x");
  return `${ip.split("::")[0]!.split(":").slice(0, 3).join(":")}::x`;
}

/** The page adds what only the browser knows: screen, model and the site with the link. */
export function factsOf(req: Request): Facts {
  const cf = (req.cf ?? {}) as Partial<IncomingRequestCfProperties>;
  const q = new URL(req.url).searchParams;
  return {
    agent: cut(req.headers.get("user-agent"), 400),
    model: cut(q.get("model")),
    system: cut(q.get("system")),
    screen: /^\d{2,5}x\d{2,5}$/.test(q.get("screen") ?? "") ? q.get("screen") : null,
    from: cut(q.get("from")),
    language: cut(req.headers.get("accept-language")?.split(/[,;]/)[0], 20),
    country: cut(cf.country),
    region: cut(cf.region),
    city: cut(cf.city),
    zone: cut(cf.timezone),
    network: cut(cf.asOrganization),
    ip: cut(shortIp(req.headers.get("cf-connecting-ip") ?? ""), 60),
    edge: cut(cf.colo),
    protocol: [cf.httpProtocol, cf.tlsVersion].filter(Boolean).join(" · ") || null,
  };
}
