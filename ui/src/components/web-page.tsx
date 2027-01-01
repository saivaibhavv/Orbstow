import { ChevronDown, ExternalLink, Globe, KeyRound, Laptop, LogOut, MonitorSmartphone, Smartphone, Tablet, type LucideIcon } from "lucide-react";
import { useCallback, useId, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { cn } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Dialog } from "@/knowns/ui/dialog";
import { PasswordField } from "@/knowns/ui/password-field";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { Switch } from "@/knowns/ui/switch";
import { api, messageOf } from "@/lib/api";
import { deviceOf, placeOf } from "@/lib/device";
import { ago, dateTime, plural } from "@/lib/format";
import { useFresh } from "@/lib/fresh";
import { useSnap } from "@/lib/store";
import type { WebSignIn } from "@/lib/types";
import { Row, useAction, useConfirm } from "./common";

const MIN = 8;
const EVERY = 10_000;

/** The user's files in any browser, behind a password. */
export function WebPage() {
  const { url, web, managed } = useSnap((s) => s.sharing);
  const { busy, run } = useAction();
  const ask = useConfirm();
  const [asking, setAsking] = useState(false);

  const turnOff = async () => {
    const ok = await ask({
      title: "Turn the page off?",
      description: "Nobody can open it any more. Your files and your links stay as they are.",
      confirm: "Turn off",
    });
    if (ok) await run("off", api.turnWebOff, "The page is off");
  };
  return (
    <Card className="divide-y overflow-hidden">
      <Row
        icon={<Globe />}
        title="Your files in any browser"
        description={
          web === null
            ? managed
              ? "Your sharing service needs an update first. This happens on its own."
              : "Your sharing service needs an update first. Connect Cloudflare below to install it."
            : "Open your drives and upload files from any computer, with a password. Encrypted drives stay closed there."
        }
        control={
          <span className="flex items-center gap-3">
            {web && url && (
              <Button size="md" variant="secondary" icon={<ExternalLink />} onClick={() => void run("open", () => api.openUrl(`${url}/`))}>
                Open
              </Button>
            )}
            <Switch checked={web === true} disabled={web === null || busy !== null} onCheckedChange={(on) => (on ? setAsking(true) : void turnOff())} aria-label="Your files in any browser" />
          </span>
        }
      />
      {web && url && (
        <>
          <Row
            icon={<KeyRound />}
            title="Password"
            description="A new one signs everybody out."
            control={
              <Button size="md" variant="secondary" onClick={() => setAsking(true)}>
                Change
              </Button>
            }
          />
          <SignIns />
        </>
      )}
      <AskPassword open={asking} isNew={!web} onClose={() => setAsking(false)} />
    </Card>
  );
}

export function AskPassword({ open, isNew, onClose }: { open: boolean; isNew: boolean; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const { busy, run } = useAction();
  const ready = [...password].length >= MIN;
  const close = () => {
    setPassword("");
    onClose();
  };
  const save = async () => {
    const ok = await run("save", () => api.setWebPassword(password).then(() => true), isNew ? "The page is on" : "The password was changed");
    if (ok) close();
  };
  return (
    <Dialog
      open={open}
      onOpenChange={close}
      size="sm"
      title={isNew ? "Choose a password" : "Change the password"}
      description="Whoever has it can open, change and delete the files of all your drives that are not encrypted. Use one that you have nowhere else."
      footer={
        <Button size="md" type="submit" form="web-form" loading={busy === "save"} disabled={!ready}>
          {isNew ? "Turn on" : "Change"}
        </Button>
      }
    >
      <form
        id="web-form"
        className="py-1"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void save();
        }}
      >
        <PasswordField data-autofocus aria-label="Password" placeholder={`At least ${MIN} characters`} purpose="new" size="lg" value={password} onChange={(e) => setPassword(e.target.value)} />
      </form>
    </Dialog>
  );
}

/** Who has used the page. */
function SignIns() {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div>
      <Row
        icon={<MonitorSmartphone />}
        title="Sign-ins"
        description="Your bot writes to you on Telegram when a new device signs in."
        control={
          <Button
            size="md"
            variant="ghost"
            aria-expanded={open}
            aria-controls={id}
            icon={<ChevronDown className={cn("transition-transform", open && "rotate-180")} />}
            onClick={() => setOpen(!open)}
          >
            {open ? "Hide" : "Show"}
          </Button>
        }
      />
      <div id={id}>
        <Fold open={open}>
          <SignInList />
        </Fold>
      </div>
    </div>
  );
}

const ICONS: Record<string, LucideIcon> = { phone: Smartphone, tablet: Tablet };

function SignInList() {
  const [all, setAll] = useState<WebSignIn[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const { busy, run } = useAction();
  const load = useCallback(async (late: () => boolean) => {
    const r = await api.webSignIns().catch((e: unknown) => messageOf(e));
    if (late()) return;
    if (typeof r === "string") setError(r);
    else {
      setAll(r);
      setError(null);
    }
  }, []);
  useFresh(load, EVERY, round);

  if (error && !all) return <div className="border-t p-4"><Alert tone="danger">{error}</Alert></div>;
  if (!all) return <div className="border-t p-4"><SkeletonList rows={2} label="Loading sign-ins" /></div>;
  if (!all.length)
    return (
      <p role="status" className="border-t px-5 py-5 text-center text-[12.5px] text-muted-foreground">
        {error ?? "Nobody has signed in yet."}
      </p>
    );
  const endAll = async () => {
    await run("end", api.endWebSessions, "Everybody was signed out");
    setRound((n) => n + 1);
  };
  return (
    <div className="border-t">
      <ul aria-label="Sign-ins" className="max-h-80 divide-y overflow-auto">
        {all.map((s) => {
          const d = deviceOf(s);
          const Icon = ICONS[d.kind] ?? Laptop;
          return (
            <li key={s.id} className="flex items-center gap-3 px-5 py-2.5">
              <span aria-hidden="true" className="grid size-8 flex-none place-items-center rounded-full bg-muted text-muted-foreground">
                <Icon className="size-4" />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[13px] font-medium">{d.title}</span>
                <span className="block truncate text-[12px] text-muted-foreground" title={s.ip ?? undefined}>
                  {[placeOf(s) ?? "Place unknown", s.uploads > 0 && plural(s.uploads, "upload")].filter(Boolean).join(" · ")}
                </span>
              </span>
              <span className="flex-none text-right text-[12px] text-muted-foreground tabular-nums" title={dateTime(s.at)}>
                <span className={cn("block", s.active && "text-emerald-700 dark:text-emerald-400")}>{s.active ? "Signed in" : "Signed out"}</span>
                {ago(s.last)}
              </span>
            </li>
          );
        })}
      </ul>
      {all.some((s) => s.active) && (
        <div className="border-t px-5 py-3">
          <Button size="md" variant="secondary" icon={<LogOut />} loading={busy === "end"} onClick={() => void endAll()}>
            Sign out everywhere
          </Button>
        </div>
      )}
      {error && (
        <p role="status" className="border-t px-5 py-2.5 text-[12px] text-muted-foreground">
          {error}
        </p>
      )}
    </div>
  );
}
