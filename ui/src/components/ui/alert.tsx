import { useState, type ReactNode } from "react";
import { cn, focusRing } from "../../lib/utils";
import { Button } from "./button";

export type AlertTone = "info" | "success" | "warning" | "danger";

const TONE_COLOR: Record<AlertTone, string> = {
  info: "text-sky-600 dark:text-sky-400",
  success: "text-emerald-600 dark:text-emerald-400",
  warning: "text-amber-600 dark:text-amber-400",
  danger: "text-red-600 dark:text-red-400",
};

const GLYPH: Record<AlertTone, ReactNode> = {
  info: (
    <>
      <circle cx="8" cy="8" r="6.25" />
      <path d="M8 7.25v3.5M8 5.2v.05" />
    </>
  ),
  success: (
    <>
      <circle cx="8" cy="8" r="6.25" />
      <path d="M5.4 8.2l1.8 1.8 3.4-3.7" />
    </>
  ),
  warning: (
    <>
      <path d="M8 2.2l6 10.6H2z" />
      <path d="M8 6.6v2.6M8 11v.05" />
    </>
  ),
  danger: (
    <>
      <path d="M5.2 1.9h5.6l3.3 3.3v5.6l-3.3 3.3H5.2L1.9 10.8V5.2z" />
      <path d="M8 5.3v3.2M8 10.5v.05" />
    </>
  ),
};

export function Alert({
  tone = "info",
  title,
  children,
  action,
  onDismiss,
  className,
}: {
  tone?: AlertTone;
  title?: ReactNode;
  children?: ReactNode;
  action?: { label: string; onClick: () => void };
  onDismiss?: () => void;
  className?: string;
}) {
  const [hidden, setHidden] = useState(false);
  if (hidden) return null;
  return (
    <div
      role={tone === "warning" || tone === "danger" ? "alert" : "status"}
      data-tone={tone}
      className={cn(
        "flex gap-3 rounded-[12px] border border-border bg-card p-3.5 text-[13px] leading-relaxed text-card-foreground",
        className
      )}
    >
      <span
        aria-hidden="true"
        className={cn("mt-px flex size-5 flex-none items-center justify-center", TONE_COLOR[tone])}
      >
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className="size-[18px]">
          {GLYPH[tone]}
        </svg>
      </span>
      <div className="min-w-0 flex-1">
        {title && <div className="font-medium text-foreground">{title}</div>}
        {children && <div className={cn(title && "mt-0.5 text-muted-foreground")}>{children}</div>}
        {action && (
          <div className="mt-2.5">
            <Button variant="secondary" size="sm" onClick={action.onClick}>
              {action.label}
            </Button>
          </div>
        )}
      </div>
      {onDismiss && (
        <button
          type="button"
          aria-label="Dismiss"
          onClick={() => {
            setHidden(true);
            onDismiss();
          }}
          className={cn(
            "-m-1 flex size-7 flex-none cursor-pointer items-center justify-center rounded-lg text-muted-foreground transition-colors duration-(--kn-dur-fast) hover:bg-muted hover:text-foreground",
            focusRing
          )}
        >
          <svg viewBox="0 0 16 16" aria-hidden="true" className="size-3.5">
            <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" fill="none" />
          </svg>
        </button>
      )}
    </div>
  );
}
