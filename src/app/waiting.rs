//! What reminds the user of a Claude that waits for them: its mark wiggles as
//! long as it waits, and so does Ruche's icon in the Dock, which tells how
//! many are waiting.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, Context, Svg, Task, Transformation, radians,
};

use super::sidebar::claude_state;
use super::workspace::Workspace;
use crate::protocol::{ClaudeState, SessionId};

/// A wiggle, then a rest, over and over: how long both last, and the wiggle.
const WIGGLE_CYCLE: Duration = Duration::from_millis(1600);
const WIGGLE: Duration = Duration::from_millis(600);

/// How far the mark turns, and how many times it goes back and forth.
const WIGGLE_ANGLE: f32 = 0.35;
const WIGGLE_SWINGS: f32 = 3.0;

/// How often the icon in the Dock is turned while it wiggles.
const DOCK_FRAME: Duration = Duration::from_millis(33);

/// The mark's angle at `progress` of a cycle: back and forth, less and less,
/// then still.
fn wiggle_angle(progress: f32) -> f32 {
    let wiggled = progress * WIGGLE_CYCLE.div_duration_f32(WIGGLE);
    if wiggled >= 1.0 {
        return 0.0;
    }
    WIGGLE_ANGLE * (wiggled * TAU * WIGGLE_SWINGS).sin() * (1.0 - wiggled)
}

/// A waiting mark.
pub(super) fn wiggling(mark: Svg, id: SessionId) -> AnimationElement<Svg> {
    mark.with_animation(
        ("wiggle", id as usize),
        Animation::new(WIGGLE_CYCLE).repeat(),
        |mark, progress| {
            mark.with_transformation(Transformation::rotate(radians(wiggle_angle(progress))))
        },
    )
}

impl Workspace {
    /// How many tabs wait for the user.
    pub(super) fn waiting_tabs(&self) -> usize {
        let waits = |session| claude_state(session) == Some(ClaudeState::Waiting);
        self.sessions
            .iter()
            .filter(|session| waits(session))
            .count()
    }

    /// Has the Dock show how many tabs wait, when that changed, and its icon
    /// wiggle while any does.
    pub(super) fn update_dock_badge(&mut self, cx: &mut Context<Self>) {
        let waiting = self.waiting_tabs();
        if waiting != self.dock_badge {
            self.dock_badge = waiting;
            // Out of the drawing under way.
            cx.defer(move |_| show_on_dock(waiting));
        }
        if (waiting > 0) != self.dock_wiggle.is_some() {
            self.dock_wiggle = (waiting > 0).then(|| wiggle_dock(cx));
            if waiting == 0 {
                cx.defer(|_| tilt_dock_icon(None));
            }
        }
    }
}

/// Wiggles Ruche's icon in the Dock as a waiting mark does, until dropped.
fn wiggle_dock(cx: &mut Context<Workspace>) -> Task<()> {
    cx.spawn(async move |_, cx| {
        let start = Instant::now();
        let mut shown = None;
        loop {
            cx.background_executor().timer(DOCK_FRAME).await;
            let cycles = start.elapsed().div_duration_f32(WIGGLE_CYCLE);
            let angle = wiggle_angle(cycles.fract());
            // Still between two wiggles: the Dock is left alone.
            if shown != Some(angle) {
                tilt_dock_icon(Some(angle));
                shown = Some(angle);
            }
        }
    })
}

/// Turns Ruche's icon in the Dock by `angle` radians around its center, or
/// gives the Dock back its own drawing of the icon (`None`).
fn tilt_dock_icon(angle: Option<f32>) {
    if cfg!(test) {
        return;
    }
    // SAFETY: plain AppKit calls on the shared application, which GPUI runs,
    // on the main thread, where the workspace's tasks run too.
    unsafe {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        use objc2_foundation::{NSPoint, NSRect, NSSize};
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let tile: Retained<AnyObject> = msg_send![&*app, dockTile];
        let Some(angle) = angle else {
            let none: Option<&AnyObject> = None;
            let _: () = msg_send![&*tile, setContentView: none];
            let _: () = msg_send![&*tile, display];
            return;
        };
        // The tile draws a view of ours: a frame the tile's size, holding the
        // icon, which turns inside it.
        let frame: Option<Retained<AnyObject>> = msg_send![&*tile, contentView];
        let frame = match frame {
            Some(frame) => frame,
            None => {
                let size: NSSize = msg_send![&*tile, size];
                let bounds = NSRect::new(NSPoint::new(0.0, 0.0), size);
                let frame: Retained<AnyObject> = msg_send![class!(NSView), new];
                let _: () = msg_send![&*frame, setFrame: bounds];
                let image: Retained<AnyObject> = msg_send![&*app, applicationIconImage];
                let icon: Retained<AnyObject> = msg_send![class!(NSImageView), new];
                let _: () = msg_send![&*icon, setFrame: bounds];
                let _: () = msg_send![&*icon, setImage: &*image];
                // NSImageScaleProportionallyUpOrDown.
                let _: () = msg_send![&*icon, setImageScaling: 3usize];
                let _: () = msg_send![&*frame, addSubview: &*icon];
                let _: () = msg_send![&*tile, setContentView: &*frame];
                frame
            }
        };
        let subviews: Retained<AnyObject> = msg_send![&*frame, subviews];
        let icon: Retained<AnyObject> = msg_send![&*subviews, firstObject];
        let degrees = f64::from(angle).to_degrees();
        let _: () = msg_send![&*icon, setFrameCenterRotation: degrees];
        let _: () = msg_send![&*tile, display];
    }
}

/// The number on Ruche's icon in the Dock; none for 0.
fn show_on_dock(count: usize) {
    if cfg!(test) {
        return;
    }
    let label = (count > 0).then(|| objc2_foundation::NSString::from_str(&count.to_string()));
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

    #[gpui::test]
    fn the_dock_counts_the_waiting_tabs(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("waiting");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // The number on the icon, and whether the icon wiggles.
        let badge = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
            workspace.read_with(cx, |workspace, _| {
                (workspace.dock_badge, workspace.dock_wiggle.is_some())
            })
        };
        assert_eq!(badge(cx), (0, false));
        workspace.update(cx, |workspace, cx| {
            workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
            cx.notify();
        });
        assert_eq!(badge(cx), (1, true));
        workspace.update(cx, |workspace, cx| {
            workspace.sessions[0].claude_state = Some(ClaudeState::Working);
            cx.notify();
        });
        assert_eq!(badge(cx), (0, false));
        daemon.shutdown();
    }
}
