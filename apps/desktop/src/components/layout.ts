export const isMac = navigator.userAgent.includes("Mac");
export const isWindows = navigator.userAgent.includes("Windows");

export const fileManager = isMac ? "Finder" : isWindows ? "Explorer" : "File Manager";

export const sidebarShortcut = isMac ? "⌘B" : "Ctrl+B";

/** Ctrl on Windows and Linux, ⌘ on macOS, plus `key`. */
export const isShortcut = (event: KeyboardEvent, key: string) =>
  event.key.toLowerCase() === key && (isMac ? event.metaKey : event.ctrlKey) && !event.altKey && !event.shiftKey;

/**
 * Width the window buttons need when the sidebar is hidden and they sit
 * over the toolbar instead (`trafficLightPosition` in tauri.conf.json).
 * The buttons end about 84px from the window's edge; this leaves roughly
 * 16px between the green button and the sidebar toggle's icon.
 */
export const TRAFFIC_LIGHT_INSET = 72;
