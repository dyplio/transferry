//! The log of what AI agents did through Transferry.
//!
//! `transferry mcp` runs in a process of its own, started by the agent's app, and appends to this file. The
//! desktop app reads it to show the same lines in its activity log.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The desktop app's folder, so everything Transferry keeps is in one place.
const APP_FOLDER: &str = "app.transferry.desktop";
const FILE_NAME: &str = "agent-activity.jsonl";

/// A full log makes way for a new one and is kept once, so it cannot grow without bound.
const FULL: u64 = 1024 * 1024;

/// One request of an agent. Never carries secrets or file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAction {
    /// Unix timestamp in milliseconds.
    pub time: u64,
    /// The server as the user shared it, like `me@example.com`.
    pub server: String,
    pub request: Request,
    pub path: String,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Request {
    List,
    Inspect,
    Read,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase")]
pub enum Outcome {
    /// `bytes` is how much of a file the agent got to see.
    Done {
        bytes: Option<u64>,
    },
    /// The agent asked for something the user did not share.
    Refused {
        reason: String,
    },
    Failed {
        reason: String,
    },
}

impl AgentAction {
    pub fn now(server: impl Into<String>, request: Request, path: impl Into<String>, outcome: Outcome) -> Self {
        let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            time: since_epoch.as_millis() as u64,
            server: server.into(),
            request,
            path: path.into(),
            outcome,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentLog {
    path: PathBuf,
}

impl AgentLog {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// The user's log, e.g. in `~/Library/Application Support/app.transferry.desktop/`.
    pub fn of_user() -> Option<Self> {
        Some(Self::new(dirs::config_dir()?.join(APP_FOLDER).join(FILE_NAME)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Several agents may append at once, so each action is one write to a file opened for appending.
    pub fn append(&self, action: &AgentAction) -> io::Result<()> {
        if fs::metadata(&self.path).is_ok_and(|metadata| metadata.len() >= FULL) {
            // Another agent may have done so at the same moment. A log that stays too long is no reason to fail.
            let _ = fs::rename(&self.path, self.path.with_extension("old.jsonl"));
        }
        let mut line = serde_json::to_vec(action)?;
        line.push(b'\n');
        self.open_to_append()?.write_all(&line)
    }

    /// Creates the file and its folder if needed, which also tells whether the log can be written at all.
    pub fn open_to_append(&self) -> io::Result<File> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        // It names files on the user's servers, which other users of this computer need not know.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&self.path)
    }

    /// The actions after `position`, oldest first, and the position to go on from. Starts over when a new log
    /// has replaced a full one, and skips lines of a newer version that this one cannot read.
    pub fn read_from(&self, position: u64) -> io::Result<(Vec<AgentAction>, u64)> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(error) => return Err(error),
        };
        let start = if file.metadata()?.len() < position { 0 } else { position };
        file.seek(SeekFrom::Start(start))?;
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        // The rest of an unfinished line is there the next time.
        let complete = text.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        let actions = text[..complete]
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect();
        Ok((actions, start + complete as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_log(name: &str) -> AgentLog {
        let folder = std::env::temp_dir().join(format!("transferry-agent-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        AgentLog::new(folder.join("nested").join(FILE_NAME))
    }

    fn read(path: &str) -> AgentAction {
        AgentAction::now("web", Request::Read, path, Outcome::Done { bytes: Some(5) })
    }

    #[test]
    fn a_missing_log_is_empty() {
        assert_eq!(scratch_log("missing").read_from(0).unwrap(), (Vec::new(), 0));
    }

    #[test]
    fn reads_only_what_was_appended_since() {
        let log = scratch_log("since");
        let refused = AgentAction::now(
            "web",
            Request::List,
            "/etc\n",
            Outcome::Refused {
                reason: "not shared".into(),
            },
        );
        log.append(&read("/a")).unwrap();
        let (actions, position) = log.read_from(0).unwrap();
        assert_eq!(actions, [read_at(&actions[0], "/a")]);

        log.append(&refused).unwrap();
        let (actions, end) = log.read_from(position).unwrap();
        assert_eq!(actions, [refused]);
        assert_eq!(log.read_from(end).unwrap(), (Vec::new(), end));
    }

    fn read_at(action: &AgentAction, path: &str) -> AgentAction {
        AgentAction {
            time: action.time,
            ..read(path)
        }
    }

    #[test]
    fn waits_for_the_end_of_a_line_and_skips_unknown_ones() {
        let log = scratch_log("lines");
        log.append(&read("/a")).unwrap();
        let mut file = log.open_to_append().unwrap();
        file.write_all(b"{\"from\":\"the future\"}\n{\"time\":1,").unwrap();
        let (actions, position) = log.read_from(0).unwrap();
        assert_eq!(actions.len(), 1);

        file.write_all(
            b"\"server\":\"web\",\"request\":\"list\",\"path\":\"/b\",\"outcome\":\"done\",\"bytes\":null}\n",
        )
        .unwrap();
        let (actions, _) = log.read_from(position).unwrap();
        assert_eq!(actions[0].path, "/b");
    }

    #[test]
    fn a_full_log_makes_way_for_a_new_one() {
        let log = scratch_log("full");
        log.open_to_append()
            .unwrap()
            .write_all(&vec![b'\n'; FULL as usize])
            .unwrap();
        let (_, position) = log.read_from(0).unwrap();

        log.append(&read("/a")).unwrap();
        assert_eq!(log.read_from(position).unwrap().0.len(), 1);
        assert!(log.path().with_extension("old.jsonl").exists());
    }
}
