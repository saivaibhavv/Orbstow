import type { HTMLAttributes } from "react";
import { cn } from "../../lib/utils";

type Div = HTMLAttributes<HTMLDivElement>;

export function Card({ className, ...rest }: Div) {
  return (
    <div
      className={cn(
        "rounded-[16px] border border-border bg-card text-[13px] text-card-foreground shadow-[0_1px_2px_rgb(0_0_0/0.04)]",
        className
      )}
      {...rest}
    />
  );
}

export function CardHeader({ className, ...rest }: Div) {
  return <div className={cn("flex flex-col gap-1.5 px-6 pt-5 pb-4", className)} {...rest} />;
}

export function CardTitle({ className, ...rest }: HTMLAttributes<HTMLHeadingElement>) {
  return <h3 className={cn("text-[15.5px] font-semibold leading-snug tracking-tight", className)} {...rest} />;
}

export function CardDescription({ className, ...rest }: HTMLAttributes<HTMLParagraphElement>) {
  return <p className={cn("text-[13px] leading-relaxed text-muted-foreground", className)} {...rest} />;
}

export function CardContent({ className, ...rest }: Div) {
  return <div className={cn("px-6 pb-5", className)} {...rest} />;
}
