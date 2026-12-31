import {
  Activity,
  FolderSync,
  HardDrive,
  Images,
  Moon,
  Settings,
  Sun,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { AuthDialog } from "./components/auth-dialog";
import { DriveHealthCard } from "./components/drive-health-card";
import { ExplorerPanel } from "./components/explorer-panel";
import { GooeyQuickActions } from "./components/gooey-actions";
import { HeroDriveCapsule } from "./components/hero-drive-capsule";
import { ChannelBarChart, StatTiles, ThroughputAreaChart } from "./components/live-graphs";
import { MediaTypesPanel } from "./components/media-types-panel";
import { ONBOARDING_KEY, OnboardingWalkthrough } from "./components/onboarding-walkthrough";
import { SettingsPanel } from "./components/settings-panel";
import { SyncPanel } from "./components/sync-panel";
import { TransfersPanel } from "./components/transfers-panel";
import { Alert } from "./components/ui/alert";
import { Badge } from "./components/ui/badge";
import { Button } from "./components/ui/button";
import { SegmentedControl } from "./components/ui/segmented-control";
import { api } from "./lib/bridge";
import { EffectsContext, loadEffectsMode, saveEffectsMode, type EffectsMode } from "./lib/effects";
import type { AppConfig, EngineSnapshot, ThemeMode } from "./lib/types";

type NavTab = "drive" | "media" | "transfers" | "sync" | "settings";

function applyTheme(mode: ThemeMode) {
  const root = document.documentElement;
  root.classList.add("kn-theme-switching");
  const sysDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true;
  const dark = mode === "light" ? false : mode === "system" ? sysDark : true;
  root.classList.toggle("dark", dark);
  root.style.colorScheme = dark ? "dark" : "light";
  try {
    localStorage.setItem("td-theme", mode);
  } catch {}
  requestAnimationFrame(() => {
    requestAnimationFrame(() => root.classList.remove("kn-theme-switching"));
  });
}

export function App() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [tab, setTab] = useState<NavTab>("drive");
  const [busyMount, setBusyMount] = useState(false);
  const [authOpen, setAuthOpen] = useState(false);
  const [tourOpen, setTourOpen] = useState<boolean>(() => {
    try {
      return localStorage.getItem(ONBOARDING_KEY) !== "1";
    } catch {
      return false;
    }
  });
  const [dismissedBanner, setDismissedBanner] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [createDriveOpen, setCreateDriveOpen] = useState(false);
  const [isDark, setIsDark] = useState<boolean>(() =>
    typeof document !== "undefined" ? document.documentElement.classList.contains("dark") : true
  );
  const [effectsMode, setEffectsModeState] = useState<EffectsMode>(() => loadEffectsMode());

  const setEffectsMode = useCallback((mode: EffectsMode) => {
    setEffectsModeState(mode);
    saveEffectsMode(mode);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.effects = effectsMode;
  }, [effectsMode]);

  const notify = useCallback((msg: string) => {
    setToast(msg);
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = window.setTimeout(() => setToast(null), 3200);
    return () => window.clearTimeout(t);
  }, [toast]);

  const refresh = useCallback(async () => {
    const snap = await api.getSnapshot();
    setSnapshot(snap);
    document.documentElement.dataset.reducedMotion = snap.reduced_motion ? "true" : "false";
    return snap;
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    void refresh().then((snap) => {
      applyTheme(snap.config.theme);
    });
    void api.subscribeSnapshot((snap) => {
      setSnapshot(snap);
      document.documentElement.dataset.reducedMotion = snap.reduced_motion ? "true" : "false";
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [refresh]);

  const handleToggleMount = async () => {
    if (!snapshot) return;
    setBusyMount(true);
    try {
      if (snapshot.mounter.mounted) {
        await api.unmountDrive();
        notify("Drive unmounted cleanly.");
      } else {
        const letter = await api.mountDrive();
        notify(`Mounted TelegramDrive at ${letter}:\\`);
      }
      await refresh();
    } catch (e) {
      notify(String(e));
    } finally {
      setBusyMount(false);
    }
  };

  const handleConfigPatch = async (patch: Partial<AppConfig> & { api_hash?: string }) => {
    await api.updateConfig(patch);
    await refresh();
  };

  const handleThemeChange = (mode: ThemeMode) => {
    applyTheme(mode);
    const sysDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true;
    setIsDark(mode === "light" ? false : mode === "system" ? sysDark : true);
    void handleConfigPatch({ theme: mode });
  };

  if (!snapshot) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-background text-muted-foreground">
        <div className="text-[13.5px]">Starting TelegramDrive…</div>
      </div>
    );
  }

  const bannerKey = snapshot.banner ? `${snapshot.banner.title}:${snapshot.banner.message}` : null;
  const showBanner = snapshot.banner && bannerKey !== dismissedBanner;

  return (
    <EffectsContext.Provider value={{ mode: effectsMode, setMode: setEffectsMode }}>
    <div className="min-h-screen bg-background text-foreground">
      {/* Frosted sticky header */}
      <header className="sticky top-0 z-30 border-b border-border/80 bg-background/85 backdrop-blur-xl">
        <div className="mx-auto flex max-w-5xl flex-col gap-3 px-5 py-3 sm:flex-row sm:items-center sm:justify-between sm:px-6">
          <div className="flex items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex size-7 items-center justify-center rounded-[8px] bg-primary text-primary-foreground shadow-xs">
                <HardDrive className="size-3.5" />
              </div>
              <span className="text-[14px] font-semibold tracking-tight text-foreground">
                TelegramDrive
              </span>
              {snapshot.mounter.sandbox_mode && (
                <Badge tone="neutral" shape="rounded">
                  Sandbox
                </Badge>
              )}
            </div>

            <div className="flex items-center gap-1.5 sm:hidden">
              <Button
                variant="ghost"
                size="sm"
                aria-label="Toggle color theme"
                icon={isDark ? <Sun className="size-4" /> : <Moon className="size-4" />}
                onClick={() => handleThemeChange(isDark ? "light" : "dark")}
              />
            </div>
          </div>

          <div className="flex items-center gap-2">
            <SegmentedControl
              aria-label="Primary navigation"
              value={tab}
              onValueChange={(v) => setTab(v as NavTab)}
              className="w-full sm:w-auto"
              options={[
                { value: "drive", label: "Drives", icon: <HardDrive /> },
                { value: "media", label: "Media", icon: <Images /> },
                {
                  value: "transfers",
                  label: "Queue",
                  icon: <Activity />,
                  count: snapshot.merge_queue.filter((q) => q.status !== "merged").length,
                },
                { value: "sync", label: "Sync", icon: <FolderSync /> },
                { value: "settings", label: "Settings", icon: <Settings /> },
              ]}
            />

            <Button
              variant="ghost"
              size="md"
              aria-label="Toggle color theme"
              icon={isDark ? <Sun className="size-4" /> : <Moon className="size-4" />}
              onClick={() => handleThemeChange(isDark ? "light" : "dark")}
              className="hidden sm:inline-flex"
            />
          </div>
        </div>
      </header>

      <main className="mx-auto max-w-5xl space-y-6 px-5 py-6 sm:px-6">
        {showBanner && snapshot.banner && (
          <Alert
            tone={snapshot.banner.tone}
            title={snapshot.banner.title}
            onDismiss={() => setDismissedBanner(bannerKey)}
            action={
              snapshot.banner.title.toLowerCase().includes("winfsp") ||
              snapshot.banner.message.toLowerCase().includes("rclone")
                ? {
                    label: "Install now",
                    onClick: () => {
                      notify("Installing WinFsp & rclone via winget…");
                      void api
                        .installMountDeps()
                        .then((msg) => {
                          notify(msg);
                          void refresh();
                        })
                        .catch((e) => notify(String(e)));
                    },
                  }
                : undefined
            }
          >
            {snapshot.banner.message}
          </Alert>
        )}

        {snapshot.auth.status === "signedin" && (
        <HeroDriveCapsule
          snapshot={snapshot}
          isDark={isDark}
          busy={busyMount}
          onToggleMount={() => void handleToggleMount()}
          onOpenExplorer={() => {
            void api.openInExplorer();
            if (snapshot.mounter.sandbox_mode) {
              notify(`Sandbox mode: virtual drive ${snapshot.mounter.letter ?? snapshot.config.drive_letter}:\\`);
            }
          }}
          onConnect={() => setAuthOpen(true)}
        />
        )}

        {snapshot.auth.status !== "signedin" && tab !== "settings" ? (
          <div className="kn-page-enter rounded-[18px] border border-border bg-card p-8 text-center shadow-xs sm:p-12">
            <div className="mx-auto flex size-14 items-center justify-center rounded-[16px] border border-border bg-field text-foreground">
              <HardDrive className="size-6" />
            </div>
            <h1 className="mt-5 text-[22px] font-semibold tracking-tight text-foreground">
              Connect your Telegram to get started
            </h1>
            <p className="mx-auto mt-2 max-w-md text-[13.5px] leading-relaxed text-muted-foreground">
              TelegramDrive uses your own private Telegram chats and channels as encrypted virtual
              drives in Windows Explorer. Nothing is loaded or mounted until you sign in.
            </p>
            <div className="mt-6 flex flex-wrap items-center justify-center gap-2.5">
              <Button variant="primary" size="lg" onClick={() => setAuthOpen(true)}>
                Connect Telegram
              </Button>
              <Button variant="secondary" size="lg" onClick={() => setTourOpen(true)}>
                View walkthrough
              </Button>
            </div>
          </div>
        ) : (
        <>
        {tab === "drive" && (
          <div key="drive" className="kn-page-enter space-y-6">
            <DriveHealthCard
              drives={snapshot.drives}
              accounts={snapshot.config.accounts}
              systemUsedLetters={snapshot.system_used_letters}
              onChanged={() => void refresh()}
              onNotify={notify}
              createOpen={createDriveOpen}
              setCreateOpen={setCreateDriveOpen}
            />
            <StatTiles
              bytes={snapshot.drives.reduce((s, d) => s + d.bytes, 0)}
              channels={snapshot.drives.reduce((s, d) => s + d.channels, 0)}
              multipartFiles={snapshot.stats.multipart_files}
              totalParts={snapshot.drives.reduce((s, d) => s + d.parts, 0)}
              latencyMs={snapshot.telemetry.latency_ms}
            />
            <div className="grid gap-5 lg:grid-cols-2">
              <ThroughputAreaChart history={snapshot.telemetry.history} />
              <ChannelBarChart channels={snapshot.channels} />
            </div>
            <ExplorerPanel
              driveLetter={snapshot.mounter.letter ?? snapshot.config.drive_letter}
              onChanged={() => void refresh()}
            />
          </div>
        )}

        {tab === "media" && (
          <div key="media" className="kn-page-enter">
            <MediaTypesPanel stats={snapshot.media_stats} />
          </div>
        )}

        {tab === "transfers" && (
          <div key="transfers" className="kn-page-enter">
            <TransfersPanel
              snapshot={snapshot}
              onChanged={() => void refresh()}
              onNotify={notify}
            />
          </div>
        )}

        {tab === "sync" && (
          <div key="sync" className="kn-page-enter">
            <SyncPanel
              snapshot={snapshot}
              onChanged={() => void refresh()}
              onNotify={notify}
            />
          </div>
        )}
        </>
        )}

        {tab === "settings" && (
          <div key="settings" className="kn-page-enter">
            <SettingsPanel
              snapshot={snapshot}
              onConfigPatch={handleConfigPatch}
              onThemeChange={handleThemeChange}
              onOpenAuth={() => setAuthOpen(true)}
              onOpenWalkthrough={() => setTourOpen(true)}
              onSignOut={() => {
                void api.signOut().then(() => {
                  notify("Signed out of Telegram.");
                  void refresh();
                });
              }}
              onNotify={notify}
            />
          </div>
        )}
      </main>

      {snapshot.auth.status === "signedin" && (
      <GooeyQuickActions
        isDark={isDark}
        onNewDrive={() => {
          setTab("drive");
          setCreateDriveOpen(true);
        }}
        onNewFolder={() => {
          setTab("drive");
          notify("Use New folder inside Drive explorer");
        }}
        onSync={() => setTab("sync")}
      />
      )}

      <footer className="mx-auto max-w-5xl px-5 pt-2 pb-24 text-center text-[11.5px] text-muted-foreground sm:px-6">
        TelegramDrive · Unlimited encrypted cloud storage on your own Telegram
      </footer>

      <OnboardingWalkthrough
        open={tourOpen}
        hasApiCredentials={snapshot.auth.has_api_credentials}
        isSandbox={snapshot.mounter.sandbox_mode}
        onClose={() => setTourOpen(false)}
        onComplete={() => {
          void refresh();
        }}
      />

      <AuthDialog
        open={authOpen}
        hasApiCredentials={snapshot.auth.has_api_credentials}
        isSandbox={snapshot.mounter.sandbox_mode}
        onClose={() => setAuthOpen(false)}
        onSignedIn={() => {
          notify("Connected to Telegram.");
          void refresh();
        }}
      />

      {toast && (
        <div
          role="status"
          className="pointer-events-none fixed bottom-5 left-1/2 z-50 max-w-[calc(100vw-2rem)] -translate-x-1/2 rounded-full border border-border bg-card/95 px-4 py-2 text-[12.5px] font-medium whitespace-nowrap text-foreground shadow-lg backdrop-blur-md animate-[kn-fade-in_180ms_cubic-bezier(0.22,1,0.36,1)]"
        >
          {toast}
        </div>
      )}
    </div>
    </EffectsContext.Provider>
  );
}

export default App;
