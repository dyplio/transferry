import { createPortal } from "react-dom";
import type { EditInfo } from "../lib/api";
import { plural } from "../lib/format";

interface Props {
  server: string;
  /** Whether closing the connection's last tab asks, rather than Disconnect itself. */
  lastTab: boolean;
  /** Waiting, running and paused transfers that disconnecting would stop. */
  transfers: number;
  /** Files of the connection open in other apps, whose saves would no longer be uploaded. */
  edits: EditInfo[];
  onDisconnect: () => void;
  onCancel: () => void;
}

const SHOWN_EDITS = 5;

/** Asks before disconnecting while transfers would stop or files are open in other apps. */
export function DisconnectDialog({ server, lastTab, transfers, edits, onDisconnect, onCancel }: Props) {
  return createPortal(
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="disconnect-title"
        aria-describedby="disconnect-description"
        onKeyDown={(event) => event.key === "Escape" && onCancel()}
        className="card flex w-[380px] flex-col gap-3 rounded-[20px] p-[22px]"
      >
        <h2 id="disconnect-title" className="text-[17px] font-semibold wrap-anywhere">
          Disconnect from “{server}”?
        </h2>
        <p id="disconnect-description" className="text-[13px] leading-normal text-(--muted)">
          {lastTab && `This is the last tab on ${server}. `}
          {transfers > 0 &&
            `${plural(transfers, "transfer")} would stop. You can resume them after you connect again. `}
          {edits.length > 0 &&
            `${edits.length === 1 ? "1 file is" : `${edits.length} files are`} still open in other apps. Saves after disconnecting are not uploaded.`}
        </p>
        {edits.length > 0 && (
          <ul className="rounded-[10px] bg-(--hover) px-3 py-2 text-xs leading-relaxed">
            {edits.slice(0, SHOWN_EDITS).map((edit) => (
              <li key={edit.id} className="truncate">
                {edit.name}
                {edit.unsaved && <span className="text-(--danger)"> · changes not uploaded, the copy is kept</span>}
              </li>
            ))}
            {edits.length > SHOWN_EDITS && (
              <li className="text-(--muted)">and {plural(edits.length - SHOWN_EDITS, "more file")}</li>
            )}
          </ul>
        )}
        <div className="mt-1 flex justify-end gap-2">
          {/* Disconnecting is the risky choice, so Enter must not do it. */}
          <button
            type="button"
            // biome-ignore lint/a11y/noAutofocus: the safe choice takes the focus in a confirmation.
            autoFocus
            onClick={onCancel}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={onDisconnect}
            className="pill h-[30px] bg-(--danger) text-white hover:opacity-90"
          >
            Disconnect
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
