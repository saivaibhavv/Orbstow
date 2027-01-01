import { Cloud, ExternalLink, Link2, MousePointerClick, Unplug } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Dialog } from "@/knowns/ui/dialog";
import { Field, Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { Spinner } from "@/knowns/ui/spinner";
import { Switch } from "@/knowns/ui/switch";
import { api, ApiError, messageOf } from "@/lib/api";
import { refresh, useSnap } from "@/lib/store";
import { Row, useAction, useConfirm } from "./common";
import { AddressRow } from "./address";
import { WebPage } from "./web-page";

// Cloudflare fills in its form: only what the service needs.
const TOKEN_PAGE = `https://dash.cloudflare.com/profile/api-tokens?${new URLSearchParams({
  permissionGroupKeys: JSON.stringify([
    { key: "workers_scripts", type: "edit" },
    { key: "account_settings", type: "read" },
  ]),
  accountId: "*",
  zoneId: "all",
  name: "Orbstow",
})}`;

/** Installs the service for links in the user's own Cloudflare account. */
export function SharingForm({ onDone, managed }: { onDone?: () => void; managed?: boolean }) {
  const step = useSnap((s) => s.sharing.setup);
  const [token, setToken] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const { run } = useAction();
  const ask = useConfirm();

  const start = async (replace = false): Promise<void> => {
    setWorking(true);
    setError(null);
    try {
      await api.setupSharing(token.trim(), replace);
      setToken("");
      await refresh();
      onDone?.();
    } catch (e) {
      if (!replace && e instanceof ApiError && e.code === "exists") {
        const ok = await ask({
          title: "Use another Cloudflare account?",
          description: "Your links belong to the account you used before. They stop working within a day, and new links get another address. To keep them, use a token of that account.",
          confirm: "Use this account",
          danger: true,
        });
        if (ok) return await start(true);
      } else setError(messageOf(e));
    } finally {
      setWorking(false);
    }
  };
  return (
    <form
      className="grid gap-4 text-left"
      onSubmit={(e) => {
        e.preventDefault();
        if (token.trim() && !working) void start();
      }}
    >
      <ol className="grid list-decimal gap-1 pl-5 text-[12.5px] leading-relaxed text-muted-foreground">
        <li>Sign in at Cloudflare. A free account is enough.</li>
        <li>The form is filled in already. Choose “Continue to summary”, then “Create Token”.</li>
        <li>Copy the token and paste it here.</li>
      </ol>
      <Button type="button" variant="secondary" size="md" icon={<ExternalLink />} onClick={() => void run("open", () => api.openUrl(TOKEN_PAGE))}>
        Open Cloudflare
      </Button>
      <Field id="cf-token" label="Token">
        <PasswordField
          id="cf-token"
          size="lg"
         
          autoComplete="off"
          capsLockWarning={false}
          placeholder="Paste the token"
          value={token}
          disabled={working}
          onChange={(e) => setToken(e.target.value)}
        />
      </Field>
      {error && <Alert tone="danger">{error}</Alert>}
      {(working || step) && (
        <p role="status" className="flex items-center gap-2.5 text-[12.5px] text-muted-foreground">
          <Spinner /> {step ?? "Starting"}
        </p>
      )}
      <Button size="md" type="submit" loading={working} disabled={!token.trim()}>
        {managed ? "Save" : "Turn on sharing"}
      </Button>
    </form>
  );
}

/** Shown wherever links are needed and sharing is off. */
export function TurnOnSharing() {
  return (
    <div className="grid gap-4">
      <div>
        <h2 className="text-[14.5px] font-semibold tracking-tight">Connect Cloudflare to share</h2>
        <p className="mt-1 text-[12.5px] leading-relaxed text-muted-foreground">
          Connect your own Cloudflare account to make links that open in any browser. Your files stay on Telegram. If another PC of yours shares already, use the same account
          and your links appear here too.
        </p>
      </div>
      <SharingForm />
    </div>
  );
}

function ConnectDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [url, setUrl] = useState("");
  const [key, setKey] = useState("");
  const { busy, run } = useAction();
  const ready = url.trim() !== "" && key.trim() !== "";
  const connect = async () => {
    const ok = await run("connect", async () => {
      await api.connectSharing(url, key);
      return true;
    });
    if (!ok) return;
    setKey("");
    onClose();
  };
  return (
    <Dialog
      open={open}
      onOpenChange={onClose}
      size="sm"
      title="Enter an address and key"
      description="For a service in your own Cloudflare account that is already running."
      footer={
        <Button size="md" type="submit" form="service-form" loading={busy === "connect"} disabled={!ready}>
          Connect
        </Button>
      }
    >
      <form
        id="service-form"
        className="grid gap-4 py-1"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && !busy) void connect();
        }}
      >
        <Field id="service-url" label="Address">
          <Input id="service-url" size="lg" autoComplete="off" spellCheck={false} placeholder="orbstow-share.your-name.workers.dev" value={url} onChange={(e) => setUrl(e.target.value)} />
        </Field>
        <Field id="service-key" label="Key">
          <PasswordField id="service-key" size="lg" autoComplete="off" capsLockWarning={false} value={key} onChange={(e) => setKey(e.target.value)} />
        </Field>
      </form>
    </Dialog>
  );
}

/** Windows 11 hides the entry of the app one click deeper. */
function RightClick() {
  const [full, setFull] = useState<boolean | null>(null);
  const { busy, run } = useAction();
  const ask = useConfirm();
  useEffect(() => void api.fullMenu().then(setFull, () => {}), []);
  if (full === null) return null;
  const change = async (on: boolean) => {
    const done = await run("menu", () => api.setFullMenu(on).then(() => true));
    if (!done) return;
    setFull(on);
    const now = await ask({
      title: "Restart Explorer now?",
      description: "The new menu appears after that. Folder windows close, and files that Explorer is copying right now stop. Otherwise it changes the next time you sign in to Windows.",
      confirm: "Restart Explorer",
    });
    if (now) await run("menu", api.restartExplorer);
  };
  return (
    <Row
      icon={<MousePointerClick />}
      title="Full right-click menu"
      description={
        full
          ? "“Share with Orbstow” is in the menu at once. This applies to the entries of all programs."
          : "Windows 11 shows “Share with Orbstow” only under “Show more options”. Switch this on to see all entries at once."
      }
      control={<Switch checked={full} disabled={busy !== null} onCheckedChange={(on) => void change(on)} aria-label="Full right-click menu" />}
    />
  );
}

export function SharingSettings() {
  const sharing = useSnap((s) => s.sharing);
  const { busy, run } = useAction();
  const ask = useConfirm();
  const [cloudflare, setCloudflare] = useState(false);
  const [byHand, setByHand] = useState(false);

  if (!sharing.ready) {
    return (
      <Card className="divide-y overflow-hidden">
        <div className="px-5 py-5">
          <TurnOnSharing />
        </div>
        <div className="flex flex-wrap gap-2 bg-muted/30 px-5 py-3.5">
          <Button size="md" variant="ghost" onClick={() => setByHand(true)}>
            Enter an address and key
          </Button>
        </div>
        <ConnectDialog open={byHand} onClose={() => setByHand(false)} />
      </Card>
    );
  }
  const off = async () => {
    const ok = await ask({
      title: "Disconnect sharing from this PC?",
      description: "Your links keep working. You can connect again at any time.",
      confirm: "Disconnect",
    });
    if (ok) await run("off", api.disconnectSharing);
  };
  return (
    <div className="grid gap-5">
      <Card className="divide-y overflow-hidden">
        <AddressRow />
        <Row
          icon={<Link2 />}
          title="Your links"
          description={sharing.trouble ? "This PC cannot update them at the moment." : "People can open them."}
          control={
            sharing.trouble ? (
              <Badge tone="warning" dot>
                Not reached
              </Badge>
            ) : (
              <Badge tone="success" dot>
                On
              </Badge>
            )
          }
        />
        {sharing.trouble && (
          <div className="px-5 py-3.5">
            <Alert tone="warning">{sharing.trouble}</Alert>
          </div>
        )}
        <Row
          icon={<Cloud />}
          title="Cloudflare"
          description={
            sharing.managed
              ? "New versions of the service are installed together with the app."
              : "Connect it here too, and this PC keeps the service up to date."
          }
          control={
            <Button size="md" variant="secondary" onClick={() => setCloudflare(true)}>
              {sharing.managed ? "New token" : "Connect"}
            </Button>
          }
        />
        <RightClick />
        <Row
          icon={<Unplug />}
          title="This PC"
          description="Without it, links cannot be made or changed here."
          control={
            <Button size="md" variant="secondary" loading={busy === "off"} onClick={() => void off()}>
              Disconnect
            </Button>
          }
        />
        <Dialog open={cloudflare} onOpenChange={() => setCloudflare(false)} size="sm" title="Connect Cloudflare" bodyClassName="px-5 pt-3 pb-6" sheet>
          {cloudflare && <SharingForm managed onDone={() => setCloudflare(false)} />}
        </Dialog>
      </Card>
      <WebPage />
    </div>
  );
}
