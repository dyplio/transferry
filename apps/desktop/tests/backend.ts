import type { Page } from "@playwright/test";
import type {
  ActivityEntry,
  Conflict,
  ConnectRequest,
  Direction,
  LocalDirectory,
  SavedServer,
  Secret,
  Session,
  Settings,
  SshConfigHost,
  TransferUpdate,
} from "../src/lib/api";
import { remoteCrumbs } from "../src/lib/format";
import { CommandFailure, FileTree, fail, nameOf } from "./fileTree";

const HOME = "/Users/ada";
const REMOTE_HOME = "/home/ada";

/** The numbers `@tauri-apps/api/path` sends for the folders the app asks for. */
const SYSTEM_FOLDERS: Record<number, string> = {
  6: `${HOME}/Documents`,
  7: `${HOME}/Downloads`,
  18: `${HOME}/Desktop`,
  21: HOME,
};

export const SAVED_SERVER: SavedServer = {
  id: "web",
  name: "Web server",
  host: "web.example.com",
  port: 22,
  username: "ada",
  auth: "password",
  passwordSaved: true,
};

interface Transfer {
  connectionId: number;
  id: number;
  direction: Direction;
  local: string;
  remote: string;
  size: number;
}

/**
 * Stands in for the Rust side of the app: answers the commands `src/lib/api.ts` sends and emits its events. It runs in
 * the test, so a test can set it up, look into it and decide when a transfer moves on.
 */
export class FakeBackend {
  servers: SavedServer[] = [SAVED_SERVER];
  sshHosts: SshConfigHost[] = [];
  /** By server id and kind of secret, like `web/password`. */
  keychain = new Map([["web/password", "correct horse"]]);
  /** What the server accepts. */
  password = "correct horse";
  fingerprint = "SHA256:server-key";
  /** Fingerprints by host, like `~/.ssh/known_hosts`. */
  knownHosts = new Map([["web.example.com", "SHA256:server-key"]]);
  settings: Settings = {
    theme: "system",
    concurrentTransfers: 3,
    downloadFolder: null,
    keepAliveSeconds: 30,
    downloadLimit: 0,
    uploadLimit: 0,
  };
  activity: ActivityEntry[] = [];
  remote = new FileTree({
    [`${REMOTE_HOME}/backups/`]: null,
    [`${REMOTE_HOME}/backups/monday.tar.gz`]: 52_000_000,
    [`${REMOTE_HOME}/website/css/style.css`]: 4_200,
    [`${REMOTE_HOME}/website/index.html`]: 1_800,
    [`${REMOTE_HOME}/notes.txt`]: 640,
    [`${REMOTE_HOME}/photo 2.jpg`]: 2_400_000,
    [`${REMOTE_HOME}/photo 10.jpg`]: 3_100_000,
  });
  local = new FileTree({
    [`${HOME}/Desktop/`]: null,
    [`${HOME}/Documents/`]: null,
    [`${HOME}/Downloads/`]: null,
    [`${HOME}/invoice.pdf`]: 88_000,
    [`${HOME}/notes.txt`]: 700,
  });
  /** What the system's file dialog returns next; `null` is Cancel. */
  pickedFiles: string | string[] | null = null;
  /** Commands that fail instead of running. */
  failures = new Map<string, CommandFailure>();
  /** Every command the app sent, in order. */
  readonly calls: { command: string; args: unknown }[] = [];
  /** Commands nothing here answers, which means the app and this class have drifted apart. */
  readonly unknown: string[] = [];

  private readonly sessions = new Map<number, Session>();
  private readonly transfers = new Map<number, Transfer>();
  private nextId = 1;

  private constructor(private readonly page: Page) {}

  /** Has to run before the page loads the app. */
  static async install(page: Page, windowLabel: "main" | "settings") {
    const backend = new FakeBackend(page);
    await page.exposeFunction("answerCommand", (command: string, args: unknown) => backend.answer(command, args));
    await page.addInitScript(connectPage, windowLabel);
    return backend;
  }

  /** The arguments of every call of `command` so far. */
  callsOf(command: string) {
    return this.calls.filter((call) => call.command === command).map((call) => call.args);
  }

  get openSessions() {
    return [...this.sessions.values()];
  }

  async emit(event: string, payload: unknown) {
    await this.page.evaluate(([event, payload]) => window.emitTauriEvent(event as string, payload), [event, payload]);
  }

  /** Sends `update` for the transfer of the file called `name`. */
  async updateTransfer(name: string, update: UpdateOf<TransferUpdate>) {
    const { connectionId, id } = this.transfer(name);
    await this.emit("transfers", [{ connectionId, id, ...update }]);
  }

  /** Puts the file where it was going and reports the transfer as finished. */
  async finishTransfer(name: string) {
    const { direction, local, remote, size } = this.transfer(name);
    if (direction === "upload") this.remote.add(remote, "file", size);
    else this.local.add(local, "file", size);
    await this.updateTransfer(name, { type: "finished", transferred: size });
  }

  private transfer(name: string) {
    const transfer = [...this.transfers.values()].filter((candidate) => nameOf(candidate.remote) === name).at(-1);
    if (!transfer) throw new Error(`No transfer of ${name}`);
    return transfer;
  }

  private async answer(command: string, args: unknown) {
    this.calls.push({ command, args });
    try {
      const failure = this.failures.get(command);
      if (failure) throw failure;
      const handler = (this.commands as Record<string, ((args: never) => unknown) | undefined>)[command];
      if (!handler) {
        this.unknown.push(command);
        throw new Error(`The fake backend does not know ${command}`);
      }
      return { value: (await handler(args as never)) ?? null };
    } catch (caught) {
      return { error: caught instanceof CommandFailure ? caught.error : String(caught) };
    }
  }

  private session(id: number) {
    const session = this.sessions.get(id);
    if (!session) throw fail("other", "This connection is closed.");
    return session;
  }

  private openSession(connectionId: number, label: string) {
    const session: Session = { id: this.nextId++, connectionId, label, home: REMOTE_HOME };
    this.sessions.set(session.id, session);
    return session;
  }

  private connect(request: ConnectRequest) {
    const { host, username, auth, serverId, trustedFingerprint, replaceFingerprint } = request;
    const known = this.knownHosts.get(host);
    if (known !== this.fingerprint) {
      const confirmed = known === undefined ? trustedFingerprint : replaceFingerprint;
      if (confirmed !== this.fingerprint) {
        throw new CommandFailure({
          kind: known === undefined ? "unknown_host_key" : "host_key_changed",
          message: "The host key is not trusted.",
          fingerprint: this.fingerprint,
          trustedAt: known && "~/.ssh/known_hosts, line 1",
        });
      }
      this.knownHosts.set(host, this.fingerprint);
    }
    if (auth === "password") {
      const password = request.password ?? this.keychain.get(`${serverId}/password`);
      if (password === undefined) throw fail("password_required", "Enter the password to connect.");
      if (password !== this.password) throw fail("authentication", "The server rejected the username or password.");
    }
    return this.openSession(this.nextId++, `${username}@${host}`);
  }

  private async queue(transfer: Omit<Transfer, "id">, onConflict: Conflict) {
    const { connectionId, direction, local, remote, size } = transfer;
    const id = this.nextId++;
    this.transfers.set(id, { ...transfer, id });
    const exists = direction === "upload" ? this.remote.has(remote) : this.local.has(local);
    const next =
      exists && onConflict === "skip"
        ? { type: "skipped" as const }
        : { type: "started" as const, offset: 0, total: size };
    const updates: TransferUpdate[] = [
      { connectionId, id, type: "queued", direction, name: nameOf(remote), local, remote, size },
      { connectionId, id, ...next },
    ];
    await this.emit("transfers", updates);
  }

  private async updateAll(connectionId: number, update: UpdateOf<TransferUpdate>) {
    const updates = [...this.transfers.values()]
      .filter((transfer) => transfer.connectionId === connectionId)
      .map(({ id }) => ({ connectionId, id, ...update }));
    await this.emit("transfers", updates);
  }

  private readonly commands = {
    connect: ({ request }: { request: ConnectRequest }) => this.connect(request),
    disconnect: ({ connectionId }: { connectionId: number }) => {
      for (const session of this.openSessions) {
        if (session.connectionId === connectionId) this.sessions.delete(session.id);
      }
    },
    open_tab: ({ sessionId }: { sessionId: number }) => {
      const { connectionId, label } = this.session(sessionId);
      return this.openSession(connectionId, label);
    },
    close_tab: ({ sessionId }: { sessionId: number }) => {
      this.sessions.delete(sessionId);
    },

    list_servers: () => this.servers,
    save_servers: ({ servers }: { servers: SavedServer[] }) => {
      this.servers = servers;
    },
    list_ssh_config_hosts: () => this.sshHosts,
    save_secret: ({ serverId, secret, value }: { serverId: string; secret: Secret; value: string }) => {
      this.keychain.set(`${serverId}/${secret}`, value);
    },
    forget_secrets: ({ serverId }: { serverId: string }) => {
      this.keychain.delete(`${serverId}/password`);
      this.keychain.delete(`${serverId}/passphrase`);
    },

    list_directory: ({ sessionId, path }: { sessionId: number; path: string }) => {
      this.session(sessionId);
      return this.remote.list(path);
    },
    create_remote_directory: ({ directory, name }: { directory: string; name: string }) =>
      this.remote.create(directory, name, "directory"),
    create_remote_file: ({ directory, name }: { directory: string; name: string }) =>
      this.remote.create(directory, name, "file"),
    rename_remote: ({ path, newName }: { path: string; newName: string }) => this.remote.rename(path, newName),
    move_remote: ({ paths, directory }: { paths: string[]; directory: string }) => this.remote.move(paths, directory),
    delete_remote: async ({ paths, deletionId }: { paths: string[]; deletionId: number }) => {
      const removed = paths.reduce((total, path) => total + this.remote.remove(path), 0);
      await this.emit("deletion", { id: deletionId, removed });
    },
    open_remote_file: () => {},

    list_local_directory: ({ path }: { path: string | null }): LocalDirectory => {
      const shown = path ?? HOME;
      return { path: shown, crumbs: remoteCrumbs(shown), entries: this.local.list(shown) };
    },
    create_local_directory: ({ directory, name }: { directory: string; name: string }) =>
      this.local.create(directory, name, "directory"),
    rename_local: ({ path, newName }: { path: string; newName: string }) => this.local.rename(path, newName),
    trash_local: ({ paths }: { paths: string[] }) => {
      for (const path of paths) this.local.remove(path);
    },
    delete_local: ({ paths }: { paths: string[] }) => {
      for (const path of paths) this.local.remove(path);
    },

    upload: async (args: { sessionId: number; localPaths: string[]; remoteDir: string; onConflict: Conflict }) => {
      const { connectionId } = this.session(args.sessionId);
      for (const local of args.localPaths) {
        const remote = `${args.remoteDir}/${nameOf(local)}`;
        const size = this.local.get(local).size ?? 0;
        await this.queue({ connectionId, direction: "upload", local, remote, size }, args.onConflict);
      }
    },
    download: async (args: {
      sessionId: number;
      remoteFiles: { path: string; size: number | null }[];
      localDir: string | null;
      onConflict: Conflict;
    }) => {
      const { connectionId } = this.session(args.sessionId);
      for (const { path: remote, size } of args.remoteFiles) {
        const local = `${args.localDir ?? `${HOME}/Downloads`}/${nameOf(remote)}`;
        await this.queue({ connectionId, direction: "download", local, remote, size: size ?? 0 }, args.onConflict);
      }
    },
    retry_transfer: (args: { connectionId: number; transfer: Omit<Transfer, "id" | "connectionId"> }) =>
      this.queue({ connectionId: args.connectionId, ...args.transfer }, "resume"),
    pause_transfer: ({ connectionId, id }: { connectionId: number; id: number }) =>
      this.emit("transfers", [{ connectionId, id, type: "paused", transferred: null }]),
    resume_transfer: ({ connectionId, id }: { connectionId: number; id: number }) =>
      this.emit("transfers", [{ connectionId, id, type: "resumed" }]),
    cancel_transfer: ({ connectionId, id }: { connectionId: number; id: number }) =>
      this.emit("transfers", [{ connectionId, id, type: "cancelled" }]),
    pause_all_transfers: ({ connectionId }: { connectionId: number }) =>
      this.updateAll(connectionId, { type: "paused", transferred: null }),
    resume_all_transfers: ({ connectionId }: { connectionId: number }) =>
      this.updateAll(connectionId, { type: "resumed" }),
    cancel_all_transfers: ({ connectionId }: { connectionId: number }) =>
      this.updateAll(connectionId, { type: "cancelled" }),

    activity_log: () => this.activity,
    clear_activity_log: () => {
      this.activity = [];
    },
    get_settings: () => this.settings,
    update_settings: async ({ settings }: { settings: Settings }) => {
      this.settings = settings;
      await this.emit("settings-changed", settings);
      return settings;
    },
    open_settings: () => {},

    "plugin:path|resolve_directory": ({ directory }: { directory: number }) => SYSTEM_FOLDERS[directory],
    "plugin:path|join": ({ paths }: { paths: string[] }) => paths.join("/"),
    "plugin:dialog|open": () => this.pickedFiles,
    "plugin:opener|reveal_item_in_dir": () => {},
    "plugin:window|set_title": () => {},
    "plugin:window|set_size": () => {},
  };
}

/** An update without the ids, which `Omit` alone would flatten into the fields all kinds of updates share. */
type UpdateOf<T> = T extends unknown ? Omit<T, "connectionId" | "id"> : never;

type Answer = { value: unknown } | { error: unknown };

declare global {
  interface Window {
    answerCommand: (command: string, args: unknown) => Promise<Answer>;
    emitTauriEvent: (event: string, payload: unknown) => void;
  }
}

/** Runs in the page before the app and provides what `@tauri-apps/api` expects from the webview. */
function connectPage(label: string) {
  const callbacks = new Map<number, (data: unknown) => void>();
  const listeners = new Map<number, string>();
  let nextCallback = 1;

  window.emitTauriEvent = (event, payload) => {
    for (const [id, name] of listeners) if (name === event) callbacks.get(id)?.({ event, id, payload });
  };

  async function invoke(command: string, args: { event?: string; handler?: number } = {}) {
    // Listeners are functions of the page, so they cannot leave it.
    if (command === "plugin:event|listen") {
      listeners.set(args.handler ?? 0, args.event ?? "");
      return args.handler;
    }
    if (command === "plugin:event|unlisten") return null;
    const answer = await window.answerCommand(command, args);
    if ("error" in answer) throw answer.error;
    return answer.value;
  }

  Object.assign(window, {
    __TAURI_INTERNALS__: {
      invoke,
      transformCallback: (callback: (data: unknown) => void) => {
        callbacks.set(nextCallback, callback);
        return nextCallback++;
      },
      metadata: { currentWindow: { label }, currentWebview: { windowLabel: label, label } },
    },
    __TAURI_EVENT_PLUGIN_INTERNALS__: {
      unregisterListener: (_event: string, id: number) => listeners.delete(id),
    },
  });
}
