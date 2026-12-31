import { AlertTriangle, Check, GitMerge, Loader2, RefreshCw } from "lucide-react";
import { useState } from "react";
import { api } from "../lib/bridge";
import type { MergeQueueItem } from "../lib/types";
import { formatBytes, formatSpeed } from "../lib/utils";
import { Badge } from "./ui/badge";
import { WaveButton } from "./ui/wave-button";

/**
 * Upload & conflict queue faithfully modeled on affectUI's `MergeQueue`.
 * Displays files across multiple drives as curved branches merging chunks into each drive's
 * Telegram index (`main`), with glowing chunk progress nodes and interactive conflict resolution.
 */
export function UploadMergeQueue({
  items,
  onChanged,
  onNotify,
}: {
  items: MergeQueueItem[];
  onChanged: () => void;
  onNotify: (msg: string) => void;
}) {
  const [expandedConflict, setExpandedConflict] = useState<string | null>(null);

  const uploadingCount = items.filter((i) => i.status === "uploading" || i.status === "verifying").length;
  const conflictCount = items.filter((i) => i.status === "conflict").length;
  const queuedCount = items.filter((i) => i.status === "queued").length;
  const activeItem = items.find((i) => i.status === "conflict") ?? items.find((i) => i.status === "uploading");

  const handleResolve = async (item: MergeQueueItem, resolution: "keep-both" | "replace" | "retry") => {
    await api.resolveQueueItem(item.id, resolution);
    setExpandedConflict(null);
    onNotify(
      resolution === "retry"
        ? `Retrying upload for ${item.file_name}`
        : resolution === "keep-both"
          ? `Kept both versions of ${item.file_name}`
          : `Replaced remote version with ${item.file_name}`
    );
    onChanged();
  };

  return (
    <section
      aria-label="Upload and conflict merge queue"
      className="rounded-[16px] border border-border bg-card shadow-[0_1px_2px_rgb(0_0_0/0.04)]"
    >
      {/* Header matching affectUI MergeQueue anatomy */}
      <div className="flex flex-col gap-3 border-b border-border px-6 py-4.5 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex min-w-0 flex-wrap items-center gap-2.5">
          <div className="flex size-8 items-center justify-center rounded-[9px] border border-border bg-field text-foreground">
            <GitMerge className="size-4" />
          </div>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[15px] font-semibold tracking-tight text-foreground">
                Upload queue
              </h2>
              {activeItem && (
                <span className="inline-flex items-center gap-1 rounded-md bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                  <span className="max-w-[140px] truncate text-foreground">{activeItem.file_name}</span>
                  <span>→</span>
                  <span>{activeItem.drive_letter}:\</span>
                </span>
              )}
            </div>
            <p className="text-[12px] text-muted-foreground">
              Multi-part chunks stream sequentially and commit to each drive index
            </p>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {conflictCount > 0 ? (
            <Badge tone="danger" icon={<AlertTriangle />}>
              {conflictCount} conflict{conflictCount === 1 ? "" : "s"}
            </Badge>
          ) : uploadingCount > 0 ? (
            <Badge tone="info" icon={<Loader2 className="animate-spin" />}>
              Merging {uploadingCount} of {items.length}
            </Badge>
          ) : (
            <Badge tone="success" icon={<Check />}>
              {queuedCount > 0 ? `${queuedCount} queued` : "All synced"}
            </Badge>
          )}
        </div>
      </div>

      {/* Curved Branch Graph + File Rows */}
      <div className="divide-y divide-border">
        {items.map((item) => {
          const progress = item.total_bytes > 0 ? Math.min(1, item.done_bytes / item.total_bytes) : 0;
          const dotCount = Math.max(1, Math.min(5, item.total_parts));
          const isMerged = item.status === "merged";
          const isUploading = item.status === "uploading";
          const isConflict = item.status === "conflict";

          const strokeColor = isMerged
            ? "#10b981"
            : isConflict
              ? "#ef4444"
              : isUploading
                ? "#0ea5e9"
                : "currentColor";

          return (
            <div key={item.id} className="px-6 py-3.5 transition-colors hover:bg-field/40">
              <div className="flex items-center gap-3">
                {/* Branch curve SVG (up to 5 chunk dots curving into main) */}
                <svg
                  viewBox="0 0 88 28"
                  className="hidden h-7 w-[88px] flex-none sm:block"
                  aria-hidden="true"
                >
                  {/* Main trunk line */}
                  <line
                    x1="4"
                    x2="84"
                    y1="22"
                    y2="22"
                    stroke="currentColor"
                    strokeOpacity={isMerged ? 0.55 : 0.16}
                    strokeWidth="1.5"
                    className={isMerged ? "text-emerald-500" : ""}
                  />
                  {/* Curved file branch path */}
                  <path
                    d="M 8 22 C 18 22, 18 8, 28 8 L 60 8 C 70 8, 70 22, 80 22"
                    fill="none"
                    stroke={strokeColor}
                    strokeOpacity={item.status === "queued" ? 0.25 : 0.85}
                    strokeWidth="2"
                    strokeLinecap="round"
                  />
                  {/* Chunk commit dots */}
                  {Array.from({ length: dotCount }, (_, i) => {
                    const cx = dotCount === 1 ? 44 : 30 + (i / (dotCount - 1)) * 28;
                    const done = isMerged || i < item.current_part;
                    const active = isUploading && i === Math.max(0, item.current_part - 1);
                    return (
                      <g key={i}>
                        <circle
                          cx={cx}
                          cy={8}
                          r={active ? 4 : 3}
                          fill={done ? strokeColor : "var(--card)"}
                          stroke={strokeColor}
                          strokeOpacity={done || isConflict ? 1 : 0.35}
                          strokeWidth="1.5"
                        />
                        {active && (
                          <circle cx={cx} cy={8} r="6.5" fill="#0ea5e9" opacity="0.24" />
                        )}
                      </g>
                    );
                  })}
                  {/* Join / conflict node on main */}
                  <circle
                    cx="80"
                    cy="22"
                    r="3.2"
                    fill={isMerged ? "#10b981" : isConflict ? "#ef4444" : "var(--card)"}
                    stroke={isMerged ? "#10b981" : isConflict ? "#ef4444" : "currentColor"}
                    strokeOpacity={isMerged || isConflict ? 1 : 0.3}
                    strokeWidth="1.5"
                  />
                </svg>

                {/* File & chunk metadata */}
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="truncate text-[13.5px] font-medium text-foreground">
                      {item.file_name}
                    </span>
                    <span className="rounded-[5px] border border-border bg-field px-1.5 py-px font-mono text-[10.5px] text-muted-foreground">
                      {item.drive_letter}:\ · #{item.channel}
                    </span>
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-x-2.5 text-[11.5px] text-muted-foreground tabular-nums">
                    <span>
                      {item.current_part}/{item.total_parts} part{item.total_parts === 1 ? "" : "s"}
                    </span>
                    <span className="font-mono text-emerald-600 dark:text-emerald-400">
                      +{formatBytes(item.total_bytes)}
                    </span>
                    {isUploading && item.speed_bps > 0 && (
                      <span className="font-mono text-sky-600 dark:text-sky-400">
                        {formatSpeed(item.speed_bps)} · {Math.round(progress * 100)}%
                      </span>
                    )}
                    {isConflict && item.conflict_reason && (
                      <span className="text-red-600 dark:text-red-400">{item.conflict_reason}</span>
                    )}
                  </div>
                </div>

                {/* Right status / interactive Resolve action */}
                <div className="shrink-0">
                  {isConflict ? (
                    <WaveButton
                      palette="sunset"
                      variant="destructive"
                      size="sm"
                      onClick={() =>
                        setExpandedConflict((prev) => (prev === item.id ? null : item.id))
                      }
                    >
                      Resolve
                    </WaveButton>
                  ) : isMerged ? (
                    <Badge tone="success" shape="rounded" className="font-mono">
                      #{item.id.slice(-3)}f2a
                    </Badge>
                  ) : isUploading ? (
                    <Badge tone="info" dot pulse>
                      Uploading
                    </Badge>
                  ) : (
                    <Badge tone="neutral">Queued</Badge>
                  )}
                </div>
              </div>

              {/* Inline conflict resolution actions */}
              {isConflict && expandedConflict === item.id && (
                <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-[10px] border border-red-500/25 bg-red-500/[0.06] px-3.5 py-2.5">
                  <span className="text-[12px] text-foreground">
                    Choose how to merge <strong>{item.file_name}</strong> into {item.drive_letter}:\
                  </span>
                  <div className="flex flex-wrap gap-1.5">
                    <WaveButton
                      palette="green"
                      variant="secondary"
                      size="xs"
                      onClick={() => void handleResolve(item, "keep-both")}
                    >
                      Keep both
                    </WaveButton>
                    <WaveButton
                      palette="ocean"
                      variant="secondary"
                      size="xs"
                      onClick={() => void handleResolve(item, "replace")}
                    >
                      Replace remote
                    </WaveButton>
                    <WaveButton
                      palette="sunset"
                      variant="primary"
                      size="xs"
                      icon={<RefreshCw className="size-3" />}
                      onClick={() => void handleResolve(item, "retry")}
                    >
                      Retry
                    </WaveButton>
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}
