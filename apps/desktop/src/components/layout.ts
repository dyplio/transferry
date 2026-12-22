export const isMac = navigator.userAgent.includes("Mac");

export const fileManager = isMac ? "Finder" : navigator.userAgent.includes("Windows") ? "Explorer" : "File Manager";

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

/** Sidebar widths: names between `min` and `max`, or only initials at `rail`. */
export const SIDEBAR = { rail: 58, min: 160, max: 320, default: 188, snap: 120 } as const;

/**
 * The sidebar's width after a drag or key press on its edge. Below `min` it does not shrink
 * gradually but turns into the rail of initials: a drag snaps there once it passes `snap`,
 * a key press as soon as it would go below `min`.
 */
export function resizeSidebar(next: number, by: "drag" | "key", current: number) {
  if (by === "drag") return next < SIDEBAR.snap ? SIDEBAR.rail : Math.max(SIDEBAR.min, next);
  if (next < current) return next < SIDEBAR.min ? SIDEBAR.rail : next;
  return Math.max(SIDEBAR.min, next);
}
