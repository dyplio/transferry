import { type KeyboardEvent, type MouseEvent, useState } from "react";
import { createPortal } from "react-dom";
import { errorMessage, type SavedServer } from "../lib/api";
import { ContextMenu } from "./ContextMenu";
import { ArrowRightIcon, PlusIcon, PowerIcon, ServerIcon, SidebarIcon } from "./Icons";
import { isMac, SIDEBAR, sidebarShortcut, TRAFFIC_LIGHT_INSET } from "./layout";

const newTabShortcut = isMac ? "⌘T" : "Ctrl+T";

/** An open connection as the sidebar lists it. */
export interface SidebarConnection {
  id: number;
  serverId: string | null;
  title: string;
  label: string;
  /** How many tabs are open on it. */
  tabs: number;
}

interface Props {
  connections: SidebarConnection[];
  activeId: number | null;
  servers: SavedServer[];
  /** The saved server being connected to, if any. */
  connectingId: string | null;
  /** `SIDEBAR.rail` shows only initials. */
  width: number;
  onActivate: (connectionId: number) => void;
  onDisconnect: (connectionId: number) => void;
  onNewTab: (connectionId: number) => void;
  /** Connects to this saved server; a popover next to its row asks for anything still missing. */
  onConnectTo: (serverId: string) => void;
  /** Opens the settings of this saved server, or of a new one without an id. */
  onEdit: (serverId?: string) => void;
  onRemove: (serverId: string) => Promise<void>;
  onCollapse: () => void;
}

export function Sidebar({
  connections,
  activeId,
  servers,
  connectingId,
  width,
  onActivate,
  onDisconnect,
  onNewTab,
  onConnectTo,
  onEdit,
  onRemove,
  onCollapse,
}: Props) {
  const [removing, setRemoving] = useState<SavedServer | null>(null);
  // A click only selects: connecting is always deliberate (double-click, Enter, the menu or the connect button).
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ serverId: string; x: number; y: number } | null>(null);
  const [connectionMenu, setConnectionMenu] = useState<{ connectionId: number; x: number; y: number } | null>(null);
  const idle = servers.filter((server) => !connections.some((connection) => connection.serverId === server.id));
  const rail = width === SIDEBAR.rail;

  const connectionHandlers = (id: number) => ({
    "aria-current": id === activeId,
    onClick: () => onActivate(id),
    onContextMenu: (event: MouseEvent) => {
      event.preventDefault();
      setConnectionMenu({ connectionId: id, x: event.clientX, y: event.clientY });
    },
  });
  const savedHandlers = (server: SavedServer) => {
    const connecting = server.id === connectingId;
    return {
      "aria-current": server.id === selectedId,
      onClick: () => setSelectedId(server.id),
      onDoubleClick: () => connecting || onConnectTo(server.id),
      onKeyDown: (event: KeyboardEvent) => {
        if (event.key !== "Enter") return;
        event.preventDefault();
        if (!connecting) onConnectTo(server.id);
      },
      onContextMenu: (event: MouseEvent) => {
        event.preventDefault();
        setSelectedId(server.id);
        setMenu({ serverId: server.id, x: event.clientX, y: event.clientY });
      },
    };
  };

  const menus = (
    <>
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          onClose={() => setMenu(null)}
          items={[
            {
              label: "Connect",
              disabled: menu.serverId === connectingId,
              onSelect: () => onConnectTo(menu.serverId),
            },
            { label: "Edit…", onSelect: () => onEdit(menu.serverId) },
            "separator",
            {
              label: "Remove…",
              danger: true,
              disabled: menu.serverId === connectingId,
              onSelect: () => setRemoving(servers.find((server) => server.id === menu.serverId) ?? null),
            },
          ]}
        />
      )}
      {connectionMenu && (
        <ContextMenu
          x={connectionMenu.x}
          y={connectionMenu.y}
          onClose={() => setConnectionMenu(null)}
          items={[
            { label: "New Tab", shortcut: newTabShortcut, onSelect: () => onNewTab(connectionMenu.connectionId) },
            "separator",
            { label: "Disconnect", danger: true, onSelect: () => onDisconnect(connectionMenu.connectionId) },
          ]}
        />
      )}
      {removing && <RemoveServerDialog server={removing} onRemove={onRemove} onClose={() => setRemoving(null)} />}
    </>
  );

  if (rail) {
    // Too narrow for the toggle next to the window buttons: the toolbar beside it shows that one.
    return (
      <aside
        data-tauri-drag-region
        aria-label="Servers"
        className="glass mt-11.5 flex shrink-0 flex-col items-center gap-2.5 rounded-2xl py-3"
        style={{ width }}
      >
        <div
          data-tauri-drag-region
          className="flex min-h-0 w-full flex-1 flex-col items-center gap-2.5 overflow-y-auto px-2.5 py-1"
        >
          <nav aria-label="Open connections" className="flex flex-col items-center gap-2.5">
            {connections.map(({ id, serverId, title, label, tabs }) => (
              <button
                key={id}
                type="button"
                aria-label={`${title}, ${tabs > 1 ? `${tabs} tabs open` : "connected"}`}
                title={`${title}\n${label}`}
                {...connectionHandlers(id)}
                className={`relative flex size-[38px] shrink-0 items-center justify-center rounded-xl text-[13px] font-semibold text-white ${
                  id === activeId ? "outline-2 outline-offset-2 outline-(--accent)" : ""
                }`}
                style={{ background: monogramColor(serverId ?? title) }}
              >
                <span aria-hidden="true">{initials(title)}</span>
                {tabs > 1 && (
                  <span
                    aria-hidden="true"
                    className="absolute -top-1 -right-1.5 flex h-4 min-w-4 items-center justify-center rounded-full border-[1.5px] border-white bg-(--accent) px-1 text-[10px] font-bold tabular-nums"
                  >
                    {tabs}
                  </span>
                )}
                <span
                  aria-hidden="true"
                  className="absolute -right-0.5 -bottom-0.5 size-2.5 rounded-full border-2 border-white bg-green-600"
                />
              </button>
            ))}
          </nav>
          {idle.length > 0 && (
            <>
              {connections.length > 0 && <span aria-hidden="true" className="h-px w-6.5 shrink-0 bg-(--line)" />}
              <ul aria-label="Saved servers" className="flex flex-col items-center gap-2.5">
                {idle.map((server) => {
                  const name = server.name || server.host;
                  const connecting = server.id === connectingId;
                  return (
                    <li key={server.id} data-server-row={server.id}>
                      <button
                        type="button"
                        aria-label={`${name}, ${connecting ? "connecting" : "not connected"}`}
                        aria-busy={connecting}
                        title={`${name}\nDouble-click to connect`}
                        {...savedHandlers(server)}
                        className={`flex size-[38px] items-center justify-center rounded-xl border border-(--line) bg-(--glass-bg) text-[13px] font-semibold text-(--muted) hover:text-(--text) ${
                          server.id === selectedId ? "outline-2 outline-offset-2 outline-(--accent)/50" : ""
                        } ${connecting ? "animate-pulse" : ""}`}
                      >
                        <span aria-hidden="true">{initials(name)}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </div>
        <button
          type="button"
          aria-label="New server…"
          title="New server…"
          onClick={() => onEdit()}
          className="pill glass size-[34px] shrink-0 justify-center p-0"
        >
          <PlusIcon size={15} />
        </button>
        {menus}
      </aside>
    );
  }

  return (
    <aside
      data-tauri-drag-region
      className="glass relative mt-11.5 flex shrink-0 flex-col rounded-2xl px-2 pt-3 pb-3"
      style={{ width }}
    >
      {/* The panel starts below a row that lines up with the toolbar next to it, so the window buttons
          (`trafficLightPosition` in tauri.conf.json) sit on that row and not on the panel's edge.
          The toggle follows them at the same spot as when the sidebar is hidden. The offsets make up
          for the panel's border; the bottom margin is the 10px gap. */}
      <div
        data-tauri-drag-region
        className="absolute -left-px right-0 bottom-full mb-[11px] flex h-9 items-center gap-2"
      >
        {isMac && <span data-tauri-drag-region className="shrink-0" style={{ width: TRAFFIC_LIGHT_INSET }} />}
        <button
          type="button"
          aria-label={`Hide sidebar (${sidebarShortcut})`}
          title={`Hide sidebar (${sidebarShortcut})`}
          onClick={onCollapse}
          className="pill w-8 shrink-0 justify-center p-0 text-(--muted) hover:bg-(--hover) hover:text-(--text)"
        >
          <SidebarIcon size={17} />
        </button>
      </div>

      <h2 className="mx-2 mb-1 text-[11px] font-semibold tracking-wider text-(--muted) uppercase">Connections</h2>
      <nav aria-label="Open connections" className="flex flex-col gap-px">
        {connections.map(({ id, title, label, tabs }) => (
          <div
            key={id}
            className={`group flex h-[30px] items-center rounded-lg ${id === activeId ? "bg-(--accent-soft)" : "hover:bg-(--hover)"}`}
          >
            <button
              type="button"
              title={label}
              {...connectionHandlers(id)}
              className="flex h-full min-w-0 flex-1 items-center gap-2 px-2 text-left"
            >
              <ServerIcon size={16} className="shrink-0 text-(--accent)" />
              <span className="min-w-0 flex-1 truncate text-[13px] font-medium">{title}</span>
              {tabs > 1 ? (
                <span
                  title={`${tabs} tabs open`}
                  className="flex h-4 min-w-[18px] shrink-0 items-center justify-center rounded-full bg-(--accent-soft) px-1 text-[10.5px] font-semibold text-(--accent) tabular-nums group-hover:hidden group-focus-within:hidden"
                >
                  <span className="sr-only">{tabs} tabs open</span>
                  <span aria-hidden="true">{tabs}</span>
                </span>
              ) : (
                <span
                  role="img"
                  aria-label="Connected"
                  className="mr-1 size-[7px] shrink-0 rounded-full bg-green-600 group-hover:hidden group-focus-within:hidden"
                />
              )}
            </button>
            <button
              type="button"
              aria-label={`Disconnect from ${title}`}
              title={tabs > 1 ? `Disconnect (closes ${tabs} tabs)` : "Disconnect"}
              onClick={() => onDisconnect(id)}
              className="mr-0.5 hidden size-6 shrink-0 items-center justify-center rounded-full text-(--muted) group-hover:flex group-focus-within:flex hover:bg-(--hover) hover:text-(--danger)"
            >
              <PowerIcon size={13} />
            </button>
          </div>
        ))}
      </nav>

      {idle.length > 0 && (
        <>
          <h2 className="mx-2 mt-3.5 mb-1 text-[11px] font-semibold tracking-wider text-(--muted) uppercase">
            Saved servers
          </h2>
          <ul className="flex min-h-0 flex-col gap-px overflow-y-auto">
            {idle.map((server) => {
              const name = server.name || server.host;
              const connecting = server.id === connectingId;
              const selected = server.id === selectedId;
              return (
                <li
                  key={server.id}
                  data-server-row={server.id}
                  className={`group flex h-[30px] shrink-0 items-center rounded-lg ${selected ? "bg-(--hover)" : "hover:bg-(--hover)"}`}
                >
                  <button
                    type="button"
                    title={server.username ? `${server.username}@${server.host}` : server.host}
                    {...savedHandlers(server)}
                    className="flex h-full min-w-0 flex-1 items-center gap-2 px-2 text-left"
                  >
                    <ServerIcon size={16} className="shrink-0 text-(--faint)" />
                    <span className="min-w-0 flex-1 truncate text-[13px]">{name}</span>
                    {connecting && (
                      <span role="status" className="shrink-0 text-[11px] text-(--muted)">
                        Connecting…
                      </span>
                    )}
                  </button>
                  {!connecting && (
                    <button
                      type="button"
                      aria-label={`Connect to ${name}`}
                      title="Connect"
                      onClick={() => onConnectTo(server.id)}
                      className={`mr-0.5 size-6 shrink-0 items-center justify-center rounded-full text-(--muted) group-hover:flex group-focus-within:flex hover:bg-(--hover) hover:text-(--accent) ${
                        selected ? "flex" : "hidden"
                      }`}
                    >
                      <ArrowRightIcon size={13} />
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}

      <div data-tauri-drag-region className="flex-1" />
      <button type="button" onClick={() => onEdit()} className="pill glass w-full shrink-0 justify-center">
        <PlusIcon size={15} />
        New server…
      </button>
      {menus}
    </aside>
  );
}

/** Up to two letters for the rail: the first of two words, or the start of a single one. */
function initials(name: string) {
  const words = name.split(/[\s._-]+/).filter(Boolean);
  if (words.length === 0) return "?";
  if (words.length === 1) {
    const [first = "", second = ""] = Array.from(words[0]);
    return first.toUpperCase() + second;
  }
  return (Array.from(words[0])[0] + Array.from(words[1])[0]).toUpperCase();
}

// Dark enough for white initials in light and dark appearance.
const MONOGRAM_COLORS = ["#0369a1", "#7c3aed", "#b45309", "#047857", "#be185d", "#4338ca"];

/** The same color for a server every time, so its initials are recognized at a glance. */
function monogramColor(key: string) {
  let hash = 0;
  for (const char of key) hash = (hash * 31 + (char.codePointAt(0) ?? 0)) | 0;
  return MONOGRAM_COLORS[Math.abs(hash) % MONOGRAM_COLORS.length];
}

function RemoveServerDialog({
  server,
  onRemove,
  onClose,
}: {
  server: SavedServer;
  onRemove: (serverId: string) => Promise<void>;
  onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const name = server.name || server.host;

  async function remove() {
    setBusy(true);
    try {
      await onRemove(server.id);
      onClose();
    } catch (caught) {
      setError(errorMessage(caught));
      setBusy(false);
    }
  }

  // In the body, like the context menu: inside the frosted sidebar it would only cover the sidebar.
  return createPortal(
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="remove-server-title"
        aria-describedby="remove-server-description"
        onKeyDown={(event) => event.key === "Escape" && onClose()}
        className="card flex w-[380px] flex-col gap-3 rounded-[20px] p-[22px]"
      >
        <h2 id="remove-server-title" className="text-[17px] font-semibold wrap-anywhere">
          Remove “{name}”?
        </h2>
        <p id="remove-server-description" className="text-[13px] leading-normal text-(--muted)">
          It disappears from your saved servers, together with any password or passphrase saved for it. Nothing changes
          on the server itself.
        </p>
        {error && (
          <p role="alert" className="rounded-[10px] bg-red-500/10 p-3 text-[13px] wrap-anywhere text-(--danger)">
            {error}
          </p>
        )}
        <div className="mt-1 flex justify-end gap-2">
          {/* Removing cannot be undone, so Enter must not do it. */}
          <button
            type="button"
            // biome-ignore lint/a11y/noAutofocus: the safe choice takes the focus in a confirmation.
            autoFocus
            onClick={onClose}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => void remove()}
            className="pill h-[30px] bg-(--danger) text-white hover:opacity-90 disabled:opacity-50"
          >
            Remove
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
