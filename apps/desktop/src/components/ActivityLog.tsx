import { memo, useLayoutEffect, useRef, useState } from "react";
import type { ActivityEntry, ActivityLevel } from "../lib/api";
import { formatSize } from "../lib/format";
import { CloseIcon } from "./Icons";

interface Props {
  entries: ActivityEntry[];
  onClear: () => void;
  onClose?: () => void;
  className?: string;
}

type Filter = "all" | "problems";

const markers: Record<ActivityLevel, { symbol: string; label: string; tone: string }> = {
  info: { symbol: "•", label: "Info", tone: "text-(--muted)" },
  success: { symbol: "✓", label: "Success", tone: "text-(--success)" },
  warning: { symbol: "!", label: "Warning", tone: "text-(--warning)" },
  error: { symbol: "✕", label: "Error", tone: "text-(--danger)" },
};

/** Distance from the bottom that still counts as following new entries. */
const FOLLOW_SLACK = 24;

/** A chronological log of connections, listings, transfers and errors. Fits any container. */
export function ActivityLog({ entries, onClear, onClose, className = "" }: Props) {
  const [filter, setFilter] = useState<Filter>("all");
  const list = useRef<HTMLOListElement>(null);
  const following = useRef(true);

  const problems = entries.filter((entry) => entry.level === "error" || entry.level === "warning");
  const shown = filter === "all" ? entries : problems;
  const lastId = shown.at(-1)?.id;

  // Stay at the newest entry unless the user scrolled up to read older ones.
  // biome-ignore lint/correctness/useExhaustiveDependencies: runs when a new entry arrives or the filter changes.
  useLayoutEffect(() => {
    const element = list.current;
    if (element && following.current) element.scrollTop = element.scrollHeight;
  }, [lastId, filter]);

  return (
    <section
      aria-labelledby="activity-title"
      className={`glass flex min-h-0 flex-col rounded-(--radius-panel) pt-3 pb-2 ${className}`}
    >
      <div className="mb-1.5 flex items-center gap-2.5 px-4">
        <h2 id="activity-title" className="text-[13px] font-semibold">
          Activity
        </h2>
        <fieldset aria-label="Show" className="flex rounded-(--radius-control) bg-(--hover) p-0.5 text-xs">
          {(["all", "problems"] as const).map((value) => (
            <button
              key={value}
              type="button"
              aria-pressed={filter === value}
              onClick={() => setFilter(value)}
              className={`h-[22px] rounded-(--radius-control) px-2.5 ${filter === value ? "bg-(--glass-bg) font-medium shadow-sm" : "text-(--muted)"}`}
            >
              {value === "all" ? "All" : `Problems${problems.length > 0 ? ` (${problems.length})` : ""}`}
            </button>
          ))}
        </fieldset>
        <span className="flex-1" />
        {entries.length > 0 && (
          <button type="button" onClick={onClear} className="pill h-[26px] text-xs text-(--accent) hover:bg-(--hover)">
            Clear
          </button>
        )}
        {onClose && (
          <button
            type="button"
            aria-label="Hide activity"
            title="Hide activity"
            onClick={onClose}
            className="pill h-[26px] w-[26px] justify-center p-0 text-(--muted) hover:bg-(--hover)"
          >
            <CloseIcon size={14} />
          </button>
        )}
      </div>
      {shown.length === 0 ? (
        <p className="px-4 py-3 text-xs text-(--muted)">
          {filter === "all" ? "Nothing has happened yet." : "No problems so far."}
        </p>
      ) : (
        <ol
          ref={list}
          aria-label="Activity log"
          onScroll={(event) => {
            const element = event.currentTarget;
            following.current = element.scrollHeight - element.scrollTop - element.clientHeight < FOLLOW_SLACK;
          }}
          className="min-h-0 flex-1 overflow-y-auto px-4 font-mono text-[11.5px] leading-[18px] select-text"
        >
          {shown.map((entry) => (
            <ActivityRow key={entry.id} entry={entry} />
          ))}
        </ol>
      )}
    </section>
  );
}

// Entries never change, so a new one re-renders only its own row.
const ActivityRow = memo(function ActivityRow({ entry }: { entry: ActivityEntry }) {
  const marker = markers[entry.level];
  const extra = [entry.bytes !== undefined ? formatSize(entry.bytes) : null, entry.detail].filter(Boolean).join(" ");

  return (
    <li className="grid grid-cols-[64px_14px_minmax(0,1fr)] gap-x-2 py-px">
      <time dateTime={new Date(entry.time).toISOString()} className="text-(--faint) tabular-nums">
        {formatTime(entry.time)}
      </time>
      <span role="img" aria-label={marker.label} className={`text-center ${marker.tone}`}>
        {marker.symbol}
      </span>
      <span className="wrap-anywhere">
        {entry.connection && <span className="text-(--muted)">{entry.connection} </span>}
        <span className={entry.level === "error" ? "text-(--danger)" : ""}>{entry.message}</span>
        {extra && <span className="text-(--muted)"> · {extra}</span>}
      </span>
    </li>
  );
});

function formatTime(milliseconds: number): string {
  return new Date(milliseconds).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}
