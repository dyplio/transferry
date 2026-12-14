use std::num::NonZeroU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::{Instant, sleep_until};

/// A cap on the bytes per second of all transfers that share it.
///
/// Clones share one budget, so a limit given to the queues of several
/// connections holds for all of them together. It can be changed while
/// transfers are running.
#[derive(Debug, Clone, Default)]
pub struct RateLimit(Arc<Mutex<Budget>>);

#[derive(Debug, Default)]
struct Budget {
    bytes_per_second: Option<NonZeroU64>,
    /// When everything taken so far has been sent at the current rate.
    caught_up: Option<Instant>,
}

impl RateLimit {
    /// `None` is unlimited.
    pub fn new(bytes_per_second: Option<NonZeroU64>) -> Self {
        let limit = Self::default();
        limit.set(bytes_per_second);
        limit
    }

    pub fn set(&self, bytes_per_second: Option<NonZeroU64>) {
        let mut budget = self.lock();
        budget.bytes_per_second = bytes_per_second;
        // What was taken at the old rate does not delay anything at the new one.
        budget.caught_up = None;
    }

    pub fn bytes_per_second(&self) -> Option<NonZeroU64> {
        self.lock().bytes_per_second
    }

    /// How many bytes to move at once: about a tenth of a second's worth, so
    /// progress stays smooth and a changed limit applies quickly.
    pub(crate) fn chunk_size(&self, max: usize) -> usize {
        match self.bytes_per_second() {
            None => max,
            Some(rate) => usize::try_from(rate.get() / 10).unwrap_or(max).clamp(1024, max),
        }
    }

    /// Waits until `bytes` that were just moved fit into the limit.
    pub(crate) async fn take(&self, bytes: usize) {
        let until = {
            let mut budget = self.lock();
            let Some(rate) = budget.bytes_per_second else {
                return;
            };
            let duration = Duration::from_secs_f64(bytes as f64 / rate.get() as f64);
            // Moving the bytes took time too, up to `duration` of it counts. Longer
            // pauses are not saved up, so at most one chunk goes out at full speed.
            let now = Instant::now();
            let earliest = now.checked_sub(duration).unwrap_or(now);
            let start = budget.caught_up.map_or(earliest, |at| at.max(earliest));
            let until = start + duration;
            budget.caught_up = Some(until);
            until
        };
        sleep_until(until).await;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Budget> {
        self.0.lock().expect("rate limit lock poisoned")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(bytes_per_second: u64) -> Option<NonZeroU64> {
        NonZeroU64::new(bytes_per_second)
    }

    #[tokio::test(start_paused = true)]
    async fn paces_transfers_that_share_a_limit() {
        let limit = RateLimit::new(rate(1000));
        let started = Instant::now();
        let other = limit.clone();
        let first = tokio::spawn(async move {
            for _ in 0..4 {
                other.take(250).await;
            }
        });
        for _ in 0..4 {
            limit.take(250).await;
        }
        first.await.unwrap();
        // The first quarter second counts as spent moving the first chunk.
        assert_eq!(started.elapsed(), Duration::from_millis(1750));
    }

    #[tokio::test(start_paused = true)]
    async fn does_not_save_up_idle_time() {
        let limit = RateLimit::new(rate(1000));
        tokio::time::sleep(Duration::from_secs(10)).await;
        let started = Instant::now();
        limit.take(500).await;
        limit.take(500).await;
        limit.take(500).await;
        assert_eq!(started.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_limit_applies_at_once() {
        let limit = RateLimit::new(rate(10));
        limit.take(1000).await;
        let slow = limit.clone();
        let waiting = tokio::spawn(async move { slow.take(1000).await });
        tokio::task::yield_now().await;

        limit.set(rate(1000));
        let started = Instant::now();
        limit.take(500).await;
        limit.take(500).await;
        assert_eq!(started.elapsed(), Duration::from_millis(500));
        waiting.abort();
    }

    #[test]
    fn moves_a_tenth_of_a_second_at_once() {
        assert_eq!(RateLimit::default().chunk_size(256 * 1024), 256 * 1024);
        assert_eq!(RateLimit::new(rate(1_000_000)).chunk_size(256 * 1024), 100_000);
        assert_eq!(RateLimit::new(rate(100)).chunk_size(256 * 1024), 1024);
        assert_eq!(RateLimit::new(rate(100_000_000)).chunk_size(256 * 1024), 256 * 1024);
    }
}
