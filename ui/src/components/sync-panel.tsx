import { Bookmark, FolderSync, MessageSquare, Radio, RotateCcw } from "lucide-react";
import { useEffect, useState } from "react";
import { api } from "../lib/bridge";
import type { DialogSummary, EngineSnapshot } from "../lib/types";
import { formatRelative } from "../lib/utils";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { SelectableCard } from "./ui/controls";
import { Empty } from "./ui/empty";
import { WaveButton } from "./ui/wave-button";

export function SyncPanel({
  snapshot,
  onChanged,
  onNotify,
}: {
  snapshot: EngineSnapshot;
  onChanged: () => void;
  onNotify: (msg: string) => void;
}) {
  const [dialogs, setDialogs] = useState<DialogSummary[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set(["self"]));
  const [syncing, setSyncing] = useState(false);

  useEffect(() => {
    void api.listDialogs().then(setDialogs);
  }, []);

  const toggle = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleSync = async () => {
    if (selected.size === 0) return;
    setSyncing(true);
    try {
      let total = 0;
      for (const id of selected) {
        total += await api.syncDialog(id);
      }
      onNotify(`Synced ${selected.size} chat(s) — imported ${total} new file(s).`);
      onChanged();
    } finally {
      setSyncing(false);
    }
  };

  return (
    <div className="space-y-6">
      <Card>
        <CardHeader className="flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <CardTitle>Import Telegram chats</CardTitle>
            <CardDescription>
              Files appear under <code className="font-mono text-[12px]">\Telegram</code> without re-uploading. Deleting in Explorer keeps originals safe.
            </CardDescription>
          </div>
          <WaveButton
            palette="ocean"
            variant="primary"
            size="md"
            loading={syncing}
            disabled={selected.size === 0}
            icon={<FolderSync className="size-4" />}
            onClick={() => void handleSync()}
          >
            Sync selected ({selected.size})
          </WaveButton>
        </CardHeader>
        <CardContent>
          <div className="grid gap-2.5 sm:grid-cols-2">
            {dialogs.map((d) => {
              const Icon =
                d.chat.type === "selfchat"
                  ? Bookmark
                  : d.chat.type === "channel"
                    ? Radio
                    : MessageSquare;
              return (
                <SelectableCard
                  key={d.chat.id}
                  multi
                  selected={selected.has(d.chat.id)}
                  onClick={() => toggle(d.chat.id)}
                  icon={<Icon />}
                  title={d.title}
                  description={`${d.media_count_hint} media items · ${formatRelative(d.last_message_at)}`}
                />
              );
            })}
          </div>
          <div className="mt-3 text-[12px] text-muted-foreground">
            Last 3-way index merge: {formatRelative(snapshot.last_sync_at_ms)}
          </div>
        </CardContent>
      </Card>

      {/* Detached private channel recovery */}
      <Card>
        <CardHeader className="flex-row items-center justify-between gap-2">
          <div>
            <CardTitle>Detached channels</CardTitle>
            <CardDescription>
              Removing a root folder detaches it safely — its Telegram channel and files stay untouched
            </CardDescription>
          </div>
          <Badge tone="neutral">{snapshot.detached_channels.length}</Badge>
        </CardHeader>
        <CardContent>
          {snapshot.detached_channels.length === 0 ? (
            <Empty
              icon={<Radio />}
              title="All channels are mounted"
              description="Whenever you delete a top-level folder in Explorer, it appears here so you can bring it back anytime."
            />
          ) : (
            <div className="space-y-2.5">
              {snapshot.detached_channels.map((ch) => (
                <div
                  key={ch.path}
                  className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-border bg-field/60 p-3.5"
                >
                  <div className="min-w-0">
                    <div className="truncate text-[13.5px] font-medium text-foreground">
                      {ch.title}
                    </div>
                    <div className="font-mono text-[11.5px] text-muted-foreground">
                      {ch.path} · detached {formatRelative(ch.updated_at)}
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="sm"
                    icon={<RotateCcw className="size-3.5" />}
                    onClick={async () => {
                      await api.restoreChannel(ch.path);
                      onNotify(`Restored channel folder ${ch.path}`);
                      onChanged();
                    }}
                  >
                    Restore
                  </Button>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
