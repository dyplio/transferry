import { useEffect, useRef, useState } from "react";
import { BottomPanel } from "./components/BottomPanel";
import { DisconnectDialog } from "./components/DisconnectDialog";
import { EditConflictDialog } from "./components/EditConflictDialog";
import { isMac, isShortcut } from "./components/layout";
import { ConnectPopover, NEW_SERVER, ServerManager, ServerSheet } from "./components/ServerManager";
import { Sidebar } from "./components/Sidebar";
import { TabBar, type TabInfo } from "./components/TabBar";
import { Workspace } from "./components/Workspace";
import { useActivity } from "./hooks/useActivity";
import { useEdits } from "./hooks/useEdits";
import { usePersistentState } from "./hooks/usePersistentState";
import { useServers } from "./hooks/useServers";
import { useTransfers } from "./hooks/useTransfers";
import { api, type Connection, errorMessage, type Session } from "./lib/api";
import { remoteCrumbs } from "./lib/format";
import { type Folders, forgetServerFolders } from "./lib/lastFolders";

/** A connection to a server with its tabs, each a session of its own on it. */
interface OpenConnection {
  id: number;
  serverId: string | null;
  title: string;
  label: string;
  tabs: Tab[];
  /** The session id of the tab shown. */
  activeTab: number;
}

interface Tab {
  session: Session;
  /** The folders it was opened in, when it came from another tab. */
  start?: Folders;
}

/** A saved server the sidebar connects to. The popover stays hidden until it needs something typed. */
interface PendingConnect {
  serverId: string;
  request: { serverId: string };
  shown: boolean;
  anchor: DOMRect | null;
}

export function App() {
  const servers = useServers();
  const [connections, setConnections] = useState<OpenConnection[]>([]);
  /** The connection shown. */
  const [activeId, setActiveId] = useState<number | null>(null);
  /** The folders each tab shows, by session id: they name the tabs, and new tabs start there. */
  const [folders, setFolders] = useState<Record<number, Folders>>({});
  const [tabError, setTabError] = useState<string | null>(null);
  /** A connection waiting for the user to confirm disconnecting, which would stop transfers or edits. */
  const [closing, setClosing] = useState<{ connection: OpenConnection; lastTab: boolean } | null>(null);
  const [managerSelection, setManagerSelection] = useState<string | null>(null);
  // A new object for every request, so asking again for the same server connects again.
  const [managerRequest, setManagerRequest] = useState<{ serverId: string } | null>(null);
  const [pending, setPending] = useState<PendingConnect | null>(null);
  /** The server whose settings float over the connections: a saved server's id or `NEW_SERVER`. */
  const [sheet, setSheet] = useState<string | null>(null);
  const [sidebarOpen, setSidebarOpen] = usePersistentState("layout.sidebarOpen", true);
  const transfers = useTransfers();
  const edits = useEdits();
  const editsOf = (connectionId: number) => edits.filter((edit) => edit.connectionId === connectionId);
  const conflict = edits.find((edit) => edit.state === "conflict");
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

  const active = connections.find((connection) => connection.id === activeId);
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

  // ⌘T and ⌘W come from the menu bar on macOS, where the page never sees them; elsewhere from the keyboard.
  const tabCommands = useRef({ newTab: () => {}, closeTab: () => {}, cycle: (_step: number) => {} });
  tabCommands.current = {
    newTab: () => active && void openTab(active.id),
    closeTab: () => active && closeTab(active.id, active.activeTab),
    cycle: cycleTab,
  };
  useEffect(() => {
    const unlisten = api.onMenu((command) => {
      if (command === "new-tab") tabCommands.current.newTab();
      if (command === "close-tab") tabCommands.current.closeTab();
    });
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isMac && isShortcut(event, "t")) tabCommands.current.newTab();
      else if (!isMac && isShortcut(event, "w")) tabCommands.current.closeTab();
      // Ctrl+Tab everywhere; ⇧⌘] and ⇧⌘[ as in Safari and Finder.
      else if (event.ctrlKey && !event.metaKey && !event.altKey && event.key === "Tab") {
        tabCommands.current.cycle(event.shiftKey ? -1 : 1);
      } else if (
        isMac &&
        event.metaKey &&
        event.shiftKey &&
        (event.code === "BracketRight" || event.code === "BracketLeft")
      ) {
        tabCommands.current.cycle(event.code === "BracketRight" ? 1 : -1);
      } else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      void unlisten.then((stop) => stop());
    };
  }, []);

  function connected({ session, serverId, title }: Connection) {
    setPending(null);
    setSheet(null);
    const connection = {
      id: session.connectionId,
      serverId,
      title,
      label: session.label,
      tabs: [{ session }],
      activeTab: session.id,
    };
    setConnections((current) => [...current, connection]);
    setActiveId(connection.id);
  }

  /** Opens a tab on `connectionId` next to its active tab, in `start` or else the active tab's folders. */
  async function openTab(connectionId: number, start?: Folders) {
    const connection = connections.find((candidate) => candidate.id === connectionId);
    if (!connection) return;
    setTabError(null);
    try {
      const session = await api.openTab(connection.activeTab);
      const tab = { session, start: start ?? folders[connection.activeTab] };
      setConnections((current) =>
        current.map((candidate) => {
          if (candidate.id !== connectionId) return candidate;
          const after = candidate.tabs.findIndex((other) => other.session.id === candidate.activeTab) + 1;
          const tabs = [...candidate.tabs.slice(0, after), tab, ...candidate.tabs.slice(after)];
          return { ...candidate, tabs, activeTab: session.id };
        }),
      );
      setActiveId(connectionId);
    } catch (caught) {
      setTabError(`Could not open a new tab: ${errorMessage(caught)}`);
    }
  }

  function selectTab(connectionId: number, sessionId: number) {
    setConnections((current) =>
      current.map((connection) =>
        connection.id === connectionId ? { ...connection, activeTab: sessionId } : connection,
      ),
    );
  }

  /** Shows the next tab of the active connection, or the previous one with `step` -1, wrapping around. */
  function cycleTab(step: number) {
    if (!active || active.tabs.length < 2) return;
    const index = active.tabs.findIndex((tab) => tab.session.id === active.activeTab);
    const next = active.tabs[(index + step + active.tabs.length) % active.tabs.length];
    selectTab(active.id, next.session.id);
  }

  /** The last tab of a connection disconnects it; while it still transfers, only after asking. */
  function closeTab(connectionId: number, sessionId: number) {
    const connection = connections.find((candidate) => candidate.id === connectionId);
    if (!connection) return;
    if (connection.tabs.length === 1) {
      if (transfers.unfinished(connectionId) > 0 || editsOf(connectionId).length > 0) {
        setClosing({ connection, lastTab: true });
      } else void disconnect(connectionId);
      return;
    }
    const index = connection.tabs.findIndex((tab) => tab.session.id === sessionId);
    const tabs = connection.tabs.filter((tab) => tab.session.id !== sessionId);
    // Like Safari: the tab to the right takes over, or the one to the left at the end.
    const activeTab =
      connection.activeTab === sessionId ? tabs[Math.min(index, tabs.length - 1)].session.id : connection.activeTab;
    setConnections((current) =>
      current.map((candidate) => (candidate.id === connectionId ? { ...candidate, tabs, activeTab } : candidate)),
    );
    setFolders(({ [sessionId]: _, ...rest }) => rest);
    void api.closeTab(sessionId).catch(() => {});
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

  /** Disconnect from the sidebar asks only while files are open in other apps, whose saves would be lost. */
  function requestDisconnect(connectionId: number) {
    const connection = connections.find((candidate) => candidate.id === connectionId);
    if (connection && editsOf(connectionId).length > 0) setClosing({ connection, lastTab: false });
    else void disconnect(connectionId);
  }

  async function disconnect(connectionId: number) {
    const remaining = connections.filter((connection) => connection.id !== connectionId);
    setConnections(remaining);
    if (connectionId === activeId) {
      // Show the next open connection, or the server manager when this was the last one.
      setActiveId(remaining[0]?.id ?? null);
    }
    // Transfers on this connection are cancelled by the backend.
    transfers.forget(connectionId);
    await api.disconnect(connectionId).catch(() => {});
  }

  return (
    <div className="flex h-full gap-2.5 p-2.5">
      {!managerShown && sidebarOpen && (
        <Sidebar
          connections={connections.map(({ id, serverId, title, label, tabs }) => ({
            id,
            serverId,
            title,
            label,
            tabs: tabs.length,
          }))}
          activeId={activeId}
          servers={servers.servers}
          onActivate={setActiveId}
          onDisconnect={requestDisconnect}
          onNewTab={(connectionId) => void openTab(connectionId)}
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
        {connections.flatMap((connection) => {
          const tabBar = connection.tabs.length > 1 && (
            <TabBar
              server={connection.title}
              tabs={connection.tabs.map(({ session }) => tabInfo(session, connection.title, folders[session.id]))}
              activeId={connection.activeTab}
              onSelect={(sessionId) => selectTab(connection.id, sessionId)}
              onClose={(sessionId) => closeTab(connection.id, sessionId)}
              onNew={() => void openTab(connection.id)}
            />
          );
          return connection.tabs.map(({ session, start }) => (
            <Workspace
              key={session.id}
              session={session}
              serverId={connection.serverId}
              title={connection.title}
              active={!managerShown && connection.id === activeId && session.id === connection.activeTab}
              sidebarOpen={sidebarOpen}
              onShowSidebar={() => setSidebarOpen(true)}
              activity={{ shown: showActivity, unseenProblem, onToggle: toggleActivity }}
              start={start}
              onFolders={(shown) => setFolders((current) => ({ ...current, [session.id]: shown }))}
              tabBar={tabBar}
              onOpenInNewTab={(start) => void openTab(connection.id, start)}
              edits={editsOf(connection.id)}
            />
          ));
        })}
        {tabError && (
          <div role="alert" className="glass flex items-center gap-3 rounded-2xl px-4 py-2.5 text-[13px]">
            <span className="flex-1 wrap-anywhere text-(--danger)">{tabError}</span>
            <button
              type="button"
              onClick={() => setTabError(null)}
              className="pill h-[26px] text-xs hover:bg-(--hover)"
            >
              Dismiss
            </button>
          </div>
        )}
        <BottomPanel
          containerRef={mainRef}
          transfers={transfers}
          serverName={(connectionId) =>
            connections.find((connection) => connection.id === connectionId)?.title ?? "Disconnected"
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

      {closing && (
        <DisconnectDialog
          server={closing.connection.title}
          lastTab={closing.lastTab}
          transfers={closing.lastTab ? transfers.unfinished(closing.connection.id) : 0}
          edits={editsOf(closing.connection.id)}
          onDisconnect={() => {
            setClosing(null);
            void disconnect(closing.connection.id);
          }}
          onCancel={() => setClosing(null)}
        />
      )}

      {conflict && !closing && (
        <EditConflictDialog
          key={conflict.id}
          edit={conflict}
          server={connections.find((connection) => connection.id === conflict.connectionId)?.title ?? "the server"}
          onResolve={(resolution) =>
            void api.resolveEditConflict(conflict.id, resolution).catch((caught) => setTabError(errorMessage(caught)))
          }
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

/** A tab is named after the server folder it shows, or after the server at its root. */
function tabInfo(session: Session, server: string, folders: Folders | undefined): TabInfo {
  const path = folders?.remote ?? session.home;
  const crumbs = remoteCrumbs(path);
  return { id: session.id, name: crumbs.length > 1 ? crumbs[crumbs.length - 1].name : server, path };
}
