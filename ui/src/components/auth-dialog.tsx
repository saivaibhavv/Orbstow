import { TelegramLoginPanel } from "./onboarding-walkthrough";
import { Dialog } from "./ui/controls";

export function AuthDialog({
  open,
  onClose,
  onSignedIn,
}: {
  open: boolean;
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
        onSignedIn={() => {
          onSignedIn();
          onClose();
        }}
      />
    </Dialog>
  );
}
