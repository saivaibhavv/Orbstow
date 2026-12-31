import { BorderBeam, type BorderBeamColorVariant } from "border-beam";
import { ArrowDownToLine, ArrowUpFromLine, FolderOpen, HardDrive, Layers, Link2, Lock, Power } from "lucide-react";
import { useRef, useState } from "react";
import { useEffectsMode } from "../lib/effects";
import type { EngineSnapshot } from "../lib/types";
import { cn, formatBytes, formatSpeed, formatUptime } from "../lib/utils";
import { Badge, type BadgeTone } from "./ui/badge";
import { Button } from "./ui/button";
import { SafeDistortionWave, type DistortionWaveHandleLike } from "./ui/lazy-distortion-wave";

function deriveDriveMood(snapshot: EngineSnapshot): {
  label: string;
  tone: BadgeTone;
  glowClass: string;
  beamColor: BorderBeamColorVariant;
  waveColor: string;
  active: boolean;
  streaming: boolean;
} {
  if (snapshot.auth.status === "error") {
    return {
      label: "Error",
      tone: "danger",
      glowClass: "bg-red-500/16",
      beamColor: "sunset",
      waveColor: "rgba(239, 68, 68, 0.35)",
      active: false,
      streaming: false,
    };
  }
  if (snapshot.auth.status === "connecting" || snapshot.auth.status === "qrpending") {
    return {
      label: "Connecting",
      tone: "warning",
      glowClass: "bg-amber-500/16",
      beamColor: "gold",
      waveColor: "rgba(245, 158, 11, 0.35)",
      active: true,
      streaming: true,
    };
  }
  if (snapshot.auth.status === "signedout") {
    return {
      label: "Signed out",
      tone: "neutral",
      glowClass: "bg-foreground/5",
      beamColor: "mono",
      waveColor: "rgba(161, 161, 161, 0.25)",
      active: false,
      streaming: false,
    };
  }
  const hasConflict = snapshot.merge_queue.some((q) => q.status === "conflict");
  const primaryMounted = snapshot.drives[0]?.mounted ?? snapshot.mounter.mounted;
  if (hasConflict) {
    return {
      label: "Conflict",
      tone: "danger",
      glowClass: "bg-red-500/14",
      beamColor: "sunset",
      waveColor: "rgba(239, 68, 68, 0.32)",
      active: true,
      streaming: true,
    };
  }
  if (!primaryMounted) {
    return {
      label: "Idle",
      tone: "neutral",
      glowClass: "bg-foreground/4",
      beamColor: "mono",
      waveColor: "rgba(16, 185, 129, 0.36)",
      active: false,
      streaming: false,
    };
  }
  if (snapshot.telemetry.active.length > 0) {
    return {
      label: "Syncing",
      tone: "info",
      glowClass: "bg-sky-500/18",
      beamColor: "ice",
      waveColor: "rgba(14, 165, 233, 0.38)",
      active: true,
      streaming: true,
    };
  }
  return {
    label: "Mounted",
    tone: "success",
    glowClass: "bg-emerald-500/16",
    beamColor: "forest",
    waveColor: "rgba(16, 185, 129, 0.38)",
    active: true,
    streaming: false,
  };
}

/**
 * Hero Drive Capsule with pure CSS `border-beam` rim glow and a crisp zero-WebGL radial wave
 * reward that sweeps *behind* the card text whenever Mount/Unmount is clicked.
 */
export function HeroDriveCapsule({
  snapshot,
  isDark,
  busy,
  onToggleMount,
  onOpenExplorer,
  onConnect,
}: {
  snapshot: EngineSnapshot;
  isDark: boolean;
  busy: boolean;
  onToggleMount: () => void;
  onOpenExplorer: () => void;
  onConnect: () => void;
}) {
  const { mode: effectsMode } = useEffectsMode();
  const [wavePulse, setWavePulse] = useState(0);
  const [waveColor, setWaveColor] = useState("rgba(16, 185, 129, 0.38)");
  const waveRef = useRef<DistortionWaveHandleLike | null>(null);
  const mountBtnRef = useRef<HTMLButtonElement | null>(null);

  const mood = deriveDriveMood(snapshot);
  const primaryDrive = snapshot.drives[0];
  const primaryMounted = primaryDrive ? primaryDrive.mounted : snapshot.mounter.mounted;
  const letter = primaryDrive?.drive.letter ?? snapshot.mounter.letter ?? snapshot.config.drive_letter;
  const activeTx = snapshot.telemetry.active[0];
  const signedIn = snapshot.auth.status === "signedin";
  const mountedDrives = snapshot.drives.filter((d) => d.mounted).length;
  const totalBytes = snapshot.drives.reduce((s, d) => s + d.bytes, 0);
  const totalChunks = snapshot.drives.reduce((s, d) => s + d.parts, 0);

  const fireWave = (color: string) => {
    if (effectsMode === "none") return;
    if (effectsMode === "full") {
      waveRef.current?.play({ source: mountBtnRef.current });
      return;
    }
    setWaveColor(color);
    setWavePulse((n) => n + 1);
  };

  const cardBody = (
      <section
        aria-label="Primary drive status"
        className="relative overflow-hidden rounded-[16px] border border-border bg-card p-6 shadow-[0_1px_2px_rgb(0_0_0/0.05)]"
      >
        {/* Content-reactive ambient glow */}
        {effectsMode !== "none" && (
          <div
            aria-hidden="true"
            className={cn(
              "kn-hero-glow pointer-events-none absolute -top-28 -left-20 h-64 w-84 rounded-full blur-3xl",
              mood.glowClass,
              mood.active ? "opacity-80" : "opacity-25"
            )}
          />
        )}

        {/* Crisp GPU-composited wave reward in Minimal mode (behind text, never warps labels) */}
        {effectsMode === "minimal" && wavePulse > 0 && (
          <div
            key={wavePulse}
            aria-hidden="true"
            className="td-hero-wave"
            style={{ ["--td-wave-color" as string]: waveColor }}
          />
        )}

        <div className="relative z-10 flex flex-col gap-5 sm:flex-row sm:items-center sm:justify-between">
          {/* Left: Drive emblem + title + meaningful storage telemetry */}
          <div className={cn("flex min-w-0 items-center gap-4", effectsMode === "full" && "sm:pr-56")}>
            <div
              className={cn(
                "relative flex size-12 flex-none items-center justify-center rounded-[13px] border border-border bg-field shadow-xs",
                primaryMounted && "border-foreground/15"
              )}
            >
              <HardDrive className="size-5 text-foreground" />
              <span className="absolute -right-1.5 -bottom-1.5 rounded-[5px] border border-border bg-card px-1.5 py-px font-mono text-[10px] font-semibold text-foreground shadow-xs">
                {letter}:
              </span>
            </div>

            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <h1 className="truncate text-[18px] font-semibold tracking-tight text-foreground">
                  {snapshot.config.drive_label}
                </h1>
                <Badge tone={mood.tone} dot pulse={effectsMode !== "none" && mood.streaming}>
                  {mood.label}
                </Badge>
                {snapshot.config.encryption_enabled && (
                  <Badge tone="neutral" icon={<Lock />} shape="rounded">
                    AES-256
                  </Badge>
                )}
              </div>

              <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[12.5px] text-muted-foreground tabular-nums">
                <span className="font-mono">
                  {primaryMounted ? formatUptime(snapshot.uptime_seconds) : "00:00:00"}
                </span>
                <span className="text-border">•</span>
                <span>
                  {mountedDrives}/{snapshot.drives.length} drives mounted
                </span>
                <span className="hidden sm:inline text-border">•</span>
                <span className="inline-flex items-center gap-1">
                  <Layers className="size-3" />
                  {totalChunks} chunks
                </span>
              </div>
            </div>
          </div>

          {/* Right: Crisp aligned action buttons (rendered in overlay in Full WebGL2 mode) */}
          {effectsMode === "full" ? (
            <div className="h-9 sm:hidden" aria-hidden="true" />
          ) : (
            <div className="flex flex-wrap items-center gap-2.5 sm:flex-none">
              {signedIn ? (
                <>
                  <Button
                    ref={mountBtnRef}
                    variant={primaryMounted ? "secondary" : "primary"}
                    size="lg"
                    loading={busy}
                    icon={<Power className="size-4" />}
                    className="flex-1 sm:flex-none"
                    onClick={() => {
                      fireWave(primaryMounted ? "rgba(14, 165, 233, 0.36)" : "rgba(16, 185, 129, 0.42)");
                      onToggleMount();
                    }}
                  >
                    {primaryMounted ? "Unmount" : "Mount drive"}
                  </Button>
                  <Button
                    variant="secondary"
                    size="lg"
                    icon={<FolderOpen className="size-4" />}
                    disabled={!primaryMounted}
                    className="flex-1 sm:flex-none"
                    onClick={onOpenExplorer}
                  >
                    Explorer
                  </Button>
                </>
              ) : (
                <Button
                  ref={mountBtnRef}
                  variant="primary"
                  size="lg"
                  icon={<Link2 className="size-4" />}
                  className="w-full sm:w-auto"
                  onClick={() => {
                    fireWave("rgba(139, 92, 246, 0.4)");
                    onConnect();
                  }}
                >
                  Connect Telegram
                </Button>
              )}
            </div>
          )}
        </div>

        {/* Bottom telemetry strip */}
        <div className="relative z-10 mt-5 flex flex-col gap-2.5 border-t border-border/80 pt-4 text-[12px] sm:flex-row sm:items-center sm:justify-between">
          <div className="flex min-w-0 items-center gap-2 text-muted-foreground">
            {primaryMounted && activeTx ? (
              <>
                {activeTx.kind === "upload" ? (
                  <ArrowUpFromLine className="size-3.5 flex-none text-sky-500" />
                ) : (
                  <ArrowDownToLine className="size-3.5 flex-none text-emerald-500" />
                )}
                <span className="truncate font-medium text-foreground">{activeTx.name}</span>
                <span className="shrink-0 font-mono text-[11px] tabular-nums">
                  part {activeTx.current_part}/{activeTx.total_parts} ·{" "}
                  {Math.round((activeTx.done_bytes / Math.max(1, activeTx.total_bytes)) * 100)}%
                </span>
              </>
            ) : (
              <span>
                {formatBytes(totalBytes)} across {snapshot.drives.length} drives on{" "}
                {snapshot.auth.user_name ?? "your Telegram account"}
              </span>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-3.5 font-mono text-[11.5px] tabular-nums text-muted-foreground whitespace-nowrap">
            <span className="inline-flex items-center gap-1.5">
              <ArrowUpFromLine className="size-3 text-sky-500" />
              {formatSpeed(snapshot.telemetry.upload_bps)}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <ArrowDownToLine className="size-3 text-emerald-500" />
              {formatSpeed(snapshot.telemetry.download_bps)}
            </span>
            <span>{snapshot.telemetry.latency_ms} ms</span>
          </div>
        </div>
      </section>
  );

  const overlayButtons = (
    <div className="pointer-events-none flex h-full w-full items-start justify-end p-6 sm:items-center">
      <div className="pointer-events-auto flex flex-wrap items-center gap-2.5">
        {signedIn ? (
          <>
            <Button
              ref={mountBtnRef}
              variant={primaryMounted ? "secondary" : "primary"}
              size="lg"
              loading={busy}
              icon={<Power className="size-4" />}
              onClick={() => {
                fireWave(primaryMounted ? "rgba(14, 165, 233, 0.36)" : "rgba(16, 185, 129, 0.42)");
                onToggleMount();
              }}
            >
              {primaryMounted ? "Unmount" : "Mount drive"}
            </Button>
            <Button
              variant="secondary"
              size="lg"
              icon={<FolderOpen className="size-4" />}
              disabled={!primaryMounted}
              onClick={onOpenExplorer}
            >
              Explorer
            </Button>
          </>
        ) : (
          <Button
            ref={mountBtnRef}
            variant="primary"
            size="lg"
            icon={<Link2 className="size-4" />}
            onClick={() => {
              fireWave("rgba(139, 92, 246, 0.4)");
              onConnect();
            }}
          >
            Connect Telegram
          </Button>
        )}
      </div>
    </div>
  );

  const wrapped = (
    <SafeDistortionWave
      enabled={effectsMode === "full"}
      palette={primaryMounted ? "ocean" : "green"}
      waveRef={waveRef}
      sourceRef={mountBtnRef}
      overlay={overlayButtons}
    >
      {cardBody}
    </SafeDistortionWave>
  );

  if (effectsMode === "none") {
    return wrapped;
  }

  return (
    <BorderBeam
      size="line"
      colorVariant={mood.beamColor}
      theme={isDark ? "dark" : "light"}
      active={mood.streaming}
      borderRadius={16}
      className="w-full rounded-[16px]"
    >
      {wrapped}
    </BorderBeam>
  );
}
