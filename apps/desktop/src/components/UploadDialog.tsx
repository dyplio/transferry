import { useEffect, useRef, useState } from "react";
import type { DirEntry } from "../lib/api";
import { formatSize, plural } from "../lib/format";

export interface PendingUpload {
  entries: DirEntry[];
  /** The server folder the files would go to. */
  destination: string;
  resolve: (answer: { dontAskAgain: boolean } | null) => void;
}

interface Props {
  upload: PendingUpload;
  /** The saved server's name, or the host. */
  server: string;
  /** user@host, so two servers with similar names cannot be mixed up. */
  account: string;
}

const SHOWN_NAMES = 5;

/** Asks before files dropped onto the server side are uploaded, since a drop is easy to make by mistake. */
export function UploadDialog({ upload, server, account }: Props) {
  const { entries, destination, resolve } = upload;
  const [dontAskAgain, setDontAskAgain] = useState(false);
  const uploadRef = useRef<HTMLButtonElement>(null);
  useEffect(() => uploadRef.current?.focus(), []);

  const folders = entries.filter((entry) => entry.kind === "directory").length;
  const files = entries.length - folders;
  const bytes = entries.reduce((total, entry) => total + (entry.kind === "directory" ? 0 : (entry.size ?? 0)), 0);
  const summary = [
    files > 0 && `${plural(files, "file")} (${formatSize(bytes)})`,
    folders > 0 && plural(folders, "folder"),
  ]
    .filter(Boolean)
    .join(" and ");

  return (
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="upload-title"
        aria-describedby="upload-description"
        onKeyDown={(event) => event.key === "Escape" && resolve(null)}
        className="card flex w-[400px] flex-col gap-3 rounded-[20px] p-[22px]"
      >
        <h2 id="upload-title" className="text-[17px] font-semibold wrap-anywhere">
          {entries.length === 1 ? `Upload “${entries[0].name}”?` : `Upload ${plural(entries.length, "item")}?`}
        </h2>
        <div id="upload-description" className="flex flex-col gap-2 text-[13px] leading-normal text-(--muted)">
          <p>{summary} will be uploaded to</p>
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 rounded-[10px] bg-(--hover) px-3 py-2 text-xs">
            <dt>Server</dt>
            <dd className="min-w-0 truncate text-(--text)" title={account}>
              <strong>{server}</strong>
              {server !== account && <span className="text-(--muted)"> · {account}</span>}
            </dd>
            <dt>Folder</dt>
            <dd className="min-w-0 font-mono wrap-anywhere text-(--text)">{destination}</dd>
          </dl>
          {entries.length > 1 && (
            <ul className="px-3 text-xs">
              {entries.slice(0, SHOWN_NAMES).map((entry) => (
                <li key={entry.path} className="truncate">
                  {entry.name}
                </li>
              ))}
              {entries.length > SHOWN_NAMES && <li>and {plural(entries.length - SHOWN_NAMES, "more item")}</li>}
            </ul>
          )}
        </div>
        <label className="flex items-center gap-2 text-[13px]">
          <input type="checkbox" checked={dontAskAgain} onChange={(event) => setDontAskAgain(event.target.checked)} />
          Don’t ask again
        </label>
        <div className="mt-1 flex justify-end gap-2">
          <button type="button" onClick={() => resolve(null)} className="pill h-[30px] bg-(--hover) hover:bg-(--line)">
            Cancel
          </button>
          <button
            ref={uploadRef}
            type="button"
            onClick={() => resolve({ dontAskAgain })}
            className="pill h-[30px] bg-(--accent) text-white hover:bg-(--accent-hover)"
          >
            Upload
          </button>
        </div>
      </div>
    </div>
  );
}
