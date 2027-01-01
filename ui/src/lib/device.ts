import type { Visit } from "./types";

export type DeviceKind = "phone" | "tablet" | "computer" | "tv" | "program";

const BROWSERS: [RegExp, string][] = [
  [/EdgA?(?:iOS)?\/(\d+)/, "Edge"],
  [/OPR\/(\d+)/, "Opera"],
  [/SamsungBrowser\/(\d+)/, "Samsung Internet"],
  [/Vivaldi\/(\d+)/, "Vivaldi"],
  [/YaBrowser\/(\d+)/, "Yandex Browser"],
  [/UCBrowser\/(\d+)/, "UC Browser"],
  [/DuckDuckGo\/(\d+)/, "DuckDuckGo"],
  [/Instagram (\d+)/, "Instagram"],
  [/FBAV\/(\d+)/, "Facebook"],
  [/(?:Firefox|FxiOS)\/(\d+)/, "Firefox"],
  [/CriOS\/(\d+)/, "Chrome"],
  [/Android.*; wv\).*Chrome\/(\d+)/, "An Android app"],
  [/Chrome\/(\d+)/, "Chrome"],
  [/Version\/(\d+)[\d.]* (?:Mobile\/\w+ )?Safari/, "Safari"],
];

type Facts = Pick<Visit, "agent" | "model" | "system">;

function systemOf(v: Facts, agent: string): string | null {
  // Browsers say “Windows NT 10.0” for both. The exact version comes separately: 13 and up is Windows 11.
  const [name, version] = [v.system?.replace(/ [\d.]*$/, ""), Number(v.system?.match(/ (\d+)/)?.[1])];
  if (name === "Windows") return version ? `Windows ${version >= 13 ? 11 : 10}` : "Windows";
  if (name === "Android" && version) return `Android ${version}`;
  if (name === "macOS" && version) return `macOS ${version}`;
  if (/Windows NT 10/.test(agent)) return "Windows";
  if (/Windows NT/.test(agent)) return "An old Windows";
  const android = agent.match(/Android (\d+)/);
  if (android) return `Android ${android[1]}`;
  const ios = agent.match(/(iPhone|iPad).*? OS (\d+)/);
  if (ios) return `${ios[1] === "iPad" ? "iPadOS" : "iOS"} ${ios[2]}`;
  if (/CrOS/.test(agent)) return "ChromeOS";
  if (/Mac OS X/.test(agent)) return "macOS";
  return /Linux/.test(agent) ? "Linux" : null;
}

/** What a browser says about itself, in words. */
export function deviceOf(v: Facts): { kind: DeviceKind; title: string; browser: string | null; system: string | null } {
  const agent = v.agent ?? "";
  const hit = BROWSERS.map(([re, name]) => ({ name, version: agent.match(re)?.[1] })).find((b) => b.version);
  const browser = hit ? `${hit.name} ${hit.version}` : null;
  const system = systemOf(v, agent);
  const apple = agent.match(/iPhone|iPad/)?.[0];
  // “K” is what Android writes when it hides the model.
  const model = v.model ?? apple ?? agent.match(/Android [\d.]+; ([^;)]+?)(?: Build|\))/)?.[1]?.replace(/^K$/, "") ?? null;
  if (!hit && !/Mozilla/.test(agent)) {
    const name = agent.match(/^[\w .-]+/)?.[0]?.trim();
    return { kind: "program", title: name ? `A program (${name})` : "An unknown program", browser, system };
  }
  const kind: DeviceKind = /TV|BRAVIA|AFT[A-Z]/.test(agent)
    ? "tv"
    : /iPad|Tablet/.test(agent) || (/Android/.test(agent) && !/Mobile/.test(agent))
      ? "tablet"
      : /iPhone|Mobile/.test(agent)
        ? "phone"
        : "computer";
  const what = model || { tv: "TV", tablet: "Tablet", phone: "Phone", computer: system ? `${system} computer` : "Computer", program: "" }[kind];
  return { kind, title: [what, hit?.name].filter(Boolean).join(" · "), browser, system };
}

const names = (type: "region" | "language") => {
  const list = new Intl.DisplayNames(["en"], { type });
  return (code: string | null) => {
    try {
      return code && code !== "*" ? (list.of(code) ?? code) : null;
    } catch {
      return code; // Cloudflare has codes of its own, such as T1 for Tor.
    }
  };
};
const region = names("region");
export const languageOf = names("language");
export const countryOf = (code: string | null) => (code === "T1" ? "Tor network" : code === "XX" ? null : region(code));

export const placeOf = (v: Pick<Visit, "city" | "region" | "country">) => [v.city, v.region !== v.city && v.region, countryOf(v.country)].filter(Boolean).join(", ") || null;
