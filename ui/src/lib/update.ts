import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { api } from "./api";
import type { UpdateInfo } from "./types";

export const WEBSITE = "https://saivaibhavv.github.io/Orbstow/";
export const SOURCE = "https://github.com/saivaibhavv/Orbstow";

/** The new version of the app that was found, if there is one. */
export function useUpdate() {
  const [found, setFound] = useState<UpdateInfo | null>(null);
  useEffect(() => {
    const off = listen<UpdateInfo | null>("update-state", (e) => setFound(e.payload));
    void api.updateState().then(setFound);
    return () => void off.then((f) => f());
  }, []);
  return found;
}
