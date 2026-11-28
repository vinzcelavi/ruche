//! User settings: embedded JSONC defaults, with `~/.config/ruche/settings.json`
//! merged over them.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::paths::{self, home_dir};

/// The defaults, also written verbatim to the user's file on first launch.
pub const DEFAULT_SETTINGS: &str = include_str!("../assets/settings/default.jsonc");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ThemeSettings {
    pub mode: ThemeMode,
    pub light: String,
    pub dark: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Shell {
    pub program: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TerminalSettings {
    pub shell: Shell,
    pub scrollback_lines: usize,
    /// Option-letter sends ESC + letter instead of typing the layout's
    /// character.
    pub option_as_meta: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NewTab {
    pub cwd: String,
    pub command: String,
    /// Whether the command is given Ruche's hooks with `--settings <file>`,
    /// which is what feeds the tab's status.
    pub status_hooks: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Sidebar {
    pub width: f32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Settings {
    pub theme: ThemeSettings,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    pub buffer_font_family: String,
    pub buffer_font_size: f32,
    pub terminal: TerminalSettings,
    pub new_tab: NewTab,
    pub sidebar: Sidebar,
}

impl Default for Settings {
    fn default() -> Self {
        Settings::from_user_json(None, &home_dir()).0
    }
}

impl Settings {
    /// `settings.json` in the config directory.
    pub fn default_path() -> PathBuf {
        paths::config_dir().join("settings.json")
    }

    /// Loads the user's settings, creating the file with the defaults when it
    /// does not exist. Never fails: any problem is logged and the defaults
    /// (or what could be merged) are used.
    pub fn load() -> Settings {
        Settings::load_from(&Settings::default_path())
    }

    pub fn load_from(path: &Path) -> Settings {
        let user = match std::fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Err(error) = write_defaults(path) {
                    eprintln!("ruche: cannot create {}: {error}", path.display());
                }
                None
            }
            Err(error) => {
                eprintln!("ruche: cannot read {}: {error}", path.display());
                None
            }
        };
        let (settings, error) = Settings::from_user_json(user.as_deref(), &home_dir());
        if let Some(error) = error {
            eprintln!("ruche: {}: {error}; using the defaults", path.display());
        }
        settings
    }

    /// Merges the user's JSONC over the defaults. A malformed user file (bad
    /// syntax or a value of the wrong type) is ignored as a whole and reported
    /// in the second field.
    pub fn from_user_json(user: Option<&str>, home: &Path) -> (Settings, Option<String>) {
        let defaults = parse_jsonc(DEFAULT_SETTINGS).expect("embedded defaults are valid JSONC");
        let merged = user.map(|user| -> Result<Settings, String> {
            let user = parse_jsonc(user).map_err(|error| error.to_string())?;
            if !user.is_object() {
                return Err("the top level must be an object".to_string());
            }
            let mut value = defaults.clone();
            merge(&mut value, user);
            serde_json::from_value(value).map_err(|error| error.to_string())
        });
        let (settings, error) = match merged {
            Some(Ok(settings)) => (Some(settings), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let mut settings: Settings = settings.unwrap_or_else(|| {
            serde_json::from_value(defaults).expect("embedded defaults are complete")
        });
        settings.new_tab.cwd = expand_tilde(&settings.new_tab.cwd, home);
        settings.terminal.shell.program = expand_tilde(&settings.terminal.shell.program, home);
        (settings, error)
    }
}

fn write_defaults(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, DEFAULT_SETTINGS)
}

/// Replaces a leading `~` or `~/` with the home directory.
pub fn expand_tilde(path: &str, home: &Path) -> String {
    if path == "~" {
        home.display().to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest).display().to_string()
    } else {
        path.to_string()
    }
}

/// Recursively overlays `over` on `base`: objects merge key by key, anything
/// else replaces the base value.
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, over) => *base = over,
    }
}

/// Parses JSON with `//` and `/* */` comments and trailing commas.
pub fn parse_jsonc(text: &str) -> serde_json::Result<Value> {
    serde_json::from_str(&strip_jsonc(text))
}

/// Blanks out comments and trailing commas, keeping every other byte in place
/// so that error positions still point at the original text.
fn strip_jsonc(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Index in `out` of a comma that is trailing unless a value follows it.
    let mut pending_comma: Option<usize> = None;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                pending_comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                out.push(' ');
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(if c == '\r' { c } else { ' ' });
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                out.extend([' ', ' ']);
                let mut previous = ' ';
                for c in chars.by_ref() {
                    out.push(if c == '\n' { c } else { ' ' });
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            ',' => {
                pending_comma = Some(out.len());
                out.push(c);
            }
            '}' | ']' => {
                if let Some(index) = pending_comma.take() {
                    out[index] = ' ';
                }
                out.push(c);
            }
            c => {
                if !c.is_whitespace() {
                    pending_comma = None;
                }
                out.push(c);
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        PathBuf::from("/Users/someone")
    }

    #[test]
    fn defaults_match_the_brief() {
        let (settings, error) = Settings::from_user_json(None, &home());
        assert_eq!(error, None);
        assert_eq!(settings.theme.mode, ThemeMode::Dark);
        assert_eq!(settings.theme.dark, "Catppuccin Mocha (Blue Blur+)");
        assert_eq!(settings.ui_font_family, "IBM Plex Sans");
        assert_eq!(settings.buffer_font_size, 12.0);
        assert_eq!(settings.terminal.scrollback_lines, 10000);
        assert_eq!(settings.new_tab.command, "claude");
        assert_eq!(settings.new_tab.cwd, "/Users/someone/code");
        assert_eq!(settings.sidebar.width, 220.0);
    }

    #[test]
    fn user_values_merge_over_the_defaults() {
        let user = r#"{
            // only what changes
            "buffer_font_size": 14,
            "theme": { "mode": "system" },
            "new_tab": { "command": "/tmp/fake-claude", },
            "unknown_key": true,
        }"#;
        let (settings, error) = Settings::from_user_json(Some(user), &home());
        assert_eq!(error, None);
        assert_eq!(settings.buffer_font_size, 14.0);
        assert_eq!(settings.theme.mode, ThemeMode::System);
        assert_eq!(settings.theme.light, "Catppuccin Latte (Blue Blur+)");
        assert_eq!(settings.new_tab.command, "/tmp/fake-claude");
        assert_eq!(settings.new_tab.cwd, "/Users/someone/code");
        assert_eq!(settings.ui_font_size, 16.0);
    }

    #[test]
    fn malformed_file_falls_back_to_the_defaults() {
        let defaults = Settings::from_user_json(None, &home()).0;
        for user in [
            "{ \"buffer_font_size\": ",
            "[1, 2]",
            "{ \"sidebar\": { \"width\": \"wide\" } }",
        ] {
            let (settings, error) = Settings::from_user_json(Some(user), &home());
            assert!(error.is_some(), "{user} should be reported");
            assert_eq!(settings, defaults);
        }
    }

    #[test]
    fn load_creates_the_file_with_the_defaults() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("settings-{}", std::process::id()));
        let path = dir.join("nested/settings.json");
        let settings = Settings::load_from(&path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_SETTINGS);
        assert_eq!(settings, Settings::default());

        std::fs::write(&path, "{ \"sidebar\": { \"width\": 300 } }").unwrap();
        assert_eq!(Settings::load_from(&path).sidebar.width, 300.0);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tilde_expansion() {
        assert_eq!(expand_tilde("~", &home()), "/Users/someone");
        assert_eq!(expand_tilde("~/code", &home()), "/Users/someone/code");
        assert_eq!(expand_tilde("/bin/zsh", &home()), "/bin/zsh");
        assert_eq!(expand_tilde("~other/x", &home()), "~other/x");
    }

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let value = parse_jsonc(
            "{ /* block\n comment */ \"a\": \"// not a comment, \\\" }\", // line\n \"b\": [1, 2, ], }",
        )
        .unwrap();
        assert_eq!(value["a"], "// not a comment, \" }");
        assert_eq!(value["b"], serde_json::json!([1, 2]));
        assert!(parse_jsonc("{ \"a\": 1,, }").is_err());
    }
}
