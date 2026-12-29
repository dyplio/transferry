import { useEffect, useReducer, useRef } from "react";
import type { TransferItem, TransferStatus } from "../hooks/useTransfers";
import { useVirtualRows } from "../hooks/useVirtualRows";
import { formatDuration, formatSize, remoteParent } from "../lib/format";
import { estimate } from "../lib/throughput";
import { CloseIcon } from "./Icons";

interface Props {
  className?: string;
  items: TransferItem[];
  /** The server a transfer's connection is open to. */
  serverName: (connectionId: number) => string;
  /** Bytes per second of all transfers together, `null` until measured. */
  speed: () => number | null;
  onPause: (item: TransferItem) => void;
  onCancel: (item: TransferItem) => void;
  onResume: (item: TransferItem) => void;
  onCancelAll: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  onClearFinished: () => void;
}

/** Props only the header uses. */
type HeaderProps = "className" | "speed" | "onCancelAll" | "onPauseAll" | "onResumeAll" | "onClearFinished";

const ROW_HEIGHT = 44;

export function TransferList({
  className = "",
  items,
  serverName,
  speed,
  onPause,
  onCancel,
  onResume,
  onCancelAll,
  onPauseAll,
  onResumeAll,
  onClearFinished,
}: Props) {
  const counts: Partial<Record<TransferStatus, number>> = {};
  for (const item of items) counts[item.status] = (counts[item.status] ?? 0) + 1;
  // Between two small files a slot is busy opening the next one, which reports as started only
  // after a round trip: without holding the count, "3 active" keeps dropping for a moment.
  const active = useHeldMaximum(counts.active ?? 0, counts.queued ? 1000 : 0);
  if (active) counts.active = active;
  if (items.length === 0) return null;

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
      className={`glass flex flex-col rounded-(--radius-panel) px-4 pt-3 pb-2 ${className}`}
    >
      <div className="mb-1.5 flex items-center gap-2.5">
        <h2 id="transfers-title" className="text-[13px] font-semibold">
          Transfers
        </h2>
        <span className="text-xs text-(--muted)">{summary || "All done"}</span>
        {unfinished > 0 && <Estimate items={items} speed={speed} />}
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
      <Rows items={items} serverName={serverName} onPause={onPause} onCancel={onCancel} onResume={onResume} />
    </section>
  );
}

/** The largest `value` of the last `holdMs`, or `value` itself when `holdMs` is 0. */
function useHeldMaximum(value: number, holdMs: number): number {
  const held = useRef({ value, until: 0 });
  const now = performance.now();
  if (holdMs === 0 || value >= held.current.value || now > held.current.until) {
    held.current = { value, until: now + holdMs };
  }
  return held.current.value;
}

/** How long the waiting and running transfers still take, updated every second even while no data arrives. */
function Estimate({ items, speed }: Pick<Props, "items" | "speed">) {
  const [, tick] = useReducer((count: number) => count + 1, 0);
  useEffect(() => {
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  }, []);

  const perSecond = speed();
  const { bytes, seconds } = estimate(items, perSecond);
  let text: string;
  if (bytes !== null && perSecond && seconds !== null) {
    text = `${formatDuration(seconds)} left (${formatSize(bytes)} at ${formatSize(perSecond)}/s)`;
  } else if (bytes !== null) {
    text = `${formatSize(bytes)} left`;
  } else if (perSecond) {
    text = `${formatSize(perSecond)}/s`;
  } else {
    return null;
  }
  return <span className="truncate text-xs text-(--muted)">· {text}</span>;
}

/** Renders only the rows in view: a download of a large folder lists tens of thousands of files. */
function Rows({ items, serverName, onPause, onCancel, onResume }: Omit<Props, HeaderProps>) {
  const list = useRef<HTMLUListElement>(null);
  const rows = useVirtualRows(list, items.length, ROW_HEIGHT);

  return (
    <ul ref={list} className="min-h-0 flex-1 overflow-y-auto">
      <li role="presentation" style={{ height: rows.before }} />
      {items.slice(rows.first, rows.last).map((item) => (
        <TransferRow
          key={item.key}
          item={item}
          server={serverName(item.connectionId)}
          onPause={onPause}
          onCancel={onCancel}
          onResume={onResume}
        />
      ))}
      <li role="presentation" style={{ height: rows.after }} />
    </ul>
  );
}

function TransferRow({
  item,
  server,
  onPause,
  onCancel,
  onResume,
}: Omit<Props, HeaderProps | "items" | "serverName"> & { item: TransferItem; server: string }) {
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
    <li className="grid h-[44px] grid-cols-[22px_minmax(0,240px)_minmax(0,1fr)_76px_22px] items-center gap-3 text-xs">
      <span
        role="img"
        aria-label={item.direction === "upload" ? "Upload" : "Download"}
        className={`text-center text-sm ${tone}`}
      >
        {item.status === "failed" ? "!" : item.status === "done" ? "✓" : item.direction === "upload" ? "↑" : "↓"}
      </span>
      <span className="flex min-w-0 flex-col" title={item.direction === "upload" ? item.remote : item.local}>
        <span className="truncate font-medium">{item.name}</span>
        {/* Transfers of every server share the list, so each names where it goes to or comes from. */}
        <span className="truncate text-[11px] text-(--muted)">
          {server} · {remoteParent(item.remote)}
        </span>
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
          className="grid size-[22px] place-items-center rounded-(--radius-control) text-(--muted) hover:bg-(--hover) hover:text-(--danger)"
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
      return item.total === null ? "Waiting…" : `Waiting · ${formatSize(item.total)}`;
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
