import { createContext, useCallback, useContext, useRef, useState, type ReactNode } from "react";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { RadioGroup } from "@/knowns/ui/radio-group";
import { useToast } from "@/knowns/ui/toast";
import { api } from "@/lib/api";
import { plural } from "@/lib/format";
import type { SameName } from "@/lib/types";
import { useAction } from "./common";

interface AddFiles {
  /** Lets the user choose files or folders of this PC and adds them. */
  pick: (driveId: string, folder: string, folders: boolean) => Promise<void>;
  /** Adds dropped files. */
  add: (driveId: string, folder: string, paths: string[]) => Promise<void>;
}

const Ctx = createContext<AddFiles | null>(null);
export const useAddFiles = () => useContext(Ctx)!;

const CHOICES: { value: SameName; label: string; description: string }[] = [
  { value: "replace", label: "Replace", description: "The old file is kept as an older version. Folders are merged." },
  { value: "keep-both", label: "Keep both", description: "The new one gets a number, like “Photo (2)”." },
  { value: "skip", label: "Skip", description: "Files that are already there stay as they are." },
];

const SHOWN = 4;

/** Adds files and asks first when a name is already taken. */
export function AddFilesProvider({ children }: { children: ReactNode }) {
  const toast = useToast();
  const { run } = useAction();
  const [taken, setTaken] = useState<string[]>([]);
  const [open, setOpen] = useState(false);
  const [choice, setChoice] = useState<SameName>("replace");
  const answer = useRef<(c: SameName | null) => void>(() => {});

  const ask = useCallback((names: string[]) => {
    answer.current(null);
    setTaken(names);
    setChoice("replace");
    setOpen(true);
    return new Promise<SameName | null>((resolve) => (answer.current = resolve));
  }, []);
  const close = (c: SameName | null) => {
    setOpen(false);
    answer.current(c);
  };

  const add = useCallback(
    async (driveId: string, folder: string, paths: string[]) => {
      if (paths.length === 0) return;
      const r = await run("add", async () => {
        const names = await api.takenNames(driveId, folder, paths);
        const same = names.length ? await ask(names) : "keep-both";
        return same && api.addFiles(driveId, folder, paths, same);
      });
      if (!r) return;
      if (r.failed.length) {
        toast({
          title: `${plural(r.failed.length, "file")} could not be added`,
          description: r.failed.slice(0, 3).join("\n"),
          tone: "warning",
          duration: 10000,
        });
      } else if (r.skipped) {
        toast({ title: `${plural(r.added, "file")} added, ${r.skipped} skipped` });
      }
    },
    [ask, run, toast],
  );
  const pick = useCallback(
    async (driveId: string, folder: string, folders: boolean) => {
      const paths = await run("pick", () => api.pickPaths(folders));
      if (paths) await add(driveId, folder, paths);
    },
    [add, run],
  );
  const [value] = useState<AddFiles>(() => ({ pick, add }));

  return (
    <Ctx.Provider value={value}>
      {children}
      <Dialog
        open={open}
        onOpenChange={() => close(null)}
        size="sm"
        title={taken.length === 1 ? "This name is already taken" : `${taken.length} names are already taken`}
        description={
          <span className="break-words">
            {taken.slice(0, SHOWN).join(", ")}
            {taken.length > SHOWN && ` and ${taken.length - SHOWN} more`}
          </span>
        }
        bodyClassName="px-5 pt-3 pb-1"
        footer={
          <>
            <Button variant="secondary" size="md" onClick={() => close(null)}>
              Cancel
            </Button>
            <Button size="md" onClick={() => close(choice)} data-autofocus>
              Continue
            </Button>
          </>
        }
      >
        <RadioGroup
          aria-label="What to do"
          variant="card"
          value={choice}
          onValueChange={(v) => setChoice(v as SameName)}
          options={CHOICES}
        />
      </Dialog>
    </Ctx.Provider>
  );
}
