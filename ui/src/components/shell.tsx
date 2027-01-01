import { ArrowUpDown, FolderOpen, HardDrive, Link2, MessagesSquare, Settings2 } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { BottomNav, BottomNavItem } from "@/knowns/ui/bottom-nav";
import { StatusDot, type StatusDotTone } from "@/knowns/ui/status-dot";
import { useNav, type Page } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import { waitFor } from "@/lib/format";
import { Logo } from "./logo";
import { QuickActions } from "./quick-actions";
import { UpdateNotice } from "./update-notice";
import { UploadPanel } from "./upload-panel";

const NAV: { id: Page; label: string; icon: ReactNode }[] = [
  { id: "drives", label: "Drives", icon: <HardDrive /> },
  { id: "files", label: "Files", icon: <FolderOpen /> },
  { id: "activity", label: "Activity", icon: <ArrowUpDown /> },
  { id: "shared", label: "Shared", icon: <Link2 /> },
  { id: "chats", label: "Chats", icon: <MessagesSquare /> },
  { id: "settings", label: "Settings", icon: <Settings2 /> },
];

function Connection() {
  const [latency, wait, sandbox] = [
    useSnap((s) => {
      const d = s.drives.find((x) => x.drive.id === s.active_drive_id);
      return d?.probes.length ? d.latency_ms : undefined; // undefined: not checked yet
    }),
    useSnap((s) => s.flood_wait_seconds),
    useSnap((s) => s.sandbox),
  ];
  const [tone, text]: [StatusDotTone, string] =
    wait > 0
      ? ["warning", `Telegram asks to wait ${waitFor(wait)}`]
      : latency === undefined
        ? ["neutral", "Signed in"]
        : latency === null
          ? ["danger", "Not connected"]
          : ["success", `Connected · ${latency} ms`];
  return (
    <div role="status" className="flex items-center gap-2.5 px-3 text-[12.5px] text-muted-foreground tabular-nums">
      <StatusDot tone={tone} label={false} pulse={false} />
      <span className="truncate">{text}</span>
      {sandbox && <span className="ml-auto rounded-md border px-1.5 text-[11px]">Test</span>}
    </div>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const { page, go } = useNav();
  const waiting = useSnap((s) => s.queue.filter((q) => q.status !== "done").length);
  const main = useRef<HTMLElement>(null);
  useEffect(() => void main.current?.scrollTo(0, 0), [page]);

  return (
    <div className="flex h-full">
      <aside className="flex w-[208px] flex-none flex-col border-r px-3 py-4 max-md:hidden">
        <div className="mb-5 flex items-center gap-2.5 px-2">
          <Logo className="size-7" />
          <span className="text-[14.5px] font-semibold tracking-tight">Orbstow</span>
        </div>
        <nav aria-label="Pages">
          <ul className="grid gap-0.5">
            {NAV.map((n) => (
              <li key={n.id}>
                <button
                  type="button"
                  aria-current={page === n.id ? "page" : undefined}
                  onClick={() => go(n.id)}
                  className={cn(
                    "flex h-9 w-full items-center gap-2.5 rounded-[10px] px-3 text-left text-[13.5px] font-medium transition-colors duration-(--kn-dur-fast) [&_svg]:size-4",
                    focusRing,
                    page === n.id ? "bg-muted text-foreground" : "text-muted-foreground hover:bg-muted/60 hover:text-foreground",
                  )}
                >
                  {n.icon}
                  <span className="flex-1">{n.label}</span>
                  {n.id === "activity" && waiting > 0 && (
                    <span className="rounded-full bg-primary px-1.5 text-[11px] leading-[18px] text-primary-foreground tabular-nums">
                      {waiting}
                    </span>
                  )}
                </button>
              </li>
            ))}
          </ul>
        </nav>
        <div className="mt-auto">
          <Connection />
        </div>
      </aside>

      <main ref={main} className="min-w-0 flex-1 scroll-pt-4 scroll-pb-[min(calc(96px+var(--upload-panel,0px)),35vh)] overflow-y-auto [scrollbar-gutter:stable]">
        <div className="mx-auto max-w-[1040px] px-4 pt-5 pb-[calc(156px+var(--upload-panel,0px))] sm:px-7 md:pt-7 md:pb-[calc(112px+var(--upload-panel,0px))]">
          <UpdateNotice />
          {children}
        </div>
      </main>

      {(page === "drives" || page === "files") && <QuickActions />}
      <UploadPanel />
      <BottomNav label="Pages" mobileOnly>
        {NAV.map((n) => (
          <BottomNavItem
            key={n.id}
            icon={n.icon}
            label={n.label}
            active={page === n.id}
            count={n.id === "activity" ? waiting : null}
            countLabel={`${waiting} uploads`}
            onClick={() => go(n.id)}
          />
        ))}
      </BottomNav>
    </div>
  );
}
