import { Check } from "lucide-react";
import { useEffect, useRef, useState, type InputHTMLAttributes, type ReactNode } from "react";
import { prefersReducedMotion } from "../../lib/motion";
import { cn, focusRing } from "../../lib/utils";
import { Switch } from "./switch";

/** Switch paired with a crisp rounded icon tile, title, and muted description. */
export function SwitchRow({
  icon,
  title,
  description,
  checked,
  onCheckedChange,
  disabled,
  tone = "primary",
}: {
  icon: ReactNode;
  title: string;
  description: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  tone?: "primary" | "emerald";
}) {
  return (
    <div className="flex items-center justify-between gap-4 rounded-[12px] border border-border bg-field/60 p-3.5 transition-colors duration-(--kn-dur-fast) hover:bg-field">
      <div className="flex min-w-0 items-center gap-3">
        <div className="flex size-9 flex-none items-center justify-center rounded-[10px] border border-border bg-card text-foreground [&_svg]:size-4">
          {icon}
        </div>
        <div className="min-w-0">
          <div className="truncate text-[13.5px] font-medium text-foreground">{title}</div>
          <div className="text-[12px] leading-snug text-muted-foreground">{description}</div>
        </div>
      </div>
      <Switch
        checked={checked}
        onCheckedChange={onCheckedChange}
        disabled={disabled}
        tone={tone}
        aria-label={title}
      />
    </div>
  );
}

/** Selectable option card with focus ring and checked tick badge (replaces dropdowns/radios). */
export function SelectableCard({
  selected,
  onClick,
  icon,
  title,
  description,
  meta,
  multi = false,
  className,
}: {
  selected: boolean;
  onClick: () => void;
  icon?: ReactNode;
  title: string;
  description?: string;
  meta?: ReactNode;
  multi?: boolean;
  className?: string;
}) {
  return (
    <button
      type="button"
      role={multi ? "checkbox" : "radio"}
      aria-checked={selected}
      onClick={onClick}
      className={cn(
        "group relative flex w-full cursor-pointer items-start gap-3 rounded-[14px] border p-3.5 text-left transition-[border-color,background-color,box-shadow] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
        selected
          ? "border-primary bg-field shadow-[0_0_0_1px_var(--primary)]"
          : "border-border bg-card hover:bg-field/60",
        focusRing,
        className
      )}
    >
      {icon && (
        <div
          className={cn(
            "flex size-9 flex-none items-center justify-center rounded-[10px] border border-border bg-card text-foreground transition-colors [&_svg]:size-4",
            selected && "bg-primary text-primary-foreground border-transparent"
          )}
        >
          {icon}
        </div>
      )}
      <div className="min-w-0 flex-1 pr-6">
        <div className="flex items-center gap-2">
          <span className="truncate text-[13.5px] font-medium text-foreground">{title}</span>
          {meta}
        </div>
        {description && (
          <p className="mt-0.5 text-[12px] leading-snug text-muted-foreground">{description}</p>
        )}
      </div>
      <span
        aria-hidden="true"
        className={cn(
          "absolute top-3.5 right-3.5 flex size-5 items-center justify-center rounded-full border transition-[background-color,border-color,scale] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
          selected
            ? "scale-100 border-primary bg-primary text-primary-foreground"
            : "scale-95 border-border bg-transparent text-transparent"
        )}
      >
        <Check className="size-3" strokeWidth={2.75} />
      </span>
    </button>
  );
}

/** Pill chip group for picking one value from a small compact set (e.g. drive letters). */
export function ChipGroup<T extends string>({
  options,
  value,
  onChange,
  "aria-label": ariaLabel,
}: {
  options: { value: T; label: string }[];
  value: T;
  onChange: (value: T) => void;
  "aria-label": string;
}) {
  return (
    <div role="radiogroup" aria-label={ariaLabel} className="flex flex-wrap gap-1.5">
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="radio"
            aria-checked={active}
            onClick={() => onChange(opt.value)}
            className={cn(
              "inline-flex h-8 min-w-[38px] cursor-pointer items-center justify-center rounded-[9px] border px-2.5 font-mono text-[12.5px] font-medium transition-[background-color,color,border-color] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
              active
                ? "border-primary bg-primary text-primary-foreground"
                : "border-border bg-field/60 text-muted-foreground hover:bg-field hover:text-foreground",
              focusRing
            )}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/** Smoothly interpolated numeric readout honoring reduced motion. */
export function AnimatedNumber({
  value,
  format = (n) => String(Math.round(n)),
  className,
}: {
  value: number;
  format?: (n: number) => string;
  className?: string;
}) {
  const [shown, setShown] = useState(value);
  const fromRef = useRef(value);

  useEffect(() => {
    if (prefersReducedMotion()) {
      setShown(value);
      fromRef.current = value;
      return;
    }
    const start = fromRef.current;
    const end = value;
    if (Math.abs(end - start) < 0.01) return;
    const dur = 280;
    const t0 = performance.now();
    let raf = 0;
    const step = (now: number) => {
      const p = Math.min(1, (now - t0) / dur);
      const eased = 1 - Math.pow(1 - p, 3);
      const cur = start + (end - start) * eased;
      setShown(cur);
      if (p < 1) {
        raf = requestAnimationFrame(step);
      } else {
        fromRef.current = end;
      }
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [value]);

  return <span className={cn("tabular-nums", className)}>{format(shown)}</span>;
}

/** Fixed-height progress bar with smooth ease-out width transition. */
export function ProgressBar({
  value,
  tone = "primary",
  className,
}: {
  value: number; // 0..100
  tone?: "primary" | "emerald" | "sky" | "amber" | "danger";
  className?: string;
}) {
  const clamped = Math.max(0, Math.min(100, value));
  const fill =
    tone === "emerald"
      ? "bg-emerald-500"
      : tone === "sky"
        ? "bg-sky-500"
        : tone === "amber"
          ? "bg-amber-500"
          : tone === "danger"
            ? "bg-red-500"
            : "bg-primary";
  return (
    <div className={cn("h-[6px] w-full overflow-hidden rounded-full bg-foreground/10", className)}>
      <div
        className={cn("h-full rounded-full transition-[width] duration-(--kn-dur-slow) ease-(--kn-ease-out)", fill)}
        style={{ width: `${clamped}%` }}
      />
    </div>
  );
}

/** Styled neutral text input using Knowns UI field tokens. */
export function Input({ className, ...rest }: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      className={cn(
        "h-9 w-full rounded-[10px] border border-border bg-field px-3 text-[13.5px] text-foreground placeholder:text-muted-foreground transition-colors duration-(--kn-dur-fast) hover:border-foreground/25",
        focusRing,
        className
      )}
      {...rest}
    />
  );
}

/** Accessible centered dialog modal with crisp backdrop fade. */
export function Dialog({
  open,
  onClose,
  title,
  description,
  children,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  description?: string;
  children: ReactNode;
}) {
  if (!open) return null;
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={title}
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
    >
      <div
        className="fixed inset-0 bg-black/55 backdrop-blur-[2px] animate-[kn-fade-in_120ms_ease-out]"
        onClick={onClose}
      />
      <div className="relative z-10 w-full max-w-md rounded-[16px] border border-border bg-card p-5 shadow-2xl animate-[kn-fade-in_180ms_cubic-bezier(0.22,1,0.36,1)]">
        <div className="mb-4 flex items-start justify-between gap-3">
          <div>
            <h2 className="text-[16px] font-semibold tracking-tight text-foreground">{title}</h2>
            {description && (
              <p className="mt-1 text-[13px] leading-relaxed text-muted-foreground">{description}</p>
            )}
          </div>
          <button
            type="button"
            aria-label="Close dialog"
            onClick={onClose}
            className={cn(
              "flex size-8 flex-none cursor-pointer items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted hover:text-foreground",
              focusRing
            )}
          >
            <svg viewBox="0 0 16 16" className="size-4" aria-hidden="true">
              <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" fill="none" />
            </svg>
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}
