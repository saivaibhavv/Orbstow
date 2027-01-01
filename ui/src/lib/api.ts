import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Visit,
  Added,
  AppConfig,
  ChatRef,
  CleanupReport,
  Dialog,
  DiscoveredDrive,
  DrivePatch,
  DriveProfile,
  FileNode,
  LinkSettings,
  LoginState,
  MountTools,
  NewDrive,
  Pairing,
  PcFolderSize,
  PcPlace,
  SameName,
  SettingsPatch,
  SetupFile,
  Shareable,
  SharedLink,
  ShareTarget,
  Snapshot,
  UpdateInfo,
  NameState,
  WebSignIn,
} from "./types";

export const inApp = isTauri();

type Code = "not-found" | "exists" | "refused" | "invalid" | "auth" | "offline" | "wait" | "failed";

export class ApiError extends Error {
  constructor(
    readonly code: Code,
    message: string,
  ) {
    super(message);
  }
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (e) {
    const { code, message } = (typeof e === "object" && e ? e : { message: String(e) }) as { code?: Code; message?: string };
    throw new ApiError(code ?? "failed", message ?? "Something went wrong");
  }
}

export const messageOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

export const api = {
  snapshot: () => call<Snapshot>("get_snapshot"),
  windowReady: () => call<void>("window_ready"),
  updateSettings: (patch: SettingsPatch) => call<AppConfig>("update_settings", { patch }),
  installTools: () => call<MountTools>("install_mount_tools"),
  cleanupCache: () => call<CleanupReport>("cleanup_cache"),

  updateState: () => call<UpdateInfo | null>("update_state"),
  checkUpdate: () => call<UpdateInfo | null>("check_update"),
  installUpdate: () => call<void>("install_update"),

  panelSize: (height: number) => call<void>("panel_size", { height }),
  hidePanel: () => call<void>("hide_panel"),
  openWindow: (page?: string) => call<void>("open_window", { page }),

  setCredentials: (apiId: number, apiHash: string) => call<void>("set_credentials", { apiId, apiHash }),
  /** The saved file, or null when the user changed their mind. */
  exportSetup: (passphrase: string) => call<string | null>("export_setup", { passphrase }),
  pickSetup: () => call<SetupFile | null>("pick_setup"),
  offerPairing: () => call<Pairing>("offer_pairing"),
  cancelPairing: () => call<void>("cancel_pairing"),
  joinPairing: (name: string, code: string) => call<void>("join_pairing", { name, code }),
  /** The user's own bot sends a code to their chat. */
  requestLoginCode: (name: string) => call<void>("request_login_code", { name }),
  stopJoining: () => call<void>("stop_joining"),
  importSetup: (content: string, passphrase: string) => call<void>("import_setup", { content, passphrase }),

  startQrLogin: () => call<LoginState>("start_qr_login"),
  sendCode: (phone: string) => call<LoginState>("send_login_code", { phone }),
  verifyCode: (code: string) => call<LoginState>("verify_login_code", { code }),
  verifyPassword: (password: string) => call<LoginState>("verify_password", { password }),
  cancelLogin: () => call<void>("cancel_login"),
  signOut: (accountId: string) => call<void>("sign_out", { accountId }),
  removeAccount: (accountId: string, force: boolean) => call<void>("remove_account", { accountId, force }),

  createDrive: (drive: NewDrive) => call<DriveProfile>("create_drive", { drive }),
  updateDrive: (driveId: string, patch: DrivePatch) => call<DriveProfile>("update_drive", { driveId, patch }),
  unlockDrive: (driveId: string, passphrase: string) => call<void>("unlock_drive", { driveId, passphrase }),
  removeDrive: (driveId: string, force: boolean) => call<void>("remove_drive", { driveId, force }),
  selectDrive: (driveId: string) => call<void>("select_drive", { driveId }),
  /** The letter, or null when unmount was called before the drive was connected. */
  mount: (driveId: string) => call<string | null>("mount_drive", { driveId }),
  unmount: (driveId: string) => call<void>("unmount_drive", { driveId }),
  discoverDrives: () => call<DiscoveredDrive[]>("discover_drives"),
  restoreDrive: (tag: string, drive: NewDrive) => call<DriveProfile>("restore_drive", { tag, drive }),
  syncNow: (driveId?: string) => call<void>("sync_now", { driveId }),

  listFolder: (driveId: string, path: string) => call<FileNode[]>("list_folder", { driveId, path }),
  listTrash: (driveId: string) => call<FileNode[]>("list_trash", { driveId }),
  listCategory: (driveId: string, category: string) => call<FileNode[]>("list_category", { driveId, category }),
  search: (driveId: string, query: string) => call<FileNode[]>("search_files", { driveId, query }),
  createFolder: (driveId: string, path: string) => call<FileNode>("create_folder", { driveId, path }),
  rename: (driveId: string, from: string, to: string) => call<void>("rename_path", { driveId, from, to }),
  remove: (driveId: string, path: string) => call<void>("delete_path", { driveId, path }),
  restore: (driveId: string, path: string) => call<string>("restore_path", { driveId, path }),
  emptyTrash: (driveId: string) => call<number>("empty_trash", { driveId }),
  takenNames: (driveId: string, folder: string, paths: string[]) => call<string[]>("taken_names", { driveId, folder, paths }),
  addFiles: (driveId: string, folder: string, paths: string[], sameName: SameName) =>
    call<Added>("add_files", { driveId, folder, paths, sameName }),
  cancelAdding: () => call<void>("cancel_adding"),
  pickPaths: (folders: boolean) => call<string[]>("pick_paths", { folders }),
  listVersions: (driveId: string, path: string) => call<FileNode[]>("list_versions", { driveId, path }),
  restoreChannel: (driveId: string, folder: string) => call<void>("restore_channel", { driveId, folder }),
  openInExplorer: (driveId: string, path?: string) => call<void>("open_in_explorer", { driveId, path }),

  listDialogs: (driveId: string) => call<Dialog[]>("list_dialogs", { driveId }),
  importChat: (driveId: string, chat: ChatRef, title: string) =>
    call<number>("import_chat", { driveId, chat, title }),
  setChatSync: (driveId: string, key: string, enabled: boolean) =>
    call<boolean>("set_chat_sync", { driveId, key, enabled }),
  cancelUpload: (driveId: string, id: string) => call<boolean>("cancel_upload", { driveId, id }),
  pauseUploads: (paused: boolean) => call<void>("pause_uploads", { paused }),
  retryUploads: (driveId?: string, id?: string) => call<boolean>("retry_uploads", { driveId, id }),
  resolveConflict: (driveId: string, id: string, choice: "keep-both" | "keep-newer" | "keep-older") =>
    call<boolean>("resolve_conflict", { driveId, id, choice }),

  /** Folders of Windows that people usually back up. */
  pcPlaces: () => call<PcPlace[]>("pc_places"),
  measurePcFolder: (source: string) => call<PcFolderSize>("measure_pc_folder", { source }),
  addPcFolder: (source: string, driveId: string, deleteToo: boolean) => call<void>("add_pc_folder", { source, driveId, deleteToo }),
  changePcFolder: (id: string, deleteToo: boolean, paused: boolean) => call<void>("change_pc_folder", { id, deleteToo, paused }),
  checkPcFolder: (id: string) => call<void>("check_pc_folder", { id }),
  removePcFolder: (id: string) => call<void>("remove_pc_folder", { id }),
  openPcFolder: (id: string) => call<void>("open_pc_folder", { id }),

  /** What was chosen in Explorer. */
  shareTarget: () => call<ShareTarget | null>("share_target"),
  shareable: (driveId: string, path: string) => call<Shareable>("shareable", { driveId, path }),
  share: (driveId: string, path: string, settings: LinkSettings) => call<SharedLink>("share", { driveId, path, settings }),
  sharedLinks: () => call<SharedLink[]>("shared_links"),
  changeLink: (token: string, settings: LinkSettings) => call<SharedLink>("change_link", { token, settings }),
  linkVisits: (token: string) => call<Visit[]>("link_visits", { token }),
  removeLink: (token: string) => call<void>("remove_link", { token }),
  /** Whether right-clicks show the full menu at once; null if Windows has only that one. */
  fullMenu: () => call<boolean | null>("full_menu"),
  setFullMenu: (on: boolean) => call<void>("set_full_menu", { on }),
  restartExplorer: () => call<void>("restart_explorer"),
  /** `replace` agrees to leave the Cloudflare account that has the links now. */
  setupSharing: (token: string, replace = false) => call<void>("setup_sharing", { token, replace }),
  connectSharing: (url: string, key: string) => call<void>("connect_sharing", { url, key }),
  disconnectSharing: () => call<void>("disconnect_sharing"),
  suggestedName: () => call<string | null>("suggested_name"),
  checkName: (name: string) => call<NameState>("check_name", { name }),
  /** Resolves to whether the new address works already. */
  takeName: (name: string) => call<boolean>("take_name", { name }),
  giveUpName: () => call<void>("give_up_name"),
  setWebPassword: (password: string) => call<void>("set_web_password", { password }),
  turnWebOff: () => call<void>("turn_web_off"),
  webSignIns: () => call<WebSignIn[]>("web_sign_ins"),
  endWebSessions: () => call<void>("end_web_sessions"),

  /** Where a path in Windows lies: on a drive, or somewhere else on this PC. */
  locate: (path: string) => call<ShareTarget>("locate", { path }),
  /** A picture (SVG) that phones read as this text. */
  qrCode: (text: string) => call<string>("qr_code", { text }),
  openUrl: (url: string) => call<void>("open_url", { url }),
};
