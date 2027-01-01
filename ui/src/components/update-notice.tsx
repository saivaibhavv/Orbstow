import { Download } from "lucide-react";
import { Button } from "@/knowns/ui/button";
import { api } from "@/lib/api";
import { useUpdate } from "@/lib/update";
import { useSnap } from "@/lib/store";
import { useAction } from "./common";

/** Shown on every page while a new version is waiting. The drives disconnect during the update, so the user starts it. */
export function UpdateNotice() {
  const update = useUpdate();
  const uploading = useSnap((s) => s.queue.some((q) => q.status !== "done"));
  const automatic = useSnap((s) => s.config.install_updates);
  const { busy, run } = useAction();
  if (!update) return null;
  return (
    <div role="status" className="mb-5 flex flex-wrap items-center gap-x-4 gap-y-3 rounded-2xl border bg-card px-5 py-3.5">
      <Download className="size-4 flex-none text-muted-foreground" />
      <div className="min-w-[200px] flex-1">
        <div className="text-[13.5px] font-medium">Orbstow {update.version} is available</div>
        <div className="text-[12.5px] text-muted-foreground">
          {update.can_install
            ? `Your drives disconnect for a moment.${uploading ? " Uploads continue afterwards." : ""}${automatic ? " Otherwise it is installed the next time Orbstow starts." : ""}`
            : "Download it and replace this copy."}
        </div>
      </div>
      <Button
        size="md"
        loading={busy === "update"}
        onClick={() => void run("update", () => (update.can_install ? api.installUpdate() : api.openUrl(update.url)))}
      >
        {update.can_install ? "Update now" : "Download"}
      </Button>
    </div>
  );
}
