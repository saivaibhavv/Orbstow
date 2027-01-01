import { FileText, Folder, History, Layers, type LucideIcon } from "lucide-react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Select } from "@/knowns/ui/select";
import { baseName } from "@/lib/format";
import type { FileNode } from "@/lib/types";
import { kindOf, KINDS } from "./media-tiles";

export type TrashOrder = "deleted" | "name" | "size";

const nameOf = (n: FileNode) => baseName(n.trashed_from ?? n.path);
const isPdf = (n: FileNode) => /\.pdf$/i.test(nameOf(n));
const isFile = (n: FileNode) => n.type === "file";

const FILTERS: { id: string; label: string; icon: LucideIcon; test: (n: FileNode) => boolean }[] = [
  { id: "all", label: "All", icon: Layers, test: () => true },
  { id: "folders", label: "Folders", icon: Folder, test: (n) => !isFile(n) },
  { id: "pdf", label: "PDF", icon: FileText, test: (n) => isFile(n) && isPdf(n) },
  ...Object.entries(KINDS).map(([id, kind]) => ({
    id,
    label: kind.label,
    icon: kind.icon,
    test: (n: FileNode) => isFile(n) && !isPdf(n) && kindOf(nameOf(n)) === kind,
  })),
  { id: "versions", label: "Older versions", icon: History, test: (n) => !!n.replaced },
];

export function matching(nodes: FileNode[], only: string, term: string) {
  const f = FILTERS.find((x) => x.id === only) ?? FILTERS[0]!;
  const t = term.toLowerCase();
  return nodes.filter((n) => f.test(n) && nameOf(n).toLowerCase().includes(t));
}

export const inOrder = (nodes: FileNode[], order: TrashOrder) =>
  [...nodes].sort((a, b) =>
    order === "name"
      ? nameOf(a).localeCompare(nameOf(b), undefined, { numeric: true })
      : order === "size"
        ? b.size - a.size
        : (b.trashed_at ?? 0) - (a.trashed_at ?? 0),
  );

/** One button for every kind that is in the Trash, and the order of the list. */
export function TrashFilters({
  nodes,
  only,
  onOnly,
  order,
  onOrder,
}: {
  nodes: FileNode[];
  only: string;
  onOnly: (id: string) => void;
  order: TrashOrder;
  onOrder: (o: TrashOrder) => void;
}) {
  const shown = FILTERS.map((f) => ({ ...f, count: nodes.filter(f.test).length })).filter((f) => f.count > 0 || f.id === only);
  return (
    <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2.5 border-b px-4 py-3">
      <div role="group" aria-label="Kinds" className="flex min-w-0 flex-1 basis-[300px] flex-wrap gap-1.5">
        {shown.map((f) => (
          <button
            key={f.id}
            type="button"
            aria-pressed={only === f.id}
            onClick={() => onOnly(only === f.id ? "all" : f.id)}
            className={cn(
              "flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-[12.5px] font-medium transition-colors duration-(--kn-dur-fast)",
              focusRing,
              only === f.id ? "border-transparent bg-primary text-primary-foreground" : "bg-field hover:border-muted-foreground/50",
            )}
          >
            <f.icon className="size-3.5" aria-hidden="true" />
            {f.label}
            <span className={cn("tabular-nums", only === f.id ? "opacity-70" : "text-muted-foreground")}>{f.count}</span>
          </button>
        ))}
      </div>
      <div className="w-[148px] flex-none">
        <Select
        aria-label="Order"
        size="sm"
        value={order}
        onChange={(e) => onOrder(e.target.value as TrashOrder)}
        options={[
          { value: "deleted", label: "Last deleted" },
          { value: "name", label: "Name" },
          { value: "size", label: "Largest" },
        ]}
      />
      </div>
    </div>
  );
}
