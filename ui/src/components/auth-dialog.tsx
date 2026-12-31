import { TelegramLoginPanel } from "./onboarding-walkthrough";
import { Dialog } from "./ui/controls";

export function AuthDialog({
  open,
  hasApiCredentials,
  isSandbox,
  onClose,
  onSignedIn,
}: {
  open: boolean;
  hasApiCredentials: boolean;
  isSandbox: boolean;
  onClose: () => void;
  onSignedIn: () => void;
}) {
  return (
    <Dialog
      open={open}
      onClose={onClose}
      title="Connect Telegram"
      description="Link your account via QR scan or Phone number + OTP verification."
    >
      <TelegramLoginPanel
        hasApiCredentials={hasApiCredentials}
        isSandbox={isSandbox}
        onSignedIn={() => {
          onSignedIn();
          onClose();
        }}
      />
    </Dialog>
  );
}
