import { open as pickFiles } from "@tauri-apps/plugin-dialog";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { useActivity } from "../hooks/useActivity";
import { type Directory, useDirectory } from "../hooks/useDirectory";
import { type PaneId, useFileDrop, usePaneDrag } from "../hooks/useDragAndDrop";
import { type PaneOperations, type Removal, useFileOperations } from "../hooks/useFileOperations";
import { usePersistentState } from "../hooks/usePersistentState";
import { useTransfers } from "../hooks/useTransfers";
import { api, type Crumb, type DirEntry, errorMessage, isCommandError, type Session } from "../lib/api";
import { localName, localParent, plural, remoteCrumbs, remoteParent } from "../lib/format";
import { lastFolders, rememberLocalFolder, rememberRemoteFolder } from "../lib/lastFolders";
import { ActivityLog } from "./ActivityLog";
import { ConflictDialog, type PendingConflict } from "./ConflictDialog";
import { ContextMenu, type MenuItem } from "./ContextMenu";
import { FilePane, type PaneCommand } from "./FilePane";
import {
  ActivityIcon,
  ArrowLeftIcon,
  ArrowRightIcon,
  BackIcon,
  DownloadIcon,
  ForwardIcon,
  LocalPaneIcon,
  NewFolderIcon,
  RefreshIcon,
  SearchIcon,
  SidebarIcon,
  UploadIcon,
} from "./Icons";
import { chooseLocalFolder, LocalPlaces } from "./LocalPlaces";
import { isMac, isShortcut, sidebarShortcut, TRAFFIC_LIGHT_INSET } from "./layout";
import { Splitter } from "./Splitter";
import { TransferList } from "./TransferList";

const thisComputer = isMac ? "This Mac" : navigator.userAgent.includes("Windows") ? "This PC" : "This computer";
const shortcuts = isMac
  ? { delete: "⌘⌫", deletePermanently: "⌥⌘⌫", newFolder: "⇧⌘N", refresh: "⌘R" }
  : { delete: "Del", deletePermanently: "Shift+Del", newFolder: "Ctrl+Shift+N", refresh: "Ctrl+R" };

const DEFAULT_LOCAL_SHARE = 50;
const DEFAULT_BOTTOM_HEIGHT = 210;
const MIN_BOTTOM_HEIGHT = 96;
/** Toolbar, path row and a few rows of files stay visible above the bottom panel. */
const MIN_FILES_HEIGHT = 280;

interface Props {
  session: Session;
  /** The saved server this connection was opened from, which remembers the folders it was last left in. */
  serverId: string | null;
  /** The saved server's name, or the host. */
  title: string;
  /** Only the active workspace is shown and reacts to shortcuts and dropped files; the others keep their state. */
  active: boolean;
  sidebarOpen: boolean;
  onShowSidebar: () => void;
}

export function Workspace({ session, serverId, title, active, sidebarOpen, onShowSidebar }: Props) {
  const [showLocal, setShowLocal] = useState(false);
  // In percent of the width both panes share.
  const [localShare, setLocalShare] = usePersistentState("layout.localShare", DEFAULT_LOCAL_SHARE);
  const [bottomHeight, setBottomHeight] = usePersistentState("layout.bottomPanelHeight", DEFAULT_BOTTOM_HEIGHT);
  const panesRef = useRef<HTMLDivElement>(null);
  const workspaceRef = useRef<HTMLElement>(null);
  const [filter, setFilter] = useState("");
  const [conflict, setConflict] = useState<PendingConflict | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ pane: PaneId; onEntry: boolean; x: number; y: number } | null>(null);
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

  // Read once, so going back to the first folder later does not jump to wherever the user went since.
  const [startFolders] = useState(() => lastFolders(serverId));
  const loadRemote = useCallback(
    async (path?: string) => {
      const list = async (target: string) => ({
        path: target,
        crumbs: remoteCrumbs(target),
        entries: await api.listDirectory(session.id, target),
      });
      if (path !== undefined) return list(path);
      // A remembered folder that is gone opens its closest existing parent; anything else opens the home folder.
      let target = startFolders.remote;
      while (target) {
        try {
          return await list(target);
        } catch (caught) {
          if (!isCommandError(caught) || caught.kind !== "not_found" || target === "/") break;
          target = remoteParent(target);
        }
      }
      return list(session.home);
    },
    [session, startFolders],
  );
  const remote = useDirectory(loadRemote);
  const loadLocal = useCallback(
    (path?: string) =>
      path === undefined ? api.listLocalDirectory(startFolders.local, true) : api.listLocalDirectory(path),
    [startFolders],
  );
  const local = useDirectory(loadLocal);
  const remotePath = remote.listing?.path;
  const localPath = local.listing?.path;

  useEffect(() => {
    if (localPath) rememberLocalFolder(serverId, localPath);
  }, [serverId, localPath]);
  useEffect(() => {
    if (remotePath && serverId) rememberRemoteFolder(serverId, remotePath);
  }, [serverId, remotePath]);

  const [remoteSelection, setRemoteSelection] = useSelection(remotePath);
  const [localSelection, setLocalSelection] = useSelection(localPath);

  // Refresh a pane once uploads or downloads into the folder it shows have finished.
  const reloadTimers = useRef<Partial<Record<PaneId, number>>>({});
  const transfers = useTransfers(session.id, (finished) => {
    const panes = new Set<PaneId>();
    for (const item of finished) {
      if (item.direction === "upload" && remoteParent(item.remote) === remotePath) panes.add("remote");
      if (item.direction === "download" && localParent(item.local) === localPath) panes.add("local");
    }
    for (const pane of panes) {
      window.clearTimeout(reloadTimers.current[pane]);
      reloadTimers.current[pane] = window.setTimeout(pane === "remote" ? remote.reload : local.reload, 300);
    }
  });

  const report = (promise: Promise<unknown>) => promise.catch((caught) => setNotice(errorMessage(caught)));

  const askAboutConflicts = (names: string[], destination: string) =>
    new Promise<"overwrite" | "skip" | null>((resolve) =>
      setConflict({
        names,
        destination,
        resolve: (choice) => {
          setConflict(null);
          resolve(choice);
        },
      }),
    );

  async function upload(localPaths: string[]) {
    if (!remote.listing || localPaths.length === 0) return;
    const { path, entries } = remote.listing;
    const existing = new Set(entries.map((entry) => entry.name));
    const clashes = localPaths.map(localName).filter((name) => existing.has(name));
    const choice = clashes.length > 0 ? await askAboutConflicts(clashes, path) : "overwrite";
    if (choice) await report(api.upload(session.id, localPaths, path, choice));
  }

  /** Into the folder the local pane shows, or the Downloads folder when `toLocalPane` is false. */
  async function download(entries: DirEntry[], toLocalPane: boolean) {
    if (entries.length === 0) return;
    const remoteFiles = entries.map(({ path, size }) => ({ path, size }));
    if (!toLocalPane || !local.listing) {
      await report(api.download(session.id, remoteFiles, null, "keepBoth"));
      return;
    }
    const { path, entries: localEntries } = local.listing;
    const existing = new Set(localEntries.map((entry) => entry.name));
    const clashes = entries.map((entry) => entry.name).filter((name) => existing.has(name));
    const choice = clashes.length > 0 ? await askAboutConflicts(clashes, path) : "overwrite";
    if (choice) await report(api.download(session.id, remoteFiles, path, choice));
  }

  const selectedRemote = (remote.listing?.entries ?? []).filter((entry) => remoteSelection.has(entry.path));
  const selectedLocal = (local.listing?.entries ?? []).filter((entry) => localSelection.has(entry.path));

  const panes: Record<PaneId, PaneOperations> = {
    remote: {
      directory: remote,
      selected: selectedRemote,
      select: (paths) => setRemoteSelection(new Set(paths)),
      createDirectory: (directory, name) => api.createRemoteDirectory(session.id, directory, name),
      createFile: (directory, name) => api.createRemoteFile(session.id, directory, name),
      rename: (path, name) => api.renameRemote(session.id, path, name),
      move: (paths, directory) => api.moveRemote(session.id, paths, directory),
      remove: (paths, onProgress) => deleteRemote(session.id, paths, onProgress),
    },
    local: {
      directory: local,
      selected: selectedLocal,
      select: (paths) => setLocalSelection(new Set(paths)),
      createDirectory: api.createLocalDirectory,
      createFile: api.createLocalFile,
      rename: api.renameLocal,
      move: api.moveLocal,
      remove: (paths) => ({ done: api.deleteLocal(paths) }),
      trash: api.trashLocal,
    },
  };
  const files = useFileOperations(panes, setNotice);

  function runCommand(pane: PaneId, command: PaneCommand) {
    if (command === "rename") files.rename(pane);
    else if (command === "delete") files.remove(pane);
    else if (command === "deletePermanently") files.remove(pane, true);
    else files.newFolder(pane);
  }

  function menuItems(pane: PaneId, onEntry: boolean): MenuItem[] {
    const { directory, selected } = panes[pane];
    const create: MenuItem[] = [
      { label: "New Folder…", shortcut: shortcuts.newFolder, onSelect: () => files.newFolder(pane) },
      { label: "New File…", onSelect: () => files.newFile(pane) },
    ];
    if (!onEntry || selected.length === 0) {
      return [...create, "separator", { label: "Refresh", shortcut: shortcuts.refresh, onSelect: directory.reload }];
    }
    const single = selected.length === 1 ? selected[0] : null;
    const items: MenuItem[] = [];
    if (single?.kind === "directory") items.push({ label: "Open", onSelect: () => directory.open(single.path) });
    if (pane === "remote") {
      items.push({
        label: showLocal ? "Download Here" : "Download",
        onSelect: () => void download(selected, showLocal),
      });
    } else {
      items.push({ label: "Upload", onSelect: () => void upload(selected.map((entry) => entry.path)) });
    }
    items.push("separator", {
      label: "Rename…",
      shortcut: "F2",
      disabled: !single,
      onSelect: () => files.rename(pane),
    });
    if (panes[pane].trash) {
      items.push(
        { label: "Move to Trash", shortcut: shortcuts.delete, onSelect: () => files.remove(pane) },
        {
          label: "Delete Immediately…",
          shortcut: shortcuts.deletePermanently,
          danger: true,
          onSelect: () => files.remove(pane, true),
        },
      );
    } else {
      items.push({ label: "Delete…", shortcut: shortcuts.delete, danger: true, onSelect: () => files.remove(pane) });
    }
    items.push("separator", ...create);
    return items;
  }

  const fileDropOver = useFileDrop((paths, pane) => {
    if (!active) return;
    if (pane === "remote" || (pane === null && !showLocal)) void upload(paths);
  });
  const paneDrag = usePaneDrag((entries, from, to, folder) => {
    if (from === to) {
      if (folder) files.move(from, entries, folder);
      return;
    }
    if (from === "local" && to === "remote") void upload(entries.map((entry) => entry.path));
    if (from === "remote" && to === "local") void download(entries, true);
  });
  const isTarget = (pane: PaneId) =>
    fileDropOver === pane ||
    (pane === "remote" && fileDropOver === "window" && !showLocal) ||
    (paneDrag.drag !== null && paneDrag.drag.source !== pane && paneDrag.drag.over === pane);
  const dropFolder = (pane: PaneId) =>
    paneDrag.drag?.source === pane && paneDrag.drag.over === pane ? paneDrag.drag.folder : null;
  const openMenu = (pane: PaneId) => (entry: DirEntry | null, x: number, y: number) =>
    setMenu({ pane, onEntry: entry !== null, x, y });

  const openLocal = local.open;
  const reloadRemote = remote.reload;
  const reloadLocal = local.reload;
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // Also keeps the webview from reloading the whole app, which it does on these keys by default.
      if (isShortcut(event, "r") || event.key === "F5") {
        event.preventDefault();
        reloadRemote();
        if (showLocal) reloadLocal();
      } else if (isShortcut(event, "l")) {
        event.preventDefault();
        setShowLocal((shown) => !shown);
      } else if (isShortcut(event, "o")) {
        event.preventDefault();
        void chooseLocalFolder(localPath).then((folder) => {
          if (!folder) return;
          openLocal(folder);
          setShowLocal(true);
        });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [active, localPath, openLocal, showLocal, reloadRemote, reloadLocal]);

  // With the sidebar hidden, the toolbar makes room for the window buttons and gets the button to bring it back.
  const sidebarToggle = !sidebarOpen && (
    <>
      {isMac && <span data-tauri-drag-region className="shrink-0" style={{ width: TRAFFIC_LIGHT_INSET }} />}
      {/* Styled like the sidebar's own toggle, so it reads as part of the window chrome next to the window buttons. */}
      <button
        type="button"
        aria-label={`Show sidebar (${sidebarShortcut})`}
        title={`Show sidebar (${sidebarShortcut})`}
        onClick={onShowSidebar}
        className="pill w-8 shrink-0 justify-center p-0 text-(--muted) hover:bg-(--hover) hover:text-(--text)"
      >
        <SidebarIcon size={17} />
      </button>
    </>
  );
  // The bottom panel's limit depends on the window height, so re-render when it changes.
  const [, setWindowHeight] = useState(window.innerHeight);
  useEffect(() => {
    const measure = () => setWindowHeight(window.innerHeight);
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, []);
  const maxBottomHeight = () =>
    Math.max(MIN_BOTTOM_HEIGHT, (workspaceRef.current?.clientHeight ?? 600) - MIN_FILES_HEIGHT);

  async function chooseFilesToUpload() {
    const paths = await pickFiles({ multiple: true, title: "Upload files" });
    if (paths) await upload(paths);
  }

  return (
    <section
      ref={workspaceRef}
      aria-label={title}
      hidden={!active}
      className="flex min-w-0 flex-1 flex-col gap-2.5 [&[hidden]]:hidden"
    >
      {/* Actions for the whole connection; each pane shows its own path below. */}
      <div data-tauri-drag-region className="flex shrink-0 items-center gap-2">
        {sidebarToggle}
        <h1 data-tauri-drag-region className="min-w-0 flex-1 truncate px-1.5 text-[15px] font-semibold">
          {title}
        </h1>
        <label className="glass flex h-9 w-[180px] min-w-[110px] items-center gap-1.5 rounded-full px-3">
          <SearchIcon size={15} className="shrink-0 text-(--muted)" />
          <input
            aria-label="Filter files"
            placeholder="Filter"
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
            className="w-full bg-transparent text-[13px] outline-none"
          />
        </label>
        <ToolbarButton
          label={`${showLocal ? "Hide" : "Show"} local files (${isMac ? "⌘" : "Ctrl+"}L)`}
          pressed={showLocal}
          onClick={() => setShowLocal((shown) => !shown)}
        >
          <LocalPaneIcon size={17} />
        </ToolbarButton>
        <ToolbarButton
          label={`${showActivity ? "Hide" : "Show"} activity${unseenProblem ? " (new errors)" : ""}`}
          pressed={showActivity}
          badge={unseenProblem}
          onClick={toggleActivity}
        >
          <ActivityIcon size={17} />
        </ToolbarButton>
        <button
          type="button"
          aria-label="New folder"
          title={`New folder (${shortcuts.newFolder})`}
          onClick={() => files.newFolder("remote")}
          className="pill glass w-8 shrink-0 justify-center p-0"
        >
          <NewFolderIcon size={17} />
        </button>
        <button type="button" onClick={() => void chooseFilesToUpload()} className="pill glass shrink-0">
          <UploadIcon />
          Upload
        </button>
        <button
          type="button"
          disabled={selectedRemote.length === 0}
          title="Save to your download folder"
          onClick={() => void download(selectedRemote, false)}
          className="pill shrink-0 bg-(--accent) text-white shadow-[0_6px_16px_rgb(3_105_161/0.35)] hover:bg-(--accent-hover) disabled:opacity-40 disabled:shadow-none"
        >
          <DownloadIcon />
          {selectedRemote.length > 1 ? `Download ${plural(selectedRemote.length, "item")}` : "Download"}
        </button>
      </div>

      <div ref={panesRef} className="flex min-h-0 flex-1">
        {showLocal && (
          <>
            <div className="flex min-w-[220px] flex-col gap-2.5" style={{ flex: `${localShare} 1 0` }}>
              <div data-tauri-drag-region className="flex items-center gap-2">
                <HistoryButtons directory={local} />
                <LocalPlaces current={localPath} onOpen={local.open} onError={setNotice} />
                <Breadcrumbs label={thisComputer} crumbs={local.listing?.crumbs ?? []} onOpen={local.open} />
              </div>
              <FilePane
                pane="local"
                label={thisComputer}
                directory={local}
                selection={localSelection}
                onSelectionChange={setLocalSelection}
                highlighted={isTarget("local")}
                dropFolder={dropFolder("local")}
                onDragOut={(entries, x, y) => paneDrag.start("local", entries, x, y)}
                onContextMenu={openMenu("local")}
                onCommand={(command) => runCommand("local", command)}
              />
            </div>
            <div className="group/divider relative flex w-11 shrink-0 flex-col items-center gap-2.5">
              {/* The gap between the panes is the handle; the buttons sit on top of it, between two halves of the line. */}
              <Splitter
                orientation="vertical"
                label="Resize local and server files"
                value={localShare}
                min={20}
                max={80}
                step={5}
                look="none"
                perPixel={() => 100 / Math.max(1, (panesRef.current?.clientWidth ?? 1) - 44)}
                onChange={setLocalShare}
                onReset={() => setLocalShare(DEFAULT_LOCAL_SHARE)}
                className="absolute inset-0"
              />
              <DividerLine />
              <button
                type="button"
                aria-label="Upload selection"
                title="Upload selection"
                disabled={selectedLocal.length === 0}
                onClick={() => void upload(selectedLocal.map((entry) => entry.path))}
                className="pill glass relative w-[34px] justify-center p-0 text-(--accent) disabled:opacity-40"
              >
                <ArrowRightIcon />
              </button>
              <button
                type="button"
                aria-label="Download selection"
                title="Download selection"
                disabled={selectedRemote.length === 0}
                onClick={() => void download(selectedRemote, true)}
                className="pill glass relative w-[34px] justify-center p-0 text-(--accent) disabled:opacity-40"
              >
                <ArrowLeftIcon />
              </button>
              <DividerLine />
            </div>
          </>
        )}

        <div
          className="flex min-w-[220px] flex-col gap-2.5"
          style={{ flex: `${showLocal ? 100 - localShare : 100} 1 0` }}
        >
          <div data-tauri-drag-region className="flex items-center gap-2">
            <HistoryButtons directory={remote} />
            <Breadcrumbs label={title} crumbs={remote.listing?.crumbs ?? []} onOpen={remote.open} />
          </div>
          <FilePane
            pane="remote"
            label={title}
            directory={remote}
            filter={filter}
            selection={remoteSelection}
            onSelectionChange={setRemoteSelection}
            showPermissions={!showLocal}
            dropHint={remotePath && `Drop files here to upload them to ${remotePath}`}
            highlighted={isTarget("remote")}
            dropFolder={dropFolder("remote")}
            onDragOut={(entries, x, y) => paneDrag.start("remote", entries, x, y)}
            onContextMenu={openMenu("remote")}
            onCommand={(command) => runCommand("remote", command)}
          />
        </div>
      </div>

      {files.busy && (
        <div className="glass flex items-center gap-3 rounded-2xl px-4 py-2.5 text-[13px] text-(--muted)">
          <span role="status" className="min-w-0 flex-1 truncate">
            {files.busy.stopping ? "Stopping…" : files.busy.label}
            {files.busy.progress && <span className="tabular-nums"> {files.busy.progress}</span>}
          </span>
          {files.busy.cancel && (
            <button
              type="button"
              disabled={files.busy.stopping}
              onClick={files.busy.cancel}
              className="pill h-[26px] text-xs hover:bg-(--hover) disabled:opacity-40"
            >
              Cancel
            </button>
          )}
        </div>
      )}
      {notice && (
        <div role="alert" className="glass flex items-center gap-3 rounded-2xl px-4 py-2.5 text-[13px]">
          <span className="flex-1 wrap-anywhere text-(--danger)">{notice}</span>
          <button type="button" onClick={() => setNotice(null)} className="pill h-[26px] text-xs hover:bg-(--hover)">
            Dismiss
          </button>
        </div>
      )}

      {/* Transfers and the activity log share one bottom panel, side by side when both are shown. */}
      {(transfers.items.length > 0 || showActivity) && (
        <>
          <Splitter
            orientation="horizontal"
            label="Resize transfers and activity"
            // Dragging down shrinks the panel below.
            value={Math.min(bottomHeight, maxBottomHeight())}
            min={MIN_BOTTOM_HEIGHT}
            max={maxBottomHeight()}
            step={24}
            perPixel={() => -1}
            onChange={setBottomHeight}
            onReset={() => setBottomHeight(DEFAULT_BOTTOM_HEIGHT)}
            className="-my-2.5 h-2.5"
          />
          <div className="flex shrink-0 gap-2.5" style={{ height: Math.min(bottomHeight, maxBottomHeight()) }}>
            <TransferList
              className="min-w-0 flex-1"
              items={transfers.items}
              speed={transfers.speed}
              onPause={transfers.pause}
              onCancel={transfers.cancel}
              onResume={transfers.resume}
              onCancelAll={transfers.cancelAll}
              onPauseAll={transfers.pauseAll}
              onResumeAll={transfers.resumeAll}
              onClearFinished={transfers.clearFinished}
            />
            {showActivity && (
              <ActivityLog
                entries={activity.entries}
                onClear={activity.clear}
                onClose={toggleActivity}
                className="min-w-0 flex-1"
              />
            )}
          </div>
        </>
      )}

      {paneDrag.drag && (
        <div
          className="card pointer-events-none fixed z-30 rounded-full px-3 py-1.5 text-xs font-medium"
          style={{ left: paneDrag.drag.x + 14, top: paneDrag.drag.y + 10 }}
        >
          {paneDrag.drag.entries.length === 1
            ? paneDrag.drag.entries[0].name
            : plural(paneDrag.drag.entries.length, "item")}
        </div>
      )}
      {conflict && <ConflictDialog conflict={conflict} />}
      {files.dialogs}
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu.pane, menu.onEntry)} onClose={() => setMenu(null)} />
      )}
    </section>
  );
}

const nothingSelected = new Set<string>();

let nextDeletionId = 1;

/** Deletes on the server, reporting progress and able to stop between two entries. */
function deleteRemote(sessionId: number, paths: string[], onProgress: (removed: number) => void): Removal {
  const id = nextDeletionId++;
  // Listen first, so no update sent before the command returns is missed.
  const listening = api.onDeletion((progress) => {
    if (progress.id === id) onProgress(progress.removed);
  });
  const done = listening
    .then(() => api.deleteRemote(sessionId, paths, id))
    .finally(() => listening.then((unlisten) => unlisten()));
  return { done, cancel: () => void api.cancelDeletion(id).catch(() => {}) };
}

/** A selection that empties itself whenever the pane shows another folder. */
function useSelection(path: string | undefined) {
  const [state, setState] = useState({ path, selected: nothingSelected });
  const selected = state.path === path ? state.selected : nothingSelected;
  return [selected, (next: Set<string>) => setState({ path, selected: next })] as const;
}

/** Back, forward and refresh for one pane. */
function HistoryButtons({ directory }: { directory: Directory }) {
  return (
    <div className="glass flex shrink-0 rounded-full p-0.5">
      <button
        type="button"
        aria-label="Back"
        disabled={!directory.canGoBack}
        onClick={directory.back}
        className="pill w-8 justify-center p-0 disabled:text-(--faint)"
      >
        <BackIcon />
      </button>
      <button
        type="button"
        aria-label="Forward"
        disabled={!directory.canGoForward}
        onClick={directory.forward}
        className="pill w-8 justify-center p-0 disabled:text-(--faint)"
      >
        <ForwardIcon />
      </button>
      <button
        type="button"
        aria-label="Refresh"
        title={`Refresh (${shortcuts.refresh})`}
        onClick={directory.reload}
        className="pill w-8 justify-center p-0"
      >
        <RefreshIcon className={`shrink-0 ${directory.loading ? "animate-spin" : ""}`} />
      </button>
    </div>
  );
}

const DividerLine = () => (
  <span
    aria-hidden="true"
    className="pointer-events-none w-0.5 flex-1 rounded-full bg-(--line) transition-colors group-has-[[role=separator]:focus-visible]/divider:bg-(--accent) group-hover/divider:bg-(--accent)/50"
  />
);

const SHOWN_CRUMBS = 4;

function Breadcrumbs({ label, crumbs, onOpen }: { label: string; crumbs: Crumb[]; onOpen: (path: string) => void }) {
  // The root is represented by the label.
  const named = crumbs.filter((crumb) => crumb.name !== "/");
  const shown = named.slice(-SHOWN_CRUMBS);
  const hidden = named.length - shown.length;

  return (
    <nav
      aria-label="Path"
      className="glass flex h-9 min-w-[120px] flex-1 items-center gap-1 overflow-hidden rounded-full px-3.5 text-[13px]"
    >
      <button
        type="button"
        onClick={() => crumbs[0] && onOpen(crumbs[0].path)}
        className="shrink-0 text-(--muted) hover:text-(--text)"
      >
        {label}
      </button>
      {hidden > 0 && (
        <>
          <Separator />
          <button type="button" onClick={() => onOpen(named[hidden - 1].path)} className="text-(--accent)">
            …
          </button>
        </>
      )}
      {shown.map((crumb, index) => (
        <span key={crumb.path} className="flex min-w-0 items-center gap-1">
          <Separator />
          {index === shown.length - 1 ? (
            <span className="truncate font-semibold">{crumb.name}</span>
          ) : (
            <button type="button" onClick={() => onOpen(crumb.path)} className="truncate text-(--accent)">
              {crumb.name}
            </button>
          )}
        </span>
      ))}
    </nav>
  );
}

const Separator = () => (
  <span aria-hidden="true" className="text-(--faint)">
    /
  </span>
);

function ToolbarButton({
  label,
  pressed,
  badge = false,
  onClick,
  children,
}: {
  label: string;
  pressed: boolean;
  /** A red dot that asks for attention. */
  badge?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      aria-pressed={pressed}
      title={label}
      onClick={onClick}
      className={`pill glass relative w-8 shrink-0 justify-center p-0 ${pressed ? "text-(--accent)" : ""}`}
    >
      {children}
      {badge && <span aria-hidden="true" className="absolute top-1 right-1 size-2 rounded-full bg-(--danger)" />}
    </button>
  );
}
