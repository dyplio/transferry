import { createPortal } from "react-dom";
import { plural } from "../lib/format";

interface Props {
  server: string;
  /** Waiting, running and paused transfers that disconnecting would stop. */
  transfers: number;
  onDisconnect: () => void;
  onCancel: () => void;
}

/** Asks before closing the last tab of a connection that still transfers, which would stop the transfers. */
export function DisconnectDialog({ server, transfers, onDisconnect, onCancel }: Props) {
  return createPortal(
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="disconnect-title"
        aria-describedby="disconnect-description"
        onKeyDown={(event) => event.key === "Escape" && onCancel()}
        className="card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
      >
        <h2 id="disconnect-title" className="text-[17px] font-semibold wrap-anywhere">
          Disconnect from “{server}”?
        </h2>
        <p id="disconnect-description" className="text-[13px] leading-normal text-(--muted)">
          This is the last tab on {server}. {plural(transfers, "transfer")} would stop. You can resume them after you
          connect again.
        </p>
        <div className="mt-1 flex justify-end gap-2">
          {/* Stopping transfers is the risky choice, so Enter must not do it. */}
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
            className="pill h-[30px] bg-(--danger) text-(--on-danger) hover:opacity-90"
          >
            Disconnect
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
