import { type RefObject, useEffect, useState } from "react";
import { usePersistentState } from "../hooks/usePersistentState";
import type { useTransfers } from "../hooks/useTransfers";
import type { ActivityEntry } from "../lib/api";
import { ActivityLog } from "./ActivityLog";
import { Splitter } from "./Splitter";
import { TransferList } from "./TransferList";

const DEFAULT_HEIGHT = 210;
const MIN_HEIGHT = 96;
/** Toolbar, path row and a few rows of files stay visible above the panel. */
const MIN_FILES_HEIGHT = 280;

interface Props {
  /** The column the panel shares with the files, which limits how tall it can get. */
  containerRef: RefObject<HTMLElement | null>;
  transfers: ReturnType<typeof useTransfers>;
  /** The name of the server each connection is open to. */
  serverName: (connectionId: number) => string;
  activity: ActivityEntry[] | null;
  onClearActivity: () => void;
  onCloseActivity: () => void;
}

/** The transfers of every connection and the activity log, side by side below the files when both are shown. */
export function BottomPanel({
  containerRef,
  transfers,
  serverName,
  activity,
  onClearActivity,
  onCloseActivity,
}: Props) {
  const [height, setHeight] = usePersistentState("layout.bottomPanelHeight", DEFAULT_HEIGHT);
  // The limit depends on the window height, so re-render when it changes.
  const [, setWindowHeight] = useState(window.innerHeight);
  useEffect(() => {
    const measure = () => setWindowHeight(window.innerHeight);
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, []);

  if (transfers.items.length === 0 && !activity) return null;
  const max = Math.max(MIN_HEIGHT, (containerRef.current?.clientHeight ?? 600) - MIN_FILES_HEIGHT);

  return (
    <>
      <Splitter
        orientation="horizontal"
        label="Resize transfers and activity"
        // Dragging down shrinks the panel below.
        value={Math.min(height, max)}
        min={MIN_HEIGHT}
        max={max}
        step={24}
        perPixel={() => -1}
        onChange={setHeight}
        onReset={() => setHeight(DEFAULT_HEIGHT)}
        className="-my-2.5 h-2.5"
      />
      <div className="flex shrink-0 gap-(--gap)" style={{ height: Math.min(height, max) }}>
        <TransferList
          className="min-w-0 flex-1"
          items={transfers.items}
          serverName={serverName}
          speed={transfers.speed}
          onPause={transfers.pause}
          onCancel={transfers.cancel}
          onResume={transfers.resume}
          onCancelAll={transfers.cancelAll}
          onPauseAll={transfers.pauseAll}
          onResumeAll={transfers.resumeAll}
          onClearFinished={transfers.clearFinished}
        />
        {activity && (
          <ActivityLog
            entries={activity}
            onClear={onClearActivity}
            onClose={onCloseActivity}
            className="min-w-0 flex-1"
          />
        )}
      </div>
    </>
  );
}
