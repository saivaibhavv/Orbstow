import { Download, ExternalLink, FileUp, Gauge, KeyRound, DatabaseBackup, LockKeyhole, HardDrive, Heart, Info, LogOut, Monitor, MonitorSmartphone, Moon, Paintbrush, Plus, Power, Puzzle, RefreshCw, SlidersHorizontal, Sparkles, Sun, Trash2, UserRound, Wrench } from "lucide-react";
import { useEffect, useState } from "react";
import { Fold } from "@/knowns/lib/motion";
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from "@/knowns/ui/accordion";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Dialog } from "@/knowns/ui/dialog";
import { Empty } from "@/knowns/ui/empty";
import { RadioGroup } from "@/knowns/ui/radio-group";
import { SegmentedControl } from "@/knowns/ui/segmented-control";
import { Switch } from "@/knowns/ui/switch";
import { TabPanelTransition, Tabs, TabsContent, TabsList, TabsTrigger } from "@/knowns/ui/tabs";
import { DriveTile, PageHeader, Row, useAction, useConfirm } from "@/components/common";
import { StopSlider } from "@/components/drive-settings";
import { Logo } from "@/components/logo";
import { CredentialsForm, ExportSetupDialog, ImportSetup } from "@/components/setup-file";
import { ShowCode } from "@/components/pairing";
import { SharingSettings } from "@/components/sharing-setup";
import { api, ApiError } from "@/lib/api";
import { setEffects, useChosenEffects, useEffects, type Effects } from "@/lib/effects";
import { ago, bytes, plural } from "@/lib/format";
import { settingsStart, useNav } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import { SOURCE, useUpdate, WEBSITE } from "@/lib/update";
import type { Account, SettingsPatch, ThemeMode } from "@/lib/types";

const TABS = [
  { id: "general", label: "General" },
  { id: "drives", label: "Drives" },
  { id: "accounts", label: "Accounts" },
  { id: "sharing", label: "Sharing" },
  { id: "updates", label: "Updates" },
  { id: "about", label: "About" },
] as const;

const SYNC = [5, 15, 30, 60, 0];
const UPLOADS = [1, 2, 3, 4, 6, 8];

function General() {
  const config = useSnap((s) => s.config);
  const effects = useEffects();
  const chosen = useChosenEffects();
  const { run } = useAction();
  const save = (patch: SettingsPatch) => void run("save", () => api.updateSettings(patch));
  return (
    <Card className="divide-y overflow-hidden">
      <Row
        icon={<Paintbrush />}
        title="Appearance"
        below={
          <SegmentedControl
            aria-label="Appearance"
            value={config.theme}
            onValueChange={(v) => save({ theme: v as ThemeMode })}
            options={[
              { value: "light", label: "Light", icon: <Sun /> },
              { value: "dark", label: "Dark", icon: <Moon /> },
              { value: "system", label: "Windows", icon: <Monitor /> },
            ]}
          />
        }
      />
      <Row
        icon={<Sparkles />}
        title="Effects"
        description={chosen !== "none" && effects === "none" ? "Animations are turned off in Windows, so they are off here too." : undefined}
        below={
          <RadioGroup
            aria-label="Effects"
            variant="card"
            value={chosen}
            onValueChange={(v) => setEffects(v as Effects)}
            options={[
              { value: "full", label: "Full", description: "Light and waves when a drive connects" },
              { value: "minimal", label: "Minimal", description: "Only short transitions, easy on the graphics card" },
              { value: "none", label: "None", description: "Nothing moves" },
            ]}
          />
        }
      />
      <Row
        icon={<Power />}
        title="Start with Windows"
        description="Opens next to the clock, so your drives are there after you sign in."
        control={<Switch aria-label="Start with Windows" checked={config.start_on_login} onCheckedChange={(start_on_login) => save({ start_on_login })} />}
      />
      <Accordion collapsible className="px-5">
        <AccordionItem value="advanced" className="border-b-0">
          <AccordionTrigger className="text-[13.5px]">
            <span className="flex items-center gap-3.5">
              <span className="grid size-8 flex-none place-items-center rounded-[9px] border bg-field text-muted-foreground">
                <SlidersHorizontal className="size-4" />
              </span>
              Advanced
            </span>
          </AccordionTrigger>
          <AccordionContent>
            <div className="-mx-5 border-t text-foreground">
              <Row
                title="Choose the best values automatically"
                description="Orbstow sends many small files at once and big files one after another, and looks for changes more often while another PC uses the drive."
                control={
                  <Switch aria-label="Choose the best values automatically" checked={config.automatic} onCheckedChange={(automatic) => save({ automatic })} />
                }
              />
              <Fold open={!config.automatic}>
                <Row
                  icon={<Gauge />}
                  title="Uploads at the same time"
                  description="More is quicker for many small files. Big files already use the whole connection."
                  below={
                    <div className="px-1 pb-1">
                      <StopSlider
                        label="Uploads at the same time"
                        stops={UPLOADS}
                        value={config.max_concurrent_uploads}
                        format={String}
                        onCommit={(max_concurrent_uploads) => save({ max_concurrent_uploads })}
                      />
                    </div>
                  }
                />
                <Row
                  icon={<RefreshCw />}
                  title="Look for changes from other PCs"
                  description="Most changes arrive at once. This is the regular check on top."
                  below={
                    <div className="px-1 pb-1">
                      <StopSlider
                        label="Look for changes"
                        stops={SYNC}
                        value={config.auto_sync_interval_min}
                        format={(n) => (n === 0 ? "Off" : n === 60 ? "1 h" : `${n} min`)}
                        onCommit={(auto_sync_interval_min) => save({ auto_sync_interval_min })}
                      />
                    </div>
                  }
                />
              </Fold>
            </div>
          </AccordionContent>
        </AccordionItem>
      </Accordion>
    </Card>
  );
}

function Drives() {
  const drives = useSnap((s) => s.config.drives);
  const tools = useSnap((s) => s.tools);
  const ready = tools.rclone_available && tools.winfsp_installed;
  const { newDrive, editDrive, installTools, installing } = useNav();
  const { busy, run } = useAction();
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-5">
      <Card className="overflow-hidden">
        {drives.length === 0 ? (
          <Empty size="sm" icon={<HardDrive />} title="No drives yet" />
        ) : (
          <ul className="divide-y">
            {drives.map((d) => (
              <li key={d.id} className="flex items-center gap-3 px-5 py-3">
                <DriveTile drive={d} />
                <span className="min-w-0 flex-1 truncate text-[13.5px] font-medium">{d.label}</span>
                <Button size="sm" variant="secondary" onClick={() => editDrive(d.id)} aria-label={`Settings of ${d.label}`}>
                  Settings
                </Button>
              </li>
            ))}
          </ul>
        )}
        <div className="flex flex-wrap gap-2 border-t bg-muted/30 px-5 py-3.5">
          <Button size="md" icon={<Plus />} onClick={() => newDrive()}>
            Add drive
          </Button>
          <Button size="md" variant="secondary" onClick={() => newDrive(true)}>
            Restore a drive
          </Button>
        </div>
      </Card>
      <Card className="divide-y overflow-hidden">
        <Row
          icon={<Puzzle />}
          title="WinFsp and rclone"
          description={ready ? "Connect the drives with Windows Explorer." : "Needed for fast drives. Windows may ask for permission."}
          control={
            ready ? (
              <Badge tone="success" dot>
                Installed
              </Badge>
            ) : (
              <Button size="md" loading={installing} onClick={installTools}>
                Install
              </Button>
            )
          }
        />
        <Row
          icon={<Wrench />}
          title="Remove leftovers"
          description="Deletes local data of drives that are no longer on this PC. Files that are not uploaded yet are kept."
          control={
            <Button
              size="md"
              variant="secondary"
              loading={busy === "clean"}
              onClick={() =>
                void run("clean", api.cleanupCache, (r) =>
                  [
                    r.freed_bytes || r.removed_namespaces ? `${bytes(r.freed_bytes)} freed` : "Nothing to remove",
                    r.kept_dirty > 0 && `${plural(r.kept_dirty, "folder")} kept with files that are not uploaded`,
                  ]
                    .filter(Boolean)
                    .join(". "),
                )
              }
            >
              Clean up
            </Button>
          }
        />
      </Card>
    </div>
  );
}

function AccountRow({ account: a }: { account: Account }) {
  const drives = useSnap((s) => s.config.drives.filter((d) => d.account_id === a.id).map((d) => d.label));
  const { addAccount } = useNav();
  const { busy, run } = useAction();
  const ask = useConfirm();

  const signOut = async () => {
    const ok = await ask({
      title: `Sign out ${a.label}?`,
      description: "Drives of this account stop until you sign in again. Nothing is deleted.",
      confirm: "Sign out",
    });
    if (ok) await run("out", () => api.signOut(a.id));
  };
  const remove = async () => {
    const ok = await ask({
      title: `Remove ${a.label} from this PC?`,
      description: "Files on Telegram stay where they are.",
      confirm: "Remove account",
      danger: true,
    });
    if (!ok) return;
    await run("remove", async () => {
      try {
        await api.removeAccount(a.id, false);
      } catch (e) {
        if (!(e instanceof ApiError) || e.code !== "refused") throw e;
        const sure = await ask({ title: "Remove its drives as well?", description: `${e.message}.`, confirm: "Remove all", danger: true });
        if (sure) await api.removeAccount(a.id, true);
      }
    });
  };

  return (
    <li className="flex flex-wrap items-center gap-3 px-5 py-3.5">
      <span className="grid size-9 flex-none place-items-center rounded-full bg-muted text-[14px] font-medium" aria-hidden="true">
        {[...a.label][0]?.toUpperCase()}
      </span>
      <div className="min-w-0 flex-1 basis-[160px]">
        <div className="flex items-center gap-2">
          <span className="truncate text-[13.5px] font-medium">{a.label}</span>
          {!a.connected && <Badge tone="warning">Signed out</Badge>}
        </div>
        <div className="truncate text-[12.5px] text-muted-foreground tabular-nums">
          {[a.phone && `+${a.phone.replace(/^\+/, "")}`, drives.length ? `Drives: ${drives.join(", ")}` : null].filter(Boolean).join(" · ")}
        </div>
      </div>
      <div className="flex gap-1.5">
        {a.connected ? (
          <Button size="sm" variant="secondary" icon={<LogOut />} loading={busy === "out"} onClick={() => void signOut()}>
            Sign out
          </Button>
        ) : (
          <Button size="sm" onClick={addAccount}>
            Sign in
          </Button>
        )}
        <Button size="sm" variant="ghost" icon={<Trash2 />} aria-label={`Remove ${a.label}`} loading={busy === "remove"} onClick={() => void remove()} />
      </div>
    </li>
  );
}

function Accounts() {
  const accounts = useSnap((s) => s.config.accounts);
  const apiId = useSnap((s) => s.api_id);
  const { addAccount } = useNav();
  const sharing = useSnap((s) => s.sharing.ready);
  const saved = useSnap((s) => s.setup_saved);
  const encrypted = useSnap((s) => s.config.drives.some((d) => d.encryption_enabled));
  const keepKeys = useSnap((s) => s.config.keep_keys.on);
  const { run } = useAction();
  const saveKeys = (keep_keys: boolean) => run("keys", () => api.updateSettings({ keep_keys }));
  const [exporting, setExporting] = useState(false);
  const [changing, setChanging] = useState(false);
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-5">
      <Card className="overflow-hidden">
        <ul className="divide-y">
          {accounts.map((a) => (
            <AccountRow key={a.id} account={a} />
          ))}
        </ul>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2.5 border-t bg-muted/30 px-5 py-3.5">
          <Button size="md" icon={<UserRound />} onClick={addAccount}>
            Add account
          </Button>
          <p className="min-w-[200px] flex-1 text-[12.5px] text-muted-foreground">
            A new drive can use one account, or spread its folders over all of them.
          </p>
        </div>
      </Card>
      <Card className="divide-y overflow-hidden">
        <Row
          icon={<MonitorSmartphone />}
          title="Set up another PC"
          description="Show a code here and type it there. The other PC is signed in and gets your settings and the same drives. Without sharing, use a setup file."
          below={
            <div className="flex flex-wrap gap-2">
              <ShowCode />
              <Button size="md" variant="secondary" icon={<FileUp />} onClick={() => setExporting(true)}>
                Save setup file
              </Button>
              <ImportSetup size="md">Open setup file</ImportSetup>
            </div>
          }
        />
        {sharing && (
          <Row
            icon={<DatabaseBackup />}
            title={saved ? "Your set-up is saved" : "Saving your set-up"}
            description="Your Telegram app, Cloudflare access, settings and list of drives are kept locked in your own Cloudflare account. Any sign-in on another PC brings them back."
          />
        )}
        {sharing && (encrypted || keepKeys) && (
          <Row
            icon={<LockKeyhole />}
            title="Save the keys of encrypted drives too"
            description={
              keepKeys
                ? "Other PCs open your encrypted drives without the passphrase. Whoever gets into your Telegram account can open them as well."
                : "Other PCs ask for the passphrase of encrypted drives once."
            }
            control={<Switch checked={keepKeys} onCheckedChange={(keep_keys) => void saveKeys(keep_keys)} aria-label="Save the keys of encrypted drives too" />}
          />
        )}
        <Row
          icon={<KeyRound />}
          title="Your Telegram app"
          description={apiId > 0 ? `App ${apiId} from my.telegram.org` : "Not set up"}
          control={
            <Button size="md" variant="secondary" onClick={() => setChanging(true)}>
              Change
            </Button>
          }
        />
      </Card>
      <ExportSetupDialog open={exporting} onClose={() => setExporting(false)} />
      <Dialog
        open={changing}
        onOpenChange={() => setChanging(false)}
        size="sm"
        title="Your Telegram app"
        description="Both values come from my.telegram.org."
        bodyClassName="px-5 pt-3 pb-6"
        sheet
      >
        {changing && <CredentialsForm button="Save" onDone={() => setChanging(false)} />}
      </Dialog>
    </div>
  );
}

function Updates() {
  const update = useUpdate();
  const { busy, run } = useAction();
  const version = useSnap((s) => s.app_version);
  const checks = useSnap((s) => s.config.check_updates);
  const installs = useSnap((s) => s.config.install_updates);
  const [checked, setChecked] = useState<number | null>(null);
  const save = (patch: SettingsPatch) => void run("save", () => api.updateSettings(patch));
  return (
    <Card className="divide-y overflow-hidden">
      <Row
        icon={<Download />}
        title={update ? `Orbstow ${update.version} is available` : `Orbstow ${version}`}
        description={
          update
            ? update.can_install
              ? "Your drives disconnect for a moment while it is installed."
              : "Download it and replace this copy."
            : checked
              ? `The newest version. Checked ${ago(checked)}.`
              : "Installed on this PC"
        }
        control={
          update ? (
            <Button
              size="md"
              loading={busy === "update"}
              onClick={() => void run("update", () => (update.can_install ? api.installUpdate() : api.openUrl(update.url)))}
            >
              {update.can_install ? "Update now" : "Download"}
            </Button>
          ) : (
            <Button
              size="md"
              variant="secondary"
              loading={busy === "check"}
              onClick={() => void run("check", api.checkUpdate).then((r) => r !== undefined && setChecked(Date.now()))}
            >
              Check now
            </Button>
          )
        }
      />
      <Row
        title="Look for new versions"
        description="Asks GitHub a few times a day. Nothing about you is sent."
        control={<Switch aria-label="Look for new versions" checked={checks} onCheckedChange={(check_updates) => save({ check_updates })} />}
      />
      <Row
        title="Install them automatically"
        description="When Orbstow starts, before your drives connect, so no open file is interrupted."
        control={
          <Switch
            aria-label="Install them automatically"
            checked={checks && installs}
            disabled={!checks}
            onCheckedChange={(install_updates) => save({ install_updates })}
          />
        }
      />
    </Card>
  );
}

function About() {
  const { run } = useAction();
  const open = (url: string) => void run("open", () => api.openUrl(url));
  const [version, dir, stats] = [useSnap((s) => s.app_version), useSnap((s) => s.data_dir), useSnap((s) => s.stats)];
  const drive = useSnap((s) => s.drives.find((d) => d.drive.id === s.active_drive_id)?.drive.label);
  return (
    <Card className="divide-y overflow-hidden">
      <div className="flex items-center gap-4 px-5 py-5">
        <Logo className="size-11" />
        <div className="min-w-0 flex-1">
          <div className="text-[15px] font-semibold tracking-tight">Orbstow</div>
          <div className="text-[12.5px] text-muted-foreground tabular-nums">Version {version}</div>
        </div>
      </div>
      <Row
        icon={<Info />}
        title="Data on this PC"
        description={
          <span data-selectable className="font-mono text-[12px] break-all">
            {dir}
          </span>
        }
      />
      {drive && (
        <Row
          icon={<HardDrive />}
          title={drive}
          description={`${plural(stats.files, "file")} in ${plural(stats.folders, "folder")}, ${bytes(stats.bytes)} in ${plural(stats.total_parts, "part")}`}
        />
      )}
      <Row
        icon={<Heart />}
        title="Free and open source"
        description="By PiCode Development, under the MIT license. Independent, and not made or endorsed by Telegram."
        below={
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="secondary" icon={<ExternalLink />} onClick={() => open(WEBSITE)}>
              Website
            </Button>
            <Button size="sm" variant="secondary" icon={<ExternalLink />} onClick={() => open(SOURCE)}>
              Source code
            </Button>
            <Button size="sm" variant="secondary" icon={<ExternalLink />} onClick={() => open(`${SOURCE}/issues/new/choose`)}>
              Report a problem
            </Button>
          </div>
        }
      />
    </Card>
  );
}

const PANEL = { general: General, drives: Drives, accounts: Accounts, sharing: SharingSettings, updates: Updates, about: About };

export function SettingsPage() {
  const [tab, setTab] = useState<keyof typeof PANEL>(settingsStart.tab);
  useEffect(() => void (settingsStart.tab = "general"), []);
  const order = TABS.map((t) => t.id);
  const Panel = PANEL[tab];
  return (
    <div className="mx-auto max-w-[720px]">
      <PageHeader title="Settings" />
      <Tabs value={tab} onValueChange={(v) => setTab(v as typeof tab)}>
        <TabsList aria-label="Settings" className="mb-5">
          {TABS.map((t) => (
            <TabsTrigger key={t.id} value={t.id}>
              {t.label}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabPanelTransition value={tab} order={order}>
          <TabsContent value={tab}>
            <Panel />
          </TabsContent>
        </TabPanelTransition>
      </Tabs>
    </div>
  );
}
