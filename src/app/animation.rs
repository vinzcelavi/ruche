//! The sidebar's animations that go on and on: a working Claude's sphere and
//! the shimmer of its title, the sweep of a busy `>_`, what calls for the
//! user. They read a clock of their own, and the rows of the sidebar where
//! one shows are drawn anew a few times a second, rather than at each frame
//! of the screen.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::Context;

use super::workspace::Workspace;

/// How often the rows where something moves are drawn anew: twenty times a
/// second. Each frame still paints the whole window: with one Claude at work,
/// measured on screen, 10 fps cost 10 % of a core, 20 fps 14 %, 30 fps 19 %
/// and 60 fps 28 %.
const FRAME: Duration = Duration::from_millis(50);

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
    /// Whether something moves in the sidebar, or in the list of the Claudes
    /// when it is open: a Claude at work or that waits, a shell that runs
    /// something or has finished it.
    fn animates(&self) -> bool {
        (self.is_sidebar_shown() || self.picker.is_some())
            && self.sessions.iter().any(|session| self.moves(session))
    }

    /// Draws the rows where something moves anew every `FRAME`, while
    /// something does, then stops.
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
                        workspace.notify_moving_rows(cx);
                        // Over the window, it is no row of the sidebar's.
                        if workspace.picker.is_some() {
                            cx.notify();
                        }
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
