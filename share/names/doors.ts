// Each name is a tiny Worker that hands its visitors to this one, because `workers.dev` knows no wildcards.
import type { Env } from "./worker";

const US = "names";

/** False also when nobody answers. Every request can be made again. */
async function cloudflare(env: Env, method: string, path: string, body?: BodyInit, type?: string): Promise<boolean> {
  const headers: Record<string, string> = { authorization: `Bearer ${env.TOKEN}`, ...(type ? { "content-type": type } : {}) };
  try {
    const r = await fetch(`https://api.cloudflare.com/client/v4/accounts/${env.ACCOUNT}/workers/scripts/${path}`, { method, headers, signal: AbortSignal.timeout(20_000), ...(body ? { body } : {}) });
    if (!r.ok) console.warn(`Cloudflare answers ${r.status} to ${method}`);
    await r.body?.cancel();
    return r.ok || (method === "DELETE" && r.status === 404);
  } catch (e) {
    console.warn(`Cloudflare does not answer to ${method}: ${(e as Error).message}`);
    return false;
  }
}

export async function openDoor(env: Env, name: string): Promise<boolean> {
  const form = new FormData();
  const about = { main_module: "door.js", compatibility_date: "2026-12-01", bindings: [{ type: "service", name: "NAMES", service: US }], observability: { enabled: false } };
  form.set("metadata", new Blob([JSON.stringify(about)], { type: "application/json" }));
  const code = "export default { fetch: (req, env) => env.NAMES.fetch(req) };";
  form.set("door.js", new File([code], "door.js", { type: "application/javascript+module" }));
  if (!(await cloudflare(env, "PUT", name, form))) return false;
  const on = JSON.stringify({ enabled: true, previews_enabled: false });
  return cloudflare(env, "POST", `${name}/subdomain`, on, "application/json");
}

export const closeDoor = (env: Env, name: string) => cloudflare(env, "DELETE", `${name}?force=true`);
