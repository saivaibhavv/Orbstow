import { Check, CloudDownload, HardDrive, LockKeyhole, Plus } from "lucide-react";
import { useState, type ReactNode } from "react";
import { cn } from "@/knowns/lib/utils";
import { Button } from "@/knowns/ui/button";
import { Stepper } from "@/knowns/ui/stepper";
import { useNav } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import { Logo } from "./logo";
import { SignIn } from "./sign-in";

const STEPS = [
  { id: "account", title: "Sign in" },
  { id: "windows", title: "Windows" },
  { id: "drive", title: "First drive" },
];

function Panel({ title, text, children }: { title: string; text: string; children: ReactNode }) {
  return (
    <div key={title} className="td-page">
      <h1 className="text-center text-[21px] leading-tight font-semibold tracking-tight text-balance">{title}</h1>
      <p className="mx-auto mt-2 max-w-[42ch] text-center text-[13.5px] leading-relaxed text-pretty text-muted-foreground">{text}</p>
      <div className="mt-6 rounded-2xl border bg-card p-5 sm:p-6">{children}</div>
    </div>
  );
}

function Program({ name, does, ready }: { name: string; does: string; ready: boolean }) {
  return (
    <li className="flex items-center gap-3.5 py-3 first:pt-0 last:pb-0">
      <span
        className={cn(
          "grid size-7 flex-none place-items-center rounded-full border",
          ready ? "border-transparent bg-emerald-500/15 text-emerald-600 dark:text-emerald-400" : "text-muted-foreground",
        )}
      >
        {ready ? <Check className="size-3.5" /> : <CloudDownload className="size-3.5" />}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[13.5px] font-medium">{name}</span>
        <span className="block text-[12.5px] text-muted-foreground">{does}</span>
      </span>
      <span className="text-[12.5px] text-muted-foreground">{ready ? "Installed" : "Missing"}</span>
    </li>
  );
}

/** The first start: sign in, connect Windows, first drive. Also shown when every account is signed out. */
export function Onboarding({ onDone }: { onDone: () => void }) {
  const { newDrive, installTools, installing } = useNav();
  const signedIn = useSnap((s) => s.signed_in);
  const returning = useSnap((s) => s.config.drives.length > 0);
  const tools = useSnap((s) => s.tools);
  const toolsReady = tools.rclone_available && tools.winfsp_installed;
  const [skipped, setSkipped] = useState(false);
  const step = !signedIn ? 0 : !toolsReady && !skipped ? 1 : 2;

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex min-h-full max-w-[460px] flex-col justify-center px-5 py-8">
        <Logo className="mx-auto mb-5 size-12" />
        {step === 0 && (
          <Panel
            title={returning ? "Sign in again" : "Your Telegram, as a drive on this PC"}
            text={
              returning
                ? "Your drives are still here. Sign in to connect them again."
                : "Files you save on the drive are kept in private channels that only you can see. Sign in to begin."
            }
          >
            <SignIn />
            <p className="mt-5 flex items-center justify-center gap-1.5 border-t pt-4 text-center text-[12px] text-muted-foreground">
              <LockKeyhole className="size-3.5 flex-none" />
              The sign-in is encrypted and stays on this PC.
            </p>
            <p className="mt-1.5 text-center text-[12px] text-muted-foreground">
              Orbstow is an independent app that uses the Telegram API. It is not made by Telegram.
            </p>
          </Panel>
        )}
        {step === 1 && (
          <Panel title="Connect it with Windows" text="Two free programs give your drive its letter in Explorer. They come with Orbstow; Windows asks for your permission once.">
            <ul className="divide-y">
              <Program name="WinFsp" does="Lets Windows show the drive" ready={tools.winfsp_installed} />
              <Program name="rclone" does="Opens and saves files quickly" ready={tools.rclone_available} />
            </ul>
            <div className="mt-5 grid gap-2">
              <Button loading={installing} onClick={installTools}>
                Install
              </Button>
              <Button variant="ghost" disabled={installing} onClick={() => setSkipped(true)}>
                Later
              </Button>
            </div>
          </Panel>
        )}
        {step === 2 && (
          <Panel title="Set up your first drive" text="Start with an empty drive, or bring back one you used before.">
            <div className="grid gap-2">
              <Button icon={<Plus />} onClick={() => newDrive()}>
                Create a drive
              </Button>
              <Button variant="secondary" icon={<HardDrive />} onClick={() => newDrive(true)}>
                Restore a drive
              </Button>
              <Button variant="ghost" onClick={onDone}>
                Later
              </Button>
            </div>
          </Panel>
        )}
        {!returning && <Stepper size="sm" className="mx-auto mt-7 w-full max-w-[340px]" steps={STEPS} current={step} />}
      </div>
    </div>
  );
}
