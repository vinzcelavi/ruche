//! `ruche hook <event>`: what Claude Code's hooks run. Reads the hook's JSON
//! on stdin, tells the daemon, and gets out of the way: never an error, never
//! a word on stdout (Claude would read it), never a wait.

use std::io::{IsTerminal, Read};

use serde_json::Value;

use crate::client::Connection;
use crate::daemon::DaemonConfig;
use crate::paths::home_dir;
use crate::protocol::{ClientMessage, HookEvent, SessionId};

/// More stdin than this is not a hook payload; the rest is ignored.
const MAX_PAYLOAD: u64 = 1024 * 1024;

/// What Ruche keeps of a hook's payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookPayload {
    /// Claude Code's id for the conversation.
    pub claude_session_id: Option<String>,
    /// What a notification says.
    pub message: Option<String>,
    /// Claude's working directory, which follows its `cd`s.
    pub cwd: Option<String>,
}

/// Parses a hook's stdin. Anything unexpected (empty, not JSON, other
/// types) simply yields missing fields.
pub fn parse_payload(stdin: &str) -> HookPayload {
    let json: Value = serde_json::from_str(stdin).unwrap_or_default();
    let text = |key: &str| {
        json[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    HookPayload {
        claude_session_id: text("session_id"),
        message: text("message"),
        cwd: text("cwd"),
    }
}

/// The hook events Ruche registers, by the name Claude Code gives them.
pub fn event_from_name(name: &str) -> Option<HookEvent> {
    Some(match name {
        "SessionStart" => HookEvent::SessionStart,
        "UserPromptSubmit" => HookEvent::UserPromptSubmit,
        "PostToolUse" => HookEvent::PostToolUse,
        "Notification" => HookEvent::Notification,
        "Stop" => HookEvent::Stop,
        "SessionEnd" => HookEvent::SessionEnd,
        _ => return None,
    })
}

/// Claude Code's configuration directory, given `CLAUDE_CONFIG_DIR` as
/// Claude, which runs the hook, has it.
fn claude_config_dir(variable: Option<String>) -> String {
    variable
        .filter(|dir| !dir.is_empty())
        .unwrap_or_else(|| home_dir().join(".claude").display().to_string())
}

/// The request a hook sends, if the event is one of ours and the process
/// runs inside a Ruche session (`session` comes from `RUCHE_SESSION_ID`).
pub fn request(
    event: &str,
    session: Option<&str>,
    stdin: &str,
    config_dir: String,
) -> Option<ClientMessage> {
    let event = event_from_name(event)?;
    let id: SessionId = session?.parse().ok()?;
    let payload = parse_payload(stdin);
    Some(ClientMessage::Hook {
        id,
        event,
        claude_session_id: payload.claude_session_id,
        message: payload.message,
        cwd: payload.cwd,
        config_dir: Some(config_dir),
    })
}

/// Runs the hook. Always succeeds from the caller's point of view.
pub fn run(event: &str) {
    let mut stdin = String::new();
    // Claude pipes the payload; a terminal means someone ran us by hand.
    if !std::io::stdin().is_terminal() {
        let _ = std::io::stdin()
            .take(MAX_PAYLOAD)
            .read_to_string(&mut stdin);
    }
    let session = std::env::var("RUCHE_SESSION_ID").ok();
    let config_dir = claude_config_dir(std::env::var("CLAUDE_CONFIG_DIR").ok());
    let Some(request) = request(event, session.as_deref(), &stdin, config_dir) else {
        return;
    };
    // Connecting to a Unix socket nobody listens on fails at once: a daemon
    // that is down costs nothing.
    if let Ok(mut connection) = Connection::connect(&DaemonConfig::from_env().socket_path()) {
        let _ = connection.send(&request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Payload shapes as Claude Code sends them, one per registered event.
    const SESSION_START: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/-Users-someone-code/3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10.jsonl","cwd":"/Users/someone/code","hook_event_name":"SessionStart","source":"startup"}"#;
    const USER_PROMPT_SUBMIT: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","permission_mode":"default","hook_event_name":"UserPromptSubmit","prompt":"fix the \"flaky\" test\nplease"}"#;
    const NOTIFICATION: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#;
    const STOP: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","permission_mode":"default","hook_event_name":"Stop","stop_hook_active":false}"#;
    const POST_TOOL_USE: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{"stdout":"a\nb","stderr":"","interrupted":false}}"#;
    const SESSION_END: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","hook_event_name":"SessionEnd","reason":"prompt_input_exit"}"#;

    const CONVERSATION: &str = "3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10";

    #[test]
    fn every_payload_shape_yields_the_conversation_id() {
        for payload in [
            SESSION_START,
            USER_PROMPT_SUBMIT,
            NOTIFICATION,
            STOP,
            POST_TOOL_USE,
            SESSION_END,
        ] {
            let parsed = parse_payload(payload);
            assert_eq!(
                parsed.claude_session_id.as_deref(),
                Some(CONVERSATION),
                "{payload}"
            );
        }
        assert_eq!(
            parse_payload(NOTIFICATION).message.as_deref(),
            Some("Claude needs your permission to use Bash")
        );
        assert_eq!(parse_payload(STOP).message, None);
    }

    #[test]
    fn odd_input_is_tolerated() {
        for input in [
            "",
            "not json",
            "[1, 2]",
            "null",
            r#"{"session_id": 12, "message": ""}"#,
        ] {
            assert_eq!(parse_payload(input), HookPayload::default(), "{input}");
        }
    }

    #[test]
    fn claudes_configuration_directory_can_be_moved() {
        let default = home_dir().join(".claude").display().to_string();
        assert_eq!(claude_config_dir(None), default);
        assert_eq!(claude_config_dir(Some(String::new())), default);
        assert_eq!(claude_config_dir(Some("/other".to_string())), "/other");
    }

    #[test]
    fn requests_need_a_known_event_and_a_ruche_session() {
        let config_dir = || Some("/Users/someone/.claude".to_string());
        let request = |event: &str, session: Option<&str>, stdin: &str| {
            request(event, session, stdin, config_dir().unwrap())
        };
        assert_eq!(
            request("SessionStart", Some("12"), SESSION_START),
            Some(ClientMessage::Hook {
                id: 12,
                event: HookEvent::SessionStart,
                claude_session_id: Some(CONVERSATION.to_string()),
                message: None,
                cwd: Some("/Users/someone/code".to_string()),
                config_dir: config_dir(),
            })
        );
        assert_eq!(
            request("Notification", Some("3"), NOTIFICATION),
            Some(ClientMessage::Hook {
                id: 3,
                event: HookEvent::Notification,
                claude_session_id: Some(CONVERSATION.to_string()),
                message: Some("Claude needs your permission to use Bash".to_string()),
                cwd: Some("/Users/someone/code".to_string()),
                config_dir: config_dir(),
            })
        );
        // The payload may be missing altogether; the event still counts.
        assert!(matches!(
            request("Stop", Some("3"), ""),
            Some(ClientMessage::Hook {
                id: 3,
                event: HookEvent::Stop,
                claude_session_id: None,
                ..
            })
        ));
        // Not ours, or not inside a Ruche session: nothing to send.
        assert_eq!(request("PreCompact", Some("3"), STOP), None);
        assert_eq!(request("Stop", None, STOP), None);
        assert_eq!(request("Stop", Some("abc"), STOP), None);
        for name in [
            "SessionStart",
            "UserPromptSubmit",
            "PostToolUse",
            "Notification",
            "Stop",
            "SessionEnd",
        ] {
            assert!(event_from_name(name).is_some());
        }
    }
}
