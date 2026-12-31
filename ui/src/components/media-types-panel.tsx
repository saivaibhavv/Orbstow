import {
  Archive,
  FileText,
  Film,
  Image as ImageIcon,
  Music,
  Package,
  RefreshCw,
} from "lucide-react";
import { useMemo, useState } from "react";
import { useEffectsMode } from "../lib/effects";
import { cn, formatBytes } from "../lib/utils";
import { Badge } from "./ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { SafeImageGeneration } from "./ui/lazy-img-fx";
import { WaveButton } from "./ui/wave-button";

function makePreviewUri(title: string, subtitle: string, c1: string, c2: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="420" height="260" viewBox="0 0 420 260"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="${c1}"/><stop offset="100%" stop-color="${c2}"/></linearGradient></defs><rect width="420" height="260" fill="url(#g)"/><circle cx="340" cy="60" r="92" fill="#fff" fill-opacity="0.14"/><text x="24" y="196" fill="#fff" font-family="Inter,Segoe UI,sans-serif" font-size="24" font-weight="700">${title}</text><text x="24" y="222" fill="#fff" fill-opacity="0.82" font-family="monospace" font-size="13">${subtitle}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

interface MediaCategory {
  id: string;
  label: string;
  count: number;
  bytes: number;
  chunks: number;
  gradient: string;
  tileColor: string;
  subtitle: string;
  icon: typeof ImageIcon;
}

/**
 * Pure CSS pixel-mosaic loading overlay — recreates the crisp `libraries.dev/image`
 * churning mosaic dissolve feel with ZERO WebGL/Three.js contexts (never crashes WebView2!).
 */
function MosaicRevealOverlay({ color, replayKey }: { color: string; replayKey: number }) {
  // 8×5 grid = 40 lightweight CSS tiles with deterministic staggered dissolve
  const tiles = useMemo(() => {
    return Array.from({ length: 40 }, (_, i) => {
      const col = i % 8;
      const row = Math.floor(i / 8);
      const jitter = ((col * 17 + row * 31) % 7) * 55;
      return {
        key: `${replayKey}-${i}`,
        delay: col * 38 + row * 28 + jitter,
        opacity: 0.45 + (((col * 13 + row * 7) % 5) * 0.12),
      };
    });
  }, [replayKey]);

  return (
    <div
      aria-hidden="true"
      className="pointer-events-none absolute inset-0 grid grid-cols-8 grid-rows-5"
    >
      {tiles.map((t) => (
        <div
          key={t.key}
          className="td-mosaic-tile"
          style={{
            backgroundColor: color,
            animationDelay: `${t.delay}ms`,
            opacity: t.opacity,
          }}
        />
      ))}
    </div>
  );
}

/**
 * Dedicated File Types & Media Library section — 100% crash-free, ultra-lightweight,
 * with crisp staggered mosaic loading animations on load and Replay.
 */
export function MediaTypesPanel() {
  const { mode: effectsMode } = useEffectsMode();
  const [selected, setSelected] = useState<string>("all");
  const [replayKey, setReplayKey] = useState(1);

  const categories: MediaCategory[] = useMemo(
    () => [
      {
        id: "photos",
        label: "Photos",
        count: 142,
        bytes: 1_840_000_000,
        chunks: 142,
        gradient: "from-sky-500 to-blue-700",
        tileColor: "#0c4a6e",
        subtitle: "RAW · PNG · JPG",
        icon: ImageIcon,
      },
      {
        id: "videos",
        label: "Videos",
        count: 18,
        bytes: 8_420_000_000,
        chunks: 24,
        gradient: "from-emerald-500 to-teal-800",
        tileColor: "#064e3b",
        subtitle: "4K MKV · MP4",
        icon: Film,
      },
      {
        id: "music",
        label: "Music",
        count: 64,
        bytes: 1_120_000_000,
        chunks: 64,
        gradient: "from-violet-500 to-purple-800",
        tileColor: "#3b0764",
        subtitle: "FLAC · WAV · MP3",
        icon: Music,
      },
      {
        id: "documents",
        label: "Documents",
        count: 93,
        bytes: 280_000_000,
        chunks: 93,
        gradient: "from-amber-500 to-orange-700",
        tileColor: "#78350f",
        subtitle: "PDF · MD · JSON",
        icon: FileText,
      },
      {
        id: "archives",
        label: "Archives",
        count: 11,
        bytes: 19_600_000_000,
        chunks: 18,
        gradient: "from-slate-500 to-slate-800",
        tileColor: "#1e293b",
        subtitle: "ZST · 7Z · E2EE",
        icon: Archive,
      },
      {
        id: "programs",
        label: "Programs",
        count: 7,
        bytes: 940_000_000,
        chunks: 7,
        gradient: "from-pink-500 to-rose-800",
        tileColor: "#831843",
        subtitle: "EXE · MSI · SHA-256",
        icon: Package,
      },
    ],
    []
  );

  const visible = selected === "all" ? categories : categories.filter((c) => c.id === selected);

  return (
    <Card>
      <CardHeader className="flex-col gap-3.5 pb-4 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <CardTitle>File types & media library</CardTitle>
          <CardDescription>
            Categorized view of everything uploaded across your mounted Telegram drives
          </CardDescription>
        </div>
        <WaveButton
          palette="ocean"
          variant="secondary"
          size="sm"
          icon={<RefreshCw className="size-3.5" />}
          onClick={() => setReplayKey((k) => k + 1)}
        >
          Replay load
        </WaveButton>
      </CardHeader>

      <CardContent className="space-y-5">
        {/* Category pill bar */}
        <div className="flex flex-wrap gap-2">
          <button
            type="button"
            onClick={() => setSelected("all")}
            className={cn(
              "h-8 cursor-pointer rounded-full border px-3.5 text-[12px] font-medium transition-colors duration-(--kn-dur-fast)",
              selected === "all"
                ? "border-primary bg-primary text-primary-foreground"
                : "border-border bg-card text-muted-foreground hover:bg-field hover:text-foreground"
            )}
          >
            All types
          </button>
          {categories.map((cat) => (
            <button
              key={cat.id}
              type="button"
              onClick={() => setSelected(cat.id)}
              className={cn(
                "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border px-3.5 text-[12px] font-medium transition-colors duration-(--kn-dur-fast)",
                selected === cat.id
                  ? "border-primary bg-primary text-primary-foreground"
                  : "border-border bg-card text-muted-foreground hover:bg-field hover:text-foreground"
              )}
            >
              <span>{cat.label}</span>
              <span className="font-mono text-[10.5px] opacity-75">{cat.count}</span>
            </button>
          ))}
        </div>

        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {visible.map((cat, idx) => {
            const Icon = cat.icon;
            const cssCard = (
              <div
                className={cn(
                  "relative flex h-[140px] flex-col justify-between overflow-hidden bg-linear-to-br p-4 text-white",
                  cat.gradient
                )}
              >
                <div className="relative z-10 flex items-center justify-between">
                  <div className="flex size-8 items-center justify-center rounded-[9px] bg-white/15 backdrop-blur-sm">
                    <Icon className="size-4 text-white" />
                  </div>
                  <span className="rounded-full bg-black/25 px-2.5 py-0.5 font-mono text-[10.5px] font-medium text-white/95 backdrop-blur-sm">
                    {cat.count} items
                  </span>
                </div>

                <div className="relative z-10">
                  <div className="text-[17px] font-semibold tracking-tight text-white">
                    {cat.label}
                  </div>
                  <div className="mt-0.5 font-mono text-[11px] text-white/80">
                    {cat.subtitle}
                  </div>
                </div>

                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -top-10 -right-10 size-32 rounded-full bg-white/12 blur-xl"
                />

                {effectsMode === "minimal" && (
                  <MosaicRevealOverlay color={cat.tileColor} replayKey={replayKey} />
                )}
              </div>
            );

            return (
              <div
                key={`${cat.id}-${effectsMode === "full" ? replayKey : 0}`}
                className="group overflow-hidden rounded-[14px] border border-border bg-card transition-colors duration-(--kn-dur-fast) hover:bg-field/40"
              >
                <div className="relative h-[140px] w-full overflow-hidden">
                  {effectsMode === "full" && idx === 0 ? (
                    <SafeImageGeneration
                      enabled
                      preset={idx % 2 === 0 ? "pixels-organic" : "pixels-mechanic"}
                      images={[makePreviewUri(cat.label, cat.subtitle, cat.tileColor, "#0f172a")]}
                      fallback={cssCard}
                    />
                  ) : (
                    cssCard
                  )}
                </div>

                <div className="flex items-center justify-between gap-2 px-4 py-3">
                  <span className="font-mono text-[12px] font-medium text-foreground tabular-nums">
                    {formatBytes(cat.bytes)}
                  </span>
                  <Badge tone="neutral" shape="rounded">
                    {cat.chunks} chunk{cat.chunks === 1 ? "" : "s"}
                  </Badge>
                </div>
              </div>
            );
          })}
        </div>
      </CardContent>
    </Card>
  );
}
