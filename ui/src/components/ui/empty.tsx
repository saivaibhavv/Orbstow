import type { ReactNode } from "react";
import { cn } from "../../lib/utils";

export function Empty({
  icon,
  title,
  description,
  actions,
  bordered = true,
  className,
}: {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  bordered?: boolean;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex w-full min-w-0 flex-col items-center justify-center gap-3.5 rounded-[16px] px-6 py-10 text-center",
        bordered && "border border-dashed border-border",
        className
      )}
    >
      {icon && (
        <div className="flex size-10 items-center justify-center rounded-xl bg-muted text-foreground [&_svg]:size-5">
          {icon}
        </div>
      )}
      <div className="flex max-w-sm flex-col items-center gap-1">
        <div className="text-[15px] font-semibold tracking-tight text-foreground">{title}</div>
        {description && (
          <p className="text-[13px] leading-relaxed text-muted-foreground">{description}</p>
        )}
      </div>
      {actions && <div className="flex flex-wrap items-center justify-center gap-2">{actions}</div>}
    </div>
  );
}
