//! Moves files between the local disk and a [`Backend`].
//!
//! [`Transfers`] is a queue per connection: transfers start in the order they
//! were added, at most `concurrency` at a time, and report their progress as
//! [`TransferEvent`]s. Interrupted transfers can be resumed. [`Limits`] cap
//! their bandwidth.

mod job;
mod rate;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use transferry_core::{Backend, Error, RemotePath};

pub use rate::RateLimit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TransferId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transfer {
    Upload { local: PathBuf, remote: RemotePath },
    Download { remote: RemotePath, local: PathBuf },
}

/// What to do when the destination already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    Overwrite,
    Skip,
    /// Continue where an interrupted transfer stopped, assuming the existing
    /// data is the start of the source. Falls back to overwriting when the
    /// destination is larger than the source or the backend cannot resume.
    Resume,
}

#[derive(Debug)]
pub enum TransferEvent {
    /// Always the first event of a transfer, sent before it can start.
    /// `size` is the one given to [`Transfers::enqueue`].
    Queued {
        id: TransferId,
        transfer: Transfer,
        size: Option<u64>,
    },
    /// `offset` is where the transfer starts; above zero means it resumed.
    Started {
        id: TransferId,
        offset: u64,
        total: Option<u64>,
    },
    /// Sent at most every 100 ms while data is flowing.
    Progress {
        id: TransferId,
        transferred: u64,
        total: Option<u64>,
    },
    Finished {
        id: TransferId,
        transferred: u64,
    },
    Skipped {
        id: TransferId,
    },
    Failed {
        id: TransferId,
        error: Error,
    },
    Cancelled {
        id: TransferId,
    },
}

impl TransferEvent {
    pub fn id(&self) -> TransferId {
        match self {
            Self::Queued { id, .. }
            | Self::Started { id, .. }
            | Self::Progress { id, .. }
            | Self::Finished { id, .. }
            | Self::Skipped { id }
            | Self::Failed { id, .. }
            | Self::Cancelled { id } => *id,
        }
    }

    /// Whether this is the last event of its transfer.
    pub fn is_final(&self) -> bool {
        !matches!(self, Self::Queued { .. } | Self::Started { .. } | Self::Progress { .. })
    }
}

/// Bandwidth caps for downloads and uploads. Clones share their budgets, so
/// one `Limits` given to several queues limits them together.
#[derive(Debug, Clone, Default)]
pub struct Limits {
    pub download: RateLimit,
    pub upload: RateLimit,
}

/// The transfer queue of one connection.
///
/// Dropping it does not stop transfers that were already added.
pub struct Transfers {
    shared: Arc<Shared>,
}

struct Shared {
    backend: Arc<dyn Backend>,
    limits: Limits,
    events: mpsc::UnboundedSender<TransferEvent>,
    next_id: AtomicU64,
    queue: Mutex<Queue>,
}

struct Queue {
    waiting: VecDeque<Job>,
    running: HashMap<TransferId, CancellationToken>,
    idle_workers: usize,
}

pub(crate) struct Job {
    pub id: TransferId,
    pub transfer: Transfer,
    pub on_conflict: OnConflict,
}

impl Transfers {
    /// Creates a queue that runs at most `concurrency` transfers at once
    /// (at least one), together with the receiver of their events.
    pub fn new(backend: Arc<dyn Backend>, concurrency: usize) -> (Self, mpsc::UnboundedReceiver<TransferEvent>) {
        Self::with_limits(backend, concurrency, Limits::default())
    }

    /// Like [`Transfers::new`], with downloads and uploads capped by `limits`.
    pub fn with_limits(
        backend: Arc<dyn Backend>,
        concurrency: usize,
        limits: Limits,
    ) -> (Self, mpsc::UnboundedReceiver<TransferEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            backend,
            limits,
            events,
            next_id: AtomicU64::new(1),
            queue: Mutex::new(Queue {
                waiting: VecDeque::new(),
                running: HashMap::new(),
                idle_workers: concurrency.max(1),
            }),
        });
        (Self { shared }, receiver)
    }

    /// Adds a transfer to the end of the queue. Must be called from within a
    /// Tokio runtime.
    ///
    /// `size` is what the caller expects the source to hold, e.g. from a
    /// directory listing. It is only passed on in [`TransferEvent::Queued`], so
    /// the time a queue needs can be estimated before each transfer starts.
    pub fn enqueue(&self, transfer: Transfer, on_conflict: OnConflict, size: Option<u64>) -> TransferId {
        let id = TransferId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        let mut queue = self.shared.lock();
        // Sent while holding the lock, so no worker can report `Started` first.
        self.shared.emit(TransferEvent::Queued {
            id,
            transfer: transfer.clone(),
            size,
        });
        queue.waiting.push_back(Job {
            id,
            transfer,
            on_conflict,
        });
        if queue.idle_workers > 0 {
            queue.idle_workers -= 1;
            tokio::spawn(work(self.shared.clone()));
        }
        id
    }

    /// Cancels a waiting or running transfer. A partially written destination
    /// is kept, so the transfer can be resumed later.
    pub fn cancel(&self, id: TransferId) {
        let mut queue = self.shared.lock();
        if let Some(position) = queue.waiting.iter().position(|job| job.id == id) {
            queue.waiting.remove(position);
            drop(queue);
            self.shared.emit(TransferEvent::Cancelled { id });
        } else if let Some(token) = queue.running.get(&id) {
            token.cancel();
        }
    }

    /// Cancels every waiting and running transfer, e.g. before disconnecting.
    pub fn cancel_all(&self) {
        let mut queue = self.shared.lock();
        let waiting: Vec<Job> = queue.waiting.drain(..).collect();
        for token in queue.running.values() {
            token.cancel();
        }
        drop(queue);
        for job in waiting {
            self.shared.emit(TransferEvent::Cancelled { id: job.id });
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().expect("transfer queue lock poisoned")
    }

    fn emit(&self, event: TransferEvent) {
        // Nobody listening is fine: the transfers still run to completion.
        let _ = self.events.send(event);
    }

    /// Takes the next waiting job, or retires the calling worker if there is none.
    fn next_job(&self) -> Option<(Job, CancellationToken)> {
        let mut queue = self.lock();
        let Some(job) = queue.waiting.pop_front() else {
            queue.idle_workers += 1;
            return None;
        };
        let token = CancellationToken::new();
        queue.running.insert(job.id, token.clone());
        Some((job, token))
    }
}

async fn work(shared: Arc<Shared>) {
    while let Some((job, cancelled)) = shared.next_job() {
        let id = job.id;
        let event = tokio::select! {
            biased;
            () = cancelled.cancelled() => TransferEvent::Cancelled { id },
            result = job::run(shared.backend.as_ref(), &job, &shared.limits, |event| shared.emit(event)) => match result {
                Ok(job::Outcome::Finished { transferred }) => TransferEvent::Finished { id, transferred },
                Ok(job::Outcome::Skipped) => TransferEvent::Skipped { id },
                Err(error) => TransferEvent::Failed { id, error },
            },
        };
        shared.lock().running.remove(&id);
        shared.emit(event);
    }
}
