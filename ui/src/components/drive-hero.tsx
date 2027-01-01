import { ArrowDownToLine, ArrowUpToLine, Ellipsis, ExternalLink, FolderOpen, Lock, Power, RefreshCw, Settings2, Trash2, Unplug } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { cn } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Badge, type BadgeTone } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Chart } from "@/knowns/ui/chart/chart";
import { Dialog } from "@/knowns/ui/dialog";
import { Menu } from "@/knowns/ui/menu";
import { PasswordField } from "@/knowns/ui/password-field";
import { api } from "@/lib/api";
import { age, ago, bytes, count, duration, speed } from "@/lib/format";
import { useSnap } from "@/lib/store";
import type { DriveHealth, DriveStatus } from "@/lib/types";
import { DriveTile, useAction, useRemoveDrive } from "./common";
import { Beam, Wave, type WaveHandle } from "./effects";

export const STATUS: Record<DriveStatus, { label: string; tone: BadgeTone }> = {
  healthy: { label: "Connected", tone: "success" },
  syncing: { label: "Uploading", tone: "info" },
  degraded: { label: "Needs attention", tone: "warning" },
  offline: { label: "Offline", tone: "danger" },
  idle: { label: "Not connected", tone: "neutral" },
};

function Timer({ since }: { since: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  return <>{duration(now - since)}</>;
}

/** When each drive began to connect. Outside the component, so that it survives a look at another page. */
const connectingSince = new Map<string, number>();

/** True once the drive has been connecting for 10 seconds. */
function useSlow(id: string, connecting: boolean) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (!connecting) {
      connectingSince.delete(id);
      return;
    }
    const since = connectingSince.get(id) ?? Date.now();
    connectingSince.set(id, since);
    const t = setTimeout(() => setSlow(true), Math.max(0, since + 10_000 - Date.now()));
    return () => clearTimeout(t);
  }, [id, connecting]);
  return slow;
}

function UnlockDialog({ id, open, onClose }: { id: string; open: boolean; onClose: () => void }) {
  const [phrase, setPhrase] = useState("");
  const { busy, run } = useAction();
  const unlock = async () => {
    const ok = await run("unlock", async () => (await api.unlockDrive(id, phrase), true), "The drive is unlocked");
    if (ok) {
      setPhrase("");
      onClose();
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={onClose}
      size="sm"
      title="Unlock this drive"
      description="Enter the passphrase you chose when the drive was created."
      footer={
        <Button size="md" loading={busy !== null} disabled={phrase.length < 8} onClick={() => void unlock()}>
          Unlock
        </Button>
      }
    >
      <PasswordField
        aria-label="Passphrase"
        purpose="current"
        size="lg"
        value={phrase}
        onChange={(e) => setPhrase(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && void unlock()}
      />
    </Dialog>
  );
}

function Figure({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0">
      <dt className="truncate text-[12px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-[15px] font-semibold tracking-tight tabular-nums">{value}</dd>
    </div>
  );
}

/** The selected drive: what it is doing now and the one button that matters. */
export function DriveHero({ health, onSettings, onInstall }: { health: DriveHealth; onSettings: () => void; onInstall: () => void }) {
  const { drive, mounted, mounting } = health;
  const history = useSnap((s) => s.telemetry.history);
  const moving = history.length > 1 && history.some((p) => p.upload_bps + p.download_bps > 0);
  const toolsReady = useSnap((s) => (s.tools.rclone_available && s.tools.winfsp_installed) || drive.mount_engine === "native-webdav");
  const { busy, run } = useAction();
  const removal = useRemoveDrive();
  const [unlocking, setUnlocking] = useState(false);
  const wave = useRef<WaveHandle>(null);
  const power = useRef<HTMLButtonElement>(null);

  const toggle = async () => {
    const ok = await run("power", async () => (mounted ? (await api.unmount(drive.id), true) : (await api.mount(drive.id)) !== null));
    if (ok) wave.current?.play(power.current);
  };

  const status = mounting || busy === "power" ? { label: mounted ? "Disconnecting" : "Connecting", tone: "info" as const } : STATUS[health.status];
  const working = mounting || busy !== null;
  const connecting = mounting && !mounted;
  const slow = useSlow(drive.id, connecting);

  return (
    <Beam active={mounted} className="rounded-2xl" color={health.status === "syncing" ? "ocean" : "colorful"}>
      <Wave ref={wave} className="rounded-2xl border bg-card">
        <section aria-label={`Drive ${drive.label}`} className="bg-card">
          <div className="flex items-center gap-3.5 px-5 pt-5">
            <DriveTile drive={drive} large />
            <div className="min-w-0 flex-1">
              <h2 className="truncate text-[17px] font-semibold tracking-tight">{drive.label}</h2>
              <p className="flex items-baseline gap-1.5 text-[12.5px] leading-snug text-muted-foreground">
                {drive.encryption_enabled && <Lock className="size-3 flex-none translate-y-0.5" aria-label="Encrypted" />}
                <span className="min-w-0">
                {health.last_backup_ms ? `Backed up ${ago(health.last_backup_ms)}` : health.files + health.folders > 0 ? "No backup of the file list yet" : "Not used yet"}
                </span>
              </p>
            </div>
            <Badge tone={status.tone} dot size="lg">
              {status.label}
            </Badge>
            <Menu
              aria-label="Drive actions"
              align="end"
              width={220}
              trigger={<Button variant="ghost" size="md" icon={<Ellipsis />} aria-label="Drive actions" />}
              items={[
                {
                  id: "main",
                  items: [
                    { id: "sync", label: "Check for changes now", icon: <RefreshCw /> },
                    { id: "telegram", label: "Open in Telegram", icon: <ExternalLink />, disabled: !health.telegram_url },
                    { id: "settings", label: "Drive settings", icon: <Settings2 /> },
                  ],
                },
                { id: "danger", items: [{ id: "remove", label: "Remove from this PC", icon: <Trash2 />, danger: true }] },
              ]}
              onSelect={(item) => {
                if (item.id === "sync") void run("sync", () => api.syncNow(drive.id), "Everything is up to date");
                if (item.id === "telegram" && health.telegram_url) void run("open", () => api.openUrl(health.telegram_url!));
                if (item.id === "settings") onSettings();
                if (item.id === "remove") void removal.remove(drive, (force) => api.removeDrive(drive.id, force));
              }}
            />
          </div>

          {/* Only takes up room while something was transferred in the last minute. */}
          <div className={cn("mt-4 transition-[height] duration-(--kn-dur-slow)", moving ? "h-[92px]" : "h-0")} aria-hidden={!moving}>
            {moving && (
              <Chart
                type="area"
                bare
                fadeArea
                curve="smooth"
                height={92}
                slots={60}
                legend={false}
                label="Speed during the last minute"
                data={history.map((p) => ({ t: String(p.ts_ms), up: p.upload_bps, down: p.download_bps }))}
                x="t"
                formatX={age(history)}
                series={[
                  { key: "down", label: "Download", color: "var(--download)" },
                  { key: "up", label: "Upload", color: "var(--upload)" },
                ]}
                format={speed}
                endDot
              />
            )}
          </div>

          <dl className="grid grid-cols-2 gap-x-4 gap-y-3.5 px-5 pt-4 pb-5 min-[520px]:grid-cols-4">
            <div className="min-w-0">
              <dt className="truncate text-[12px] text-muted-foreground">{mounted ? "Connected for" : "Connection"}</dt>
              <dd className="mt-0.5 text-[15px] font-semibold tracking-tight tabular-nums">
                {health.mounted_since_ms ? <Timer since={health.mounted_since_ms} /> : "Off"}
              </dd>
            </div>
            <Figure label="Files" value={count(health.files)} />
            <Figure label="Stored" value={bytes(health.bytes)} />
            <Figure label="Response time" value={health.latency_ms === null ? "–" : `${health.latency_ms} ms`} />
          </dl>

          {slow && (
            <div className="px-5 pb-5">
              <Alert tone="info">Windows is still checking the program that connects the drive. On a busy PC this can take a few minutes.</Alert>
            </div>
          )}

          {(health.problem || !toolsReady) && !slow && (
            <div className="px-5 pb-5">
              {!toolsReady && !mounted ? (
                <Alert tone="info" title="One more step" action={{ label: "Install", onClick: onInstall }}>
                  Two free programs, WinFsp and rclone, connect the drive letter with Windows.
                </Alert>
              ) : (
                health.problem && (
                  <Alert tone="warning" action={health.locked ? { label: "Unlock", onClick: () => setUnlocking(true) } : undefined}>
                    {health.problem}
                  </Alert>
                )
              )}
            </div>
          )}

          <div className="flex flex-wrap items-center gap-2.5 border-t bg-muted/30 px-5 py-3.5">
            <Button
              ref={power}
              icon={mounted ? <Unplug /> : <Power />}
              loading={mounting || busy === "power"}
              disabled={working && busy !== "power" && !mounting}
              variant={mounted ? "secondary" : "primary"}
              onClick={() => void toggle()}
              className="min-w-[120px]"
            >
              {mounted ? "Disconnect" : "Connect"}
            </Button>
            {slow ? (
              <Button variant="secondary" onClick={() => void run("cancel", () => api.unmount(drive.id))}>
                Cancel
              </Button>
            ) : (
              <Button
                variant="secondary"
                icon={<FolderOpen />}
                disabled={!mounted}
                onClick={() => void run("explorer", () => api.openInExplorer(drive.id))}
              >
                Open in Explorer
              </Button>
            )}
            <div className={cn("ml-auto flex items-center gap-4 text-[12.5px] text-muted-foreground tabular-nums", !mounted && "max-[520px]:hidden")}>
              <span className="flex items-center gap-1.5" title="Upload">
                <ArrowUpToLine className="size-3.5 text-upload" />
                {speed(health.upload_bps)}
              </span>
              <span className="flex items-center gap-1.5" title="Download">
                <ArrowDownToLine className="size-3.5 text-download" />
                {speed(health.download_bps)}
              </span>
            </div>
          </div>
        </section>
      </Wave>
      <UnlockDialog id={drive.id} open={unlocking} onClose={() => setUnlocking(false)} />
    </Beam>
  );
}
