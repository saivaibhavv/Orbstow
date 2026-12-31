import { createContext, useContext, useId, useState, type ReactNode } from "react";
import { cn, focusRing } from "../../lib/utils";

const AccordionCtx = createContext<{ open: Set<string>; toggle: (v: string) => void; id: string } | null>(null);
const ItemCtx = createContext<string | null>(null);

export function Accordion({
  defaultValue,
  children,
  className,
}: {
  defaultValue?: string;
  children: ReactNode;
  className?: string;
}) {
  const [open, setOpen] = useState<Set<string>>(() => new Set(defaultValue ? [defaultValue] : []));
  const id = useId();
  const toggle = (v: string) => {
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(v)) next.delete(v);
      else next.add(v);
      return next;
    });
  };
  return (
    <AccordionCtx.Provider value={{ open, toggle, id }}>
      <div className={cn("flex flex-col divide-y divide-border", className)}>{children}</div>
    </AccordionCtx.Provider>
  );
}

export function AccordionItem({ value, children, className }: { value: string; children: ReactNode; className?: string }) {
  const ctx = useContext(AccordionCtx);
  return (
    <ItemCtx.Provider value={value}>
      <div data-open={ctx?.open.has(value) || undefined} className={className}>
        {children}
      </div>
    </ItemCtx.Provider>
  );
}

export function AccordionTrigger({ children, className }: { children: ReactNode; className?: string }) {
  const ctx = useContext(AccordionCtx)!;
  const value = useContext(ItemCtx)!;
  const on = ctx.open.has(value);
  return (
    <button
      type="button"
      aria-expanded={on}
      aria-controls={`${ctx.id}-${value}`}
      onClick={() => ctx.toggle(value)}
      className={cn(
        "flex w-full cursor-pointer items-center justify-between gap-4 py-3.5 text-left text-[13.5px] font-medium text-foreground transition-colors duration-(--kn-dur-fast) hover:text-foreground",
        focusRing,
        className
      )}
    >
      <span className="flex items-center gap-2.5">{children}</span>
      <svg
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        aria-hidden="true"
        className={cn(
          "size-4 shrink-0 text-muted-foreground transition-transform duration-(--kn-dur) ease-(--kn-ease-out)",
          on && "rotate-180"
        )}
      >
        <path d="M4 6.5 8 10.5 12 6.5" />
      </svg>
    </button>
  );
}

export function AccordionContent({ children, className }: { children: ReactNode; className?: string }) {
  const ctx = useContext(AccordionCtx)!;
  const value = useContext(ItemCtx)!;
  const on = ctx.open.has(value);
  return (
    <div
      id={`${ctx.id}-${value}`}
      role="region"
      aria-hidden={!on}
      className={cn(
        "grid motion-reduce:transition-none",
        on
          ? "grid-rows-[1fr] opacity-100 [transition:grid-template-rows_var(--kn-dur-glide)_var(--kn-ease-glide),opacity_var(--kn-dur)_var(--kn-ease-out)]"
          : "grid-rows-[0fr] opacity-0 transition-[grid-template-rows,opacity] duration-(--kn-dur-fast) ease-(--kn-ease-out)"
      )}
    >
      <div className="min-h-0 overflow-hidden">
        <div className={cn("pb-4 pt-1", className)}>{children}</div>
      </div>
    </div>
  );
}
