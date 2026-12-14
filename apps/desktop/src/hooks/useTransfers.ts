import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Direction, type TransferUpdate } from "../lib/api";
import { Throughput } from "../lib/throughput";

export type TransferStatus = "queued" | "active" | "done" | "skipped" | "failed" | "paused" | "cancelled";

export interface TransferItem {
  key: string;
  sessionId: number;
  id: number;
  direction: Direction;
  name: string;
  local: string;
  remote: string;
  status: TransferStatus;
  transferred: number;
  /** The size the listing showed while queued, then the one the transfer found. */
  total: number | null;
  /** Bytes per second over the last few seconds, while active. */
  speed: number | null;
  error?: string;
  /** Only while active: 50,000 finished transfers should not keep their samples. */
  throughput?: Throughput;
}

const keyOf = (update: { sessionId: number; id: number }) => `${update.sessionId}:${update.id}`;

/**
 * The transfer list of one connection, built from the backend's `transfers` events.
 * `onFinished` gets the transfers that finished in each batch of updates.
 */
export function useTransfers(sessionId: number, onFinished: (items: TransferItem[]) => void) {
  const [items, setItems] = useState<TransferItem[]>([]);
  // Updated synchronously, so consecutive batches build on each other.
  const itemsRef = useRef<TransferItem[]>([]);
  // Where each transfer sits in `itemsRef`, so an update for one of 50,000 transfers needs no search.
  const positionsRef = useRef(new Map<string, number>());
  const onFinishedRef = useRef(onFinished);
  onFinishedRef.current = onFinished;
  // All transfers of the connection together, so the gaps between small files count as well.
  const throughputRef = useRef(new Throughput());
  const movedRef = useRef(0);

  /** Pass `positions` only when every item kept its place. */
  const commit = useCallback((next: TransferItem[], positions?: Map<string, number>) => {
    itemsRef.current = next;
    positionsRef.current = positions ?? new Map(next.map((item, position) => [item.key, position]));
    setItems(next);
  }, []);

  useEffect(() => {
    const unlisten = api.onTransfers((updates) => {
      const now = performance.now();
      const next = itemsRef.current.slice();
      const positions = positionsRef.current;
      const finished: TransferItem[] = [];
      for (const update of updates) {
        if (update.sessionId !== sessionId) continue;
        const key = keyOf(update);
        if (update.type === "queued") {
          positions.set(key, next.length);
          next.push(queuedItem(key, update));
          continue;
        }
        const position = positions.get(key);
        if (position === undefined) continue;
        const before = next[position];
        next[position] = applyUpdate(before, update, now);
        if (update.type !== "started") movedRef.current += Math.max(0, next[position].transferred - before.transferred);
        if (update.type === "finished") finished.push(next[position]);
      }
      throughputRef.current.record(now, movedRef.current);
      commit(next, positions);
      if (finished.length > 0) onFinishedRef.current(finished);
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [sessionId, commit]);

  return {
    items,
    /** Bytes per second of all transfers together, measured up to now. */
    speed: () => throughputRef.current.perSecond(performance.now()),
    pause: (item: TransferItem) => void api.pauseTransfer(item.sessionId, item.id),
    cancel: (item: TransferItem) => void api.cancelTransfer(item.sessionId, item.id),
    /** Stops every waiting, running and paused transfer of this connection. */
    cancelAll: () => void api.cancelAllTransfers(sessionId),
    pauseAll: () => void api.pauseAllTransfers(sessionId),
    resumeAll: () => void api.resumeAllTransfers(sessionId),
    /**
     * A paused transfer goes back to its place in the queue. A failed or cancelled one is queued again and
     * reappears at the end of the list. Both continue where they stopped.
     */
    resume: (item: TransferItem) => {
      if (item.status === "paused") {
        void api.resumeTransfer(item.sessionId, item.id);
        return;
      }
      commit(itemsRef.current.filter((candidate) => candidate.key !== item.key));
      api
        .retryTransfer(item.sessionId, {
          direction: item.direction,
          local: item.local,
          remote: item.remote,
          size: item.total,
        })
        .catch((caught) => commit([...itemsRef.current, { ...item, status: "failed", error: String(caught) }]));
    },
    clearFinished: () => commit(itemsRef.current.filter((item) => !isFinished(item.status))),
  };
}

/** Paused transfers are not finished: the backend keeps them until they are resumed or cancelled. */
const isFinished = (status: TransferStatus) => status !== "queued" && status !== "active" && status !== "paused";

function queuedItem(key: string, update: Extract<TransferUpdate, { type: "queued" }>): TransferItem {
  const { sessionId, id, direction, name, local, remote, size } = update;
  return {
    key,
    sessionId,
    id,
    direction,
    name,
    local,
    remote,
    status: "queued",
    transferred: 0,
    total: size,
    speed: null,
  };
}

function applyUpdate(item: TransferItem, update: TransferUpdate, now: number): TransferItem {
  switch (update.type) {
    case "started": {
      const throughput = new Throughput();
      throughput.record(now, update.offset);
      return {
        ...item,
        status: "active",
        transferred: update.offset,
        total: update.total ?? item.total,
        throughput,
      };
    }
    case "progress": {
      item.throughput?.record(now, update.transferred);
      return {
        ...item,
        transferred: update.transferred,
        total: update.total ?? item.total,
        speed: item.throughput?.perSecond(now) ?? null,
      };
    }
    case "finished":
      return { ...item, status: "done", transferred: update.transferred, speed: null, throughput: undefined };
    case "skipped":
      return { ...item, status: "skipped" };
    case "failed":
      return { ...item, status: "failed", error: update.error.message, speed: null, throughput: undefined };
    case "cancelled":
      return { ...item, status: "cancelled", speed: null, throughput: undefined };
    case "paused":
      return {
        ...item,
        status: "paused",
        transferred: update.transferred ?? item.transferred,
        speed: null,
        throughput: undefined,
      };
    case "resumed":
      return { ...item, status: "queued" };
    default:
      return item;
  }
}
