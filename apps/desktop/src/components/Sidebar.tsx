import { useState } from "react";
import { createPortal } from "react-dom";
import { errorMessage, type SavedServer } from "../lib/api";
import { ContextMenu } from "./ContextMenu";
import { ArrowRightIcon, PlusIcon, PowerIcon, ServerIcon, SidebarIcon } from "./Icons";
import { isMac, sidebarShortcut, TRAFFIC_LIGHT_INSET } from "./layout";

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

  return (
    <aside
      data-tauri-drag-region
      className="glass relative mt-11.5 flex w-[224px] shrink-0 flex-col rounded-(--radius-panel) px-2.5 pt-3.5 pb-3.5"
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
          className="pill w-8 justify-center p-0 text-(--muted) hover:bg-(--hover) hover:text-(--text)"
        >
          <SidebarIcon size={17} />
        </button>
      </div>

      <h2 className="mx-2 mb-1.5 text-[11px] font-semibold tracking-wider text-(--muted) uppercase">Connections</h2>
      <nav aria-label="Open connections" className="flex flex-col gap-0.5">
        {connections.map(({ id, title, label, tabs }) => (
          <div
            key={id}
            className={`group flex items-center rounded-(--radius-item) ${id === activeId ? "bg-(--accent-soft)" : "hover:bg-(--hover)"}`}
          >
            <button
              type="button"
              aria-current={id === activeId}
              onClick={() => onActivate(id)}
              onContextMenu={(event) => {
                event.preventDefault();
                setConnectionMenu({ connectionId: id, x: event.clientX, y: event.clientY });
              }}
              className="flex min-w-0 flex-1 items-center gap-2.5 p-2 text-left"
            >
              <ServerIcon size={18} className="shrink-0 text-(--accent)" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[13px] font-medium">{title}</span>
                <span className="block truncate text-[11px] text-(--muted)">{label}</span>
              </span>
              {tabs > 1 ? (
                <span
                  title={`${tabs} tabs open`}
                  className="flex h-[18px] min-w-5 shrink-0 items-center justify-center rounded-full bg-(--accent-soft) px-1.5 text-[11px] font-semibold text-(--accent) tabular-nums group-hover:hidden group-focus-within:hidden"
                >
                  <span className="sr-only">{tabs} tabs open</span>
                  <span aria-hidden="true">{tabs}</span>
                </span>
              ) : (
                <span
                  role="img"
                  aria-label="Connected"
                  className="size-2 shrink-0 rounded-full bg-(--online) group-hover:hidden group-focus-within:hidden"
                />
              )}
            </button>
            <button
              type="button"
              aria-label={`Disconnect from ${title}`}
              title={tabs > 1 ? `Disconnect (closes ${tabs} tabs)` : "Disconnect"}
              onClick={() => onDisconnect(id)}
              className="mr-1 hidden size-7 shrink-0 items-center justify-center rounded-(--radius-control) text-(--muted) group-hover:flex group-focus-within:flex hover:bg-(--hover) hover:text-(--danger)"
            >
              <PowerIcon size={14} />
            </button>
          </div>
        ))}
      </nav>

      {idle.length > 0 && (
        <>
          <h2 className="mx-2 mt-4 mb-1.5 text-[11px] font-semibold tracking-wider text-(--muted) uppercase">
            Saved servers
          </h2>
          <ul className="flex min-h-0 flex-col gap-0.5 overflow-y-auto">
            {idle.map((server) => {
              const name = server.name || server.host;
              const connecting = server.id === connectingId;
              const selected = server.id === selectedId;
              return (
                <li
                  key={server.id}
                  data-server-row={server.id}
                  className={`group flex items-center rounded-(--radius-item) ${selected ? "bg-(--hover)" : "hover:bg-(--hover)"}`}
                >
                  <button
                    type="button"
                    aria-current={selected}
                    onClick={() => setSelectedId(server.id)}
                    onDoubleClick={() => connecting || onConnectTo(server.id)}
                    onKeyDown={(event) => {
                      if (event.key !== "Enter") return;
                      event.preventDefault();
                      if (!connecting) onConnectTo(server.id);
                    }}
                    onContextMenu={(event) => {
                      event.preventDefault();
                      setSelectedId(server.id);
                      setMenu({ serverId: server.id, x: event.clientX, y: event.clientY });
                    }}
                    className="flex min-w-0 flex-1 items-center gap-2.5 p-2 text-left"
                  >
                    <ServerIcon size={18} className="shrink-0 text-(--faint)" />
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
                      className={`mr-1 size-7 shrink-0 items-center justify-center rounded-(--radius-control) text-(--muted) group-hover:flex group-focus-within:flex hover:bg-(--hover) hover:text-(--accent) ${
                        selected ? "flex" : "hidden"
                      }`}
                    >
                      <ArrowRightIcon size={14} />
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}

      <div data-tauri-drag-region className="flex-1" />
      <button type="button" onClick={() => onEdit()} className="pill control w-full justify-center">
        <PlusIcon size={15} />
        New server…
      </button>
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
    </aside>
  );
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
        className="card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
      >
        <h2 id="remove-server-title" className="text-[17px] font-semibold wrap-anywhere">
          Remove “{name}”?
        </h2>
        <p id="remove-server-description" className="text-[13px] leading-normal text-(--muted)">
          It disappears from your saved servers, together with any password or passphrase saved for it. Nothing changes
          on the server itself.
        </p>
        {error && (
          <p
            role="alert"
            className="rounded-(--radius-item) bg-(--danger-soft) p-3 text-[13px] wrap-anywhere text-(--danger)"
          >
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
            className="pill h-[30px] bg-(--danger) text-(--on-danger) hover:opacity-90 disabled:opacity-50"
          >
            Remove
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
