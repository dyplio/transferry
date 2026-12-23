import { homeDir, join } from "@tauri-apps/api/path";
import { open as pickFile } from "@tauri-apps/plugin-dialog";
import { type FormEvent, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  type AuthMethod,
  api,
  type CommandError,
  type Connection,
  type ConnectRequest,
  isCommandError,
  type SavedServer,
  type Session,
  type SshConfigHost,
} from "../lib/api";
import { ChangedHostKeyPrompt, UnknownHostPrompt } from "./HostKeyPrompts";
import { PlusIcon, ServerIcon } from "./Icons";
import { isMac, isWindows } from "./layout";

export const NEW_SERVER = "new";
/** Selects a host of `~/.ssh/config`, which opens as a new server filled in from it. */
const SSH_HOST = "ssh:";

/** What the system calls the place passwords are kept. */
const keychain = isMac ? "Keychain" : isWindows ? "Credential Manager" : "keyring";

/** The hosts of `~/.ssh/config` that are not saved yet under their alias. */
function useSshHosts(servers: SavedServer[]) {
  const [sshHosts, setSshHosts] = useState<SshConfigHost[]>([]);
  useEffect(() => {
    // A config that cannot be read only means there is nothing to offer.
    api.listSshConfigHosts().then(setSshHosts, () => setSshHosts([]));
  }, []);
  return sshHosts.filter((host) => !servers.some((saved) => saved.name === host.alias));
}

interface Props {
  servers: SavedServer[];
  storageError: string | null;
  /** A saved server's id, `NEW_SERVER`, or an ssh config host. */
  selected: string;
  onSelect: (selected: string) => void;
  /** Set by a double-click on a saved server. */
  connectRequest: { serverId: string } | null;
  onConnectTo: (serverId: string) => void;
  onConnectRequestHandled: () => void;
  onSave: (server: SavedServer) => Promise<void>;
  onRemove: (id: string) => Promise<void>;
  onConnected: (connection: Connection) => void;
}

/** The start screen while nothing is connected: saved servers on the left, the selected one on the right. */
export function ServerManager({
  servers,
  storageError,
  selected,
  onSelect,
  connectRequest,
  onConnectTo,
  onConnectRequestHandled,
  onSave,
  onRemove,
  onConnected,
}: Props) {
  const server = servers.find((candidate) => candidate.id === selected) ?? null;
  const offered = useSshHosts(servers);
  const sshHost = selected.startsWith(SSH_HOST)
    ? offered.find((host) => SSH_HOST + host.alias === selected)
    : undefined;

  return (
    <div className="flex h-full min-w-0 flex-1 items-center justify-center px-4 pt-10 pb-4">
      {/* The title bar is hidden on macOS; this strip keeps the window draggable. */}
      <div data-tauri-drag-region className="fixed inset-x-0 top-0 h-10" />

      <div className="card flex h-full max-h-[560px] w-full max-w-[860px] overflow-hidden rounded-(--radius-window)">
        <aside aria-label="Saved servers" className="flex w-[250px] shrink-0 flex-col border-r border-(--line) p-3">
          <div className="mb-2 flex items-center gap-2 px-1.5">
            <div className="min-w-0 flex-1">
              <h1 className="text-[15px] font-semibold">Servers</h1>
              <p className="text-[11px] text-(--muted)">Transferry</p>
            </div>
            <button
              type="button"
              aria-label="New server"
              title="New server"
              onClick={() => onSelect(NEW_SERVER)}
              className="pill w-8 justify-center p-0 text-(--accent) hover:bg-(--hover)"
            >
              <PlusIcon />
            </button>
          </div>

          <ul className="-mx-0.5 flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-0.5">
            {servers.map((candidate) => (
              <li key={candidate.id}>
                <button
                  type="button"
                  aria-current={candidate.id === selected}
                  onClick={() => onSelect(candidate.id)}
                  onDoubleClick={() => onConnectTo(candidate.id)}
                  className={`flex w-full items-center gap-2.5 rounded-(--radius-item) p-2 text-left ${
                    candidate.id === selected ? "bg-(--accent-soft)" : "hover:bg-(--hover)"
                  }`}
                >
                  <ServerIcon size={18} className="shrink-0 text-(--accent)" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[13px] font-medium">{candidate.name || candidate.host}</span>
                    <span className="block truncate text-[11px] text-(--muted)">{address(candidate)}</span>
                  </span>
                </button>
              </li>
            ))}
            {selected === NEW_SERVER && (
              <li className="flex items-center gap-2.5 rounded-(--radius-item) bg-(--accent-soft) p-2 text-[13px] font-medium">
                <PlusIcon size={18} className="shrink-0 text-(--accent)" />
                New server
              </li>
            )}
            {servers.length === 0 && selected !== NEW_SERVER && (
              <li className="px-2 py-1 text-xs text-(--muted)">No saved servers yet.</li>
            )}
            {offered.length > 0 && (
              <li className="mt-3 mb-0.5 px-2 text-[11px] font-medium text-(--muted)">From ~/.ssh/config</li>
            )}
            {offered.map((host) => (
              <li key={host.alias}>
                <button
                  type="button"
                  aria-current={SSH_HOST + host.alias === selected}
                  onClick={() => onSelect(SSH_HOST + host.alias)}
                  className={`flex w-full items-center gap-2.5 rounded-(--radius-item) p-2 text-left ${
                    SSH_HOST + host.alias === selected ? "bg-(--accent-soft)" : "hover:bg-(--hover)"
                  }`}
                >
                  <ServerIcon size={18} className="shrink-0 text-(--muted)" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[13px] font-medium">{host.alias}</span>
                    <span className="block truncate text-[11px] text-(--muted)">{sshHostAddress(host)}</span>
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </aside>

        <ServerForm
          // A fresh form for every selection, so edits never carry over to another server.
          key={selected}
          variant="page"
          server={server}
          template={sshHost && fromSshConfig(sshHost)}
          storageError={storageError}
          connectRequest={connectRequest?.serverId === server?.id ? connectRequest : null}
          onConnectRequestHandled={onConnectRequestHandled}
          onSave={onSave}
          onSaved={(id) => onSelect(id)}
          onRemove={async (id) => {
            await onRemove(id);
            onSelect(NEW_SERVER);
          }}
          onConnected={onConnected}
        />
      </div>
    </div>
  );
}

/**
 * A saved server's settings, or a new server, on top of the open connections. Leaving it with Cancel or Escape
 * changes nothing.
 */
export function ServerSheet({
  servers,
  serverId,
  storageError,
  onSave,
  onRemove,
  onConnected,
  onClose,
}: {
  servers: SavedServer[];
  /** A saved server's id, or `NEW_SERVER`. */
  serverId: string;
  storageError: string | null;
  onSave: (server: SavedServer) => Promise<void>;
  onRemove: (id: string) => Promise<void>;
  onConnected: (connection: Connection) => void;
  onClose: () => void;
}) {
  const server = servers.find((candidate) => candidate.id === serverId) ?? null;
  const offered = useSshHosts(servers);
  const [sshAlias, setSshAlias] = useState("");
  const sshHost = offered.find((host) => host.alias === sshAlias);

  return (
    <div className="fixed inset-0 z-20 flex items-start justify-center overflow-y-auto bg-black/20 px-6 py-12">
      <ServerForm
        // Picking a host of ~/.ssh/config starts over with its values.
        key={sshAlias}
        variant="sheet"
        server={server}
        template={sshHost && fromSshConfig(sshHost)}
        storageError={storageError}
        prefill={
          server === null &&
          offered.length > 0 && (
            <label className="flex items-center gap-2 text-xs text-(--muted)">
              Fill in from ~/.ssh/config
              <select
                value={sshAlias}
                onChange={(event) => setSshAlias(event.target.value)}
                className="h-[26px] min-w-0 flex-1 rounded-lg border border-(--line) bg-(--input-bg) px-1.5 text-[13px] text-(--text)"
              >
                <option value="">None</option>
                {offered.map((host) => (
                  <option key={host.alias} value={host.alias}>
                    {host.alias} ({sshHostAddress(host)})
                  </option>
                ))}
              </select>
            </label>
          )
        }
        onSave={onSave}
        onSaved={onClose}
        onRemove={async (id) => {
          await onRemove(id);
          onClose();
        }}
        onConnected={onConnected}
        onClose={onClose}
      />
    </div>
  );
}

/** Asks for what connecting to a saved server still needs, next to its row in the sidebar. */
export function ConnectPopover({
  server,
  anchor,
  hidden,
  connectRequest,
  storageError,
  onNeedsInput,
  onSave,
  onConnected,
  onEdit,
  onClose,
}: {
  server: SavedServer;
  /** The row the popover points at; without one it shows at the top of the window. */
  anchor: DOMRect | null;
  /** Kept out of sight while connecting needs nothing typed. */
  hidden: boolean;
  connectRequest: { serverId: string };
  storageError: string | null;
  onNeedsInput: () => void;
  onSave: (server: SavedServer) => Promise<void>;
  onConnected: (connection: Connection) => void;
  onEdit: () => void;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(anchor ? anchor.top - 24 : 56);

  // Kept inside the window, with the arrow still on the row.
  useLayoutEffect(() => {
    const height = ref.current?.offsetHeight ?? 0;
    if (anchor && height) setTop(Math.max(8, Math.min(anchor.top - 24, window.innerHeight - height - 8)));
  }, [anchor]);

  // It is mounted while hidden, so autofocus has had no effect yet.
  useEffect(() => {
    if (!hidden) ref.current?.querySelector<HTMLInputElement>("input[type=password]")?.focus();
  }, [hidden]);

  useEffect(() => {
    if (hidden) return;
    const close = (event: PointerEvent) => {
      if (event.target instanceof Node && !ref.current?.contains(event.target)) onClose();
    };
    window.addEventListener("pointerdown", close, true);
    return () => window.removeEventListener("pointerdown", close, true);
  }, [hidden, onClose]);

  return (
    <div
      ref={ref}
      hidden={hidden}
      className="fixed z-30 w-[340px] [&[hidden]]:hidden"
      style={anchor ? { left: anchor.right + 12, top } : { left: "calc(50% - 170px)", top }}
    >
      {anchor && (
        <span
          aria-hidden="true"
          className="absolute -left-[6px] size-3.5 rotate-45 rounded-[3px] bg-(--sheet-bg)"
          style={{ top: anchor.top + anchor.height / 2 - top - 7 }}
        />
      )}
      <ServerForm
        variant="popover"
        server={server}
        storageError={storageError}
        connectRequest={connectRequest}
        onConnectRequestHandled={() => {}}
        onNeedsInput={onNeedsInput}
        onSave={onSave}
        onConnected={onConnected}
        onEdit={onEdit}
        onClose={onClose}
      />
    </div>
  );
}

const address = (server: { username: string; host: string; port: number }) =>
  `${server.username}@${server.host}${server.port === 22 ? "" : `:${server.port}`}`;

const sshHostAddress = (host: SshConfigHost) =>
  address({ username: host.user ?? "", host: host.hostName ?? host.alias, port: host.port ?? 22 }).replace(/^@/, "");

interface Fields {
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  keyFile: string;
  agentSocket: string;
}

/** A new server filled in the way `ssh <alias>` would connect. */
function fromSshConfig(host: SshConfigHost): Fields {
  return {
    name: host.alias,
    host: host.hostName ?? host.alias,
    port: host.port ?? 22,
    username: host.user ?? "",
    // Without an IdentityFile, ssh offers the agent's keys, so that is the closest match.
    auth: host.identityFile ? "keyFile" : "agent",
    keyFile: host.identityFile ?? "",
    agentSocket: host.identityAgent ?? "",
  };
}

/**
 * The settings of one server and the way to connect to it. `page` fills the start screen, `sheet` floats over the
 * open connections with every field, and `popover` only asks for the password or passphrase a connection still needs.
 */
function ServerForm({
  variant,
  server,
  template,
  prefill,
  storageError,
  connectRequest = null,
  onConnectRequestHandled = () => {},
  onNeedsInput = () => {},
  onSave,
  onSaved = () => {},
  onRemove = async () => {},
  onConnected,
  onEdit,
  onClose,
}: {
  variant: "page" | "sheet" | "popover";
  server: SavedServer | null;
  /** Prefills a new server. */
  template?: Fields;
  /** Shown above the fields of a new server. */
  prefill?: ReactNode;
  storageError: string | null;
  connectRequest?: { serverId: string } | null;
  onConnectRequestHandled?: () => void;
  onNeedsInput?: () => void;
  onSave: (server: SavedServer) => Promise<void>;
  /** After Save, with the saved server's id. */
  onSaved?: (id: string) => void;
  onRemove?: (id: string) => Promise<void>;
  onConnected: (connection: Connection) => void;
  /** Popover only: leaves it for the sheet with every setting. */
  onEdit?: () => void;
  /** Sheet and popover: leaves without connecting or saving. */
  onClose?: () => void;
}) {
  const initial: Fields = server
    ? {
        name: server.name,
        host: server.host,
        port: server.port,
        username: server.username,
        auth: server.auth ?? "password",
        keyFile: server.keyFile ?? "",
        agentSocket: server.agentSocket ?? "",
      }
    : (template ?? { name: "", host: "", port: 22, username: "", auth: "password", keyFile: "", agentSocket: "" });
  const [fields, setFields] = useState<Fields>(initial);
  // The password or the key's passphrase, whichever the picked method needs.
  const [secret, setSecret] = useState("");
  const [addToSaved, setAddToSaved] = useState(true);
  const usesKey = fields.auth === "keyFile";
  const usesAgent = fields.auth === "agent";
  const secretKind = usesKey ? "passphrase" : "password";
  const isSaved = (auth: AuthMethod) =>
    (auth === "keyFile" ? server?.passphraseSaved : auth === "password" ? server?.passwordSaved : false) ?? false;
  const secretSaved = isSaved(fields.auth);
  // Opt-in: a secret only goes to the keychain when the user asks for it.
  const [saveSecret, setSaveSecret] = useState(isSaved(initial.auth));
  const [error, setError] = useState<CommandError | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmingRemove, setConfirmingRemove] = useState(false);
  const secretInput = useRef<HTMLInputElement>(null);

  const isNew = server === null;
  const usesSavedSecret = secretSaved && saveSecret && secret === "";
  const secretChange = saveSecret && secret !== "" ? "store" : !saveSecret && secretSaved ? "forget" : null;
  const fieldsChanged =
    server !== null && (Object.keys(initial) as (keyof Fields)[]).some((key) => fields[key] !== initial[key]);
  const dirty = fieldsChanged || (server !== null && secretChange !== null);
  const complete =
    fields.host.trim() !== "" &&
    fields.username.trim() !== "" &&
    fields.port > 0 &&
    (!usesKey || fields.keyFile.trim() !== "");
  const title = fields.name.trim() || fields.host.trim();
  const toSaved = (id: string): SavedServer => ({
    id,
    name: fields.name.trim(),
    host: fields.host.trim(),
    port: fields.port,
    username: fields.username.trim(),
    auth: fields.auth,
    keyFile: fields.keyFile.trim() || undefined,
    agentSocket: fields.agentSocket.trim() || undefined,
    passwordSaved: server?.passwordSaved,
    passphraseSaved: server?.passphraseSaved,
  });

  // A missing or wrong passphrase is answered by typing it, so put the cursor there.
  useEffect(() => {
    if (error?.kind === "passphrase_required" || error?.kind === "password_required") secretInput.current?.focus();
  }, [error]);

  /** Brings the keychain in line with the checkbox, and returns the server with the flags that now hold. */
  async function applySecretChange(saved: SavedServer): Promise<SavedServer> {
    if (secretChange === "store") {
      await api.saveSecret(saved.id, secretKind, secret);
      return { ...saved, [usesKey ? "passphraseSaved" : "passwordSaved"]: true };
    }
    if (secretChange === "forget") {
      // Removes every secret of the server, so neither flag holds any longer.
      await api.forgetSecrets(saved.id);
      return { ...saved, passwordSaved: false, passphraseSaved: false };
    }
    return saved;
  }

  async function chooseKeyFile() {
    const ssh = await join(await homeDir(), ".ssh").catch(() => undefined);
    const path = await pickFile({ title: "Choose a private key", defaultPath: ssh });
    if (typeof path === "string") set("keyFile", path);
  }

  /** Resolves to whether the task went through; the form shows why it did not. */
  async function run(task: () => Promise<void>): Promise<boolean> {
    setBusy(true);
    setError(null);
    try {
      await task();
      return true;
    } catch (caught) {
      setError(isCommandError(caught) ? caught : { kind: "other", message: String(caught) });
      return false;
    } finally {
      setBusy(false);
    }
  }

  const connect = (confirmed: Pick<ConnectRequest, "trustedFingerprint" | "replaceFingerprint"> = {}) =>
    run(async () => {
      const saved = toSaved(server?.id ?? crypto.randomUUID());
      let session: Session;
      try {
        session = await api.connect({
          host: saved.host,
          port: saved.port,
          username: saved.username,
          serverId: saved.id,
          auth: fields.auth,
          ...(usesKey && { keyFile: saved.keyFile, passphrase: secret === "" ? undefined : secret }),
          ...(usesAgent && { agentSocket: saved.agentSocket }),
          ...(fields.auth === "password" && { password: usesSavedSecret ? undefined : secret }),
          ...confirmed,
        });
      } catch (caught) {
        const rejected = usesKey ? "passphrase_required" : "authentication";
        if (usesSavedSecret && isCommandError(caught) && caught.kind === rejected) {
          throw {
            ...caught,
            message: `The ${secretKind} saved in your ${keychain} was not accepted. Enter the current one.`,
          };
        }
        throw caught;
      }
      // Saved only once the details are known to work, so typos do not end up in the list.
      if (isNew ? addToSaved : dirty) {
        let next = saved;
        try {
          next = await applySecretChange(saved);
        } catch {
          // The connection works either way; the activity log says why the keychain refused.
        }
        await onSave(next);
      }
      onConnected({ session, serverId: isNew && !addToSaved ? null : saved.id, title: title || saved.host });
    });

  const save = () =>
    run(async () => {
      const saved = await applySecretChange(toSaved(server?.id ?? crypto.randomUUID()));
      await onSave(saved);
      onSaved(saved.id);
    });

  // The agent needs nothing typed. A key file may need no passphrase, and when it does, the error puts the cursor in
  // its field. Without a saved password there is nothing to connect with yet; the password field has the focus instead.
  const canConnectRightAway = usesAgent || usesKey || usesSavedSecret;
  const handledRequest = useRef<{ serverId: string } | null>(null);
  useEffect(() => {
    // The ref keeps React's development double-run of effects from connecting twice.
    if (!connectRequest || connectRequest === handledRequest.current) return;
    handledRequest.current = connectRequest;
    onConnectRequestHandled();
    if (canConnectRightAway && complete && !busy) {
      void connect().then((connected) => connected || onNeedsInput());
    } else {
      onNeedsInput();
    }
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    void connect();
  }

  const set = <K extends keyof Fields>(key: K, value: Fields[K]) =>
    setFields((current) => ({ ...current, [key]: value }));
  function setAuth(auth: AuthMethod) {
    set("auth", auth);
    setSecret("");
    setSaveSecret(isSaved(auth));
    setError(null);
  }
  const host = fields.port === 22 ? fields.host : `${fields.host}:${fields.port}`;
  const asksAboutHostKey = error?.kind === "unknown_host_key" || error?.kind === "host_key_changed";
  const shownError = (asksAboutHostKey ? null : error?.message) ?? storageError;

  const secretField = !usesAgent && (
    <Input
      ref={secretInput}
      label={usesKey ? "Passphrase" : "Password"}
      type="password"
      autoComplete={usesKey ? "off" : "current-password"}
      autoFocus={variant === "popover" || (!isNew && !usesKey && !secretSaved)}
      placeholder={secretSaved && saveSecret ? `Saved in ${keychain}` : usesKey ? "Only if the key has one" : undefined}
      hint={
        secretSaved && saveSecret && variant !== "popover"
          ? `Leave empty to use the saved ${secretKind}, or type a new one to replace it.`
          : undefined
      }
      value={secret}
      onChange={(event) => setSecret(event.target.value)}
    />
  );
  const saveSecretBox = !usesAgent && (!isNew || addToSaved) && (
    <label className="flex items-center gap-2 text-[13px]">
      <input type="checkbox" checked={saveSecret} onChange={(event) => setSaveSecret(event.target.checked)} />
      Save {secretKind} in {keychain}
    </label>
  );
  const errorBox = shownError && (
    <p
      role="alert"
      className="rounded-(--radius-item) bg-(--danger-soft) p-3 text-[13px] wrap-anywhere text-(--danger)"
    >
      {shownError}
    </p>
  );
  const connectButton = (
    <button
      type="submit"
      disabled={busy || !complete}
      className="pill h-[30px] bg-(--accent) px-3.5 text-(--on-accent) hover:bg-(--accent-hover) disabled:opacity-50"
    >
      {busy ? "Connecting…" : "Connect"}
    </button>
  );
  const hostKeyPrompts = (
    <>
      {error?.kind === "unknown_host_key" && (
        <UnknownHostPrompt
          host={host}
          fingerprint={error.fingerprint}
          onTrust={() => void connect({ trustedFingerprint: error.fingerprint })}
          onCancel={() => setError(null)}
        />
      )}
      {error?.kind === "host_key_changed" && (
        <ChangedHostKeyPrompt
          host={host}
          error={error}
          onReplace={() => void connect({ replaceFingerprint: error.fingerprint })}
          onCancel={() => setError(null)}
        />
      )}
    </>
  );
  // A host key prompt answers Escape itself, so the sheet or popover underneath stays open.
  const closeOnEscape = (event: React.KeyboardEvent) => {
    if (event.key === "Escape" && !asksAboutHostKey) onClose?.();
  };
  // The same head in the sheet and the popover, so both read as the same server.
  const head = (heading: string, line: string) => (
    <div className="flex items-center gap-3">
      <span className="flex size-9 shrink-0 items-center justify-center rounded-(--radius-item) bg-(--accent-soft)">
        <ServerIcon size={20} className="text-(--accent)" />
      </span>
      <div className="min-w-0">
        <h2 id="server-title" className="truncate text-[17px] font-semibold">
          {heading}
        </h2>
        <p className="truncate text-xs text-(--muted)">{line}</p>
      </div>
    </div>
  );

  if (variant === "popover") {
    const missing =
      error?.kind === "password_required" || error?.kind === "passphrase_required" || !canConnectRightAway;
    return (
      <form
        onSubmit={submit}
        onKeyDown={closeOnEscape}
        aria-labelledby="server-title"
        className="card relative flex flex-col gap-3 rounded-(--radius-popover) p-[18px]"
        style={{ background: "var(--sheet-bg)" }}
      >
        {head(title || "Unnamed server", missing ? `${capitalize(secretKind)} needed` : address(fields))}
        {secretField}
        {saveSecretBox}
        {errorBox}
        <div className="mt-1 flex items-center gap-2">
          <button type="button" onClick={onEdit} className="pill h-[30px] px-1 text-(--accent) hover:underline">
            Edit server…
          </button>
          <span className="flex-1" />
          {connectButton}
        </div>
        {hostKeyPrompts}
      </form>
    );
  }

  const settings = (
    <>
      <Input
        label="Name"
        placeholder={fields.host || "Optional"}
        value={fields.name}
        onChange={(event) => set("name", event.target.value)}
      />
      <div className="flex gap-2">
        <Input
          label="Host"
          className="flex-1"
          required
          autoFocus={isNew}
          placeholder="example.com"
          value={fields.host}
          onChange={(event) => set("host", event.target.value)}
        />
        <Input
          label="Port"
          className="w-[80px]"
          type="number"
          min={1}
          max={65535}
          required
          value={String(fields.port)}
          onChange={(event) => set("port", Number(event.target.value))}
        />
      </div>
      <Input
        label="Username"
        required
        autoComplete="username"
        value={fields.username}
        onChange={(event) => set("username", event.target.value)}
      />
      <fieldset className="flex flex-col gap-1">
        <legend className="mb-1 text-xs text-(--muted)">Sign in with</legend>
        <div className="flex w-fit rounded-lg bg-(--hover) p-0.5 text-[13px]">
          {(
            [
              ["password", "Password"],
              ["keyFile", "Key file"],
              ["agent", "SSH agent"],
            ] as const
          ).map(([method, label]) => (
            <label
              key={method}
              className={`cursor-default rounded-md px-3 py-0.5 has-focus-visible:ring-2 has-focus-visible:ring-(--accent)/30 ${
                fields.auth === method ? "bg-(--segment-bg) shadow-sm" : ""
              }`}
            >
              <input
                type="radio"
                name="auth"
                value={method}
                checked={fields.auth === method}
                onChange={() => setAuth(method)}
                className="sr-only"
              />
              {label}
            </label>
          ))}
        </div>
      </fieldset>
      {usesKey && (
        <div className="flex items-end gap-2">
          <Input
            label="Key file"
            className="flex-1"
            required
            spellCheck={false}
            placeholder="~/.ssh/id_ed25519"
            value={fields.keyFile}
            onChange={(event) => set("keyFile", event.target.value)}
          />
          <button
            type="button"
            onClick={() => void chooseKeyFile()}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            Choose…
          </button>
        </div>
      )}
      {usesAgent && (
        <Input
          label="Agent socket"
          spellCheck={false}
          placeholder="From ~/.ssh/config, else SSH_AUTH_SOCK"
          hint="Only needed for an agent in a password manager, e.g. ~/.bitwarden-ssh-agent.sock for Bitwarden."
          value={fields.agentSocket}
          onChange={(event) => set("agentSocket", event.target.value)}
        />
      )}
      {secretField}
      {isNew && (
        <label className="flex items-center gap-2 text-[13px]">
          <input type="checkbox" checked={addToSaved} onChange={(event) => setAddToSaved(event.target.checked)} />
          Add to saved servers
        </label>
      )}
      {saveSecretBox}
    </>
  );

  const footer = (
    <div className="flex items-center gap-2">
      {server &&
        (confirmingRemove ? (
          <>
            <button
              type="button"
              onClick={() => void run(() => onRemove(server.id))}
              className="pill h-[30px] border border-(--danger-line) text-(--danger) hover:bg-(--danger-soft)"
            >
              Remove “{title}”
            </button>
            <button
              type="button"
              onClick={() => setConfirmingRemove(false)}
              className="pill h-[30px] hover:bg-(--hover)"
            >
              Keep
            </button>
          </>
        ) : (
          <button
            type="button"
            onClick={() => setConfirmingRemove(true)}
            className="pill h-[30px] text-(--danger) hover:bg-(--danger-soft)"
          >
            Remove
          </button>
        ))}
      <span className="flex-1" />
      {onClose && (
        <button type="button" onClick={onClose} className="pill h-[30px] hover:bg-(--hover)">
          Cancel
        </button>
      )}
      {(isNew || dirty) && (
        <button
          type="button"
          disabled={busy || !complete}
          onClick={() => void save()}
          className="pill h-[30px] bg-(--hover) hover:bg-(--line) disabled:opacity-50"
        >
          Save
        </button>
      )}
      {connectButton}
    </div>
  );

  if (variant === "sheet") {
    return (
      <form
        role="dialog"
        aria-modal="true"
        onSubmit={submit}
        onKeyDown={closeOnEscape}
        aria-labelledby="server-title"
        className="card flex w-full max-w-[500px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
        style={{ background: "var(--sheet-bg)" }}
      >
        {head(
          isNew ? "New server" : title || "Unnamed server",
          isNew ? "Connect to an SFTP server." : `${address(fields)} · SFTP`,
        )}
        {prefill}
        {settings}
        {errorBox}
        <div className="mt-1">{footer}</div>
        {hostKeyPrompts}
      </form>
    );
  }

  return (
    <form onSubmit={submit} aria-labelledby="server-title" className="flex min-w-0 flex-1 flex-col">
      {/* Only the fields scroll, so Connect stays in reach on a small window. */}
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-6 pb-3">
        <div className="mb-1">
          <h2 id="server-title" className="truncate text-[17px] font-semibold">
            {isNew ? "New server" : title || "Unnamed server"}
          </h2>
          <p className="text-[13px] text-(--muted)">
            {template
              ? "From ~/.ssh/config. Save it to keep it."
              : isNew
                ? "Connect to an SFTP server."
                : "SFTP server."}
          </p>
        </div>
        {settings}
      </div>
      {errorBox && <div className="mx-6 mt-3">{errorBox}</div>}
      <div className="px-6 pt-3 pb-6">{footer}</div>
      {hostKeyPrompts}
    </form>
  );
}

const capitalize = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);

function Input({
  label,
  hint,
  className,
  ...props
}: { label: string; hint?: string; ref?: React.Ref<HTMLInputElement> } & React.InputHTMLAttributes<HTMLInputElement>) {
  return (
    <label className={`flex flex-col gap-1 text-xs text-(--muted) ${className ?? ""}`}>
      {label}
      <input
        {...props}
        className="h-[30px] rounded-lg border border-(--line) bg-(--input-bg) px-2.5 text-[13px] text-(--text) outline-none focus:border-(--accent) focus:ring-2 focus:ring-(--accent)/30"
      />
      {hint && <span className="text-[11px] text-(--faint)">{hint}</span>}
    </label>
  );
}
