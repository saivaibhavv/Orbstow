import { Check, Copy, ExternalLink, Globe, KeyRound, Lock, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Fold } from "@/knowns/lib/motion";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { Progress } from "@/knowns/ui/progress";
import { Select } from "@/knowns/ui/select";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { Switch } from "@/knowns/ui/switch";
import { useToast } from "@/knowns/ui/toast";
import { api, ApiError, messageOf } from "@/lib/api";
import { ago, baseName, bytes, dateTime, plural } from "@/lib/format";
import { useSnap } from "@/lib/store";
import type { Shareable, SharedLink, ShareTarget, LinkSettings } from "@/lib/types";
import { useAction } from "./common";
import { FileIcon } from "./media-tiles";
import { TurnOnSharing } from "./sharing-setup";

const DAY = 86_400_000;
const EVERY = 4_000;

export const settingsOf = (l: SharedLink): LinkSettings => ({
  open: l.open,
  expires: l.expires,
  max_downloads: l.max_downloads,
  view_only: l.view_only,
});

/** Why a link that is switched on does not open. */
export function ended(l: SharedLink): string | null {
  if (l.deleted) return "File deleted";
  if (l.expires !== null && l.expires <= Date.now()) return "Expired";
  if (l.max_downloads !== null && l.downloads >= l.max_downloads) return "Limit reached";
  return null;
}

export function useCopy() {
  const toast = useToast();
  return async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      toast({ title: "Link copied", tone: "success" });
      return true;
    } catch {
      toast({ title: "The link could not be copied. Select it and press Ctrl+C.", tone: "danger" });
      return false;
    }
  };
}

function LinkAddress({ link }: { link: SharedLink }) {
  const copy = useCopy();
  const [copied, setCopied] = useState(false);
  const { run } = useAction();
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(t);
  }, [copied]);
  return (
    <div className="flex gap-2">
      <Input
        readOnly
        size="lg"
        aria-label="Link"
        className="min-w-0 flex-1"
        value={link.url}
        onFocus={(e) => e.currentTarget.select()}
      />
      <Button size="lg" icon={copied ? <Check /> : <Copy />} onClick={() => void copy(link.url).then(setCopied)}>
        Copy
      </Button>
      <Button size="lg" variant="secondary" icon={<ExternalLink />} aria-label="Open the link" title="Open the link" onClick={() => void run("open", () => api.openUrl(link.url))} />
    </div>
  );
}

/** What happens to the link right now, or what is wrong with it. */
function LinkState({ link, uploading }: { link: SharedLink; uploading?: boolean }) {
  const job = useSnap((s) => s.sharing.jobs.find((j) => j.token === link.token));
  const end = ended(link);
  if (job) {
    return (
      <div role="status" className="grid gap-1.5 text-[12.5px] text-muted-foreground">
        <span className="truncate">{[job.step, job.name].filter(Boolean).join(" · ")}</span>
        {job.total_bytes > 0 && (
          <Progress size="sm" valueLabel="none" aria-label={job.step} value={job.done_bytes} max={job.total_bytes} />
        )}
      </div>
    );
  }
  if (link.problem) return <Alert tone="danger">{link.problem}</Alert>;
  if (end) return <Alert tone="warning">{end === "File deleted" ? "The file was deleted, so the link is empty." : `${end}. The link does not open any more.`}</Alert>;
  const text =
    link.waiting === 0
      ? [plural(link.opens, "visit"), plural(link.downloads, "download"), link.last_opened && `last opened ${ago(link.last_opened)}`].filter(Boolean).join(" · ")
      : uploading
        ? "Still uploading. The link can be sent already and opens when the upload is done."
        : "Getting ready. The link can be sent already.";
  return <p className="text-[12.5px] text-muted-foreground tabular-nums">{text}</p>;
}

function Option({ id, title, description, control, below }: { id?: string; title: string; description?: string; control?: React.ReactNode; below?: React.ReactNode }) {
  return (
    <div className="py-3">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 basis-[90px]">
          <label htmlFor={id} className="text-[13px] font-medium">
            {title}
          </label>
          {description && <div className="text-[12.5px] leading-snug text-muted-foreground">{description}</div>}
        </div>
        {control}
      </div>
      {below}
    </div>
  );
}

/** Password, end, limit and view only. Every change is saved at once. */
function LinkOptions({ link, convert, busy, save }: { link: SharedLink; convert: number; busy: boolean; save: (patch: Partial<LinkSettings>) => Promise<boolean> }) {
  const [asking, setAsking] = useState(false);
  const [password, setPassword] = useState("");
  const [picking, setPicking] = useState(false);
  const date = useRef<HTMLInputElement>(null);

  const until = link.expires !== null ? String(link.expires) : "";
  const limits = [...new Set([1, 5, 10, 25, 100, ...(link.max_downloads ? [link.max_downloads] : [])])].sort((a, b) => a - b);
  const setPass = async (value: string) => {
    if (await save({ password: value })) {
      setAsking(false);
      setPassword("");
    }
  };
  const today = new Date(Date.now() - new Date().getTimezoneOffset() * 60_000).toISOString().slice(0, 10);

  return (
    <div className="divide-y">
      <Option
        id="link-until"
        title="Ends"
        control={
          <Select
            id="link-until"
            className="w-[180px]"
            size="md"
            disabled={busy}
            value={picking ? "date" : until}
            onChange={(e) => {
              const v = e.target.value;
              setPicking(v === "date");
              if (v === "date") setTimeout(() => date.current?.focus(), 50);
              else if (v !== until) void save({ expires: v === "" ? null : v.startsWith("+") ? Date.now() + Number(v.slice(1)) * DAY : Number(v) });
            }}
            options={[
              { value: "", label: "Never" },
              ...(until ? [{ value: until, label: dateTime(link.expires!) }] : []),
              { value: "+1", label: "In 1 day" },
              { value: "+7", label: "In 7 days" },
              { value: "+30", label: "In 30 days" },
              { value: "date", label: "On a date" },
            ]}
          />
        }
        below={
          <Fold open={picking}>
            <form
              className="flex gap-2 px-0.5 pt-2.5 pb-1"
              onSubmit={(e) => {
                e.preventDefault();
                const [y, m, d] = (date.current?.value ?? "").split("-").map(Number);
                // To the end of that day.
                if (y && m && d) void save({ expires: new Date(y, m - 1, d, 23, 59, 59).getTime() }).then((ok) => ok && setPicking(false));
              }}
            >
              <Input ref={date} type="date" size="md" aria-label="Last day" min={today} required className="min-w-0 flex-1" />
              <Button size="md" type="submit" loading={busy}>
                Set
              </Button>
            </form>
          </Fold>
        }
      />
      <Option
        title="Password"
        description={link.has_password ? "Visitors have to enter it" : undefined}
        control={
          link.has_password && !asking ? (
            <span className="flex gap-1.5">
              <Button size="sm" variant="secondary" onClick={() => setAsking(true)}>
                Change
              </Button>
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => void setPass("")}>
                Remove
              </Button>
            </span>
          ) : (
            <Switch aria-label="Password" checked={asking || link.has_password} onCheckedChange={setAsking} />
          )
        }
        below={
          <Fold open={asking}>
            <form
              className="flex gap-2 px-0.5 pt-2.5 pb-1"
              onSubmit={(e) => {
                e.preventDefault();
                if (password) void setPass(password);
              }}
            >
              <div className="min-w-0 flex-1">
                <PasswordField size="md" purpose="new" icon={<KeyRound />} aria-label="Password for visitors" value={password} onChange={(e) => setPassword(e.target.value)} />
              </div>
              <Button size="md" type="submit" loading={busy} disabled={!password}>
                Set
              </Button>
            </form>
          </Fold>
        }
      />
      <Option
        id="link-limit"
        title="Downloads"
        control={
          <Select
            id="link-limit"
            className="w-[180px]"
            size="md"
            disabled={busy || link.view_only}
            value={link.max_downloads === null ? "" : String(link.max_downloads)}
            onChange={(e) => void save({ max_downloads: e.target.value ? Number(e.target.value) : null })}
            options={[{ value: "", label: "No limit" }, ...limits.map((n) => ({ value: String(n), label: `At most ${n}` }))]}
          />
        }
      />
      {(convert > 0 || link.playable) && (
        <Option
          title="Play in the browser"
          description={`Browsers do not know this format, so an MP4 copy is added.${convert > 0 && !link.playable ? ` Downloads ${bytes(convert)} and sends the copy.` : ""}`}
          control={<Switch aria-label="Play in the browser" checked={link.playable} disabled={busy} onCheckedChange={(playable) => void save({ playable })} />}
        />
      )}
      <Option
        title="View only"
        description="No download button. It cannot stop someone who really wants a copy."
        control={<Switch aria-label="View only" checked={link.view_only} disabled={busy} onCheckedChange={(view_only) => void save({ view_only })} />}
      />
    </div>
  );
}

function Access({ open, busy, onChange }: { open: boolean; busy: boolean; onChange: (open: boolean) => void }) {
  const options = [
    { value: false, icon: <Lock />, title: "Restricted", text: "Only you can open it" },
    { value: true, icon: <Globe />, title: "Anyone with the link", text: "No account or app needed" },
  ];
  return (
    <div role="radiogroup" aria-label="Who can open it" className="grid gap-2">
      {options.map((o) => (
        <button
          key={o.title}
          type="button"
          role="radio"
          aria-checked={open === o.value}
          tabIndex={open === o.value ? 0 : -1}
          disabled={busy}
          onClick={() => open !== o.value && onChange(o.value)}
          onKeyDown={(e) => {
            if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight"].includes(e.key)) return;
            e.preventDefault();
            const other = (e.currentTarget.nextElementSibling ?? e.currentTarget.previousElementSibling) as HTMLElement | null;
            other?.focus();
          }}
          className={cn(
            "flex items-center gap-3 rounded-[12px] border px-3.5 py-2.5 text-left transition-colors [&_svg]:size-4",
            focusRing,
            open === o.value ? "border-foreground/40 bg-muted/60" : "hover:bg-muted/40",
          )}
        >
          <span className={cn("grid size-8 flex-none place-items-center rounded-full", open === o.value && o.value ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400" : "bg-muted text-muted-foreground")}>
            {o.icon}
          </span>
          <span className="min-w-0 flex-1">
            <span className="block text-[13.5px] font-medium">{o.title}</span>
            <span className="block text-[12.5px] text-muted-foreground">{o.text}</span>
          </span>
          {open === o.value && <Check className="flex-none" aria-hidden="true" />}
        </button>
      ))}
    </div>
  );
}

/** Everything about one link: who can open it, its address and its rules. */
function Editor({ name, what, link, onLink }: { name: string; what: Shareable | null; link: SharedLink | null; onLink: (l: SharedLink) => void }) {
  const { busy, run } = useAction();
  const [consent, setConsent] = useState(false);
  const open = link?.open ?? false;

  const save = async (patch: Partial<LinkSettings>) => {
    const next = await run("save", () => {
      const set: LinkSettings = { ...(link ? settingsOf(link) : { open: false, expires: null, max_downloads: null, view_only: false }), ...patch };
      // A file on this PC is looked up again, so that the link gets its current content.
      // One film is worth the wait. In a folder there can be hundreds, so the user decides.
      if (!link && what?.kind === "file" && what.convert_bytes > 0) set.playable = true;
      return what && set.open && !open ? api.share(what.drive_id, what.path, set) : api.changeLink(link!.token, set);
    });
    if (next) onLink(next);
    return next !== undefined;
  };
  const change = (on: boolean) => {
    if (!on && consent) setConsent(false);
    else if (on && what && what.encrypted_bytes > 0) setConsent(true);
    // An ended link starts again without its old end.
    else void save({ open: on, ...(on && link?.expires && link.expires <= Date.now() ? { expires: null } : {}) });
  };

  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <Access open={open || consent} busy={busy !== null} onChange={change} />
      {consent && (
        <div className="grid gap-3 rounded-[12px] border border-amber-500/40 bg-amber-500/8 px-4 py-3.5">
          <p className="flex gap-2.5 text-[12.5px] leading-relaxed">
            <TriangleAlert className="mt-0.5 size-4 flex-none text-amber-600 dark:text-amber-400" />
            <span>
              This is encrypted, so nobody else can read it. To share it, Orbstow sends a readable copy of {bytes(what!.encrypted_bytes)} to your private channel. Your
              encrypted {what!.kind === "folder" ? "files stay" : "file stays"} as {what!.kind === "folder" ? "they are" : "it is"}, and the copy is deleted when you
              switch the link off.
            </span>
          </p>
          <div className="flex flex-wrap gap-2">
            <Button size="md" loading={busy === "save"} onClick={() => void save({ open: true, plain: true }).then((ok) => ok && setConsent(false))}>
              Share a readable copy
            </Button>
            <Button size="md" variant="ghost" onClick={() => setConsent(false)}>
              Cancel
            </Button>
          </div>
        </div>
      )}
      {link && open && (
        <>
          <div className="grid gap-2.5">
            <LinkAddress link={link} />
            <LinkState link={link} uploading={what?.uploading} />
          </div>
          <LinkOptions link={link} convert={what?.convert_bytes ?? 0} busy={busy !== null} save={save} />
        </>
      )}
      {!open && !consent && busy === null && (
        <p className="text-[12.5px] text-muted-foreground">
          {link ? `Nobody can open the link to “${name}”. Switching it on again keeps the same address.` : "Choose “Anyone with the link” to make a link."}
        </p>
      )}
    </div>
  );
}

/** Share a file or folder of this PC. */
export function SharePanel({ target }: { target: ShareTarget }) {
  const ready = useSnap((s) => s.sharing.ready);
  const jobs = useSnap((s) => s.sharing.jobs.length);
  const [what, setWhat] = useState<Shareable | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [missing, setMissing] = useState(0);
  const { drive_id, path } = target;
  // A late answer must not undo a change that was made meanwhile.
  const asked = useRef(0);

  const load = useCallback(async () => {
    const turn = ++asked.current;
    try {
      const r = await api.shareable(drive_id, path);
      if (turn !== asked.current) return;
      setWhat(r);
      setError(null);
    } catch (e) {
      if (turn !== asked.current) return;
      // Windows hands a file over a few seconds after it was saved.
      if (e instanceof ApiError && e.code === "not-found") setMissing((n) => n + 1);
      else setError(messageOf(e));
    }
  }, [drive_id, path]);

  useEffect(() => {
    void load();
    const t = setInterval(() => !document.hidden && void load(), EVERY);
    return () => {
      asked.current++;
      clearInterval(t);
    };
  }, [load, ready, jobs]);

  if (!what) {
    if (error) return <Alert tone="danger">{error}</Alert>;
    if (missing > 5) return <Alert tone="danger">{`“${baseName(path)}” is not on the drive any more.`}</Alert>;
    return (
      <div className="grid gap-3">
        <SkeletonList rows={2} label="Loading" />
        {missing > 0 && <p className="text-[12.5px] text-muted-foreground">Waiting until Windows has saved the file.</p>}
      </div>
    );
  }
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <div className="flex items-center gap-3">
        <FileIcon name={what.name} dir={what.kind === "folder"} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13.5px] font-medium" title={what.name}>
            {what.name}
          </div>
          <div className="text-[12.5px] text-muted-foreground tabular-nums">
            {what.kind === "folder" ? `${plural(what.files, "file")} · ${bytes(what.size)}` : bytes(what.size)}
          </div>
        </div>
      </div>
      {error && <Alert tone="danger">{error}</Alert>}
      {ready ? (
        <Editor
          name={what.name}
          what={what}
          link={what.link}
          onLink={(link) => {
            asked.current++;
            setWhat((w) => w && { ...w, link });
          }}
        />
      ) : (
        <TurnOnSharing />
      )}
    </div>
  );
}

export function ShareDialog({ target, onClose }: { target: ShareTarget | null; onClose: () => void }) {
  return (
    <Dialog open={target !== null} onOpenChange={onClose} size="md" title="Share" bodyClassName="px-5 pt-2 pb-5" sheet>
      {target && <SharePanel key={`${target.drive_id}${target.path}`} target={target} />}
    </Dialog>
  );
}

/** Settings of a link whose file is not on this PC, or was deleted. */
export function LinkDialog({ link, onClose, onChange }: { link: SharedLink | null; onClose: () => void; onChange: (l: SharedLink) => void }) {
  return (
    <Dialog open={link !== null} onOpenChange={onClose} size="md" title={link?.name ?? "Link"} bodyClassName="px-5 pt-2 pb-5" sheet>
      {link && <Editor name={link.name} what={null} link={link} onLink={onChange} />}
    </Dialog>
  );
}
