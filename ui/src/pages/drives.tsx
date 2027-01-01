import { ChevronDown, CloudDownload, ExternalLink, FolderOpen, Plus, Undo2 } from "lucide-react";
import { useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Chart } from "@/knowns/ui/chart/chart";
import { Empty } from "@/knowns/ui/empty";
import { PageHeader, useAction } from "@/components/common";
import { DriveHero } from "@/components/drive-hero";
import { DriveList } from "@/components/drive-list";
import { FolderBackup } from "@/components/folder-backup";
import { MediaTiles } from "@/components/media-tiles";
import { api } from "@/lib/api";
import { age, bytes, plural, waitFor } from "@/lib/format";
import { useNav } from "@/lib/nav";
import { useActiveDrive, useSnap } from "@/lib/store";

function ResponseTime() {
  const history = useSnap((s) => s.telemetry.history);
  const now = useSnap((s) => s.telemetry.latency_ms);
  const data = history.filter((p) => p.latency_ms > 0).slice(-40);
  return (
    <Card className="overflow-hidden px-5 pt-4 pb-3">
      <div className="mb-3 flex items-baseline justify-between gap-3">
        <h2 className="text-[14.5px] font-semibold tracking-tight">Response time</h2>
        <span className="text-[13px] text-muted-foreground tabular-nums">{now === null ? "" : `${now} ms`}</span>
      </div>
      {data.length > 1 ? (
        <Chart
          type="bar"
          height={150}
          slots={40}
          legend={false}
          label="Response time of Telegram during the last minute"
          data={data.map((p) => ({ t: String(p.ts_ms), ms: p.latency_ms }))}
          x="t"
          formatX={age(data)}
          series={[{ key: "ms", label: "Response time", color: "var(--chart-2)" }]}
          format={(n: number) => `${n < 10 ? +n.toFixed(1) : Math.round(n)} ms`}
        />
      ) : (
        <div className="grid h-[150px] place-items-center text-[12.5px] text-muted-foreground">Measuring</div>
      )}
    </Card>
  );
}

const CHANNELS = 3;

function Channels({ driveId }: { driveId: string }) {
  const channels = useSnap((s) => [...s.channels].sort((a, b) => a.folder.localeCompare(b.folder)));
  const { busy, run } = useAction();
  const [all, setAll] = useState(false);
  const shown = all ? channels : channels.slice(0, CHANNELS);
  return (
    <Card className="flex min-h-[217px] flex-col overflow-hidden">
      <h2 className="px-5 pt-4 pb-3 text-[14.5px] font-semibold tracking-tight">On Telegram</h2>
      {channels.length === 0 ? (
        <p className="px-5 pb-5 text-[12.5px] leading-relaxed text-muted-foreground">
          Each folder at the top of the drive gets its own private channel. They are listed here.
        </p>
      ) : (
        <ul className={all ? "max-h-[440px] overflow-y-auto" : undefined}>
          {shown.map((c) => (
            <li key={c.folder} className="flex items-center gap-3 border-t px-5 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="truncate text-[13px] font-medium">{c.folder === "/" ? "Files outside folders" : c.folder.slice(1)}</div>
                <div className="truncate text-[12.5px] text-muted-foreground tabular-nums">
                  {c.detached ? "Removed from the drive" : `${plural(c.files, "file")} · ${bytes(c.bytes)}`}
                </div>
              </div>
              {c.detached && (
                <Button
                  size="sm"
                  variant="secondary"
                  icon={<Undo2 />}
                  loading={busy === c.folder}
                  onClick={() => void run(c.folder, () => api.restoreChannel(driveId, c.folder), "The folder is back")}
                >
                  Restore
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                icon={<ExternalLink />}
                aria-label={`Open ${c.title} in Telegram`}
                onClick={() => void run("open", () => api.openUrl(c.url))}
              />
            </li>
          ))}
        </ul>
      )}
      {channels.length > CHANNELS && (
        <button
          type="button"
          aria-expanded={all}
          onClick={() => setAll(!all)}
          className={cn(
            "mt-auto flex items-center justify-center gap-1.5 border-t px-5 py-2.5 text-[12.5px] font-medium text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground",
            focusRing,
            "-outline-offset-2",
          )}
        >
          {all ? "Show less" : `Show ${channels.length - CHANNELS} more`}
          <ChevronDown className={cn("size-3.5 transition-transform duration-(--kn-dur)", all && "rotate-180")} />
        </button>
      )}
    </Card>
  );
}

export function DrivesPage() {
  const health = useActiveDrive();
  const { newDrive, editDrive, installTools, go } = useNav();
  const wait = useSnap((s) => s.flood_wait_seconds);

  if (!health) {
    return (
      <>
        <PageHeader title="Drives" />
        <Empty
          bordered
          size="lg"
          title="No drives yet"
          description="A drive gets its own letter in Explorer. Everything you save on it goes to your Telegram account."
          actions={
            <>
              <Button icon={<Plus />} onClick={() => newDrive()}>
                Create a drive
              </Button>
              <Button variant="secondary" icon={<CloudDownload />} onClick={() => newDrive(true)}>
                Restore a drive
              </Button>
            </>
          }
        />
      </>
    );
  }

  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-5">
      <h1 className="sr-only">Drives</h1>
      {wait > 0 && (
        <Alert tone="warning" title={`Telegram asks to wait ${waitFor(wait)}`}>
          Uploads continue on their own afterwards.
        </Alert>
      )}
      <DriveHero key={health.drive.id} health={health} onSettings={() => editDrive(health.drive.id)} onInstall={installTools} />
      <DriveList />
      <FolderBackup />
      <div className="grid items-start gap-5 lg:grid-cols-2">
        <ResponseTime />
        <Channels driveId={health.drive.id} />
      </div>
      <section aria-label="Files by kind">
        <div className="mb-3 flex items-center justify-between">
          <h2 className="text-[14.5px] font-semibold tracking-tight">Files by kind</h2>
          <Button size="sm" variant="ghost" icon={<FolderOpen />} onClick={() => go("files")}>
            All files
          </Button>
        </div>
        <MediaTiles />
      </section>
    </div>
  );
}
