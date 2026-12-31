import { cva } from "class-variance-authority";
import { useState, type ReactNode } from "react";
import { cn, focusRing } from "../../lib/utils";

export interface SwitchProps {
  checked?: boolean;
  defaultChecked?: boolean;
  onCheckedChange?: (checked: boolean) => void;
  label?: ReactNode;
  disabled?: boolean;
  id?: string;
  className?: string;
  "aria-label"?: string;
  tone?: "primary" | "emerald";
}

// Exact Knowns UI Switch: 34x20px (w-8.5 h-5), 16px thumb with glide spring & horizontal press stretch.
export const switchVariants = cva(
  "relative inline-flex h-[20px] w-[34px] flex-none cursor-pointer items-center rounded-full p-[2px] transition-colors duration-(--kn-dur-fast) ease-(--kn-ease-out) motion-reduce:transition-none disabled:cursor-not-allowed disabled:opacity-50",
  {
    variants: {
      on: {
        true: "bg-[color:var(--kn-accent,var(--primary))]",
        false: "bg-[color-mix(in_srgb,var(--foreground)_18%,transparent)]",
      },
      tone: {
        primary: "",
        emerald: "",
      },
    },
    compoundVariants: [
      { on: true, tone: "emerald", className: "bg-emerald-500" },
    ],
    defaultVariants: { on: false, tone: "primary" },
  }
);

export function Switch({
  checked,
  defaultChecked = false,
  onCheckedChange,
  label,
  disabled,
  id,
  className,
  tone = "primary",
  ...aria
}: SwitchProps) {
  const [own, setOwn] = useState(defaultChecked);
  const [pressed, setPressed] = useState(false);
  const on = checked ?? own;
  const isPressed = pressed && !disabled;

  const toggle = () => {
    if (disabled) return;
    const next = !on;
    if (checked === undefined) setOwn(next);
    onCheckedChange?.(next);
  };

  const control = (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={aria["aria-label"]}
      disabled={disabled}
      data-state={on ? "checked" : "unchecked"}
      onClick={toggle}
      onPointerDown={(e) => {
        if (!disabled && e.button === 0) setPressed(true);
      }}
      onPointerUp={() => setPressed(false)}
      onPointerCancel={() => setPressed(false)}
      onPointerLeave={() => setPressed(false)}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.preventDefault();
        else if (e.key === " " && !disabled) setPressed(true);
      }}
      onKeyUp={(e) => {
        if (e.key === " ") setPressed(false);
      }}
      onBlur={() => setPressed(false)}
      className={cn(switchVariants({ on, tone }), focusRing)}
    >
      <span
        aria-hidden="true"
        data-slot="switch-thumb"
        className={cn(
          "block size-4 translate-x-0 transition-[translate] duration-(--kn-dur-glide) ease-(--kn-ease-glide) motion-reduce:transition-none",
          on && "translate-x-[14px]"
        )}
      >
        <span
          className={cn(
            "block size-full rounded-full bg-white shadow-[0_1px_2px_rgb(0_0_0/0.28)] transition-transform duration-(--kn-dur-fast) ease-(--kn-ease-out) motion-reduce:transition-none",
            on ? "origin-right" : "origin-left",
            on && tone === "primary" && "dark:bg-[var(--kn-accent-foreground,var(--primary-foreground))]",
            isPressed && "scale-x-[1.15] scale-y-[0.94] motion-reduce:scale-100"
          )}
        />
      </span>
    </button>
  );

  if (!label) return <span className={cn("relative inline-flex", className)}>{control}</span>;
  return (
    <label
      onPointerDown={(e) => {
        if (!disabled && e.button === 0) setPressed(true);
      }}
      onPointerUp={() => setPressed(false)}
      onPointerCancel={() => setPressed(false)}
      onPointerLeave={() => setPressed(false)}
      className={cn("inline-flex cursor-pointer items-center gap-2.5 text-[13.5px]", className)}
    >
      {control}
      <span>{label}</span>
    </label>
  );
}
