// The latest state from the engine. Components read slices of it and only draw again when their
// own slice changed, although a new snapshot arrives every second.
import { listen } from "@tauri-apps/api/event";
import { useRef, useSyncExternalStore } from "react";
import { api } from "./api";
import type { DriveHealth, Snapshot } from "./types";

let current: Snapshot | null = null;
const listeners = new Set<() => void>();

function publish(next: Snapshot) {
  current = next;
  listeners.forEach((l) => l());
}

/** Fetches the state now instead of waiting for the next second. */
export async function refresh() {
  publish(await api.snapshot());
}

export async function connect() {
  await listen<Snapshot>("engine-snapshot", (e) => publish(e.payload));
  // Snapshots pause while the window is hidden.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void refresh();
  });
  await refresh();
}

function same(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((k) => same((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]))
  );
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useReady = () => useSyncExternalStore(subscribe, () => current !== null);

/** Reads part of the state. Only use below the point where `useReady` is true. */
export function useSnap<T>(select: (s: Snapshot) => T): T {
  const last = useRef<{ value: T } | null>(null);
  return useSyncExternalStore(subscribe, () => {
    const value = select(current!);
    if (last.current && same(last.current.value, value)) return last.current.value;
    last.current = { value };
    return value;
  });
}

const activeDrive = (s: Snapshot): DriveHealth | undefined => s.drives.find((d) => d.drive.id === s.active_drive_id);

export const useActiveDrive = () => useSnap(activeDrive);
export const useActiveId = () => useSnap((s) => activeDrive(s)?.drive.id);
