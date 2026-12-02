//! The sidebar's right edge: dragging it sets the sidebar's width, or hides
//! the sidebar when it goes far to the left.

use gpui::{
    Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Stateful, Window, canvas, div, prelude::*, px,
};

use super::sidebar::{CARD_MARGIN, CARD_RADIUS, HEADER_HEIGHT};
use super::workspace::Workspace;
use crate::settings::Settings;

/// How narrow and how wide the sidebar can be dragged.
const MIN_WIDTH: f32 = 160.0;
const MAX_WIDTH: f32 = 480.0;

/// Dragged to less than this, the sidebar hides.
const HIDE_BELOW: f32 = MIN_WIDTH / 2.0;

/// What a drag leaves to the terminals, in a narrow window.
const MIN_MAIN_WIDTH: f32 = 200.0;

/// Width of the strip that grabs the edge, and of the line shown in it.
const GRIP: f32 = 8.0;
const LINE: f32 = 2.0;

/// Names the hover group of the strip: hovering it reveals the line.
const EDGE_GROUP: &str = "sidebar-edge";

/// The edge while it is dragged.
pub(super) struct EdgeDrag {
    /// Where the edge was grabbed, from the edge itself.
    offset: Pixels,
    /// The sidebar's width so far.
    width: f32,
    /// Whether releasing the edge here hides the sidebar.
    hides: bool,
}

/// The width for an edge dragged to `wanted`, in a window `window_width` wide.
fn width_for(wanted: f32, window_width: f32) -> f32 {
    let max = MAX_WIDTH.min(window_width - MIN_MAIN_WIDTH).max(MIN_WIDTH);
    wanted.clamp(MIN_WIDTH, max).round()
}

impl Workspace {
    /// How wide the sidebar is: what the settings say, or the drag under way.
    pub(super) fn sidebar_width(&self) -> f32 {
        match &self.edge_drag {
            Some(drag) => drag.width,
            None => self.settings.sidebar.width,
        }
    }

    pub(super) fn is_sidebar_shown(&self) -> bool {
        !self.sidebar_hidden && !self.edge_drag.as_ref().is_some_and(|drag| drag.hides)
    }

    /// Where the sidebar ends and the terminals begin, from the window's left.
    pub(super) fn sidebar_right(&self, window: &Window) -> Pixels {
        if self.is_sidebar_shown() {
            self.sidebar_bounds(window).right()
        } else {
            px(0.0)
        }
    }

    /// `cmd-s`: hides the sidebar, or shows it again. Lasts until the app
    /// quits.
    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edge_drag(window, cx);
        if self.sidebar_hidden {
            self.sidebar_hidden = false;
            cx.notify();
        } else {
            self.hide_sidebar(window, cx);
        }
    }

    fn hide_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_hidden = true;
        // What was open in it goes with it; a new name is kept, as when
        // clicking elsewhere.
        self.menu = None;
        self.hovered_tab = None;
        self.commit_rename(window, cx);
        cx.notify();
    }

    fn grab_edge(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if event.click_count >= 2 {
            let width = Settings::default().sidebar.width;
            self.save_sidebar_width(width, window, cx);
            return;
        }
        let width = self.sidebar_width();
        self.edge_drag = Some(EdgeDrag {
            offset: event.position.x - px(width),
            width,
            hides: false,
        });
        self.hold_resizes(true, cx);
        cx.notify();
    }

    fn drag_edge(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.edge_drag else {
            return;
        };
        cx.stop_propagation();
        if event.pressed_button != Some(MouseButton::Left) {
            // Released where nobody told.
            self.end_edge_drag(window, cx);
            return;
        }
        let wanted = f32::from(event.position.x - drag.offset);
        drag.hides = wanted < HIDE_BELOW;
        drag.width = width_for(wanted, window.viewport_size().width.into());
        cx.notify();
    }

    fn release_edge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edge_drag.is_some() {
            cx.stop_propagation();
            self.end_edge_drag(window, cx);
        }
    }

    /// The drag is over: the width goes to the settings file. When the
    /// sidebar hides, it keeps the width it had for when it comes back.
    fn end_edge_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.edge_drag.take() else {
            return;
        };
        self.hold_resizes(false, cx);
        if drag.hides {
            self.hide_sidebar(window, cx);
        } else {
            self.save_sidebar_width(drag.width, window, cx);
        }
        cx.notify();
    }

    fn save_sidebar_width(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) {
        if width != self.settings.sidebar.width {
            self.set_setting("sidebar", "width", (width as u32).into(), window, cx);
        }
    }

    /// Hears the mouse before everything else while the edge is dragged, and
    /// wherever the pointer goes. Must be painted before the rest.
    pub(super) fn render_edge_drag_listener(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let moved = workspace.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |workspace, cx| workspace.drag_edge(event, window, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        workspace.update(cx, |workspace, cx| workspace.release_edge(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The strip over the edge. It starts below the title bar, where the
    /// system moves the window on a drag, and leaves a card's round corners
    /// alone.
    pub(super) fn render_sidebar_edge(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<gpui::Div>> {
        if !self.is_sidebar_shown() {
            return None;
        }
        let end = if self.settings.sidebar.floating {
            CARD_MARGIN + CARD_RADIUS
        } else {
            0.0
        };
        let dragged = self.edge_drag.is_some();
        let line = div()
            .w(px(LINE))
            .h_full()
            .bg(self.theme.text_accent)
            .when(!dragged, |line| {
                line.invisible()
                    .group_hover(EDGE_GROUP, |style| style.visible())
            });
        Some(
            div()
                .id("sidebar-edge")
                .group(EDGE_GROUP)
                .absolute()
                .top(px(HEADER_HEIGHT))
                .bottom(px(end))
                .left(self.sidebar_right(window) - px(GRIP / 2.0))
                .w(px(GRIP))
                .flex()
                .justify_center()
                .occlude()
                .cursor_col_resize()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::grab_edge))
                .child(line),
        )
    }

    /// Covers the window during the drag: the pointer keeps its shape and
    /// nothing under it lights up.
    pub(super) fn render_edge_drag_cover(&self) -> Option<gpui::Div> {
        self.edge_drag
            .as_ref()
            .map(|_| div().absolute().size_full().occlude().cursor_col_resize())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::app::workspace::test_support::*;

    #[test]
    fn the_width_stays_within_bounds() {
        assert_eq!(width_for(300.4, 1100.0), 300.0);
        assert_eq!(width_for(20.0, 1100.0), MIN_WIDTH);
        assert_eq!(width_for(900.0, 1100.0), MAX_WIDTH);
        // The terminals keep some room, the sidebar its minimum.
        assert_eq!(width_for(900.0, 600.0), 400.0);
        assert_eq!(width_for(900.0, 300.0), MIN_WIDTH);
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear());
    }

    /// On the sidebar's edge, halfway down, `x` pixels to its right.
    fn on_edge(
        workspace: &Entity<Workspace>,
        x: f32,
        cx: &mut VisualTestContext,
    ) -> gpui::Point<Pixels> {
        let edge = cx.update(|window, cx| workspace.read(cx).sidebar_right(window));
        point(edge + px(x), px(300.0))
    }

    #[gpui::test]
    fn dragging_the_edge_sets_the_width(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("edge");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let saved = || std::fs::read_to_string(&config.settings_path).unwrap();
        let before = saved();
        let width = |cx: &VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.sidebar_width())
        };
        let grid = |cx: &VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                let terminal = workspace.focused_terminal().unwrap().read(cx);
                assert!(!terminal.has_selection());
                terminal.grid_size().unwrap()
            })
        };
        let grid_before = grid(cx);
        let none = Modifiers::none();

        // A click on the edge changes nothing.
        let start = on_edge(&workspace, 2.0, cx);
        cx.simulate_click(start, none);
        assert_eq!((width(cx), saved()), (220.0, before.clone()));

        // The sidebar follows the pointer, the terminal neither selects nor
        // resizes, and the file is left alone until the button is up.
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        for x in [30.0, 60.0, 130.0] {
            cx.simulate_mouse_move(start + point(px(x), px(5.0)), MouseButton::Left, none);
            draw(cx);
            assert_eq!(width(cx), 220.0 + x);
            assert_eq!(grid(cx), grid_before);
            assert_eq!(saved(), before);
        }
        // Past the maximum, then out of the window.
        cx.simulate_mouse_move(point(px(900.0), px(300.0)), MouseButton::Left, none);
        assert_eq!(width(cx), MAX_WIDTH);
        cx.simulate_mouse_move(start + point(px(130.0), px(0.0)), MouseButton::Left, none);
        cx.simulate_mouse_up(start + point(px(130.0), px(0.0)), MouseButton::Left, none);
        draw(cx);
        assert_eq!(width(cx), 350.0);
        assert_eq!(
            Settings::load_from(&config.settings_path).sidebar.width,
            350.0
        );
        assert!(grid(cx).0 < grid_before.0);

        // The pointer is free again.
        cx.simulate_mouse_move(point(px(600.0), px(300.0)), None, none);
        assert_eq!(width(cx), 350.0);

        // A double click puts the default back.
        let edge = on_edge(&workspace, 0.0, cx);
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: edge,
                modifiers: none,
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position: edge,
                modifiers: none,
                click_count,
            });
        }
        draw(cx);
        assert_eq!(width(cx), 220.0);
        assert_eq!(
            Settings::load_from(&config.settings_path).sidebar.width,
            220.0
        );
        assert_eq!(grid(cx), grid_before);
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_sidebar_hides_and_comes_back(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("hide-sidebar");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let saved = || std::fs::read_to_string(&config.settings_path).unwrap();
        let before = saved();
        let columns = |cx: &mut VisualTestContext| {
            draw(cx);
            workspace.read_with(cx, |workspace, cx| {
                let terminal = workspace.focused_terminal().unwrap().read(cx);
                terminal.grid_size().unwrap().0
            })
        };
        let shown = |cx: &VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.is_sidebar_shown())
        };
        let active = |cx: &VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                let active = workspace.active_session(cx);
                workspace
                    .sessions
                    .iter()
                    .position(|session| Some(session.id) == active)
            })
        };
        let with_sidebar = columns(cx);

        // A name being typed is kept, and the keyboard goes to the terminal.
        workspace.update_in(cx, |workspace, window, cx| {
            let id = workspace.sessions[1].id;
            workspace.start_rename(id, window, cx);
        });
        draw(cx);
        cx.simulate_input("notes");
        cx.simulate_keystrokes("cmd-s");
        assert!(!shown(cx));
        let without = columns(cx);
        assert!(without > with_sidebar);
        wait_until(&workspace, cx, |workspace, _| {
            workspace.renaming.is_none() && workspace.sessions[1].title == "notes"
        });
        cx.simulate_input("echo back-$((2+3))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("back-5")
        });

        // The tabs are still a shortcut away.
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(active(cx), Some(0));
        cx.simulate_keystrokes("cmd-shift-]");
        assert_eq!(active(cx), Some(1));
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 3);
        assert_eq!(active(cx), Some(2));
        assert!(!shown(cx));
        cx.simulate_keystrokes("cmd-s");
        assert!(shown(cx));
        assert_eq!(columns(cx), with_sidebar);

        // Dragged far to the left, the edge hides it too; on the way back it
        // reappears.
        let none = Modifiers::none();
        let start = on_edge(&workspace, 0.0, cx);
        let drag_to = |x: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(300.0)), MouseButton::Left, none);
            draw(cx);
        };
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        drag_to(CARD_MARGIN + HIDE_BELOW - 5.0, cx);
        assert!(!shown(cx));
        drag_to(CARD_MARGIN + HIDE_BELOW + 5.0, cx);
        assert!(shown(cx));
        drag_to(-20.0, cx);
        assert_eq!(columns(cx), with_sidebar);
        cx.simulate_mouse_up(point(px(-20.0), px(300.0)), MouseButton::Left, none);
        assert!(!shown(cx));
        assert_eq!(columns(cx), without);
        // It comes back as wide as it was; nothing of this is saved.
        cx.simulate_keystrokes("cmd-s");
        assert_eq!(columns(cx), with_sidebar);
        assert_eq!(saved(), before);
        cx.simulate_keystrokes("cmd-s");
        let (again, cx) = open_workspace(&config, cx);
        assert!(again.read_with(cx, |workspace, _| workspace.is_sidebar_shown()));
        daemon.shutdown();
    }
}
