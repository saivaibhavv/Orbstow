import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Spinner } from "@/knowns/ui/spinner";
import { SharePanel } from "@/components/share-panel";
import { api, messageOf } from "@/lib/api";
import { setSystemReduced } from "@/lib/effects";
import { connect, useReady, useSnap } from "@/lib/store";
import { setTheme } from "@/lib/theme";
import type { ShareTarget } from "@/lib/types";

/** The small window that “Share with Orbstow” in Explorer opens. */
export function ShareWindow() {
  const ready = useReady();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    connect().catch((e) => setError(messageOf(e)));
  }, []);
  if (error) return <Note>{error}</Note>;
  if (ready) return <Target />;
  return (
    <div className="grid h-full place-items-center text-muted-foreground">
      <Spinner />
    </div>
  );
}

const Note = ({ children }: { children: string }) => (
  <div className="p-5">
    <Alert tone="danger">{children}</Alert>
  </div>
);

function Target() {
  const theme = useSnap((s) => s.config.theme);
  const reduced = useSnap((s) => s.reduced_motion);
  const signedIn = useSnap((s) => s.signed_in);
  const [target, setTarget] = useState<ShareTarget | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => setTheme(theme), [theme]);
  useEffect(() => setSystemReduced(reduced), [reduced]);

  const load = useCallback(() => {
    api.shareTarget().then(
      (t) => {
        setTarget(t);
        setError(null);
      },
      (e) => setError(messageOf(e)),
    );
  }, []);
  useEffect(() => {
    load();
    // Something else was chosen in Explorer while this window was open.
    const off = listen("share-target", load);
    return () => void off.then((f) => f());
  }, [load]);

  if (!signedIn) return <Note>Sign in to Orbstow first.</Note>;
  if (error) return <Note>{error}</Note>;
  return <main className="h-full overflow-y-auto p-5">{target && <SharePanel key={`${target.drive_id}${target.path}`} target={target} />}</main>;
}
