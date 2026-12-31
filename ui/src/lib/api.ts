import { invoke, isTauri } from "@tauri-apps/api/core";
import type {
  AppConfig,
  ChatRef,
  CleanupReport,
  Dialog,
  DiscoveredDrive,
  DrivePatch,
  DriveProfile,
  FileNode,
  LoginState,
  MountTools,
  NewDrive,
  SettingsPatch,
  Snapshot,
  UpdateInfo,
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
  addFiles: (driveId: string, folder: string, paths: string[]) =>
    call<number>("add_files", { driveId, folder, paths }),
  restoreChannel: (driveId: string, folder: string) => call<void>("restore_channel", { driveId, folder }),
  pickAndAdd: (driveId: string, folder: string, folders: boolean) =>
    call<number>("pick_and_add", { driveId, folder, folders }),
  openInExplorer: (driveId: string, path?: string) => call<void>("open_in_explorer", { driveId, path }),

  listDialogs: (driveId: string) => call<Dialog[]>("list_dialogs", { driveId }),
  importChat: (driveId: string, chat: ChatRef, title: string) =>
    call<number>("import_chat", { driveId, chat, title }),
  setChatSync: (driveId: string, key: string, enabled: boolean) =>
    call<boolean>("set_chat_sync", { driveId, key, enabled }),
  cancelUpload: (driveId: string, id: string) => call<boolean>("cancel_upload", { driveId, id }),
  retryUploads: (driveId?: string, id?: string) => call<boolean>("retry_uploads", { driveId, id }),
  resolveConflict: (driveId: string, id: string, choice: "keep-both" | "keep-newer" | "keep-older") =>
    call<boolean>("resolve_conflict", { driveId, id, choice }),
  openUrl: (url: string) => call<void>("open_url", { url }),
};
