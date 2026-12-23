import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type EntryKind = "file" | "directory" | "symlink" | "other";

export interface DirEntry {
  name: string;
  path: string;
  kind: EntryKind;
  size: number | null;
  /** Unix timestamp in seconds. */
  modified: number | null;
  /** Unix mode bits, e.g. 0o755. */
  permissions: number | null;
}

export interface Crumb {
  name: string;
  path: string;
}

export interface LocalDirectory {
  path: string;
  crumbs: Crumb[];
  entries: DirEntry[];
}

export interface ConnectRequest {
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  /** Leave out to use the password the keychain holds for `serverId`. */
  password?: string;
  /** The private key for `keyFile`. `~/` stands for the home folder. */
  keyFile?: string;
  /** The agent for `agent`, written like `IdentityAgent`. Leave out to follow `~/.ssh/config`, else `SSH_AUTH_SOCK`. */
  agentSocket?: string;
  /** Leave out to use the passphrase the keychain holds for `serverId`, if the key is encrypted. */
  passphrase?: string;
  serverId?: string;
  /** Set after the user confirmed an unknown host key. */
  trustedFingerprint?: string;
  /** Set after the user confirmed replacing a changed host key. */
  replaceFingerprint?: string;
}

/** `agent` signs in with the keys of the running SSH agent. */
export type AuthMethod = "password" | "keyFile" | "agent";

/** A `Host` of `~/.ssh/config`, with the settings `ssh <alias>` would use. */
export interface SshConfigHost {
  alias: string;
  hostName: string | null;
  user: string | null;
  port: number | null;
  /** As written in the config, e.g. `~/.ssh/id_ed25519`. */
  identityFile: string | null;
  /** As written in the config, e.g. `~/.bitwarden-ssh-agent.sock`. */
  identityAgent: string | null;
}

/** A secret the system keychain can hold for a saved server. */
export type Secret = "password" | "passphrase";

/** A server in the server manager. Passwords are never part of it, they live in the system keychain. */
export interface SavedServer {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  /** `password` when left out, as in lists saved before key files were supported. */
  auth?: AuthMethod;
  /** Kept while another method is picked, so switching back does not lose it. */
  keyFile?: string;
  /** Like `IdentityAgent`; left out to follow `~/.ssh/config`, else `SSH_AUTH_SOCK`. */
  agentSocket?: string;
  /** Whether the keychain holds this server's password. */
  passwordSaved?: boolean;
  /** Whether the keychain holds the passphrase of this server's key file. */
  passphraseSaved?: boolean;
}

/** One tab: a session of its own on a connection. */
export interface Session {
  id: number;
  /** The connection the session runs on, which its other tabs and its transfers share. */
  connectionId: number;
  label: string;
  home: string;
}

/** A new connection as the app shows it, linked to the saved server it was opened from. */
export interface Connection {
  session: Session;
  serverId: string | null;
  title: string;
}

export interface CommandError {
  kind:
    | "unknown_host_key"
    | "host_key_changed"
    | "host_key"
    | "authentication"
    | "password_required"
    | "passphrase_required"
    | "not_found"
    | "already_exists"
    | "permission_denied"
    | "connection"
    | "other";
  message: string;
  fingerprint?: string;
  /** Where the previously trusted key is stored, for `host_key_changed`. */
  trustedAt?: string;
}

export function isCommandError(error: unknown): error is CommandError {
  return typeof error === "object" && error !== null && "kind" in error && "message" in error;
}

export function errorMessage(error: unknown): string {
  return isCommandError(error) ? error.message : String(error);
}

/** What to do with files that already exist at the destination. `keepBoth` only works for downloads. */
export type Conflict = "overwrite" | "skip" | "resume" | "keepBoth";

export type Direction = "upload" | "download";

export type TransferUpdate = { connectionId: number; id: number } & (
  | { type: "queued"; direction: Direction; name: string; local: string; remote: string; size: number | null }
  | { type: "started"; offset: number; total: number | null }
  | { type: "progress"; transferred: number; total: number | null }
  | { type: "finished"; transferred: number }
  | { type: "skipped" }
  | { type: "failed"; error: CommandError }
  | { type: "cancelled" }
  /** `transferred` is what reached the destination, `null` when it was still waiting. */
  | { type: "paused"; transferred: number | null }
  /** Waiting for its turn again. */
  | { type: "resumed" }
);

/** How far a running deletion on the server got, sent a few times a second. */
export interface DeletionProgress {
  id: number;
  /** Files, links and folders removed so far. */
  removed: number;
}

export type ActivityLevel = "info" | "success" | "warning" | "error";

/** One line of the activity log: connections, listings, transfers and errors. */
export interface ActivityEntry {
  id: number;
  /** Unix timestamp in milliseconds. */
  time: number;
  level: ActivityLevel;
  /** Like `user@example.com`. */
  connection?: string;
  message: string;
  detail?: string;
  /** Bytes moved, for finished transfers. */
  bytes?: number;
}

/** App-wide settings from `settings.json`. Changes apply at once; see ADR 0005. */
export interface Settings {
  theme: "system" | "light" | "dark";
  /** Per connection, from 1 to 10. Applies to connections opened afterwards. */
  concurrentTransfers: number;
  /** Where downloads go while the local side is hidden; `null` is the system's Downloads folder. */
  downloadFolder: string | null;
  /** Seconds between keep-alive messages, 0 for none. Applies when connecting. */
  keepAliveSeconds: number;
  /** Kilobytes (1000 bytes) per second for all downloads together, 0 for no limit. Applies at once. */
  downloadLimit: number;
  /** Like `downloadLimit`, for uploads. */
  uploadLimit: number;
}

/** A remote file open in a local app, whose saves are uploaded. */
export interface EditInfo {
  id: number;
  connectionId: number;
  remote: string;
  name: string;
  /** The copy on this computer. */
  local: string;
  state: "downloading" | "editing" | "uploading" | "conflict" | "failed";
  /** The copy holds changes that are not on the server yet. */
  unsaved: boolean;
  /** Unix seconds of the last upload. */
  uploaded: number | null;
  failure: string | null;
  /** For a conflict: what the server holds now, and the saved copy. */
  serverSize: number | null;
  serverModified: number | null;
  localSize: number | null;
  localModified: number | null;
}

/** What to do with a save when the file changed on the server meanwhile. */
export type EditResolution = "replace" | "keep" | "openServerVersion";

export const api = {
  connect: (request: ConnectRequest) => invoke<Session>("connect", { request }),
  /** Closes the connection with all of its tabs and stops its transfers. */
  disconnect: (connectionId: number) => invoke<void>("disconnect", { connectionId }),
  /** Another tab on the same connection, without signing in again. */
  openTab: (sessionId: number) => invoke<Session>("open_tab", { sessionId }),
  /** The last tab of a connection disconnects it. */
  closeTab: (sessionId: number) => invoke<void>("close_tab", { sessionId }),
  listServers: () => invoke<SavedServer[]>("list_servers"),
  saveServers: (servers: SavedServer[]) => invoke<void>("save_servers", { servers }),
  listSshConfigHosts: () => invoke<SshConfigHost[]>("list_ssh_config_hosts"),
  /** Stores the secret in the system keychain. It is never handed back to the frontend. */
  saveSecret: (serverId: string, secret: Secret, value: string) =>
    invoke<void>("save_secret", { serverId, secret, value }),
  forgetSecrets: (serverId: string) => invoke<void>("forget_secrets", { serverId }),
  listDirectory: (sessionId: number, path: string) => invoke<DirEntry[]>("list_directory", { sessionId, path }),
  /**
   * The home folder when `path` is not given. With `nearest`, a folder that no longer exists falls back to its
   * closest existing parent or the home folder.
   */
  listLocalDirectory: (path?: string, nearest = false) =>
    invoke<LocalDirectory>("list_local_directory", { path: path ?? null, nearest }),

  /** Each returns the path of the new or renamed entry. */
  createRemoteDirectory: (sessionId: number, directory: string, name: string) =>
    invoke<string>("create_remote_directory", { sessionId, directory, name }),
  createRemoteFile: (sessionId: number, directory: string, name: string) =>
    invoke<string>("create_remote_file", { sessionId, directory, name }),
  renameRemote: (sessionId: number, path: string, newName: string) =>
    invoke<string>("rename_remote", { sessionId, path, newName }),
  moveRemote: (sessionId: number, paths: string[], directory: string) =>
    invoke<void>("move_remote", { sessionId, paths, directory }),
  /**
   * Permanent, and takes everything inside folders with it. `deletionId` names it in `onDeletion` updates and for
   * `cancelDeletion`; resolves normally when cancelled.
   */
  deleteRemote: (sessionId: number, paths: string[], deletionId: number) =>
    invoke<void>("delete_remote", { sessionId, paths, deletionId }),
  cancelDeletion: (deletionId: number) => invoke<void>("cancel_deletion", { deletionId }),
  onDeletion: (handler: (progress: DeletionProgress) => void): Promise<UnlistenFn> =>
    listen<DeletionProgress>("deletion", (event) => handler(event.payload)),
  createLocalDirectory: (directory: string, name: string) =>
    invoke<string>("create_local_directory", { directory, name }),
  createLocalFile: (directory: string, name: string) => invoke<string>("create_local_file", { directory, name }),
  renameLocal: (path: string, newName: string) => invoke<string>("rename_local", { path, newName }),
  moveLocal: (paths: string[], directory: string) => invoke<void>("move_local", { paths, directory }),
  /** Moves to the Trash or Recycle Bin. */
  trashLocal: (paths: string[]) => invoke<void>("trash_local", { paths }),
  /** Deletes for good, without the Trash. */
  deleteLocal: (paths: string[]) => invoke<void>("delete_local", { paths }),

  upload: (sessionId: number, localPaths: string[], remoteDir: string, onConflict: Conflict) =>
    invoke<void>("upload", { sessionId, localPaths, remoteDir, onConflict }),
  /** Saves to the download folder of the settings when `localDir` is null. */
  /** `size` is what the listing showed; it only goes into the estimate of the remaining time. */
  download: (
    sessionId: number,
    remoteFiles: { path: string; size: number | null }[],
    localDir: string | null,
    onConflict: Conflict,
  ) => invoke<void>("download", { sessionId, remoteFiles, localDir, onConflict }),
  /** Opens a remote file in the app the system opens it with; saving it there uploads it again. */
  openRemoteFile: (sessionId: number, path: string) => invoke<void>("open_remote_file", { sessionId, path }),
  listEdits: () => invoke<EditInfo[]>("list_edits"),
  onEdits: (handler: (edits: EditInfo[]) => void): Promise<UnlistenFn> =>
    listen<EditInfo[]>("edits", (event) => handler(event.payload)),
  resolveEditConflict: (id: number, resolution: EditResolution) =>
    invoke<void>("resolve_edit_conflict", { id, resolution }),
  retryEditUpload: (id: number) => invoke<void>("retry_edit_upload", { id }),
  /** Stops uploading saves; the copy is deleted unless it holds changes the server lacks. */
  stopEditing: (id: number) => invoke<void>("stop_editing", { id }),
  /** Queues a failed or cancelled transfer again, continuing where it stopped. */
  retryTransfer: (
    connectionId: number,
    transfer: { direction: Direction; local: string; remote: string; size: number | null },
  ) => invoke<void>("retry_transfer", { connectionId, transfer }),
  /** A running transfer stops after its current chunk and keeps what it moved. */
  pauseTransfer: (connectionId: number, id: number) => invoke<void>("pause_transfer", { connectionId, id }),
  resumeTransfer: (connectionId: number, id: number) => invoke<void>("resume_transfer", { connectionId, id }),
  pauseAllTransfers: (connectionId: number) => invoke<void>("pause_all_transfers", { connectionId }),
  resumeAllTransfers: (connectionId: number) => invoke<void>("resume_all_transfers", { connectionId }),
  cancelTransfer: (connectionId: number, id: number) => invoke<void>("cancel_transfer", { connectionId, id }),
  cancelAllTransfers: (connectionId: number) => invoke<void>("cancel_all_transfers", { connectionId }),
  /** Updates arrive in batches, in order, at most every 100 ms per connection. */
  onTransfers: (handler: (updates: TransferUpdate[]) => void): Promise<UnlistenFn> =>
    listen<TransferUpdate[]>("transfers", (event) => handler(event.payload)),

  /** The entries the backend still keeps, oldest first. */
  activityLog: () => invoke<ActivityEntry[]>("activity_log"),
  clearActivityLog: () => invoke<void>("clear_activity_log"),
  onActivity: (handler: (entries: ActivityEntry[]) => void): Promise<UnlistenFn> =>
    listen<ActivityEntry[]>("activity", (event) => handler(event.payload)),
  getSettings: () => invoke<Settings>("get_settings"),
  updateSettings: (settings: Settings) => invoke<Settings>("update_settings", { settings }),
  openSettings: () => invoke<void>("open_settings"),
  /** "new-tab" or "close-tab" from the macOS menu bar. */
  onMenu: (handler: (command: string) => void): Promise<UnlistenFn> =>
    listen<string>("menu", (event) => handler(event.payload)),
  onSettingsChanged: (handler: (settings: Settings) => void): Promise<UnlistenFn> =>
    listen<Settings>("settings-changed", (event) => handler(event.payload)),
};
