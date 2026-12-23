import { desktopDir, documentDir, downloadDir, homeDir } from "@tauri-apps/api/path";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { useEffect, useRef, useState } from "react";
import { ContextMenu, type MenuItem } from "./ContextMenu";
import { ChevronDownIcon, FolderIcon } from "./Icons";
import { fileManager, isMac } from "./layout";

export const chooseFolderShortcut = isMac ? "⌘O" : "Ctrl+O";

/** Asks for a folder with the system's own dialog, starting in `current`. */
export async function chooseLocalFolder(current: string | undefined): Promise<string | null> {
  const folder = await pickFolder({ directory: true, defaultPath: current, title: "Open Folder" });
  return typeof folder === "string" ? folder : null;
}

const placeLookups = [
  { label: "Home", find: homeDir },
  { label: "Desktop", find: desktopDir },
  { label: "Documents", find: documentDir },
  { label: "Downloads", find: downloadDir },
];

interface Place {
  label: string;
  path: string;
}

/** The usual folders of this computer; ones the system does not know are left out. */
function usePlaces() {
  const [places, setPlaces] = useState<Place[]>([]);
  useEffect(() => {
    void Promise.allSettled(placeLookups.map(async ({ label, find }) => ({ label, path: await find() }))).then(
      (results) => setPlaces(results.flatMap((result) => (result.status === "fulfilled" ? [result.value] : []))),
    );
  }, []);
  return places;
}

interface Props {
  /** The folder the local pane shows. */
  current: string | undefined;
  onOpen: (path: string) => void;
  onError: (message: string) => void;
}

/** Opens a folder of this computer: through the system's folder dialog or one of the usual places. */
export function LocalPlaces({ current, onOpen, onError }: Props) {
  const places = usePlaces();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);

  async function choose() {
    const folder = await chooseLocalFolder(current);
    if (folder) onOpen(folder);
  }

  const items: MenuItem[] = [
    { label: "Open Folder…", shortcut: chooseFolderShortcut, onSelect: () => void choose() },
    "separator",
    ...places.map((place) => ({
      label: place.label,
      disabled: place.path === current,
      onSelect: () => onOpen(place.path),
    })),
    "separator",
    {
      label: `Show in ${fileManager}`,
      disabled: !current,
      onSelect: () => current && void revealItemInDir(current).catch((caught) => onError(String(caught))),
    },
  ];

  function toggle() {
    if (menu) {
      setMenu(null);
      return;
    }
    const rect = buttonRef.current?.getBoundingClientRect();
    if (rect) setMenu({ x: rect.left, y: rect.bottom + 4 });
  }

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        aria-label="Go to folder"
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        title={`Open a folder (${chooseFolderShortcut})`}
        onClick={toggle}
        className="pill control w-12 shrink-0 justify-center gap-0.5 p-0"
      >
        <FolderIcon size={16} />
        <ChevronDownIcon size={12} className="text-(--muted)" />
      </button>
      {menu && <ContextMenu x={menu.x} y={menu.y} items={items} anchor={buttonRef} onClose={() => setMenu(null)} />}
    </>
  );
}
