import { Bot, ChevronDown, Download, Eye, Laptop, MapPin, Smartphone, Tablet, Tv, type LucideIcon } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Chart } from "@/knowns/ui/chart/chart";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { api, messageOf } from "@/lib/api";
import { countryOf, deviceOf, languageOf, placeOf, type DeviceKind } from "@/lib/device";
import { ago, baseName, count, dateTime, plural } from "@/lib/format";
import type { SharedLink, Visit } from "@/lib/types";

const EVERY = 5_000;
const FIRST = 10;
const DAYS = 30;
const ICONS: Record<DeviceKind, LucideIcon> = { phone: Smartphone, tablet: Tablet, computer: Laptop, tv: Tv, program: Bot };

/** How long a page was open. */
function length(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** What visitors did. Opens to a list of everybody who came. */
export function LinkVisits({ link }: { link: SharedLink }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const facts = [
    { label: "Visits", value: count(link.opens) },
    { label: "Downloads", value: link.max_downloads ? `${count(link.downloads)} of ${count(link.max_downloads)}` : count(link.downloads) },
    { label: "Last opened", value: link.last_opened ? ago(link.last_opened) : "Not yet" },
  ];
  return (
    <div className="border-t">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen(!open)}
        className={cn("flex w-full items-center pr-3 text-center transition-colors hover:bg-muted/40", focusRing, "-outline-offset-2!")}
      >
        <span className="grid min-w-0 flex-1 grid-cols-3 divide-x">
          {facts.map((f) => (
            <span key={f.label} className="flex min-w-0 flex-col-reverse px-2 py-2.5">
              <span className="truncate text-[12px] text-muted-foreground">{f.label}</span>
              <span className="truncate text-[13.5px] font-medium tabular-nums">{f.value}</span>
            </span>
          ))}
        </span>
        <span className="sr-only">{open ? "Hide the visitors" : "Show the visitors"}</span>
        <ChevronDown aria-hidden="true" className={cn("size-4 flex-none text-muted-foreground transition-transform", open && "rotate-180")} />
      </button>
      <div id={id}>
        <Fold open={open}>
          <Visitors link={link} />
        </Fold>
      </div>
    </div>
  );
}

function Visitors({ link }: { link: SharedLink }) {
  const [visits, setVisits] = useState<Visit[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [all, setAll] = useState(false);
  const { token } = link;
  useEffect(() => {
    let over = false;
    let t: ReturnType<typeof setTimeout>;
    const load = async () => {
      if (!document.hidden) {
        try {
          const v = await api.linkVisits(token);
          if (over) return;
          setVisits(v);
          setError(null);
        } catch (e) {
          if (!over) setError(messageOf(e));
        }
      }
      // Only after the answer, so that a slow one never replaces a newer one.
      if (!over) t = setTimeout(() => void load(), EVERY);
    };
    void load();
    return () => {
      over = true;
      clearTimeout(t);
    };
  }, [token]);

  if (error && !visits) return <div className="border-t p-4"><Alert tone="danger">{error}</Alert></div>;
  if (!visits) return <div className="border-t p-4"><SkeletonList rows={2} label="Loading visits" /></div>;
  if (!visits.length) return <p className="border-t px-4 py-5 text-center text-[12.5px] text-muted-foreground">{link.opens || link.downloads ? "Visitors are listed from now on." : "Nobody has opened the link yet."}</p>;

  const devices = new Set(visits.map((v) => v.device)).size;
  const countries = [...new Set(visits.map((v) => countryOf(v.country)).filter((c) => c !== null))];
  const now = new Date();
  const days = Array.from({ length: DAYS }, (_, i) => {
    // The service counts the days in UTC.
    const day = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() - (DAYS - 1 - i))).toISOString().slice(0, 10);
    return { day, visits: link.days[day] ?? 0 };
  });
  return (
    <div className="border-t">
      <div className="grid gap-2 px-4 pt-3.5 pb-3">
        <p className="text-[12.5px] text-muted-foreground tabular-nums">
          {[plural(devices, "device"), countries.length === 1 ? countries[0] : countries.length > 1 && `${countries.length} countries`].filter(Boolean).join(" · ")}
        </p>
        <Chart
          type="bar"
          bare
          height={56}
          label="Visits on each of the last 30 days"
          data={days}
          x="day"
          formatX={(d) => new Date(`${d}T00:00:00Z`).toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" })}
          format={(n) => count(n)}
          series={[{ key: "visits", label: "Visits", color: "var(--download)" }]}
        />
        <p className="flex justify-between text-[11.5px] text-muted-foreground">
          <span>30 days ago</span>
          <span>Today</span>
        </p>
      </div>
      <ul aria-label="Visitors" className="divide-y border-t">
        {visits.slice(0, all ? undefined : FIRST).map((v) => (
          <Visitor key={v.id} visit={v} folder={link.kind === "folder"} back={visits.some((o) => o.device === v.device && o.at < v.at)} />
        ))}
      </ul>
      {visits.length > FIRST && !all && (
        <div className="border-t p-2 text-center">
          <Button size="sm" variant="ghost" onClick={() => setAll(true)}>
            {`Show all ${visits.length}`}
          </Button>
        </div>
      )}
      <p role="status" className={cn("text-[12px] text-muted-foreground", error && "border-t px-4 py-2.5")}>
        {error}
      </p>
    </div>
  );
}

function Visitor({ visit: v, folder, back }: { visit: Visit; folder: boolean; back: boolean }) {
  const [open, setOpen] = useState(false);
  const d = deviceOf(v);
  const Icon = ICONS[d.kind];
  const downloads = v.files.reduce((n, f) => n + f.downloads, 0);
  const place = placeOf(v);
  const details: [string, string | null | undefined][] = [
    ["Came", dateTime(v.at)],
    ["Last seen", v.here ? "Now" : dateTime(v.last)],
    ["Page open for", v.spent > 0 ? length(v.spent) : null],
    ["Visited before", back ? "Yes, with the same browser" : null],
    ["Came from", v.from],
    ["Browser", d.browser],
    ["System", d.system],
    ["Model", v.model],
    ["Screen", v.screen?.replace("x", " × ")],
    ["Language", languageOf(v.language)],
    ["Time zone", v.zone],
    ["Network", v.network],
    ["IP address", v.ip],
    ["Connection", v.protocol],
    ["Cloudflare location", v.edge],
    ["User agent", v.agent],
  ];
  return (
    <li>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className={cn("flex w-full items-center gap-3 px-4 py-2.5 text-left transition-colors hover:bg-muted/40", focusRing, "-outline-offset-2!")}
      >
        <span aria-hidden="true" className="relative grid size-8 flex-none place-items-center rounded-full bg-muted text-muted-foreground">
          <Icon className="size-4" />
          {v.here && <span className="absolute right-0 bottom-0 size-2.5 rounded-full border-2 border-background bg-emerald-500" />}
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[13px] font-medium">{d.title}</span>
          <span className="flex items-center gap-1 text-[12px] text-muted-foreground">
            <MapPin aria-hidden="true" className="size-3 flex-none" />
            <span className="truncate">{place ?? "Place unknown"}</span>
          </span>
        </span>
        <span className="flex-none text-right text-[12px] text-muted-foreground tabular-nums">
          <span className={cn("block", v.here && "text-emerald-700 dark:text-emerald-400")}>{v.here ? "Viewing now" : ago(v.at)}</span>
          <span className="flex items-center justify-end gap-2">
            {downloads > 0 && (
              <span className="inline-flex items-center gap-1" title={plural(downloads, "download")}>
                <Download aria-label="Downloads" className="size-3" />
                {count(downloads)}
              </span>
            )}
            {v.spent > 0 && <span title="How long the page was open">{length(v.spent)}</span>}
          </span>
        </span>
        <ChevronDown aria-hidden="true" className={cn("size-3.5 flex-none text-muted-foreground transition-transform", open && "rotate-180")} />
      </button>
      <Fold open={open}>
        <div className="grid gap-3 pr-4 pb-3.5 pl-15">
          {folder && v.files.length > 0 && (
            <ul aria-label="Files" className="grid gap-1 rounded-[10px] bg-muted/50 px-3 py-2 text-[12.5px]">
              {v.files.map((f) => (
                <li key={f.path} className="flex items-center gap-3">
                  <span className="min-w-0 flex-1 truncate" title={f.path}>
                    {f.path ? baseName(f.path) : "Everything, as one archive"}
                  </span>
                  {f.opened > 0 && (
                    <span className="inline-flex items-center gap-1 text-muted-foreground tabular-nums">
                      <Eye aria-label="Opened" className="size-3.5" />
                      {count(f.opened)}
                    </span>
                  )}
                  {f.downloads > 0 && (
                    <span className="inline-flex items-center gap-1 text-muted-foreground tabular-nums">
                      <Download aria-label="Downloaded" className="size-3.5" />
                      {count(f.downloads)}
                    </span>
                  )}
                </li>
              ))}
            </ul>
          )}
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-[12.5px]">
            {details
              .filter((r) => r[1])
              .map(([name, value]) => (
                <div key={name} className="contents">
                  <dt className="text-muted-foreground">{name}</dt>
                  <dd data-selectable className="[overflow-wrap:anywhere]">{value}</dd>
                </div>
              ))}
          </dl>
        </div>
      </Fold>
    </li>
  );
}
