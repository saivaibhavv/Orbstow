import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  ChevronRight,
  Ellipsis,
  FilePlus2,
  FolderOpen,
  FolderPlus,
  FolderUp,
  History,
  Pencil,
  Plus,
  RotateCcw,
  Search,
  SquareArrowOutUpRight,
  Trash2,
  Upload,
  UserPlus,
  X,
} from "lucide-react";
import { Fragment, useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Dialog } from "@/knowns/ui/dialog";
import { Empty } from "@/knowns/ui/empty";
import { Field, Input } from "@/knowns/ui/input";
import { Menu } from "@/knowns/ui/menu";
import { SegmentedControl } from "@/knowns/ui/segmented-control";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { useAddFiles } from "@/components/add-files";
import { PageHeader, useAction, useConfirm } from "@/components/common";
import { DrivePicker, NoDrive } from "@/components/drive-picker";
import { Beam } from "@/components/effects";
import { FileIcon, KINDS } from "@/components/media-tiles";
import { ShareDialog } from "@/components/share-panel";
import { inOrder, matching, TrashFilters, type TrashOrder } from "@/components/trash-filters";
import { VersionsDialog } from "@/components/versions";
import { api, messageOf } from "@/lib/api";
import { takeCategory } from "@/lib/files-view";
import { baseName, bytes, dateTime, joinPath, parentOf, plural } from "@/lib/format";
import { lastFolder } from "@/lib/nav";
import { useActiveDrive, useSnap } from "@/lib/store";
import type { DriveHealth, FileNode } from "@/lib/types";

const STEP = 100;

export function FilesPage() {
  const health = useActiveDrive();
  if (!health) return <NoDrive title="Files" />;
  return <Files key={health.drive.id} health={health} />;
}

function Files({ health }: { health: DriveHealth }) {
  const id = health.drive.id;
  const rev = useSnap((s) => s.index_rev);
  const [folder, setFolder] = useState(() => lastFolder.get(id) ?? "/");
  const [trash, setTrash] = useState(false);
  const [kind, setKind] = useState(takeCategory);
  const [query, setQuery] = useState("");
  const [typing, setTyping] = useState(false);
  const [list, setList] = useState<{ view: string; nodes: FileNode[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [naming, setNaming] = useState<{ node?: FileNode } | null>(null);
  const [dropping, setDropping] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const [only, setOnly] = useState("all");
  const [order, setOrder] = useState<TrashOrder>("deleted");
  const [sharing, setSharing] = useState<FileNode | null>(null);
  const [history, setHistory] = useState<FileNode | null>(null);
  const { busy, run } = useAction();
  const ask = useConfirm();
  const files = useAddFiles();

  const term = query.trim();
  const view = trash ? "trash" : term ? `search:${term}` : kind ? `kind:${kind}` : `folder:${folder}`;
  const found = !trash && (term !== "" || kind !== null);

  useEffect(() => void lastFolder.set(id, folder), [id, folder]);

  useEffect(() => {
    let current = true;
    const load = () =>
      (trash ? api.listTrash(id) : term ? api.search(id, term) : kind ? api.listCategory(id, kind) : api.listFolder(id, folder)).then(
        (nodes) => {
          if (!current) return;
          setError(null);
          setList({ view, nodes });
        },
        (e) => {
          if (!current) return;
          // The folder was deleted or renamed, here or on another PC.
          if (view.startsWith("folder:") && folder !== "/") setFolder(parentOf(folder));
          else setError(messageOf(e));
        },
      );
    const t = setTimeout(load, term ? 150 : 0);
    return () => {
      current = false;
      clearTimeout(t);
    };
  }, [id, view, rev, folder, kind, term, trash]);

  const open = (path: string) => {
    setQuery("");
    setKind(null);
    setTrash(false);
    setFolder(path);
  };

  const target = found || trash ? "/" : folder;
  const pick = (folders: boolean) => void files.pick(id, target, folders);

  const dropped = useRef<(paths: string[]) => void>(() => {});
  useEffect(() => {
    dropped.current = (paths) => void files.add(id, target, paths);
  });
  useEffect(() => {
    const off = getCurrentWebview().onDragDropEvent(({ payload: e }) => {
      if (e.type === "enter") setDropping(e.paths.length > 0);
      if (e.type === "leave" || e.type === "drop") setDropping(false);
      if (e.type === "drop" && e.paths.length) dropped.current(e.paths);
    });
    return () => void off.then((f) => f());
  }, []);

  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.ctrlKey && e.key === "f") {
        e.preventDefault();
        search.current?.focus();
      }
    };
    addEventListener("keydown", onKey);
    return () => removeEventListener("keydown", onKey);
  }, []);

  const act = (what: string, node: FileNode) => {
    if (what === "open") open(node.path);
    if (what === "show") void run(node.path, () => api.openInExplorer(id, node.path));
    if (what === "folder") open(parentOf(node.path));
    if (what === "rename") setNaming({ node });
    if (what === "delete") void run(node.path, () => api.remove(id, node.path), `“${baseName(node.path)}” is in the Trash`);
    if (what === "share") setSharing(node);
    if (what === "versions") setHistory(node);
    if (what === "forever") void deleteForever([node]);
    if (what === "restore") void run(node.path, () => api.restore(id, node.path), (to) => `Restored to ${parentOf(to) === "/" ? "the drive" : parentOf(to)}`);
  };

  const deleteForever = async (gone: FileNode[]) => {
    const name = baseName(gone[0]!.trashed_from ?? gone[0]!.path);
    const ok = await ask({
      title: gone.length === 1 ? `Delete “${name}” for good?` : `Delete ${gone.length} items for good?`,
      description: "They are deleted from Telegram too and cannot be restored.",
      confirm: "Delete for good",
      danger: true,
    });
    if (!ok) return;
    await run("empty", async () => {
      for (const n of gone) await api.remove(id, n.path);
    });
  };
  const emptyTrash = async () => {
    const ok = await ask({
      title: "Empty the Trash?",
      description: `${plural(health.trash_files, "file")} will be deleted from Telegram for good.`,
      confirm: "Delete for good",
      danger: true,
    });
    if (ok) await run("empty", () => api.emptyTrash(id), "The Trash is empty");
  };

  const loaded = list?.view === view ? list.nodes : null;
  const nodes = loaded && trash ? inOrder(matching(loaded, only, term), order) : loaded;
  const filtered = trash && (only !== "all" || term !== "");

  return (
    <>
      <PageHeader
        title="Files"
        description={`${plural(health.files, "file")} · ${bytes(health.bytes)}`}
        actions={
          <>
            <DrivePicker />
            <Button
              variant="secondary"
              size="md"
              icon={<FolderOpen />}
              disabled={!health.mounted}
              onClick={() => void run("explorer", () => api.openInExplorer(id, target))}
            >
              Explorer
            </Button>
            <Menu
              aria-label="Add"
              align="end"
              width={200}
              trigger={
                <Button size="md" icon={<Plus />} disabled={trash}>
                  Add
                </Button>
              }
              items={[
                { id: "files", label: "Files", icon: <FilePlus2 /> },
                { id: "folders", label: "Folder from this PC", icon: <FolderUp /> },
                { id: "new", label: "New empty folder", icon: <FolderPlus /> },
              ]}
              onSelect={(i) => (i.id === "new" ? setNaming({}) : pick(i.id === "folders"))}
            />
          </>
        }
      />

      <div className="mb-3 flex flex-wrap items-center gap-2.5">
        <Beam line active={typing} color="ocean" className="min-w-[200px] flex-1 rounded-[10px]">
          <Input
            ref={search}
            size="lg"
            type="search"
            icon={<Search />}
            aria-label={trash ? "Search the Trash" : "Search this drive"}
            placeholder={trash ? "Search the Trash" : "Search this drive"}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onFocus={() => setTyping(true)}
            onBlur={() => setTyping(false)}
            onKeyDown={(e) => e.key === "Escape" && setQuery("")}
          />
        </Beam>
        <SegmentedControl
          aria-label="Show"
          value={trash ? "trash" : "files"}
          onValueChange={(v) => {
            setQuery("");
            setOnly("all");
            setTrash(v === "trash");
          }}
          options={[
            { value: "files", label: "Files" },
            { value: "trash", label: "Trash" },
          ]}
        />
      </div>

      <Card className="relative overflow-hidden">
        <div className="flex min-h-12 items-center gap-2 border-b px-4 py-2">
          {trash ? (
            <>
              <p className="min-w-0 flex-1 text-[12.5px] text-muted-foreground">
                {health.trash_files ? `${plural(health.trash_files, "file")} · ${bytes(health.trash_bytes)}` : "Deleted files stay here until you empty the Trash."}
              </p>
              {(filtered ? !!nodes?.length : !!loaded?.length) && (
                <Button
                  size="sm"
                  variant="ghost"
                  icon={<Trash2 />}
                  loading={busy === "empty"}
                  onClick={() => void (filtered ? deleteForever(nodes!) : emptyTrash())}
                >
                  {filtered ? `Delete these ${nodes!.length}` : "Empty Trash"}
                </Button>
              )}
            </>
          ) : found ? (
            <>
              <p className="min-w-0 flex-1 truncate text-[13px] font-medium">
                {term ? `Results for “${term}”` : KINDS[kind!]?.label}
                {nodes && <span className="ml-2 font-normal text-muted-foreground tabular-nums">{nodes.length}</span>}
              </p>
              <Button size="sm" variant="ghost" icon={<X />} onClick={() => (term ? setQuery("") : setKind(null))}>
                Back to folders
              </Button>
            </>
          ) : (
            <Breadcrumbs root={`${health.drive.label} (${health.drive.letter}:)`} folder={folder} onOpen={open} />
          )}
        </div>

        {trash && !!loaded?.length && <TrashFilters nodes={loaded} only={only} onOnly={setOnly} order={order} onOrder={setOrder} />}

        {error ? (
          <div className="p-4">
            <Alert tone="danger">{error}</Alert>
          </div>
        ) : !nodes ? (
          <div className="p-4">
            <SkeletonList rows={5} label="Loading files" />
          </div>
        ) : nodes.length === 0 ? (
          <Empty
            size="md"
            title={filtered ? "Nothing found" : trash ? "The Trash is empty" : found ? "Nothing found" : "This folder is empty"}
            description={trash ? undefined : found ? "Try another name." : "Drop files here, or save them on the drive in Explorer."}
            actions={
              trash || found ? undefined : (
                <Button variant="secondary" size="md" icon={<Upload />} onClick={() => pick(false)}>
                  Add files
                </Button>
              )
            }
          />
        ) : (
          <List key={`${view} ${only} ${order}`} nodes={nodes} trash={trash} withFolder={found} mounted={health.mounted} onAct={act} />
        )}

        {dropping && (
          <div className="absolute inset-0 z-20 grid place-items-center rounded-[inherit] border-2 border-dashed border-foreground/50 bg-card/90">
            <div className="flex items-center gap-2.5 text-[14px] font-medium">
              <Upload className="size-4" />
              Drop to add to {target === "/" ? health.drive.label : baseName(target)}
            </div>
          </div>
        )}
      </Card>

      <ShareDialog target={sharing && { drive_id: id, path: sharing.path }} onClose={() => setSharing(null)} />
      <VersionsDialog driveId={id} file={history} onClose={() => setHistory(null)} />
      <NameDialog driveId={id} folder={folder} naming={naming} onClose={() => setNaming(null)} />
    </>
  );
}

function Breadcrumbs({ root, folder, onOpen }: { root: string; folder: string; onOpen: (path: string) => void }) {
  const names = folder.split("/").filter(Boolean);
  const crumbs = [{ name: root, path: "/" }, ...names.map((name, i) => ({ name, path: `/${names.slice(0, i + 1).join("/")}` }))];
  const nav = useRef<HTMLElement>(null);
  // The folder that is open matters most, so it stays in view.
  useEffect(() => {
    if (nav.current) nav.current.scrollLeft = nav.current.scrollWidth;
  }, [folder]);
  return (
    <nav ref={nav} aria-label="Folder" className="min-w-0 flex-1 overflow-x-auto [scrollbar-width:none]">
      <ol className="flex items-center gap-0.5 text-[13px] whitespace-nowrap">
        {crumbs.map((c, i) => (
          <Fragment key={c.path}>
            {i > 0 && <ChevronRight aria-hidden="true" className="size-3.5 flex-none text-muted-foreground" />}
            <li>
              <button
                type="button"
                title={c.name}
                aria-current={i === crumbs.length - 1 ? "location" : undefined}
                onClick={() => onOpen(c.path)}
                className={cn(
                  "block truncate rounded-md px-1.5 py-1 transition-colors hover:bg-muted",
                  focusRing,
                  i === crumbs.length - 1 ? "max-w-[min(48vw,420px)] font-medium" : "max-w-[min(28vw,200px)] text-muted-foreground",
                )}
              >
                {c.name}
              </button>
            </li>
          </Fragment>
        ))}
      </ol>
    </nav>
  );
}

function List({
  nodes,
  trash,
  withFolder,
  mounted,
  onAct,
}: {
  nodes: FileNode[];
  trash: boolean;
  withFolder: boolean;
  mounted: boolean;
  onAct: (what: string, node: FileNode) => void;
}) {
  const [shown, setShown] = useState(STEP);
  const root = useRef<HTMLUListElement>(null);
  // More rows are drawn when the end of the list comes near.
  const more = useCallback((end: HTMLLIElement | null) => {
    if (!end) return;
    const o = new IntersectionObserver(([e]) => e?.isIntersecting && setShown((n) => n + STEP), { rootMargin: "600px" });
    o.observe(end);
    return () => o.disconnect();
  }, []);

  const onKey = (e: KeyboardEvent, node: FileNode) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const rows = [...root.current!.querySelectorAll<HTMLElement>("[data-row]")];
      rows[rows.indexOf(e.currentTarget as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
    }
    if (!trash && e.key === "F2") onAct("rename", node);
    if (!trash && e.key === "Delete") onAct("delete", node);
  };

  return (
    <ul ref={root} aria-label="Files">
      {nodes.slice(0, shown).map((n) => {
        const dir = n.type === "dir";
        const name = baseName(trash ? (n.trashed_from ?? n.path) : n.path);
        const where = trash ? (n.trashed_from ? parentOf(n.trashed_from) : null) : withFolder ? parentOf(n.path) : null;
        const main = dir && !trash ? "open" : "show";
        return (
          <li key={n.path} className="group flex items-center border-b pr-2 transition-colors last:border-b-0 hover:bg-muted/40">
            <button
              type="button"
              data-row
              // A single click opens a folder. Showing a file in Explorer takes a double click or Enter.
              onClick={(e) => (dir && !trash ? onAct("open", n) : e.detail === 0 && !trash && mounted && onAct(main, n))}
              onDoubleClick={() => !dir && !trash && mounted && onAct("show", n)}
              onKeyDown={(e) => onKey(e, n)}
              className={cn("flex min-w-0 flex-1 items-center gap-3 py-2.5 pl-4 text-left", focusRing, "-outline-offset-2")}
            >
              <FileIcon name={name} dir={dir} />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[13.5px] font-medium">{name}</span>
                <span className="block truncate text-[12px] text-muted-foreground tabular-nums">
                  {[where && (where === "/" ? "Top of the drive" : where.slice(1)), !dir && bytes(n.size)].filter(Boolean).join(" · ") || "Folder"}
                </span>
              </span>
              {n.pending && <Badge tone="info">Uploading</Badge>}
              {n.replaced && <Badge tone="neutral">Older version</Badge>}
              <span
                className="w-[150px] text-right text-[12.5px] text-muted-foreground tabular-nums max-sm:hidden"
                title={trash ? "Deleted" : "Changed"}
              >
                {(trash ? n.trashed_at : n.mtime) ? dateTime((trash ? n.trashed_at : n.mtime)!) : null}
              </span>
            </button>
            <Menu
              aria-label={`Actions for ${name}`}
              align="end"
              width={200}
              trigger={<Button variant="ghost" size="sm" icon={<Ellipsis />} aria-label={`Actions for ${name}`} />}
              items={
                trash
                  ? [
                      { id: "restore", label: n.replaced ? "Use this version" : "Restore", icon: <RotateCcw /> },
                      { id: "forever", label: "Delete for good", icon: <Trash2 />, danger: true },
                    ]
                  : [
                      { id: "share", label: "Share", icon: <UserPlus /> },
                      { id: "show", label: "Show in Explorer", icon: <SquareArrowOutUpRight />, disabled: !mounted },
                      ...(withFolder ? [{ id: "folder", label: "Open its folder", icon: <FolderOpen /> }] : []),
                      ...(dir ? [] : [{ id: "versions", label: "Older versions", icon: <History /> }]),
                      { id: "rename", label: "Rename", icon: <Pencil />, shortcut: "F2" },
                      { id: "delete", label: "Move to Trash", icon: <Trash2 />, danger: true, shortcut: "Del" },
                    ]
              }
              onSelect={(i) => onAct(i.id, n)}
            />
          </li>
        );
      })}
      {shown < nodes.length && <li key={shown} ref={more} aria-hidden="true" className="h-10" />}
    </ul>
  );
}

function NameDialog({
  driveId,
  folder,
  naming,
  onClose,
}: {
  driveId: string;
  folder: string;
  naming: { node?: FileNode } | null;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const node = naming?.node;

  useEffect(() => {
    if (!naming) return;
    const old = naming.node ? baseName(naming.node.path) : "";
    setName(old);
    setError(null);
    // Selects the name without its ending, as Explorer does.
    const dot = naming.node?.type === "file" ? old.lastIndexOf(".") : -1;
    const t = setTimeout(() => {
      input.current?.focus();
      input.current?.setSelectionRange(0, dot > 0 ? dot : old.length);
    }, 30);
    return () => clearTimeout(t);
  }, [naming]);

  const save = async () => {
    setBusy(true);
    try {
      if (node) {
        if (name !== baseName(node.path)) await api.rename(driveId, node.path, joinPath(parentOf(node.path), name.trim()));
      } else await api.createFolder(driveId, joinPath(folder, name.trim()));
      onClose();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={naming !== null}
      onOpenChange={onClose}
      size="sm"
      title={node ? "Rename" : "New folder"}
      footer={
        <>
          <Button variant="secondary" size="md" onClick={onClose}>
            Cancel
          </Button>
          <Button size="md" type="submit" form="name-form" loading={busy} disabled={!name.trim()}>
            {node ? "Rename" : "Create"}
          </Button>
        </>
      }
    >
      <form
        id="name-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim() && !busy) void save();
        }}
      >
        <Field id="item-name" label="Name" error={error ?? undefined}>
          <Input ref={input} id="item-name" size="lg" value={name} onChange={(e) => setName(e.target.value)} data-autofocus />
        </Field>
      </form>
    </Dialog>
  );
}
