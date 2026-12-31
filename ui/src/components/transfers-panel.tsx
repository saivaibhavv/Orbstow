import {
  AlertCircle,
  ArrowDownToLine,
  ArrowUpFromLine,
  CheckCircle2,
  X,
} from "lucide-react";
import { api } from "../lib/bridge";
import type { EngineSnapshot } from "../lib/types";
import { formatBytes, formatRelative, formatSpeed } from "../lib/utils";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { ProgressBar } from "./ui/controls";
import { Empty } from "./ui/empty";
import { UploadMergeQueue } from "./upload-merge-queue";

export function TransfersPanel({
  snapshot,
  onChanged,
  onNotify,
}: {
  snapshot: EngineSnapshot;
  onChanged: () => void;
  onNotify: (msg: string) => void;
}) {
  const { active, failed, completed } = snapshot.telemetry;

  return (
    <div className="space-y-6">
      <UploadMergeQueue
        items={snapshot.merge_queue}
        onChanged={onChanged}
        onNotify={onNotify}
      />

      {/* Active transfers */}
      <Card>
        <CardHeader className="flex-row items-center justify-between gap-2">
          <div>
            <CardTitle>Active transfers</CardTitle>
            <CardDescription>
              Large files stream in chunks and reassemble transparently on read
            </CardDescription>
          </div>
          <Badge tone={active.length > 0 ? "info" : "neutral"} dot={active.length > 0} pulse={active.length > 0}>
            {active.length} active
          </Badge>
        </CardHeader>
        <CardContent>
          {active.length === 0 ? (
            <Empty
              icon={<ArrowUpFromLine />}
              title="No active transfers"
              description="Copy files into your mounted drive in Windows Explorer to see live chunked uploads here."
            />
          ) : (
            <div className="space-y-3">
              {active.map((tx) => {
                const pct = Math.min(100, Math.round((tx.done_bytes / Math.max(1, tx.total_bytes)) * 100));
                const isUp = tx.kind === "upload";
                return (
                  <div
                    key={tx.id}
                    className="rounded-[12px] border border-border bg-field/60 p-3.5"
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="flex min-w-0 items-center gap-2.5">
                        <div className="flex size-8 flex-none items-center justify-center rounded-[9px] border border-border bg-card">
                          {isUp ? (
                            <ArrowUpFromLine className="size-4 text-sky-500" />
                          ) : (
                            <ArrowDownToLine className="size-4 text-emerald-500" />
                          )}
                        </div>
                        <div className="min-w-0">
                          <div className="truncate text-[13.5px] font-medium text-foreground">
                            {tx.name}
                          </div>
                          <div className="text-[11.5px] text-muted-foreground tabular-nums">
                            Part {tx.current_part}/{tx.total_parts} ·{" "}
                            {tx.channel ? `#${tx.channel} · ` : ""}
                            {formatSpeed(tx.speed_bps)}
                          </div>
                        </div>
                      </div>
                      <Button
                        variant="ghost"
                        size="xs"
                        aria-label={`Cancel ${tx.name}`}
                        icon={<X className="size-3.5" />}
                        onClick={async () => {
                          await api.cancelTransfer(tx.id);
                          onChanged();
                        }}
                      />
                    </div>
                    <div className="mt-3 space-y-1.5">
                      <ProgressBar value={pct} tone={isUp ? "sky" : "emerald"} />
                      <div className="flex justify-between font-mono text-[11px] text-muted-foreground tabular-nums">
                        <span>
                          {formatBytes(tx.done_bytes)} / {formatBytes(tx.total_bytes)}
                        </span>
                        <span>{pct}%</span>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Failed uploads */}
      {failed.length > 0 && (
        <Card>
          <CardHeader>
            <CardTitle>Needs attention</CardTitle>
            <CardDescription>Transfers that paused or failed during upload</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2.5">
            {failed.map((f) => (
              <div
                key={f.id}
                className="flex items-start justify-between gap-3 rounded-[12px] border border-border bg-card p-3.5"
              >
                <div className="flex min-w-0 gap-2.5">
                  <AlertCircle className="mt-0.5 size-4 flex-none text-red-500" />
                  <div className="min-w-0">
                    <div className="truncate text-[13.5px] font-medium text-foreground">{f.name}</div>
                    <div className="text-[12px] text-muted-foreground">{f.error}</div>
                    <div className="mt-0.5 font-mono text-[11px] text-muted-foreground">
                      {formatBytes(f.done_bytes)} sent · {formatRelative(f.at_ms)}
                    </div>
                  </div>
                </div>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={async () => {
                    await api.dismissFailure(f.id);
                    onChanged();
                  }}
                >
                  Dismiss
                </Button>
              </div>
            ))}
          </CardContent>
        </Card>
      )}

      {/* Completed */}
      <Card>
        <CardHeader>
          <CardTitle>Completed recently</CardTitle>
          <CardDescription>Verified transfers indexed into your drive</CardDescription>
        </CardHeader>
        <CardContent>
          {completed.length === 0 ? (
            <div className="py-6 text-center text-[13px] text-muted-foreground">
              No completed transfers yet
            </div>
          ) : (
            <div className="divide-y divide-border overflow-hidden rounded-[12px] border border-border">
              {completed.map((c) => (
                <div key={c.id} className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                  <div className="flex min-w-0 items-center gap-2.5">
                    <CheckCircle2 className="size-4 flex-none text-emerald-500" />
                    <div className="min-w-0">
                      <div className="truncate text-[13.5px] font-medium text-foreground">
                        {c.name}
                      </div>
                      <div className="text-[11.5px] text-muted-foreground">
                        {formatBytes(c.total_bytes)} · {c.parts} part{c.parts === 1 ? "" : "s"} ·{" "}
                        {formatRelative(c.finished_at_ms)}
                      </div>
                    </div>
                  </div>
                  <Badge tone="neutral" shape="rounded">
                    {c.kind === "upload" ? "Up" : "Down"}
                  </Badge>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
