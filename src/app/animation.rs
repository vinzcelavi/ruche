//! The sidebar's animations that go on and on: a working Claude's sphere and
//! the shimmer of its title, the sweep of a busy `>_`, what calls for the
//! user. They read a clock of their own, and the window is drawn anew a few
//! times a second while one shows, rather than at each frame of the screen:
//! each frame lays the whole window out again.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::Context;

use super::workspace::Workspace;
use crate::protocol::ClaudeState;

/// How often the window is drawn anew while something moves in the sidebar:
/// ten times a second, enough for pixels that sparkle, as each frame lays the
/// whole sidebar out again.
const FRAME: Duration = Duration::from_millis(100);

/// The animations' clock, from when the app started.
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Seconds on the animations' clock.
pub(super) fn now() -> f64 {
    START.elapsed().as_secs_f64()
}

/// Where an animation that repeats every `cycle` is, from 0 to 1.
pub(super) fn progress(cycle: Duration) -> f32 {
    let cycle = cycle.as_secs_f64();
    (now() % cycle / cycle) as f32
}

impl Workspace {
    /// Whether something moves in the sidebar: a Claude at work or that
    /// waits, a shell that runs something or has finished it.
    fn animates(&self) -> bool {
        self.is_sidebar_shown()
            && self.sessions.iter().any(|session| {
                let alive = session.exited.is_none();
                matches!(
                    self.tab_claude_state(session),
                    Some(ClaudeState::Working | ClaudeState::Waiting)
                ) || alive
                    && (self.processes.runs(session.id) || self.processes.finished(session.id))
            })
    }

    /// Draws the window anew every `FRAME` while something moves in the
    /// sidebar, then stops.
    pub(super) fn animate(&mut self, cx: &mut Context<Self>) {
        if self.animating || cfg!(test) || !self.animates() {
            return;
        }
        self.animating = true;
        cx.spawn(async move |workspace, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let goes_on = workspace.update(cx, |workspace, cx| {
                    workspace.animating = workspace.animates();
                    if workspace.animating {
                        cx.notify();
                    }
                    workspace.animating
                });
                if !matches!(goes_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
}
