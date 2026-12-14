import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Direction, type TransferUpdate } from "../lib/api";
import { Throughput } from "../lib/throughput";

export type TransferStatus = "queued" | "active" | "done" | "skipped" | "failed" | "paused" | "cancelled";

export interface TransferItem {
  key: string;
  /** Transfers belong to the connection, which all of its tabs share. */
  connectionId: number;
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

const keyOf = (update: { connectionId: number; id: number }) => `${update.connectionId}:${update.id}`;

type FinishedListener = (items: TransferItem[]) => void;
const finishedListeners = new Set<{ current: FinishedListener }>();

/** Calls `listener` with the transfers that finished in each batch of updates, of every connection. */
export function useFinishedTransfers(listener: FinishedListener) {
  const ref = useRef(listener);
  ref.current = listener;
  useEffect(() => {
    finishedListeners.add(ref);
    return () => {
      finishedListeners.delete(ref);
    };
  }, []);
}

/** The transfers of every connection in one list, built from the backend's `transfers` events. */
export function useTransfers() {
  const [items, setItems] = useState<TransferItem[]>([]);
  // Updated synchronously, so consecutive batches build on each other.
  const itemsRef = useRef<TransferItem[]>([]);
  // Where each transfer sits in `itemsRef`, so an update for one of 50,000 transfers needs no search.
  const positionsRef = useRef(new Map<string, number>());
  // All transfers together, so the gaps between small files count as well.
  const throughputRef = useRef(new Throughput());
  const movedRef = useRef(0);

  /** Pass `positions` only when every item kept its place. */
  const commit = useCallback((next: TransferItem[], positions?: Map<string, number>) => {
    itemsRef.current = next;
    positionsRef.current = positions ?? new Map(next.map((item, position) => [item.key, position]));
    setItems(next);
  }, []);

  /** Runs `command` once for each connection that still has a waiting, running or paused transfer. */
  const forEachConnection = (command: (connectionId: number) => Promise<void>) => {
    const unfinished = itemsRef.current.filter((item) => !isFinished(item.status));
    for (const connectionId of new Set(unfinished.map((item) => item.connectionId))) void command(connectionId);
  };

  useEffect(() => {
    const unlisten = api.onTransfers((updates) => {
      const now = performance.now();
      const next = itemsRef.current.slice();
      const positions = positionsRef.current;
      const finished: TransferItem[] = [];
      for (const update of updates) {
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
      if (finished.length > 0) for (const listener of finishedListeners) listener.current(finished);
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [commit]);

  return {
    items,
    /** Bytes per second of all transfers together, measured up to now. */
    speed: () => throughputRef.current.perSecond(performance.now()),
    pause: (item: TransferItem) => void api.pauseTransfer(item.connectionId, item.id),
    cancel: (item: TransferItem) => void api.cancelTransfer(item.connectionId, item.id),
    /** Stops every waiting, running and paused transfer. */
    cancelAll: () => forEachConnection(api.cancelAllTransfers),
    pauseAll: () => forEachConnection(api.pauseAllTransfers),
    resumeAll: () => forEachConnection(api.resumeAllTransfers),
    /**
     * A paused transfer goes back to its place in the queue. A failed or cancelled one is queued again and
     * reappears at the end of the list. Both continue where they stopped.
     */
    resume: (item: TransferItem) => {
      if (item.status === "paused") {
        void api.resumeTransfer(item.connectionId, item.id);
        return;
      }
      commit(itemsRef.current.filter((candidate) => candidate.key !== item.key));
      api
        .retryTransfer(item.connectionId, {
          direction: item.direction,
          local: item.local,
          remote: item.remote,
          size: item.total,
        })
        .catch((caught) => commit([...itemsRef.current, { ...item, status: "failed", error: String(caught) }]));
    },
    clearFinished: () => commit(itemsRef.current.filter((item) => !isFinished(item.status))),
    /** How many transfers of the connection are waiting, running or paused. */
    unfinished: (connectionId: number) =>
      itemsRef.current.filter((item) => item.connectionId === connectionId && !isFinished(item.status)).length,
    /** Drops the transfers of a closed connection: the backend has cancelled them, and they cannot be resumed. */
    forget: (connectionId: number) => commit(itemsRef.current.filter((item) => item.connectionId !== connectionId)),
  };
}

/** Paused transfers are not finished: the backend keeps them until they are resumed or cancelled. */
const isFinished = (status: TransferStatus) => status !== "queued" && status !== "active" && status !== "paused";

function queuedItem(key: string, update: Extract<TransferUpdate, { type: "queued" }>): TransferItem {
  const { connectionId, id, direction, name, local, remote, size } = update;
  return {
    key,
    connectionId,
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
