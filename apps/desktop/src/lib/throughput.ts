/**
 * Bytes per second over the last few seconds of a growing byte count. A window instead of
 * the rate of each 100 ms batch keeps the speed and the remaining time from jumping around.
 */
export class Throughput {
  private samples: { time: number; bytes: number }[] = [];

  constructor(private readonly window = 5000) {}

  /** `bytes` is the running total; `time` comes from `performance.now()`. */
  record(time: number, bytes: number) {
    const last = this.samples.at(-1);
    // After a pause longer than the window, what came before says nothing about the speed now.
    if (last && time - last.time > this.window) this.samples = [];
    this.samples.push({ time, bytes });
    // Keeps the last sample from before the window, so the window is always covered in full.
    const start = time - this.window;
    let outdated = 0;
    while (outdated + 1 < this.samples.length && this.samples[outdated + 1].time <= start) outdated++;
    if (outdated > 0) this.samples.splice(0, outdated);
  }

  /**
   * Measured up to `now`, so the speed drops while nothing arrives. `null` until a second
   * has been measured: the first moments of a transfer are mostly setup.
   */
  perSecond(now: number): number | null {
    const first = this.samples[0];
    const last = this.samples.at(-1);
    if (!first || !last || now - first.time < 1000) return null;
    return ((last.bytes - first.bytes) * 1000) / (now - first.time);
  }
}

interface Progress {
  status: string;
  transferred: number;
  total: number | null;
  /** Bytes per second of this transfer alone, while active. */
  speed: number | null;
}

export interface Estimate {
  /** Bytes still to move for the waiting and running transfers, `null` while a size is unknown. */
  bytes: number | null;
  seconds: number | null;
}

/**
 * The remaining time at the speed of all transfers together, `perSecond`. A large file that is
 * slower on its own than the rest together sets the end, so it is never earlier than that file's.
 */
export function estimate(items: Progress[], perSecond: number | null): Estimate {
  let bytes: number | null = 0;
  let longest = 0;
  for (const item of items) {
    if (item.status !== "active" && item.status !== "queued") continue;
    const left = item.total === null ? null : Math.max(0, item.total - item.transferred);
    if (left === null) bytes = null;
    else if (bytes !== null) bytes += left;
    if (left !== null && item.status === "active" && item.speed) longest = Math.max(longest, left / item.speed);
  }
  const seconds = bytes !== null && perSecond ? Math.max(bytes / perSecond, longest) : null;
  return { bytes, seconds };
}
