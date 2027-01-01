import { CalendarClock, ChevronDown } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Button } from "@/knowns/ui/button";
import { Calendar } from "@/knowns/ui/calendar/calendar";
import { addDays, sameDay, startOfDay } from "@/knowns/ui/calendar/calendar-utils";
import { Select } from "@/knowns/ui/select";
import { dateTime } from "@/lib/format";

const SOON = [
  { days: 1, label: "1 day" },
  { days: 7, label: "1 week" },
  { days: 30, label: "30 days" },
];
/** The last minute of a day. */
const END = 24 * 60 - 1;
const at = (day: Date, minutes: number) => new Date(day.getFullYear(), day.getMonth(), day.getDate(), 0, minutes, minutes === END ? 59 : 0).getTime();
const minutesOf = (d: Date) => d.getHours() * 60 + d.getMinutes();
const clock = (minutes: number) => new Date(2000, 0, 1, 0, minutes).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

/** Says when a link ends, and opens the picker below it. */
export function LinkEndButton({ id, value, open, busy, onClick }: { id: string; value: number | null; open: boolean; busy: boolean; onClick: () => void }) {
  return (
    <button
      id={id}
      type="button"
      disabled={busy}
      aria-expanded={open}
      onClick={onClick}
      className={cn(
        "flex h-8 items-center gap-2 rounded-[9px] border bg-background pr-2 pl-3 text-[13px] whitespace-nowrap tabular-nums transition-colors hover:bg-muted/50 disabled:opacity-60 pointer-coarse:h-10 [&_svg]:size-3.5 [&_svg]:text-muted-foreground",
        focusRing,
      )}
    >
      {value === null ? "Never" : dateTime(value)}
      <ChevronDown aria-hidden="true" className={cn("transition-transform", open && "rotate-180")} />
    </button>
  );
}

/** Never, in some days, or at a day and time from the calendar. */
export function LinkEndPicker({ value, busy, save }: { value: number | null; busy: boolean; save: (end: number | null) => void }) {
  const old = value !== null && value > Date.now() ? new Date(value) : null;
  const [day, setDay] = useState<Date | null>(old && startOfDay(old));
  const [minutes, setMinutes] = useState(old ? minutesOf(old) : END);
  const today = startOfDay(new Date());
  const times = [...new Set([...Array.from({ length: 24 }, (_, h) => h * 60), END, minutes])].sort((a, b) => a - b);
  const end = day && at(day, minutes);
  const past = end !== null && end <= Date.now();
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // The row has to grow first.
    const t = setTimeout(() => root.current?.scrollIntoView({ block: "nearest", behavior: "smooth" }), 250);
    return () => clearTimeout(t);
  }, []);
  return (
    <div ref={root} className="mx-auto grid max-w-[340px] gap-3 px-0.5 pt-3.5 pb-1">
      <div role="group" aria-label="Quick choice" className="grid grid-cols-4 gap-1.5">
        <Button size="sm" variant={value === null ? "primary" : "secondary"} disabled={busy} onClick={() => save(null)}>
          Never
        </Button>
        {SOON.map((s) => (
          <Button key={s.days} size="sm" variant="secondary" disabled={busy} onClick={() => save(Date.now() + s.days * 86_400_000)}>
            {s.label}
          </Button>
        ))}
      </div>
      <div className="border-t pt-3">
        <Calendar mode="single" fixedWeeks={false} min={today} max={addDays(today, 3650)} value={day && { from: day, to: day }} onValueChange={(v) => setDay(v.from)} />
      </div>
      <div className="flex items-center gap-2 border-t pt-3">
        <Select
          aria-label="Time"
          className="min-w-0 flex-1"
          size="md"
          icon={<CalendarClock />}
          value={String(minutes)}
          onChange={(e) => setMinutes(Number(e.target.value))}
          options={times.map((m) => ({ value: String(m), label: m === END ? "End of the day" : clock(m), disabled: day !== null && sameDay(day, today) && at(day, m) <= Date.now() }))}
        />
        <Button size="md" loading={busy} disabled={end === null || past} onClick={() => end !== null && save(end)}>
          Set
        </Button>
      </div>
      {past && <p className="text-[12px] text-red-600 dark:text-red-400">This time is over already.</p>}
    </div>
  );
}
