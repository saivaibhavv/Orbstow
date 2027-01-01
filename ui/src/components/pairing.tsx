import { Check, KeyRound, Send } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Dialog } from "@/knowns/ui/dialog";
import { Field, Input } from "@/knowns/ui/input";
import { api, messageOf } from "@/lib/api";
import { duration } from "@/lib/format";
import { refresh, useSnap } from "@/lib/store";
import { useAction } from "./common";
import { TurnOnSharing } from "./sharing-setup";

/** Time that is left, counted down every second. */
function Countdown({ until }: { until: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  return <>{duration(until - now)}</>;
}

/** On the PC that is signed in: the name and the code for another one. */
export function ShowCode() {
  const pairing = useSnap((s) => s.pairing);
  const ready = useSnap((s) => s.sharing.ready);
  const [open, setOpen] = useState(false);
  const { busy, run } = useAction();

  const ask = () => void run("code", api.offerPairing);
  const close = () => {
    setOpen(false);
    void api.cancelPairing().then(refresh);
  };
  return (
    <>
      <Button
        size="md"
        icon={<KeyRound />}
        onClick={() => {
          setOpen(true);
          if (ready) ask();
        }}
      >
        Show a code
      </Button>
      <Dialog open={open} onOpenChange={close} size="sm" title="Sign in on another PC" bodyClassName="px-5 pt-2 pb-5" sheet>
        {!ready ? (
          <div className="grid gap-4">
            <p className="text-[12.5px] leading-relaxed text-muted-foreground">Your PCs find each other through your own sharing service, so it has to be on.</p>
            <TurnOnSharing />
          </div>
        ) : pairing?.done ? (
          <div className="grid justify-items-center gap-3 py-4 text-center">
            <span className="grid size-10 place-items-center rounded-full bg-emerald-500/15 text-emerald-600 dark:text-emerald-400">
              <Check className="size-5" />
            </span>
            <p className="text-[13.5px] font-medium">Your other PC is signed in</p>
            <Button size="md" variant="secondary" onClick={close} data-autofocus>
              Done
            </Button>
          </div>
        ) : (
          <div className="grid gap-4">
            <p className="text-[12.5px] leading-relaxed text-muted-foreground">
              Install Orbstow on the other PC, choose “Use a code” there, and type both. Show them to nobody else: they let one PC into your account.
            </p>
            <dl className="grid gap-3 rounded-[12px] border bg-field px-4 py-3.5" aria-live="polite">
              <div>
                <dt className="text-[12px] text-muted-foreground">Name</dt>
                <dd data-selectable className="text-[14px] font-medium break-all">
                  {pairing?.name ?? "…"}
                </dd>
              </div>
              <div>
                <dt className="text-[12px] text-muted-foreground">Code</dt>
                <dd data-selectable className="font-mono text-[22px] leading-tight font-semibold tracking-[0.08em]">
                  {pairing?.code ?? "…"}
                </dd>
              </div>
            </dl>
            <div className="flex items-center justify-between gap-3">
              <span className="text-[12.5px] text-muted-foreground tabular-nums">
                {pairing ? (
                  <>
                    Valid for <Countdown until={pairing.until_ms} />
                  </>
                ) : busy ? (
                  "Making a code"
                ) : (
                  "This code is too old"
                )}
              </span>
              <Button size="sm" variant="secondary" loading={busy === "code"} onClick={ask}>
                New code
              </Button>
            </div>
          </div>
        )}
      </Dialog>
    </>
  );
}

/** On the new PC. Afterwards the sign-in goes on by itself. */
export function JoinPc() {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [code, setCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const [asking, setAsking] = useState(false);
  const [sent, setSent] = useState(false);
  const plain = code.replace(/[^a-z0-9]/gi, "");
  // Ten letters and digits from the other PC, or eight digits from the chat.
  const ready = name.trim() !== "" && (plain.length === 10 || /^\d{8}$/.test(plain));

  const send = async () => {
    setAsking(true);
    setError(null);
    try {
      await api.requestLoginCode(name);
      setSent(true);
      setCode("");
      document.getElementById("join-code")?.focus();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setAsking(false);
    }
  };

  const join = async () => {
    setWorking(true);
    setError(null);
    try {
      await api.joinPairing(name, code);
      setOpen(false);
      await refresh();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setWorking(false);
    }
  };
  return (
    <>
      <Button type="button" variant="secondary" icon={<KeyRound />} onClick={() => setOpen(true)}>
        Use a code
      </Button>
      <Dialog
        open={open}
        onOpenChange={() => setOpen(false)}
        size="sm"
        className="text-left"
        title="Sign in with a code"
        description="On a PC where you are signed in, open Settings, Accounts and choose “Show a code”. Or let your bot send a code to your Telegram."
        footer={
          <Button size="md" type="submit" form="join-form" loading={working} disabled={!ready}>
            Continue
          </Button>
        }
      >
        <form
          id="join-form"
          className="grid gap-4 py-1 text-left"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready && !working) void join();
          }}
        >
          <Field id="join-name" label="Name" hint="The part of your links after “orbstow-share.”, for example anna.">
            <Input id="join-name" size="lg" autoComplete="off" autoCapitalize="none" spellCheck={false} value={name} onChange={(e) => setName(e.target.value)} data-autofocus />
          </Field>
          <Field id="join-code" label="Code">
            <Input
              id="join-code"
              size="lg"
              autoComplete="off"
              spellCheck={false}
              placeholder={sent ? "1234 5678" : "ABCDE-FGHJK"}
              inputMode={sent ? "numeric" : undefined}
              className="font-mono"
              value={code}
              onChange={(e) => setCode(e.target.value.toUpperCase().slice(0, 14))}
            />
          </Field>
          {sent && !error && (
            <p role="status" className="flex gap-2 text-[12.5px] leading-relaxed text-muted-foreground">
              <Check className="mt-0.5 size-4 flex-none text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
              Sent. Open Telegram on your phone: the code is in the chat with your bot, “Orbstow sharing”. It works for 10 minutes.
            </p>
          )}
          {error && <Alert tone="danger">{error}</Alert>}
          <Button type="button" size="md" variant="secondary" icon={<Send />} loading={asking} disabled={name.trim() === "" || working} onClick={() => void send()}>
            {sent ? "Send a new code" : "Send a code to my Telegram"}
          </Button>
        </form>
      </Dialog>
    </>
  );
}
