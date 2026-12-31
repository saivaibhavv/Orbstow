import { useState } from "react";
import type { ChannelStorageStat, SpeedPoint } from "../lib/types";
import { cn, formatBytes, formatSpeed } from "../lib/utils";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { AnimatedNumber } from "./ui/controls";

function buildSmoothPath(points: { x: number; y: number }[]): string {
  if (points.length === 0) return "";
  if (points.length === 1) return `M ${points[0].x} ${points[0].y}`;
  let d = `M ${points[0].x} ${points[0].y}`;
  for (let i = 1; i < points.length; i++) {
    const prev = points[i - 1];
    const cur = points[i];
    const cx = (prev.x + cur.x) / 2;
    d += ` C ${cx} ${prev.y}, ${cx} ${cur.y}, ${cur.x} ${cur.y}`;
  }
  return d;
}

/** Smooth SVG area chart with gradient fill, glowing end dot, and interactive hover values. */
export function ThroughputAreaChart({ history }: { history: SpeedPoint[] }) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const w = 520;
  const h = 152;
  const padX = 6;
  const padTop = 14;
  const padBot = 10;
  const plotW = w - padX * 2;
  const plotH = h - padTop - padBot;

  const data = history.length > 1 ? history : [{ ts_ms: Date.now(), upload_bps: 0, download_bps: 0, latency_ms: 0 }, { ts_ms: Date.now(), upload_bps: 0, download_bps: 0, latency_ms: 0 }];
  const maxVal = Math.max(
    4 * 1024 * 1024,
    ...data.map((p) => Math.max(p.upload_bps, p.download_bps))
  ) * 1.15;

  const toPoints = (getter: (p: SpeedPoint) => number) =>
    data.map((p, i) => ({
      x: padX + (i / Math.max(1, data.length - 1)) * plotW,
      y: padTop + plotH - (getter(p) / maxVal) * plotH,
    }));

  const upPts = toPoints((p) => p.upload_bps);
  const downPts = toPoints((p) => p.download_bps);
  const upLine = buildSmoothPath(upPts);
  const downLine = buildSmoothPath(downPts);
  const upArea = `${upLine} L ${upPts[upPts.length - 1].x} ${padTop + plotH} L ${upPts[0].x} ${padTop + plotH} Z`;
  const downArea = `${downLine} L ${downPts[downPts.length - 1].x} ${padTop + plotH} L ${downPts[0].x} ${padTop + plotH} Z`;

  const lastUp = upPts[upPts.length - 1];
  const lastDown = downPts[downPts.length - 1];
  const focusIdx = hoverIdx !== null ? Math.max(0, Math.min(data.length - 1, hoverIdx)) : data.length - 1;
  const focusPt = data[focusIdx];
  const focusX = upPts[focusIdx].x;

  return (
    <Card className="min-w-0">
      <CardHeader className="flex-col gap-2 pb-2 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0">
          <CardTitle>Live throughput</CardTitle>
          <CardDescription>Real-time stream speed across Telegram channels</CardDescription>
        </div>
        <div className="flex shrink-0 items-center gap-3 text-[11.5px] font-mono tabular-nums whitespace-nowrap">
          <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-foreground">
            <span className="size-2 flex-none rounded-full bg-sky-500" />
            {formatSpeed(focusPt.upload_bps)}
          </span>
          <span className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-muted-foreground">
            <span className="size-2 flex-none rounded-full bg-emerald-500" />
            {formatSpeed(focusPt.download_bps)}
          </span>
        </div>
      </CardHeader>
      <CardContent className="pt-1">
        <div
          className="relative w-full overflow-hidden rounded-[10px]"
          onMouseLeave={() => setHoverIdx(null)}
          onMouseMove={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            const frac = Math.max(0, Math.min(1, (e.clientX - r.left) / Math.max(1, r.width)));
            setHoverIdx(Math.round(frac * (data.length - 1)));
          }}
        >
          <svg viewBox={`0 0 ${w} ${h}`} className="h-[152px] w-full overflow-visible" role="img" aria-label="Upload and download speed graph">
            <defs>
              <linearGradient id="td-grad-up" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="#0ea5e9" stopOpacity="0.28" />
                <stop offset="100%" stopColor="#0ea5e9" stopOpacity="0.01" />
              </linearGradient>
              <linearGradient id="td-grad-down" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="#10b981" stopOpacity="0.22" />
                <stop offset="100%" stopColor="#10b981" stopOpacity="0.01" />
              </linearGradient>
              <filter id="td-glow-up" x="-80%" y="-80%" width="260%" height="260%">
                <feGaussianBlur stdDeviation="3" result="blur" />
                <feMerge>
                  <feMergeNode in="blur" />
                  <feMergeNode in="SourceGraphic" />
                </feMerge>
              </filter>
            </defs>

            {/* Subtle horizontal guide lines */}
            {[0.25, 0.5, 0.75, 1].map((t) => {
              const y = padTop + plotH * t;
              return (
                <line
                  key={t}
                  x1={padX}
                  x2={w - padX}
                  y1={y}
                  y2={y}
                  stroke="currentColor"
                  strokeOpacity="0.07"
                  strokeDasharray={t < 1 ? "3 4" : undefined}
                />
              );
            })}

            {/* Download area & curve */}
            <path d={downArea} fill="url(#td-grad-down)" />
            <path d={downLine} fill="none" stroke="#10b981" strokeWidth="1.75" strokeLinecap="round" strokeOpacity="0.88" />

            {/* Upload area & curve */}
            <path d={upArea} fill="url(#td-grad-up)" />
            <path d={upLine} fill="none" stroke="#0ea5e9" strokeWidth="2" strokeLinecap="round" />

            {/* Hover crosshair */}
            {hoverIdx !== null && (
              <>
                <line
                  x1={focusX}
                  x2={focusX}
                  y1={padTop}
                  y2={padTop + plotH}
                  stroke="currentColor"
                  strokeOpacity="0.22"
                  strokeWidth="1"
                />
                <circle cx={upPts[focusIdx].x} cy={upPts[focusIdx].y} r="3.5" fill="#0ea5e9" stroke="var(--card)" strokeWidth="1.5" />
                <circle cx={downPts[focusIdx].x} cy={downPts[focusIdx].y} r="3" fill="#10b981" stroke="var(--card)" strokeWidth="1.5" />
              </>
            )}

            {/* Glowing end dots */}
            <circle cx={lastDown.x} cy={lastDown.y} r="3" fill="#10b981" />
            <circle cx={lastUp.x} cy={lastUp.y} r="4.2" fill="#0ea5e9" filter="url(#td-glow-up)" />
            <circle cx={lastUp.x} cy={lastUp.y} r="2.2" fill="#ffffff" />
          </svg>
        </div>

        <div className="mt-1 flex items-center justify-between text-[11px] text-muted-foreground tabular-nums">
          <span>{data.length}s window</span>
          <span>
            {hoverIdx !== null
              ? `Latency ${focusPt.latency_ms} ms`
              : `Peak ${formatSpeed(Math.max(...data.map((d) => Math.max(d.upload_bps, d.download_bps))))}`}
          </span>
        </div>
      </CardContent>
    </Card>
  );
}

/** Smooth bar chart showing storage distribution per Telegram channel folder with hover values. */
export function ChannelBarChart({ channels }: { channels: ChannelStorageStat[] }) {
  const [hover, setHover] = useState<string | null>(null);
  const top = channels.slice(0, 6);
  const maxBytes = Math.max(1, ...top.map((c) => c.bytes));
  const focused = top.find((c) => c.folder === hover) ?? top[0];

  return (
    <Card className="min-w-0">
      <CardHeader className="flex-col gap-2 pb-2 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <CardTitle>Channel storage</CardTitle>
          <CardDescription>Each root folder maps to a private channel</CardDescription>
        </div>
        {focused && (
          <div className="font-mono text-[11.5px] tabular-nums whitespace-nowrap sm:text-right">
            <div className="font-medium text-foreground">{formatBytes(focused.bytes)}</div>
            <div className="text-[10.5px] text-muted-foreground">{focused.parts} parts</div>
          </div>
        )}
      </CardHeader>
      <CardContent className="pt-2">
        {top.length === 0 ? (
          <div className="flex h-[152px] items-center justify-center text-[12.5px] text-muted-foreground">
            Create a folder to map your first channel
          </div>
        ) : (
          <div className="flex h-[152px] items-end gap-2.5 pt-2">
            {top.map((ch) => {
              const pct = Math.max(8, Math.round((ch.bytes / maxBytes) * 100));
              const isFocus = focused?.folder === ch.folder;
              return (
                <button
                  key={ch.folder}
                  type="button"
                  onMouseEnter={() => setHover(ch.folder)}
                  onFocus={() => setHover(ch.folder)}
                  className="group flex h-full min-w-0 flex-1 cursor-pointer flex-col items-center justify-end gap-1.5 outline-none"
                >
                  <div className="relative flex w-full flex-1 items-end justify-center">
                    <div
                      className={cn(
                        "w-full max-w-[38px] rounded-t-[8px] rounded-b-[3px] transition-[height,opacity] duration-(--kn-dur-slow) ease-(--kn-ease-out)",
                        ch.detached
                          ? "bg-muted-foreground/25"
                          : isFocus
                            ? "bg-linear-to-t from-sky-600/75 to-sky-400"
                            : "bg-foreground/18 group-hover:bg-foreground/30"
                      )}
                      style={{ height: `${pct}%` }}
                    />
                  </div>
                  <span
                    className={cn(
                      "w-full truncate text-center text-[11px] transition-colors",
                      isFocus ? "font-medium text-foreground" : "text-muted-foreground"
                    )}
                  >
                    {ch.title}
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </CardContent>
    </Card>
  );
}

/** Compact stat tile row rendered cleanly above or below graphs. */
export function StatTiles({
  bytes,
  channels,
  multipartFiles,
  totalParts,
  latencyMs,
}: {
  bytes: number;
  channels: number;
  multipartFiles: number;
  totalParts: number;
  latencyMs: number;
}) {
  const tiles = [
    { label: "Indexed size", value: formatBytes(bytes), raw: null, sub: `${totalParts} chunks` },
    { label: "Channels", value: null, raw: channels, sub: "private folders" },
    { label: "Split files", value: null, raw: multipartFiles, sub: "compiled on read" },
    { label: "Latency", value: null, raw: latencyMs, suffix: " ms", sub: "Telegram RTT" },
  ];

  return (
    <div className="grid grid-cols-2 gap-4 lg:grid-cols-4">
      {tiles.map((t) => (
        <div
          key={t.label}
          className="rounded-[16px] border border-border bg-card px-5 py-4 transition-colors duration-(--kn-dur-fast) hover:bg-field/40"
        >
          <div className="text-[12px] font-medium text-muted-foreground">{t.label}</div>
          <div className="mt-1.5 font-mono text-[20px] font-semibold tracking-tight text-foreground tabular-nums">
            {t.raw !== null ? (
              <>
                <AnimatedNumber value={t.raw} />
                {t.suffix ?? ""}
              </>
            ) : (
              t.value
            )}
          </div>
          <div className="mt-1 text-[11.5px] text-muted-foreground">{t.sub}</div>
        </div>
      ))}
    </div>
  );
}
