import { open as pickFiles } from "@tauri-apps/plugin-dialog";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { type Directory, useDirectory } from "../hooks/useDirectory";
import { type PaneId, useFileDrop, usePaneDrag } from "../hooks/useDragAndDrop";
import { type PaneOperations, type Removal, useFileOperations } from "../hooks/useFileOperations";
import { usePersistentState } from "../hooks/usePersistentState";
import { useFinishedTransfers } from "../hooks/useTransfers";
import { api, type Crumb, type DirEntry, errorMessage, isCommandError, type Session } from "../lib/api";
import { localName, localParent, plural, remoteCrumbs, remoteParent } from "../lib/format";
import { type Folders, lastFolders, rememberLocalFolder, rememberRemoteFolder } from "../lib/lastFolders";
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
import { type PendingUpload, UploadDialog } from "./UploadDialog";

const thisComputer = isMac ? "This Mac" : navigator.userAgent.includes("Windows") ? "This PC" : "This computer";
const shortcuts = isMac
  ? { delete: "⌘⌫", deletePermanently: "⌥⌘⌫", newFolder: "⇧⌘N", refresh: "⌘R", open: "⌘↓" }
  : { delete: "Del", deletePermanently: "Shift+Del", newFolder: "Ctrl+Shift+N", refresh: "Ctrl+R", open: "Ctrl+↓" };

const DEFAULT_LOCAL_SHARE = 50;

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
  /** The activity log lives in the window's bottom panel; the toolbar shows and hides it. */
  activity: { shown: boolean; unseenProblem: boolean; onToggle: () => void };
  /** Where a new tab starts: the folders of the tab it was opened from. Else where the server was last left. */
  start?: Folders;
  /** Tells the app which folders this tab shows, for its tab and for tabs opened from it. */
  onFolders: (folders: Folders) => void;
  /** The server's tabs, between the toolbar and the paths, once there is more than one. */
  tabBar?: ReactNode;
  /** Opens a server folder in a new tab, next to the local folder this tab shows. */
  onOpenInNewTab: (folders: Folders) => void;
}

export function Workspace({
  session,
  serverId,
  title,
  active,
  sidebarOpen,
  onShowSidebar,
  activity,
  start,
  onFolders,
  tabBar,
  onOpenInNewTab,
}: Props) {
  const [showLocal, setShowLocal] = useState(false);
  // In percent of the width both panes share.
  const [localShare, setLocalShare] = usePersistentState("layout.localShare", DEFAULT_LOCAL_SHARE);
  const panesRef = useRef<HTMLDivElement>(null);
  const [filter, setFilter] = useState("");
  const [conflict, setConflict] = useState<PendingConflict | null>(null);
  const [pendingUpload, setPendingUpload] = useState<PendingUpload | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ pane: PaneId; onEntry: boolean; x: number; y: number } | null>(null);

  // Read once, so going back to the first folder later does not jump to wherever the user went since.
  const [startFolders] = useState(() => start ?? lastFolders(serverId));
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
  const onFoldersRef = useRef(onFolders);
  onFoldersRef.current = onFolders;
  useEffect(() => {
    onFoldersRef.current({ remote: remotePath, local: localPath });
  }, [remotePath, localPath]);

  const [remoteSelection, setRemoteSelection] = useSelection(remotePath);
  const [localSelection, setLocalSelection] = useSelection(localPath);

  // Refresh a pane once uploads or downloads into the folder it shows have finished.
  const reloadTimers = useRef<Partial<Record<PaneId, number>>>({});
  useFinishedTransfers((finished) => {
    const panes = new Set<PaneId>();
    for (const item of finished) {
      if (item.connectionId !== session.connectionId) continue;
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

  /** Like `upload`, but asks first unless the user turned that off: a drop is easy to make by mistake. */
  async function uploadDropped(entries: DirEntry[]) {
    if (!remote.listing || entries.length === 0) return;
    // Read at the drop, so a change in the settings window holds without this window listening for it.
    const settings = await api.getSettings().catch(() => null);
    if (settings?.confirmDroppedUploads !== false) {
      const destination = remote.listing.path;
      const answer = await new Promise<{ dontAskAgain: boolean } | null>((resolve) =>
        setPendingUpload({
          entries,
          destination,
          resolve: (choice) => {
            setPendingUpload(null);
            resolve(choice);
          },
        }),
      );
      if (!answer) return;
      if (answer.dontAskAgain && settings) {
        await report(api.updateSettings({ ...settings, confirmDroppedUploads: false }));
      }
    }
    await upload(entries.map((entry) => entry.path));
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

  /** Downloads the file into the app's cache and opens it there; each save uploads it again. */
  function openRemoteFile(file: DirEntry) {
    void report(api.openRemoteFile(session.id, file.path));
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
    else if (command === "newFolder") files.newFolder(pane);
    else if (pane === "remote") {
      const [file, ...others] = selectedRemote;
      if (command === "open" && file && others.length === 0) openRemoteFile(file);
      else if (command === "download") void download(selectedRemote, showLocal);
    }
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
    if (single?.kind === "file" && pane === "remote") {
      items.push({ label: "Edit", shortcut: shortcuts.open, onSelect: () => openRemoteFile(single) });
    }
    if (single?.kind === "directory" && pane === "remote") {
      items.push({
        label: "Open in New Tab",
        onSelect: () => onOpenInNewTab({ remote: single.path, local: localPath }),
      });
    }
    if (pane === "remote") {
      items.push({
        label: showLocal ? `Download to “${folderName(local.listing?.crumbs, thisComputer)}”` : "Download",
        onSelect: () => void download(selected, showLocal),
      });
    } else {
      items.push({
        label: `Upload to “${folderName(remote.listing?.crumbs, title)}”`,
        onSelect: () => void upload(selected.map((entry) => entry.path)),
      });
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
    if (pane === "remote" || (pane === null && !showLocal)) {
      void report(api.describeLocalPaths(paths).then(uploadDropped));
    }
  });
  const paneDrag = usePaneDrag((entries, from, to, folder) => {
    if (from === to) {
      if (folder) files.move(from, entries, folder);
      return;
    }
    if (from === "local" && to === "remote") void uploadDropped(entries);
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
  async function chooseFilesToUpload() {
    const paths = await pickFiles({ multiple: true, title: "Upload files" });
    if (paths) await upload(paths);
  }

  return (
    <section
      aria-label={title}
      hidden={!active}
      className="flex min-h-0 min-w-0 flex-1 flex-col gap-2.5 [&[hidden]]:hidden"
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
          label={`${activity.shown ? "Hide" : "Show"} activity${activity.unseenProblem ? " (new errors)" : ""}`}
          pressed={activity.shown}
          badge={activity.unseenProblem}
          onClick={activity.onToggle}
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

      {tabBar}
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
            onOpenInNewTab={(path) => onOpenInNewTab({ remote: path, local: localPath })}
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
      {pendingUpload && <UploadDialog upload={pendingUpload} server={title} account={session.label} />}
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

/** The name of the folder a pane shows, as menus name it; the root goes by the pane's own name. */
function folderName(crumbs: Crumb[] | undefined, root: string) {
  const name = crumbs?.at(-1)?.name;
  return !name || name === "/" ? root : name;
}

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
