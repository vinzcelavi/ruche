//! The left panel: one row per session, and the button that opens a new one.

use gpui::{ClickEvent, Context, Stateful, div, prelude::*, px};

use super::workspace::Workspace;
use crate::protocol::{SessionInfo, SessionKind};

/// Height of the strip left free at the top of the sidebar for the traffic
/// lights; it also serves as the window's drag handle.
const TITLE_BAR_HEIGHT: f32 = 34.0;

/// Height of a tab row and of the bottom bar's button.
const ROW_HEIGHT: f32 = 28.0;

/// Panel labels are a notch smaller than the UI font size, as in Zed.
const LABEL_SCALE: f32 = 0.875;

impl Workspace {
    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let active = self.active_session(cx);
        let tabs = div()
            .id("tabs")
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px(px(6.0))
            .overflow_y_scroll()
            .children(
                self.sessions
                    .iter()
                    .map(|session| self.render_tab(session, active == Some(session.id), cx)),
            );
        let new_tab = div()
            .id("new-tab")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ROW_HEIGHT))
            .rounded_md()
            .text_color(theme.text_muted)
            .hover(|style| style.bg(theme.element_hover).text_color(theme.text))
            .active(|style| style.bg(theme.element_active))
            .cursor_pointer()
            .on_click(cx.listener(|workspace, _, _, cx| {
                workspace.new_session(SessionKind::Claude, cx);
            }))
            .child("+");
        let bottom_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .p(px(6.0))
            .border_t_1()
            .border_color(theme.border)
            .child(new_tab);

        div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.settings.sidebar.width))
            .h_full()
            .pt(px(TITLE_BAR_HEIGHT))
            .bg(theme.panel_background)
            .border_r_1()
            .border_color(theme.border)
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .child(tabs)
            .child(bottom_bar)
    }

    fn render_tab(
        &self,
        session: &SessionInfo,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let id = session.id;
        div()
            .id(("tab", id as usize))
            .flex()
            .flex_none()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(8.0))
            .rounded_md()
            .cursor_pointer()
            .map(|tab| {
                if active {
                    tab.bg(theme.element_selected).text_color(theme.text)
                } else {
                    tab.text_color(theme.text_muted)
                        .hover(|style| style.bg(theme.element_hover).text_color(theme.text))
                }
            })
            .on_click(
                cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        workspace.start_rename(id, window, cx);
                    } else {
                        workspace.activate(id, window, cx);
                    }
                }),
            )
            .map(|tab| match &self.renaming {
                Some((renamed, editor)) if *renamed == id => tab.child(editor.clone()),
                _ => tab.child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(session.title.clone()),
                ),
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::app::workspace::test_support::*;

    fn click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    }

    /// The middle of the `index`th tab row.
    fn tab_center(index: usize) -> gpui::Point<gpui::Pixels> {
        let y = TITLE_BAR_HEIGHT + (ROW_HEIGHT + 1.0) * index as f32 + ROW_HEIGHT / 2.0;
        point(px(60.0), px(y))
    }

    #[gpui::test]
    fn the_plus_button_opens_a_tab_and_clicking_a_tab_shows_it(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("sidebar");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap());

        // The button sits at the bottom left of the window.
        let height = cx.update(|window, _| window.viewport_size().height);
        click(
            point(
                px(6.0 + ROW_HEIGHT / 2.0),
                height - px(6.0 + ROW_HEIGHT / 2.0),
            ),
            cx,
        );
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2 && screen_text(workspace, cx).contains("fake claude")
        });
        let second = workspace.read_with(cx, |workspace, cx| {
            // The new tab is last, of the Claude kind, and on screen.
            assert_eq!(workspace.sessions[1].kind, SessionKind::Claude);
            assert_eq!(workspace.active_session(cx), Some(workspace.sessions[1].id));
            workspace.sessions[1].id
        });
        assert_ne!(first, second);

        click(tab_center(0), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(first)
                && !screen_text(workspace, cx).contains("fake claude")
        });
        click(tab_center(1), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(second)
                && screen_text(workspace, cx).contains("fake claude")
        });
        daemon.shutdown();
    }

    fn double_click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
    }

    #[gpui::test]
    fn double_click_renames_a_tab(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("rename");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let automatic = workspace.read_with(cx, |workspace, _| workspace.sessions[0].title.clone());
        assert_eq!(automatic, "w-rename");
        let title_becomes = |expected: &'static str, cx: &mut VisualTestContext| {
            wait_until(&workspace, cx, move |workspace, _| {
                workspace.renaming.is_none() && workspace.sessions[0].title == expected
            });
        };

        // Typing replaces the selected title; enter commits.
        double_click(tab_center(0), cx);
        assert!(workspace.read_with(cx, |workspace, _| workspace.renaming.is_some()));
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_input("résumé!");
        cx.simulate_keystrokes("backspace enter");
        title_becomes("résumé", cx);
        // The keyboard is back in the terminal.
        cx.simulate_input("echo back-$((2+3))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("back-5")
        });

        // Escape leaves the name alone.
        double_click(tab_center(0), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_input("discarded");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        title_becomes("résumé", cx);

        // Emptying the name brings the automatic title back.
        double_click(tab_center(0), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_keystrokes("backspace enter");
        title_becomes("w-rename", cx);
        daemon.shutdown();
    }
}
