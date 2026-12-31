import {
  Cpu,
  Database,
  HardDrive,
  KeyRound,
  Lock,
  LogOut,
  Monitor,
  Moon,
  Plus,
  Power,
  RefreshCw,
  Shield,
  Sliders,
  Sun,
  Trash2,
  Users,
  Zap,
} from "lucide-react";
import { useState } from "react";
import { api } from "../lib/bridge";
import { useEffectsMode, type EffectsMode } from "../lib/effects";
import type { AppConfig, EngineSnapshot, MountEngineMode, ThemeMode } from "../lib/types";
import { formatBytes } from "../lib/utils";
import { DriveLetterPicker } from "./drive-letter-picker";
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from "./ui/accordion";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "./ui/card";
import { Dialog, Input, SelectableCard, SwitchRow } from "./ui/controls";
import { SegmentedControl } from "./ui/segmented-control";
import { Slider } from "./ui/slider";

type SettingsTab = "drive" | "storage" | "telegram" | "appearance";

export function SettingsPanel({
  snapshot,
  onConfigPatch,
  onThemeChange,
  onOpenAuth,
  onOpenWalkthrough,
  onSignOut,
  onNotify,
}: {
  snapshot: EngineSnapshot;
  onConfigPatch: (patch: Partial<AppConfig> & { api_hash?: string }) => Promise<void>;
  onThemeChange: (mode: ThemeMode) => void;
  onOpenAuth: () => void;
  onOpenWalkthrough: () => void;
  onSignOut: () => void;
  onNotify: (msg: string) => void;
}) {
  const { mode: effectsMode, setMode: setEffectsMode } = useEffectsMode();
  const [subTab, setSubTab] = useState<SettingsTab>("drive");
  const [apiIdInput, setApiIdInput] = useState(snapshot.config.api_id > 0 ? String(snapshot.config.api_id) : "");
  const [apiHashInput, setApiHashInput] = useState("");
  const [savingKey, setSavingKey] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [addAccOpen, setAddAccOpen] = useState(false);
  const [accLabel, setAccLabel] = useState("");
  const [accPhone, setAccPhone] = useState("+");
  const [accApiId, setAccApiId] = useState("");
  const [accColor, setAccColor] = useState<"emerald" | "sky" | "amber" | "violet" | "rose">("violet");

  const cfg = snapshot.config;
  const otherDriveLetters = snapshot.drives
    .slice(1)
    .map((d) => d.drive.letter.toUpperCase());

  const handleAddAccount = async () => {
    if (!accLabel.trim()) return;
    await api.addAccount(accLabel.trim(), accPhone.trim() || "Unknown", Number.parseInt(accApiId, 10) || 0, accColor);
    setAccLabel("");
    setAccPhone("+");
    setAccApiId("");
    setAddAccOpen(false);
    onNotify(`Added Telegram account "${accLabel.trim()}"`);
    void onConfigPatch({});
  };

  const saveApiKey = async () => {
    const parsedId = Number.parseInt(apiIdInput.trim(), 10);
    if (!Number.isFinite(parsedId) || parsedId <= 0) return;
    setSavingKey(true);
    try {
      await onConfigPatch({ api_id: parsedId, api_hash: apiHashInput.trim() || undefined });
      setApiHashInput("");
      onNotify("Telegram API credentials saved securely.");
    } finally {
      setSavingKey(false);
    }
  };

  const handleCleanup = async () => {
    setCleaning(true);
    try {
      const rep = await api.cleanupCache();
      onNotify(`Cleaned ${rep.removed_namespaces} stale cache folder(s) (${formatBytes(rep.freed_bytes)} freed).`);
    } finally {
      setCleaning(false);
    }
  };

  return (
    <Card>
      <CardHeader className="gap-3 pb-3">
        <div>
          <CardTitle>Settings</CardTitle>
          <CardDescription>Grouped preferences with live persistence and zero restart required</CardDescription>
        </div>

        <SegmentedControl
          aria-label="Settings sections"
          value={subTab}
          onValueChange={(v) => setSubTab(v as SettingsTab)}
          options={[
            { value: "drive", label: "Drive" },
            { value: "storage", label: "Storage" },
            { value: "telegram", label: "Telegram" },
            { value: "appearance", label: "Appearance" },
          ]}
        />
      </CardHeader>

      <CardContent className="pt-1">
        {subTab === "drive" && (
          <div className="kn-page-enter space-y-5">
            <DriveLetterPicker
              label="Primary drive letter"
              value={cfg.drive_letter}
              onChange={(v) => void onConfigPatch({ drive_letter: v })}
              systemUsed={snapshot.system_used_letters}
              assignedLetters={otherDriveLetters}
            />

            <div className="space-y-2">
              <div className="text-[13px] font-medium text-foreground">Mount engine</div>
              <div role="radiogroup" aria-label="Mount engine" className="grid gap-2.5 sm:grid-cols-3">
                {(
                  [
                    {
                      id: "auto" as MountEngineMode,
                      title: "Automatic",
                      desc: "Uses rclone + WinFsp when available, else Windows WebDAV",
                      icon: <Zap />,
                    },
                    {
                      id: "rclone-winfsp" as MountEngineMode,
                      title: "WinFsp",
                      desc: "High speed, no 50 MB file cap, VFS cache support",
                      icon: <HardDrive />,
                    },
                    {
                      id: "native-webdav" as MountEngineMode,
                      title: "WebDAV",
                      desc: "Built-in Windows WebClient fallback (50 MB limit)",
                      icon: <Cpu />,
                    },
                  ] as const
                ).map((item) => (
                  <SelectableCard
                    key={item.id}
                    selected={cfg.mount_engine === item.id}
                    onClick={() => void onConfigPatch({ mount_engine: item.id })}
                    icon={item.icon}
                    title={item.title}
                    description={item.desc}
                  />
                ))}
              </div>
            </div>

            <div className="space-y-2.5">
              <SwitchRow
                icon={<Power />}
                title="Auto-mount on launch"
                description="Mount your Telegram drive immediately after sign-in"
                checked={cfg.auto_mount}
                onCheckedChange={(v) => void onConfigPatch({ auto_mount: v })}
              />
              <SwitchRow
                icon={<Monitor />}
                title="Start with Windows"
                description="Launch silently to the system tray on login"
                checked={cfg.start_on_login}
                onCheckedChange={(v) => void onConfigPatch({ start_on_login: v })}
              />
            </div>
          </div>
        )}

        {subTab === "storage" && (
          <div className="kn-page-enter space-y-5">
            <Slider
              label="Split chunk size"
              hint="Files larger than this split into sequential Telegram messages and compile back into one file on read."
              stops={[250, 500, 1000, 1500, 1900]}
              value={cfg.part_size_mib}
              formatValue={(v) => (v >= 1000 ? `${(v / 1000).toFixed(v % 1000 === 0 ? 0 : 1)} GB` : `${v} MB`)}
              onValueChange={(v) => void onConfigPatch({ part_size_mib: v })}
            />

            <SwitchRow
              icon={<Database />}
              title="Local VFS disk cache"
              description="Keep recently opened files on disk so apps can edit directly"
              checked={cfg.cache_enabled}
              onCheckedChange={(v) => void onConfigPatch({ cache_enabled: v })}
            />

            {cfg.cache_enabled && (
              <Slider
                label="Maximum cache size"
                stops={[2, 5, 10, 25, 50]}
                value={cfg.cache_size_gb}
                formatValue={(v) => `${v} GB`}
                onValueChange={(v) => void onConfigPatch({ cache_size_gb: v })}
              />
            )}

            <SwitchRow
              icon={<Lock />}
              title="AES-256-GCM encryption"
              description="Encrypt every uploaded chunk locally before sending to Telegram"
              checked={cfg.encryption_enabled}
              tone="emerald"
              onCheckedChange={(v) => void onConfigPatch({ encryption_enabled: v })}
            />

            <Accordion>
              <AccordionItem value="advanced-storage">
                <AccordionTrigger>
                  <Sliders className="size-4 text-muted-foreground" />
                  Advanced storage & cache controls
                </AccordionTrigger>
                <AccordionContent className="space-y-4">
                  <Slider
                    label="Parallel uploads"
                    stops={[1, 2, 3, 4]}
                    value={cfg.max_concurrent_uploads}
                    formatValue={(v) => `${v}x`}
                    onValueChange={(v) => void onConfigPatch({ max_concurrent_uploads: v })}
                  />
                  <div className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-border bg-field/60 p-3">
                    <div>
                      <div className="text-[13px] font-medium text-foreground">Clean stale VFS cache</div>
                      <div className="text-[12px] text-muted-foreground">
                        Only removes namespaces verified as <code className="font-mono">Dirty: false</code>
                      </div>
                    </div>
                    <Button
                      variant="secondary"
                      size="sm"
                      loading={cleaning}
                      icon={<Trash2 className="size-3.5" />}
                      onClick={() => void handleCleanup()}
                    >
                      Clean now
                    </Button>
                  </div>
                </AccordionContent>
              </AccordionItem>
            </Accordion>
          </div>
        )}

        {subTab === "telegram" && (
          <div className="kn-page-enter space-y-5">
            {/* Multi-account mode: Segregated per drive vs Pooled together */}
            <div className="space-y-2">
              <div className="text-[13px] font-medium text-foreground">Multi-account mode</div>
              <div role="radiogroup" aria-label="Multi-account mode" className="grid gap-2.5 sm:grid-cols-2">
                <SelectableCard
                  selected={cfg.account_mode === "segregated"}
                  onClick={() => {
                    void api.setAccountMode("segregated").then(() => {
                      onNotify("Accounts segregated per drive");
                      void onConfigPatch({});
                    });
                  }}
                  icon={<HardDrive />}
                  title="Segregated per drive"
                  description="Assign each virtual drive to its own dedicated Telegram account"
                />
                <SelectableCard
                  selected={cfg.account_mode === "pooled"}
                  onClick={() => {
                    void api.setAccountMode("pooled").then(() => {
                      onNotify("Accounts pooled across drives");
                      void onConfigPatch({});
                    });
                  }}
                  icon={<Users />}
                  title="Pooled together"
                  description="Spread channels & files across all connected accounts"
                />
              </div>
            </div>

            {/* Connected accounts list */}
            <div className="space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="text-[13px] font-medium text-foreground">
                  Telegram accounts ({cfg.accounts.length})
                </div>
                <Button variant="secondary" size="sm" icon={<Plus className="size-3.5" />} onClick={() => setAddAccOpen(true)}>
                  Add account
                </Button>
              </div>

              <div className="space-y-2">
                {cfg.accounts.map((acc) => (
                  <div
                    key={acc.id}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-border bg-field/60 p-3.5"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-[13.5px] font-semibold text-foreground">{acc.label}</span>
                        <Badge tone={acc.connected ? "success" : "neutral"} dot>
                          {acc.connected ? "Connected" : "Signed out"}
                        </Badge>
                      </div>
                      <div className="mt-0.5 font-mono text-[11.5px] text-muted-foreground">
                        {acc.phone} · api_id {acc.api_id || "default"}
                      </div>
                    </div>
                    {cfg.accounts.length > 1 && (
                      <Button
                        variant="ghost"
                        size="xs"
                        aria-label={`Remove ${acc.label}`}
                        icon={<Trash2 className="size-3.5" />}
                        onClick={() => {
                          void api.removeAccount(acc.id).then(() => {
                            onNotify(`Removed ${acc.label}`);
                            void onConfigPatch({});
                          });
                        }}
                      />
                    )}
                  </div>
                ))}
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3 rounded-[14px] border border-border bg-field/60 p-4">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <span className="text-[14px] font-semibold text-foreground">
                    Active session: {snapshot.auth.user_name ?? "Not signed in"}
                  </span>
                </div>
                <div className="mt-0.5 text-[12px] text-muted-foreground">
                  {snapshot.auth.phone ?? snapshot.auth.backend}
                </div>
              </div>
              {snapshot.auth.status === "signedin" ? (
                <Button variant="destructive" size="sm" icon={<LogOut className="size-3.5" />} onClick={onSignOut}>
                  Sign out
                </Button>
              ) : (
                <Button variant="primary" size="sm" onClick={onOpenAuth}>
                  Sign in
                </Button>
              )}
            </div>

            <Dialog
              open={addAccOpen}
              onClose={() => setAddAccOpen(false)}
              title="Add Telegram account"
              description="Connect another personal or work Telegram account to assign to separate drives or pool together."
            >
              <div className="space-y-3.5">
                <div className="space-y-1">
                  <label htmlFor="acc-label" className="text-[12px] font-medium text-foreground">
                    Account label
                  </label>
                  <Input id="acc-label" value={accLabel} onChange={(e) => setAccLabel(e.target.value)} placeholder="e.g. Media Storage" autoFocus />
                </div>
                <div className="grid gap-3 sm:grid-cols-2">
                  <div className="space-y-1">
                    <label htmlFor="acc-phone" className="text-[12px] font-medium text-foreground">
                      Phone number
                    </label>
                    <Input id="acc-phone" value={accPhone} onChange={(e) => setAccPhone(e.target.value)} placeholder="+1 555 0100" />
                  </div>
                  <div className="space-y-1">
                    <label htmlFor="acc-api" className="text-[12px] font-medium text-foreground">
                      api_id (optional)
                    </label>
                    <Input id="acc-api" value={accApiId} onChange={(e) => setAccApiId(e.target.value)} placeholder="2489104" />
                  </div>
                </div>
                <div className="flex gap-2">
                  {(["emerald", "sky", "amber", "violet", "rose"] as const).map((c) => (
                    <button
                      key={c}
                      type="button"
                      aria-label={c}
                      onClick={() => setAccColor(c)}
                      className={`size-7 cursor-pointer rounded-full border ${accColor === c ? "border-foreground scale-110" : "border-border opacity-70"}`}
                      style={{
                        backgroundColor:
                          c === "emerald" ? "#10b981" : c === "sky" ? "#0ea5e9" : c === "amber" ? "#f59e0b" : c === "violet" ? "#8b5cf6" : "#f43f5e",
                      }}
                    />
                  ))}
                </div>
                <div className="flex justify-end gap-2 pt-1">
                  <Button variant="secondary" size="md" onClick={() => setAddAccOpen(false)}>
                    Cancel
                  </Button>
                  <Button variant="primary" size="md" disabled={!accLabel.trim()} onClick={() => void handleAddAccount()}>
                    Add account
                  </Button>
                </div>
              </div>
            </Dialog>

            <Slider
              label="Auto-sync interval"
              stops={[5, 15, 30, 60, 120]}
              value={cfg.auto_sync_interval_min}
              formatValue={(v) => (v >= 60 ? `${v / 60}h` : `${v}m`)}
              onValueChange={(v) => void onConfigPatch({ auto_sync_interval_min: v })}
            />

            <SwitchRow
              icon={<RefreshCw />}
              title="Auto-retry FloodWait"
              description="Wait out Telegram rate-limit delays automatically instead of aborting"
              checked={cfg.auto_retry_flood_wait}
              onCheckedChange={(v) => void onConfigPatch({ auto_retry_flood_wait: v })}
            />

            <Accordion>
              <AccordionItem value="api-keys">
                <AccordionTrigger>
                  <KeyRound className="size-4 text-muted-foreground" />
                  Custom Telegram API credentials (api_id / api_hash)
                </AccordionTrigger>
                <AccordionContent className="space-y-3">
                  <div className="grid gap-3 sm:grid-cols-2">
                    <div className="space-y-1">
                      <label className="text-[12px] font-medium text-muted-foreground" htmlFor="tg-api-id">
                        api_id
                      </label>
                      <Input
                        id="tg-api-id"
                        value={apiIdInput}
                        onChange={(e) => setApiIdInput(e.target.value)}
                        placeholder="e.g. 2489104"
                      />
                    </div>
                    <div className="space-y-1">
                      <label className="text-[12px] font-medium text-muted-foreground" htmlFor="tg-api-hash">
                        api_hash {cfg.has_api_hash ? "(saved)" : ""}
                      </label>
                      <Input
                        id="tg-api-hash"
                        type="password"
                        value={apiHashInput}
                        onChange={(e) => setApiHashInput(e.target.value)}
                        placeholder={cfg.has_api_hash ? "••••••••••••••••" : "Paste hash"}
                      />
                    </div>
                  </div>
                  <div className="flex justify-end">
                    <Button variant="secondary" size="sm" loading={savingKey} onClick={() => void saveApiKey()}>
                      Save credentials
                    </Button>
                  </div>
                </AccordionContent>
              </AccordionItem>
            </Accordion>
          </div>
        )}

        {subTab === "appearance" && (
          <div className="kn-page-enter space-y-5">
            <div className="space-y-2">
              <div className="text-[13px] font-medium text-foreground">Theme</div>
              <div role="radiogroup" aria-label="Color theme" className="grid gap-2.5 sm:grid-cols-3">
                {(
                  [
                    { id: "dark" as ThemeMode, title: "Dark", desc: "Neutral graphite #0A0A0A", icon: <Moon /> },
                    { id: "light" as ThemeMode, title: "Light", desc: "Clean white #FFFFFF", icon: <Sun /> },
                    { id: "system" as ThemeMode, title: "System", desc: "Follow Windows theme", icon: <Monitor /> },
                  ] as const
                ).map((item) => (
                  <SelectableCard
                    key={item.id}
                    selected={cfg.theme === item.id}
                    onClick={() => onThemeChange(item.id)}
                    icon={item.icon}
                    title={item.title}
                    description={item.desc}
                  />
                ))}
              </div>
            </div>

            <div className="space-y-2">
              <div className="text-[13px] font-medium text-foreground">Visual effects & animations</div>
              <div role="radiogroup" aria-label="Visual effects mode" className="grid gap-2.5 sm:grid-cols-3">
                {(
                  [
                    {
                      id: "full" as EffectsMode,
                      title: "Full",
                      desc: "Rich interactive waves, pixel-mosaic shader & ambient border glow",
                      icon: <Zap />,
                    },
                    {
                      id: "minimal" as EffectsMode,
                      title: "Minimal",
                      desc: "Lightweight CSS wave sheen, mosaic tiles & beam (recommended)",
                      icon: <Sliders />,
                    },
                    {
                      id: "none" as EffectsMode,
                      title: "None",
                      desc: "Disable all decorative animations for max speed & battery",
                      icon: <Shield />,
                    },
                  ] as const
                ).map((item) => (
                  <SelectableCard
                    key={item.id}
                    selected={effectsMode === item.id}
                    onClick={() => {
                      setEffectsMode(item.id);
                      onNotify(`Visual effects set to ${item.title}`);
                    }}
                    icon={item.icon}
                    title={item.title}
                    description={item.desc}
                  />
                ))}
              </div>
            </div>

            <div className="flex items-center justify-between gap-3 rounded-[12px] border border-border bg-field/60 p-3.5">
              <div className="flex items-center gap-3">
                <div className="flex size-9 items-center justify-center rounded-[10px] border border-border bg-card">
                  <Shield className="size-4" />
                </div>
                <div>
                  <div className="text-[13.5px] font-medium text-foreground">Motion status</div>
                  <div className="text-[12px] text-muted-foreground">
                    {snapshot.reduced_motion
                      ? "Reduced motion enabled (Windows setting or env override)"
                      : "Spring animations active (glide & fade tokens)"}
                  </div>
                </div>
              </div>
              <Badge tone={snapshot.reduced_motion ? "warning" : "success"}>
                {snapshot.reduced_motion ? "Reduced" : "Full"}
              </Badge>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-border bg-field/60 p-3.5">
              <div>
                <div className="text-[13.5px] font-medium text-foreground">App walkthrough & setup tour</div>
                <div className="text-[12px] text-muted-foreground">
                  Replay the first-run guide covering channels, multi-drive, and QR / OTP login
                </div>
              </div>
              <Button variant="secondary" size="sm" onClick={onOpenWalkthrough}>
                Replay tour
              </Button>
            </div>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
