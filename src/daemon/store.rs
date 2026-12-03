//! `sessions.json`: the tabs as the daemon knows them, kept on disk so that
//! they can be recreated after the daemon itself is gone (reboot).

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::groups::Groups;
use crate::layout::SavedLayout;
use crate::protocol::{SessionId, SessionKind};

/// Bumped when the file's shape changes incompatibly.
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedState {
    pub version: u32,
    /// In tab order.
    pub sessions: Vec<SavedSession>,
    /// How the app divided its window between them.
    #[serde(default)]
    pub layout: Option<SavedLayout>,
    /// How the sidebar arranges them.
    #[serde(default)]
    pub groups: Groups,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub id: SessionId,
    pub kind: SessionKind,
    /// The shell's working directory when the state was saved.
    pub cwd: String,
    /// The name the user gave the tab, if any.
    #[serde(default)]
    pub name: Option<String>,
    /// Claude Code's own session id, to resume the conversation.
    #[serde(default)]
    pub claude_session_id: Option<String>,
    /// The Claude Code account the tab was opened with, if not the usual one.
    #[serde(default)]
    pub account: Option<String>,
}

impl Default for SavedState {
    fn default() -> Self {
        SavedState {
            version: VERSION,
            sessions: Vec::new(),
            layout: None,
            groups: Groups::default(),
        }
    }
}

impl SavedState {
    pub fn new(
        sessions: Vec<SavedSession>,
        layout: Option<SavedLayout>,
        groups: Groups,
    ) -> SavedState {
        SavedState {
            version: VERSION,
            sessions,
            layout,
            groups,
        }
    }

    pub fn to_json(&self) -> String {
        let mut json = serde_json::to_string_pretty(self).expect("plain data serializes");
        json.push('\n');
        json
    }

    /// Reads the file. A missing file is an empty state; an unreadable one,
    /// or one from another version, is an error for the caller to report.
    pub fn load(path: &Path) -> io::Result<SavedState> {
        let json = match std::fs::read_to_string(path) {
            Ok(json) => json,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(SavedState::default());
            }
            Err(error) => return Err(error),
        };
        let state: SavedState = serde_json::from_str(&json)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if state.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported version {}", state.version),
            ));
        }
        Ok(state)
    }
}

/// Replaces `path` with `contents` in one step: readers see the old file or
/// the new one, never half of it.
pub fn write_atomically(path: &Path, contents: &str) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    std::fs::write(&temporary, contents)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn state_round_trips_through_the_file() {
        let dir = scratch("round-trip");
        let path = dir.join("sessions.json");
        assert_eq!(SavedState::load(&path).unwrap(), SavedState::default());

        let state = SavedState::new(
            vec![
                SavedSession {
                    id: 4,
                    kind: SessionKind::Claude,
                    cwd: "/Users/someone/code".to_string(),
                    name: Some("notes".to_string()),
                    claude_session_id: Some("abc-123".to_string()),
                    account: Some("work".to_string()),
                },
                SavedSession {
                    id: 2,
                    kind: SessionKind::Shell,
                    cwd: "/tmp".to_string(),
                    name: None,
                    claude_session_id: None,
                    account: None,
                },
            ],
            Some(SavedLayout {
                root: crate::layout::Layout::Split {
                    axis: crate::layout::Axis::Vertical,
                    ratio: 300,
                    first: Box::new(crate::layout::Layout::Pane(4)),
                    second: Box::new(crate::layout::Layout::Pane(2)),
                },
                focused: 2,
            }),
            Groups {
                pinned: vec![2],
                projects: Vec::new(),
            },
        );
        write_atomically(&path, &state.to_json()).unwrap();
        assert_eq!(SavedState::load(&path).unwrap(), state);
        // Nothing is left of the temporary file.
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["sessions.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_or_foreign_files_are_errors() {
        let dir = scratch("damaged");
        let path = dir.join("sessions.json");
        std::fs::write(&path, "{ \"version\": 1, \"sessions\": [").unwrap();
        assert!(SavedState::load(&path).is_err());
        std::fs::write(&path, "{ \"version\": 99, \"sessions\": [] }").unwrap();
        assert!(SavedState::load(&path).is_err());
        // Fields added later are optional.
        std::fs::write(
            &path,
            "{ \"version\": 1, \"sessions\": [{ \"id\": 1, \"kind\": \"Shell\", \"cwd\": \"/\" }] }",
        )
        .unwrap();
        let state = SavedState::load(&path).unwrap();
        assert_eq!(state.sessions[0].name, None);
        assert_eq!(state.sessions[0].account, None);
        assert_eq!(state.layout, None);
        assert_eq!(state.groups, Groups::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
