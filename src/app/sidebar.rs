//! The left panel: one row per session, and the button that opens a new one.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Rgba, SharedString, Stateful, Window,
    div, prelude::*, pulsating_between, px, svg,
};

use super::assets;
use super::workspace::Workspace;
use crate::protocol::{ClaudeState, SessionId, SessionInfo, SessionKind};
use crate::theme::Theme;

/// Height of the strip left free at the top of the sidebar for the traffic
/// lights; it also serves as the window's drag handle.
pub(super) const TITLE_BAR_HEIGHT: f32 = 34.0;

/// Height of a tab row and of the bottom bar's button.
const ROW_HEIGHT: f32 = 32.0;

/// Corner radius of a tab: generously rounded.
const TAB_RADIUS: f32 = 10.0;

/// Side of the icon in the new-tab button, and of the one that closes a tab.
const NEW_TAB_ICON_SIZE: f32 = 18.0;
const CLOSE_ICON_SIZE: f32 = 12.0;

/// Panel labels are a notch smaller than the UI font size, as in Zed.
const LABEL_SCALE: f32 = 0.875;

/// Where a tab's session is with respect to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabState {
    /// In the pane that has the keyboard.
    Focused,
    /// In another pane.
    OnScreen,
    Hidden,
}

/// Names the hover group of a tab row: hovering the row reveals its close
/// button.
const TAB_GROUP: &str = "tab";

/// Diameter of the dot showing what Claude is doing in a tab.
const STATUS_DOT_SIZE: f32 = 8.0;

/// The dot's color: the accent while Claude works, the warning color when
/// it waits for the user, a muted one when it is done.
fn status_color(theme: &Theme, state: ClaudeState) -> Rgba {
    match state {
        ClaudeState::Working => theme.text_accent,
        ClaudeState::Waiting => theme.warning,
        ClaudeState::Done => theme.icon_muted,
    }
}

/// The dot itself; it breathes while Claude works.
fn status_dot(theme: &Theme, id: SessionId, state: ClaudeState) -> AnyElement {
    let dot = div()
        .flex_none()
        .ml(px(6.0))
        .size(px(STATUS_DOT_SIZE))
        .rounded_full()
        .bg(status_color(theme, state));
    if state != ClaudeState::Working {
        return dot.into_any_element();
    }
    dot.with_animation(
        ("working", id as usize),
        Animation::new(Duration::from_millis(1600))
            .repeat()
            .with_easing(pulsating_between(0.35, 1.0)),
        |dot, opacity| dot.opacity(opacity),
    )
    .into_any_element()
}

/// A tab being dragged to another place in the list. Also the view that
/// follows the pointer during the drag.
#[derive(Clone)]
struct DraggedTab {
    id: SessionId,
    /// Where the tab was when the drag started.
    index: usize,
    title: SharedString,
    text_color: Rgba,
    background: Rgba,
    border: Rgba,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(8.0))
            .rounded_md()
            .border_1()
            .border_color(self.border)
            .bg(self.background)
            .text_color(self.text_color)
            .child(self.title.clone())
    }
}

impl Workspace {
    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let active = self.active_session(cx);
        let tabs = div()
            .id("tabs")
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(8.0))
            .overflow_y_scroll()
            // Dropped below the last tab: goes to the end.
            .on_drop(cx.listener(|workspace, dragged: &DraggedTab, _, cx| {
                workspace.move_tab(dragged.id, usize::MAX, cx);
            }))
            .children(self.sessions.iter().enumerate().map(|(index, session)| {
                let state = if active == Some(session.id) {
                    TabState::Focused
                } else if self.is_on_screen(session.id) {
                    TabState::OnScreen
                } else {
                    TabState::Hidden
                };
                self.render_tab(index, session, state, cx)
            }));
        let new_tab = div()
            .id("new-tab")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ROW_HEIGHT))
            .rounded(px(TAB_RADIUS))
            .text_color(theme.text_muted)
            .hover(|style| style.bg(theme.element_hover).text_color(theme.text))
            .active(|style| style.bg(theme.element_active))
            .cursor_pointer()
            .on_click(cx.listener(|workspace, _, _, cx| {
                workspace.new_session(SessionKind::Claude, cx);
            }))
            .child(
                svg()
                    .path(assets::PLUS)
                    .size(px(NEW_TAB_ICON_SIZE))
                    .text_color(theme.text_muted),
            );
        let bottom_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .p(px(8.0))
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
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .child(tabs)
            .child(bottom_bar)
    }

    fn render_tab(
        &self,
        index: usize,
        session: &SessionInfo,
        state: TabState,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let id = session.id;
        let dragged = DraggedTab {
            id,
            index,
            title: session.title.clone().into(),
            text_color: theme.text,
            background: theme.element_selected,
            border: theme.border,
        };
        let accent = theme.text_accent;
        let renaming = matches!(&self.renaming, Some((renamed, _)) if *renamed == id);
        div()
            .id(("tab", id as usize))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            // The dragged tab takes the place of the one it is dropped on; a
            // line shows on which side it will land.
            .drag_over::<DraggedTab>(move |style, dragged, _, _| {
                let style = style.border_color(accent);
                match dragged.index.cmp(&index) {
                    std::cmp::Ordering::Greater => style.border_t_2(),
                    std::cmp::Ordering::Less => style.border_b_2(),
                    std::cmp::Ordering::Equal => style,
                }
            })
            .on_drop(cx.listener(move |workspace, dragged: &DraggedTab, _, cx| {
                workspace.move_tab(dragged.id, index, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_none()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(10.0))
            .rounded(px(TAB_RADIUS))
            .cursor_pointer()
            .group(TAB_GROUP)
            // The tab with the keyboard has its own background; tabs shown in
            // other panes keep the bright text, hidden ones are muted.
            .map(|tab| match state {
                TabState::Focused => tab.bg(theme.element_selected).text_color(theme.text),
                TabState::OnScreen => tab
                    .text_color(theme.text)
                    .hover(|style| style.bg(theme.element_hover)),
                TabState::Hidden => tab
                    .text_color(theme.text_muted)
                    .hover(|style| style.bg(theme.element_hover).text_color(theme.text)),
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
            .children(
                session
                    .claude_state
                    .map(|state| status_dot(theme, id, state)),
            )
            // A session whose process is gone says so.
            .when(session.exited.is_some(), |tab| {
                tab.child(
                    div()
                        .flex_none()
                        .pl(px(6.0))
                        .italic()
                        .text_color(theme.text_muted)
                        .child("exited"),
                )
            })
            // Shown while the row is hovered; closing asks first when
            // something still runs in the tab.
            .when(!renaming, |tab| {
                tab.child(
                    div()
                        .id(("close-tab", id as usize))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .ml(px(4.0))
                        .size(px(20.0))
                        .rounded(px(6.0))
                        .invisible()
                        .group_hover(TAB_GROUP, |style| style.visible())
                        .hover(|style| style.bg(theme.element_active))
                        .on_click(cx.listener(move |workspace, _, _, cx| {
                            workspace.close(id, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            svg()
                                .path(assets::CLOSE)
                                .size(px(CLOSE_ICON_SIZE))
                                .text_color(theme.text_muted),
                        ),
                )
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
        let y = TITLE_BAR_HEIGHT + (ROW_HEIGHT + 2.0) * index as f32 + ROW_HEIGHT / 2.0;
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
                px(8.0 + ROW_HEIGHT / 2.0),
                height - px(8.0 + ROW_HEIGHT / 2.0),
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
        // Something only the second tab's screen holds.
        cx.simulate_input("echo only-second-$((1+1))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("only-second-2")
        });

        click(tab_center(0), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            let text = screen_text(workspace, cx);
            workspace.active_session(cx) == Some(first)
                && text.contains("fake claude")
                && !text.contains("only-second-2")
        });
        click(tab_center(1), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(second)
                && screen_text(workspace, cx).contains("only-second-2")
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

    fn drag(
        from: gpui::Point<gpui::Pixels>,
        to: gpui::Point<gpui::Pixels>,
        cx: &mut VisualTestContext,
    ) {
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        // A first small move starts the drag, the second brings it over the
        // target.
        cx.simulate_mouse_move(from + point(px(0.0), px(6.0)), MouseButton::Left, none);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_mouse_up(to, MouseButton::Left, none);
    }

    #[gpui::test]
    fn dragging_a_tab_reorders_the_list(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("drag");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in [2, 3] {
            cx.simulate_keystrokes("cmd-shift-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        let ids = |workspace: &Workspace| -> Vec<SessionId> {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        };
        let before = workspace.read_with(cx, |workspace, _| ids(workspace));
        let active = workspace.read_with(cx, |workspace, cx| workspace.active_session(cx));

        // First tab onto the third: it lands after it.
        drag(tab_center(0), tab_center(2), cx);
        let expected = vec![before[1], before[2], before[0]];
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == expected);
        // Last tab onto the first: it lands before it.
        drag(tab_center(2), tab_center(0), cx);
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == before);
        // Dropped in the empty space under the tabs: goes last.
        drag(tab_center(0), tab_center(6), cx);
        let expected = vec![before[1], before[2], before[0]];
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == expected);
        // Reordering never changes which tab is on screen.
        assert_eq!(
            workspace.read_with(cx, |workspace, cx| workspace.active_session(cx)),
            active
        );
        daemon.shutdown();
    }

    #[test]
    fn each_state_has_its_theme_color() {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        assert_eq!(
            status_color(&theme, ClaudeState::Working),
            theme.text_accent
        );
        assert_eq!(status_color(&theme, ClaudeState::Waiting), theme.warning);
        assert_eq!(status_color(&theme, ClaudeState::Done), theme.icon_muted);
        // Three states the eye can tell apart.
        assert_ne!(theme.text_accent, theme.warning);
        assert_ne!(theme.warning, theme.icon_muted);
        assert_ne!(theme.text_accent, theme.icon_muted);
    }

    #[gpui::test]
    fn the_sidebar_follows_the_claude_state(cx: &mut TestAppContext) {
        use crate::protocol::{ClientMessage, HookEvent};
        let (daemon, config) = start_daemon("dot");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.sessions[0].claude_state),
            None
        );

        // Stand in for `ruche hook`, then let the sidebar draw each state
        // (the working dot is animated).
        for (event, expected) in [
            (HookEvent::UserPromptSubmit, Some(ClaudeState::Working)),
            (HookEvent::Notification, Some(ClaudeState::Waiting)),
            (HookEvent::Stop, Some(ClaudeState::Done)),
            (HookEvent::SessionEnd, None),
        ] {
            workspace.update(cx, |workspace, cx| {
                let hook = ClientMessage::Hook {
                    id,
                    event,
                    claude_session_id: None,
                    message: None,
                };
                workspace.send(hook, cx);
            });
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions[0].claude_state == expected
            });
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn clicking_tabs_with_a_split(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("sidebar-split");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // Three tabs; the first and the third share the screen.
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        cx.simulate_keystrokes("cmd-1 cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 3);
        let ids: Vec<SessionId> = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        });
        let on_screen = |workspace: &Workspace| -> Vec<bool> {
            workspace
                .sessions
                .iter()
                .map(|session| workspace.is_on_screen(session.id))
                .collect()
        };
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(on_screen(workspace), [true, false, true]);
            assert_eq!(workspace.active_session(cx), Some(ids[2]));
        });

        // A tab that is on screen: the keyboard goes to its pane, nothing
        // else moves.
        click(tab_center(0), cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.active_session(cx), Some(ids[0]));
            assert_eq!(on_screen(workspace), [true, false, true]);
        });
        // A hidden tab: it replaces the session of the focused pane.
        click(tab_center(1), cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.active_session(cx), Some(ids[1]));
            assert_eq!(on_screen(workspace), [false, true, true]);
        });
        // The sidebar draws the three states.
        cx.update(|window, cx| window.draw(cx).clear());
        daemon.shutdown();
    }
}
