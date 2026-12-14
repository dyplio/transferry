import { useRef } from "react";
import type { TransferItem, TransferStatus } from "../hooks/useTransfers";
import { useVirtualRows } from "../hooks/useVirtualRows";
import { formatDuration, formatSize } from "../lib/format";
import { CloseIcon } from "./Icons";

interface Props {
  className?: string;
  items: TransferItem[];
  onPause: (item: TransferItem) => void;
  onCancel: (item: TransferItem) => void;
  onResume: (item: TransferItem) => void;
  onCancelAll: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  onClearFinished: () => void;
}

/** Props only the header needs. */
type HeaderProps = "className" | "onCancelAll" | "onPauseAll" | "onResumeAll" | "onClearFinished";

const ROW_HEIGHT = 38;

export function TransferList({
  className = "",
  items,
  onPause,
  onCancel,
  onResume,
  onCancelAll,
  onPauseAll,
  onResumeAll,
  onClearFinished,
}: Props) {
  if (items.length === 0) return null;

  const counts: Partial<Record<TransferStatus, number>> = {};
  for (const item of items) counts[item.status] = (counts[item.status] ?? 0) + 1;
  const summary = (["active", "queued", "paused", "failed"] as const)
    .filter((status) => counts[status])
    .map((status) => `${counts[status]} ${status}`)
    .join(" · ");
  const moving = (counts.active ?? 0) + (counts.queued ?? 0);
  const unfinished = moving + (counts.paused ?? 0);
  const hasFinished = unfinished < items.length;

  return (
    <section
      aria-labelledby="transfers-title"
      className={`glass flex flex-col rounded-2xl px-4 pt-3 pb-2 ${className}`}
    >
      <div className="mb-1.5 flex items-center gap-2.5">
        <h2 id="transfers-title" className="text-[13px] font-semibold">
          Transfers
        </h2>
        <span className="text-xs text-(--muted)">{summary || "All done"}</span>
        <span className="flex-1" />
        {moving > 1 ? (
          <button
            type="button"
            onClick={onPauseAll}
            title="Pause every waiting and running transfer"
            className="pill h-[26px] text-xs text-(--accent) hover:bg-(--hover)"
          >
            Pause all
          </button>
        ) : (
          (counts.paused ?? 0) > 1 && (
            <button
              type="button"
              onClick={onResumeAll}
              className="pill h-[26px] text-xs text-(--accent) hover:bg-(--hover)"
            >
              Resume all
            </button>
          )
        )}
        {unfinished > 1 && (
          <button
            type="button"
            onClick={onCancelAll}
            title="Stop every waiting, running and paused transfer"
            className="pill h-[26px] text-xs text-(--danger) hover:bg-(--hover)"
          >
            Cancel all
          </button>
        )}
        {hasFinished && (
          <button
            type="button"
            onClick={onClearFinished}
            className="pill h-[26px] text-xs text-(--accent) hover:bg-(--hover)"
          >
            Clear finished
          </button>
        )}
      </div>
      <Rows items={items} onPause={onPause} onCancel={onCancel} onResume={onResume} />
    </section>
  );
}

/** Renders only the rows in view: a download of a large folder lists tens of thousands of files. */
function Rows({ items, onPause, onCancel, onResume }: Omit<Props, HeaderProps>) {
  const list = useRef<HTMLUListElement>(null);
  const rows = useVirtualRows(list, items.length, ROW_HEIGHT);

  return (
    <ul ref={list} className="min-h-0 flex-1 overflow-y-auto">
      <li role="presentation" style={{ height: rows.before }} />
      {items.slice(rows.first, rows.last).map((item) => (
        <TransferRow key={item.key} item={item} onPause={onPause} onCancel={onCancel} onResume={onResume} />
      ))}
      <li role="presentation" style={{ height: rows.after }} />
    </ul>
  );
}

function TransferRow({
  item,
  onPause,
  onCancel,
  onResume,
}: Omit<Props, HeaderProps | "items"> & { item: TransferItem }) {
  const tone =
    item.status === "failed" ? "text-(--danger)" : item.status === "done" ? "text-(--success)" : "text-(--accent)";
  const barTone =
    item.status === "failed" ? "bg-(--danger)" : item.status === "done" ? "bg-(--success)" : "bg-(--accent)";
  const percent = item.status === "done" ? 100 : item.total ? Math.min(100, (item.transferred / item.total) * 100) : 0;
  const action =
    item.status === "active" || item.status === "queued"
      ? { label: "Pause", run: onPause }
      : item.status === "paused" || item.status === "cancelled"
        ? { label: "Resume", run: onResume }
        : item.status === "failed"
          ? { label: "Retry", run: onResume }
          : null;

  return (
    <li className="grid h-[38px] grid-cols-[22px_minmax(0,240px)_minmax(0,1fr)_76px_22px] items-center gap-3 text-xs">
      <span
        role="img"
        aria-label={item.direction === "upload" ? "Upload" : "Download"}
        className={`text-center text-sm ${tone}`}
      >
        {item.status === "failed" ? "!" : item.status === "done" ? "✓" : item.direction === "upload" ? "↑" : "↓"}
      </span>
      <span className="truncate font-medium" title={item.direction === "upload" ? item.remote : item.local}>
        {item.name}
      </span>
      <span className="flex min-w-0 flex-col gap-1">
        <span className="h-1 rounded-sm bg-(--line)">
          <span className={`block h-1 rounded-sm transition-[width] ${barTone}`} style={{ width: `${percent}%` }} />
        </span>
        <span
          className={`truncate ${item.status === "failed" ? "text-(--danger)" : "text-(--muted)"}`}
          title={item.error}
        >
          {describe(item)}
        </span>
      </span>
      {action ? (
        <button
          type="button"
          onClick={() => action.run(item)}
          className="pill h-[26px] justify-center bg-(--hover) px-2 text-xs hover:bg-(--line)"
        >
          {action.label}
        </button>
      ) : (
        <span />
      )}
      {item.status === "active" || item.status === "queued" || item.status === "paused" ? (
        <button
          type="button"
          onClick={() => onCancel(item)}
          title="Cancel"
          aria-label={`Cancel ${item.name}`}
          className="grid size-[22px] place-items-center rounded-full text-(--muted) hover:bg-(--hover) hover:text-(--danger)"
        >
          <CloseIcon size={12} />
        </button>
      ) : (
        <span />
      )}
    </li>
  );
}

function describe(item: TransferItem): string {
  const progress = item.total
    ? `${formatSize(item.transferred)} of ${formatSize(item.total)}`
    : formatSize(item.transferred);
  switch (item.status) {
    case "queued":
      return "Waiting…";
    case "active": {
      if (!item.speed) return progress;
      const left = item.total ? ` · ${formatDuration((item.total - item.transferred) / item.speed)} left` : "";
      return `${progress} · ${formatSize(item.speed)}/s${left}`;
    }
    case "done":
      return `${formatSize(item.transferred)} · ${item.direction === "upload" ? "Uploaded" : "Downloaded"}`;
    case "skipped":
      return "Skipped, it already exists";
    case "paused":
      return item.transferred > 0 ? `Paused at ${progress}` : "Paused";
    case "cancelled":
      return "Cancelled";
    case "failed":
      return item.error ?? "Failed";
  }
}
