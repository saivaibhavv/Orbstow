import {
  ArrowLeft,
  ArrowRight,
  CheckCircle2,
  FolderKanban,
  HardDrive,
  Lock,
  QrCode,
  Smartphone,
  Sparkles,
  Users,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../lib/bridge";
import { cn, focusRing } from "../lib/utils";
import { Button } from "./ui/button";
import { Dialog, Input } from "./ui/controls";
import { SegmentedControl } from "./ui/segmented-control";

/** Crisp 5-digit OTP code input with auto-advance, Backspace, and paste support. */
export function OtpCodeInput({
  value,
  onChange,
}: {
  value: string;
  onChange: (next: string) => void;
}) {
  const refs = useRef<(HTMLInputElement | null)[]>([]);
  const digits = Array.from({ length: 5 }, (_, i) => value[i] ?? "");

  const updateAt = (idx: number, char: string) => {
    const clean = char.replace(/\D/g, "");
    if (!clean) return;
    const arr = [...digits];
    arr[idx] = clean[clean.length - 1];
    onChange(arr.join(""));
    if (idx < 4) refs.current[idx + 1]?.focus();
  };

  return (
    <div
      className="flex items-center justify-center gap-2"
      onPaste={(e) => {
        const pasted = e.clipboardData.getData("text").replace(/\D/g, "").slice(0, 5);
        if (pasted) {
          e.preventDefault();
          onChange(pasted);
          refs.current[Math.min(4, pasted.length)]?.focus();
        }
      }}
    >
      {digits.map((d, i) => (
        <input
          key={i}
          ref={(el) => {
            refs.current[i] = el;
          }}
          type="text"
          inputMode="numeric"
          maxLength={1}
          aria-label={`Digit ${i + 1}`}
          value={d}
          onChange={(e) => updateAt(i, e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Backspace") {
              e.preventDefault();
              const arr = [...digits];
              if (arr[i]) {
                arr[i] = "";
                onChange(arr.join(""));
              } else if (i > 0) {
                arr[i - 1] = "";
                onChange(arr.join(""));
                refs.current[i - 1]?.focus();
              }
            } else if (e.key === "ArrowLeft" && i > 0) {
              refs.current[i - 1]?.focus();
            } else if (e.key === "ArrowRight" && i < 4) {
              refs.current[i + 1]?.focus();
            }
          }}
          className={cn(
            "h-12 w-11 rounded-[10px] border border-border bg-card text-center font-mono text-[18px] font-semibold text-foreground transition-colors focus:border-primary",
            focusRing
          )}
        />
      ))}
    </div>
  );
}

/** Shared reusable Telegram login panel: 1) QR code scan, 2) Phone -> OTP -> optional 2FA. */
export function TelegramLoginPanel({
  onSignedIn,
}: {
  onSignedIn: () => void;
}) {
  const [method, setMethod] = useState<"qr" | "phone">("qr");
  const [qrSvg, setQrSvg] = useState<string | null>(null);
  const [phone, setPhone] = useState("+91 ");
  const [otpStep, setOtpStep] = useState<"phone" | "code" | "2fa">("phone");
  const [otp, setOtp] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (method === "qr") {
      void api.startQrLogin().then((s) => setQrSvg(s.qr_svg ?? null));
    }
  }, [method]);

  const finishLogin = async () => {
    setBusy(true);
    try {
      await api.completeSandboxLogin("Vaibhav");
      onSignedIn();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      <SegmentedControl
        aria-label="Telegram sign-in method"
        value={method}
        onValueChange={(v) => {
          setMethod(v as "qr" | "phone");
          setOtpStep("phone");
          setOtp("");
        }}
        className="w-full"
        options={[
          { value: "qr", label: "QR code", icon: <QrCode /> },
          { value: "phone", label: "Phone & OTP", icon: <Smartphone /> },
        ]}
      />

      {method === "qr" ? (
        <div className="flex flex-col items-center gap-3.5 rounded-[14px] border border-border bg-field/60 p-5 text-center">
          {qrSvg ? (
            <div
              className="overflow-hidden rounded-[12px] bg-white p-2.5 shadow-sm"
              dangerouslySetInnerHTML={{ __html: qrSvg }}
            />
          ) : (
            <div className="size-[196px] rounded-[12px] bg-muted" />
          )}
          <div className="space-y-1">
            <div className="text-[13.5px] font-medium text-foreground">
              Scan with Telegram mobile
            </div>
            <p className="max-w-xs text-[12px] leading-relaxed text-muted-foreground">
              Open Telegram → Settings → Devices → Link Desktop Device and scan this QR code.
            </p>
          </div>
          <Button variant="primary" size="md" loading={busy} onClick={() => void finishLogin()}>
            Complete QR sign-in (sandbox)
          </Button>
        </div>
      ) : (
        <div className="space-y-4 rounded-[14px] border border-border bg-field/60 p-5">
          {otpStep === "phone" && (
            <>
              <div className="space-y-1.5">
                <label htmlFor="tg-login-phone" className="text-[12.5px] font-medium text-foreground">
                  Phone number (with country code)
                </label>
                <Input
                  id="tg-login-phone"
                  value={phone}
                  onChange={(e) => setPhone(e.target.value)}
                  placeholder="+91 98765 43210"
                  autoFocus
                />
                <p className="text-[11.5px] text-muted-foreground">
                  Telegram will send a 5-digit verification code to your active device.
                </p>
              </div>
              <Button
                variant="primary"
                size="md"
                disabled={phone.replace(/\D/g, "").length < 7}
                onClick={() => setOtpStep("code")}
                className="w-full"
              >
                Send verification code
              </Button>
            </>
          )}

          {otpStep === "code" && (
            <>
              <div className="space-y-1 text-center">
                <div className="text-[13.5px] font-medium text-foreground">
                  Enter 5-digit OTP code
                </div>
                <p className="text-[12px] text-muted-foreground">
                  Sent to <span className="font-mono text-foreground">{phone}</span>
                </p>
              </div>
              <OtpCodeInput value={otp} onChange={setOtp} />
              <div className="flex items-center justify-between gap-2 pt-1">
                <Button variant="ghost" size="sm" onClick={() => setOtpStep("phone")}>
                  Change number
                </Button>
                <Button
                  variant="primary"
                  size="md"
                  loading={busy}
                  disabled={otp.length < 5}
                  onClick={() => void finishLogin()}
                >
                  Verify & sign in
                </Button>
              </div>
              <button
                type="button"
                onClick={() => setOtpStep("2fa")}
                className="w-full cursor-pointer text-center text-[11.5px] text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
              >
                Account has two-step verification (2FA)?
              </button>
            </>
          )}

          {otpStep === "2fa" && (
            <>
              <div className="space-y-1.5">
                <label htmlFor="tg-login-2fa" className="text-[12.5px] font-medium text-foreground">
                  Two-step verification password
                </label>
                <Input
                  id="tg-login-2fa"
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder="Enter your Telegram cloud password"
                  autoFocus
                />
              </div>
              <div className="flex items-center justify-between gap-2">
                <Button variant="ghost" size="sm" onClick={() => setOtpStep("code")}>
                  Back to OTP
                </Button>
                <Button
                  variant="primary"
                  size="md"
                  loading={busy}
                  disabled={!password.trim()}
                  onClick={() => void finishLogin()}
                >
                  Unlock & sign in
                </Button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

const STEPS = [
  {
    badge: "Step 1 of 5",
    title: "Welcome to TelegramDrive",
    desc: "Mount your personal Telegram directly as a Windows drive letter — just like Google Drive or a USB disk.",
    icon: HardDrive,
    points: [
      "Copy, open, rename, and delete files natively in Windows Explorer.",
      "Built in Rust + Tauri v2 for fast local streaming and low memory use.",
      "Works offline-first with a local atomic index and 3-way multi-PC sync.",
    ],
  },
  {
    badge: "Step 2 of 5",
    title: "Folders become private channels",
    desc: "Stay organized effortlessly while bypassing Telegram's 2 GB per-file upload limit.",
    icon: FolderKanban,
    points: [
      "Every top-level folder you create spins up a matching private Telegram channel.",
      "Oversized files split automatically into chunks and reassemble seamlessly on read.",
      "Deleting a folder safely detaches it — your Telegram channel and files stay protected.",
    ],
  },
  {
    badge: "Step 3 of 5",
    title: "Multiple drives & accounts",
    desc: "Run multiple drive letters at once and choose whether to segregate or pool Telegram accounts.",
    icon: Users,
    points: [
      "Pick any free drive letter (D–Z or custom) — Windows-occupied letters are blocked.",
      "Add multiple Telegram accounts in Settings → Telegram.",
      "Monitor health, conflicts, and latency for every drive in one compact card.",
    ],
  },
  {
    badge: "Step 4 of 5",
    title: "Queue, Media & encryption",
    desc: "Track uploads, inspect file types, and stay in full control of privacy and visual effects.",
    icon: Lock,
    points: [
      "Live Upload Queue visualizes multi-part merges and one-click conflict resolution.",
      "Media tab groups Photos, Videos, Music, Documents, Archives, and Programs.",
      "Optional AES-256-GCM encryption plus Full / Minimal / None visual effects toggle.",
    ],
  },
];

export const ONBOARDING_KEY = "td-onboarding-done";

export function OnboardingWalkthrough({
  open,
  onClose,
  onComplete,
}: {
  open: boolean;
  onClose: () => void;
  onComplete: () => void;
}) {
  const [step, setStep] = useState(0);
  const isLoginStep = step === STEPS.length;
  const current = STEPS[Math.min(step, STEPS.length - 1)];
  const Icon = current.icon;

  const finish = () => {
    try {
      localStorage.setItem(ONBOARDING_KEY, "1");
    } catch {}
    onComplete();
    onClose();
  };

  return (
    <Dialog
      open={open}
      onClose={finish}
      title={isLoginStep ? "Connect your Telegram" : current.title}
      description={
        isLoginStep
          ? "Choose QR code scan or Phone number + OTP verification."
          : current.desc
      }
    >
      <div className="space-y-5">
        {/* Progress pill indicator */}
        <div className="flex items-center gap-1.5">
          {Array.from({ length: STEPS.length + 1 }, (_, i) => (
            <span
              key={i}
              className={cn(
                "h-1.5 flex-1 rounded-full transition-colors duration-(--kn-dur)",
                i <= step ? "bg-primary" : "bg-foreground/12"
              )}
            />
          ))}
        </div>

        {!isLoginStep ? (
          <>
            <div className="rounded-[14px] border border-border bg-field/60 p-4 space-y-3.5">
              <div className="flex items-center gap-3">
                <div className="flex size-10 flex-none items-center justify-center rounded-[11px] bg-primary text-primary-foreground">
                  <Icon className="size-5" />
                </div>
                <span className="text-[12px] font-medium text-muted-foreground">
                  {current.badge}
                </span>
              </div>
              <ul className="space-y-2.5">
                {current.points.map((pt) => (
                  <li key={pt} className="flex items-start gap-2.5 text-[13px] leading-snug text-foreground">
                    <CheckCircle2 className="mt-0.5 size-4 flex-none text-emerald-500" />
                    <span>{pt}</span>
                  </li>
                ))}
              </ul>
            </div>

            <div className="flex items-center justify-between gap-2">
              <Button
                variant="ghost"
                size="md"
                onClick={finish}
              >
                Skip tour
              </Button>
              <div className="flex gap-2">
                {step > 0 && (
                  <Button
                    variant="secondary"
                    size="md"
                    icon={<ArrowLeft className="size-4" />}
                    onClick={() => setStep((s) => Math.max(0, s - 1))}
                  >
                    Back
                  </Button>
                )}
                <Button
                  variant="primary"
                  size="md"
                  iconRight={<ArrowRight className="size-4" />}
                  onClick={() => setStep((s) => s + 1)}
                >
                  {step === STEPS.length - 1 ? "Sign in" : "Next"}
                </Button>
              </div>
            </div>
          </>
        ) : (
          <>
            <TelegramLoginPanel onSignedIn={finish} />
            <div className="flex items-center justify-between">
              <Button
                variant="ghost"
                size="sm"
                icon={<ArrowLeft className="size-3.5" />}
                onClick={() => setStep(STEPS.length - 1)}
              >
                Back
              </Button>
              <Button variant="secondary" size="sm" icon={<Sparkles className="size-3.5" />} onClick={finish}>
                Explore sandbox first
              </Button>
            </div>
          </>
        )}
      </div>
    </Dialog>
  );
}
