import { createContext, useContext } from "react";

export type EffectsMode = "full" | "minimal" | "none";

export const EFFECTS_STORAGE_KEY = "td-effects-mode";

export function loadEffectsMode(): EffectsMode {
  try {
    const raw = localStorage.getItem(EFFECTS_STORAGE_KEY);
    if (raw === "full" || raw === "minimal" || raw === "none") return raw;
  } catch {}
  return "minimal";
}

export function saveEffectsMode(mode: EffectsMode) {
  try {
    localStorage.setItem(EFFECTS_STORAGE_KEY, mode);
  } catch {}
  if (typeof document !== "undefined") {
    document.documentElement.dataset.effects = mode;
    if (mode === "none") {
      document.documentElement.dataset.reducedMotion = "true";
    }
  }
}

export const EffectsContext = createContext<{
  mode: EffectsMode;
  setMode: (mode: EffectsMode) => void;
}>({
  mode: "minimal",
  setMode: () => {},
});

export function useEffectsMode() {
  return useContext(EffectsContext);
}
