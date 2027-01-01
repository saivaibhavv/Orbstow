import { Cable, Copy, HardDriveDownload, Lock, Power, Scissors, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from "@/knowns/ui/accordion";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Field, Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { RadioGroup } from "@/knowns/ui/radio-group";
import { Slider } from "@/knowns/ui/slider";
import { Switch } from "@/knowns/ui/switch";
import { useToast } from "@/knowns/ui/toast";
import { api, messageOf } from "@/lib/api";
import { count } from "@/lib/format";
import { refresh, useSnap } from "@/lib/store";
import type { DrivePatch, DriveProfile, MountEngine } from "@/lib/types";
import { Row, useRemoveDrive } from "./common";
import { ColorPicker, LetterPicker } from "./drive-form";

const CACHE = [5, 10, 25, 50, 100, 200];
const PARTS = [64, 256, 512, 1000, 1900];
const gb = (n: number) => `${n} GB`;
const part = (n: number) => (n < 1000 ? `${n} MB` : `${n / 1000} GB`);
const nearest = (stops: number[], n: number) =>
  stops.reduce((best, s, i) => (Math.abs(s - n) < Math.abs(stops[best]! - n) ? i : best), 0);

/** A slider over fixed stops that are not evenly spaced. */
export function StopSlider({
  label,
  stops,
  value,
  format,
  onCommit,
}: {
  label: string;
  stops: number[];
  value: number;
  format: (n: number) => string;
  onCommit: (n: number) => void;
}) {
  const [at, setAt] = useState(nearest(stops, value));
  useEffect(() => setAt(nearest(stops, value)), [stops, value]);
  return (
    <Slider
      aria-label={label}
      min={0}
      max={stops.length - 1}
      step={1}
      value={at}
      onValueChange={setAt}
      onValueCommit={(i) => onCommit(stops[i]!)}
      marks={stops.map((s, i) => ({ value: i, label: format(s) }))}
      formatValue={(i) => format(stops[i] ?? 0)}
      tooltip
      hideValue
    />
  );
}

export function EditDriveDialog({ id, onClose }: { id: string | null; onClose: () => void }) {
  const drive = useSnap((s) => s.config.drives.find((d) => d.id === id));
  // Keeps the content while the dialog closes.
  const [last, setLast] = useState(drive);
  useEffect(() => {
    if (drive) setLast(drive);
  }, [drive]);
  useEffect(() => {
    if (id && !drive) onClose();
  }, [id, drive, onClose]);
  const shown = drive ?? last;
  return (
    <Dialog
      open={!!drive}
      onOpenChange={onClose}
      title={shown ? `Settings of “${shown.label}”` : ""}
      bodyClassName="px-0 pt-1 pb-0"
      sheet
    >
      {shown && <DriveSettings key={shown.id} drive={shown} />}
    </Dialog>
  );
}

export function DriveSettings({ drive }: { drive: DriveProfile }) {
  const toast = useToast();
  const removal = useRemoveDrive();
  const safe = useSnap((s) => {
    const d = s.drives.find((x) => x.drive.id === drive.id);
    return d && { done: d.safe_files, all: d.stored_files };
  });
  const [label, setLabel] = useState(drive.label);
  const [saving, setSaving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [encrypting, setEncrypting] = useState(false);
  const [phrase, setPhrase] = useState("");
  const [repeat, setRepeat] = useState("");
  useEffect(() => setLabel(drive.label), [drive.label]);

  const save = async (key: string, patch: DrivePatch) => {
    setSaving(key);
    setError(null);
    try {
      await api.updateDrive(drive.id, patch);
      return true;
    } catch (e) {
      setError(messageOf(e));
      return false;
    } finally {
      await refresh();
      setSaving(null);
    }
  };

  const encrypt = async () => {
    if (!(await save("encrypt", { encryption_enabled: true, passphrase: phrase }))) return;
    setEncrypting(false);
    setPhrase("");
    setRepeat("");
    toast({ title: "New files are encrypted from now on", tone: "success" });
  };

  return (
    <div className="divide-y">
      <div className="grid gap-5 px-5 py-4">
        {error && (
          <Alert tone="danger" onDismiss={() => setError(null)}>
            {error}
          </Alert>
        )}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void save("label", { label });
          }}
        >
          <Field id={`label-${drive.id}`} label="Name">
            <div className="flex gap-2">
              <Input
                id={`label-${drive.id}`}
                size="lg"
                className="flex-1"
                maxLength={32}
                value={label}
                onChange={(e) => setLabel(e.target.value)}
              />
              <Button type="submit" loading={saving === "label"} disabled={!label.trim() || label.trim() === drive.label}>
                Save
              </Button>
            </div>
          </Field>
        </form>
        <div className="grid gap-2">
          <span className="text-[13px] font-medium">Letter</span>
          <LetterPicker value={drive.letter} own={drive.letter} onChange={(letter) => void save("letter", { letter })} />
        </div>
        <div className="grid gap-1.5">
          <span className="text-[13px] font-medium">Colour</span>
          <ColorPicker value={drive.color} onChange={(color) => void save("color", { color })} />
        </div>
      </div>
      <Row
        icon={<Power />}
        title="Connect when the app starts"
        control={
          <Switch
            aria-label="Connect when the app starts"
            checked={drive.auto_mount}
            disabled={saving === "auto"}
            onCheckedChange={(auto_mount) => void save("auto", { auto_mount })}
          />
        }
      />
      <Row
        icon={<HardDriveDownload />}
        title="Keep opened files on this PC"
        description="They open at once the next time. The oldest are removed when the limit is reached."
        control={
          <Switch
            aria-label="Keep opened files on this PC"
            checked={drive.cache_enabled}
            disabled={saving === "cache"}
            onCheckedChange={(cache_enabled) => void save("cache", { cache_enabled })}
          />
        }
        below={
          <Fold open={drive.cache_enabled}>
            <div className="px-1 pb-1">
              <StopSlider label="Limit" stops={CACHE} value={drive.cache_size_gb} format={gb} onCommit={(cache_size_gb) => void save("cache", { cache_size_gb })} />
            </div>
          </Fold>
        }
      />
      <Row
        icon={<Copy />}
        title="Keep a second copy on Telegram"
        description={
          <>
            Telegram copies the files into a second private channel itself, so nothing is uploaded twice. If a message is lost or damaged, the
            copy is used.
            {drive.safety_copies && safe && safe.all > 0 && (
              <span className="mt-1 block font-medium text-foreground tabular-nums">
                {safe.done >= safe.all ? "Every file has a second copy" : `${count(safe.done)} of ${count(safe.all)} files have a second copy`}
              </span>
            )}
          </>
        }
        control={
          <Switch
            aria-label="Keep a second copy on Telegram"
            checked={drive.safety_copies}
            disabled={saving === "safety"}
            onCheckedChange={(safety_copies) => void save("safety", { safety_copies })}
          />
        }
      />
      <Row
        icon={<Lock />}
        title="Encrypt files"
        description={
          drive.encryption_enabled
            ? "New files are encrypted before they leave this PC."
            : "Telegram then stores only unreadable data. Files that are already there stay as they are."
        }
        control={
          <Switch
            aria-label="Encrypt files"
            checked={drive.encryption_enabled || encrypting}
            disabled={saving === "encrypt"}
            onCheckedChange={(on) => {
              if (!on && drive.encryption_enabled) void save("encrypt", { encryption_enabled: false });
              else setEncrypting(on);
            }}
          />
        }
        below={
          <Fold open={encrypting && !drive.encryption_enabled}>
            <form
              className="grid gap-2.5"
              onSubmit={(e) => {
                e.preventDefault();
                if (phrase.length >= 8 && phrase === repeat) void encrypt();
              }}
            >
              <PasswordField
                aria-label="Passphrase"
                placeholder="Passphrase, at least 8 characters"
                purpose="new"
                size="lg"
                value={phrase}
                onChange={(e) => setPhrase(e.target.value)}
              />
              <PasswordField
                aria-label="Repeat passphrase"
                placeholder="Repeat passphrase"
                purpose="new"
                size="lg"
                invalid={repeat.length > 0 && repeat !== phrase}
                value={repeat}
                onChange={(e) => setRepeat(e.target.value)}
              />
              <p className="text-[12.5px] text-muted-foreground">Write it down. Without it the files cannot be opened on another PC.</p>
              <Button type="submit" className="justify-self-start" loading={saving === "encrypt"} disabled={phrase.length < 8 || phrase !== repeat}>
                Turn on
              </Button>
            </form>
          </Fold>
        }
      />
      <Accordion collapsible className="px-5">
        <AccordionItem value="advanced">
          <AccordionTrigger>Advanced</AccordionTrigger>
          <AccordionContent>
            <div className="-mx-5">
              <Row
                icon={<Scissors />}
                title="Size of parts"
                description="Larger files are split. Small parts repeat less work after a lost connection."
                below={
                  <div className="px-1 pb-1">
                    <StopSlider label="Size of parts" stops={PARTS} value={drive.part_size_mib} format={part} onCommit={(part_size_mib) => void save("part", { part_size_mib })} />
                  </div>
                }
              />
              <Row
                icon={<Cable />}
                title="Connection with Windows"
                below={
                  <RadioGroup
                    aria-label="Connection with Windows"
                    variant="card"
                    value={drive.mount_engine}
                    onValueChange={(v) => void save("engine", { mount_engine: v as MountEngine })}
                    options={[
                      { value: "auto", label: "Automatic", description: "WinFsp when it is installed, otherwise the Windows web client" },
                      { value: "rclone-winfsp", label: "WinFsp", description: "Fast, for files of any size" },
                      { value: "native-webdav", label: "Windows web client", description: "Needs no other program, but only for files up to 50 MB" },
                    ]}
                  />
                }
              />
            </div>
          </AccordionContent>
        </AccordionItem>
      </Accordion>
      <div className="px-5 py-4">
        <Button
          variant="ghost"
          size="md"
          icon={<Trash2 />}
          loading={removal.busy === drive.id}
          className="-ml-2.5 text-red-600 dark:text-red-400"
          onClick={() => void removal.remove(drive, (force) => api.removeDrive(drive.id, force))}
        >
          Remove from this PC
        </Button>
      </div>
    </div>
  );
}
