import { Check, ChevronDown, CircleAlert, Pause, Play, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Fold } from "@/knowns/lib/motion";
import { Button } from "@/knowns/ui/button";
import { Progress, ProgressCircle } from "@/knowns/ui/progress";
import { api } from "@/lib/api";
import { bytes, plural, remaining, speed } from "@/lib/format";
import { useNav } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import type { QueueItem } from "@/lib/types";
import { useAction } from "./common";
import { FileIcon } from "./media-tiles";

const ROWS = 6;

function State({ item: q, paused }: { item: QueueItem; paused: boolean }) {
  if (q.status === "blocked" || q.status === "conflict") {
    return <CircleAlert className="size-4 flex-none text-red-500" aria-label="Needs attention" />;
  }
  if (q.status === "uploading") {
    return <ProgressCircle size={20} aria-label={`Upload of ${q.file_name}`} value={q.done_bytes} max={Math.max(1, q.total_bytes)} />;
  }
  return <span className="text-[12px] text-muted-foreground">{paused ? "Paused" : "Waiting"}</span>;
}

/** There the open panel would cover the page. */
const small = () => innerWidth < 768 || innerHeight < 560;

/** Uploads at a glance on every page, like a small window in the corner. */
export function UploadPanel() {
  const { page, go } = useNav();
  const queue = useSnap((s) => s.queue.filter((q) => q.status !== "done"));
  const adding = useSnap((s) => s.adding);
  const paused = useSnap((s) => s.paused);
  const bps = useSnap((s) => s.telemetry.upload_bps);
  const finished = useSnap((s) => s.telemetry.completed.filter((t) => t.kind === "upload").map((t) => t.finished_at_ms));
  const { run } = useAction();
  const [folded, setFolded] = useState(small);
  const root = useRef<HTMLElement>(null);
  const [hidden, setHidden] = useState(false);
  useEffect(() => {
    const fit = () => small() && setFolded(true);
    addEventListener("resize", fit);
    return () => removeEventListener("resize", fit);
  }, []);
  const busy = queue.length > 0 || adding !== null;
  // When this round of uploads began, to count what is done. Null while the panel is not shown.
  const [since, setSince] = useState<number | null>(null);
  useEffect(() => {
    if (busy && since === null) {
      setSince(Date.now());
      setHidden(false);
    }
  }, [busy, since]);

  const done = since === null ? 0 : finished.filter((t) => t >= since).length;
  // A single small save in Explorer needs no window of its own: wait until it takes longer.
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!busy) return setLate(false);
    const t = setTimeout(() => setLate(true), 1500);
    return () => clearTimeout(t);
  }, [busy]);
  const seen = useRef(false);
  if (late || adding) seen.current = true;
  if (since === null) seen.current = false;

  const shown = since !== null && seen.current && !hidden && page !== "activity" && (busy || done > 0);
  useEffect(() => {
    // The page and the round button keep clear of the panel, however high it is at the moment.
    const say = (px: number) => document.documentElement.style.setProperty("--upload-panel", `${px}px`);
    const el = root.current;
    if (!shown || !el) return say(0);
    const o = new ResizeObserver(() => say(el.offsetHeight + 4));
    o.observe(el);
    return () => o.disconnect();
  }, [shown]);
  useEffect(() => {
    if (busy || since === null) return;
    const t = setTimeout(() => setSince(null), 8000);
    return () => clearTimeout(t);
  }, [busy, since]);
  if (!shown) return null;

  const left = queue.reduce((n, q) => n + (q.status === "conflict" ? 0 : q.total_bytes - q.done_bytes), 0);
  const order = { uploading: 0, blocked: 1, conflict: 1, retrywait: 2, queued: 3, done: 4 };
  const rows = [...queue].sort((a, b) => order[a.status] - order[b.status]).slice(0, ROWS);
  const title = adding
    ? `Adding ${plural(adding.files_total, "file")}`
    : queue.length
      ? paused
        ? `${plural(queue.length, "upload")} paused`
        : `Uploading ${plural(queue.length, "file")}`
      : `${plural(done, "upload")} finished`;
  const below = adding
    ? `${adding.files_done} of ${adding.files_total} read from this PC`
    : queue.length
      ? [`${bytes(left)} left`, bps > 0 && speed(bps), remaining(left, bps)].filter(Boolean).join(" · ")
      : "Everything is on Telegram";

  return (
    <section
      ref={root}
      aria-label="Uploads"
      className="fixed right-4 bottom-[84px] z-30 max-h-[calc(100dvh-100px)] w-[min(348px,calc(100vw-32px))] overflow-x-hidden overflow-y-auto rounded-2xl border bg-popover shadow-lg md:right-5 md:bottom-5"
    >
      <div className="flex items-center gap-1 py-2 pr-2 pl-4">
        <div className="min-w-0 flex-1" role="status">
          <div className="truncate text-[13.5px] font-medium">{title}</div>
          <div className="truncate text-[12px] text-muted-foreground tabular-nums">{below}</div>
        </div>
        {queue.length > 0 && (
          <Button
            size="sm"
            variant="ghost"
            icon={paused ? <Play /> : <Pause />}
            aria-label={paused ? "Continue uploads" : "Pause uploads"}
            onClick={() => void run("pause", () => api.pauseUploads(!paused))}
          />
        )}
        <Button
          size="sm"
          variant="ghost"
          icon={<ChevronDown className={cn("transition-transform duration-(--kn-dur)", folded && "rotate-180")} />}
          aria-expanded={!folded}
          aria-label={folded ? "Show files" : "Hide files"}
          onClick={() => setFolded(!folded)}
        />
        {!adding && <Button size="sm" variant="ghost" icon={<X />} aria-label="Close" onClick={() => setHidden(true)} />}
      </div>
      <Fold open={!folded}>
        {adding && (
          <div className="flex items-center gap-3 border-t px-4 py-3">
            <div className="min-w-0 flex-1">
              <div className="mb-1.5 truncate text-[12.5px]">{adding.name}</div>
              <Progress size="sm" valueLabel="none" aria-label="Reading files" value={adding.bytes_done} max={Math.max(1, adding.bytes_total)} />
            </div>
            <Button size="sm" variant="secondary" onClick={() => void run("stop", api.cancelAdding)}>
              Stop
            </Button>
          </div>
        )}
        {rows.length > 0 ? (
          <ul className="border-t py-1">
            {rows.map((q) => (
              <li key={q.id} className="flex h-10 items-center gap-2.5 px-4">
                <FileIcon name={q.file_name} small />
                <span className="min-w-0 flex-1 truncate text-[13px]" title={q.path}>
                  {q.file_name}
                </span>
                <State item={q} paused={paused} />
              </li>
            ))}
          </ul>
        ) : (
          !adding && (
            <div className="flex items-center gap-2.5 border-t px-4 py-3 text-[13px]">
              <Check className="size-4 text-emerald-500" />
              Done
            </div>
          )
        )}
        <button
          type="button"
          onClick={() => go("activity")}
          className={cn("w-full border-t px-4 py-2 text-left text-[12.5px] text-muted-foreground hover:bg-muted/50 hover:text-foreground", focusRing, "-outline-offset-2")}
        >
          {queue.length > ROWS ? `Show all ${queue.length} in Activity` : "Open Activity"}
        </button>
      </Fold>
    </section>
  );
}
