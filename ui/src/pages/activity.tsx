import { ArrowDownToLine, ArrowUpToLine, Check, Pause, Play, RotateCw, X } from "lucide-react";
import { useState } from "react";
import { cn } from "@/knowns/lib/utils";
import { RowShell, useMotionList } from "@/knowns/lib/motion";
import { Alert } from "@/knowns/ui/alert";
import { Badge, type BadgeTone } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Chart } from "@/knowns/ui/chart/chart";
import { Empty } from "@/knowns/ui/empty";
import { Progress } from "@/knowns/ui/progress";
import { SegmentedControl } from "@/knowns/ui/segmented-control";
import { PageHeader, useAction, useConfirm } from "@/components/common";
import { FileIcon } from "@/components/media-tiles";
import { api } from "@/lib/api";
import { age, ago, bytes, plural, remaining, speed, waitFor } from "@/lib/format";
import { useSnap } from "@/lib/store";
import type { QueueItem, QueueStatus } from "@/lib/types";

const LOOK: Record<QueueStatus, { label: string; tone: BadgeTone; line: string }> = {
  uploading: { label: "Uploading", tone: "info", line: "text-upload" },
  queued: { label: "Waiting", tone: "neutral", line: "text-muted-foreground/60" },
  retrywait: { label: "Trying again", tone: "warning", line: "text-amber-500" },
  blocked: { label: "Stopped", tone: "danger", line: "text-red-500" },
  conflict: { label: "Two versions", tone: "warning", line: "text-violet-500" },
  done: { label: "On Telegram", tone: "success", line: "text-emerald-500" },
};

/** One file as a branch that leaves the drive's line and joins it again once it is on Telegram. */
function Branch({ status }: { status: QueueStatus }) {
  const joins = status === "uploading" || status === "done";
  return (
    <svg aria-hidden="true" viewBox="0 0 44 72" preserveAspectRatio="none" className={cn("w-11 flex-none self-stretch", LOOK[status].line)}>
      <path d="M12 0V72" className="stroke-border" strokeWidth="2" fill="none" vectorEffect="non-scaling-stroke" />
      <g fill="none" stroke="currentColor" strokeWidth="2" vectorEffect="non-scaling-stroke">
        <path d="M12 6C12 20 30 16 30 36" className={status === "uploading" ? "td-flow" : undefined} />
        <path
          d="M30 36C30 56 12 52 12 66"
          className={status === "uploading" ? "td-flow" : undefined}
          strokeDasharray={joins ? undefined : "2 5"}
          opacity={joins ? 1 : 0.55}
        />
      </g>
      <circle cx="30" cy="36" r="5" className="fill-card" stroke="currentColor" strokeWidth="2.5" />
      {status !== "queued" && <circle cx="30" cy="36" r="2" fill="currentColor" />}
    </svg>
  );
}

function detail(q: QueueItem): string {
  if (q.status === "uploading") {
    const parts = q.total_parts > 1 ? `Part ${Math.min(q.current_part + 1, q.total_parts)} of ${q.total_parts}` : null;
    return [`${bytes(q.done_bytes)} of ${bytes(q.total_bytes)}`, parts, q.speed_bps > 0 && speed(q.speed_bps), remaining(q.total_bytes - q.done_bytes, q.speed_bps)]
      .filter(Boolean)
      .join(" · ");
  }
  if (q.status === "conflict") return "Changed on two PCs at the same time. Which one do you want to keep?";
  const wait = q.retry_at_ms ? Math.ceil((q.retry_at_ms - Date.now()) / 1000) : 0;
  return [bytes(q.total_bytes), q.detail, q.status === "retrywait" && wait > 0 && `next try in ${waitFor(wait)}`].filter(Boolean).join(" · ");
}

function Row({ item: q, showDrive }: { item: QueueItem; showDrive: boolean }) {
  const { busy, run } = useAction();
  const ask = useConfirm();
  const cancel = async () => {
    const ok = await ask({
      title: `Cancel the upload of “${q.file_name}”?`,
      description: "The file is removed from the drive, because it is not on Telegram yet.",
      confirm: "Cancel upload",
      danger: true,
    });
    if (ok) await run("cancel", () => api.cancelUpload(q.drive_id, q.id));
  };
  const resolve = (choice: "keep-both" | "keep-newer" | "keep-older") => void run(choice, () => api.resolveConflict(q.drive_id, q.id, choice));
  const failed = q.status === "blocked" || q.status === "retrywait";

  return (
    <div className="flex items-center gap-1 pr-4 pl-3">
      <Branch status={q.status} />
      <div className="min-w-0 flex-1 py-3.5">
        <div className="flex items-center gap-2.5">
          <span className="truncate text-[13.5px] font-medium" title={q.path}>
            {q.file_name}
          </span>
          {showDrive && <span className="text-[12px] text-muted-foreground">{q.drive_letter}:</span>}
          <Badge tone={LOOK[q.status].tone} className="ml-auto">
            {LOOK[q.status].label}
          </Badge>
        </div>
        <p className="mt-0.5 text-[12.5px] text-muted-foreground tabular-nums">{detail(q)}</p>
        {q.status === "uploading" && (
          <Progress
            className="mt-2"
            size="sm"
            valueLabel="none"
            aria-label={`Upload of ${q.file_name}`}
            value={q.done_bytes}
            max={Math.max(1, q.total_bytes)}
          />
        )}
        {q.status === "conflict" && (
          <div className="mt-2.5 flex flex-wrap gap-2">
            <Button size="sm" loading={busy === "keep-both"} onClick={() => resolve("keep-both")}>
              Keep both
            </Button>
            <Button size="sm" variant="secondary" loading={busy === "keep-newer"} onClick={() => resolve("keep-newer")}>
              Keep the newer
            </Button>
            <Button size="sm" variant="secondary" loading={busy === "keep-older"} onClick={() => resolve("keep-older")}>
              Keep the older
            </Button>
          </div>
        )}
      </div>
      {q.status !== "conflict" && q.status !== "done" && (
        <div className="flex flex-none">
          {failed && (
            <Button
              size="sm"
              variant="ghost"
              icon={<RotateCw />}
              aria-label={`Try ${q.file_name} again now`}
              onClick={() => void run("retry", () => api.retryUploads(q.drive_id, q.id))}
            />
          )}
          <Button size="sm" variant="ghost" icon={<X />} aria-label={`Cancel ${q.file_name}`} loading={busy === "cancel"} onClick={() => void cancel()} />
        </div>
      )}
    </div>
  );
}

const LIMIT = 50;

function Queue() {
  const queue = useSnap((s) => s.queue.filter((q) => q.status !== "done"));
  const several = useSnap((s) => s.config.drives.length > 1);
  const [all, setAll] = useState(false);
  const rows = useMotionList(all ? queue : queue.slice(0, LIMIT), (q) => q.id);
  const paused = useSnap((s) => s.paused);
  const { busy, run } = useAction();
  const left = queue.reduce((n, q) => n + (q.status === "conflict" ? 0 : q.total_bytes - q.done_bytes), 0);
  const stuck = queue.some((q) => q.status === "blocked" || q.status === "retrywait");

  if (rows.length === 0) {
    return (
      <Card>
        <Empty
          icon={<Check />}
          title="Everything is on Telegram"
          description="Files you save on a drive appear here while they are uploaded."
        />
      </Card>
    );
  }
  return (
    <Card className="overflow-hidden">
      <div className="flex items-center gap-3 border-b px-5 py-3.5">
        <div className="min-w-0 flex-1">
          <h2 className="text-[14.5px] font-semibold tracking-tight">
            {plural(queue.length, "file")} {paused ? "paused" : "on the way"}
          </h2>
          <p className="mt-0.5 text-[12.5px] text-muted-foreground tabular-nums">{bytes(left)} left</p>
        </div>
        <Button
          size="sm"
          variant="secondary"
          icon={paused ? <Play /> : <Pause />}
          loading={busy === "pause"}
          onClick={() => void run("pause", () => api.pauseUploads(!paused))}
        >
          {paused ? "Continue" : "Pause"}
        </Button>
        {stuck && (
          <Button size="sm" variant="secondary" icon={<RotateCw />} loading={busy === "all"} onClick={() => void run("all", () => api.retryUploads())}>
            Try all again
          </Button>
        )}
      </div>
      <ul className="max-h-[560px] overflow-y-auto">
        {rows.map((r) => (
          <RowShell key={r.key} row={r}>
            <Row item={r.item} showDrive={several} />
          </RowShell>
        ))}
      </ul>
      {!all && queue.length > LIMIT && (
        <div className="border-t p-2 text-center">
          <Button size="sm" variant="ghost" onClick={() => setAll(true)}>
            Show {queue.length - LIMIT} more
          </Button>
        </div>
      )}
      <div className="flex items-center gap-2 border-t bg-muted/30 px-5 py-2.5 pl-[22px] text-[12.5px] text-muted-foreground">
        <span aria-hidden="true" className="mr-4 ml-[-3px] size-2.5 rounded-full border-2 border-emerald-500 bg-card" />
        Telegram
      </div>
    </Card>
  );
}

/** Files that are being read from Telegram: copied to this PC, opened or played. */
function Downloads() {
  const active = useSnap((s) => s.telemetry.active.filter((t) => t.kind === "download"));
  const rows = useMotionList(active, (t) => t.id);
  if (rows.length === 0) return null;
  return (
    <Card className="overflow-hidden">
      <div className="flex items-baseline gap-3 px-5 py-3.5">
        <h2 className="text-[14.5px] font-semibold tracking-tight">Coming from Telegram</h2>
        <span className="text-[12.5px] text-muted-foreground">Copied, opened or played</span>
      </div>
      <ul className="max-h-[420px] overflow-y-auto">
        {rows.map((r) => (
          <RowShell key={r.key} row={r}>
            <div className="flex items-center gap-3 border-t px-5 py-3">
              <FileIcon name={r.item.name} />
              <div className="min-w-0 flex-1">
                <div className="truncate text-[13.5px] font-medium" title={r.item.path}>
                  {r.item.name}
                </div>
                <p className="mt-0.5 truncate text-[12.5px] text-muted-foreground tabular-nums">
                  {[
                    `${bytes(r.item.done_bytes)} of ${bytes(r.item.total_bytes)}`,
                    r.item.speed_bps > 0 && speed(r.item.speed_bps),
                    remaining(r.item.total_bytes - r.item.done_bytes, r.item.speed_bps),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </p>
                <Progress
                  className="mt-2"
                  size="sm"
                  valueLabel="none"
                  aria-label={`Download of ${r.item.name}`}
                  value={r.item.done_bytes}
                  max={Math.max(1, r.item.total_bytes)}
                />
              </div>
            </div>
          </RowShell>
        ))}
      </ul>
    </Card>
  );
}

function Speed() {
  const history = useSnap((s) => s.telemetry.history);
  const [up, down] = [useSnap((s) => s.telemetry.upload_bps), useSnap((s) => s.telemetry.download_bps)];
  return (
    <Card className="px-5 pt-4 pb-3">
      <div className="mb-3 flex flex-wrap items-baseline gap-x-5 gap-y-1">
        <h2 className="mr-auto text-[14.5px] font-semibold tracking-tight">Speed</h2>
        <span className="flex items-center gap-1.5 text-[13px] tabular-nums">
          <ArrowUpToLine className="size-3.5 text-upload" aria-label="Upload" />
          {speed(up)}
        </span>
        <span className="flex items-center gap-1.5 text-[13px] tabular-nums">
          <ArrowDownToLine className="size-3.5 text-download" aria-label="Download" />
          {speed(down)}
        </span>
      </div>
      {history.length > 1 ? (
        <Chart
          type="area"
          curve="smooth"
          height={180}
          legend={false}
          endDot
          label="Speed during the last minute"
          data={history.map((p) => ({ t: String(p.ts_ms), up: p.upload_bps, down: p.download_bps }))}
          x="t"
          formatX={age(history)}
          series={[
            { key: "up", label: "Upload", color: "var(--upload)" },
            { key: "down", label: "Download", color: "var(--download)" },
          ]}
          format={speed}
        />
      ) : (
        <div className="grid h-[180px] place-items-center text-[12.5px] text-muted-foreground">Measuring</div>
      )}
    </Card>
  );
}

function Done() {
  const all = useSnap((s) => s.telemetry.completed);
  const [kind, setKind] = useState("all");
  if (all.length === 0) return null;
  const done = all.filter((t) => kind === "all" || t.kind === kind);
  return (
    <Card className="overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-5 py-3">
        <h2 className="text-[14.5px] font-semibold tracking-tight">Recently finished</h2>
        <SegmentedControl
          aria-label="Show"
          size="sm"
          value={kind}
          onValueChange={setKind}
          options={[
            { value: "all", label: "All" },
            { value: "upload", label: "Uploads" },
            { value: "download", label: "Downloads" },
          ]}
        />
      </div>
      {done.length === 0 && <p className="border-t px-5 py-4 text-[12.5px] text-muted-foreground">Nothing yet.</p>}
      <ul className="max-h-[420px] overflow-y-auto">
        {done.map((t) => (
          <li key={t.id} className="flex items-center gap-3 border-t px-5 py-2.5">
            <FileIcon name={t.name} />
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13.5px] font-medium" title={t.path}>
                {t.name}
              </div>
              <div className="truncate text-[12.5px] text-muted-foreground tabular-nums">
                {t.kind === "upload" ? "Uploaded" : "Downloaded"} · {bytes(t.total_bytes)}
                {t.duration_ms > 0 && ` · ${speed((t.total_bytes / t.duration_ms) * 1000)}`}
              </div>
            </div>
            <span className="text-[12.5px] whitespace-nowrap text-muted-foreground">{ago(t.finished_at_ms)}</span>
          </li>
        ))}
      </ul>
    </Card>
  );
}

export function ActivityPage() {
  const wait = useSnap((s) => s.flood_wait_seconds);
  return (
    <>
      <PageHeader title="Activity" />
      <div className="grid grid-cols-[minmax(0,1fr)] gap-5">
        {wait > 0 && (
          <Alert tone="warning" title={`Telegram asks to wait ${waitFor(wait)}`}>
            Uploads continue on their own afterwards.
          </Alert>
        )}
        <Queue />
        <Downloads />
        <Speed />
        <Done />
      </div>
    </>
  );
}
