//! The left panel: one row per session, and the button that opens a new one.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, HighlightStyle, MouseButton,
    MouseDownEvent, Pixels, Point, Rgba, SharedString, Stateful, StyledText, TextRun, Window,
    anchored, deferred, div, font, prelude::*, px, svg,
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

/// The folder line under a tab's title, in the terminal's monospace font,
/// relative to the UI font size.
const PATH_SCALE: f32 = 0.6875;

/// Line height of a tab's title and folder lines, relative to their size.
const LINE_HEIGHT: f32 = 1.35;

/// Space above and below a tab's two lines.
const TAB_PADDING_Y: f32 = 6.0;

/// Sides: between the list and the panel's edges, and inside a tab.
const LIST_PADDING_X: f32 = 8.0;
const TAB_PADDING_X: f32 = 10.0;

/// Between the status icon and the text.
const ICON_GAP: f32 = 8.0;

/// Width over which a text too long for its tab fades out.
const FADE_WIDTH: f32 = 24.0;

/// The close button, and the room it takes at the right of a hovered tab.
const CLOSE_BUTTON_SIZE: f32 = 20.0;
const CLOSE_ROOM: f32 = CLOSE_BUTTON_SIZE + 4.0;

/// Glyphs Claude Code puts before its terminal title: a half circle turning
/// while it works, a star when idle, `>` / `*` in a mode of its own. The
/// sidebar draws its own status icon instead.
const CLAUDE_TITLE_PREFIXES: [&str; 5] = ["◐ ", "◑ ", "✳ ", "> ", "* "];

/// Height of a tab row for a UI font size: two lines and some room.
pub(super) fn tab_height(ui_font_size: f32) -> f32 {
    let lines = ui_font_size * (LABEL_SCALE + PATH_SCALE) * LINE_HEIGHT;
    (lines + 2.0 * TAB_PADDING_Y).round()
}

/// The title to show: a Claude tab's title loses the glyph Claude Code
/// prefixes it with.
fn display_title(session: &SessionInfo) -> &str {
    if session.kind != SessionKind::Claude {
        return &session.title;
    }
    CLAUDE_TITLE_PREFIXES
        .iter()
        .find_map(|prefix| session.title.strip_prefix(prefix))
        .unwrap_or(&session.title)
}

/// A directory as the folder line shows it: the home directory is `~`.
fn short_path(cwd: &str, home: &str) -> String {
    match cwd.strip_prefix(home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => cwd.to_string(),
    }
}

/// How much a glyph centered at `x` fades when the text has `available`
/// width: nothing before the fade, fully gone at the edge.
fn fade_at(x: f32, available: f32) -> f32 {
    ((x - (available - FADE_WIDTH)) / FADE_WIDTH).clamp(0.0, 1.0)
}

/// `text` on one line, its end fading out when it is wider than
/// `available`. The glyphs themselves fade, so the effect holds over the
/// translucent backgrounds of the blurred themes.
fn fading_text(
    text: SharedString,
    family: SharedString,
    size: Pixels,
    available: f32,
    window: &mut Window,
) -> StyledText {
    let run = TextRun {
        len: text.len(),
        font: font(family),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let layout = window.text_system().layout_line(&text, size, &[run], None);
    if f32::from(layout.width) <= available {
        return StyledText::new(text);
    }
    let highlights: Vec<_> = text
        .char_indices()
        .filter_map(|(start, c)| {
            let end = start + c.len_utf8();
            let middle = f32::from(layout.x_for_index(start) + layout.x_for_index(end)) / 2.0;
            let fade = fade_at(middle, available);
            (fade > 0.0).then(|| {
                let style = HighlightStyle {
                    fade_out: Some(fade),
                    ..HighlightStyle::default()
                };
                (start..end, style)
            })
        })
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

/// The status color: Claude's pink while it works (the terminal's red, as
/// Claude Code's own spinner shows in it), the warning color when it waits
/// for the user, a muted one when it is done.
fn status_color(theme: &Theme, state: ClaudeState) -> Rgba {
    match state {
        ClaudeState::Working => theme.terminal.ansi[1],
        ClaudeState::Waiting => theme.warning,
        ClaudeState::Done => theme.icon_muted,
    }
}

/// Claude Code's own "thinking" animation: a star that grows from a dot and
/// shrinks back.
const SPINNER_FRAMES: [&str; 6] = ["·", "✢", "✳", "✶", "✻", "✽"];

/// One way and back, the two ends held for two steps each.
const SPINNER_STEPS: usize = SPINNER_FRAMES.len() * 2;

/// Duration of a whole cycle, as in Claude Code.
const SPINNER_CYCLE: Duration = Duration::from_millis(2000);

/// Room kept for the star, whose frames differ in width, so that the title
/// beside it does not move.
const SPINNER_WIDTH: f32 = 14.0;

/// The frame to show at `progress` (0 to 1) of a cycle.
fn spinner_frame(progress: f32) -> &'static str {
    let step = ((progress.clamp(0.0, 1.0) * SPINNER_STEPS as f32) as usize).min(SPINNER_STEPS - 1);
    let last = SPINNER_FRAMES.len() - 1;
    SPINNER_FRAMES[if step <= last {
        step
    } else {
        SPINNER_STEPS - 1 - step
    }]
}

/// The icon at the left of a Claude tab: the animated star while Claude
/// works, a still one otherwise, in the warning color when it waits for the
/// user.
fn status_icon(theme: &Theme, id: SessionId, state: Option<ClaudeState>) -> AnyElement {
    let slot = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(SPINNER_WIDTH))
        .text_color(state.map_or(theme.icon_muted, |state| status_color(theme, state)));
    if state != Some(ClaudeState::Working) {
        return slot.child("✳").into_any_element();
    }
    slot.with_animation(
        ("working", id as usize),
        Animation::new(SPINNER_CYCLE).repeat(),
        |spinner, progress| spinner.child(spinner_frame(progress)),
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
    pub(super) fn render_sidebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let active = self.active_session(cx);
        let tabs = div()
            .id("tabs")
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(LIST_PADDING_X))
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
                self.render_tab(index, session, state, window, cx)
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
            .children(
                self.tab_menu
                    .map(|(id, position)| self.render_tab_menu(id, position, cx)),
            )
    }

    /// The menu a right click on a Claude tab opens. A click anywhere else
    /// closes it.
    fn render_tab_menu(
        &self,
        id: SessionId,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let add_folder = div()
            .id("add-folder")
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|style| style.bg(theme.element_hover))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.tab_menu = None;
                workspace.add_folder(id, window, cx);
                cx.notify();
            }))
            .child("Add Folder to Claude…");
        let menu = div()
            .id("tab-menu")
            .occlude()
            .p(px(4.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|workspace, _, _, cx| {
                workspace.tab_menu = None;
                cx.notify();
            }))
            .child(add_folder);
        deferred(anchored().position(position).child(menu)).with_priority(1)
    }

    fn render_tab(
        &self,
        index: usize,
        session: &SessionInfo,
        state: TabState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let id = session.id;
        let title: SharedString = display_title(session).to_string().into();
        let dragged = DraggedTab {
            id,
            index,
            title: title.clone(),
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
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ICON_GAP))
            .h(px(tab_height(self.settings.ui_font_size)))
            .px(px(TAB_PADDING_X))
            .rounded(px(TAB_RADIUS))
            .cursor_pointer()
            .group(TAB_GROUP)
            .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                if *hovered {
                    workspace.hovered_tab = Some(id);
                } else if workspace.hovered_tab == Some(id) {
                    workspace.hovered_tab = None;
                }
                cx.notify();
            }))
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
            // Claude Code can be handed more folders while it runs.
            .when(
                session.kind == SessionKind::Claude && session.exited.is_none(),
                |tab| {
                    tab.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                            workspace.tab_menu = Some((id, event.position));
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                },
            )
            .child(match session.kind {
                SessionKind::Claude => status_icon(theme, id, session.claude_state),
                SessionKind::Shell => div().flex_none().w(px(SPINNER_WIDTH)).into_any_element(),
            })
            .child(self.render_tab_text(session, title, renaming, window))
            // Shown while the row is hovered, over the end of the text;
            // closing asks first when something still runs in the tab.
            .when(!renaming, |tab| {
                tab.child(
                    div()
                        .id(("close-tab", id as usize))
                        .absolute()
                        .right(px(TAB_PADDING_X - 4.0))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id(("close-tab-button", id as usize))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(CLOSE_BUTTON_SIZE))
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
                        ),
                )
            })
    }

    /// A tab's title, or its editor while it is renamed, over the folder;
    /// both fade out when too long, before the close button of a hovered
    /// tab.
    fn render_tab_text(
        &self,
        session: &SessionInfo,
        title: SharedString,
        renaming: bool,
        window: &mut Window,
    ) -> gpui::Div {
        let theme = &self.theme;
        let family = self.settings.ui_font_family.clone();
        let title_size = self.settings.ui_font_size * LABEL_SCALE;
        let path_size = self.settings.ui_font_size * PATH_SCALE;
        let mut available = self.settings.sidebar.width
            - 2.0 * (LIST_PADDING_X + TAB_PADDING_X)
            - SPINNER_WIDTH
            - ICON_GAP;
        if self.hovered_tab == Some(session.id) {
            available -= CLOSE_ROOM;
        }
        let home = crate::paths::home_dir().display().to_string();
        let mut path = short_path(&session.cwd, &home);
        // A session whose process is gone says so.
        if session.exited.is_some() {
            path = format!("exited · {path}");
        }
        let line = |size: f32| {
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(size))
                .line_height(px(size * LINE_HEIGHT))
        };
        let title_line = match &self.renaming {
            Some((_, editor)) if renaming => line(title_size).child(editor.clone()),
            _ => line(title_size).child(fading_text(
                title,
                family.clone().into(),
                px(title_size),
                available,
                window,
            )),
        };
        let mono = self.settings.buffer_font_family.clone();
        let path_line = line(path_size)
            .font_family(mono.clone())
            .text_color(theme.text_muted)
            .when(session.exited.is_some(), |line| line.italic())
            .child(fading_text(
                path.into(),
                mono.into(),
                px(path_size),
                available,
                window,
            ));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(title_line)
            .child(path_line)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::app::workspace::test_support::*;
    use crate::settings::Settings;

    fn click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    }

    /// The middle of the `index`th tab row.
    fn tab_center(index: usize) -> gpui::Point<gpui::Pixels> {
        let height = tab_height(Settings::default().ui_font_size);
        let y = TITLE_BAR_HEIGHT + (height + 2.0) * index as f32 + height / 2.0;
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

    fn right_click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    }

    #[gpui::test]
    fn right_clicking_a_claude_tab_opens_its_menu(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("tab-menu");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let menu = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.tab_menu.map(|(id, _)| id))
        };

        right_click(tab_center(0), cx);
        assert_eq!(menu(cx), Some(first));
        // A click elsewhere closes it.
        cx.update(|window, cx| window.draw(cx).clear());
        click(point(px(400.0), px(300.0)), cx);
        assert_eq!(menu(cx), None);

        // A plain shell has nothing to add folders to.
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        cx.update(|window, cx| window.draw(cx).clear());
        right_click(tab_center(1), cx);
        assert_eq!(menu(cx), None);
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
            theme.terminal.ansi[1]
        );
        assert_eq!(status_color(&theme, ClaudeState::Waiting), theme.warning);
        assert_eq!(status_color(&theme, ClaudeState::Done), theme.icon_muted);
        // Three states the eye can tell apart.
        assert_ne!(theme.terminal.ansi[1], theme.warning);
        assert_ne!(theme.warning, theme.icon_muted);
        assert_ne!(theme.terminal.ansi[1], theme.icon_muted);
    }

    fn info(kind: SessionKind, title: &str) -> SessionInfo {
        SessionInfo {
            id: 1,
            kind,
            title: title.to_string(),
            cwd: "/".to_string(),
            exited: None,
            claude_state: None,
        }
    }

    #[test]
    fn claude_tabs_lose_the_glyph_of_claudes_title() {
        fn shown(kind: SessionKind, title: &str) -> String {
            display_title(&info(kind, title)).to_string()
        }
        for prefix in CLAUDE_TITLE_PREFIXES {
            assert_eq!(
                shown(SessionKind::Claude, &format!("{prefix}Fix it")),
                "Fix it"
            );
        }
        assert_eq!(shown(SessionKind::Claude, "Plain"), "Plain");
        // Only the first glyph, and only in Claude tabs.
        assert_eq!(shown(SessionKind::Claude, "✳ * notes"), "* notes");
        assert_eq!(shown(SessionKind::Shell, "> prompt"), "> prompt");
    }

    #[test]
    fn the_home_directory_is_a_tilde() {
        assert_eq!(short_path("/Users/me", "/Users/me"), "~");
        assert_eq!(
            short_path("/Users/me/code/ruche", "/Users/me"),
            "~/code/ruche"
        );
        assert_eq!(
            short_path("/Users/meg/code", "/Users/me"),
            "/Users/meg/code"
        );
        assert_eq!(short_path("/tmp", "/Users/me"), "/tmp");
    }

    #[test]
    fn text_fades_over_the_last_pixels() {
        assert_eq!(fade_at(0.0, 100.0), 0.0);
        assert_eq!(fade_at(100.0 - FADE_WIDTH, 100.0), 0.0);
        assert_eq!(fade_at(100.0 - FADE_WIDTH / 2.0, 100.0), 0.5);
        assert_eq!(fade_at(100.0, 100.0), 1.0);
        assert_eq!(fade_at(140.0, 100.0), 1.0);
    }

    #[test]
    fn the_spinner_grows_then_shrinks() {
        let cycle: Vec<&str> = (0..SPINNER_STEPS)
            .map(|step| spinner_frame((step as f32 + 0.5) / SPINNER_STEPS as f32))
            .collect();
        assert_eq!(
            cycle,
            ["·", "✢", "✳", "✶", "✻", "✽", "✽", "✻", "✶", "✳", "✢", "·"]
        );
        assert_eq!(spinner_frame(0.0), "·");
        assert_eq!(spinner_frame(1.0), "·");
        assert_eq!(spinner_frame(7.5), "·");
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
                    cwd: None,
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
