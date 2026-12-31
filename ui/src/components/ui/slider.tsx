import { useId, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { cn, focusRing } from "../../lib/utils";

export interface SliderMark {
  value: number;
  label?: ReactNode;
}

export interface SliderProps {
  value: number;
  onValueChange: (value: number) => void;
  min?: number;
  max?: number;
  step?: number;
  /** Explicit discrete stops (snaps directly to these values). */
  stops?: number[];
  marks?: SliderMark[];
  formatValue?: (value: number) => string;
  label?: ReactNode;
  hint?: ReactNode;
  disabled?: boolean;
  className?: string;
  "aria-label"?: string;
}

/**
 * Exact Knowns UI Slider geometry: 6px track (`h-[6px]`), 18px thumb (`size-[18px]`),
 * stop dots on track, value bubble during drag/focus, and full keyboard support.
 */
export function Slider({
  value,
  onValueChange,
  min = 0,
  max = 100,
  step = 1,
  stops,
  marks,
  formatValue = String,
  label,
  hint,
  disabled = false,
  className,
  "aria-label": ariaLabel,
}: SliderProps) {
  const id = useId();
  const trackRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const [focused, setFocused] = useState(false);

  const effMin = stops && stops.length > 0 ? stops[0] : min;
  const effMax = stops && stops.length > 0 ? stops[stops.length - 1] : max;

  const snapValue = (raw: number): number => {
    if (stops && stops.length > 0) {
      let best = stops[0];
      let bestDist = Math.abs(raw - best);
      for (const s of stops) {
        const d = Math.abs(raw - s);
        if (d < bestDist) {
          best = s;
          bestDist = d;
        }
      }
      return best;
    }
    const clamped = Math.min(effMax, Math.max(effMin, raw));
    const n = Math.round((clamped - effMin) / step);
    return Math.min(effMax, Math.max(effMin, effMin + n * step));
  };

  const pctOf = (v: number) => {
    if (stops && stops.length > 1) {
      const idx = stops.indexOf(v);
      if (idx >= 0) return (idx / (stops.length - 1)) * 100;
    }
    return effMax === effMin ? 0 : ((Math.min(effMax, Math.max(effMin, v)) - effMin) / (effMax - effMin)) * 100;
  };

  const valueFromClientX = (clientX: number) => {
    const r = trackRef.current!.getBoundingClientRect();
    const frac = Math.min(1, Math.max(0, (clientX - r.left) / Math.max(1, r.width)));
    if (stops && stops.length > 1) {
      const idx = Math.round(frac * (stops.length - 1));
      return stops[idx];
    }
    return snapValue(effMin + frac * (effMax - effMin));
  };

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (disabled || e.button !== 0) return;
    e.preventDefault();
    setDragging(true);
    e.currentTarget.setPointerCapture(e.pointerId);
    onValueChange(valueFromClientX(e.clientX));
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    onValueChange(valueFromClientX(e.clientX));
  };

  const onPointerUp = (e: PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    setDragging(false);
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLSpanElement>) => {
    if (disabled) return;
    if (stops && stops.length > 0) {
      const idx = Math.max(0, stops.indexOf(value));
      let nextIdx = idx;
      if (e.key === "ArrowRight" || e.key === "ArrowUp") nextIdx = Math.min(stops.length - 1, idx + 1);
      else if (e.key === "ArrowLeft" || e.key === "ArrowDown") nextIdx = Math.max(0, idx - 1);
      else if (e.key === "Home") nextIdx = 0;
      else if (e.key === "End") nextIdx = stops.length - 1;
      else return;
      e.preventDefault();
      onValueChange(stops[nextIdx]);
      return;
    }
    let next: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowUp") next = snapValue(value + step);
    else if (e.key === "ArrowLeft" || e.key === "ArrowDown") next = snapValue(value - step);
    else if (e.key === "Home") next = effMin;
    else if (e.key === "End") next = effMax;
    if (next !== null) {
      e.preventDefault();
      onValueChange(next);
    }
  };

  const pct = pctOf(value);
  const ticks = marks ?? stops?.map((s) => ({ value: s, label: formatValue(s) })) ?? [];

  return (
    <div className={cn("flex w-full flex-col gap-2", disabled && "opacity-50", className)}>
      {label && (
        <div className="flex items-baseline justify-between gap-3 text-[13px]">
          <span id={id} className="font-medium text-foreground">
            {label}
          </span>
          <output aria-hidden="true" className="font-mono text-[12px] tabular-nums text-muted-foreground">
            {formatValue(value)}
          </output>
        </div>
      )}

      <div
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
        className={cn(
          "relative flex h-6 touch-none items-center px-[9px] select-none",
          disabled ? "cursor-not-allowed" : "cursor-pointer"
        )}
      >
        <div
          ref={trackRef}
          className="relative h-[6px] w-full rounded-full bg-[color-mix(in_srgb,var(--foreground)_12%,transparent)]"
        >
          {/* Filled active track */}
          <span
            aria-hidden="true"
            className="absolute inset-y-0 left-0 rounded-full bg-primary transition-[width] duration-(--kn-dur-fast) ease-(--kn-ease-out)"
            style={{ width: `${pct}%` }}
          />

          {/* Discrete stop dots */}
          {ticks.map((m) => {
            const mpct = pctOf(m.value);
            const active = mpct <= pct;
            return (
              <span
                key={m.value}
                aria-hidden="true"
                className={cn(
                  "absolute top-1/2 size-1 -translate-x-1/2 -translate-y-1/2 rounded-full",
                  active
                    ? "bg-primary-foreground/75"
                    : "bg-[color-mix(in_srgb,var(--foreground)_32%,transparent)]"
                )}
                style={{ left: `${mpct}%` }}
              />
            );
          })}

          {/* 18px handle thumb */}
          <span
            role="slider"
            tabIndex={disabled ? -1 : 0}
            aria-valuemin={effMin}
            aria-valuemax={effMax}
            aria-valuenow={value}
            aria-valuetext={formatValue(value)}
            aria-labelledby={label ? id : undefined}
            aria-label={label ? undefined : ariaLabel}
            onKeyDown={onKeyDown}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
            className={cn(
              "absolute top-1/2 size-[18px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-white dark:bg-[#fafafa] outline-none",
              "shadow-[0_0_0_1px_rgb(0_0_0/0.22),0_1px_3px_rgb(0_0_0/0.28)] dark:shadow-[0_0_0_1px_rgb(255_255_255/0.35),0_2px_6px_rgb(0_0_0/0.55)]",
              "transition-[left,scale] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
              !disabled && "hover:scale-[1.08]",
              dragging && "scale-[0.92]",
              focusRing
            )}
            style={{ left: `${pct}%` }}
          >
            <span
              aria-hidden="true"
              className={cn(
                "pointer-events-none absolute bottom-full left-1/2 mb-2 -translate-x-1/2 whitespace-nowrap rounded-[7px] bg-foreground px-1.5 py-0.5 text-[11px] font-medium tabular-nums text-background shadow-md transition-[opacity,translate] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
                dragging || focused ? "translate-y-0 opacity-100" : "translate-y-1 opacity-0"
              )}
            >
              {formatValue(value)}
            </span>
          </span>
        </div>
      </div>

      {ticks.length > 0 && (
        <div className="relative h-4 px-[9px] text-[11px] text-muted-foreground">
          {ticks.map((m) => {
            const mpct = pctOf(m.value);
            return (
              <span
                key={m.value}
                className={cn(
                  "absolute top-0 whitespace-nowrap tabular-nums",
                  mpct <= 0 ? "" : mpct >= 100 ? "-translate-x-full" : "-translate-x-1/2",
                  m.value === value && "font-medium text-foreground"
                )}
                style={{ left: `${mpct}%` }}
              >
                {m.label ?? formatValue(m.value)}
              </span>
            );
          })}
        </div>
      )}

      {hint && <p className="text-[12px] text-muted-foreground">{hint}</p>}
    </div>
  );
}
