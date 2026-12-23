use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

/// Older entries are dropped, so a folder with thousands of files cannot grow the log without bound.
const KEPT_ENTRIES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

/// One line of the activity log. Never carries secrets or file contents.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    id: u64,
    /// Unix timestamp in milliseconds.
    time: u64,
    level: Level,
    /// The connection it belongs to, like `user@example.com`.
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<String>,
    message: String,
    /// The error message or other details shown below the message.
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    /// Bytes moved, for finished transfers and what an agent read.
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
}

/// What happened, as the code that observed it describes it.
pub struct Event {
    /// `None` for just now.
    time: Option<SystemTime>,
    level: Level,
    connection: Option<String>,
    message: String,
    detail: Option<String>,
    bytes: Option<u64>,
}

impl Event {
    pub fn new(level: Level, message: impl Into<String>) -> Self {
        Self {
            time: None,
            level,
            connection: None,
            message: message.into(),
            detail: None,
            bytes: None,
        }
    }

    /// For what happened outside the app, which learns of it later.
    pub fn at(mut self, time: SystemTime) -> Self {
        self.time = Some(time);
        self
    }

    pub fn connection(mut self, connection: impl Into<String>) -> Self {
        self.connection = Some(connection.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn bytes(mut self, bytes: u64) -> Self {
        self.bytes = Some(bytes);
        self
    }

    /// Adds it to the log and sends it to the frontend.
    pub fn record(self, app: &AppHandle) {
        record_all(app, [self]);
    }
}

/// Adds them to the log and sends them to the frontend as one `activity` event, which carries a list.
pub fn record_all(app: &AppHandle, events: impl IntoIterator<Item = Event>) {
    let log = app.state::<ActivityLog>();
    let mut entries: Vec<Entry> = events
        .into_iter()
        .map(|event| log.push(event, SystemTime::now()))
        .collect();
    if entries.is_empty() {
        return;
    }
    // The frontend keeps no more than the backend does either.
    entries.drain(..entries.len().saturating_sub(KEPT_ENTRIES));
    // Fails only while the window is closing, when nobody is listening anymore.
    let _ = app.emit("activity", entries);
}

/// The most recent entries, kept in the backend so the log survives the UI showing or hiding it.
#[derive(Default)]
pub struct ActivityLog {
    state: Mutex<LogState>,
}

#[derive(Default)]
struct LogState {
    next_id: u64,
    entries: VecDeque<Entry>,
}

impl ActivityLog {
    pub(crate) fn push(&self, event: Event, now: SystemTime) -> Entry {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = Entry {
            id: state.next_id,
            time: event
                .time
                .unwrap_or(now)
                .duration_since(UNIX_EPOCH)
                .map(|since| since.as_millis() as u64)
                .unwrap_or(0),
            level: event.level,
            connection: event.connection,
            message: event.message,
            detail: event.detail,
            bytes: event.bytes,
        };
        state.next_id += 1;
        if state.entries.len() == KEPT_ENTRIES {
            state.entries.pop_front();
        }
        state.entries.push_back(entry.clone());
        entry
    }

    fn entries(&self) -> Vec<Entry> {
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.entries.iter().cloned().collect()
    }

    fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.entries.clear();
    }
}

/// `850 ms` or `3.2 s`, for how long something took.
pub fn took(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.1} s", duration.as_secs_f64())
    }
}

/// Everything still kept, oldest first.
#[tauri::command]
pub fn activity_log(log: State<'_, ActivityLog>) -> Vec<Entry> {
    log.entries()
}

#[tauri::command]
pub fn clear_activity_log(log: State<'_, ActivityLog>) {
    log.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_most_recent_entries_in_order() {
        let log = ActivityLog::default();
        for n in 0..KEPT_ENTRIES + 5 {
            log.push(Event::new(Level::Info, format!("entry {n}")), UNIX_EPOCH);
        }

        let entries = log.entries();
        assert_eq!(entries.len(), KEPT_ENTRIES);
        assert_eq!(entries[0].message, "entry 5");
        assert_eq!(entries[0].id, 5);
        assert_eq!(entries.last().unwrap().id, (KEPT_ENTRIES + 4) as u64);
    }

    #[test]
    fn ids_keep_counting_after_clearing() {
        let log = ActivityLog::default();
        log.push(Event::new(Level::Info, "before"), UNIX_EPOCH);
        log.clear();
        assert!(log.entries().is_empty());

        let entry = log.push(Event::new(Level::Error, "after").detail("boom"), UNIX_EPOCH);
        assert_eq!(entry.id, 1);
        assert_eq!(log.entries().len(), 1);
    }

    #[test]
    fn serializes_for_the_frontend() {
        let log = ActivityLog::default();
        let at = UNIX_EPOCH + Duration::from_millis(1500);
        let entry = log.push(
            Event::new(Level::Success, "Uploaded a.txt")
                .connection("me@host")
                .bytes(42),
            at,
        );

        assert_eq!(
            serde_json::to_value(entry).unwrap(),
            serde_json::json!({
                "id": 0,
                "time": 1500,
                "level": "success",
                "connection": "me@host",
                "message": "Uploaded a.txt",
                "bytes": 42,
            })
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(took(Duration::from_millis(850)), "850 ms");
        assert_eq!(took(Duration::from_millis(3240)), "3.2 s");
    }
}
