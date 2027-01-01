import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";

/**
 * Loads at the start, when the sharing service reports news, and every now and then. Most of these questions are
 * answered from the app's memory. Never two at once, so a slow answer does not replace a newer one.
 * `again` starts over when it changes. `load` asks `late` after waiting, and then shows nothing.
 */
export function useFresh(load: (late: () => boolean) => Promise<void>, every: number, again?: unknown) {
  useEffect(() => {
    let over = false;
    let busy = false;
    let called = false;
    let t: ReturnType<typeof setTimeout>;
    const go = async () => {
      if (over) return;
      if (busy) {
        called = true;
        return;
      }
      clearTimeout(t);
      busy = true;
      do {
        called = false;
        if (!document.hidden) await load(() => over);
      } while (called && !over);
      busy = false;
      if (!over) t = setTimeout(() => void go(), every);
    };
    const look = () => void (document.hidden || go());
    void go();
    document.addEventListener("visibilitychange", look);
    const off = listen("service-news", () => void go());
    return () => {
      over = true;
      clearTimeout(t);
      document.removeEventListener("visibilitychange", look);
      void off.then((f) => f());
    };
  }, [load, every, again]);
}
