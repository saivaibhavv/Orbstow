import { CloudDownload, HardDrive, Lock } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Fold } from "@/knowns/lib/motion";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Empty } from "@/knowns/ui/empty";
import { Field, Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { SegmentedControl } from "@/knowns/ui/segmented-control";
import { Select } from "@/knowns/ui/select";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { Switch } from "@/knowns/ui/switch";
import { useToast } from "@/knowns/ui/toast";
import { api, ApiError, messageOf } from "@/lib/api";
import { plural } from "@/lib/format";
import { refresh, useSnap } from "@/lib/store";
import type { DiscoveredDrive } from "@/lib/types";
import { colorOf, DRIVE_COLORS } from "./common";

const LETTERS = [..."DEFGHIJKLMNOPQRSTUVWXYZ"];

/** All letters, with the ones Windows or another drive uses switched off. */
export function LetterPicker({ value, own, onChange }: { value: string; own?: string; onChange: (letter: string) => void }) {
  const used = useSnap((s) => s.used_letters);
  const drives = useSnap((s) => s.config.drives.map((d) => ({ letter: d.letter, label: d.label })));
  const name = useId();
  return (
    <div role="radiogroup" aria-label="Drive letter" className="grid grid-cols-[repeat(auto-fill,minmax(36px,1fr))] gap-1.5">
      {LETTERS.map((l) => {
        const drive = drives.find((d) => d.letter === l);
        const taken = l !== own && (drive ? `Used by “${drive.label}”` : used.includes(l) ? "Used by Windows" : null);
        return (
          <label
            key={l}
            title={taken || undefined}
            className={cn(
              "relative grid h-8 place-items-center rounded-[9px] border text-[13px] font-medium transition-colors duration-(--kn-dur-fast)",
              "has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-ring",
              taken
                ? "border-transparent text-muted-foreground/45 line-through"
                : value === l
                  ? "border-transparent bg-primary text-primary-foreground"
                  : "bg-field hover:border-muted-foreground/50",
            )}
          >
            <input
              type="radio"
              name={name}
              className="absolute inset-0 opacity-0"
              checked={value === l}
              disabled={!!taken}
              onChange={() => onChange(l)}
              aria-label={`${l}:`}
            />
            {l}
          </label>
        );
      })}
    </div>
  );
}

export function ColorPicker({ value, onChange }: { value: string; onChange: (color: string) => void }) {
  const name = useId();
  return (
    <div role="radiogroup" aria-label="Colour" className="flex gap-2.5 py-1">
      {DRIVE_COLORS.map((c) => (
        <label
          key={c}
          className={cn(
            "relative size-6 rounded-full ring-offset-2 ring-offset-popover transition-shadow duration-(--kn-dur-fast) has-focus-visible:outline-2 has-focus-visible:outline-offset-4 has-focus-visible:outline-ring",
            colorOf(c).dot,
            value === c && "ring-2 ring-foreground",
          )}
        >
          <input
            type="radio"
            name={name}
            className="absolute inset-0 opacity-0"
            checked={value === c}
            onChange={() => onChange(c)}
            aria-label={c}
          />
        </label>
      ))}
    </div>
  );
}

function useFreeLetter() {
  return useSnap((s) => {
    const taken = new Set([...s.used_letters, ...s.config.drives.map((d) => d.letter)]);
    return LETTERS.slice(1).find((l) => !taken.has(l)) ?? "";
  });
}

export function NewDriveDialog({ open, restore, onClose }: { open: boolean; restore?: boolean; onClose: () => void }) {
  const [mode, setMode] = useState<"new" | "restore">("new");
  useEffect(() => {
    if (open) setMode(restore ? "restore" : "new");
  }, [open, restore]);
  return (
    <Dialog
      open={open}
      onOpenChange={onClose}
      title="Add a drive"
      description={
        mode === "new"
          ? "It appears in Explorer with its own letter. Files are stored in private channels of your Telegram account."
          : "Bring back a drive from another PC or one you removed here."
      }
      bodyClassName="px-5 pt-2 pb-5"
      sheet
    >
      {open && (
        <div className="grid gap-5">
          <SegmentedControl
            aria-label="Kind"
            value={mode}
            onValueChange={(v) => setMode(v as typeof mode)}
            options={[
              { value: "new", label: "New drive", icon: <HardDrive /> },
              { value: "restore", label: "Restore a drive", icon: <CloudDownload /> },
            ]}
          />
          {mode === "new" ? <DriveForm onDone={onClose} /> : <RestoreList onDone={onClose} />}
        </div>
      )}
    </Dialog>
  );
}

function RestoreList({ onDone }: { onDone: () => void }) {
  const [found, setFound] = useState<DiscoveredDrive[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [picked, setPicked] = useState<DiscoveredDrive | null>(null);
  useEffect(() => {
    api.discoverDrives().then(setFound, (e) => setError(messageOf(e)));
  }, []);
  if (error) return <Alert tone="danger">{error}</Alert>;
  if (picked) return <DriveForm restore={picked} onBack={() => setPicked(null)} onDone={onDone} />;
  if (!found) return <SkeletonList rows={2} label="Looking for drives on Telegram" />;
  if (found.length === 0) {
    return <Empty size="sm" title="Nothing to restore" description="All drives in your Telegram accounts are already set up on this PC." />;
  }
  return (
    <ul className="grid gap-2">
      {found.map((d) => (
        <li key={d.tag}>
          <button
            type="button"
            onClick={() => setPicked(d)}
            className={cn("flex w-full items-center gap-3 rounded-[12px] border bg-field px-3.5 py-3 text-left transition-colors hover:border-muted-foreground/50", focusRing)}
          >
            <span className="grid size-8 place-items-center rounded-[9px] border bg-card">
              <HardDrive className="size-4 text-muted-foreground" />
            </span>
            <span className="min-w-0 flex-1">
              <span className="block truncate text-[13.5px] font-medium">{d.suggested_label}</span>
              <span className="block text-[12.5px] text-muted-foreground">{d.channels.length ? `${plural(d.channels.length, "folder")} on Telegram` : "On Telegram, no folders"}</span>
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

function DriveForm({ restore, onBack, onDone }: { restore?: DiscoveredDrive; onBack?: () => void; onDone: () => void }) {
  const toast = useToast();
  const accounts = useSnap((s) => s.config.accounts.filter((a) => a.connected));
  const free = useFreeLetter();
  const [label, setLabel] = useState(restore?.suggested_label ?? "");
  const open = useSnap((s) => !s.used_letters.includes(restore?.suggested_letter ?? "") && !s.config.drives.some((d) => d.letter === restore?.suggested_letter));
  const [letter, setLetter] = useState(restore?.suggested_letter && open ? restore.suggested_letter : free);
  const [color, setColor] = useState<string>(restore?.suggested_color ?? DRIVE_COLORS[0]);
  const [account, setAccount] = useState(accounts.length > 1 ? "" : (accounts[0]?.id ?? ""));
  const [encrypted, setEncrypted] = useState(false);
  const [passphrase, setPassphrase] = useState("");
  const [repeat, setRepeat] = useState("");
  const [mountNow, setMountNow] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);

  // For a restored drive the engine tells when the passphrase is needed.
  const mismatch = !restore && encrypted && repeat.length > 0 && repeat !== passphrase;
  const ready = label.trim() && letter && (!encrypted || (passphrase.length >= 8 && (restore || repeat === passphrase)));

  const submit = async () => {
    setBusy(true);
    setError(null);
    const drive = {
      label,
      letter,
      color,
      account_id: account || undefined,
      passphrase: encrypted ? passphrase : undefined,
      mount_now: false,
    };
    try {
      const d = restore ? await api.restoreDrive(restore.tag, drive) : await api.createDrive(drive);
      await refresh();
      toast({ title: restore ? `“${d.label}” is back` : `“${d.label}” is ready`, tone: "success" });
      onDone();
      // Connecting can take a while on a busy PC. The drive's card shows how it goes.
      if (mountNow) {
        const mounting = api.mount(d.id).catch((e) => toast({ title: messageOf(e), tone: "danger", duration: 8000 }));
        void mounting.finally(refresh);
        void refresh();
      }
    } catch (e) {
      const err = e instanceof ApiError ? e : new ApiError("failed", messageOf(e));
      if (restore && err.code === "auth") setEncrypted(true);
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="grid gap-5"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready && !busy) void submit();
      }}
    >
      <Field id="drive-name" label="Name" hint="Shown in Explorer. You can change it later.">
        <Input
          id="drive-name"
          size="lg"
          maxLength={32}
          placeholder="Personal"
          value={label}
          onChange={(e) => setLabel(e.target.value)}
          data-autofocus
          autoFocus
        />
      </Field>
      <div className="grid gap-2">
        <span className="text-[13px] font-medium">Letter</span>
        <LetterPicker value={letter} onChange={setLetter} />
      </div>
      <div className="grid gap-1.5">
        <span className="text-[13px] font-medium">Colour</span>
        <ColorPicker value={color} onChange={setColor} />
      </div>
      {!restore && accounts.length > 1 && (
        <Field id="drive-account" label="Telegram account" hint="With all accounts, each new folder goes to the next account in turn.">
          <Select
            id="drive-account"
            size="lg"
            value={account}
            onChange={(e) => setAccount(e.target.value)}
            options={[{ value: "", label: "Use all accounts" }, ...accounts.map((a) => ({ value: a.id, label: a.label }))]}
          />
        </Field>
      )}
      <div className="grid gap-3 rounded-[12px] border bg-field px-4 py-3.5">
        {!restore && (
          <label className="flex items-center gap-3">
            <Lock className="size-4 flex-none text-muted-foreground" />
            <span className="min-w-0 flex-1">
              <span className="block text-[13px] font-medium">Encrypt files</span>
              <span className="block text-[12.5px] text-muted-foreground">Telegram stores only unreadable data and no file names.</span>
            </span>
            <Switch checked={encrypted} onCheckedChange={setEncrypted} aria-label="Encrypt files" />
          </label>
        )}
        <Fold open={encrypted}>
          <div className="grid gap-3 pt-1">
            <PasswordField
              aria-label="Passphrase"
              placeholder={restore ? "Passphrase of this drive" : "Passphrase, at least 8 characters"}
              purpose={restore ? "current" : "new"}
              size="lg"
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
            />
            {!restore && (
              <>
                <PasswordField
                  aria-label="Repeat passphrase"
                  placeholder="Repeat passphrase"
                  purpose="new"
                  size="lg"
                  invalid={mismatch}
                  value={repeat}
                  onChange={(e) => setRepeat(e.target.value)}
                />
                <p className="text-[12.5px] text-muted-foreground">
                  Write it down. Nobody can open the files on another PC without it, not even we.
                </p>
              </>
            )}
          </div>
        </Fold>
        <label className="flex items-center gap-3">
          <HardDrive className="size-4 flex-none text-muted-foreground" />
          <span className="min-w-0 flex-1 text-[13px] font-medium">Connect right away</span>
          <Switch checked={mountNow} onCheckedChange={setMountNow} aria-label="Connect right away" />
        </label>
      </div>
      {error && <Alert tone={error.code === "auth" && !passphrase ? "info" : "danger"}>{error.message}</Alert>}
      <div className="flex justify-end gap-2">
        {onBack && (
          <Button variant="secondary" onClick={onBack} disabled={busy}>
            Back
          </Button>
        )}
        <Button type="submit" loading={busy} disabled={!ready}>
          {restore ? "Restore drive" : "Create drive"}
        </Button>
      </div>
    </form>
  );
}
