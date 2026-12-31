import { BorderBeam } from "border-beam";
import {
  ChevronRight,
  File as FileIcon,
  Folder,
  FolderPlus,
  Layers,
  Lock,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useState } from "react";
import { api } from "../lib/bridge";
import { useEffectsMode } from "../lib/effects";
import type { DriveNode } from "../lib/types";
import { cn, formatBytes, formatRelative } from "../lib/utils";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { Dialog, Input } from "./ui/controls";
import { Empty } from "./ui/empty";

type FilterKind = "all" | "channels" | "split" | "encrypted";

export function ExplorerPanel({
  driveLetter,
  onChanged,
}: {
  driveLetter: string;
  onChanged: () => void;
}) {
  const { mode: effectsMode } = useEffectsMode();
  const [path, setPath] = useState("/");
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<FilterKind>("all");
  const [nodes, setNodes] = useState<DriveNode[]>([]);
  const [loading, setLoading] = useState(true);
  const [selectedFile, setSelectedFile] = useState<DriveNode | null>(null);
  const [newFolderOpen, setNewFolderOpen] = useState(false);
  const [folderName, setFolderName] = useState("");
  const [creating, setCreating] = useState(false);
  const [searchFocused, setSearchFocused] = useState(false);

  const load = async (targetPath: string, q: string) => {
    setLoading(true);
    try {
      const list = q.trim()
        ? await api.searchFiles(q)
        : await api.listFolder(targetPath);
      setNodes(list);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load(path, query);
  }, [path, query]);

  const segments = path === "/" ? [] : path.split("/").filter(Boolean);

  const handleCreateFolder = async () => {
    const clean = folderName.trim().replace(/[\\/]/g, "");
    if (!clean) return;
    setCreating(true);
    try {
      const full = path === "/" ? `/${clean}` : `${path}/${clean}`;
      await api.createFolder(full);
      setFolderName("");
      setNewFolderOpen(false);
      await load(path, query);
      onChanged();
    } finally {
      setCreating(false);
    }
  };

  const handleDelete = async (node: DriveNode) => {
    await api.deletePath(node.path);
    if (selectedFile?.path === node.path) setSelectedFile(null);
    await load(path, query);
    onChanged();
  };

  const baseName = (p: string) => p.split("/").filter(Boolean).pop() ?? p;

  const filteredNodes = nodes.filter((node) => {
    if (filter === "all") return true;
    if (filter === "channels") {
      return node.type === "dir" && node.path !== "/Telegram" && node.path.split("/").filter(Boolean).length === 1;
    }
    if (filter === "split") return node.type === "file" && node.parts.length > 1;
    if (filter === "encrypted") return node.type === "file" && node.parts.some((p) => p.encrypted);
    return true;
  });

  return (
    <Card>
      <CardHeader className="gap-3 pb-3">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <CardTitle>Drive explorer</CardTitle>
            <CardDescription>
              Top-level folders map to private Telegram channels; split files compile seamlessly
            </CardDescription>
          </div>
          <Button
            variant="secondary"
            size="sm"
            icon={<FolderPlus className="size-3.5" />}
            onClick={() => setNewFolderOpen(true)}
            className="self-start sm:self-auto"
          >
            New folder
          </Button>
        </div>

        {/* Search + breadcrumb row */}
        <div className="flex flex-col gap-2.5 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex min-w-0 flex-wrap items-center gap-1 text-[12.5px] text-muted-foreground">
            <button
              type="button"
              onClick={() => {
                setQuery("");
                setPath("/");
              }}
              className={cn(
                "cursor-pointer rounded-md px-1.5 py-0.5 font-mono transition-colors hover:bg-muted hover:text-foreground",
                path === "/" && !query && "font-medium text-foreground"
              )}
            >
              {driveLetter}:\
            </button>
            {segments.map((seg, i) => {
              const segPath = "/" + segments.slice(0, i + 1).join("/");
              const isLast = i === segments.length - 1;
              return (
                <span key={segPath} className="inline-flex items-center gap-1">
                  <ChevronRight className="size-3 text-muted-foreground/60" />
                  <button
                    type="button"
                    onClick={() => {
                      setQuery("");
                      setPath(segPath);
                    }}
                    className={cn(
                      "cursor-pointer rounded-md px-1.5 py-0.5 transition-colors hover:bg-muted hover:text-foreground",
                      isLast && "font-medium text-foreground"
                    )}
                  >
                    {seg}
                  </button>
                </span>
              );
            })}
          </div>

          <BorderBeam
            size="line"
            colorVariant="ice"
            active={effectsMode !== "none" && (searchFocused || query.length > 0)}
            borderRadius={9}
            className="w-full rounded-[9px] sm:w-56"
          >
            <div className="relative w-full">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onFocus={() => setSearchFocused(true)}
                onBlur={() => setSearchFocused(false)}
                placeholder="Search drive..."
                aria-label="Search drive files"
                className="h-8 rounded-[9px] pl-8 pr-8 text-[12.5px]"
              />
              {query && (
                <button
                  type="button"
                  aria-label="Clear search"
                  onClick={() => setQuery("")}
                  className="absolute top-1/2 right-2 -translate-y-1/2 cursor-pointer text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              )}
            </div>
          </BorderBeam>
        </div>
        {/* HorizonX-inspired quick-filter pill bar */}
        <div className="flex flex-wrap items-center gap-1.5">
          {(
            [
              { id: "all" as FilterKind, label: "All items" },
              { id: "channels" as FilterKind, label: "Channels" },
              { id: "split" as FilterKind, label: "Split files" },
              { id: "encrypted" as FilterKind, label: "Encrypted" },
            ] as const
          ).map((chip) => {
            const active = filter === chip.id;
            return (
              <button
                key={chip.id}
                type="button"
                aria-pressed={active}
                onClick={() => setFilter(chip.id)}
                className={cn(
                  "inline-flex h-7 cursor-pointer items-center rounded-full border px-3 text-[12px] font-medium transition-[background-color,color,border-color,scale] duration-(--kn-dur-fast) ease-(--kn-ease-out) active:scale-[0.97]",
                  active
                    ? "border-primary bg-primary text-primary-foreground"
                    : "border-border bg-card text-muted-foreground hover:bg-field hover:text-foreground"
                )}
              >
                {chip.label}
              </button>
            );
          })}
        </div>
      </CardHeader>

      <CardContent className="pt-0">
        {loading ? (
          <div className="space-y-2 py-2">
            {[1, 2, 3].map((i) => (
              <div key={i} className="td-skeleton h-12 rounded-[10px]" />
            ))}
          </div>
        ) : filteredNodes.length === 0 ? (
          <Empty
            icon={query || filter !== "all" ? <Search /> : <Folder />}
            title={query ? "No matching files" : filter !== "all" ? "No items match this filter" : "This folder is empty"}
            description={
              query
                ? `Nothing in your drive matched "${query}". Try a shorter keyword.`
                : filter !== "all"
                  ? "Switch back to All items to see everything in this folder."
                  : "Create a folder to automatically spin up a private Telegram channel."
            }
            actions={
              query || filter !== "all" ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    setQuery("");
                    setFilter("all");
                  }}
                >
                  Reset filters
                </Button>
              ) : (
                <Button
                  variant="primary"
                  size="sm"
                  icon={<FolderPlus className="size-3.5" />}
                  onClick={() => setNewFolderOpen(true)}
                >
                  Create folder
                </Button>
              )
            }
          />
        ) : (
          <div className="divide-y divide-border overflow-hidden rounded-[12px] border border-border">
            {filteredNodes.map((node) => {
              const name = baseName(node.path);
              const isDir = node.type === "dir";
              const isMulti = !isDir && node.parts.length > 1;
              const isEnc = !isDir && node.parts.some((p) => p.encrypted);
              const isRootChannel = isDir && node.path.split("/").filter(Boolean).length === 1 && node.path !== "/Telegram";

              return (
                <div
                  key={node.path}
                  className="group flex items-center justify-between gap-3 bg-card px-4 py-3 transition-colors duration-(--kn-dur-fast) hover:bg-field/60"
                >
                  <button
                    type="button"
                    onClick={() => {
                      if (isDir) {
                        setQuery("");
                        setPath(node.path);
                      } else {
                        setSelectedFile(node);
                      }
                    }}
                    className="flex min-w-0 flex-1 cursor-pointer items-center gap-3 text-left"
                  >
                    <div className="flex size-8 flex-none items-center justify-center rounded-[9px] border border-border bg-field text-foreground">
                      {isDir ? <Folder className="size-4" /> : <FileIcon className="size-4 text-muted-foreground" />}
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="truncate text-[13.5px] font-medium text-foreground">
                          {name}
                        </span>
                        {isRootChannel && (
                          <Badge tone="neutral" shape="rounded">
                            Channel
                          </Badge>
                        )}
                        {isMulti && (
                          <Badge tone="info" icon={<Layers />} shape="rounded">
                            {node.parts.length} parts
                          </Badge>
                        )}
                        {isEnc && (
                          <Badge tone="success" icon={<Lock />} shape="rounded">
                            E2EE
                          </Badge>
                        )}
                      </div>
                      <div className="truncate text-[11.5px] text-muted-foreground">
                        {query ? node.path : isDir ? "Folder" : formatBytes(node.size)} ·{" "}
                        {formatRelative(node.mtime)}
                      </div>
                    </div>
                  </button>

                  <Button
                    variant="ghost"
                    size="xs"
                    aria-label={`Remove ${name}`}
                    onClick={() => void handleDelete(node)}
                    className="opacity-70 hover:text-red-500 sm:opacity-0 sm:group-hover:opacity-100"
                    icon={<Trash2 className="size-3.5" />}
                  />
                </div>
              );
            })}
          </div>
        )}

        {/* Selected multi-part file chunk inspector */}
        {selectedFile && (
          <div className="mt-3.5 rounded-[12px] border border-border bg-field/60 p-3.5">
            <div className="flex items-start justify-between gap-2">
              <div className="min-w-0">
                <div className="truncate text-[13.5px] font-semibold text-foreground">
                  {baseName(selectedFile.path)}
                </div>
                <div className="mt-0.5 text-[12px] text-muted-foreground">
                  Compiled size {formatBytes(selectedFile.size)} · {selectedFile.parts.length} Telegram message
                  {selectedFile.parts.length === 1 ? "" : "s"}
                </div>
              </div>
              <Button variant="ghost" size="xs" aria-label="Close inspector" onClick={() => setSelectedFile(null)} icon={<X className="size-3.5" />} />
            </div>
            <div className="mt-3 space-y-1.5">
              {selectedFile.parts.map((p, i) => (
                <div
                  key={`${p.msg_id}-${i}`}
                  className="flex items-center justify-between gap-2 rounded-[8px] border border-border bg-card px-3 py-1.5 font-mono text-[11.5px]"
                >
                  <span className="truncate text-foreground">
                    Part {i + 1} · msg #{p.msg_id}
                    {p.chat?.title ? ` · ${p.chat.title}` : ""}
                  </span>
                  <span className="shrink-0 text-muted-foreground tabular-nums">
                    {formatBytes(p.size)}
                  </span>
                </div>
              ))}
            </div>
          </div>
        )}
      </CardContent>

      <Dialog
        open={newFolderOpen}
        onClose={() => setNewFolderOpen(false)}
        title="Create folder"
        description={
          path === "/"
            ? "Creating a root folder automatically creates a matching private channel on your Telegram."
            : `Creating a subfolder inside ${path}.`
        }
      >
        <div className="space-y-3">
          <Input
            value={folderName}
            onChange={(e) => setFolderName(e.target.value)}
            placeholder="e.g. Client Videos"
            autoFocus
            onKeyDown={(e) => {
              if (e.key === "Enter") void handleCreateFolder();
            }}
          />
          <div className="flex justify-end gap-2">
            <Button variant="secondary" size="md" onClick={() => setNewFolderOpen(false)}>
              Cancel
            </Button>
            <Button
              variant="primary"
              size="md"
              loading={creating}
              disabled={!folderName.trim()}
              onClick={() => void handleCreateFolder()}
            >
              Create
            </Button>
          </div>
        </div>
      </Dialog>
    </Card>
  );
}
