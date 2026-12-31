import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { createSpring, prefersReducedMotion, SPRING } from "../../lib/motion";
import { cn, focusRing } from "../../lib/utils";

export interface SegmentedOption {
  value: string;
  label: ReactNode;
  icon?: ReactNode;
  count?: number;
}

/**
 * Exact Knowns UI SegmentedControl: 32px total height (`p-0.5` + `h-7` segments),
 * sliding thumb animated on `SPRING.glide`.
 */
export function SegmentedControl({
  options,
  value,
  onValueChange,
  role = "tablist",
  tone = "neutral",
  className,
  "aria-label": ariaLabel,
}: {
  options: SegmentedOption[];
  value: string;
  onValueChange: (value: string) => void;
  role?: "tablist" | "radiogroup";
  tone?: "neutral" | "accent";
  className?: string;
  "aria-label": string;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const thumbRef = useRef<HTMLSpanElement>(null);
  const placedRef = useRef(false);

  const [springs] = useState(() => {
    const paint = () => {
      const el = thumbRef.current;
      if (!el) return;
      el.style.transform = `translate3d(${sx.value}px, ${sy.value}px, 0)`;
      el.style.width = `${sw.value}px`;
      el.style.height = `${sh.value}px`;
    };
    const cfg = { ...SPRING.glide, rest: 0.1 };
    const sx = createSpring(0, { config: cfg, onUpdate: paint });
    const sy = createSpring(0, { config: cfg, onUpdate: paint });
    const sw = createSpring(0, { config: cfg, onUpdate: paint });
    const sh = createSpring(0, { config: cfg, onUpdate: paint });
    return {
      x: sx,
      y: sy,
      w: sw,
      h: sh,
      stop: () => {
        sx.stop();
        sy.stop();
        sw.stop();
        sh.stop();
      },
    };
  });

  useEffect(() => () => springs.stop(), [springs]);

  const placeThumb = useCallback(
    (instant: boolean) => {
      const root = rootRef.current;
      const thumb = thumbRef.current;
      if (!root || !thumb) return;
      const target = root.querySelector<HTMLElement>(`[data-seg-val="${CSS.escape(value)}"]`);
      if (!target) {
        thumb.style.opacity = "0";
        return;
      }
      thumb.style.opacity = "1";
      if (!placedRef.current || instant || prefersReducedMotion()) {
        placedRef.current = true;
        springs.x.jump(target.offsetLeft);
        springs.y.jump(target.offsetTop);
        springs.w.jump(target.offsetWidth);
        springs.h.jump(target.offsetHeight);
      } else {
        springs.x.set(target.offsetLeft);
        springs.y.set(target.offsetTop);
        springs.w.set(target.offsetWidth);
        springs.h.set(target.offsetHeight);
      }
    },
    [springs, value]
  );

  useLayoutEffect(() => {
    placeThumb(false);
  }, [placeThumb, options.length]);

  useEffect(() => {
    const root = rootRef.current;
    if (!root || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => placeThumb(true));
    ro.observe(root);
    return () => ro.disconnect();
  }, [placeThumb]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const idx = options.findIndex((o) => o.value === value);
    if (idx < 0) return;
    let next = idx;
    if (e.key === "ArrowRight") next = (idx + 1) % options.length;
    else if (e.key === "ArrowLeft") next = (idx - 1 + options.length) % options.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = options.length - 1;
    else return;
    e.preventDefault();
    const targetVal = options[next].value;
    onValueChange(targetVal);
    rootRef.current?.querySelector<HTMLButtonElement>(`[data-seg-val="${CSS.escape(targetVal)}"]`)?.focus();
  };

  return (
    <div
      ref={rootRef}
      role={role}
      aria-label={ariaLabel}
      onKeyDown={onKeyDown}
      className={cn(
        "relative inline-flex max-w-full items-center overflow-x-auto rounded-[10px] bg-muted p-[2px] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden",
        className
      )}
    >
      <span
        ref={thumbRef}
        aria-hidden="true"
        className={cn(
          "pointer-events-none absolute top-0 left-0 rounded-[8px] will-change-transform",
          tone === "accent"
            ? "bg-[color:var(--kn-accent,var(--primary))] shadow-[0_1px_3px_rgb(0_0_0/0.14)]"
            : "bg-card shadow-[0_0_0_0.5px_rgb(0_0_0/0.06),0_1px_2px_rgb(0_0_0/0.08)] dark:bg-[#2c2c2f] dark:shadow-[0_0_0_0.5px_rgb(255_255_255/0.1),0_1px_2px_rgb(0_0_0/0.4)]"
        )}
      />
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role={role === "tablist" ? "tab" : "radio"}
            aria-selected={role === "tablist" ? active : undefined}
            aria-checked={role === "radiogroup" ? active : undefined}
            data-seg-val={opt.value}
            tabIndex={active ? 0 : -1}
            onClick={() => onValueChange(opt.value)}
            className={cn(
              "relative z-10 inline-flex h-[28px] shrink-0 cursor-pointer items-center justify-center gap-1.5 rounded-[8px] px-3 text-[13px] font-medium whitespace-nowrap select-none transition-colors duration-(--kn-dur-fast) ease-(--kn-ease-out) [&_svg]:size-3.5",
              active
                ? tone === "accent"
                  ? "text-[color:var(--kn-accent-foreground,var(--primary-foreground))]"
                  : "text-foreground"
                : "text-muted-foreground hover:text-foreground",
              focusRing
            )}
          >
            {opt.icon}
            <span>{opt.label}</span>
            {opt.count !== undefined && opt.count > 0 && (
              <span
                className={cn(
                  "rounded-full px-1.5 text-[10.5px] font-medium tabular-nums",
                  active ? "bg-foreground/10 text-foreground" : "bg-foreground/8 text-muted-foreground"
                )}
              >
                {opt.count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}
