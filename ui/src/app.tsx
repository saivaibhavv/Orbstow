import { listen } from "@tauri-apps/api/event";
import { Component, lazy, Suspense, useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Empty } from "@/knowns/ui/empty";
import { Spinner } from "@/knowns/ui/spinner";
import { useToast } from "@/knowns/ui/toast";
import { AddFilesProvider } from "@/components/add-files";
import { useAction } from "@/components/common";
import { NewDriveDialog } from "@/components/drive-form";
import { EditDriveDialog } from "@/components/drive-settings";
import { Onboarding } from "@/components/onboarding";
import { Shell } from "@/components/shell";
import { SignIn } from "@/components/sign-in";
import { api, inApp, messageOf } from "@/lib/api";
import { setSystemReduced } from "@/lib/effects";
import { NavCtx, PAGES, type Page } from "@/lib/nav";
import { connect, useReady, useSnap } from "@/lib/store";
import { setTheme } from "@/lib/theme";
import type { EngineEvent } from "@/lib/types";
import { DrivesPage } from "@/pages/drives";

const FilesPage = lazy(() => import("@/pages/files").then((m) => ({ default: m.FilesPage })));
const ActivityPage = lazy(() => import("@/pages/activity").then((m) => ({ default: m.ActivityPage })));
const ChatsPage = lazy(() => import("@/pages/chats").then((m) => ({ default: m.ChatsPage })));
const SharedPage = lazy(() => import("@/pages/shared").then((m) => ({ default: m.SharedPage })));
const SettingsPage = lazy(() => import("@/pages/settings").then((m) => ({ default: m.SettingsPage })));

export function App() {
  const ready = useReady();
  const [error, setError] = useState<string | null>(null);

  const start = useCallback(() => {
    setError(null);
    connect().catch((e) => setError(messageOf(e)));
  }, []);
  useEffect(() => {
    if (!inApp) return;
    start();
    // The window stays hidden until there is something to show.
    void api.windowReady();
  }, [start]);

  if (!inApp) {
    return <Centered title="Open Orbstow from the Start menu" description="This page only works inside the app." />;
  }
  if (error) {
    return <Centered title="Orbstow could not start" description={error} action={<Button onClick={start}>Try again</Button>} />;
  }
  if (!ready) {
    return (
      <div className="grid h-full place-items-center text-muted-foreground">
        <Spinner />
      </div>
    );
  }
  return <Main />;
}

/** The engine keeps running when the window has a problem, so loading it again is enough. */
export class Rescue extends Component<{ children: ReactNode }> {
  state: { error: string | null } = { error: null };
  static getDerivedStateFromError(e: unknown) {
    return { error: messageOf(e) };
  }
  render() {
    if (this.state.error === null) return this.props.children;
    return (
      <Centered
        title="This window had a problem"
        description={`Your drives keep working. ${this.state.error}`}
        action={<Button onClick={() => location.reload()}>Load again</Button>}
      />
    );
  }
}

function Centered({ title, description, action }: { title: string; description: string; action?: ReactNode }) {
  return (
    <div className="grid h-full place-items-center p-6">
      <Empty title={title} description={description} actions={action} />
    </div>
  );
}

const TONE = { info: "neutral", success: "success", warning: "warning", error: "danger" } as const;

const SETUP_DONE = "td-setup-done";

function Main() {
  const toast = useToast();
  const theme = useSnap((s) => s.config.theme);
  const reduced = useSnap((s) => s.reduced_motion);
  const signedIn = useSnap((s) => s.signed_in);
  const needsApp = useSnap((s) => s.needs_credentials);
  const accounts = useSnap((s) => s.config.accounts.filter((a) => a.connected).length);
  const hasDrives = useSnap((s) => s.config.drives.length > 0);
  const [page, setPage] = useState<Page>("drives");
  const [setupDone, setSetupDone] = useState(() => localStorage.getItem(SETUP_DONE) !== null);
  const [drive, setDrive] = useState<{ open: boolean; restore?: boolean }>({ open: false });
  const [editing, setEditing] = useState<string | null>(null);
  const [adding, setAdding] = useState<number | null>(null);
  const { busy, run } = useAction();

  useEffect(() => setTheme(theme), [theme]);
  useEffect(() => setSystemReduced(reduced), [reduced]);
  useEffect(() => {
    const off = listen<EngineEvent>("engine-event", ({ payload: e }) =>
      toast({ title: e.message, tone: TONE[e.level], duration: e.level === "error" || e.level === "warning" ? 8000 : undefined }),
    );
    return () => void off.then((f) => f());
  }, [toast]);

  // The panel at the clock asks for a page.
  useEffect(() => {
    const off = listen<string>("open-page", ({ payload: p }) => PAGES.includes(p as Page) && setPage(p as Page));
    return () => void off.then((f) => f());
  }, []);

  // Closes the sign-in window when the new account has arrived.
  useEffect(() => {
    if (adding !== null && accounts > adding) setAdding(null);
  }, [accounts, adding]);

  const nav = useMemo(
    () => ({
      page,
      go: setPage,
      newDrive: (restore?: boolean) => setDrive({ open: true, restore }),
      editDrive: setEditing,
      addAccount: () => setAdding(accounts),
      installTools: () =>
        void run("tools", api.installTools, (t) =>
          t.rclone_available && t.winfsp_installed ? "WinFsp and rclone are installed" : undefined,
        ),
      installing: busy === "tools",
    }),
    [page, accounts, busy, run],
  );

  const finishSetup = () => {
    localStorage.setItem(SETUP_DONE, "1");
    setSetupDone(true);
  };

  return (
    <NavCtx.Provider value={nav}>
      {needsApp || !signedIn || (!hasDrives && !setupDone) ? (
        <Onboarding onDone={finishSetup} />
      ) : (
        <AddFilesProvider>
          <Shell>
            <Suspense fallback={null}>
              <div key={page} className="td-page">
                {page === "drives" && <DrivesPage />}
                {page === "files" && <FilesPage />}
                {page === "activity" && <ActivityPage />}
                {page === "shared" && <SharedPage />}
                {page === "chats" && <ChatsPage />}
                {page === "settings" && <SettingsPage />}
              </div>
            </Suspense>
          </Shell>
        </AddFilesProvider>
      )}
      <NewDriveDialog open={drive.open} restore={drive.restore} onClose={() => setDrive((d) => ({ ...d, open: false }))} />
      <EditDriveDialog id={editing} onClose={() => setEditing(null)} />
      <Dialog open={adding !== null} onOpenChange={() => setAdding(null)} title="Add a Telegram account" size="sm" bodyClassName="px-5 pt-3 pb-6">
        {adding !== null && <SignIn />}
      </Dialog>
    </NavCtx.Provider>
  );
}
