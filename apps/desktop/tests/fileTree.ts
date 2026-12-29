import type { CommandError, DirEntry, EntryKind } from "../src/lib/api";

/** A command that fails the way the Rust side does, with an error the frontend can tell apart. */
export class CommandFailure extends Error {
  constructor(readonly error: CommandError) {
    super(error.message);
  }
}

export const fail = (kind: CommandError["kind"], message: string) => new CommandFailure({ kind, message });

/** 4 March 2024, so dates always show with their year instead of as "Today" or "Yesterday". */
const MODIFIED = Date.UTC(2024, 2, 4, 9, 30) / 1000;

export const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const parentOf = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
const join = (directory: string, name: string) => (directory === "/" ? `/${name}` : `${directory}/${name}`);

/** The files of one computer, in memory. */
export class FileTree {
  private readonly entries = new Map<string, DirEntry>();

  /** Files with their sizes; folders end in a slash. Parent folders come along by themselves. */
  constructor(files: Record<string, number | null>) {
    for (const [path, size] of Object.entries(files)) {
      if (path.endsWith("/")) this.add(path.slice(0, -1), "directory");
      else this.add(path, "file", size);
    }
  }

  add(path: string, kind: EntryKind, size: number | null = null) {
    const parent = parentOf(path);
    if (parent !== "/" && !this.entries.has(parent)) this.add(parent, "directory");
    const permissions = kind === "directory" ? 0o755 : 0o644;
    this.entries.set(path, { name: nameOf(path), path, kind, size, modified: MODIFIED, permissions });
  }

  has(path: string) {
    return path === "/" || this.entries.has(path);
  }

  get(path: string) {
    const entry = this.entries.get(path);
    if (!entry) throw fail("not_found", `${path}: no such file or directory`);
    return entry;
  }

  list(directory: string) {
    if (directory !== "/") this.get(directory);
    return [...this.entries.values()].filter((entry) => parentOf(entry.path) === directory);
  }

  names(directory: string) {
    return this.list(directory)
      .map((entry) => entry.name)
      .sort();
  }

  create(directory: string, name: string, kind: EntryKind) {
    const path = join(directory, name);
    this.assertFree(path);
    this.add(path, kind, kind === "file" ? 0 : null);
    return path;
  }

  rename(path: string, name: string) {
    const target = join(parentOf(path), name);
    this.relocate(path, target);
    return target;
  }

  move(paths: string[], directory: string) {
    for (const path of paths) this.relocate(path, join(directory, nameOf(path)));
  }

  /** Takes everything inside folders with it, and returns how many entries went. */
  remove(path: string) {
    this.get(path);
    const gone = this.withContents(path);
    for (const entry of gone) this.entries.delete(entry.path);
    return gone.length;
  }

  private withContents(path: string) {
    return [...this.entries.values()].filter((entry) => entry.path === path || entry.path.startsWith(`${path}/`));
  }

  private relocate(from: string, to: string) {
    this.get(from);
    this.assertFree(to);
    for (const entry of this.withContents(from)) {
      const path = to + entry.path.slice(from.length);
      this.entries.delete(entry.path);
      this.entries.set(path, { ...entry, name: nameOf(path), path });
    }
  }

  private assertFree(path: string) {
    if (this.has(path)) throw fail("already_exists", `${path} already exists`);
  }
}
