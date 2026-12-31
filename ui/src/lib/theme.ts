import { useSyncExternalStore } from "react";
import type { ThemeMode } from "./types";

const system = matchMedia("(prefers-color-scheme: dark)");
const root = document.documentElement;
const listeners = new Set<() => void>();
let mode: ThemeMode = "dark";

function apply() {
  const dark = mode === "system" ? system.matches : mode === "dark";
  if (root.classList.contains("dark") !== dark) {
    // Everything changes colour in one frame instead of fading at different speeds.
    root.dataset.switching = "";
    root.classList.toggle("dark", dark);
    requestAnimationFrame(() => requestAnimationFrame(() => delete root.dataset.switching));
  }
  listeners.forEach((l) => l());
}

system.addEventListener("change", apply);

export function setTheme(next: ThemeMode) {
  mode = next;
  localStorage.setItem("td-theme", next); // read by theme.js at the next start
  apply();
}

export const useDark = () =>
  useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    () => root.classList.contains("dark"),
  );
