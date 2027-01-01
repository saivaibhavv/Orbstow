import { ArrowLeft, QrCode, Smartphone } from "lucide-react";
import { useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Field, Input } from "@/knowns/ui/input";
import { OtpInput } from "@/knowns/ui/otp-input";
import { PasswordField } from "@/knowns/ui/password-field";
import { SegmentedControl } from "@/knowns/ui/segmented-control";
import { Spinner } from "@/knowns/ui/spinner";
import { Skeleton } from "@/knowns/ui/skeleton";
import { api, messageOf } from "@/lib/api";
import { refresh, useSnap } from "@/lib/store";
import { Beam } from "./effects";

type Method = "qr" | "phone";

let leaving: ReturnType<typeof setTimeout> | undefined;

/** Both ways to sign in. The result arrives with the state, so there is no "done" callback. */
export function SignIn() {
  const login = useSnap((s) => s.login);
  const joining = useSnap((s) => s.joining);
  const [method, setMethod] = useState<Method>("qr");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [phone, setPhone] = useState(useSnap((s) => (s.config.known_phone ? `+${s.config.known_phone.replace(/^\+/, "")}` : "")));
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [focused, setFocused] = useState(false);

  const attempt = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await refresh();
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setBusy(false);
    }
  };

  // Shows a QR code when the form opens and ends the attempt when it closes. A new attempt ends the
  // old one itself: a late cancel would hit the new one.
  useEffect(() => {
    clearTimeout(leaving);
    if (method === "qr") void attempt(api.startQrLogin);
    else void api.cancelLogin();
    return () => {
      leaving = setTimeout(() => void api.cancelLogin(), 100);
    };
  }, [method]);

  const shown = error ?? login.error;
  const problem = shown && (
    <Alert tone="danger" className="text-left">
      {shown}
    </Alert>
  );

  if (login.step === "password") {
    return (
      <form
        className="grid gap-4 text-left"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => api.verifyPassword(password));
        }}
      >
        <Field
          id="cloud-password"
          label="Your Telegram password"
          hint={login.password_hint ? `Hint: ${login.password_hint}` : "This account is protected with two-step verification."}
        >
          <PasswordField
            id="cloud-password"
            size="lg"
            purpose="current"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoFocus
          />
        </Field>
        {problem}
        <Button type="submit" loading={busy} disabled={!password}>
          Sign in
        </Button>
      </form>
    );
  }

  if (login.step === "code") {
    return (
      <div className="grid gap-4">
        <div>
          <div className="text-[13.5px] font-medium">Enter the code</div>
          <p className="mt-1 text-[12.5px] text-muted-foreground">
            Telegram sent it to {login.phone}. Look in the Telegram app on another device first.
          </p>
        </div>
        <OtpInput
          className="justify-center"
          length={5}
          value={code}
          onValueChange={setCode}
          onComplete={(c) => void attempt(() => api.verifyCode(c))}
          invalid={!!shown}
          disabled={busy}
          autoFocus
          aria-label="Code from Telegram"
        />
        {problem}
        <Button
          variant="ghost"
          size="md"
          icon={<ArrowLeft />}
          className="justify-self-center"
          onClick={() => {
            setCode("");
            void attempt(api.cancelLogin);
          }}
        >
          Use another number
        </Button>
      </div>
    );
  }

  if (joining) {
    return (
      <div className="grid justify-items-center gap-4 py-3 text-center">
        <Spinner className="size-6" />
        <p role="status" className="text-[13px] text-muted-foreground">
          Your other PC lets this one in. Keep Orbstow open there.
        </p>
        {problem}
        <Button variant="ghost" size="md" onClick={() => void attempt(api.stopJoining)}>
          Sign in another way
        </Button>
      </div>
    );
  }

  return (
    <div className="grid gap-5">
      <SegmentedControl
        aria-label="Way to sign in"
        className="justify-self-center"
        value={method}
        onValueChange={(v) => {
          setError(null);
          setMethod(v as Method);
        }}
        options={[
          { value: "qr", label: "QR code", icon: <QrCode /> },
          { value: "phone", label: "Phone number", icon: <Smartphone /> },
        ]}
      />
      {method === "qr" ? (
        <div className="grid justify-items-center gap-4">
          {login.step === "qr" && login.qr_svg ? (
            <img
              alt="QR code for signing in"
              className="size-[208px] rounded-[14px] border bg-white p-2"
              src={`data:image/svg+xml;utf8,${encodeURIComponent(login.qr_svg)}`}
            />
          ) : (
            <Skeleton className="size-[208px] rounded-[14px]" />
          )}
          {problem}
          {shown && !login.qr_svg ? (
            <Button variant="secondary" size="md" loading={busy} onClick={() => void attempt(api.startQrLogin)}>
              Try again
            </Button>
          ) : (
            <ol className="grid list-decimal gap-1 pl-5 text-left text-[12.5px] text-muted-foreground">
              <li>Open Telegram on your phone.</li>
              <li>Go to Settings, then Devices, then Link Desktop Device.</li>
              <li>Point your phone at this code.</li>
            </ol>
          )}
        </div>
      ) : (
        <form
          className="grid gap-4 text-left"
          onSubmit={(e) => {
            e.preventDefault();
            void attempt(() => api.sendCode(phone));
          }}
        >
          <Field id="phone" label="Phone number" hint="With country code. Telegram sends you a code.">
            <Beam line active={focused} color="ocean" className="rounded-[10px]">
              <Input
                id="phone"
                size="lg"
                type="tel"
                autoComplete="tel"
                placeholder="+91 98765 43210"
                value={phone}
                onChange={(e) => setPhone(e.target.value)}
                onFocus={() => setFocused(true)}
                onBlur={() => setFocused(false)}
                autoFocus
              />
            </Beam>
          </Field>
          {problem}
          <Button type="submit" loading={busy} disabled={phone.replace(/\D/g, "").length < 7}>
            Send code
          </Button>
        </form>
      )}
    </div>
  );
}
