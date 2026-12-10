//! What reminds the user of a Claude that waits for them: its tab shakes as
//! long as it waits, Ruche's icon jumps in the Dock until the user comes to
//! Ruche, and the Dock tells how many are waiting, next to how many work.

use std::f32::consts::TAU;
use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use gpui::{
    Animation, AnimationElement, AnimationExt, Context, Div, ElementId, IntoElement, Rgba, Styled,
    Svg, Transformation, div, px, radians,
};

use super::workspace::Workspace;
use crate::protocol::ClaudeState;

/// A wiggle, then a rest, over and over: how long both last, and the wiggle.
const WIGGLE_CYCLE: Duration = Duration::from_millis(1600);
const WIGGLE: Duration = Duration::from_millis(600);

/// How far the mark turns, and how many times it goes back and forth.
const WIGGLE_ANGLE: f32 = 0.35;
const WIGGLE_SWINGS: f32 = 3.0;

/// How far a waiting tab moves sideways, in pixels, at most.
const SHAKE_DISTANCE: f32 = 4.0;

/// How much of the warning color a glowing tab's background takes, at most.
const GLOW_ALPHA: f32 = 0.18;

/// Where a wiggle is at `progress` of a cycle, from -1 to 1: back and forth,
/// less and less, then still.
fn wiggle(progress: f32) -> f32 {
    let wiggled = progress * WIGGLE_CYCLE.div_duration_f32(WIGGLE);
    if wiggled >= 1.0 {
        return 0.0;
    }
    (wiggled * TAU * WIGGLE_SWINGS).sin() * (1.0 - wiggled)
}

/// The mark's angle at `progress` of a cycle.
fn wiggle_angle(progress: f32) -> f32 {
    WIGGLE_ANGLE * wiggle(progress)
}

/// How much of `GLOW_ALPHA` a glowing row shows at `progress` of a cycle:
/// none, all, then none again, smoothly.
fn glow(progress: f32) -> f32 {
    (1.0 - (TAU * progress).cos()) / 2.0
}

/// `color` as the layer of a row that calls for the user shows it, at
/// `strength` of its strongest.
fn layer_color(color: Rgba, strength: f32) -> Rgba {
    Rgba {
        a: color.a * GLOW_ALPHA * strength,
        ..color
    }
}

/// A layer under the content of a row that calls for the user, tinted with
/// `color` at its strongest. The row must be positioned relative, and the
/// layer come before the row's content.
pub(super) fn tint(color: Rgba, radius: f32) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(radius))
        .bg(layer_color(color, 1.0))
}

/// The same layer, filling with `color` and fading again with the rhythm of
/// the wiggle.
pub(super) fn glowing(color: Rgba, radius: f32, id: impl Into<ElementId>) -> AnimationElement<Div> {
    tint(color, radius).with_animation(
        id,
        Animation::new(WIGGLE_CYCLE).repeat(),
        move |layer, progress| layer.bg(layer_color(color, glow(progress))),
    )
}

/// What a row that calls for the user shows: it shakes sideways, with the
/// rhythm of the wiggle. It must be positioned, as its offset is its `left`.
pub(super) fn shaking<E: Styled + IntoElement + 'static>(
    row: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    row.with_animation(
        id,
        Animation::new(WIGGLE_CYCLE).repeat(),
        |row, progress| row.left(px(SHAKE_DISTANCE * wiggle(progress))),
    )
}

/// A waiting mark. Marks drawn one over the other wiggle as one when they
/// start together, each with its own `id`.
pub(super) fn wiggling(mark: Svg, id: impl Into<ElementId>) -> AnimationElement<Svg> {
    mark.with_animation(
        id,
        Animation::new(WIGGLE_CYCLE).repeat(),
        |mark, progress| {
            mark.with_transformation(Transformation::rotate(radians(wiggle_angle(progress))))
        },
    )
}

/// What the badge on Ruche's icon in the Dock counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DockBadge {
    pub working: usize,
    pub waiting: usize,
}

impl DockBadge {
    /// Its text: the Claudes at work, then those that wait after a `!`, such
    /// as `3 · !1`. None when no Claude does either.
    fn label(self) -> Option<String> {
        match (self.working, self.waiting) {
            (0, 0) => None,
            (working, 0) => Some(working.to_string()),
            (0, waiting) => Some(format!("!{waiting}")),
            (working, waiting) => Some(format!("{working} · !{waiting}")),
        }
    }
}

impl Workspace {
    /// How many tabs have their Claude in `state`.
    fn tabs_in(&self, state: ClaudeState) -> usize {
        self.sessions
            .iter()
            .filter(|session| self.tab_claude_state(session) == Some(state))
            .count()
    }

    /// Has the Dock show how many tabs work and wait, when that changed, and
    /// Ruche's icon jump when one more waits.
    pub(super) fn update_dock_badge(&mut self, cx: &mut Context<Self>) {
        let badge = DockBadge {
            working: self.tabs_in(ClaudeState::Working),
            waiting: self.tabs_in(ClaudeState::Waiting),
        };
        if badge != self.dock_badge {
            let call = dock_call(self.dock_badge.waiting, badge.waiting);
            self.dock_badge = badge;
            // Out of the drawing under way.
            cx.defer(move |_| {
                show_on_dock(badge.label());
                if let Some(call) = call {
                    call_from_dock(call);
                }
            });
        }
    }
}

/// Whether Ruche's icon should start jumping in the Dock (`true`), or stop
/// (`false`), as the number of waiting tabs goes from `before` to `after`:
/// one more tab that waits calls the user again, none left stops the call.
fn dock_call(before: usize, after: usize) -> Option<bool> {
    if after > before {
        Some(true)
    } else if after == 0 && before > 0 {
        Some(false)
    } else {
        None
    }
}

/// The request that has Ruche's icon jump in the Dock; 0 for none.
static DOCK_CALL: AtomicIsize = AtomicIsize::new(0);

/// Has Ruche's icon jump in the Dock until the user comes to Ruche (`true`),
/// or stops it (`false`). macOS has it jump only while Ruche is not the
/// active app.
fn call_from_dock(call: bool) {
    if cfg!(test) {
        return;
    }
    // SAFETY: plain AppKit calls on the shared application, which GPUI runs,
    // on the main thread.
    unsafe {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let previous = DOCK_CALL.swap(0, Ordering::Relaxed);
        if previous != 0 {
            let _: () = msg_send![&*app, cancelUserAttentionRequest: previous];
        }
        if call {
            // NSCriticalRequest: until Ruche is active, not a single jump.
            let request: isize = msg_send![&*app, requestUserAttention: 0usize];
            DOCK_CALL.store(request, Ordering::Relaxed);
        }
    }
}

/// The badge on Ruche's icon in the Dock; `None` removes it. macOS shows it
/// only with the notifications' permission for badges, asked for the first
/// time there is one.
fn show_on_dock(label: Option<String>) {
    if cfg!(test) {
        return;
    }
    static ASKED: Once = Once::new();
    if label.is_some() && super::bundle_notifications::available() {
        ASKED.call_once(super::bundle_notifications::ask_permission);
    }
    let label = label.map(|label| objc2_foundation::NSString::from_str(&label));
    // SAFETY: plain AppKit calls on the shared application, which GPUI runs,
    // on the main thread; a missing label (nil) removes the badge.
    unsafe {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let tile: Retained<AnyObject> = msg_send![&*app, dockTile];
        let label: Option<&objc2_foundation::NSString> = label.as_deref();
        let _: () = msg_send![&*tile, setBadgeLabel: label];
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::workspace::test_support::*;

    #[test]
    fn a_waiting_tab_shakes_a_few_pixels_both_ways_then_rests() {
        let offsets: Vec<f32> = (0..1000)
            .map(|step| SHAKE_DISTANCE * wiggle(step as f32 / 1000.0))
            .collect();
        assert!(offsets.iter().any(|offset| *offset > 2.0));
        assert!(offsets.iter().any(|offset| *offset < -2.0));
        assert!(offsets.iter().all(|offset| offset.abs() <= SHAKE_DISTANCE));
        let rest = WIGGLE.div_duration_f32(WIGGLE_CYCLE);
        assert_eq!(wiggle(rest + 0.01), 0.0);
    }

    #[test]
    fn a_glowing_tab_fills_then_fades() {
        assert_eq!(glow(0.0), 0.0);
        assert!((glow(0.5) - 1.0).abs() < 1e-6);
        assert!(glow(0.999) < 0.01);
    }

    #[gpui::test]
    fn a_waiting_tab_draws_with_either_animation(cx: &mut TestAppContext) {
        use crate::settings::WaitingAnimation;
        let (daemon, config) = start_daemon("waiting-animations");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for animation in [
            WaitingAnimation::Glow,
            WaitingAnimation::Shake,
            WaitingAnimation::ShakeTint,
        ] {
            workspace.update(cx, |workspace, cx| {
                workspace.settings.sidebar.waiting_animation = animation;
                workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear());
        }
        daemon.shutdown();
    }

    #[test]
    fn a_wiggle_goes_back_and_forth_then_rests() {
        let at = |time: f32| wiggle_angle(time / WIGGLE_CYCLE.as_secs_f32());
        assert_eq!(at(0.0), 0.0);
        let wiggle = WIGGLE.as_secs_f32();
        let angles: Vec<f32> = (0..100)
            .map(|step| at(wiggle * step as f32 / 100.0))
            .collect();
        assert!(angles.iter().any(|angle| *angle > 0.1));
        assert!(angles.iter().any(|angle| *angle < -0.1));
        assert!(angles.iter().all(|angle| angle.abs() <= WIGGLE_ANGLE));
        // Then still until the next one.
        assert!(at(wiggle * 0.999).abs() < 0.01);
        assert_eq!(at(wiggle + 0.1), 0.0);
        assert_eq!(at(WIGGLE_CYCLE.as_secs_f32() * 0.999), 0.0);
    }

    #[test]
    fn the_badge_tells_the_working_then_the_waiting() {
        let badge = |working, waiting| DockBadge { working, waiting }.label();
        assert_eq!(badge(0, 0), None);
        assert_eq!(badge(3, 0).as_deref(), Some("3"));
        assert_eq!(badge(3, 1).as_deref(), Some("3 · !1"));
        assert_eq!(badge(0, 2).as_deref(), Some("!2"));
    }

    #[gpui::test]
    fn the_dock_counts_the_working_and_waiting_tabs(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("waiting");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let badge = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
            workspace.read_with(cx, |workspace, _| workspace.dock_badge)
        };
        let counts = |working, waiting| DockBadge { working, waiting };
        assert_eq!(badge(cx), counts(0, 0));
        workspace.update(cx, |workspace, cx| {
            workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
            cx.notify();
        });
        assert_eq!(badge(cx), counts(0, 1));
        workspace.update(cx, |workspace, cx| {
            workspace.sessions[0].claude_state = Some(ClaudeState::Working);
            cx.notify();
        });
        assert_eq!(badge(cx), counts(1, 0));
        workspace.update(cx, |workspace, cx| {
            workspace.sessions[0].claude_state = Some(ClaudeState::Done);
            cx.notify();
        });
        assert_eq!(badge(cx), counts(0, 0));
        daemon.shutdown();
    }

    #[test]
    fn the_dock_calls_for_each_new_waiting_tab_until_none_waits() {
        assert_eq!(dock_call(0, 1), Some(true));
        // Another one: called again, the user may have come and gone.
        assert_eq!(dock_call(1, 2), Some(true));
        // One answered, one still waits: the call goes on.
        assert_eq!(dock_call(2, 1), None);
        assert_eq!(dock_call(1, 0), Some(false));
        assert_eq!(dock_call(0, 0), None);
    }
}
