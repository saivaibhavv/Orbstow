// How lively the window is. "full" adds the WebGL effects, "minimal" keeps short transitions and
// the border glow, "none" stops all motion. Kept per PC, because it depends on the graphics card.
import { useSyncExternalStore } from "react";

export type Effects = "full" | "minimal" | "none";
const KEY = "td-effects";

const read = (): Effects => {
  const v = localStorage.getItem(KEY);
  return v === "minimal" || v === "none" ? v : "full";
};

let chosen = read();
let systemReduced = false;
const listeners = new Set<() => void>();
const media = window.matchMedia.bind(window);

const effective = (): Effects => (systemReduced || media("(prefers-reduced-motion: reduce)").matches ? "none" : chosen);

function apply() {
  document.documentElement.dataset.motion = effective() === "none" ? "off" : "on";
  listeners.forEach((l) => l());
}

// Components with scripted motion ask the browser. Answer for the setting as well.
window.matchMedia = (query) => {
  const list = media(query);
  if (!query.includes("prefers-reduced-motion: reduce") || effective() !== "none") return list;
  return new Proxy(list, {
    get(target, key) {
      if (key === "matches") return true;
      const v = Reflect.get(target, key, target) as unknown;
      return typeof v === "function" ? v.bind(target) : v;
    },
  });
};
media("(prefers-reduced-motion: reduce)").addEventListener("change", apply);
apply();

export function setEffects(next: Effects) {
  chosen = next;
  localStorage.setItem(KEY, next);
  apply();
}

/** From the engine: the Windows setting "Animation effects" or an override for tests. */
export function setSystemReduced(on: boolean) {
  if (on !== systemReduced) {
    systemReduced = on;
    apply();
  }
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useEffects = () => useSyncExternalStore(subscribe, effective);
export const useChosenEffects = () => useSyncExternalStore(subscribe, () => chosen);
