//! The switch of the settings panel that keeps the Mac awake, even with its
//! lid closed, and the coffee bean at the top of the sidebar that lights up
//! while it does. Both show what macOS says (`pmset -g`), as the setting is the whole system's: it outlives
//! Ruche, and a terminal can change it too.

use std::process::Command;
use std::time::Duration;

use gpui::{Context, prelude::*, px, svg};

use super::assets;
use super::workspace::Workspace;

const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// The window's traffic lights, which the bean is level with: their top (see
/// `window_options`) and their height.
const LIGHTS_TOP: f32 = 18.0;
const LIGHTS_HEIGHT: f32 = 14.0;

/// From the bean to the sidebar's right edge: it is above the gear.
const MARGIN_RIGHT: f32 = 16.0;
const BEAN_SIZE: f32 = 16.0;

/// Whether `pmset -g` tells that sleep is disabled. The line is not there on
/// a Mac where it never was.
fn is_disabled(report: &str) -> bool {
    report.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("SleepDisabled") && words.next() == Some("1")
    })
}

/// What macOS says now; `None` when it cannot be asked.
fn read() -> Option<bool> {
    let output = Command::new("/usr/bin/pmset").arg("-g").output().ok()?;
    output
        .status
        .success()
        .then(|| is_disabled(&String::from_utf8_lossy(&output.stdout)))
}

/// Asks for an administrator's password, in a dialog of macOS.
fn script(disabled: bool) -> String {
    let (value, what) = match disabled {
        true => (1, "keep this Mac awake, even with its lid closed"),
        false => (0, "let this Mac sleep again"),
    };
    format!(
        "do shell script \"/usr/bin/pmset -a disablesleep {value}\" \
         with prompt \"Ruche wants to {what}.\" with administrator privileges"
    )
}

/// Changing it takes root: without a word when a sudoers rule lets this very
/// command through (see the README), else once the user gave a password.
/// Cancelled, nothing changes.
fn write(disabled: bool) {
    let value = if disabled { "1" } else { "0" };
    let allowed = Command::new("/usr/bin/sudo")
        .args(["-n", "/usr/bin/pmset", "-a", "disablesleep", value])
        .output();
    if allowed.is_ok_and(|output| output.status.success()) {
        return;
    }
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", &script(disabled)])
        .output();
    match output {
        Ok(output) if output.status.success() => {}
        Ok(output) => eprintln!(
            "ruche: sleep setting unchanged: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => eprintln!("ruche: cannot run osascript: {error}"),
    }
}

impl Workspace {
    pub(super) fn watch_sleep(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |workspace, cx| {
            loop {
                let disabled = cx.background_executor().spawn(async { read() }).await;
                let updated = workspace.update(cx, |workspace, cx| {
                    workspace.show_sleep(disabled, cx);
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        })
        .detach();
    }

    fn show_sleep(&mut self, disabled: Option<bool>, cx: &mut Context<Self>) {
        if let Some(disabled) = disabled
            && disabled != self.sleep_disabled
        {
            self.sleep_disabled = disabled;
            cx.notify();
        }
    }

    pub(super) fn toggle_sleep(&mut self, cx: &mut Context<Self>) {
        // One password dialog at a time.
        if self.sleep_change.is_some() {
            return;
        }
        let disabled = !self.sleep_disabled;
        self.sleep_change = Some(cx.spawn(async move |workspace, cx| {
            let now = cx
                .background_executor()
                .spawn(async move {
                    write(disabled);
                    read()
                })
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.sleep_change = None;
                workspace.show_sleep(now, cx);
            });
        }));
    }

    /// The bean, at the right of the traffic lights.
    pub(super) fn render_keep_awake(&self) -> gpui::Div {
        let color = match self.sleep_disabled {
            true => self.theme.success,
            false => self.theme.text_muted,
        };
        gpui::div()
            .absolute()
            .top(px(LIGHTS_TOP))
            .right(px(MARGIN_RIGHT))
            .h(px(LIGHTS_HEIGHT))
            .flex()
            .items_center()
            .child(
                svg()
                    .path(assets::COFFEE_BEAN)
                    .size(px(BEAN_SIZE))
                    .text_color(color),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_of_pmset_tells_whether_sleep_is_disabled() {
        let report = |line: &str| {
            format!(
                "System-wide power settings:\n{line}Currently in use:\n standby              1\n"
            )
        };
        assert!(is_disabled(&report(" SleepDisabled\t\t1\n")));
        assert!(!is_disabled(&report(" SleepDisabled\t\t0\n")));
        assert!(!is_disabled(&report("")));
    }
}
