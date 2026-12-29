import { useEffect, useRef } from "react";
import { plural } from "../lib/format";

export interface PendingConflict {
  names: string[];
  destination: string;
  resolve: (choice: "overwrite" | "skip" | null) => void;
}

const SHOWN_NAMES = 5;

/** Asks what to do with files that already exist where a transfer would write. */
export function ConflictDialog({ conflict }: { conflict: PendingConflict }) {
  const { names, destination, resolve } = conflict;
  // "Skip" loses nothing, so it is the default for Enter.
  const skipRef = useRef<HTMLButtonElement>(null);
  useEffect(() => skipRef.current?.focus(), []);

  return (
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="conflict-title"
        aria-describedby="conflict-description"
        onKeyDown={(event) => event.key === "Escape" && resolve(null)}
        className="card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px]"
      >
        <h2 id="conflict-title" className="text-[17px] font-semibold">
          {names.length === 1 ? `Replace “${names[0]}”?` : `Replace ${plural(names.length, "existing file")}?`}
        </h2>
        <p id="conflict-description" className="text-[13px] leading-normal text-(--muted)">
          {names.length === 1 ? "A file with this name" : "Files with these names"} already{" "}
          {names.length === 1 ? "exists" : "exist"} in <strong className="text-(--text)">{destination}</strong>.
        </p>
        {names.length > 1 && (
          <ul className="rounded-(--radius-item) bg-(--hover) px-3 py-2 text-xs">
            {names.slice(0, SHOWN_NAMES).map((name) => (
              <li key={name} className="truncate">
                {name}
              </li>
            ))}
            {names.length > SHOWN_NAMES && (
              <li className="text-(--muted)">and {plural(names.length - SHOWN_NAMES, "more file")}</li>
            )}
          </ul>
        )}
        <div className="mt-1 flex justify-end gap-2">
          <button type="button" onClick={() => resolve(null)} className="pill h-[30px] hover:bg-(--hover)">
            Cancel
          </button>
          <button
            ref={skipRef}
            type="button"
            onClick={() => resolve("skip")}
            className="pill h-[30px] bg-(--hover) hover:bg-(--line)"
          >
            {names.length === 1 ? "Skip" : "Skip existing"}
          </button>
          <button
            type="button"
            onClick={() => resolve("overwrite")}
            className="pill h-[30px] bg-(--accent) text-(--on-accent) hover:bg-(--accent-hover)"
          >
            Replace
          </button>
        </div>
      </div>
    </div>
  );
}
