import { CalendarClock, Check, Copy, Download, ExternalLink, Eye, Film, Globe, KeyRound, Link2, QrCode, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { Alert } from "@/knowns/ui/alert";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { Popover } from "@/knowns/ui/popover";
import { Progress } from "@/knowns/ui/progress";
import { Select } from "@/knowns/ui/select";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { Switch } from "@/knowns/ui/switch";
import { useToast } from "@/knowns/ui/toast";
import { api, ApiError, messageOf } from "@/lib/api";
import { baseName, bytes, count, plural } from "@/lib/format";
import { useSnap } from "@/lib/store";
import type { Shareable, SharedLink, ShareTarget, LinkSettings } from "@/lib/types";
import { useAction } from "./common";
import { LinkVisits } from "./link-visits";
import { LinkEndButton, LinkEndPicker } from "./link-end";
import { FileIcon } from "./media-tiles";
import { TurnOnSharing } from "./sharing-setup";

const EVERY = 4_000;

export const settingsOf = (l: SharedLink): LinkSettings => ({
  open: l.open,
  expires: l.expires,
  max_downloads: l.max_downloads,
  view_only: l.view_only,
});

/** Why a link that is switched on does not open. */
export function ended(l: SharedLink): string | null {
  // What was sent of a file on a PC stays in the link.
  if (l.deleted && l.pc === null) return "File deleted";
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

/** Pages that show the link right now. */
export function Watching({ link }: { link: SharedLink }) {
  if (!link.watching) return null;
  return (
    <span className="inline-flex items-center gap-1.5 text-[12.5px] whitespace-nowrap text-emerald-700 tabular-nums dark:text-emerald-400">
      <span aria-hidden="true" className="size-1.5 rounded-full bg-current motion-safe:animate-pulse" />
      {`${count(link.watching)} viewing now`}
    </span>
  );
}

function Code({ url }: { url: string }) {
  const [svg, setSvg] = useState<string | null>(null);
  useEffect(() => {
    void api.qrCode(url).then(setSvg, () => setSvg(null));
  }, [url]);
  return (
    <div className="grid justify-items-center gap-2 p-1">
      <div className="grid size-[184px] place-items-center rounded-[12px] bg-white p-2.5">
        {svg && <img src={`data:image/svg+xml;utf8,${encodeURIComponent(svg)}`} alt="QR code of the link" className="size-full" />}
      </div>
      <p className="text-[12.5px] text-muted-foreground">Point a phone’s camera at it.</p>
    </div>
  );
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
    <div className="flex flex-wrap gap-2">
      <Input
        readOnly
        size="lg"
        aria-label="Link"
        className="min-w-0 flex-1 basis-[180px]"
        value={link.url}
        onFocus={(e) => e.currentTarget.select()}
      />
      <span className="flex gap-2 max-[420px]:flex-1">
        <Button size="lg" className="max-[420px]:flex-1" icon={copied ? <Check /> : <Copy />} onClick={() => void copy(link.url).then(setCopied)}>
          {copied ? "Copied" : "Copy"}
        </Button>
        <Popover align="end" aria-label="QR code" trigger={<Button size="lg" variant="secondary" icon={<QrCode />} aria-label="Show a QR code" title="QR code" />}>
          <Code url={link.url} />
        </Popover>
        <Button size="lg" variant="secondary" icon={<ExternalLink />} aria-label="Open the link" title="Open the link" onClick={() => void run("open", () => api.openUrl(link.url))} />
      </span>
    </div>
  );
}

/** What happens to the link right now, or what is wrong with it. */
function LinkState({ link, uploading }: { link: SharedLink; uploading?: boolean }) {
  const job = useSnap((s) => s.sharing.jobs.find((j) => j.token === link.token));
  const paused = useSnap((s) => s.paused);
  const end = ended(link);
  if (job) {
    return (
      <div role="status" className="grid gap-1.5 text-[12.5px] text-muted-foreground">
        <span className="flex gap-3 tabular-nums">
          <span className="min-w-0 flex-1 truncate">{job.step}</span>
          {job.step === "Uploading" && job.total_bytes > 0 && <span>{`${bytes(job.done_bytes)} of ${bytes(job.total_bytes)}`}</span>}
        </span>
        {job.total_bytes > 0 && (
          <Progress size="sm" valueLabel="none" aria-label={job.step} value={job.done_bytes} max={job.total_bytes} />
        )}
        {link.waiting > 0 && <span>You can send the link already. It shows the progress and opens when the upload is done.</span>}
      </div>
    );
  }
  if (link.problem) return <Alert tone="danger">{link.problem}</Alert>;
  if (end) return <Alert tone="warning">{end === "File deleted" ? "The file was deleted, so the link is empty." : `${end}. The link does not open any more.`}</Alert>;
  if (link.deleted) return <Alert tone="warning">The file is no longer on this PC. The link keeps the last version.</Alert>;
  if (link.waiting === 0) return null;
  const text = paused
    ? "Uploads are paused. The link opens when they have gone on and are done."
    : uploading
      ? "Still uploading. You can send the link already. It opens when the upload is done."
      : link.pc !== null && !link.here
        ? `${link.pc} still has to send the file. The link opens after that.`
        : "Getting ready. You can send the link already.";
  return <p className="text-[12.5px] text-muted-foreground">{text}</p>;
}

function Option({ id, icon, title, description, control, below }: { id?: string; icon: React.ReactNode; title: string; description?: string; control: React.ReactNode; below?: React.ReactNode }) {
  return (
    <div className="px-4 py-3">
      <div className="flex items-center gap-3">
        <span aria-hidden="true" className="flex-none text-muted-foreground [&_svg]:size-4">
          {icon}
        </span>
        <div className="min-w-0 flex-1">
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
  const field = useRef<HTMLFormElement>(null);
  const [picking, setPicking] = useState(false);
  const limits = [...new Set([1, 5, 10, 25, 100, ...(link.max_downloads ? [link.max_downloads] : [])])].sort((a, b) => a - b);
  const ask = (on: boolean) => {
    setAsking(on);
    if (on) setTimeout(() => field.current?.querySelector("input")?.focus(), 60);
  };
  const setPass = async (value: string) => {
    if (await save({ password: value })) {
      setAsking(false);
      setPassword("");
    }
  };
  return (
    <div className="divide-y">
      <Option
        id="link-until"
        icon={<CalendarClock />}
        title="Ends"
        control={<LinkEndButton id="link-until" value={link.expires} open={picking} busy={busy} onClick={() => setPicking(!picking)} />}
        below={
          <Fold open={picking}>
            <LinkEndPicker value={link.expires} busy={busy} save={(expires) => void save({ expires }).then((ok) => ok && setPicking(false))} />
          </Fold>
        }
      />
      <Option
        icon={<KeyRound />}
        title="Password"
        description={link.has_password ? "Visitors have to enter it" : undefined}
        control={
          link.has_password && !asking ? (
            <span className="flex gap-1.5">
              <Button size="sm" variant="secondary" onClick={() => ask(true)}>
                Change
              </Button>
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => void setPass("")}>
                Remove
              </Button>
            </span>
          ) : (
            <Switch aria-label="Password" checked={asking || link.has_password} onCheckedChange={ask} />
          )
        }
        below={
          <Fold open={asking}>
            <form
              ref={field}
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
        icon={<Download />}
        title="Downloads"
        control={
          <Select
            id="link-limit"
            className="w-[132px]"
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
          icon={<Film />}
          title="Play in the browser"
          description={`Browsers do not know this format, so an MP4 copy is added.${convert > 0 && !link.playable ? ` Converts ${bytes(convert)} on this PC.` : ""}`}
          control={<Switch aria-label="Play in the browser" checked={link.playable} disabled={busy} onCheckedChange={(playable) => void save({ playable })} />}
        />
      )}
      <Option
        icon={<Eye />}
        title="View only"
        description="Hides the download button. It cannot stop someone who really wants a copy."
        control={<Switch aria-label="View only" checked={link.view_only} disabled={busy} onCheckedChange={(view_only) => void save({ view_only })} />}
      />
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
      {!open && !consent && (
        <div className="grid justify-items-center gap-4 rounded-[16px] border px-5 py-6 text-center">
          <span className="grid size-11 place-items-center rounded-full bg-muted text-muted-foreground">
            <Link2 className="size-5" aria-hidden="true" />
          </span>
          <div className="grid gap-1">
            <p className="text-[14px] font-medium">{link ? "The link is off" : "Nobody else can open this yet"}</p>
            <p className="max-w-[320px] text-[12.5px] leading-relaxed text-muted-foreground">
              {link ? `Nobody can open the link to “${name}”. Switching it on again keeps the same address.` : "Anyone with the link can open it in a browser, without an account or an app."}
            </p>
          </div>
          <Button size="lg" icon={<Globe />} loading={busy === "save"} onClick={() => change(true)}>
            {link ? "Switch on again" : "Create link"}
          </Button>
        </div>
      )}
      {consent && (
        <div className="grid gap-3 rounded-[16px] border border-amber-500/40 bg-amber-500/8 px-4 py-3.5">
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
          <section aria-label="Link" className="overflow-hidden rounded-[16px] border">
            <div className="flex items-center gap-3 px-4 pt-3.5">
              <span aria-hidden="true" className="grid size-8 flex-none place-items-center rounded-full bg-emerald-500/15 text-emerald-600 dark:text-emerald-400">
                <Globe className="size-4" />
              </span>
              <label htmlFor="link-on" className="min-w-0 flex-1">
                <span className="block text-[13.5px] font-medium">Anyone with the link</span>
                <span className="block text-[12.5px] text-muted-foreground">{link.has_password ? "Needs the password" : "No account or app needed"}</span>
              </label>
              <Switch id="link-on" aria-label="Anyone with the link can open it" checked disabled={busy !== null} onCheckedChange={change} />
            </div>
            <div className="grid gap-3 px-4 pt-3.5 pb-4">
              <LinkAddress link={link} />
              <LinkState link={link} uploading={what?.uploading} />
            </div>
            <LinkVisits link={link} />
          </section>
          <section aria-label="Rules" className="overflow-hidden rounded-[16px] border">
            <LinkOptions link={link} convert={what?.convert_bytes ?? 0} busy={busy !== null} save={save} />
          </section>
          <p className="text-center text-[12.5px] text-muted-foreground">Changes appear on open pages at once.</p>
        </>
      )}
    </div>
  );
}

/** Share a file or folder of this PC. `link` can be changed also when its files cannot be read. */
export function SharePanel({ target, link, onChange }: { target: ShareTarget; link?: SharedLink | null; onChange?: (l: SharedLink) => void }) {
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
    const problem = error ?? (missing > 5 ? `“${baseName(path)}” is not there any more.` : null);
    if (problem)
      return (
        <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
          <Alert tone="danger">{problem}</Alert>
          {link && onChange && <Editor name={link.name} what={null} link={link} onLink={onChange} />}
        </div>
      );
    return (
      <div className="grid gap-3">
        <SkeletonList rows={2} label="Loading" />
        {missing > 0 && <p className="text-[12.5px] text-muted-foreground">Waiting until Windows has saved the file.</p>}
      </div>
    );
  }
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <div className="flex items-center gap-3.5">
        <FileIcon large name={what.name} dir={what.kind === "folder"} />
        <div className="min-w-0 flex-1">
          <div className="line-clamp-2 text-[15px] leading-snug font-semibold tracking-tight [overflow-wrap:anywhere]" title={what.name}>
            {what.name}
          </div>
          <div className="mt-0.5 flex flex-wrap items-center gap-x-3 text-[12.5px] text-muted-foreground tabular-nums">
            <span>{[what.kind === "folder" && plural(what.files, "file"), bytes(what.size)].filter(Boolean).join(" · ")}</span>
            {what.link?.open && <Watching link={what.link} />}
          </div>
        </div>
        {what.link && !what.link.open && <Badge tone="neutral">Off</Badge>}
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

export function ShareDialog({ target, onClose, ...more }: { target: ShareTarget | null; onClose: () => void; link?: SharedLink | null; onChange?: (l: SharedLink) => void }) {
  return (
    <Dialog open={target !== null} onOpenChange={onClose} size="md" title="Share" bodyClassName="px-5 pt-2 pb-5" sheet>
      {target && <SharePanel key={`${target.drive_id}${target.path}`} target={target} {...more} />}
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
