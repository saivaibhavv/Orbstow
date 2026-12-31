import { ChevronDown, HeartPulse, Plus, Power, Shield } from "lucide-react";
import { useMemo, useState } from "react";
import { api } from "../lib/bridge";
import type { DriveHealthSnapshot, DriveProfile, TelegramAccount } from "../lib/types";
import { cn, formatBytes, formatSpeed } from "../lib/utils";
import { DriveLetterPicker } from "./drive-letter-picker";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Dialog, Input } from "./ui/controls";
import { WaveButton, type WavePalette } from "./ui/wave-button";

const COLOR_TO_PALETTE: Record<DriveProfile["color"], WavePalette> = {
  emerald: "green",
  sky: "ocean",
  amber: "sunset",
  violet: "colorful",
  rose: "sunset",
};

const COLOR_DOT: Record<DriveProfile["color"], string> = {
  emerald: "bg-emerald-500",
  sky: "bg-sky-500",
  amber: "bg-amber-500",
  violet: "bg-violet-500",
  rose: "bg-rose-500",
};

/** Deterministic 3×3 pixel mark derived from drive id (exact affectUI AgentHealthCard motif). */
function DrivePixelMark({ id, color }: { id: string; color: DriveProfile["color"] }) {
  let hash = 0;
  for (let i = 0; i < id.length; i++) hash = (hash * 31 + id.charCodeAt(i)) >>> 0;
  const cells = Array.from({ length: 9 }, (_, i) => {
    const col = i % 3;
    const mirror = col === 2 ? 0 : col;
    const bit = ((hash >> (Math.floor(i / 3) * 2 + mirror)) & 1) === 1;
    return i === 4 ? true : bit;
  });
  return (
    <span aria-hidden="true" className="grid size-5 flex-none grid-cols-3 gap-[2px] rounded-[5px] border border-border bg-field p-[3px]">
      {cells.map((on, i) => (
        <span
          key={i}
          className={cn("rounded-[1px]", on ? COLOR_DOT[color] : "bg-foreground/10")}
        />
      ))}
    </span>
  );
}

interface SlotInfo {
  label: string;
  state: "ok" | "warn" | "fail";
  note?: string;
}

function buildSlots(drive: DriveHealthSnapshot, count = 40): SlotInfo[] {
  const now = Date.now();
  return Array.from({ length: count }, (_, i) => {
    const ts = new Date(now - (count - 1 - i) * 60_000);
    const label = ts.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    if (drive.conflicts > 0 && i >= count - 4 && i < count - 1) {
      return { label, state: "fail", note: "File conflict waiting" };
    }
    if (drive.status === "syncing" && i === count - 2) {
      return { label, state: "warn", note: "High chunk throughput" };
    }
    if (drive.latency_ms > 38 && i % 11 === 4) {
      return { label, state: "warn", note: `Latency spike ${drive.latency_ms + 14}ms` };
    }
    return { label, state: "ok" };
  });
}

function HealthBarStrip({
  slots,
  hoverIdx,
  onHover,
}: {
  slots: SlotInfo[];
  hoverIdx: number | null;
  onHover: (idx: number | null) => void;
}) {
  return (
    <div
      className="flex h-5 w-full items-stretch gap-[2px]"
      onMouseLeave={() => onHover(null)}
    >
      {slots.map((s, i) => {
        const isHovered = hoverIdx === i;
        return (
          <button
            key={i}
            type="button"
            tabIndex={-1}
            aria-label={`${s.label}: ${s.note ?? s.state}`}
            onMouseEnter={() => onHover(i)}
            className={cn(
              "flex-1 cursor-crosshair rounded-[2px] transition-[opacity,transform] duration-(--kn-dur-fast)",
              s.state === "fail"
                ? "bg-red-500"
                : s.state === "warn"
                  ? "bg-amber-500"
                  : "bg-foreground/18 dark:bg-foreground/22",
              isHovered ? "scale-y-115 opacity-100" : hoverIdx !== null ? "opacity-45" : "opacity-100"
            )}
          />
        );
      })}
    </div>
  );
}

/**
 * Multi-drive health card faithfully modeled on affectUI's `AgentHealthCard`.
 * Shows aggregate fleet status + 40-bar strip collapsed; splits into individual
 * drives with 3×3 pixel marks, DC latency, uptime %, mount toggles, and hover-scrubbed timelines.
 */
export function DriveHealthCard({
  drives,
  accounts,
  systemUsedLetters,
  onChanged,
  onNotify,
  createOpen,
  setCreateOpen,
}: {
  drives: DriveHealthSnapshot[];
  accounts: TelegramAccount[];
  systemUsedLetters: string[];
  onChanged: () => void;
  onNotify: (msg: string) => void;
  createOpen: boolean;
  setCreateOpen: (open: boolean) => void;
}) {
  const [open, setOpen] = useState(true);
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const [newLabel, setNewLabel] = useState("");
  const assignedLetters = drives.map((d) => d.drive.letter.toUpperCase());
  const firstFree = "EFGHIJKLMNOPQRSTUVWXYZ"
    .split("")
    .find((l) => !systemUsedLetters.includes(l) && !assignedLetters.includes(l)) ?? "W";
  const [newLetter, setNewLetter] = useState(firstFree);
  const [newColor, setNewColor] = useState<DriveProfile["color"]>("violet");
  const [newAccountId, setNewAccountId] = useState<string | null>(accounts[0]?.id ?? null);
  const [creating, setCreating] = useState(false);

  const perDriveSlots = useMemo(() => drives.map((d) => buildSlots(d, 40)), [drives]);

  // Aggregate fleet strip
  const aggregateSlots: SlotInfo[] = useMemo(() => {
    const len = 40;
    return Array.from({ length: len }, (_, i) => {
      const states = perDriveSlots.map((arr) => arr[i]?.state ?? "ok");
      const label = perDriveSlots[0]?.[i]?.label ?? "";
      if (states.includes("fail")) return { label, state: "fail", note: "Conflict detected" };
      if (states.includes("warn")) return { label, state: "warn", note: "Active load / latency spike" };
      return { label, state: "ok" };
    });
  }, [perDriveSlots]);

  const conflictDrives = drives.filter((d) => d.conflicts > 0);
  const mountedCount = drives.filter((d) => d.mounted).length;
  const totalChunks = drives.reduce((s, d) => s + d.parts, 0);
  const avgSuccess =
    drives.length > 0
      ? drives.reduce((s, d) => s + d.uptime_pct, 0) / drives.length
      : 100;

  const headline =
    drives.length === 0
      ? "No drives created yet"
      : conflictDrives.length > 0
        ? `${conflictDrives[0].drive.label} needs attention`
        : `All ${drives.length} drive${drives.length === 1 ? "" : "s"} healthy`;

  const hoveredNote =
    hoverIdx !== null
      ? aggregateSlots[hoverIdx]?.note
        ? `${aggregateSlots[hoverIdx].label} · ${aggregateSlots[hoverIdx].note}`
        : `${aggregateSlots[hoverIdx]?.label ?? ""} · Healthy`
      : null;

  const handleCreate = async () => {
    if (!newLabel.trim()) return;
    setCreating(true);
    try {
      await api.createDrive(newLabel.trim(), newLetter, newColor, newAccountId);
      const acctName = newAccountId
        ? accounts.find((a) => a.id === newAccountId)?.label ?? "account"
        : "Pooled accounts";
      onNotify(`Created "${newLabel.trim()}" (${newLetter}:\\) on ${acctName}`);
      setNewLabel("");
      setCreateOpen(false);
      onChanged();
    } catch (e) {
      onNotify(String(e));
    } finally {
      setCreating(false);
    }
  };

  return (
    <section
      aria-label="Multi-drive health"
      className="rounded-[16px] border border-border bg-card shadow-[0_1px_2px_rgb(0_0_0/0.04)]"
    >
      {/* Collapsed 2-line affectUI AgentHealthCard header */}
      <div className="flex flex-col gap-3.5 px-6 py-5">
        <div className="flex items-start justify-between gap-3">
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
            className="flex min-w-0 flex-1 cursor-pointer items-center gap-3 text-left outline-none"
          >
            <div
              className={cn(
                "flex size-9 flex-none items-center justify-center rounded-[10px] border",
                conflictDrives.length > 0
                  ? "border-amber-500/30 bg-amber-500/12 text-amber-600 dark:text-amber-400"
                  : "border-emerald-500/25 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
              )}
            >
              <HeartPulse className="size-4.5" />
            </div>
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="truncate text-[14.5px] font-semibold tracking-tight text-foreground">
                  {headline}
                </span>
                <span className="font-mono text-[12px] font-semibold tabular-nums text-foreground">
                  {avgSuccess.toFixed(1)}%
                </span>
              </div>
              <div className="mt-0.5 text-[12px] text-muted-foreground tabular-nums">
                {mountedCount}/{drives.length} mounted · {totalChunks} chunks across same Telegram account
              </div>
            </div>
          </button>

          <div className="flex shrink-0 items-center gap-1.5">
            <WaveButton
              palette="colorful"
              variant="secondary"
              size="sm"
              icon={<Plus className="size-3.5" />}
              onClick={() => setCreateOpen(true)}
            >
              New drive
            </WaveButton>
            <Button
              variant="ghost"
              size="sm"
              aria-label={open ? "Collapse drive health" : "Expand drive health"}
              onClick={() => setOpen((v) => !v)}
              icon={
                <ChevronDown
                  className={cn(
                    "size-4 transition-transform duration-(--kn-dur) ease-(--kn-ease-out)",
                    open && "rotate-180"
                  )}
                />
              }
            />
          </div>
        </div>

        {/* Aggregate 40-bar strip */}
        {!open && (
          <div className="space-y-1.5 pt-0.5">
            <HealthBarStrip slots={aggregateSlots} hoverIdx={hoverIdx} onHover={setHoverIdx} />
            <div className="flex justify-between font-mono text-[10.5px] text-muted-foreground">
              <span>{hoveredNote ?? "40 min ago"}</span>
              <span>Now</span>
            </div>
          </div>
        )}
      </div>

      {/* Expanded per-drive rows */}
      <div
        className={cn(
          "grid motion-reduce:transition-none",
          open
            ? "grid-rows-[1fr] opacity-100 [transition:grid-template-rows_var(--kn-dur-glide)_var(--kn-ease-glide),opacity_var(--kn-dur)_var(--kn-ease-out)]"
            : "grid-rows-[0fr] opacity-0 transition-[grid-template-rows,opacity] duration-(--kn-dur-fast) ease-(--kn-ease-out)"
        )}
      >
        <div className="min-h-0 overflow-hidden">
          <div className="divide-y divide-border border-t border-border">
            {drives.map((d, idx) => (
              <div key={d.drive.id} className="space-y-3 px-6 py-4 transition-colors hover:bg-field/40">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <DrivePixelMark id={d.drive.id} color={d.drive.color} />
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="truncate text-[13.5px] font-medium text-foreground">
                          {d.drive.label}
                        </span>
                        <span className="rounded-[5px] border border-border bg-field px-1.5 py-px font-mono text-[11px] font-medium text-foreground">
                          {d.drive.letter}:\
                        </span>
                        <Badge
                          tone={
                            d.conflicts > 0
                              ? "danger"
                              : d.status === "syncing"
                                ? "info"
                                : d.mounted
                                  ? "success"
                                  : "neutral"
                          }
                          dot
                          pulse={d.status === "syncing"}
                        >
                          {d.conflicts > 0
                            ? `${d.conflicts} conflict`
                            : d.status === "syncing"
                              ? "Syncing"
                              : d.mounted
                                ? "Healthy"
                                : "Idle"}
                        </Badge>
                        {d.drive.encryption_enabled && (
                          <Badge tone="neutral" icon={<Shield />} shape="rounded">
                            E2EE
                          </Badge>
                        )}
                        <Badge tone="neutral" shape="rounded">
                          {d.drive.account_id
                            ? accounts.find((a) => a.id === d.drive.account_id)?.label ?? "Linked"
                            : "Pooled"}
                        </Badge>
                      </div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-x-2.5 text-[11.5px] text-muted-foreground tabular-nums">
                        <span>{formatBytes(d.bytes)}</span>
                        <span>· {d.channels} channels</span>
                        <span>· {d.latency_ms} ms</span>
                        {d.upload_bps > 0 && (
                          <span className="font-mono text-sky-600 dark:text-sky-400">
                            ↑ {formatSpeed(d.upload_bps)}
                          </span>
                        )}
                      </div>
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-2.5">
                    <span className="font-mono text-[12px] font-medium tabular-nums text-foreground">
                      {d.uptime_pct.toFixed(1)}%
                    </span>
                    <WaveButton
                      palette={COLOR_TO_PALETTE[d.drive.color]}
                      variant={d.mounted ? "secondary" : "primary"}
                      size="xs"
                      icon={<Power className="size-3" />}
                      onClick={async () => {
                        const nowMounted = await api.toggleDriveMount(d.drive.id);
                        onNotify(
                          nowMounted
                            ? `Mounted ${d.drive.label} (${d.drive.letter}:\\)`
                            : `Unmounted ${d.drive.label} (${d.drive.letter}:\\)`
                        );
                        onChanged();
                      }}
                    >
                      {d.mounted ? "Unmount" : "Mount"}
                    </WaveButton>
                  </div>
                </div>

                <HealthBarStrip
                  slots={perDriveSlots[idx]}
                  hoverIdx={hoverIdx}
                  onHover={setHoverIdx}
                />
              </div>
            ))}
          </div>
          <div className="flex items-center justify-between border-t border-border/70 px-6 py-2.5 font-mono text-[11px] text-muted-foreground">
            <span>{hoveredNote ?? "40 min ago"}</span>
            <span>Now</span>
          </div>
        </div>
      </div>

      {/* Create Drive Modal */}
      <Dialog
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        title="Create new drive"
        description="Mount an isolated virtual drive letter on your same Telegram account with its own folders, encryption, and chunk settings."
      >
        <div className="space-y-4">
          <div className="space-y-1.5">
            <label htmlFor="new-drive-name" className="text-[12.5px] font-medium text-foreground">
              Drive label
            </label>
            <Input
              id="new-drive-name"
              value={newLabel}
              onChange={(e) => setNewLabel(e.target.value)}
              placeholder="e.g. Archive, Family Photos, Client Work"
              autoFocus
            />
          </div>

          <DriveLetterPicker
            label="Drive letter"
            value={newLetter}
            onChange={setNewLetter}
            systemUsed={systemUsedLetters}
            assignedLetters={assignedLetters}
          />

          <div className="space-y-1.5">
            <div className="text-[12.5px] font-medium text-foreground">Telegram account</div>
            <div className="flex flex-wrap gap-1.5">
              {accounts.map((acc) => {
                const active = newAccountId === acc.id;
                return (
                  <button
                    key={acc.id}
                    type="button"
                    onClick={() => setNewAccountId(acc.id)}
                    className={cn(
                      "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[9px] border px-3 text-[12px] font-medium transition-colors",
                      active
                        ? "border-primary bg-primary text-primary-foreground"
                        : "border-border bg-field text-muted-foreground hover:text-foreground"
                    )}
                  >
                    <span className={cn("size-2 rounded-full", COLOR_DOT[acc.color])} />
                    <span>{acc.label}</span>
                  </button>
                );
              })}
              <button
                type="button"
                onClick={() => setNewAccountId(null)}
                className={cn(
                  "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[9px] border px-3 text-[12px] font-medium transition-colors",
                  newAccountId === null
                    ? "border-primary bg-primary text-primary-foreground"
                    : "border-border bg-field text-muted-foreground hover:text-foreground"
                )}
              >
                Pooled (all)
              </button>
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="text-[12.5px] font-medium text-foreground">Accent & wave reward color</div>
            <div className="flex gap-2">
              {(["emerald", "sky", "amber", "violet", "rose"] as const).map((c) => (
                <button
                  key={c}
                  type="button"
                  aria-label={c}
                  onClick={() => setNewColor(c)}
                  className={cn(
                    "flex size-8 cursor-pointer items-center justify-center rounded-full border transition-transform",
                    newColor === c ? "scale-110 border-foreground" : "border-border opacity-75 hover:opacity-100"
                  )}
                >
                  <span className={cn("size-4 rounded-full", COLOR_DOT[c])} />
                </button>
              ))}
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <Button variant="secondary" size="md" onClick={() => setCreateOpen(false)}>
              Cancel
            </Button>
            <WaveButton
              palette={COLOR_TO_PALETTE[newColor]}
              variant="primary"
              size="md"
              loading={creating}
              disabled={!newLabel.trim()}
              onClick={() => void handleCreate()}
            >
              Create drive
            </WaveButton>
          </div>
        </div>
      </Dialog>
    </section>
  );
}
