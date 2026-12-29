import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api, type EditInfo } from "../lib/api";
import { formatDate } from "../lib/format";
import { PencilIcon } from "./Icons";

/** The files of a connection open in local apps: a count in the status line, a list with what each is doing. */
export function EditsButton({ edits }: { edits: EditInfo[] }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  if (edits.length === 0) return null;
  const problem = edits.some((edit) => edit.state === "failed" || edit.state === "conflict");
  const rect = open ? button.current?.getBoundingClientRect() : undefined;

  return (
    <>
      <button
        ref={button}
        type="button"
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen((shown) => !shown)}
        className={`pill h-[22px] gap-1 px-2 text-[11px] font-semibold ${
          problem ? "bg-(--danger)/15 text-(--danger)" : "bg-(--accent-soft) text-(--accent)"
        }`}
      >
        <PencilIcon size={12} />
        {edits.length} editing
      </button>
      {open &&
        rect &&
        createPortal(
          // In the body: a frosted panel would otherwise become the popover's frame.
          <>
            <div className="fixed inset-0 z-30" onPointerDown={() => setOpen(false)} />
            <div
              role="dialog"
              aria-label="Files open in other apps"
              onKeyDown={(event) => event.key === "Escape" && setOpen(false)}
              className="card fixed z-40 flex w-[340px] flex-col gap-1 rounded-xl p-2 text-[12.5px]"
              style={{ right: window.innerWidth - rect.right, bottom: window.innerHeight - rect.top + 6 }}
            >
              <p className="px-1.5 pt-0.5 pb-1 text-[11px] font-semibold tracking-wide text-(--muted) uppercase">
                Open in other apps
              </p>
              {edits.map((edit) => (
                <div key={edit.id} className="flex items-center gap-2 rounded-lg px-1.5 py-1">
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">{edit.name}</span>
                    <span
                      className={`block text-[11px] ${
                        edit.state === "failed" || edit.state === "conflict"
                          ? "line-clamp-2 wrap-anywhere text-(--danger)"
                          : "truncate text-(--muted)"
                      }`}
                      title={edit.failure ?? undefined}
                    >
                      {describe(edit)}
                    </span>
                  </span>
                  {edit.state === "failed" && (
                    <button
                      type="button"
                      onClick={() => void api.retryEditUpload(edit.id)}
                      className="pill h-6 px-2 text-[11.5px] bg-(--accent) text-white hover:bg-(--accent-hover)"
                    >
                      Try Again
                    </button>
                  )}
                  {edit.unsaved && (
                    <button
                      type="button"
                      onClick={() => void revealItemInDir(edit.local)}
                      className="pill h-6 px-2 text-[11.5px] bg-(--hover) hover:bg-(--line)"
                    >
                      Show Copy
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => void api.stopEditing(edit.id)}
                    title="Stop uploading saves. A copy with changes that are not uploaded is kept."
                    className="pill h-6 px-2 text-[11.5px] bg-(--hover) hover:bg-(--line)"
                  >
                    Stop
                  </button>
                </div>
              ))}
            </div>
          </>,
          document.body,
        )}
    </>
  );
}

function describe(edit: EditInfo): string {
  switch (edit.state) {
    case "downloading":
      return "Downloading…";
    case "uploading":
      return "Uploading…";
    case "conflict":
      return "Changed on the server, not uploaded";
    case "failed":
      return `Upload failed${edit.failure ? `: ${edit.failure}` : ""}`;
    case "editing":
      if (edit.unsaved) return "Saved changes not uploaded";
      return edit.uploaded !== null ? `Uploaded ${formatDate(edit.uploaded)}` : "No changes yet";
  }
}
