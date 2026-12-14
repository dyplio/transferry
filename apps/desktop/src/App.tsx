import { useEffect, useRef, useState } from "react";
import { BottomPanel } from "./components/BottomPanel";
import { isShortcut } from "./components/layout";
import { ConnectPopover, NEW_SERVER, ServerManager, ServerSheet } from "./components/ServerManager";
import { Sidebar } from "./components/Sidebar";
import { Workspace } from "./components/Workspace";
import { useActivity } from "./hooks/useActivity";
import { usePersistentState } from "./hooks/usePersistentState";
import { useServers } from "./hooks/useServers";
import { useTransfers } from "./hooks/useTransfers";
import { api, type Connection } from "./lib/api";
import { forgetServerFolders } from "./lib/lastFolders";

/** A saved server the sidebar connects to. The popover stays hidden until it needs something typed. */
interface PendingConnect {
  serverId: string;
  request: { serverId: string };
  shown: boolean;
  anchor: DOMRect | null;
}

export function App() {
  const servers = useServers();
  const [connections, setConnections] = useState<Connection[]>([]);
  const [activeId, setActiveId] = useState<number | null>(null);
  const [managerSelection, setManagerSelection] = useState<string | null>(null);
  // A new object for every request, so asking again for the same server connects again.
  const [managerRequest, setManagerRequest] = useState<{ serverId: string } | null>(null);
  const [pending, setPending] = useState<PendingConnect | null>(null);
  /** The server whose settings float over the connections: a saved server's id or `NEW_SERVER`. */
  const [sheet, setSheet] = useState<string | null>(null);
  const [sidebarOpen, setSidebarOpen] = usePersistentState("layout.sidebarOpen", true);
  const transfers = useTransfers();
  const mainRef = useRef<HTMLElement>(null);
  const activity = useActivity();
  const [showActivity, setShowActivity] = useState(false);
  // Problems that arrived while the log was hidden get a badge on its button.
  const lastActivityId = activity.entries.at(-1)?.id ?? -1;
  const [seenActivityId, setSeenActivityId] = useState(lastActivityId);
  const seenUpTo = showActivity ? lastActivityId : seenActivityId;
  const unseenProblem = activity.entries.some((entry) => entry.id > seenUpTo && entry.level === "error");
  const toggleActivity = () => {
    setSeenActivityId(lastActivityId);
    setShowActivity((shown) => !shown);
  };

  const active = connections.find((connection) => connection.session.id === activeId);
  // The full server manager is the start screen; once something is connected, the sheet takes its place.
  const managerShown = !active;
  // Until the user picks something, the first saved server is ready to connect.
  const selected = managerSelection ?? servers.servers[0]?.id ?? NEW_SERVER;
  const pendingServer = pending && servers.servers.find((server) => server.id === pending.serverId);

  useEffect(() => {
    // The macOS app menu has the same shortcut; elsewhere this is the only way in.
    const openSettings = (event: KeyboardEvent) => {
      if (isShortcut(event, ",")) {
        event.preventDefault();
        void api.openSettings();
      }
    };
    window.addEventListener("keydown", openSettings);
    return () => window.removeEventListener("keydown", openSettings);
  }, []);

  useEffect(() => {
    if (managerShown) return;
    const toggle = (event: KeyboardEvent) => {
      if (isShortcut(event, "b")) {
        event.preventDefault();
        setSidebarOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", toggle);
    return () => window.removeEventListener("keydown", toggle);
  }, [managerShown, setSidebarOpen]);

  function connected(connection: Connection) {
    setPending(null);
    setSheet(null);
    setConnections((current) => [...current, connection]);
    setActiveId(connection.session.id);
  }

  function connectFromSidebar(serverId: string) {
    setSheet(null);
    setPending({ serverId, request: { serverId }, shown: false, anchor: null });
  }

  function showPopover() {
    setPending((current) => {
      if (!current) return null;
      const row = document.querySelector(`[data-server-row="${CSS.escape(current.serverId)}"]`);
      return { ...current, shown: true, anchor: row?.getBoundingClientRect() ?? null };
    });
  }

  function edit(serverId = NEW_SERVER) {
    // The popover and the sheet never show together.
    setPending(null);
    setSheet(serverId);
  }

  async function remove(id: string) {
    await servers.remove(id);
    forgetServerFolders(id);
  }

  async function disconnect(sessionId: number) {
    const remaining = connections.filter((connection) => connection.session.id !== sessionId);
    setConnections(remaining);
    if (sessionId === activeId) {
      // Show the next open connection, or the server manager when this was the last one.
      setActiveId(remaining[0]?.session.id ?? null);
    }
    // Transfers on this connection are cancelled by the backend.
    transfers.forget(sessionId);
    await api.disconnect(sessionId).catch(() => {});
  }

  return (
    <div className="flex h-full gap-2.5 p-2.5">
      {!managerShown && sidebarOpen && (
        <Sidebar
          connections={connections}
          activeId={activeId}
          servers={servers.servers}
          onActivate={setActiveId}
          onDisconnect={(sessionId) => void disconnect(sessionId)}
          connectingId={pending?.shown === false ? pending.serverId : null}
          onConnectTo={connectFromSidebar}
          onEdit={edit}
          onRemove={remove}
          onCollapse={() => setSidebarOpen(false)}
        />
      )}

      {/* Workspaces stay mounted while hidden, so switching back keeps folders and selection. Transfers and the
          activity log are the window's, below whichever workspace is shown. */}
      <main ref={mainRef} hidden={managerShown} className="flex min-w-0 flex-1 flex-col gap-2.5 [&[hidden]]:hidden">
        {connections.map((connection) => (
          <Workspace
            key={connection.session.id}
            session={connection.session}
            serverId={connection.serverId}
            title={connection.title}
            active={!managerShown && connection.session.id === activeId}
            sidebarOpen={sidebarOpen}
            onShowSidebar={() => setSidebarOpen(true)}
            activity={{ shown: showActivity, unseenProblem, onToggle: toggleActivity }}
          />
        ))}
        <BottomPanel
          containerRef={mainRef}
          transfers={transfers}
          serverName={(sessionId) =>
            connections.find((connection) => connection.session.id === sessionId)?.title ?? "Disconnected"
          }
          activity={showActivity ? activity.entries : null}
          onClearActivity={activity.clear}
          onCloseActivity={toggleActivity}
        />
      </main>

      {managerShown && (
        <ServerManager
          servers={servers.servers}
          storageError={servers.error}
          selected={selected}
          onSelect={setManagerSelection}
          connectRequest={managerRequest}
          onConnectTo={(serverId) => {
            setManagerSelection(serverId);
            setManagerRequest({ serverId });
          }}
          onConnectRequestHandled={() => setManagerRequest(null)}
          onSave={servers.save}
          onRemove={remove}
          onConnected={connected}
        />
      )}

      {pending && pendingServer && (
        <ConnectPopover
          key={pending.serverId}
          server={pendingServer}
          anchor={pending.anchor}
          hidden={!pending.shown}
          connectRequest={pending.request}
          storageError={servers.error}
          onNeedsInput={showPopover}
          onSave={servers.save}
          onConnected={connected}
          onEdit={() => edit(pending.serverId)}
          onClose={() => setPending(null)}
        />
      )}

      {sheet && !managerShown && (
        <ServerSheet
          key={sheet}
          servers={servers.servers}
          serverId={sheet}
          storageError={servers.error}
          onSave={servers.save}
          onRemove={remove}
          onConnected={connected}
          onClose={() => setSheet(null)}
        />
      )}
    </div>
  );
}
