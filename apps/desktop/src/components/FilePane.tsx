import { type CSSProperties, type KeyboardEvent, type PointerEvent, type ReactNode, useMemo, useRef } from "react";
import type { Directory } from "../hooks/useDirectory";
import type { PaneId } from "../hooks/useDragAndDrop";
import { usePersistentState } from "../hooks/usePersistentState";
import { useVirtualRows } from "../hooks/useVirtualRows";
import type { DirEntry } from "../lib/api";
import {
  formatDate,
  formatPermissions,
  formatSize,
  NAME_ORDER,
  plural,
  type SortKey,
  sortEntries,
} from "../lib/format";
import { ChevronDownIcon, FileIcon, FolderIcon, PencilIcon } from "./Icons";
import { Splitter } from "./Splitter";

interface Props {
  pane: PaneId;
  label: string;
  directory: Directory;
  filter?: string;
  selection: Set<string>;
  onSelectionChange: (selection: Set<string>) => void;
  showPermissions?: boolean;
  dropHint?: string;
  highlighted: boolean;
  /** The folder row that rows dragged within this pane would be moved into. */
  dropFolder?: string | null;
  onDragOut: (entries: DirEntry[], x: number, y: number) => void;
  /** Right-click on a row, or on the empty area with `entry` null. */
  onContextMenu: (entry: DirEntry | null, x: number, y: number) => void;
  onCommand: (command: PaneCommand) => void;
  /** ⌘ + double-click (Ctrl elsewhere) on a folder opens it in a new tab, as in Finder. */
  onOpenInNewTab?: (path: string) => void;
  /** Paths of files open in another app, marked in their rows. */
  editing?: Set<string>;
  /** Shown at the right of the status line, e.g. what is open in other apps. */
  statusAction?: ReactNode;
}

/** `open` opens the selected file in another app (⌘↓), `download` is a double-click on a file. */
export type PaneCommand = "rename" | "delete" | "deletePermanently" | "newFolder" | "open" | "download";

const DRAG_THRESHOLD = 5;
const isMac = navigator.userAgent.includes("Mac");
const ROW_HEIGHT = 30;
/** The list's top padding (`py-1`), above the first row. */
const LIST_INSET = 4;

type SizedColumn = Exclude<SortKey, "name">;
/** Widths in pixels; the name column takes the rest. */
const DEFAULT_WIDTHS: Record<SizedColumn, number> = { size: 88, modified: 150, permissions: 104 };
const WIDTH_LIMITS: Record<SizedColumn, [number, number]> = {
  size: [56, 160],
  modified: [80, 260],
  permissions: [80, 160],
};

export function FilePane({
  pane,
  label,
  directory,
  filter = "",
  selection,
  onSelectionChange,
  showPermissions = false,
  dropHint,
  highlighted,
  dropFolder = null,
  onDragOut,
  onContextMenu,
  onCommand,
  onOpenInNewTab,
  editing,
  statusAction,
}: Props) {
  const anchor = useRef<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const { listing, error, loading } = directory;
  const [order, setOrder] = usePersistentState(`files.${pane}.sort`, NAME_ORDER);
  const [widths, setWidths] = usePersistentState(`layout.${pane}.columns`, DEFAULT_WIDTHS);
  const sorted = useMemo(() => sortEntries(listing?.entries ?? [], order), [listing, order]);
  const needle = filter.trim().toLowerCase();
  const visible = useMemo(
    () => (needle ? sorted.filter((entry) => entry.name.toLowerCase().includes(needle)) : sorted),
    [sorted, needle],
  );
  const rows = useVirtualRows(list, visible.length, ROW_HEIGHT, LIST_INSET);
  const status = useMemo(() => {
    if (!listing) return null;
    const total = listing.entries.length;
    // Counted from the selection that is still in this folder: it can hold paths of the folder before.
    let selected = 0;
    let bytes = 0;
    if (selection.size > 0) {
      for (const entry of listing.entries) {
        if (!selection.has(entry.path)) continue;
        selected++;
        if (entry.kind === "file" && entry.size !== null) bytes += entry.size;
      }
    }
    if (selected > 0) {
      return `${selected.toLocaleString()} of ${total.toLocaleString()} selected${bytes > 0 ? `, ${formatSize(bytes)}` : ""}`;
    }
    if (needle) return `${visible.length.toLocaleString()} of ${plural(total, "item")}`;
    return plural(total, "item");
  }, [listing, selection, needle, visible]);
  const width = (column: SizedColumn) => `${widths[column] ?? DEFAULT_WIDTHS[column]}px`;
  // Narrow panes, e.g. a resized local pane, show only name and size.
  const columns = {
    "--wide-columns": `minmax(0,1fr) ${width("size")} ${width("modified")}${showPermissions ? ` ${width("permissions")}` : ""}`,
    "--narrow-columns": `minmax(0,1fr) ${width("size")}`,
  } as CSSProperties;

  // A first click sorts names A to Z and everything else largest or newest first, like Finder.
  const sortBy = (key: SortKey) =>
    setOrder(order.key === key ? { key, descending: !order.descending } : { key, descending: key !== "name" });

  function header(key: SortKey, title: string, className = "") {
    const active = order.key === key;
    const sizedColumn = key === "name" ? null : key;
    const [min, max] = sizedColumn ? WIDTH_LIMITS[sizedColumn] : [0, 0];
    return (
      <div className={`relative flex min-w-0 ${key === "size" ? "justify-end" : ""} ${className}`}>
        <button
          type="button"
          title={`Sort by ${title.toLowerCase()}`}
          aria-label={active ? `${title}, sorted ${order.descending ? "descending" : "ascending"}` : `Sort by ${title}`}
          onClick={() => sortBy(key)}
          className={`flex min-w-0 items-center gap-1 hover:text-(--text) ${active ? "text-(--text)" : ""} ${
            key === "size" ? "flex-row-reverse" : ""
          }`}
        >
          <span className="truncate">{title}</span>
          {active && <ChevronDownIcon size={11} className={`shrink-0 ${order.descending ? "" : "rotate-180"}`} />}
        </button>
        {sizedColumn && (
          // On the column's left edge: the name column fills the rest, so each boundary follows the pointer.
          <Splitter
            orientation="vertical"
            label={`Resize ${title.toLowerCase()} column`}
            value={widths[sizedColumn] ?? DEFAULT_WIDTHS[sizedColumn]}
            min={min}
            max={max}
            step={8}
            perPixel={() => -1}
            look="line"
            onChange={(next) => setWidths((current) => ({ ...current, [sizedColumn]: Math.round(next) }))}
            onReset={() => setWidths((current) => ({ ...current, [sizedColumn]: DEFAULT_WIDTHS[sizedColumn] }))}
            className="absolute -inset-y-2.5 -left-[11px] w-2.5"
          />
        )}
      </div>
    );
  }
  const gridColumns = "grid-cols-(--narrow-columns) @min-[360px]:grid-cols-(--wide-columns)";
  const wideOnly = "hidden @min-[360px]:block";
  const wideHeader = "hidden @min-[360px]:flex";

  function select(entry: DirEntry, event: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }) {
    const toggle = event.metaKey || event.ctrlKey;
    const paths = visible.map((candidate) => candidate.path);
    const from = anchor.current ? paths.indexOf(anchor.current) : -1;
    const to = paths.indexOf(entry.path);
    if (event.shiftKey && from >= 0 && to >= 0) {
      const range = paths.slice(Math.min(from, to), Math.max(from, to) + 1);
      onSelectionChange(new Set(toggle ? [...selection, ...range] : range));
      return;
    }
    anchor.current = entry.path;
    if (!toggle) {
      onSelectionChange(new Set([entry.path]));
      return;
    }
    const next = new Set(selection);
    if (!next.delete(entry.path)) next.add(entry.path);
    onSelectionChange(next);
  }

  function open(entry: DirEntry, inNewTab = false) {
    if (entry.kind !== "directory" && entry.kind !== "symlink") {
      onCommand("download");
      return;
    }
    if (inNewTab && onOpenInNewTab) onOpenInNewTab(entry.path);
    else directory.open(entry.path);
  }

  function onRowPointerDown(event: PointerEvent, entry: DirEntry) {
    // Control-click opens the context menu on macOS instead of selecting.
    if (event.button !== 0 || (isMac && event.ctrlKey)) return;
    list.current?.focus();
    if (event.metaKey || event.ctrlKey || event.shiftKey) {
      select(entry, event);
      return;
    }
    const wasSelected = selection.has(entry.path);
    if (!wasSelected) select(entry, event);
    const dragged = wasSelected ? visible.filter((candidate) => selection.has(candidate.path)) : [entry];
    const start = { x: event.clientX, y: event.clientY };

    const move = (moveEvent: globalThis.PointerEvent) => {
      if (Math.hypot(moveEvent.clientX - start.x, moveEvent.clientY - start.y) < DRAG_THRESHOLD) return;
      cleanup();
      onDragOut(dragged, moveEvent.clientX, moveEvent.clientY);
    };
    const up = () => {
      cleanup();
      // A plain click on a selected row narrows a multi-selection down to that row.
      if (wasSelected) select(entry, { metaKey: false, ctrlKey: false, shiftKey: false });
    };
    const cleanup = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  function onKeyDown(event: KeyboardEvent) {
    const selected = visible.filter((entry) => selection.has(entry.path));
    if (event.key === " " && anchor.current) {
      // Rows never hold focus, so Space toggles the last clicked row.
      event.preventDefault();
      const entry = visible.find((candidate) => candidate.path === anchor.current);
      if (entry) select(entry, { metaKey: true, ctrlKey: false, shiftKey: false });
    } else if (event.key === "Escape") {
      onSelectionChange(new Set());
    } else if (event.key === "a" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      onSelectionChange(new Set(visible.map((entry) => entry.path)));
    } else if (event.key === "Enter" && selected.length === 1) {
      open(selected[0]);
    } else if (event.key === "ArrowDown" && (isMac ? event.metaKey : event.ctrlKey) && selected.length === 1) {
      // ⌘↓ opens, as in the Finder: a folder here, a file in the app that edits it.
      event.preventDefault();
      if (selected[0].kind === "directory" || selected[0].kind === "symlink") open(selected[0]);
      else onCommand("open");
    } else if (event.key === "F2" && selected.length === 1) {
      event.preventDefault();
      onCommand("rename");
    } else if (
      selected.length > 0 &&
      (event.key === "Delete" || (event.key === "Backspace" && (event.metaKey || event.ctrlKey)))
    ) {
      event.preventDefault();
      // ⌥⌘⌫ on the Mac and Shift+Del on Windows skip the Trash, as in Finder and Explorer.
      const permanently = event.key === "Delete" ? event.shiftKey : event.altKey;
      onCommand(permanently ? "deletePermanently" : "delete");
    } else if (event.key.toLowerCase() === "n" && event.shiftKey && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      onCommand("newFolder");
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const last = selected.at(event.key === "ArrowDown" ? -1 : 0);
      const index = last ? visible.indexOf(last) + (event.key === "ArrowDown" ? 1 : -1) : 0;
      const clamped = Math.min(Math.max(index, 0), visible.length - 1);
      const next = visible[clamped];
      if (!next) return;
      select(next, { metaKey: false, ctrlKey: false, shiftKey: false });
      rows.reveal(clamped);
    }
  }

  return (
    <div
      data-pane={pane}
      className={`glass @container flex min-h-0 flex-1 flex-col overflow-hidden rounded-2xl transition-shadow ${
        highlighted ? "ring-2 ring-(--accent)" : ""
      }`}
    >
      <div
        className={`grid gap-3 border-b border-(--line) px-[18px] py-2.5 text-[11px] font-semibold text-(--muted) ${gridColumns}`}
        style={columns}
      >
        {header("name", "Name")}
        {header("size", "Size")}
        {header("modified", "Modified", wideHeader)}
        {showPermissions && header("permissions", "Permissions", wideHeader)}
      </div>

      <div
        ref={list}
        role="listbox"
        aria-label={`Files in ${label}`}
        aria-multiselectable
        tabIndex={0}
        onKeyDown={onKeyDown}
        onPointerDown={(event) => event.target === event.currentTarget && onSelectionChange(new Set())}
        onContextMenu={(event) => {
          // Rows handle their own menu; this is the empty area, spacers included.
          if (event.target instanceof Element && event.target.closest("[role=option]")) return;
          event.preventDefault();
          list.current?.focus();
          onSelectionChange(new Set());
          onContextMenu(null, event.clientX, event.clientY);
        }}
        className={`min-h-0 flex-1 overflow-y-auto px-1.5 py-1 outline-none ${loading ? "opacity-60" : ""}`}
      >
        {error ? (
          <p className="m-3 rounded-lg bg-red-500/10 p-3 text-sm wrap-anywhere text-(--danger)">{error}</p>
        ) : listing && visible.length === 0 ? (
          <p className="p-6 text-center text-sm text-(--muted)">
            {needle ? "No files match the filter." : "This folder is empty."}
          </p>
        ) : (
          <>
            <div role="presentation" style={{ height: rows.before }} />
            {visible.slice(rows.first, rows.last).map((entry, offset) => {
              const selected = selection.has(entry.path);
              const dropTarget = entry.kind === "directory" && entry.path === dropFolder;
              return (
                <div
                  key={entry.path}
                  role="option"
                  aria-selected={selected}
                  aria-posinset={rows.first + offset + 1}
                  aria-setsize={visible.length}
                  tabIndex={-1}
                  // Keep focus on the list: a focused row would take it along when it scrolls out of view and unmounts.
                  onMouseDown={(event) => event.preventDefault()}
                  data-folder={entry.kind === "directory" ? entry.path : undefined}
                  onPointerDown={(event) => onRowPointerDown(event, entry)}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    list.current?.focus();
                    // Like Finder: right-clicking outside the selection acts on that row alone.
                    if (!selected) select(entry, { metaKey: false, ctrlKey: false, shiftKey: false });
                    onContextMenu(entry, event.clientX, event.clientY);
                  }}
                  onDoubleClick={(event) => open(entry, isMac ? event.metaKey : event.ctrlKey)}
                  className={`grid h-[30px] shrink-0 items-center gap-3 rounded-lg px-3 text-[13px] ${gridColumns} ${
                    selected ? "bg-(--accent) text-white" : "hover:bg-(--hover)"
                  } ${dropTarget ? "ring-2 ring-(--accent) ring-inset" : ""}`}
                  style={columns}
                >
                  <span className="flex min-w-0 items-center gap-2">
                    {entry.kind === "directory" ? <FolderIcon size={17} /> : <FileIcon size={17} />}
                    <span className="truncate">{entry.name}</span>
                    {editing?.has(entry.path) && (
                      <span
                        title="Open in another app: saving uploads it"
                        className={selected ? "" : "text-(--accent)"}
                      >
                        <PencilIcon size={13} />
                      </span>
                    )}
                  </span>
                  <span className={`text-right tabular-nums ${selected ? "" : "text-(--muted)"}`}>
                    {entry.kind === "file" && entry.size !== null ? formatSize(entry.size) : "—"}
                  </span>
                  <span className={`truncate ${wideOnly} ${selected ? "" : "text-(--muted)"}`}>
                    {entry.modified ? formatDate(entry.modified) : ""}
                  </span>
                  {showPermissions && (
                    <span className={`font-mono text-xs ${wideOnly} ${selected ? "" : "text-(--muted)"}`}>
                      {formatPermissions(entry.permissions, entry.kind)}
                    </span>
                  )}
                </div>
              );
            })}
            <div role="presentation" style={{ height: rows.after }} />
          </>
        )}
      </div>

      {((status && !error) || statusAction) && (
        <div className="relative flex min-h-[29px] items-center justify-center border-t border-(--line) px-[18px] py-1.5 text-[11px] text-(--muted) tabular-nums">
          <span className="truncate">{!error && status}</span>
          {statusAction && <span className="absolute right-2.5">{statusAction}</span>}
        </div>
      )}

      {dropHint && (
        <div
          className={`mx-3 mb-3 rounded-[10px] border-[1.5px] border-dashed p-2.5 text-center text-xs transition-colors ${
            highlighted
              ? "border-(--accent) bg-(--accent-soft) text-(--text)"
              : "border-(--accent)/45 bg-(--accent-soft)/40 text-(--muted)"
          }`}
        >
          {dropHint}
        </div>
      )}
    </div>
  );
}
