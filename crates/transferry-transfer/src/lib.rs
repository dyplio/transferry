//! Moves files between the local disk and a [`Backend`].
//!
//! [`Transfers`] is a queue per connection: transfers start in the order they
//! were added, at most `concurrency` at a time, and report their progress as
//! [`TransferEvent`]s. Transfers can be paused and resumed, interrupted ones
//! continue where they stopped. [`Limits`] cap their bandwidth.

mod job;
mod rate;

use std::collections::{BTreeMap, HashMap, VecDeque};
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
    /// Stopped by [`Transfers::pause`] until [`Transfers::resume`]. A running
    /// transfer reports the bytes at its destination, a waiting one `None`.
    Paused {
        id: TransferId,
        transferred: Option<u64>,
    },
    /// A paused transfer waits for its turn again, back at its old place in
    /// the queue. It sends `Started` once it runs.
    Resumed {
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
            | Self::Cancelled { id }
            | Self::Paused { id, .. }
            | Self::Resumed { id } => *id,
        }
    }

    /// Whether this is the last event of its transfer.
    pub fn is_final(&self) -> bool {
        !matches!(
            self,
            Self::Queued { .. }
                | Self::Started { .. }
                | Self::Progress { .. }
                | Self::Paused { .. }
                | Self::Resumed { .. }
        )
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
    /// In the order of their ids, which is the order they were added in.
    waiting: VecDeque<Job>,
    running: HashMap<TransferId, Control>,
    paused: BTreeMap<TransferId, Job>,
    idle_workers: usize,
}

/// How to stop a running transfer.
#[derive(Clone)]
struct Control {
    cancel: CancellationToken,
    pause: CancellationToken,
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
                paused: BTreeMap::new(),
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
        self.shared.start_workers(&mut queue);
        id
    }

    /// Pauses a waiting or running transfer. A running one stops after the
    /// chunk it is moving and closes its destination, which then holds a
    /// clean start of the source to resume from. Its slot goes to the next
    /// waiting transfer.
    pub fn pause(&self, id: TransferId) {
        let mut queue = self.shared.lock();
        if let Some(position) = queue.waiting.iter().position(|job| job.id == id) {
            let job = queue.waiting.remove(position).expect("position is in the queue");
            self.shared.park(&mut queue, job, None);
        } else if let Some(control) = queue.running.get(&id) {
            control.pause.cancel();
        }
    }

    /// Pauses every waiting and running transfer. Transfers added afterwards
    /// start as usual.
    pub fn pause_all(&self) {
        let mut queue = self.shared.lock();
        // Parked before the running ones stop, so none of them can start in the freed slots.
        let waiting: Vec<Job> = queue.waiting.drain(..).collect();
        for job in waiting {
            self.shared.park(&mut queue, job, None);
        }
        for control in queue.running.values() {
            control.pause.cancel();
        }
    }

    /// Puts a paused transfer back at its place in the queue. It continues
    /// where it stopped.
    pub fn resume(&self, id: TransferId) {
        let mut queue = self.shared.lock();
        if let Some(job) = queue.paused.remove(&id) {
            self.shared.unpark(&mut queue, job);
            self.shared.start_workers(&mut queue);
        }
    }

    pub fn resume_all(&self) {
        let mut queue = self.shared.lock();
        let paused = std::mem::take(&mut queue.paused);
        for job in paused.into_values() {
            self.shared.unpark(&mut queue, job);
        }
        self.shared.start_workers(&mut queue);
    }

    /// Cancels a waiting, running or paused transfer. A partially written
    /// destination is kept, so the transfer can be resumed later.
    pub fn cancel(&self, id: TransferId) {
        let mut queue = self.shared.lock();
        if let Some(position) = queue.waiting.iter().position(|job| job.id == id) {
            queue.waiting.remove(position);
        } else if queue.paused.remove(&id).is_none() {
            if let Some(control) = queue.running.get(&id) {
                control.cancel.cancel();
            }
            return;
        }
        drop(queue);
        self.shared.emit(TransferEvent::Cancelled { id });
    }

    /// Cancels every waiting, running and paused transfer, e.g. before disconnecting.
    pub fn cancel_all(&self) {
        let mut queue = self.shared.lock();
        let mut stopped: Vec<TransferId> = queue.waiting.drain(..).map(|job| job.id).collect();
        stopped.extend(std::mem::take(&mut queue.paused).into_keys());
        for control in queue.running.values() {
            control.cancel.cancel();
        }
        drop(queue);
        for id in stopped {
            self.shared.emit(TransferEvent::Cancelled { id });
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

    /// Starts a worker for each waiting job, as far as the concurrency allows.
    /// One that finds the queue empty by then retires again.
    fn start_workers(self: &Arc<Self>, queue: &mut Queue) {
        let count = queue.idle_workers.min(queue.waiting.len());
        queue.idle_workers -= count;
        for _ in 0..count {
            tokio::spawn(work(self.clone()));
        }
    }

    /// Keeps a job to be resumed. Emitted under the lock, so `Resumed` cannot come first.
    fn park(&self, queue: &mut Queue, job: Job, transferred: Option<u64>) {
        self.emit(TransferEvent::Paused {
            id: job.id,
            transferred,
        });
        queue.paused.insert(job.id, job);
    }

    fn unpark(&self, queue: &mut Queue, job: Job) {
        self.emit(TransferEvent::Resumed { id: job.id });
        let position = queue.waiting.partition_point(|waiting| waiting.id < job.id);
        queue.waiting.insert(position, job);
    }

    /// Takes the next waiting job, or retires the calling worker if there is none.
    fn next_job(&self) -> Option<(Job, Control)> {
        let mut queue = self.lock();
        let Some(job) = queue.waiting.pop_front() else {
            queue.idle_workers += 1;
            return None;
        };
        let control = Control {
            cancel: CancellationToken::new(),
            pause: CancellationToken::new(),
        };
        queue.running.insert(job.id, control.clone());
        Some((job, control))
    }
}

async fn work(shared: Arc<Shared>) {
    while let Some((mut job, control)) = shared.next_job() {
        let id = job.id;
        let outcome = tokio::select! {
            biased;
            () = control.cancel.cancelled() => None,
            result = job::run(shared.backend.as_ref(), &job, &shared.limits, &control.pause, |event| shared.emit(event)) => Some(result),
        };
        let mut queue = shared.lock();
        queue.running.remove(&id);
        let event = match outcome {
            None => TransferEvent::Cancelled { id },
            Some(Ok(job::Outcome::Finished { transferred })) => TransferEvent::Finished { id, transferred },
            Some(Ok(job::Outcome::Skipped)) => TransferEvent::Skipped { id },
            Some(Ok(job::Outcome::Paused { transferred })) => {
                // What is at the destination now came from this transfer, whatever was there before.
                job.on_conflict = OnConflict::Resume;
                shared.park(&mut queue, job, Some(transferred));
                continue;
            }
            Some(Err(error)) => TransferEvent::Failed { id, error },
        };
        drop(queue);
        shared.emit(event);
    }
}
