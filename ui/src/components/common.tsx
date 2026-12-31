import { createContext, useCallback, useContext, useRef, useState, type ReactNode } from "react";
import { cn } from "@/knowns/lib/utils";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { useToast } from "@/knowns/ui/toast";
import { ApiError, messageOf } from "@/lib/api";
import { refresh } from "@/lib/store";
import type { DriveProfile } from "@/lib/types";

export const DRIVE_COLORS = ["emerald", "sky", "amber", "violet", "rose"] as const;

const COLOR: Record<string, { dot: string; tile: string }> = {
  emerald: { dot: "bg-emerald-500", tile: "bg-emerald-500/12 text-emerald-700 dark:text-emerald-300" },
  sky: { dot: "bg-sky-500", tile: "bg-sky-500/12 text-sky-700 dark:text-sky-300" },
  amber: { dot: "bg-amber-500", tile: "bg-amber-500/14 text-amber-700 dark:text-amber-300" },
  violet: { dot: "bg-violet-500", tile: "bg-violet-500/12 text-violet-700 dark:text-violet-300" },
  rose: { dot: "bg-rose-500", tile: "bg-rose-500/12 text-rose-700 dark:text-rose-300" },
};
export const colorOf = (name: string) => COLOR[name] ?? COLOR.emerald!;

/** The drive letter on the drive's colour. */
export function DriveTile({ drive, large }: { drive: Pick<DriveProfile, "letter" | "color">; large?: boolean }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "grid flex-none place-items-center font-semibold tabular-nums",
        large ? "size-11 rounded-[12px] text-[17px]" : "size-8 rounded-[9px] text-[13px]",
        colorOf(drive.color).tile,
      )}
    >
      {drive.letter}:
    </span>
  );
}

export function PageHeader({ title, description, actions }: { title: string; description?: ReactNode; actions?: ReactNode }) {
  return (
    <header className="mb-5 flex flex-wrap items-end justify-between gap-x-4 gap-y-3">
      <div className="min-w-0">
        <h1 className="text-[20px] leading-tight font-semibold tracking-tight">{title}</h1>
        {description && <p className="mt-1 text-[13px] text-muted-foreground">{description}</p>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </header>
  );
}

/** A setting: icon tile, name and explanation on the left, its control on the right. */
export function Row({
  icon,
  title,
  description,
  control,
  below,
}: {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  control?: ReactNode;
  /** A wide control that needs its own line. */
  below?: ReactNode;
}) {
  return (
    <div className="px-5 py-4">
      <div className="flex items-center gap-3.5">
        {icon && (
          <span className="grid size-8 flex-none place-items-center rounded-[9px] border bg-field text-muted-foreground [&_svg]:size-4">
            {icon}
          </span>
        )}
        <div className="min-w-0 flex-1">
          <div className="text-[13.5px] font-medium">{title}</div>
          {description && <div className="mt-0.5 text-[12.5px] leading-relaxed text-muted-foreground">{description}</div>}
        </div>
        {control && <div className="flex-none">{control}</div>}
      </div>
      {below && <div className={cn("mt-3.5", icon && "sm:pl-[46px]")}>{below}</div>}
    </div>
  );
}

/**
 * Runs a command and reports failures. `busy` is the key of the running action, so a list can show
 * the spinner on the right row. Resolves to undefined when the command failed.
 */
export function useAction() {
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const run = useCallback(
    async <T,>(key: string, f: () => Promise<T>, done?: string | ((r: T) => string | undefined)): Promise<T | undefined> => {
      setBusy(key);
      try {
        const r = await f();
        const title = typeof done === "function" ? done(r) : done;
        if (title) toast({ title, tone: "success" });
        return r;
      } catch (e) {
        toast({ title: messageOf(e), tone: "danger", duration: 8000 });
        return undefined;
      } finally {
        setBusy(null);
        void refresh();
      }
    },
    [toast],
  );
  return { busy, run };
}

interface Question {
  title: string;
  description: ReactNode;
  confirm: string;
  danger?: boolean;
}

const ConfirmCtx = createContext<(q: Question) => Promise<boolean>>(async () => false);
export const useConfirm = () => useContext(ConfirmCtx);

export function ConfirmProvider({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState<Question | null>(null);
  const answer = useRef<(ok: boolean) => void>(() => {});
  const ask = useCallback(
    (next: Question) =>
      new Promise<boolean>((resolve) => {
        answer.current(false);
        answer.current = resolve;
        setQ(next);
        setOpen(true);
      }),
    [],
  );
  const close = (ok: boolean) => {
    setOpen(false);
    answer.current(ok);
  };
  return (
    <ConfirmCtx.Provider value={ask}>
      {children}
      <Dialog
        open={open}
        onOpenChange={() => close(false)}
        title={q?.title}
        description={q?.description}
        size="sm"
        footer={
          <>
            <Button variant="secondary" size="md" onClick={() => close(false)} data-autofocus>
              Cancel
            </Button>
            <Button variant={q?.danger ? "destructive" : "primary"} size="md" onClick={() => close(true)}>
              {q?.confirm}
            </Button>
          </>
        }
      />
    </ConfirmCtx.Provider>
  );
}

/** Removes a drive after asking, and asks again when files would be lost. */
export function useRemoveDrive() {
  const ask = useConfirm();
  const { busy, run } = useAction();
  const remove = async (drive: DriveProfile, call: (force: boolean) => Promise<void>) => {
    const ok = await ask({
      title: `Remove “${drive.label}” from this PC?`,
      description: "All files stay on Telegram. You can bring the drive back at any time with “Restore a drive”.",
      confirm: "Remove drive",
      danger: true,
    });
    if (!ok) return;
    await run(
      drive.id,
      async () => {
        try {
          await call(false);
        } catch (e) {
          if (!(e instanceof ApiError) || e.code !== "refused") throw e;
          const sure = await ask({
            title: "Some files are not on Telegram yet",
            description: `${e.message}. Wait for the uploads to finish, or remove the drive and lose them.`,
            confirm: "Remove and lose files",
            danger: true,
          });
          if (!sure) return false;
          await call(true);
        }
        return true;
      },
      (done) => (done ? `“${drive.label}” was removed from this PC` : undefined),
    );
  };
  return { busy, remove };
}
