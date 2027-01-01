import { RotateCcw } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Empty } from "@/knowns/ui/empty";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { api, messageOf } from "@/lib/api";
import { baseName, bytes, dateTime } from "@/lib/format";
import { useSnap } from "@/lib/store";
import type { FileNode } from "@/lib/types";
import { useAction } from "./common";

/** What a file was before it was saved again. Using one keeps the current content as a version too. */
export function VersionsDialog({ driveId, file, onClose }: { driveId: string; file: FileNode | null; onClose: () => void }) {
  const rev = useSnap((s) => s.index_rev);
  const [list, setList] = useState<FileNode[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useAction();
  useEffect(() => {
    if (!file) return;
    let current = true;
    setError(null);
    api.listVersions(driveId, file.path).then(
      (l) => current && setList(l),
      (e) => current && setError(messageOf(e)),
    );
    return () => void (current = false);
  }, [driveId, file, rev]);
  useEffect(() => setList(null), [file]);

  return (
    <Dialog
      open={file !== null}
      onOpenChange={onClose}
      size="sm"
      title="Older versions"
      description={file ? `Of “${baseName(file.path)}”. They are kept for 30 days.` : undefined}
      bodyClassName="px-0 pt-2 pb-3"
      sheet
    >
      {error ? (
        <div className="px-5 pb-2">
          <Alert tone="danger">{error}</Alert>
        </div>
      ) : !list ? (
        <div className="px-5">
          <SkeletonList rows={2} label="Loading versions" />
        </div>
      ) : list.length === 0 ? (
        <Empty size="sm" title="No older versions" description="When the file is saved again, the old content appears here." />
      ) : (
        <ul className="max-h-[50vh] overflow-y-auto">
          {list.map((v) => (
            <li key={v.path} className="flex items-center gap-3 border-t px-5 py-2.5 first:border-t-0">
              <div className="min-w-0 flex-1">
                <div className="truncate text-[13.5px] font-medium tabular-nums">{dateTime(v.mtime)}</div>
                <div className="text-[12.5px] text-muted-foreground tabular-nums">{bytes(v.size)}</div>
              </div>
              <Button
                size="sm"
                variant="secondary"
                icon={<RotateCcw />}
                loading={busy === v.path}
                onClick={() => void run(v.path, () => api.restore(driveId, v.path), "The older version is back").then((r) => r && onClose())}
              >
                Use this
              </Button>
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}
