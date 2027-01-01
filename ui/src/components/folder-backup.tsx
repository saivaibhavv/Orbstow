import {
  ChevronDown, Download, Ellipsis, FileText, Folder, FolderOpen, FolderSync, FolderUp, Image, Monitor, Music, Pause, Play, Plus, RefreshCw, Trash2,
  Video, type LucideIcon,
} from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Checkbox } from "@/knowns/ui/checkbox";
import { Dialog } from "@/knowns/ui/dialog";
import { Menu } from "@/knowns/ui/menu";
import { Progress } from "@/knowns/ui/progress";
import { Select } from "@/knowns/ui/select";
import { Switch } from "@/knowns/ui/switch";
import { api, messageOf } from "@/lib/api";
import { ago, baseName, bytes, plural } from "@/lib/format";
import { lastFolder, useNav } from "@/lib/nav";
import { refresh, useActiveId, useSnap } from "@/lib/store";
import type { PcFolder, PcFolderSize, PcPlace } from "@/lib/types";
import { useAction, useConfirm } from "./common";

const PLACES: Record<PcPlace["kind"], { label: string; icon: LucideIcon }> = {
  pictures: { label: "Pictures", icon: Image },
  documents: { label: "Documents", icon: FileText },
  desktop: { label: "Desktop", icon: Monitor },
  videos: { label: "Videos", icon: Video },
  music: { label: "Music", icon: Music },
  downloads: { label: "Downloads", icon: Download },
};
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

interface Shown {
  text: string;
  badge: string;
  tone: "success" | "info" | "warning" | "danger" | "neutral";
  /** 0 to 100 while files are on their way. */
  progress?: number;
}

/** What a folder does right now, in words. */
function shown(f: PcFolder, allPaused: boolean): Shown {
  const s = f.status;
  const files = s.todo_files - s.done_files + f.waiting_files;
  const left = Math.max(0, s.todo_bytes - s.done_bytes) + f.waiting_bytes;
  const open = files > 0 && (s.state === "sending" || f.waiting_files > 0);
  const rest = `${plural(files, "file")} left, ${bytes(left)}`;
  if (f.paused || allPaused) return { text: open ? rest : f.paused ? "Changes are not backed up" : "All uploads are paused", badge: "Paused", tone: "neutral" };
  if (s.state === "problem") return { text: s.problem ?? "Something went wrong", badge: "Problem", tone: "danger" };
  if (s.state === "missing") return { text: "The folder is not there. Is its disk connected?", badge: "Not found", tone: "warning" };
  if (open) {
    const all = Math.max(s.todo_bytes, left);
    return { text: rest, badge: "Backing up", tone: "info", progress: all > 0 ? (100 * (all - left)) / all : 0 };
  }
  if (!s.checked_ms || s.state === "checking") return { text: "Looking at the files", badge: "Checking", tone: "info" };
  if (s.left_out_count > 0) return { text: `${plural(s.left_out_count, "file")} could not be backed up yet`, badge: "Incomplete", tone: "warning" };
  // Just saved or still being written. They are sent when they have come to rest.
  if (files > 0) return { text: `${plural(files, "file")} changed a moment ago`, badge: "Waiting", tone: "info" };
  return { text: `${plural(s.files, "file")}, ${bytes(s.bytes)}`, badge: "Backed up", tone: "success" };
}

/** Folders of this PC that are copied to a drive on their own. */
export function FolderBackup() {
  const folders = useSnap((s) => s.pc_folders);
  const [adding, setAdding] = useState(false);
  return (
    <Card className="overflow-hidden">
      <div className="flex items-center gap-3 px-5 py-4">
        <div className="min-w-0 flex-1">
          <h2 className="text-[14.5px] font-semibold tracking-tight">Folder backup</h2>
          <p className="mt-0.5 text-[12.5px] text-muted-foreground">
            {folders.length ? "New and changed files are backed up on their own." : "Choose folders of this PC. New and changed files then go to your drive on their own."}
          </p>
        </div>
        <Button size="sm" variant="secondary" icon={<Plus />} onClick={() => setAdding(true)}>
          Add folder
        </Button>
      </div>
      {folders.length > 0 && (
        <ul>
          {folders.map((f) => (
            <FolderRow key={f.id} folder={f} />
          ))}
        </ul>
      )}
      <AddDialog open={adding} close={() => setAdding(false)} />
    </Card>
  );
}

function FolderRow({ folder: f }: { folder: PcFolder }) {
  const drive = useSnap((s) => s.config.drives.find((d) => d.id === f.drive_id));
  const allPaused = useSnap((s) => s.paused);
  const { go } = useNav();
  const ask = useConfirm();
  const { busy, run } = useAction();
  const [open, setOpen] = useState(false);
  const id = useId();
  const s = shown(f, allPaused);
  const name = baseName(f.source);

  const act = async (what: string) => {
    if (what === "check") await run("check", () => api.checkPcFolder(f.id));
    if (what === "pc") await run("pc", () => api.openPcFolder(f.id));
    if (what === "pause") await run("pause", () => api.changePcFolder(f.id, f.delete_too, !f.paused));
    if (what === "files") {
      lastFolder.set(f.drive_id, f.target);
      await api.selectDrive(f.drive_id);
      await refresh();
      go("files");
    }
    if (what === "remove") {
      const ok = await ask({
        title: `Stop backing up “${name}”?`,
        description: "The files on this PC and the files that are already on the drive both stay.",
        confirm: "Stop backup",
      });
      if (ok) await run("remove", () => api.removePcFolder(f.id), `“${name}” is no longer backed up`);
    }
  };

  return (
    <li className="border-t">
      <div className="flex items-center gap-2 pr-4">
        <button
          type="button"
          aria-expanded={open}
          aria-controls={id}
          onClick={() => setOpen(!open)}
          className={cn("flex min-w-0 flex-1 items-center gap-3 py-3 pl-5 text-left transition-colors hover:bg-muted/30", focusRing, "-outline-offset-2!")}
        >
          <span className="grid size-8 flex-none place-items-center rounded-[9px] bg-muted">
            <Folder aria-hidden="true" className="size-4" />
          </span>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[13.5px] font-medium">{name}</span>
            <span className="block truncate text-[12.5px] text-muted-foreground tabular-nums">{s.text}</span>
          </span>
          <Badge tone={s.tone} className="max-[440px]:hidden">
            {s.badge}
          </Badge>
          <ChevronDown aria-hidden="true" className={cn("size-4 flex-none text-muted-foreground transition-transform", open && "rotate-180")} />
        </button>
        <Menu
          aria-label={`Actions for the backup of ${name}`}
          align="end"
          width={210}
          trigger={<Button variant="ghost" size="sm" icon={<Ellipsis />} loading={busy !== null} aria-label={`Actions for the backup of ${name}`} />}
          items={[
            { id: "check", label: "Check now", icon: <RefreshCw />, disabled: f.paused || allPaused },
            { id: "files", label: "Show the backup", icon: <FolderSync /> },
            { id: "pc", label: "Open on this PC", icon: <FolderOpen /> },
            { id: "pause", label: f.paused ? "Resume" : "Pause", icon: f.paused ? <Play /> : <Pause /> },
            { id: "remove", label: "Stop backup", icon: <Trash2 />, danger: true },
          ]}
          onSelect={(i) => void act(i.id)}
        />
      </div>
      {s.progress !== undefined && (
        <div className="px-5 pb-3">
          <Progress value={s.progress} size="sm" aria-label={`Backup of ${name}`} />
        </div>
      )}
      <div id={id}>
        <Fold open={open}>
          <div className="grid gap-3.5 px-5 pb-4 sm:pl-[64px]">
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-[12.5px] [&_dt]:text-muted-foreground">
              <dt>This PC</dt>
              <dd className="break-words">{f.source}</dd>
              <dt>Backup</dt>
              <dd className="break-words">{`${drive?.letter ?? "?"}:${f.target.replaceAll("/", "\\")}`}</dd>
              <dt>Last check</dt>
              <dd>{f.status.checked_ms ? ago(f.status.checked_ms) : "Not finished yet"}</dd>
            </dl>
            {f.status.online_only > 0 && (
              <p className="text-[12.5px] leading-relaxed text-muted-foreground">
                {plural(f.status.online_only, "file is", "files are")} only in the cloud and not on this PC. To back them up, choose “Always keep on this device” in Explorer.
              </p>
            )}
            {f.status.left_out_count > 0 && (
              <Alert tone="warning" title={`${plural(f.status.left_out_count, "file")} could not be read`}>
                The app tries again on its own.
                <ul className="mt-2 grid max-h-44 gap-1.5 overflow-y-auto">
                  {f.status.left_out.map((l) => (
                    <li key={l.name} className="break-words">
                      <span className="font-medium">{l.name}</span>: {l.reason}
                    </li>
                  ))}
                </ul>
              </Alert>
            )}
            <label className="flex items-center justify-between gap-4">
              <span className="min-w-0">
                <span className="block text-[13px] font-medium">Delete in the backup too</span>
                <span className="block text-[12.5px] leading-relaxed text-muted-foreground">
                  {f.delete_too ? "Files you delete on this PC go to the Trash of the drive." : "Files you delete on this PC stay on the drive."}
                </span>
              </span>
              <Switch
                checked={f.delete_too}
                disabled={busy !== null}
                onCheckedChange={(on) => void run("delete", () => api.changePcFolder(f.id, on, f.paused))}
                aria-label="Delete in the backup too"
              />
            </label>
          </div>
        </Fold>
      </div>
    </li>
  );
}

interface Choice {
  path: string;
  label: string;
  icon: LucideIcon;
}

/** Chooses folders, and shows how much is in them. */
function AddDialog({ open, close }: { open: boolean; close: () => void }) {
  const drives = useSnap((s) => s.config.drives.map((d) => ({ value: d.id, label: `${d.label} (${d.letter}:)` })));
  const backedUp = useSnap((s) => s.pc_folders.map((f) => f.source));
  const active = useActiveId();
  const { busy, run } = useAction();
  const [choices, setChoices] = useState<Choice[]>([]);
  const [chosen, setChosen] = useState<string[]>([]);
  const [sizes, setSizes] = useState<Record<string, PcFolderSize | string>>({});
  const [drive, setDrive] = useState("");
  const [deleteToo, setDeleteToo] = useState(false);

  useEffect(() => {
    if (!open) return;
    setChosen([]);
    setSizes({});
    setDrive(active ?? "");
    setDeleteToo(false);
    void api.pcPlaces().then((all) => setChoices(all.map((p) => ({ path: p.path, ...PLACES[p.kind] }))));
    // The drive on screen is only the first suggestion.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const choose = (path: string, on: boolean) => {
    setChosen((c) => (on ? [...c.filter((p) => !same(p, path)), path] : c.filter((p) => p !== path)));
    if (!on || (sizes[path] && typeof sizes[path] !== "string")) return;
    void api.measurePcFolder(path).then(
      (size) => setSizes((s) => ({ ...s, [path]: size })),
      (e) => {
        setSizes((s) => ({ ...s, [path]: messageOf(e) }));
        setChosen((c) => c.filter((p) => p !== path));
      },
    );
  };
  const pick = async () => {
    for (const path of (await run("pick", () => api.pickPaths(true))) ?? []) {
      const known = choices.find((c) => same(c.path, path));
      if (!known) setChoices((c) => [...c, { path, label: baseName(path) || path, icon: Folder }]);
      if (!backedUp.some((b) => same(b, path))) choose(known?.path ?? path, true);
    }
  };
  const start = async () => {
    const done = await run("start", async () => {
      for (const path of chosen) {
        await api.addPcFolder(path, drive, deleteToo);
        // If a later one fails, this one is not added again.
        setChosen((c) => c.filter((p) => p !== path));
      }
      return true;
    });
    if (done) close();
  };
  const line = (path: string) => {
    if (backedUp.some((b) => same(b, path))) return "Already backed up";
    const size = sizes[path];
    if (typeof size === "string") return size;
    if (size) return `${plural(size.files, "file")}, ${bytes(size.bytes)}${size.online_only ? ` · ${size.online_only} only in the cloud` : ""}`;
    return chosen.includes(path) ? "Counting the files" : path;
  };

  return (
    <Dialog
      open={open}
      onOpenChange={close}
      title="Back up folders"
      description="The files on this PC stay as they are. The drive gets a copy and is kept up to date."
      footer={
        <>
          <Button variant="secondary" size="md" onClick={close}>
            Cancel
          </Button>
          <Button size="md" icon={<FolderUp />} disabled={chosen.length === 0 || !drive} loading={busy === "start"} onClick={() => void start()}>
            Start backup
          </Button>
        </>
      }
    >
      <div className="grid gap-4 pb-2">
        <ul aria-label="Folders" className="overflow-hidden rounded-[12px] border">
          {choices.map((c) => {
            const taken = backedUp.some((b) => same(b, c.path));
            const Icon = c.icon;
            return (
              <li key={c.path} className="border-b">
                <label className={cn("flex items-center gap-3 px-3.5 py-2.5", taken ? "opacity-60" : "cursor-pointer transition-colors hover:bg-muted/40")}>
                  <Icon aria-hidden="true" className="size-4 flex-none text-muted-foreground" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[13.5px] font-medium">{c.label}</span>
                    <span className={cn("block text-[12.5px] text-muted-foreground tabular-nums", typeof sizes[c.path] === "string" ? "text-red-600 dark:text-red-400" : "truncate")}>
                      {line(c.path)}
                    </span>
                  </span>
                  <Checkbox checked={taken || chosen.includes(c.path)} disabled={taken} onChange={(e) => choose(c.path, e.target.checked)} aria-label={`Back up ${c.label}`} />
                </label>
              </li>
            );
          })}
          <li className="p-1.5">
            <Button size="sm" variant="ghost" icon={<Plus />} loading={busy === "pick"} onClick={() => void pick()}>
              Another folder
            </Button>
          </li>
        </ul>
        {drives.length > 1 && (
          <div className="flex items-center justify-between gap-4">
            <span className="text-[13px] font-medium">Back up to</span>
            <Select className="w-[200px]" aria-label="Back up to" value={drive} options={drives} onChange={(e) => setDrive(e.target.value)} />
          </div>
        )}
        <label className="flex items-center justify-between gap-4">
          <span className="min-w-0">
            <span className="block text-[13px] font-medium">Delete in the backup too</span>
            <span className="block text-[12.5px] leading-relaxed text-muted-foreground">
              {deleteToo ? "Files you delete on this PC go to the Trash of the drive." : "Files you delete on this PC stay on the drive."}
            </span>
          </span>
          <Switch checked={deleteToo} onCheckedChange={setDeleteToo} aria-label="Delete in the backup too" />
        </label>
      </div>
    </Dialog>
  );
}
