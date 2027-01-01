import { Archive, AppWindow, File, FileText, Folder, Image, Music, Video, type LucideIcon } from "lucide-react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { bytes, plural } from "@/lib/format";
import { useNav } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import { Developing } from "./effects";
import { setCategory } from "@/lib/files-view";

// The same endings as `categorize_file` in crates/td-core/src/util.rs.
export const KINDS: Record<string, { label: string; icon: LucideIcon; tile: string; ext: RegExp }> = {
  Photos: { label: "Photos", icon: Image, tile: "bg-sky-500/12 text-sky-600 dark:text-sky-300", ext: /\.(jpe?g|png|gif|webp|bmp|hei[cf]|tiff?|svg|ico|raw|cr2|nef|dng|psd)$/i },
  Videos: { label: "Videos", icon: Video, tile: "bg-violet-500/12 text-violet-600 dark:text-violet-300", ext: /\.(mp4|mkv|avi|mov|wmv|flv|webm|m4v|3gp|m?ts|m2ts|mpe?g|vob)$/i },
  Music: { label: "Music", icon: Music, tile: "bg-rose-500/12 text-rose-600 dark:text-rose-300", ext: /\.(mp3|wav|flac|aac|og[ga]|opus|m4a|wma|aiff?|midi?)$/i },
  Documents: { label: "Documents", icon: FileText, tile: "bg-amber-500/14 text-amber-700 dark:text-amber-300", ext: /\.(pdf|docx?|xls[xm]?|pptx?|txt|rtf|od[tsp]|csv|epub|mobi|azw3?|md|json|xml|html?|srt|ass)$/i },
  Programs: { label: "Programs", icon: AppWindow, tile: "bg-emerald-500/12 text-emerald-600 dark:text-emerald-300", ext: /\.(exe|msix?|appx|x?apks?|apkm|aab|dmg|pkg|deb|rpm|appimage|bat|cmd|ps1|jar|sh|reg)$/i },
  Archives: { label: "Archives", icon: Archive, tile: "bg-orange-500/12 text-orange-600 dark:text-orange-300", ext: /\.(zip|rar|7z|tar|t?gz|bz2|xz|zst|iso|img|cab)$/i },
  Other: { label: "Other", icon: File, tile: "bg-muted text-muted-foreground", ext: /$^/ },
};

export const kindOf = (name: string) => Object.values(KINDS).find((k) => k.ext.test(name)) ?? KINDS.Other!;

/** The symbol of a file or folder in lists. */
export function FileIcon({ name, dir, small, large }: { name: string; dir?: boolean; small?: boolean; large?: boolean }) {
  const kind = kindOf(name);
  const Icon = dir ? Folder : kind.icon;
  return (
    <span
      className={cn(
        "grid flex-none place-items-center",
        small ? "size-6 rounded-[7px]" : large ? "size-12 rounded-[14px]" : "size-8 rounded-[9px]",
        dir ? "bg-muted text-foreground" : kind.tile,
      )}
    >
      <Icon className={small ? "size-3.5" : large ? "size-6" : "size-4"} aria-hidden="true" />
    </span>
  );
}

/** How much of what is stored. A tile opens the list of these files. */
export function MediaTiles() {
  const media = useSnap((s) => s.media);
  const moving = useSnap((s) => s.telemetry.active.map((t) => t.name));
  const { go } = useNav();
  const busy = new Set(moving.map(kindOf));
  return (
    <ul className="grid grid-cols-1 gap-2.5 min-[480px]:grid-cols-2 lg:grid-cols-3">
      {Object.entries(KINDS).map(([id, kind]) => {
        const stat = media.find((m) => m.id === id);
        const files = stat?.files ?? 0;
        return (
          <li key={id}>
            <button
              type="button"
              disabled={files === 0}
              onClick={() => {
                setCategory(id);
                go("files");
              }}
              className={cn(
                "flex w-full items-center gap-3 rounded-[14px] border bg-card px-3.5 py-3 text-left transition-colors enabled:hover:bg-muted/50 disabled:opacity-60",
                focusRing,
              )}
            >
              <Developing active={busy.has(kind)} className={cn("grid size-9 flex-none place-items-center rounded-[10px]", kind.tile)}>
                <kind.icon className="size-[18px]" aria-hidden="true" />
              </Developing>
              <span className="min-w-0 flex-1 truncate text-[13.5px] font-medium">{kind.label}</span>
              <span className="text-right text-[12.5px] whitespace-nowrap text-muted-foreground tabular-nums">
                {files ? `${plural(files, "file")} · ${bytes(stat!.bytes)}` : "None"}
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
