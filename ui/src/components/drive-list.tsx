import { Plus } from "lucide-react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Switch } from "@/knowns/ui/switch";
import { api } from "@/lib/api";
import { useNav } from "@/lib/nav";
import { refresh, useSnap } from "@/lib/store";
import type { DriveHealth } from "@/lib/types";
import { DriveTile, useAction } from "./common";
import { STATUS } from "./drive-hero";

const BARS = 24;

/** One bar for each check of the connection: taller is slower, red is a failed check. */
function Probes({ probes }: { probes: (number | null)[] }) {
  const shown = probes.slice(-BARS);
  const failed = shown.filter((p) => p === null).length;
  return (
    <div
      role="img"
      aria-label={shown.length ? `Last ${shown.length} checks, ${failed} failed` : "No checks yet"}
      className="flex h-6 items-end gap-[3px]"
    >
      {Array.from({ length: BARS }, (_, i) => {
        const p = shown[i - (BARS - shown.length)];
        const height = p === undefined ? 4 : p === null ? 24 : Math.min(24, 7 + p / 40);
        return (
          <span
            key={i}
            title={p === undefined ? undefined : p === null ? "No answer" : `${p} ms`}
            style={{ height }}
            className={cn(
              "w-[3px] rounded-full transition-[height] duration-(--kn-dur-base)",
              p === undefined ? "bg-border" : p === null ? "bg-red-500" : p > 600 ? "bg-amber-500" : "bg-emerald-500",
            )}
          />
        );
      })}
    </div>
  );
}

function headline(drives: DriveHealth[]) {
  const bad = drives.filter((d) => d.problem !== null);
  const offline = drives.filter((d) => d.status === "offline");
  if (bad.length === 1) return `“${bad[0]!.drive.label}” needs attention`;
  if (bad.length > 1) return `${bad.length} drives need attention`;
  if (offline.length === drives.length) return "No connection to Telegram";
  if (offline.length) return offline.length === 1 ? `“${offline[0]!.drive.label}” is offline` : `${offline.length} drives are offline`;
  return drives.length > 1 ? "All drives are fine" : "The drive is fine";
}

/** Every drive with its connection and its own switch. Click a row to show the drive above. */
export function DriveList() {
  const drives = useSnap((s) => s.drives);
  const active = useSnap((s) => s.active_drive_id);
  const { newDrive } = useNav();
  const { busy, run } = useAction();
  const rated = drives.filter((d) => d.reliability_pct !== null);
  const average = rated.reduce((n, d) => n + d.reliability_pct!, 0) / rated.length;

  return (
    <Card className="overflow-hidden">
      <div className="flex items-center gap-3 px-5 py-4">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-[14.5px] font-semibold tracking-tight">{headline(drives)}</h2>
          <p className="mt-0.5 text-[12.5px] text-muted-foreground tabular-nums">
            {rated.length ? `${average.toFixed(average === 100 ? 0 : 1)}% of connection checks answered` : "No connection checks yet"}
          </p>
        </div>
        <Button size="sm" variant="secondary" icon={<Plus />} onClick={() => newDrive()}>
          Add drive
        </Button>
      </div>
      <ul>
        {drives.map((d) => {
          const id = d.drive.id;
          const pending = d.mounting || busy === id;
          return (
            <li key={id} className={cn("flex items-center gap-3 border-t pr-5 transition-colors", id === active ? "bg-muted/50" : "hover:bg-muted/30")}>
              <button
                type="button"
                aria-pressed={id === active}
                onClick={() => void api.selectDrive(id).then(refresh)}
                className={cn("flex min-w-0 flex-1 items-center gap-3 py-3 pl-5 text-left", focusRing, "-outline-offset-2")}
              >
                <DriveTile drive={d.drive} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[13.5px] font-medium">{d.drive.label}</span>
                  <span className="block truncate text-[12.5px] text-muted-foreground tabular-nums">
                    {d.probes.length === 0 ? "Not checked yet" : d.latency_ms === null ? "No answer" : `${d.latency_ms} ms`}
                    {d.reliability_pct !== null && ` · ${d.reliability_pct.toFixed(d.reliability_pct === 100 ? 0 : 1)}%`}
                  </span>
                </span>
                <span className="max-[560px]:hidden">
                  <Probes probes={d.probes} />
                </span>
                <Badge tone={pending ? "info" : STATUS[d.status].tone} className="max-[440px]:hidden">
                  {pending ? (d.mounted ? "Disconnecting" : "Connecting") : STATUS[d.status].label}
                </Badge>
              </button>
              <Switch
                tone="emerald"
                checked={d.mounted !== pending}
                disabled={pending && !(d.mounting && !d.mounted)}
                onCheckedChange={(on) => void run(id, async () => void (await (on ? api.mount(id) : api.unmount(id))))}
                aria-label={`Connect ${d.drive.label}`}
              />
            </li>
          );
        })}
      </ul>
    </Card>
  );
}
