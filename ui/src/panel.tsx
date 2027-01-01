import { AppWindow, ArrowDownToLine, ArrowUpToLine, Check, Download, FolderOpen, Pause, Play, Power, Settings2 } from "lucide-react";
import { useEffect, useRef } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Button } from "@/knowns/ui/button";
import { Progress } from "@/knowns/ui/progress";
import { Switch } from "@/knowns/ui/switch";
import { DriveTile, useAction } from "@/components/common";
import { Logo } from "@/components/logo";
import { FileIcon } from "@/components/media-tiles";
import { api, messageOf } from "@/lib/api";
import { setSystemReduced } from "@/lib/effects";
import { bytes, plural, remaining, speed, waitFor } from "@/lib/format";
import { connect, refresh, useReady, useSnap } from "@/lib/store";
import { setTheme } from "@/lib/theme";
import type { DriveHealth } from "@/lib/types";
import { useUpdate } from "@/lib/update";

const ROWS = 4;

/** The small window at the clock. */
export function TrayPanel() {
  const ready = useReady();
  useEffect(() => {
    connect().catch((e) => console.error(messageOf(e)));
    const escape = (e: KeyboardEvent) => e.key === "Escape" && void api.hidePanel();
    addEventListener("keydown", escape);
    return () => removeEventListener("keydown", escape);
  }, []);
  return ready ? <Panel /> : null;
}

/** What moves right now, biggest news first. */
function Transfers() {
  const items = useSnap((s) => [
    ...s.queue
      .filter((q) => q.status === "uploading")
      .map((q) => ({ id: q.id, up: true, name: q.file_name, done: q.done_bytes, total: q.total_bytes, bps: q.speed_bps })),
    ...s.telemetry.active
      .filter((t) => t.kind === "download")
      .map((t) => ({ id: t.id, up: false, name: t.name, done: t.done_bytes, total: t.total_bytes, bps: t.speed_bps })),
  ]);
  const waiting = useSnap((s) => s.queue.filter((q) => q.status === "queued" || q.status === "retrywait").length);
  const stuck = useSnap((s) => s.queue.filter((q) => q.status === "blocked" || q.status === "conflict").length);
  const adding = useSnap((s) => s.adding);
  const paused = useSnap((s) => s.paused);
  const online = useSnap((s) => s.drives.some((d) => d.mounted));
  const open = () => void api.openWindow("activity");

  if (!items.length && !waiting && !stuck && !adding) {
    return (
      <p className="flex items-center gap-2.5 px-4 py-3.5 text-[13px] text-muted-foreground">
        <Check className="size-4 flex-none text-emerald-500" />
        {online ? "Everything is on Telegram" : "No drive is connected"}
      </p>
    );
  }
  const more = [
    items.length > ROWS && `${items.length - ROWS} more`,
    waiting > 0 && (paused ? `${waiting} paused` : `${waiting} waiting`),
    stuck > 0 && `${stuck} need attention`,
  ].filter(Boolean);
  return (
    <div className="py-1.5">
      {adding && (
        <div className="px-4 py-2">
          <div className="flex justify-between gap-3 text-[12.5px]">
            <span className="truncate">Reading {adding.name}</span>
            <span className="text-muted-foreground tabular-nums">
              {adding.files_done}/{adding.files_total}
            </span>
          </div>
          <Progress className="mt-1.5" size="sm" valueLabel="none" aria-label="Reading files" value={adding.bytes_done} max={Math.max(1, adding.bytes_total)} />
        </div>
      )}
      {items.slice(0, ROWS).map((t) => (
        <button key={t.id} type="button" onClick={open} className={cn("flex w-full items-center gap-3 px-4 py-2 text-left hover:bg-muted/50", focusRing, "-outline-offset-2")}>
          <FileIcon name={t.name} />
          <span className="min-w-0 flex-1">
            <span className="flex items-center gap-1.5">
              {t.up ? (
                <ArrowUpToLine className="size-3 flex-none text-upload" aria-label="Upload" />
              ) : (
                <ArrowDownToLine className="size-3 flex-none text-download" aria-label="Download" />
              )}
              <span className="truncate text-[13px] font-medium">{t.name}</span>
            </span>
            <Progress className="mt-1.5" size="sm" valueLabel="none" aria-label={t.name} value={t.done} max={Math.max(1, t.total)} />
            <span className="mt-1 block truncate text-[12px] text-muted-foreground tabular-nums">
              {[`${bytes(t.done)} of ${bytes(t.total)}`, t.bps > 0 && speed(t.bps), remaining(t.total - t.done, t.bps)].filter(Boolean).join(" · ")}
            </span>
          </span>
        </button>
      ))}
      {more.length > 0 && (
        <button
          type="button"
          onClick={open}
          className={cn("w-full px-4 py-2 text-left text-[12.5px] text-muted-foreground tabular-nums hover:bg-muted/50 hover:text-foreground", focusRing, "-outline-offset-2")}
        >
          {more.join(" · ")}
        </button>
      )}
    </div>
  );
}

function Drive({ health: d, busy, run }: { health: DriveHealth; busy: string | null; run: ReturnType<typeof useAction>["run"] }) {
  const id = d.drive.id;
  const pending = d.mounting || busy === id;
  return (
    <li className="flex items-center gap-3 px-4 py-2">
      <DriveTile drive={d.drive} />
      <div className="min-w-0 flex-1">
        <div className="truncate text-[13px] font-medium">{d.drive.label}</div>
        <div className={cn("truncate text-[12px] tabular-nums", d.problem ? "text-amber-600 dark:text-amber-400" : "text-muted-foreground")}>
          {pending ? (d.mounted ? "Disconnecting" : "Connecting") : (d.problem ?? (d.mounted ? `${plural(d.files, "file")} · ${bytes(d.bytes)}` : "Not connected"))}
        </div>
      </div>
      {d.mounted && !pending && (
        <Button
          size="sm"
          variant="ghost"
          icon={<FolderOpen />}
          aria-label={`Open ${d.drive.label} in Explorer`}
          onClick={() => void run("explorer", () => api.openInExplorer(id)).then(() => api.hidePanel())}
        />
      )}
      <Switch
        tone="emerald"
        aria-label={`Connect ${d.drive.label}`}
        checked={d.mounted !== pending}
        disabled={pending && !(d.mounting && !d.mounted)}
        onCheckedChange={(on) => void run(id, async () => void (await (on ? api.mount(id) : api.unmount(id))))}
      />
    </li>
  );
}

function Panel() {
  const theme = useSnap((s) => s.config.theme);
  const reduced = useSnap((s) => s.reduced_motion);
  const signedIn = useSnap((s) => s.signed_in);
  const drives = useSnap((s) => s.drives);
  const paused = useSnap((s) => s.paused);
  const uploads = useSnap((s) => s.queue.some((q) => q.status !== "done" && q.status !== "conflict"));
  const wait = useSnap((s) => s.flood_wait_seconds);
  const [up, down] = [useSnap((s) => s.telemetry.upload_bps), useSnap((s) => s.telemetry.download_bps)];
  const update = useUpdate();
  const { busy, run } = useAction();
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => setTheme(theme), [theme]);
  useEffect(() => setSystemReduced(reduced), [reduced]);
  // The window is exactly as high as its content.
  useEffect(() => {
    const el = root.current!;
    const o = new ResizeObserver(() => void api.panelSize(Math.ceil(el.scrollHeight)));
    o.observe(el);
    const shown = () => !document.hidden && void refresh();
    addEventListener("focus", shown);
    return () => {
      o.disconnect();
      removeEventListener("focus", shown);
    };
  }, []);

  return (
    <div className="h-full overflow-y-auto bg-popover">
      <div ref={root} className="divide-y">
        <header className="flex items-center gap-2.5 py-2.5 pr-2.5 pl-4">
          <Logo className="size-6" />
          <h1 className="text-[14px] font-semibold tracking-tight">Orbstow</h1>
          {(up > 0 || down > 0) && (
            <span className="ml-1 flex min-w-0 gap-2.5 truncate text-[12px] text-muted-foreground tabular-nums">
              {up > 0 && (
                <span className="flex items-center gap-1">
                  <ArrowUpToLine className="size-3 text-upload" aria-label="Upload" />
                  {speed(up)}
                </span>
              )}
              {down > 0 && (
                <span className="flex items-center gap-1">
                  <ArrowDownToLine className="size-3 text-download" aria-label="Download" />
                  {speed(down)}
                </span>
              )}
            </span>
          )}
          <span className="ml-auto flex">
            {(uploads || paused) && (
              <Button
                size="sm"
                variant="ghost"
                icon={paused ? <Play /> : <Pause />}
                aria-label={paused ? "Continue uploads" : "Pause uploads"}
                title={paused ? "Continue uploads" : "Pause uploads"}
                onClick={() => void run("pause", () => api.pauseUploads(!paused))}
              />
            )}
            <Button size="sm" variant="ghost" icon={<Settings2 />} aria-label="Settings" title="Settings" onClick={() => void api.openWindow("settings")} />
          </span>
        </header>

        {update && (
          <div className="flex items-center gap-3 px-4 py-2.5">
            <Download className="size-4 flex-none text-muted-foreground" />
            <span className="min-w-0 flex-1 truncate text-[13px] font-medium">Version {update.version} is available</span>
            <Button
              size="sm"
              loading={busy === "update"}
              onClick={() => void run("update", () => (update.can_install ? api.installUpdate() : api.openUrl(update.url)))}
            >
              {update.can_install ? "Update" : "Download"}
            </Button>
          </div>
        )}
        {wait > 0 && <p className="px-4 py-2.5 text-[12.5px] text-amber-600 dark:text-amber-400">Telegram asks to wait {waitFor(wait)}. Uploads continue afterwards.</p>}

        {signedIn ? (
          <>
            <Transfers />
            {drives.length > 0 ? (
              <ul aria-label="Drives" className="max-h-[280px] overflow-y-auto py-1.5">
                {drives.map((d) => (
                  <Drive key={d.drive.id} health={d} busy={busy} run={run} />
                ))}
              </ul>
            ) : (
              <p className="px-4 py-3.5 text-[13px] text-muted-foreground">You have no drives yet.</p>
            )}
          </>
        ) : (
          <p className="flex items-center gap-2.5 px-4 py-3.5 text-[13px] text-muted-foreground">
            <Power className="size-4 flex-none" />
            Sign in to connect your drives.
          </p>
        )}

        <footer className="p-2.5">
          <Button size="md" variant="secondary" className="w-full" icon={<AppWindow />} onClick={() => void api.openWindow()} data-autofocus>
            Open Orbstow
          </Button>
        </footer>
      </div>
    </div>
  );
}
