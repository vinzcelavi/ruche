//! Where Ruche keeps its files. Two environment variables move them, so that
//! tests and trial runs stay out of the real directories.

use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// `~/.config/ruche`, or `RUCHE_CONFIG_DIR`: settings and extra themes.
pub fn config_dir() -> PathBuf {
    match std::env::var_os("RUCHE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home_dir().join(".config/ruche"),
    }
}

/// `~/Library/Application Support/Ruche`, or `RUCHE_STATE_DIR`: the daemon's
/// socket, log and saved sessions.
pub fn state_dir() -> PathBuf {
    match std::env::var_os("RUCHE_STATE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => home_dir().join("Library/Application Support/Ruche"),
    }
}
