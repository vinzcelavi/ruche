//! User settings: embedded JSONC defaults, with `~/.config/ruche/settings.json`
//! merged over them.

use std::ops::Range;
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
    /// Other ways to start Claude Code. The first has a shortcut.
    pub accounts: Vec<Account>,
}

/// Another account of Claude Code, started by a command of its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Account {
    pub name: String,
    pub command: String,
    /// The projects in these folders open with this account, and its shortcut
    /// opens in the first.
    #[serde(default)]
    pub folders: Vec<String>,
}

impl NewTab {
    /// The account of a project: that of the closest folder around it, or
    /// `None` for the usual command.
    pub fn account_for(&self, project: &Path) -> Option<&Account> {
        self.accounts
            .iter()
            .flat_map(|account| account.folders.iter().map(move |folder| (folder, account)))
            .filter(|(folder, _)| project.starts_with(folder))
            .max_by_key(|(folder, _)| Path::new(folder).components().count())
            .map(|(_, account)| account)
    }

    /// The command that starts Claude Code with an account, the usual one
    /// without.
    pub fn command_of(&self, account: Option<&str>) -> Option<&str> {
        match account {
            None => Some(&self.command),
            Some(name) => self
                .accounts
                .iter()
                .find(|account| account.name == name)
                .map(|account| account.command.as_str()),
        }
    }
}

/// The least opaque a window can be.
pub const MIN_OPACITY: f32 = 0.3;

/// What is left out is up to the theme.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WindowSettings {
    /// Of the whole window, from `MIN_OPACITY` to 1.
    pub opacity: Option<f32>,
    /// Whether what is behind the window is blurred.
    pub blur: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Sidebar {
    pub width: f32,
    /// Whether it is a card detached from the window's edges.
    pub floating: bool,
    /// Whether its tabs keep to one line, without their branch.
    pub compact: bool,
    /// How a tab whose Claude waits calls for the user.
    pub waiting_animation: WaitingAnimation,
}

/// How a tab whose Claude waits calls for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingAnimation {
    /// The whole row shakes sideways.
    Shake,
    /// The row's background breathes in the warning color, its title takes
    /// that color and the sphere shakes.
    Glow,
    /// The row shakes sideways, over a still tint of the warning color.
    ShakeTint,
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
    pub window: WindowSettings,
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
        settings.window.opacity = settings
            .window
            .opacity
            .map(|opacity| opacity.clamp(MIN_OPACITY, 1.0));
        settings.new_tab.cwd = expand_tilde(&settings.new_tab.cwd, home);
        for folder in settings
            .new_tab
            .accounts
            .iter_mut()
            .flat_map(|account| &mut account.folders)
        {
            *folder = expand_tilde(folder, home);
        }
        settings.terminal.shell.program = expand_tilde(&settings.terminal.shell.program, home);
        (settings, error)
    }
}

/// Sets `section.key` in the settings file, leaving the rest of it, comments
/// included, as it is.
pub fn save_setting(path: &Path, section: &str, key: &str, value: &Value) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DEFAULT_SETTINGS.to_string(),
        Err(error) => return Err(error.to_string()),
    };
    let text = with_value(&text, section, key, value)?;
    // Written in place: the file may be a link into a dotfiles repository.
    std::fs::write(path, text).map_err(|error| error.to_string())
}

/// `text` (JSONC) with `section.key` set to `value`.
fn with_value(text: &str, section: &str, key: &str, value: &Value) -> Result<String, String> {
    parse_jsonc(text).map_err(|error| error.to_string())?;
    let mut chars: Vec<char> = text.chars().collect();
    // Same length: positions found in one hold in the other.
    let stripped: Vec<char> = strip_jsonc(text).chars().collect();
    let quote = |text: &str| Value::from(text).to_string();
    let is_object = |start: usize| stripped.get(start) == Some(&'{');
    let root = skip_blanks(&stripped, 0);
    if !is_object(root) {
        return Err("the top level must be an object".to_string());
    }
    let (range, new) = match find_value(&stripped, root, section) {
        Some(section) if is_object(section.start) => {
            match find_value(&stripped, section.start, key) {
                Some(old) => (old, value.to_string()),
                None => (
                    section.start + 1..section.start + 1,
                    format!(" {}: {value},", quote(key)),
                ),
            }
        }
        Some(_) => return Err(format!("`{section}` must be an object")),
        None => (
            root + 1..root + 1,
            format!("\n  {}: {{ {}: {value} }},", quote(section), quote(key)),
        ),
    };
    chars.splice(range, new.chars());
    Ok(chars.into_iter().collect())
}

fn skip_blanks(chars: &[char], mut index: usize) -> usize {
    while chars.get(index).is_some_and(|c| c.is_whitespace()) {
        index += 1;
    }
    index
}

/// Where the value of `key` is in the object that starts at `start`. `chars`
/// is valid JSON. Of several same keys the last counts, as for the parser.
fn find_value(chars: &[char], start: usize, key: &str) -> Option<Range<usize>> {
    let mut found = None;
    let mut index = skip_blanks(chars, start + 1);
    while chars.get(index) == Some(&'"') {
        let key_end = value_end(chars, index);
        let name: String = chars[index..key_end].iter().collect();
        // Over the colon.
        let value_start = skip_blanks(chars, skip_blanks(chars, key_end) + 1);
        let value_end = value_end(chars, value_start);
        if serde_json::from_str::<String>(&name).is_ok_and(|name| name == key) {
            found = Some(value_start..value_end);
        }
        // Over the comma, or the closing brace.
        index = skip_blanks(chars, skip_blanks(chars, value_end) + 1);
    }
    found
}

/// The end of the JSON value that starts at `start`.
fn value_end(chars: &[char], start: usize) -> usize {
    let mut depth = 0;
    let mut in_string = false;
    let mut index = start;
    while let Some(c) = chars.get(index) {
        match c {
            '\\' if in_string => index += 1,
            '"' => in_string = !in_string,
            _ if in_string => {}
            '{' | '[' => depth += 1,
            // A number or a word at the end of the object around it.
            '}' | ']' if depth == 0 => return index,
            '}' | ']' => depth -= 1,
            ',' if depth == 0 => return index,
            c if depth == 0 && c.is_whitespace() => return index,
            _ => {}
        }
        index += 1;
        if depth == 0 && !in_string && matches!(c, '"' | '}' | ']') {
            return index;
        }
    }
    index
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
        assert!(settings.sidebar.floating);
        assert!(!settings.sidebar.compact);
        assert_eq!(settings.sidebar.waiting_animation, WaitingAnimation::Glow);
        // The theme's business.
        assert_eq!(settings.window.opacity, None);
        assert_eq!(settings.window.blur, None);
    }

    #[test]
    fn a_project_gets_the_account_of_the_closest_folder() {
        let user = r#"{ "new_tab": { "accounts": [
            { "name": "work", "command": "claude-work", "folders": ["~/work", "/srv"] },
            { "name": "client", "command": "claude-client", "folders": ["~/work/client"] },
            { "name": "spare", "command": "claude-spare" },
        ] } }"#;
        let (settings, error) = Settings::from_user_json(Some(user), &home());
        assert_eq!(error, None);
        let new_tab = settings.new_tab;
        let account = |project: &str| {
            new_tab
                .account_for(Path::new(project))
                .map(|account| account.name.as_str())
        };
        assert_eq!(account("/Users/someone/work"), Some("work"));
        assert_eq!(account("/Users/someone/work/app"), Some("work"));
        assert_eq!(account("/Users/someone/work/client/site"), Some("client"));
        assert_eq!(account("/Users/someone/workshop"), None);
        assert_eq!(account("/Users/someone/code/ruche"), None);
        assert_eq!(new_tab.command_of(None), Some("claude"));
        assert_eq!(new_tab.command_of(Some("client")), Some("claude-client"));
        assert_eq!(new_tab.command_of(Some("gone")), None);
        assert_eq!(Settings::default().new_tab.accounts, []);
    }

    #[test]
    fn the_windows_opacity_stays_within_bounds() {
        let opacity = |value: &str| {
            let user = format!(r#"{{ "window": {{ "opacity": {value} }} }}"#);
            let (settings, error) = Settings::from_user_json(Some(&user), &home());
            assert_eq!(error, None);
            settings.window.opacity
        };
        assert_eq!(opacity("0.7"), Some(0.7));
        assert_eq!(opacity("0"), Some(MIN_OPACITY));
        assert_eq!(opacity("70"), Some(1.0));
        assert_eq!(opacity("null"), None);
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
        std::fs::write(
            &path,
            "{ \"sidebar\": { \"waiting_animation\": \"shake_tint\" } }",
        )
        .unwrap();
        assert_eq!(
            Settings::load_from(&path).sidebar.waiting_animation,
            WaitingAnimation::ShakeTint
        );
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

    #[test]
    fn a_theme_setting_changes_alone() {
        let changed =
            with_value(DEFAULT_SETTINGS, "theme", "dark", &"Noctis Obscuro".into()).unwrap();
        assert_eq!(
            changed,
            DEFAULT_SETTINGS.replace(
                r#""dark": "Catppuccin Mocha (Blue Blur+)""#,
                r#""dark": "Noctis Obscuro""#
            )
        );
        assert_ne!(changed, DEFAULT_SETTINGS);
    }

    #[test]
    fn a_theme_setting_is_found_or_added_in_any_file() {
        let dark = |text: &str| -> Result<String, String> {
            let changed = with_value(text, "theme", "dark", &"A \"B\"".into())?;
            let (settings, error) = Settings::from_user_json(Some(&changed), &home());
            assert_eq!(error, None, "{changed}");
            assert_eq!(settings.theme.dark, "A \"B\"", "{changed}");
            Ok(changed)
        };
        for text in [
            "{}",
            "{ }",
            r#"{ "ui_font_size": 14 }"#,
            r#"{ "theme": {} }"#,
            r#"{ "theme": { "light": "x" }, "ui_font_size": 14 }"#,
            // Decoys: another object's key, a key inside a string, comments.
            r#"{ "x": { "dark": "no" }, "y": "\"theme\": {", "theme": { "dark": "é" } }"#,
            "{ // \"theme\": { \"dark\": \"no\" }\n \"theme\": { /* dark */ \"dark\" : \"old\", }, }",
            r#"{ "z": [1, {"a": [2]}], "n":-1.5e3,"b":true,"theme":{"mode":"dark","dark":"old"}}"#,
        ] {
            dark(text).unwrap();
        }
        // Comments stay.
        assert!(dark("{ // mine\n }").unwrap().contains("// mine"));
        // What is not settings is left for the user to repair.
        for text in ["", "{ nope", "[]", r#"{ "theme": "dark" }"#] {
            assert!(
                with_value(text, "theme", "dark", &"x".into()).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn numbers_and_booleans_are_set_too() {
        let set = |text: &str, value: Value| with_value(text, "sidebar", "width", &value).unwrap();
        assert_eq!(
            set(DEFAULT_SETTINGS, 264.into()),
            DEFAULT_SETTINGS.replace("\"width\": 220", "\"width\": 264")
        );
        assert_eq!(
            set(r#"{ "sidebar": {"width":1.5e2} }"#, true.into()),
            r#"{ "sidebar": {"width":true} }"#
        );
        assert_eq!(
            set(r#"{ "ui_font_size": 14 }"#, 300.into()),
            "{\n  \"sidebar\": { \"width\": 300 }, \"ui_font_size\": 14 }"
        );
    }
}
