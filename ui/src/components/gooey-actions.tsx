import { FolderPlus, FolderSync, HardDrive, Plus } from "lucide-react";
import { useEffect, useState } from "react";
import { cn, focusRing } from "../lib/utils";

/**
 * Clean, clip-free floating quick-action speed dial (`+` button).
 * Expands vertically with labeled pill actions on staggered glide curves — zero SVG filter clipping
 * or distorted edges. Dismisses cleanly on Escape or outside click.
 */
export function GooeyQuickActions({
  isDark: _isDark,
  onNewDrive,
  onNewFolder,
  onSync,
}: {
  isDark: boolean;
  onNewDrive: () => void;
  onNewFolder: () => void;
  onSync: () => void;
}) {
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  const actions = [
    { label: "New drive", icon: HardDrive, onClick: onNewDrive, delay: 0 },
    { label: "New folder", icon: FolderPlus, onClick: onNewFolder, delay: 35 },
    { label: "Sync chats", icon: FolderSync, onClick: onSync, delay: 70 },
  ];

  return (
    <>
      {open && (
        <div
          aria-hidden="true"
          className="fixed inset-0 z-30"
          onClick={() => setOpen(false)}
        />
      )}
      <div className="fixed right-6 bottom-6 z-40 flex flex-col items-end gap-2.5">
        {/* Stacked action pills */}
        <div
          className={cn(
            "flex flex-col items-end gap-2",
            !open && "pointer-events-none"
          )}
          aria-hidden={!open}
        >
          {actions.map((action) => {
            const Icon = action.icon;
            return (
              <button
                key={action.label}
                type="button"
                tabIndex={open ? 0 : -1}
                onClick={() => {
                  setOpen(false);
                  action.onClick();
                }}
                style={{
                  transitionDelay: open ? `${action.delay}ms` : "0ms",
                }}
                className={cn(
                  "flex h-10 cursor-pointer items-center gap-2.5 rounded-full border border-border bg-card pr-3.5 pl-3 text-[13px] font-medium whitespace-nowrap text-foreground shadow-lg",
                  "transition-[opacity,transform,background-color] duration-(--kn-dur) ease-(--kn-ease-out) hover:bg-field",
                  open
                    ? "translate-y-0 opacity-100"
                    : "translate-y-2 opacity-0",
                  focusRing
                )}
              >
                <span className="flex size-6 items-center justify-center rounded-full bg-field text-foreground">
                  <Icon className="size-3.5" />
                </span>
                <span>{action.label}</span>
              </button>
            );
          })}
        </div>

        {/* Main + trigger */}
        <button
          type="button"
          aria-expanded={open}
          aria-label={open ? "Close quick actions" : "Open quick actions"}
          onClick={() => setOpen((v) => !v)}
          className={cn(
            "flex size-12 cursor-pointer items-center justify-center rounded-full bg-primary text-primary-foreground shadow-[0_6px_20px_rgb(0_0_0/0.28)] transition-[opacity,brightness] duration-(--kn-dur-fast) ease-(--kn-ease-out) hover:opacity-92 active:brightness-95",
            focusRing
          )}
        >
          <Plus
            className={cn(
              "size-5 transition-transform duration-(--kn-dur) ease-(--kn-ease-out)",
              open && "rotate-45"
            )}
          />
        </button>
      </div>
    </>
  );
}
