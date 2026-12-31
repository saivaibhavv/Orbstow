import type { HTMLAttributes, ReactNode } from "react";
import { cn } from "../../lib/utils";

export type BadgeTone = "neutral" | "info" | "success" | "warning" | "danger";

const SOFT: Record<BadgeTone, string> = {
  neutral: "bg-muted text-muted-foreground",
  info: "bg-sky-500/12 text-sky-700 dark:text-sky-300",
  success: "bg-emerald-500/12 text-emerald-700 dark:text-emerald-300",
  warning: "bg-amber-500/14 text-amber-800 dark:text-amber-300",
  danger: "bg-red-500/12 text-red-700 dark:text-red-300",
};

const DOT: Record<BadgeTone, string> = {
  neutral: "bg-muted-foreground",
  info: "bg-sky-500",
  success: "bg-emerald-500",
  warning: "bg-amber-500",
  danger: "bg-red-500",
};

export interface BadgeProps extends HTMLAttributes<HTMLSpanElement> {
  tone?: BadgeTone;
  dot?: boolean;
  pulse?: boolean;
  icon?: ReactNode;
  shape?: "rounded" | "pill";
}

// Exact Knowns UI md Badge: 22px high (h-[22px]).
export function Badge({
  tone = "neutral",
  dot = false,
  pulse = false,
  icon,
  shape = "pill",
  className,
  children,
  ...rest
}: BadgeProps) {
  return (
    <span
      className={cn(
        "inline-flex h-[22px] items-center gap-1.5 px-2 text-[11.5px] font-medium whitespace-nowrap tabular-nums",
        shape === "pill" ? "rounded-full" : "rounded-[6px]",
        SOFT[tone],
        className
      )}
      {...rest}
    >
      {dot && (
        <span
          aria-hidden="true"
          className={cn(
            "size-1.5 flex-none rounded-full",
            DOT[tone],
            pulse && "animate-[kn-pulse-dot_1.8s_ease-in-out_infinite]"
          )}
        />
      )}
      {icon && <span className="flex size-3 items-center justify-center [&>svg]:size-3">{icon}</span>}
      {children}
    </span>
  );
}
