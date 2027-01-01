import { ExternalLink, FileDown, KeyRound } from "lucide-react";
import { useState, type ReactNode } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Field, Input } from "@/knowns/ui/input";
import { PasswordField } from "@/knowns/ui/password-field";
import { useToast } from "@/knowns/ui/toast";
import { api, messageOf } from "@/lib/api";
import { refresh, useSnap } from "@/lib/store";
import type { SetupFile } from "@/lib/types";
import { useAction } from "./common";

const MIN = 8;

/** Saves everything another PC needs: the Telegram app, the settings and the list of drives. */
export function ExportSetupDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [phrase, setPhrase] = useState("");
  const [repeat, setRepeat] = useState("");
  const { busy, run } = useAction();
  const ready = phrase.length >= MIN && phrase === repeat;
  const close = () => {
    setPhrase("");
    setRepeat("");
    onClose();
  };
  const save = async () => {
    const path = await run("export", () => api.exportSetup(phrase), (p) => (p ? "The setup file is saved" : undefined));
    if (path) close();
  };
  return (
    <Dialog
      open={open}
      onOpenChange={close}
      size="sm"
      title="Save a setup file"
      description="Open it on your other PC and only the sign-in at Telegram is left to do. The file opens your encrypted drives and your Cloudflare access, so choose a good password."
      footer={
        <Button size="md" type="submit" form="export-form" loading={busy === "export"} disabled={!ready}>
          Save file
        </Button>
      }
    >
      <form
        id="export-form"
        className="grid gap-3 py-1"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) void save();
        }}
      >
        <PasswordField
          aria-label="Password for the file"
          placeholder={`Password, at least ${MIN} characters`}
          purpose="new"
          size="lg"
          value={phrase}
          onChange={(e) => setPhrase(e.target.value)}
        />
        <PasswordField
          aria-label="Repeat the password"
          placeholder="Repeat the password"
          purpose="new"
          size="lg"
          invalid={repeat.length > 0 && repeat !== phrase}
          value={repeat}
          onChange={(e) => setRepeat(e.target.value)}
        />
      </form>
    </Dialog>
  );
}

/** A button that opens a setup file and asks for its password. */
export function ImportSetup({ children, variant = "secondary", size }: { children: ReactNode; variant?: "secondary" | "ghost"; size?: "md" }) {
  const toast = useToast();
  const { busy, run } = useAction();
  const [file, setFile] = useState<SetupFile | null>(null);
  const [phrase, setPhrase] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);

  const load = async () => {
    setWorking(true);
    setError(null);
    try {
      await api.importSetup(file!.content, phrase);
      toast({ title: "The setup file is loaded", tone: "success" });
      setFile(null);
      setPhrase("");
      await refresh();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setWorking(false);
    }
  };
  return (
    <>
      <Button
        type="button"
        variant={variant}
        size={size}
        icon={<FileDown />}
        loading={busy === "pick"}
        onClick={() =>
          void run("pick", api.pickSetup).then((f) => {
            setError(null);
            if (f) setFile(f);
          })
        }
      >
        {children}
      </Button>
      <Dialog
        open={file !== null}
        onOpenChange={() => setFile(null)}
        size="sm"
        title="Open the setup file"
        description={file?.name}
        footer={
          <Button size="md" type="submit" form="import-form" loading={working} disabled={!phrase}>
            Open
          </Button>
        }
      >
        <form
          id="import-form"
          className="grid gap-3 py-1"
          onSubmit={(e) => {
            e.preventDefault();
            if (phrase && !working) void load();
          }}
        >
          <PasswordField
            aria-label="Password of the file"
            placeholder="Password of the file"
            purpose="current"
            size="lg"
            value={phrase}
            onChange={(e) => setPhrase(e.target.value)}
            data-autofocus
          />
          {error && <Alert tone="danger">{error}</Alert>}
        </form>
      </Dialog>
    </>
  );
}

/** The user's own app at Telegram. Every installation needs one. */
export function CredentialsForm({ onDone, button = "Continue" }: { onDone?: () => void; button?: string }) {
  const current = useSnap((s) => s.api_id);
  const [id, setId] = useState(current > 0 ? String(current) : "");
  const [hash, setHash] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const { run } = useAction();
  const ready = /^\d{3,10}$/.test(id.trim()) && /^[0-9a-f]{32}$/i.test(hash.trim());

  const save = async () => {
    setWorking(true);
    setError(null);
    try {
      await api.setCredentials(Number(id), hash.trim());
      await refresh();
      onDone?.();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setWorking(false);
    }
  };
  return (
    <form
      className="grid gap-4 text-left"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready && !working) void save();
      }}
    >
      <ol className="grid list-decimal gap-1 pl-5 text-[12.5px] leading-relaxed text-muted-foreground">
        <li>Sign in at my.telegram.org with your phone number.</li>
        <li>Open “API development tools”. Any title and short name will do, and “Desktop” as platform.</li>
        <li>Copy both values from there.</li>
      </ol>
      <Button
        type="button"
        variant="secondary"
        size="md"
        icon={<ExternalLink />}
        onClick={() => void run("open", () => api.openUrl("https://my.telegram.org/apps"))}
      >
        Open my.telegram.org
      </Button>
      <Field id="api-id" label="App api_id">
        <Input id="api-id" size="lg" inputMode="numeric" autoComplete="off" placeholder="1234567" value={id} onChange={(e) => setId(e.target.value)} />
      </Field>
      <Field
        id="api-hash"
        label="App api_hash"
        error={hash.trim() && !/^[0-9a-f]{32}$/i.test(hash.trim()) ? "It has 32 letters and digits." : undefined}
      >
        <PasswordField id="api-hash" size="lg" purpose="current" autoComplete="off" value={hash} onChange={(e) => setHash(e.target.value)} />
      </Field>
      {error && <Alert tone="danger">{error}</Alert>}
      <Button type="submit" icon={<KeyRound />} loading={working} disabled={!ready}>
        {button}
      </Button>
    </form>
  );
}
