import { AtSign, Check, Copy, ExternalLink, Globe, Settings2 } from "lucide-react";
import { useEffect, useState } from "react";
import { cn } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Dialog } from "@/knowns/ui/dialog";
import { Field, Input } from "@/knowns/ui/input";
import { api, messageOf } from "@/lib/api";
import { useSnap } from "@/lib/store";
import type { NameState } from "@/lib/types";
import { Row, useAction, useConfirm } from "./common";
import { useCopy } from "./share-panel";
import { AskPassword } from "./web-page";

const ROOT = ".orbstow-share.workers.dev";
const SAYS: Partial<Record<NameState, string>> = {
  free: "This name is free",
  taken: "This name is taken",
  yours: "This is your name",
  invalid: "Use 3 to 30 small letters, digits and single hyphens",
};

/** Where people find the user's links and page, and how to change it. */
export function AddressRow() {
  const url = useSnap((s) => s.sharing.url);
  const old = useSnap((s) => s.sharing.web === null);
  const copy = useCopy();
  const [copied, setCopied] = useState(false);
  const [changing, setChanging] = useState(false);
  if (!url) return null;
  return (
    <>
      <Row
        icon={<AtSign />}
        title="Your address"
        description={
          <span data-selectable className="break-all">
            {url.replace("https://", "")}
          </span>
        }
        control={
          <span className="flex gap-2 max-[520px]:flex-col">
            <Button size="md" variant="secondary" icon={copied ? <Check /> : <Copy />} onClick={() => void copy(url).then(setCopied)}>
              {copied ? "Copied" : "Copy"}
            </Button>
            <Button size="md" variant="secondary" disabled={old} title={old ? "Your sharing service needs an update first" : undefined} onClick={() => setChanging(true)}>
              Change
            </Button>
          </span>
        }
      />
      <ChangeName open={changing} onClose={() => setChanging(false)} />
    </>
  );
}

function ChangeName({ open, onClose }: { open: boolean; onClose: () => void }) {
  const now = useSnap((s) => s.sharing.name);
  const [typed, setTyped] = useState<string | null>(null);
  // Another check of the same name.
  const [round, setRound] = useState(0);
  const [is, setIs] = useState<{ name: string; state: NameState | null; error?: string } | null>(null);
  const { busy, run } = useAction();
  const ask = useConfirm();
  const name = (typed ?? now ?? "").trim().toLowerCase();
  const known = is?.name === name ? is : null;

  // The name on Telegram is a good start.
  useEffect(() => {
    if (!open || now) return;
    let late = false;
    api.suggestedName().then(
      (s) => late || setTyped((t) => t ?? s),
      () => {},
    );
    return () => void (late = true);
  }, [open, now]);
  useEffect(() => {
    if (!open || !name || name === now) return;
    let late = false;
    const t = setTimeout(() => {
      api.checkName(name).then(
        (state) => late || setIs({ name, state }),
        (e) => late || setIs({ name, state: null, error: messageOf(e) }),
      );
    }, 450);
    return () => {
      late = true;
      clearTimeout(t);
    };
  }, [open, name, now, round]);

  const close = () => {
    if (busy) return;
    setTyped(null);
    setIs(null);
    onClose();
  };
  const ready = name !== now && (known?.state === "free" || known?.state === "yours");
  const take = async () => {
    const works = await run("take", () => api.takeName(name), (r) => (r ? "Your address has changed" : "Your address has changed. It can take some minutes until it works everywhere."));
    if (works === undefined) {
      setIs(null);
      setRound((n) => n + 1);
      return;
    }
    setTyped(null);
    onClose();
  };
  const giveUp = async () => {
    const ok = await ask({
      title: `Give up the name “${now}”?`,
      description: "Links with this name stop working. Your links then have the address of your own service, and it works for all of them.",
      confirm: "Give up",
      danger: true,
    });
    if (!ok) return;
    const done = await run("give-up", () => api.giveUpName().then(() => true), "The name is given up");
    if (!done) return;
    setTyped(null);
    onClose();
  };
  const says = !name ? null : name === now ? SAYS.yours : known ? (known.error ?? (known.state && SAYS[known.state]) ?? "The name could not be checked. Try again later.") : "Checking";
  const good = name === now || ready;
  return (
    <Dialog
      open={open}
      onOpenChange={close}
      size="sm"
      title="Your address"
      description="Choose the name that people see in your links and on your page."
      footer={
        <div className="flex w-full flex-wrap items-center justify-end gap-2">
          {now && (
            <Button size="md" variant="ghost" className="mr-auto" loading={busy === "give-up"} disabled={busy !== null} onClick={() => void giveUp()}>
              Give up the name
            </Button>
          )}
          <Button size="md" type="submit" form="name-form" loading={busy === "take"} disabled={!ready || busy !== null}>
            Use this name
          </Button>
        </div>
      }
    >
      <form
        id="name-form"
        className="grid gap-3.5 py-1"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void take();
        }}
      >
        <Field id="own-name" label="Name">
          <Input
            id="own-name"
            size="lg"
            data-autofocus
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            maxLength={30}
            placeholder="your-name"
            value={typed ?? now ?? ""}
            disabled={busy !== null}
            aria-describedby="own-name-state"
            onChange={(e) => setTyped(e.target.value)}
          />
        </Field>
        <div className="grid gap-0.5 text-[12.5px]">
          <span data-selectable className="font-medium break-all">
            {name || "your-name"}
            {ROOT}
          </span>
          <span id="own-name-state" role="status" className={cn("min-h-[1.5em]", good ? "text-emerald-700 dark:text-emerald-400" : known ? "text-amber-700 dark:text-amber-400" : "text-muted-foreground")}>
            {busy === "take" ? "Setting up the address. This can take a minute." : says}
          </span>
        </div>
        <Alert tone="info">
          {now ? `With another name, links with “${now}” stop working. ` : "Links you have sent already keep working. "}
          Visits with a name pass through Orbstow's account at Cloudflare on the way to yours. Nothing of them is kept there.
        </Alert>
      </form>
    </Dialog>
  );
}

/** On top of the page with the links, so that nobody has to look for it in the settings. */
export function MyAddress({ onSettings }: { onSettings: () => void }) {
  const { url, web, managed } = useSnap((s) => s.sharing);
  const { run } = useAction();
  const [asking, setAsking] = useState(false);
  return (
    <Card className="mb-4 divide-y overflow-hidden">
      <AddressRow />
      <Row
        icon={<Globe />}
        title="Your files in any browser"
        description={
          web
            ? "On. Open your address, and sign in with your password."
            : web === null
              ? managed
                ? "Your sharing service needs an update first. This happens on its own."
                : "Your sharing service needs an update first."
              : "Open your drives and upload files from any computer, with a password."
        }
        control={
          web ? (
            <span className="flex gap-2 max-[520px]:flex-col">
              <Button size="md" variant="secondary" icon={<ExternalLink />} onClick={() => void run("open", () => api.openUrl(`${url}/`))}>
                Open
              </Button>
              <Button size="md" variant="secondary" icon={<Settings2 />} onClick={onSettings}>
                Settings
              </Button>
            </span>
          ) : (
            <Button size="md" disabled={web === null} onClick={() => setAsking(true)}>
              Turn on
            </Button>
          )
        }
      />
      <AskPassword open={asking} isNew onClose={() => setAsking(false)} />
    </Card>
  );
}
