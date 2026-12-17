//! The settings file Ruche hands to Claude Code (`claude --settings <file>`).
//! It declares hooks that call `ruche hook <event>`, for Ruche's sessions
//! only: the user's own `~/.claude/settings.json` is never touched.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::store::write_atomically;

/// The hook events Ruche listens to.
pub const HOOK_EVENTS: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SessionEnd",
];

/// The settings declaring one command hook per event, run by `program`.
pub fn settings_json(program: &Path) -> Value {
    let program = shell_quote(&program.display().to_string());
    let hooks: Map<String, Value> = HOOK_EVENTS
        .iter()
        .map(|event| {
            let command = format!("{program} hook {event}");
            let entry = json!([{ "hooks": [{ "type": "command", "command": command }] }]);
            (event.to_string(), entry)
        })
        .collect();
    json!({ "hooks": hooks })
}

/// Writes the settings file in the state directory and returns its path.
/// Rewritten at every daemon start, so that it always names the current
/// binary.
pub fn write_settings(state_dir: &Path, program: &Path) -> io::Result<PathBuf> {
    let path = state_dir.join("claude-settings.json");
    let mut json = serde_json::to_string_pretty(&settings_json(program)).expect("plain JSON");
    json.push('\n');
    write_atomically(&path, &json)?;
    Ok(path)
}

/// Quotes `text` as one word for a POSIX shell.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_command_hook_per_event() {
        let settings = settings_json(Path::new("/Applications/Ruche.app/Contents/MacOS/ruche"));
        let hooks = settings["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), HOOK_EVENTS.len());
        assert_eq!(
            settings["hooks"]["Notification"],
            json!([{ "hooks": [{
                "type": "command",
                "command": "'/Applications/Ruche.app/Contents/MacOS/ruche' hook Notification",
            }] }])
        );
        // Every event Ruche registers is one its hook command understands.
        for event in HOOK_EVENTS {
            assert!(crate::hook::event_from_name(event).is_some(), "{event}");
        }
    }

    #[test]
    fn paths_with_spaces_and_quotes_survive_the_shell() {
        assert_eq!(shell_quote("/a b/it's"), "'/a b/it'\\''s'");
        let settings = settings_json(Path::new("/Users/some one/ruche"));
        let command = settings["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert_eq!(command, "'/Users/some one/ruche' hook Stop");
    }
}
