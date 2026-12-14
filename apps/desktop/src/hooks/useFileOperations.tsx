import { useState } from "react";
import { DeleteDialog, type DeleteRequest, NameDialog, type NameRequest } from "../components/FileDialogs";
import { type DirEntry, errorMessage } from "../lib/api";
import { plural } from "../lib/format";
import type { Directory } from "./useDirectory";
import type { PaneId } from "./useDragAndDrop";

/** What one pane needs to create, rename, move and delete its entries. */
export interface PaneOperations {
  directory: Directory;
  selected: DirEntry[];
  select: (paths: string[]) => void;
  /** These return the path of the new or renamed entry. */
  createDirectory: (directory: string, name: string) => Promise<string>;
  createFile: (directory: string, name: string) => Promise<string>;
  rename: (path: string, name: string) => Promise<string>;
  move: (paths: string[], directory: string) => Promise<void>;
  /** Deletes for good, so it asks first. Reports the number of entries removed so far, where the pane can tell. */
  remove: (paths: string[], onProgress: (removed: number) => void) => Removal;
  /** Where the pane has a Trash, deleting moves there by default: that can be undone, so it needs no confirmation. */
  trash?: (paths: string[]) => Promise<void>;
}

export interface Removal {
  done: Promise<void>;
  /** Where the pane can stop a removal halfway; what is gone by then stays gone. */
  cancel?: () => void;
}

/** The file operation that is running, shown below the panes. */
export interface Busy {
  label: string;
  progress?: string;
  cancel?: () => void;
  stopping?: boolean;
}

export function useFileOperations(panes: Record<PaneId, PaneOperations>, onError: (message: string) => void) {
  const [nameRequest, setNameRequest] = useState<NameRequest | null>(null);
  const [deleteRequest, setDeleteRequest] = useState<DeleteRequest | null>(null);
  const [busy, setBusy] = useState<Busy | null>(null);

  /** Reloads the pane afterwards even on failure, since part of a batch may have gone through. */
  async function run(pane: PaneId, status: Busy, work: () => Promise<void>) {
    setBusy(status);
    try {
      await work();
    } catch (caught) {
      onError(errorMessage(caught));
    } finally {
      setBusy(null);
      panes[pane].directory.reload();
    }
  }

  function create(pane: PaneId, kind: "folder" | "file") {
    const { directory, createDirectory, createFile, select } = panes[pane];
    const listing = directory.listing;
    if (!listing) return;
    const taken = new Set(listing.entries.map((entry) => entry.name));
    setNameRequest({
      title: kind === "folder" ? "New Folder" : "New File",
      confirmLabel: "Create",
      initial: freeName(kind === "folder" ? "untitled folder" : "untitled.txt", taken),
      submit: async (name) => {
        const path = await (kind === "folder" ? createDirectory : createFile)(listing.path, name);
        directory.reload();
        select([path]);
      },
    });
  }

  function rename(pane: PaneId) {
    const { selected, rename, directory, select } = panes[pane];
    if (selected.length !== 1) return;
    const [entry] = selected;
    setNameRequest({
      title: `Rename “${entry.name}”`,
      confirmLabel: "Rename",
      initial: entry.name,
      submit: async (name) => {
        const path = await rename(entry.path, name);
        directory.reload();
        select([path]);
      },
    });
  }

  /** Moves to the Trash where the pane has one, unless `permanently`. */
  function remove(pane: PaneId, permanently = false) {
    const { selected, trash } = panes[pane];
    if (selected.length === 0) return;
    const paths = selected.map((entry) => entry.path);
    const label = selected.length === 1 ? `“${selected[0].name}”` : plural(selected.length, "item");
    if (trash && !permanently) {
      void run(pane, { label: `Moving ${label} to the Trash…` }, () => trash(paths));
      return;
    }
    const go = () => {
      const removal = panes[pane].remove(paths, (removed) =>
        setBusy(
          (current) =>
            current && {
              ...current,
              progress: `${removed.toLocaleString()} ${removed === 1 ? "item" : "items"} deleted`,
            },
        ),
      );
      const { cancel } = removal;
      const status: Busy = {
        label: `Deleting ${label}…`,
        cancel:
          cancel &&
          (() => {
            setBusy((current) => current && { ...current, stopping: true });
            cancel();
          }),
      };
      void run(pane, status, () => removal.done);
    };
    setDeleteRequest({
      names: selected.map((entry) => entry.name),
      hasFolders: selected.some((entry) => entry.kind === "directory"),
      skipsTrash: trash !== undefined,
      confirm: go,
    });
  }

  function move(pane: PaneId, entries: DirEntry[], folder: string) {
    const label = entries.length === 1 ? `“${entries[0].name}”` : plural(entries.length, "item");
    void run(pane, { label: `Moving ${label}…` }, () =>
      panes[pane].move(
        entries.map((entry) => entry.path),
        folder,
      ),
    );
  }

  const dialogs = (
    <>
      {nameRequest && <NameDialog request={nameRequest} onClose={() => setNameRequest(null)} />}
      {deleteRequest && <DeleteDialog request={deleteRequest} onClose={() => setDeleteRequest(null)} />}
    </>
  );

  return {
    newFolder: (pane: PaneId) => create(pane, "folder"),
    newFile: (pane: PaneId) => create(pane, "file"),
    rename,
    remove,
    move,
    busy,
    dialogs,
  };
}

/** `base`, or `base 2`, `base 3`… before the extension, whichever is not taken yet. */
export function freeName(base: string, taken: Set<string>): string {
  if (!taken.has(base)) return base;
  const dot = base.lastIndexOf(".");
  const [stem, extension] = dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, ""];
  for (let n = 2; ; n++) {
    const candidate = `${stem} ${n}${extension}`;
    if (!taken.has(candidate)) return candidate;
  }
}
