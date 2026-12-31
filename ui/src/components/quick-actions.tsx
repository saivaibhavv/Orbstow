import { Liquid } from "liquid-gooey";
import { FilePlus2, FolderUp, HardDrive, Plus } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { api } from "@/lib/api";
import { useEffects } from "@/lib/effects";
import { plural } from "@/lib/format";
import { lastFolder, useNav } from "@/lib/nav";
import { useActiveId } from "@/lib/store";
import { useAction } from "./common";

/** The round + button. Its actions split off from it like drops. */
export function QuickActions() {
  const [open, setOpen] = useState(false);
  const { page, newDrive } = useNav();
  const drive = useActiveId();
  const { busy, run } = useAction();
  const effects = useEffects();
  const root = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => !root.current?.contains(e.target as Node) && setOpen(false);
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpen(false);
      toggle.current?.focus();
    };
    addEventListener("pointerdown", outside);
    addEventListener("keydown", escape);
    return () => {
      removeEventListener("pointerdown", outside);
      removeEventListener("keydown", escape);
    };
  }, [open]);

  const add = (folders: boolean) => {
    const folder = (page === "files" && lastFolder.get(drive!)) || "/";
    void run("add", () => api.pickAndAdd(drive!, folder, folders), (n) => (n ? `${plural(n, "file")} added` : undefined));
  };
  const actions: { label: string; icon: ReactNode; run: () => void }[] = [
    ...(drive
      ? [
          { label: "Add files", icon: <FilePlus2 />, run: () => add(false) },
          { label: "Add a folder", icon: <FolderUp />, run: () => add(true) },
        ]
      : []),
    { label: "Add a drive", icon: <HardDrive />, run: () => newDrive() },
  ];
  const transition = effects === "none" ? { duration: 0 } : "bouncy";

  return (
    <div ref={root} className={cn("fixed right-5 bottom-[88px] z-30 md:right-7 md:bottom-7", page === "drives" && "max-md:hidden")}>
      <Liquid
        blur={6}
        contrast={18}
        filterPadding={200}
        fill="var(--primary)"
        shadow="0 6px 18px rgba(0,0,0,.22)"
        className="relative size-12"
      >
        {actions.map((a, i) => (
          <Liquid.Item
            key={a.label}
            x={0}
            y={open ? -58 * (i + 1) : 0}
            transition={transition}
            delay={open ? i * 30 : 0}
            className="absolute inset-0 grid place-items-center"
          >
            <button
              type="button"
              tabIndex={open ? 0 : -1}
              aria-hidden={!open}
              aria-label={a.label}
              onClick={() => {
                setOpen(false);
                a.run();
              }}
              className={cn(
                "group grid size-11 place-items-center rounded-full text-primary-foreground [&_svg]:size-[18px]",
                focusRing,
                !open && "pointer-events-none",
              )}
            >
              <span className={cn("transition-opacity duration-(--kn-dur-fast)", open ? "opacity-100" : "opacity-0")}>{a.icon}</span>
              <span
                aria-hidden="true"
                className={cn(
                  "pointer-events-none absolute right-full mr-2.5 rounded-lg border bg-popover px-2.5 py-1 text-[12.5px] font-medium whitespace-nowrap text-foreground shadow-md transition-opacity duration-(--kn-dur-base)",
                  open ? "opacity-100" : "opacity-0",
                )}
              >
                {a.label}
              </span>
            </button>
          </Liquid.Item>
        ))}
        <Liquid.Item x={0} y={0} className="absolute inset-0">
          <button
            ref={toggle}
            type="button"
            aria-label={open ? "Close" : "Add"}
            aria-expanded={open}
            aria-busy={busy !== null}
            onClick={() => setOpen(!open)}
            className={cn("grid size-12 place-items-center rounded-full text-primary-foreground", focusRing)}
          >
            <Plus className={cn("size-5 transition-transform duration-(--kn-dur-base) ease-(--kn-ease-spring)", open && "rotate-45")} />
          </button>
        </Liquid.Item>
      </Liquid>
    </div>
  );
}
