//! The drags that belong to the window rather than to what is under the
//! pointer. While one lasts, nothing else hears the mouse.

use gpui::{
    Context, DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent, Window, canvas, div,
    prelude::*,
};

use super::opacity_slider::OpacityDrag;
use super::sidebar_edge::EdgeDrag;
use super::workspace::Workspace;

/// What is being dragged.
pub(super) enum Drag {
    /// The sidebar's right edge.
    Edge(EdgeDrag),
    /// The opacity slider of the settings panel.
    Opacity(OpacityDrag),
}

impl Workspace {
    fn on_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        cx.stop_propagation();
        if event.pressed_button != Some(MouseButton::Left) {
            // Released where nobody told.
            self.end_drag(window, cx);
            return;
        }
        match drag {
            Drag::Edge(drag) => drag.move_to(event.position.x, window.viewport_size().width),
            Drag::Opacity(drag) => {
                drag.move_to(event.position.x);
                self.apply_window_background(window);
            }
        }
        cx.notify();
    }

    fn on_drag_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            cx.stop_propagation();
            self.end_drag(window, cx);
        }
    }

    /// Ends the drag under way, if any, and keeps its result.
    pub(super) fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Edge(drag)) => self.drop_edge(drag, window, cx),
            Some(Drag::Opacity(drag)) => self.drop_opacity(drag, window, cx),
            None => return,
        }
        cx.notify();
    }

    /// Hears the mouse before everything else, and wherever the pointer goes.
    /// Must be painted before the rest.
    pub(super) fn render_drag_listener(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let moved = workspace.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |workspace, cx| {
                            workspace.on_drag_move(event, window, cx)
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        workspace.update(cx, |workspace, cx| workspace.on_drag_release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Covers the window during a drag: the pointer keeps its shape and
    /// nothing under it lights up.
    pub(super) fn render_drag_cover(&self) -> Option<gpui::Div> {
        let cover = div().absolute().size_full().occlude();
        self.drag.as_ref().map(|drag| match drag {
            Drag::Edge(_) => cover.cursor_col_resize(),
            Drag::Opacity(_) => cover.cursor_pointer(),
        })
    }
}
