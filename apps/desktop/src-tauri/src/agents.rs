//! Shows what AI agents did through `transferry mcp` in the activity log. Agents run it as a process of its own,
//! whether the app is open or not, so the app follows the log file it writes; see ADR 0008.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify_debouncer_mini::new_debouncer;
use notify_debouncer_mini::notify::RecursiveMode;
use tauri::AppHandle;
use transferry_agent_log::{AgentAction, AgentLog, Outcome, Request};

use crate::activity::{Event, Level, record_all};

/// Collects a burst of requests into one update.
const SETTLE: Duration = Duration::from_millis(500);

/// What agents did while the app was closed is shown as well, unless it is older than this: the activity log
/// shows no dates.
const RECENT: Duration = Duration::from_secs(12 * 60 * 60);

pub fn follow_log(app: AppHandle) {
    std::thread::spawn(move || {
        let result = match AgentLog::of_user() {
            Some(log) => follow(&app, &log),
            None => Err("could not find the settings folder".into()),
        };
        if let Err(error) = result {
            Event::new(Level::Warning, "What agents do is not shown here")
                .detail(error.to_string())
                .record(&app);
        }
    });
}

/// Returns only when following the log fails.
fn follow(app: &AppHandle, log: &AgentLog) -> Result<(), Box<dyn std::error::Error>> {
    let folder = log.path().parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let (sender, changes) = mpsc::channel();
    let mut debouncer = new_debouncer(SETTLE, sender)?;
    // The folder, because the file may not exist yet, and a new one takes the place of a full one.
    debouncer.watcher().watch(folder, RecursiveMode::NonRecursive)?;

    let oldest = SystemTime::now().checked_sub(RECENT).unwrap_or(UNIX_EPOCH);
    let mut position = 0;
    loop {
        let (actions, end) = log.read_from(position)?;
        position = end;
        let recent = actions.iter().filter(|action| happened(action) >= oldest);
        record_all(app, recent.map(event));
        // A failed watch reports an error here, and reading again does no harm.
        let _ = changes.recv()?;
    }
}

fn happened(action: &AgentAction) -> SystemTime {
    UNIX_EPOCH
        .checked_add(Duration::from_millis(action.time))
        .unwrap_or(UNIX_EPOCH)
}

fn event(action: &AgentAction) -> Event {
    let path = &action.path;
    let event = match &action.outcome {
        Outcome::Done { bytes } => {
            let done = match action.request {
                Request::List => "listed",
                Request::Inspect => "looked at",
                Request::Read => "read",
            };
            let event = Event::new(Level::Info, format!("Agent {done} {path}"));
            match bytes {
                Some(bytes) => event.bytes(*bytes),
                None => event,
            }
        }
        Outcome::Refused { reason } => {
            Event::new(Level::Warning, format!("Agent was refused {path}")).detail(reason.as_str())
        }
        Outcome::Failed { reason } => {
            let failed = match action.request {
                Request::List => "list",
                Request::Inspect => "look at",
                Request::Read => "read",
            };
            Event::new(Level::Warning, format!("Agent could not {failed} {path}")).detail(reason.as_str())
        }
    };
    event.at(happened(action)).connection(action.server.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivityLog;

    fn shown(request: Request, outcome: Outcome) -> serde_json::Value {
        let action = AgentAction {
            time: 1500,
            server: "me@web".into(),
            request,
            path: "/srv/a.txt".into(),
            outcome,
        };
        serde_json::to_value(ActivityLog::default().push(event(&action), SystemTime::now())).unwrap()
    }

    #[test]
    fn actions_read_like_the_rest_of_the_log() {
        assert_eq!(
            shown(Request::Read, Outcome::Done { bytes: Some(42) }),
            serde_json::json!({
                "id": 0,
                "time": 1500,
                "level": "info",
                "connection": "me@web",
                "message": "Agent read /srv/a.txt",
                "bytes": 42,
            })
        );
        let reason = "not shared".to_owned();
        let refused = shown(Request::List, Outcome::Refused { reason: reason.clone() });
        assert_eq!(refused["message"], "Agent was refused /srv/a.txt");
        assert_eq!(refused["level"], "warning");
        assert_eq!(refused["detail"], "not shared");
        let failed = shown(Request::Inspect, Outcome::Failed { reason });
        assert_eq!(failed["message"], "Agent could not look at /srv/a.txt");
    }
}
