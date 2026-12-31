import { cva } from "class-variance-authority";
import type { ButtonHTMLAttributes, MouseEvent, ReactNode, Ref } from "react";
import { cn, focusRing } from "../../lib/utils";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "destructive" | "quiet";
export type ButtonSize = "xs" | "sm" | "md" | "lg";

const VARIANT: Record<ButtonVariant, string> = {
  primary:
    "bg-[color:var(--kn-accent,var(--primary))] text-[color:var(--kn-accent-foreground,var(--primary-foreground))] shadow-[inset_0_1px_0_rgb(255_255_255/0.14),0_1px_2px_rgb(0_0_0/0.14),0_2px_6px_-2px_rgb(0_0_0/0.18)] not-disabled:hover:opacity-90 disabled:bg-transparent disabled:text-foreground disabled:shadow-[0_0_0_1px_var(--border)] dark:shadow-[inset_0_1px_0_rgb(255_255_255/0.6),0_1px_2px_rgb(0_0_0/0.4)]",
  secondary:
    "bg-card text-foreground shadow-[0_0_0_1px_var(--border),0_1px_2px_rgb(0_0_0/0.05)] not-disabled:hover:bg-[color-mix(in_srgb,var(--muted)_65%,var(--card))] dark:bg-[color-mix(in_srgb,var(--muted)_55%,var(--card))] dark:not-disabled:hover:bg-muted",
  ghost:
    "text-muted-foreground not-disabled:hover:bg-[color-mix(in_srgb,var(--muted)_75%,transparent)] not-disabled:hover:text-foreground",
  destructive:
    "bg-red-500/[0.08] text-red-700 shadow-[0_0_0_1px_rgb(239_68_68/0.16)] not-disabled:hover:bg-red-500/[0.14] dark:bg-red-500/12 dark:text-red-300 dark:shadow-[0_0_0_1px_rgb(248_113_113/0.2)] dark:not-disabled:hover:bg-red-500/18",
  quiet: "text-muted-foreground not-disabled:hover:text-foreground",
};

// Exact Knowns UI heights: 24 / 28 / 32 / 36px; lg uses 10px radius.
const SIZE: Record<ButtonSize, string> = {
  xs: "h-6 gap-1 rounded-[7px] px-2 text-[12px] [&_svg]:size-3.5",
  sm: "h-7 gap-1.5 rounded-[8px] px-3 text-[12.5px] [&_svg]:size-3.5",
  md: "h-8 gap-2 rounded-[9px] px-3.5 text-[13.5px] [&_svg]:size-4",
  lg: "h-9 gap-2 rounded-[10px] px-4.5 text-[14px] [&_svg]:size-[17px]",
};
const SQUARE: Record<ButtonSize, string> = {
  xs: "w-6 px-0",
  sm: "w-7 px-0",
  md: "w-8 px-0",
  lg: "w-9 px-0",
};
const QUIET_SIZE: Record<ButtonSize, string> = {
  xs: "gap-1 rounded-[5px] px-0.5 text-[12px] [&_svg]:size-3",
  sm: "gap-1 rounded-[5px] px-0.5 text-[12.5px] [&_svg]:size-3.5",
  md: "gap-1.5 rounded-[6px] px-0.5 text-[13.5px] [&_svg]:size-4",
  lg: "gap-1.5 rounded-[6px] px-0.5 text-sm [&_svg]:size-[17px]",
};

const SIZES = ["xs", "sm", "md", "lg"] as const;
const CHIPS = ["primary", "secondary", "ghost", "destructive"] as const;

export const buttonVariants = cva(
  [
    "inline-flex flex-none cursor-pointer items-center justify-center overflow-hidden font-medium tracking-[0.005em] whitespace-nowrap select-none",
    "transition-[background-color,color,box-shadow,scale,opacity] duration-(--kn-dur-fast) ease-(--kn-ease-out)",
    "disabled:cursor-not-allowed disabled:opacity-50 [&_svg]:flex-none",
    focusRing,
  ],
  {
    variants: {
      variant: VARIANT,
      size: { xs: "", sm: "", md: "", lg: "" },
      square: { true: "", false: "" },
    },
    compoundVariants: [
      // Avoid subpixel border-radius ringing artifacts during press; use crisp subtle opacity/depth feedback.
      { variant: [...CHIPS], class: "not-disabled:active:opacity-90 not-disabled:active:brightness-95 dark:not-disabled:active:brightness-110" },
      ...SIZES.flatMap((size) => [
        { variant: [...CHIPS], size, class: SIZE[size] },
        { variant: "quiet" as const, size, class: QUIET_SIZE[size] },
        { variant: [...CHIPS], size, square: true, class: SQUARE[size] },
      ]),
    ],
    defaultVariants: { variant: "primary", size: "lg", square: false },
  }
);

function SpinnerGlyph() {
  return (
    <svg viewBox="0 0 16 16" fill="none" className="size-[1em] animate-spin" aria-hidden="true">
      <circle cx="8" cy="8" r="6" stroke="currentColor" strokeOpacity="0.25" strokeWidth="2" />
      <path d="M14 8a6 6 0 0 0-6-6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
  icon?: ReactNode;
  iconRight?: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}

export function Button({
  variant = "primary",
  size = "lg",
  loading = false,
  icon,
  iconRight,
  className,
  children,
  onClick,
  type = "button",
  ...rest
}: ButtonProps) {
  const square = children === undefined || children === null || children === false;
  const left = loading ? <SpinnerGlyph /> : icon;
  return (
    <button
      type={type}
      aria-busy={loading || undefined}
      onClick={(e: MouseEvent<HTMLButtonElement>) => {
        if (loading) {
          e.preventDefault();
          return;
        }
        onClick?.(e);
      }}
      className={cn(
        buttonVariants({ variant, size, square }),
        loading && "relative cursor-progress",
        className
      )}
      {...rest}
    >
      {left && <span aria-hidden="true" className="contents">{left}</span>}
      {!square && <span className="relative">{children}</span>}
      {iconRight && <span aria-hidden="true" className="contents">{iconRight}</span>}
      {loading && !square && (
        <span
          aria-hidden="true"
          className="pointer-events-none absolute inset-y-0 -left-1/2 w-1/2 bg-linear-to-r from-transparent via-[color-mix(in_srgb,var(--background)_40%,transparent)] to-transparent animate-[kn-shimmer_1.3s_ease-in-out_infinite] motion-reduce:hidden"
        />
      )}
    </button>
  );
}
