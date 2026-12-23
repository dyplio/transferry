import { CloseIcon, FolderIcon, PlusIcon } from "./Icons";
import { isMac } from "./layout";

export interface TabInfo {
  id: number;
  /** The folder's name, or the server's at its root. */
  name: string;
  path: string;
}

interface Props {
  /** The server the tabs belong to, for screen readers. */
  server: string;
  tabs: TabInfo[];
  activeId: number;
  onSelect: (id: number) => void;
  onClose: (id: number) => void;
  onNew: () => void;
}

const newTabShortcut = isMac ? "⌘T" : "Ctrl+T";
const closeTabShortcut = isMac ? "⌘W" : "Ctrl+W";

/** The tabs of one server, as in Finder: only shown once there is a second one. */
export function TabBar({ server, tabs, activeId, onSelect, onClose, onNew }: Props) {
  return (
    <div className="flex shrink-0 items-center gap-2">
      <div
        role="tablist"
        aria-label={`Tabs of ${server}`}
        className="control flex min-w-0 flex-1 gap-0.5 rounded-(--radius-control) p-[3px]"
      >
        {tabs.map((tab) => {
          const selected = tab.id === activeId;
          return (
            <div
              key={tab.id}
              className={`group relative flex min-w-0 max-w-[260px] flex-1 items-center rounded-(--radius-control) ${
                selected ? "bg-(--card-bg) shadow-[0_1px_3px_rgb(15_23_42/0.14)]" : "hover:bg-(--hover)"
              }`}
            >
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                title={tab.path}
                onClick={() => onSelect(tab.id)}
                onAuxClick={(event) => event.button === 1 && onClose(tab.id)}
                className={`flex h-7 min-w-0 flex-1 items-center justify-center gap-1.5 px-[30px] text-[12.5px] ${
                  selected ? "font-semibold" : "text-(--muted)"
                }`}
              >
                <FolderIcon size={14} />
                <span className="truncate">{tab.name}</span>
              </button>
              <button
                type="button"
                aria-label={`Close tab ${tab.name}`}
                title={`Close tab (${closeTabShortcut})`}
                onClick={() => onClose(tab.id)}
                className={`absolute left-1.5 size-5 place-items-center rounded-(--radius-control) text-(--muted) hover:bg-(--line) hover:text-(--text) ${
                  selected ? "grid" : "hidden group-hover:grid group-focus-within:grid"
                }`}
              >
                <CloseIcon size={11} />
              </button>
            </div>
          );
        })}
      </div>
      <button
        type="button"
        aria-label={`New tab (${newTabShortcut})`}
        title={`New tab (${newTabShortcut})`}
        onClick={onNew}
        className="pill control size-[34px] shrink-0 justify-center p-0"
      >
        <PlusIcon size={16} />
      </button>
    </div>
  );
}
