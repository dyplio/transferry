import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import type { EditInfo, EditResolution } from "../lib/api";
import { formatDate, formatSize } from "../lib/format";

interface Props {
  edit: EditInfo;
  server: string;
  onResolve: (resolution: EditResolution) => void;
}

/** Asks what to do with a save when the file changed on the server since it was opened. Never decides alone. */
export function EditConflictDialog({ edit, server, onResolve }: Props) {
  // Keeping both versions loses nothing, so it takes Enter and Escape.
  const keepRef = useRef<HTMLButtonElement>(null);
  useEffect(() => keepRef.current?.focus(), []);

  return createPortal(
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="edit-conflict-title"
        aria-describedby="edit-conflict-description"
        onKeyDown={(event) => event.key === "Escape" && onResolve("keep")}
        className="card flex w-[480px] flex-col gap-3 rounded-[20px] p-[22px]"
      >
        <h2 id="edit-conflict-title" className="text-[17px] font-semibold wrap-anywhere">
          “{edit.name}” changed on the server
        </h2>
        <p id="edit-conflict-description" className="text-[13px] leading-normal text-(--muted)">
          Someone changed it on {server} after you opened it. Your saved version has not been uploaded.
        </p>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 rounded-[10px] bg-(--hover) px-3 py-2 text-xs">
          <dt className="text-(--muted)">On the server</dt>
          <dd>{describe(edit.serverModified, edit.serverSize)}</dd>
          <dt className="text-(--muted)">Yours</dt>
          <dd>{describe(edit.localModified, edit.localSize)}</dd>
        </dl>
        <p className="text-xs leading-normal text-(--muted)">
          “Open Server Version” keeps your copy at <span className="wrap-anywhere">{edit.local}</span>.
        </p>
        <div className="mt-1 flex flex-wrap justify-end gap-2">
          <button
            type="button"
            onClick={() => onResolve("openServerVersion")}
            className="pill h-[30px] hover:bg-(--hover)"
          >
            Open Server Version
          </button>
          <button
            ref={keepRef}
            type="button"
            onClick={() => onResolve("keep")}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            Don’t Upload
          </button>
          <button
            type="button"
            onClick={() => onResolve("replace")}
            className="pill h-[30px] bg-(--danger) text-white hover:opacity-90"
          >
            Replace on Server
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

function describe(modified: number | null, size: number | null) {
  const parts = [modified !== null ? formatDate(modified) : "Unknown time", size !== null ? formatSize(size) : null];
  return parts.filter(Boolean).join(" · ");
}
