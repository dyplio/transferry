import type { Crumb, DirEntry, EntryKind } from "./api";

/** Decimal units, like Finder and Explorer's size column. */
export function formatSize(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let size = bytes;
  let unit = 0;
  while (size >= 1000 && unit < units.length - 1) {
    size /= 1000;
    unit++;
  }
  return `${size.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
}

// Building a formatter is far slower than using one, and a folder can have tens of thousands of rows.
const timeFormat = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit" });
const dayFormat = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const dayWithYearFormat = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });

export function formatDate(seconds: number): string {
  const date = new Date(seconds * 1000);
  const today = new Date();
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);

  if (date.getFullYear() !== today.getFullYear()) return dayWithYearFormat.format(date);
  const time = timeFormat.format(date);
  if (date.toDateString() === today.toDateString()) return `Today, ${time}`;
  if (date.toDateString() === yesterday.toDateString()) return `Yesterday, ${time}`;
  return `${dayFormat.format(date)}, ${time}`;
}

/** `ls -l` style, e.g. `drwxr-xr-x`. */
export function formatPermissions(mode: number | null, kind: EntryKind): string {
  if (mode === null) return "";
  const type = kind === "directory" ? "d" : kind === "symlink" ? "l" : "-";
  const bits = ["r", "w", "x", "r", "w", "x", "r", "w", "x"]
    .map((flag, index) => (mode & (1 << (8 - index)) ? flag : "-"))
    .join("");
  return type + bits;
}

/** Coarser the longer it is, so a remaining time does not flicker between close values. */
export function formatDuration(seconds: number): string {
  if (seconds < 10) return `${Math.max(1, Math.round(seconds))} s`;
  if (seconds < 57.5) return `${Math.round(seconds / 5) * 5} s`;
  const minutes = Math.max(1, Math.round(seconds / 60));
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours >= 48) return `${Math.round(hours / 24)} days`;
  return minutes % 60 === 0 ? `${hours} h` : `${hours} h ${minutes % 60} min`;
}

// `localeCompare` with options builds a collator on every call, which turns sorting a big folder into seconds.
const nameOrder = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

export type SortKey = "name" | "size" | "modified" | "permissions";

export interface SortOrder {
  key: SortKey;
  descending: boolean;
}

export const NAME_ORDER: SortOrder = { key: "name", descending: false };

/** Folders stay on top in either direction, like Finder. */
export function sortEntries(entries: DirEntry[], { key, descending }: SortOrder = NAME_ORDER): DirEntry[] {
  const direction = descending ? -1 : 1;
  return [...entries].sort((a, b) => {
    if ((a.kind === "directory") !== (b.kind === "directory")) return a.kind === "directory" ? -1 : 1;
    if (key === "name") return nameOrder.compare(a.name, b.name) * direction;
    // Missing values, like a folder's size, sort below every real one; ties keep A to Z.
    const difference = (a[key] ?? -1) - (b[key] ?? -1);
    return difference * direction || nameOrder.compare(a.name, b.name);
  });
}

export function remoteParent(path: string): string {
  if (path === "/") return "/";
  return path.slice(0, path.lastIndexOf("/")) || "/";
}

export function remoteCrumbs(path: string): Crumb[] {
  const crumbs: Crumb[] = [{ name: "/", path: "/" }];
  let current = "";
  for (const name of path.split("/").filter(Boolean)) {
    current += `/${name}`;
    crumbs.push({ name, path: current });
  }
  return crumbs;
}

/** The last part of a local path, with either separator. */
export function localName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function localParent(path: string): string {
  const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  // Keep the separator of a root: "C:" alone is the current folder of drive C, not its root.
  const root = cut <= 0 || (cut === 2 && path[1] === ":");
  return root ? path.slice(0, cut + 1) : path.slice(0, cut);
}

export function plural(count: number, word: string): string {
  return `${count.toLocaleString()} ${word}${count === 1 ? "" : "s"}`;
}
