import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { errorMessage } from "../lib/api";
import { plural } from "../lib/format";

export interface NameRequest {
  title: string;
  confirmLabel: string;
  initial: string;
  /** Rejects with the reason when the name cannot be used; the dialog then stays open. */
  submit: (name: string) => Promise<void>;
}

/** Asks for a file or folder name, for creating and renaming. */
export function NameDialog({ request, onClose }: { request: NameRequest; onClose: () => void }) {
  const { title, confirmLabel, initial, submit } = request;
  const [name, setName] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const field = input.current;
    if (!field) return;
    field.focus();
    // Like Finder: select the name without its extension, so typing keeps `.txt`.
    const dot = initial.lastIndexOf(".");
    field.setSelectionRange(0, dot > 0 ? dot : initial.length);
  }, [initial]);

  const trimmed = name.trim();
  const problem = /[/\\]/.test(trimmed)
    ? "Names cannot contain / or \\."
    : trimmed === "." || trimmed === ".."
      ? `“${trimmed}” cannot be used as a name.`
      : null;
  const invalid = trimmed === "" || problem !== null;

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (invalid || busy) return;
    setBusy(true);
    try {
      await submit(trimmed);
      onClose();
    } catch (caught) {
      setError(errorMessage(caught));
      setBusy(false);
    }
  }

  return (
    <Backdrop>
      <form
        role="dialog"
        aria-modal="true"
        aria-labelledby="name-dialog-title"
        onSubmit={(event) => void onSubmit(event)}
        onKeyDown={(event) => event.key === "Escape" && onClose()}
        className="card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
      >
        <h2 id="name-dialog-title" className="text-[17px] font-semibold">
          {title}
        </h2>
        <input
          ref={input}
          aria-label="Name"
          value={name}
          spellCheck={false}
          autoCorrect="off"
          autoCapitalize="off"
          onChange={(event) => {
            setName(event.target.value);
            setError(null);
          }}
          className="h-9 rounded-(--radius-item) border border-(--line) bg-(--hover) px-3 text-[13px] outline-none focus:border-(--accent)"
        />
        {(error || problem) && (
          <p role="alert" className="text-xs wrap-anywhere text-(--danger)">
            {error ?? problem}
          </p>
        )}
        <div className="mt-1 flex justify-end gap-2">
          <button type="button" onClick={onClose} className="pill h-[30px] hover:bg-(--hover)">
            Cancel
          </button>
          <button
            type="submit"
            disabled={invalid || busy}
            className="pill h-[30px] bg-(--accent) text-(--on-accent) hover:bg-(--accent-hover) disabled:opacity-40"
          >
            {confirmLabel}
          </button>
        </div>
      </form>
    </Backdrop>
  );
}

export interface DeleteRequest {
  names: string[];
  hasFolders: boolean;
  /** On this computer, where the usual way to delete is the Trash. Otherwise on the server, which has none. */
  skipsTrash: boolean;
  confirm: () => void;
}

const SHOWN_NAMES = 5;

/** Confirms deleting for good, with nothing to restore from afterwards. */
export function DeleteDialog({ request, onClose }: { request: DeleteRequest; onClose: () => void }) {
  const { names, hasFolders, skipsTrash, confirm } = request;
  const subject = names.length === 1 ? `“${names[0]}”` : plural(names.length, "item");
  // Deleting cannot be undone, so Enter must not do it.
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => cancelRef.current?.focus(), []);

  return (
    <Backdrop>
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="delete-title"
        aria-describedby="delete-description"
        onKeyDown={(event) => event.key === "Escape" && onClose()}
        className="card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
      >
        <h2 id="delete-title" className="text-[17px] font-semibold wrap-anywhere">
          {skipsTrash ? `Delete ${subject} immediately?` : `Delete ${subject}?`}
        </h2>
        <p id="delete-description" className="text-[13px] leading-normal text-(--muted)">
          {hasFolders ? "Folders are deleted with everything inside them. " : ""}
          {skipsTrash
            ? "This skips the Trash and cannot be undone."
            : "This happens on the server and cannot be undone."}
        </p>
        {names.length > 1 && (
          <ul className="rounded-(--radius-item) bg-(--hover) px-3 py-2 text-xs">
            {names.slice(0, SHOWN_NAMES).map((name) => (
              <li key={name} className="truncate">
                {name}
              </li>
            ))}
            {names.length > SHOWN_NAMES && (
              <li className="text-(--muted)">and {plural(names.length - SHOWN_NAMES, "more item")}</li>
            )}
          </ul>
        )}
        <div className="mt-1 flex justify-end gap-2">
          <button
            ref={cancelRef}
            type="button"
            onClick={onClose}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={() => {
              onClose();
              confirm();
            }}
            className="pill h-[30px] bg-(--danger) text-(--on-danger) hover:opacity-90"
          >
            Delete
          </button>
        </div>
      </div>
    </Backdrop>
  );
}

function Backdrop({ children }: { children: ReactNode }) {
  return <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">{children}</div>;
}
