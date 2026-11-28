//! macOS notifications. From the app bundle they go through
//! `UNUserNotificationCenter` (see `bundle_notifications`); a bare binary,
//! which that API refuses, falls back to `osascript`.

use std::process::{Command, Stdio};

/// What a notification shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// The session it is about.
    pub session: crate::protocol::SessionId,
    /// That session's tab title.
    pub subtitle: String,
    pub body: String,
}

/// The app's name, shown as the notification's title.
const TITLE: &str = "Ruche";

/// When a tab's Claude starts waiting, the user is told unless they are
/// looking at that very tab.
pub fn should_notify(tab_on_screen: bool, window_active: bool) -> bool {
    !(tab_on_screen && window_active)
}

/// The AppleScript that posts the notification.
pub fn script(notification: &Notification) -> String {
    format!(
        "display notification {} with title {} subtitle {}",
        quote(&notification.body),
        quote(TITLE),
        quote(&notification.subtitle),
    )
}

/// An AppleScript string literal. Control characters would break the
/// one-line script, so they become spaces.
fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' | '\\' => {
                quoted.push('\\');
                quoted.push(character);
            }
            character if character.is_control() => quoted.push(' '),
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// Posts the notification the best way available, without waiting for it
/// and without ever failing the caller.
pub fn post(notification: Notification) {
    if super::bundle_notifications::available() {
        super::bundle_notifications::post(notification);
    } else {
        post_with_osascript(&notification);
    }
}

fn post_with_osascript(notification: &Notification) {
    let spawned = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script(notification))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Collected in the background so that no zombie is left.
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("notification".to_string())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
        Err(error) => eprintln!("ruche: cannot post a notification: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tab_being_looked_at_stays_quiet() {
        assert!(!should_notify(true, true));
        assert!(should_notify(false, true));
        assert!(should_notify(true, false));
        assert!(should_notify(false, false));
    }

    #[test]
    fn the_script_survives_quotes_and_line_breaks() {
        let notification = Notification {
            session: 1,
            subtitle: "my \"tab\"".to_string(),
            body: "Claude needs your permission\nto use C:\\path".to_string(),
        };
        assert_eq!(
            script(&notification),
            "display notification \"Claude needs your permission to use C:\\\\path\" \
             with title \"Ruche\" subtitle \"my \\\"tab\\\"\""
        );
    }
}
