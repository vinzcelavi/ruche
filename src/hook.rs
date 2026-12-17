//! `ruche hook <event>`: what Claude Code's hooks run. Reads the hook's JSON
//! on stdin, tells the daemon, and gets out of the way: never an error, never
//! a word on stdout (Claude would read it), never a wait.

use std::io::{IsTerminal, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::checklist;
use crate::client::Connection;
use crate::daemon::DaemonConfig;
use crate::paths::home_dir;
use crate::protocol::{ClientMessage, HookEvent, SessionId};

/// More stdin than this is not a hook payload; the rest is ignored.
const MAX_PAYLOAD: u64 = 1024 * 1024;

/// A question longer than this is cut, in the notification that asks it.
const QUESTION_LENGTH: usize = 200;

/// What Claude does is cut past this many characters.
const DOING_LENGTH: usize = 80;

/// A file a command names and that changed this recently, the command wrote.
const WRITTEN_LATELY: Duration = Duration::from_secs(60);

/// What ends a file name in a command, quotes and shell punctuation included.
const NAME_ENDS: &str = "'\"`()<>=,;:|&\\";

/// What Ruche keeps of a hook's payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookPayload {
    /// Claude Code's id for the conversation.
    pub claude_session_id: Option<String>,
    /// What a notification says.
    pub message: Option<String>,
    /// Claude's working directory, which follows its `cd`s.
    pub cwd: Option<String>,
    /// The notification only says that the prompt was left idle for a minute.
    pub idle: bool,
    /// The question Claude's turn ends on, if it ends on one.
    pub question: Option<String>,
    /// What the tool call does, in a few words.
    pub doing: Option<String>,
    /// The Markdown files the tool call may write to: the one an edit
    /// writes, or those a command names.
    pub markdown: Vec<String>,
    /// Whether the call writes them for sure, as an edit does: a command may
    /// only read them.
    pub surely_written: bool,
}

/// How many lines of text, from the end of a message, may ask the question.
const QUESTION_LINES: usize = 3;

/// A Markdown rule: `---`, `***` or `___`, spaces allowed in between.
fn is_separator(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(mark) = marks.next().filter(|mark| "-*_".contains(*mark)) else {
        return false;
    };
    let mut count = 1;
    marks.all(|c| {
        count += 1;
        c == mark
    }) && count >= 3
}

/// The last of the closing lines of a message that asks something: Claude
/// often adds a word or two after its question. Empty lines and separators
/// are not lines of text; Markdown, quotes and brackets around a line do not
/// count.
fn question(message: &str) -> Option<String> {
    message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_separator(line))
        .rev()
        .take(QUESTION_LINES)
        .map(|line| line.trim_matches(|c: char| "*_`#> «»\"“”'‘’()[]".contains(c)))
        .find(|line| line.ends_with(['?', '？']))
        .map(|line| line.chars().take(QUESTION_LENGTH).collect())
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
        idle: json["notification_type"] == "idle_prompt",
        question: text("last_assistant_message").and_then(|message| question(&message)),
        doing: text("tool_name").map(|tool| doing(&tool, &json["tool_input"])),
        markdown: text("tool_name")
            .map(|tool| markdown(&tool, &json["tool_input"]))
            .unwrap_or_default(),
        surely_written: text("tool_name")
            .is_some_and(|tool| matches!(tool.as_str(), "Edit" | "MultiEdit" | "Write")),
    }
}

/// What a tool call does, in a few words: the description Claude gives a
/// command or an agent, else the tool and what it works on.
fn doing(tool: &str, input: &Value) -> String {
    let text = |key: &str| {
        input[key]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let file = || {
        text("file_path")
            .or(text("notebook_path"))
            .map(|path| path.rsplit('/').next().unwrap_or(path))
    };
    let described = match tool {
        "Bash" => text("description")
            .map(str::to_string)
            .or_else(|| text("command").map(|command| format!("Run {command}"))),
        "Agent" | "Task" => text("description").map(str::to_string),
        "Edit" | "MultiEdit" | "NotebookEdit" => file().map(|file| format!("Edit {file}")),
        "Write" => file().map(|file| format!("Write {file}")),
        "Read" => file().map(|file| format!("Read {file}")),
        "Grep" => text("pattern").map(|pattern| format!("Search for {pattern}")),
        "Glob" => text("pattern").map(|pattern| format!("Find {pattern}")),
        "WebFetch" => text("url").map(|url| {
            let url = url.split_once("://").map_or(url, |(_, rest)| rest);
            format!("Fetch {url}")
        }),
        "WebSearch" => text("query").map(|query| format!("Search the web for {query}")),
        "Skill" => text("skill").map(|skill| format!("Use the {skill} skill")),
        _ => None,
    };
    // An MCP tool: `mcp__server__tool_name`.
    let described = described.unwrap_or_else(|| {
        match tool
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        {
            Some((server, name)) => format!("{} · {server}", name.replace('_', " ")),
            None => tool.to_string(),
        }
    });
    let words = described.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(DOING_LENGTH) {
        Some((cut, _)) => format!("{}…", &words[..cut]),
        None => words,
    }
}

/// The Markdown files a tool call may write to: the one an edit writes, or
/// those a shell command names, as `/afk` does to tick a point with `sed` or
/// a script.
fn markdown(tool: &str, input: &Value) -> Vec<String> {
    let is_markdown = |name: &str| name.to_ascii_lowercase().ends_with(".md");
    match tool {
        "Edit" | "MultiEdit" | "Write" => input["file_path"]
            .as_str()
            .filter(|path| is_markdown(path))
            .map(str::to_string)
            .into_iter()
            .collect(),
        "Bash" => {
            let command = input["command"].as_str().unwrap_or_default();
            let names = command
                .split(|c: char| c.is_whitespace() || NAME_ENDS.contains(c))
                .filter(|name| is_markdown(name));
            // Claude often goes to a folder first: `cd ~/code/x && …`.
            let folder = command
                .trim_start()
                .strip_prefix("cd ")
                .and_then(|rest| rest.split(['&', ';', '\n']).next())
                .map(|folder| folder.trim().trim_matches(['\'', '"']))
                .filter(|folder| !folder.is_empty());
            let mut found: Vec<String> = Vec::new();
            for name in names {
                let name = without_home(name);
                let path = match folder {
                    Some(folder) => Path::new(&without_home(folder))
                        .join(name)
                        .display()
                        .to_string(),
                    None => name,
                };
                if !found.contains(&path) {
                    found.push(path);
                }
            }
            found
        }
        _ => Vec::new(),
    }
}

/// `~` and `~/…` as the home directory.
fn without_home(path: &str) -> String {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", home_dir().display())
        }
        _ => path.to_string(),
    }
}

/// Whether the file at `path` changed within `WRITTEN_LATELY`.
fn written_lately(path: &str) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| {
            SystemTime::now()
                .duration_since(modified)
                .is_ok_and(|age| age <= WRITTEN_LATELY)
        })
}

/// `path`, relative to `cwd` unless absolute.
fn absolute(path: &str, cwd: Option<&str>) -> String {
    Path::new(cwd.unwrap_or("/"))
        .join(path)
        .display()
        .to_string()
}

/// Whether the file at `path` is a checklist that a run goes through.
fn is_checklist(path: &str) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|text| checklist::parse(&text).len() >= checklist::MIN_POINTS)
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
        "PreToolUse" => HookEvent::PreToolUse,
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
    let (event, message) = match event {
        // A turn that ends on a question waits on the user, as a permission
        // does; the notification asks it.
        HookEvent::Stop if payload.question.is_some() => {
            (HookEvent::Notification, payload.question)
        }
        // An idle prompt tells nothing new, and would take that wait away.
        // The title shows an interrupted Claude, which runs no `Stop`.
        HookEvent::Notification if payload.idle => return None,
        event => (event, payload.message),
    };
    let doing = payload.doing.filter(|_| event == HookEvent::PreToolUse);
    // Written, so the file is there to read.
    let written = |path: &String| payload.surely_written || written_lately(path);
    let checklist = payload
        .markdown
        .iter()
        .filter(|_| event == HookEvent::PostToolUse)
        .map(|path| absolute(path, payload.cwd.as_deref()))
        .find(|path| written(path) && is_checklist(path));
    Some(ClientMessage::Hook {
        id,
        event,
        claude_session_id: payload.claude_session_id,
        message,
        cwd: payload.cwd,
        config_dir: Some(config_dir),
        doing,
        checklist,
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
    const IDLE: &str = r#"{"session_id":"3f2c9d1e-8a47-4b6f-9a0d-5c1e7b2a9f10","transcript_path":"/Users/someone/.claude/projects/x/y.jsonl","cwd":"/Users/someone/code","hook_event_name":"Notification","message":"Claude is waiting for your input","notification_type":"idle_prompt"}"#;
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
            IDLE,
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
    fn only_a_closing_line_that_asks_is_a_question() {
        assert_eq!(
            question("Done.\n\nShould I push?").as_deref(),
            Some("Should I push?")
        );
        assert_eq!(question("Lequel ?\n\n  ").as_deref(), Some("Lequel ?"));
        assert_eq!(question("Is it? No.\nAll done."), None);
        assert_eq!(
            question("Ask: « Où ça ? »").as_deref(),
            Some("Ask: « Où ça ?")
        );
        assert_eq!(
            question("(Ready to push?)").as_deref(),
            Some("Ready to push?")
        );
        assert_eq!(question("Say: « je suis curieux. »"), None);
        assert_eq!(question(""), None);
        assert_eq!(
            question(&format!("{}?", "a".repeat(300))).unwrap().len(),
            QUESTION_LENGTH
        );
    }

    #[test]
    fn a_question_may_be_followed_by_two_lines_of_text() {
        // A real end of a turn.
        let turn = "…qu'il finira par oublier.\n\n**Et chez vous : ce genre de garde-fou, vous le mettez dans le code, ou vous comptez plutôt sur le prompt et les evals ?**\n\n---\n\nSi vous voulez une question moins directe : « Je serais curieux de savoir où vous placez la frontière entre ce que l'agent décide et ce que le code garantit. »";
        assert_eq!(
            question(turn).as_deref(),
            Some(
                "Et chez vous : ce genre de garde-fou, vous le mettez dans le code, ou vous comptez plutôt sur le prompt et les evals ?"
            )
        );
        // Third line of text from the end, rules and empty lines left out.
        assert_eq!(
            question("Which one?\n\n***\n- one\n_ _ _\n\n- two\n").as_deref(),
            Some("Which one?")
        );
        // The fourth is too far.
        assert_eq!(question("Which one?\n- one\n- two\n- three"), None);
        assert_eq!(question("Which one?\n\none\n\ntwo\n\nthree\n\nfour"), None);
        // The last one that asks is the one shown.
        assert_eq!(question("Sure?\nReally?\nBye.").as_deref(), Some("Really?"));
        // A rule is three marks or more, all the same.
        for rule in ["---", "***", "___", "- - -", "----------"] {
            assert!(is_separator(rule), "{rule}");
        }
        for text in ["--", "-*-", "--- a", "a", ""] {
            assert!(!is_separator(text), "{text}");
        }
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
                doing: None,
                checklist: None,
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
                doing: None,
                checklist: None,
            })
        );
        // Idle for a minute: nothing new.
        assert_eq!(request("Notification", Some("3"), IDLE), None);
        // A turn that ends on a question waits for the answer.
        let asks = STOP.replace(
            r#""stop_hook_active":false"#,
            r#""stop_hook_active":false,"last_assistant_message":"Two ways:\n- one\n- two\n\n**Je rédige lequel ?**\n""#,
        );
        assert!(matches!(
            request("Stop", Some("3"), &asks),
            Some(ClientMessage::Hook {
                event: HookEvent::Notification,
                message: Some(question),
                ..
            }) if question == "Je rédige lequel ?"
        ));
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
            "PreToolUse",
        ] {
            assert!(event_from_name(name).is_some());
        }
    }

    #[test]
    fn what_claude_does_in_a_few_words() {
        let doing = |tool: &str, input: &str| doing(tool, &serde_json::from_str(input).unwrap());
        let described = r#"{"command":"cargo test","description":"Run the tests"}"#;
        assert_eq!(doing("Bash", described), "Run the tests");
        assert_eq!(
            doing("Bash", r#"{"command":"cargo  test\n--lib"}"#),
            "Run cargo test --lib"
        );
        assert_eq!(
            doing("Edit", r#"{"file_path":"/x/src/app/runs.rs"}"#),
            "Edit runs.rs"
        );
        let fetch = r#"{"url":"https://inspora.design/archive"}"#;
        assert_eq!(doing("WebFetch", fetch), "Fetch inspora.design/archive");
        assert_eq!(
            doing("mcp__claude-artifacts__publish_files", "{}"),
            "publish files · claude-artifacts"
        );
        assert_eq!(doing("TodoWrite", "null"), "TodoWrite");
        let long = doing(
            "Agent",
            &format!(r#"{{"description":"{}"}}"#, "a ".repeat(60)),
        );
        assert_eq!(long.chars().count(), DOING_LENGTH + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_checklist_written_by_a_tool_is_told_once_written() {
        let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("hook-checklist-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/TODO.md"), "- [x] one\n- [ ] two\n").unwrap();
        std::fs::write(dir.join("README.md"), "# Ruche\n- [ ] alone\n").unwrap();
        let payload = |tool: &str, file: &str| {
            POST_TOOL_USE
                .replace("/Users/someone/code", &dir.display().to_string())
                .replace(
                    r#""tool_name":"Bash","tool_input":{"command":"ls"}"#,
                    &format!(r#""tool_name":"{tool}","tool_input":{{"file_path":"{file}"}}"#),
                )
        };
        let hook = |event: &str, stdin: &str| match request(event, Some("7"), stdin, String::new())
        {
            Some(ClientMessage::Hook {
                doing, checklist, ..
            }) => (doing, checklist),
            other => panic!("{other:?}"),
        };
        let todo = dir.join("docs/TODO.md").display().to_string();
        let edit = payload("Edit", &todo);
        assert_eq!(hook("PostToolUse", &edit), (None, Some(todo.clone())));
        // Relative to Claude's directory, and told whole.
        let relative = payload("Write", "docs/TODO.md");
        assert_eq!(hook("PostToolUse", &relative), (None, Some(todo.clone())));
        // Before the tool runs: only what it is about to do.
        assert_eq!(
            hook("PreToolUse", &edit),
            (Some("Edit TODO.md".to_string()), None)
        );
        // One box is no checklist; a read writes nothing.
        let readme = dir.join("README.md").display().to_string();
        assert_eq!(hook("PostToolUse", &payload("Edit", &readme)), (None, None));
        assert_eq!(hook("PostToolUse", &payload("Read", &todo)), (None, None));

        // A command that ticks a point with a script, from the folder it goes
        // to first: the file it names changed just now.
        let command = |command: &str| {
            let input = serde_json::json!({ "command": command }).to_string();
            POST_TOOL_USE.replace(r#"{"command":"ls"}"#, &input)
        };
        let script = format!(
            "cd {} && python3 - <<'EOF'\np='docs/TODO.md'\nEOF",
            dir.display()
        );
        assert_eq!(
            hook("PostToolUse", &command(&script)),
            (None, Some(todo.clone()))
        );
        // One that names it long after it changed only read it.
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&todo)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        let read = format!("cat '{todo}'");
        assert_eq!(hook("PostToolUse", &command(&read)), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_home_directory_as_a_tilde() {
        let home = home_dir().display().to_string();
        assert_eq!(without_home("~"), home);
        assert_eq!(without_home("~/code/x.md"), format!("{home}/code/x.md"));
        assert_eq!(without_home("~other/x.md"), "~other/x.md");
        assert_eq!(without_home("docs/TODO.md"), "docs/TODO.md");
    }
}
