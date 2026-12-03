//! The card beside the tab under the pointer: its whole title, where it runs,
//! and what Claude Code's status line says of it.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{
    Context, Deferred, FontWeight, Rgba, SharedString, Task, anchored, deferred, div, prelude::*,
    px, relative, svg,
};

use super::assets;
use super::link;
use super::sidebar::{LABEL_SCALE, display_title, short_path};
use super::workspace::Workspace;
use crate::git_branch;
use crate::protocol::{SessionId, SessionInfo, SessionKind};
use crate::status_line::{self, StatusLine};

const CARD_WIDTH: f32 = 300.0;

/// Between the sidebar and the card, and between the card and the window's
/// edges.
pub(super) const CARD_GAP: f32 = 8.0;
const WINDOW_MARGIN: f32 = 8.0;

/// Text under the title, relative to the UI font size.
const DETAIL_SCALE: f32 = 0.75;

const BRANCH_ICON_SIZE: f32 = 13.0;

/// How long the pointer rests on a tab before its card opens, and how long
/// after a card closed the next one opens at once.
const OPEN_DELAY: Duration = Duration::from_millis(400);
const WARM: Duration = Duration::from_millis(300);

/// From there, the context is close to being compacted; the status line's own
/// colors change at the same points.
const CONTEXT_WARNING: u8 = 70;
const CONTEXT_ERROR: u8 = 85;

/// What the daemon's list does not tell of a tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TabDetails {
    branch: Option<String>,
    /// As last seen: Claude hides it behind its dialogs.
    status: Option<StatusLine>,
}

#[derive(Default)]
pub(super) struct TabCards {
    /// The tab whose card is open.
    open: Option<SessionId>,
    opening: Option<Task<()>>,
    closed_at: Option<Instant>,
    details: HashMap<SessionId, TabDetails>,
}

impl TabCards {
    /// Forgets the tabs that are gone.
    pub(super) fn retain(&mut self, sessions: &[SessionInfo]) {
        self.details
            .retain(|id, _| sessions.iter().any(|session| session.id == *id));
    }
}

impl Workspace {
    /// The pointer came over a tab, or left it.
    pub(super) fn hover_tab(&mut self, id: SessionId, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_tab = Some(id);
            let cards = &mut self.tab_cards;
            let warm = cards.open.is_some()
                || cards
                    .closed_at
                    .is_some_and(|closed| closed.elapsed() < WARM);
            if warm {
                self.open_tab_card(id, cx);
            } else {
                cards.opening = Some(cx.spawn(async move |workspace, cx| {
                    cx.background_executor().timer(OPEN_DELAY).await;
                    let _ = workspace.update(cx, |workspace, cx| workspace.open_tab_card(id, cx));
                }));
            }
        } else if self.hovered_tab == Some(id) {
            self.hovered_tab = None;
            self.close_tab_card();
        }
        cx.notify();
    }

    /// Closes the card, until the pointer comes over a tab again.
    pub(super) fn close_tab_card(&mut self) {
        self.tab_cards.opening = None;
        if self.tab_cards.open.take().is_some() {
            self.tab_cards.closed_at = Some(Instant::now());
        }
    }

    /// Opens a tab's card with what is known of it, and asks for the rest.
    fn open_tab_card(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        self.tab_cards.opening = None;
        self.tab_cards.open = Some(id);
        let config = self.daemon.clone();
        let (cwd, kind) = (session.cwd.clone(), session.kind);
        let found = cx.background_executor().spawn(async move {
            let screen = (kind == SessionKind::Claude)
                .then(|| link::screen(&config, id))
                .flatten();
            TabDetails {
                branch: git_branch::current(Path::new(&cwd)),
                status: screen
                    .and_then(|screen| status_line::read(&screen.lines, screen.cols as usize)),
            }
        });
        cx.spawn(async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update(cx, |workspace, cx| {
                let known = workspace.tab_cards.details.entry(id).or_default();
                known.branch = found.branch;
                known.status = found.status.or(known.status.take());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The card of a tab, if it is open. A child of the tab's row, placed
    /// `left` of its start.
    pub(super) fn render_tab_card(
        &self,
        session: &SessionInfo,
        left: f32,
        cx: &Context<Self>,
    ) -> Option<gpui::Div> {
        let busy = self.menu.is_some()
            || self.renaming.is_some()
            || self.settings_panel.is_some()
            || self.drag.is_some()
            || cx.has_active_drag();
        if busy || self.tab_cards.open != Some(session.id) {
            return None;
        }
        // Nothing before the answer: the card would grow under the eye.
        let details = self.tab_cards.details.get(&session.id)?;
        Some(
            div()
                .absolute()
                .top_0()
                .left(px(left))
                .child(self.tab_card(session, details)),
        )
    }

    fn tab_card(&self, session: &SessionInfo, details: &TabDetails) -> Deferred {
        let theme = &self.theme;
        let detail_size = px(self.settings.ui_font_size * DETAIL_SCALE);
        let detail = || {
            div()
                .font_family(self.settings.buffer_font_family.clone())
                .text_size(detail_size)
                .text_color(theme.text_faint())
        };
        let title = SharedString::from(display_title(session).to_string());
        let home = crate::paths::home_dir().display().to_string();
        let path = SharedString::from(short_path(&session.cwd, &home));
        let exited = session.exited.map(|status| match status {
            Some(code) => format!("exited with code {code}"),
            None => "ended by a signal".to_string(),
        });
        let branch = details.branch.clone().map(|branch| {
            detail()
                .text_color(theme.text_accent)
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg()
                        .flex_none()
                        .path(assets::GIT_BRANCH)
                        .size(px(BRANCH_ICON_SIZE))
                        .text_color(theme.text_accent),
                )
                .child(div().flex_1().min_w_0().child(SharedString::from(branch)))
        });
        let chips = details.status.as_ref().map(|status| self.chips(status));
        let card = div()
            .id("tab-card")
            .debug_selector(|| "tab-card".to_string())
            .w(px(CARD_WIDTH))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_lg()
            .text_color(theme.text)
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .line_height(relative(1.4))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(detail().child(path))
            .children(branch)
            .children(exited.map(|exited| detail().child(SharedString::from(exited))))
            .children(chips);
        deferred(
            anchored()
                .snap_to_window_with_margin(px(WINDOW_MARGIN))
                .child(card),
        )
        .with_priority(1)
    }

    /// The account, the model with its effort, and the context.
    fn chips(&self, status: &StatusLine) -> gpui::Div {
        let theme = &self.theme;
        let veil = Rgba {
            a: 0.08,
            ..theme.text
        };
        let chip = |text: String, color: Rgba, background: Rgba| {
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(background)
                .text_color(color)
                .child(SharedString::from(text))
        };
        let account = status.account.as_ref().map(|account| {
            // The badge the status line gives it.
            let (color, background) = account.colors.map_or((theme.text, veil), |(text, badge)| {
                (theme.terminal.resolve(text), theme.terminal.resolve(badge))
            });
            chip(account.name.clone(), color, background)
        });
        let model = match (&status.model, &status.effort) {
            (Some(model), Some(effort)) => Some(format!("{model} · {effort}")),
            (model, effort) => model.clone().or(effort.clone()),
        }
        .map(|model| chip(model, theme.text, veil));
        let context = status.context.map(|percent| {
            let color = match percent {
                CONTEXT_ERROR.. => theme.error,
                CONTEXT_WARNING.. => theme.warning,
                _ => theme.text,
            };
            chip(format!("{percent}% context"), color, veil)
        });
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .pt(px(6.0))
            .text_size(px(self.settings.ui_font_size * DETAIL_SCALE))
            .children(account)
            .children(model)
            .children(context)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::app::workspace::test_support::*;

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear());
    }

    fn open_card(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<SessionId> {
        workspace.read_with(cx, |workspace, _| workspace.tab_cards.open)
    }

    #[gpui::test]
    fn resting_on_a_tab_opens_its_card(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("tab-card");
        std::fs::create_dir_all(config.state_dir.join(".git")).unwrap();
        std::fs::write(
            config.state_dir.join(".git/HEAD"),
            "ref: refs/heads/feat/cards",
        )
        .unwrap();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let [first, second] = workspace.read_with(cx, |workspace, _| {
            [workspace.sessions[0].id, workspace.sessions[1].id]
        });
        // A status line on the first tab, the Claude one, now hidden.
        workspace.update(cx, |workspace, cx| {
            let script = "printf '\\033[2J\\033[H'; printf '─%.0s' $(seq $(stty size | cut -d' ' -f2)); echo; printf '  \\033[48;2;255;94;58m celavi \\033[0m Opus 5.5 high ctx 42%%\\n'\r";
            let message = crate::protocol::ClientMessage::Input {
                id: first,
                bytes: script.as_bytes().to_vec(),
            };
            workspace.send(message, cx);
        });
        let status = wait_for_status(&config, first);
        assert_eq!(status.account.unwrap().name, "celavi");
        draw(cx);

        let none = Modifiers::none();
        let [on_first, on_second] =
            ["tab-0", "tab-1"].map(|name| cx.debug_bounds(name).unwrap().center());
        let rest = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(OPEN_DELAY);
            cx.run_until_parked();
            draw(cx);
        };
        // Passing over is not resting.
        cx.simulate_mouse_move(on_first, None, none);
        assert_eq!(open_card(&workspace, cx), None);
        cx.simulate_mouse_move(point(px(700.0), px(300.0)), None, none);
        rest(cx);
        assert_eq!(open_card(&workspace, cx), None);

        cx.simulate_mouse_move(on_first, None, none);
        rest(cx);
        assert_eq!(open_card(&workspace, cx), Some(first));
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&first)
        });
        draw(cx);
        workspace.read_with(cx, |workspace, _| {
            let details = &workspace.tab_cards.details[&first];
            assert_eq!(details.branch.as_deref(), Some("feat/cards"));
            let status = details.status.as_ref().unwrap();
            assert_eq!(status.model.as_deref(), Some("Opus 5.5"));
            assert_eq!(
                (status.effort.as_deref(), status.context),
                (Some("high"), Some(42))
            );
        });
        // Beside the sidebar, level with the tab.
        let card = cx.debug_bounds("tab-card").unwrap();
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_right(window));
        assert_eq!(card.left(), sidebar + px(CARD_GAP));
        assert_eq!(card.top(), cx.debug_bounds("tab-0").unwrap().top());

        // The next one opens at once; a shell has no status line.
        cx.simulate_mouse_move(on_second, None, none);
        assert_eq!(open_card(&workspace, cx), Some(second));
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&second)
        });
        workspace.read_with(cx, |workspace, _| {
            let details = &workspace.tab_cards.details[&second];
            assert_eq!(details.branch.as_deref(), Some("feat/cards"));
            assert_eq!(details.status, None);
        });

        // A press closes it, and it stays so while the pointer does not move
        // to another tab.
        cx.simulate_mouse_down(on_second, MouseButton::Left, none);
        cx.simulate_mouse_up(on_second, MouseButton::Left, none);
        rest(cx);
        assert_eq!(open_card(&workspace, cx), None);
        // The menu takes its place.
        cx.simulate_mouse_move(on_first, None, none);
        assert_eq!(open_card(&workspace, cx), Some(first));
        cx.simulate_mouse_down(on_first, MouseButton::Right, none);
        draw(cx);
        assert_eq!(open_card(&workspace, cx), None);
        daemon.shutdown();
    }

    /// What the daemon's screen of a tab says, once it says something.
    fn wait_for_status(config: &crate::daemon::DaemonConfig, id: SessionId) -> StatusLine {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let screen = link::screen(config, id).unwrap();
            if let Some(status) = status_line::read(&screen.lines, screen.cols as usize) {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "no status line:\n{}",
                screen.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
