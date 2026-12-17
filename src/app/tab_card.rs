//! The card beside the tab under the pointer: its whole title, where it runs,
//! and what Claude Code's status line says of it. The pointer can go to it, to
//! copy the folder or the branch.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, Deferred, ElementId, FontWeight, Rgba,
    SharedString, Stateful, Task, anchored, deferred, div, ease_in_out, font, prelude::*, px,
    relative, rgb, svg,
};

use super::assets;
use super::link;
use super::prompt_history::{CLOSE_DELAY, COPIED_DURATION};
use super::runs::Run;
use super::sidebar::{LABEL_SCALE, display_title, short_path};
use super::workspace::Workspace;
use crate::checklist::{Point, PointState};
use crate::git_branch;
use crate::protocol::{ClaudeState, Color, SessionId, SessionInfo, SessionKind};
use crate::status_line::{self, StatusLine};
use crate::theme::Theme;

const CARD_WIDTH: f32 = 300.0;

/// Claude's darker orange, for the worktree a tab is in: Claude Code makes
/// them.
const WORKTREE_COLOR: u32 = 0xc15f3c;
const CARD_PADDING: f32 = 12.0;
const CARD_BORDER: f32 = 1.0;

/// Between the sidebar and the card, and between the card and the window's
/// edges.
pub(super) const CARD_GAP: f32 = 8.0;
const WINDOW_MARGIN: f32 = 8.0;

/// Text under the title, relative to the UI font size.
const DETAIL_SCALE: f32 = 0.75;

const BRANCH_ICON_SIZE: f32 = 13.0;

/// Between an icon, the text and the button of a line.
const DETAIL_GAP: f32 = 5.0;

/// Names the hover group of a line of the card: hovering it reveals the button
/// that copies it.
const DETAIL_GROUP: &str = "detail";

/// Under the pointer, a branch too long for its line shows its start for that
/// long, then slides to its end at that speed, in pixels per second.
pub(super) const SLIDE_PAUSE: Duration = Duration::from_millis(500);
pub(super) const SLIDE_SPEED: f32 = 60.0;

/// That button and its icon. It is larger than its place in the line.
pub(super) const COPY_BUTTON_SIZE: f32 = 22.0;
const COPY_ICON_SIZE: f32 = 13.0;
const COPY_OVERFLOW: f32 = 3.0;

/// How long the pointer rests on a tab before its card opens, and how long
/// after a card closed the next one opens at once.
const OPEN_DELAY: Duration = Duration::from_millis(400);
const WARM: Duration = Duration::from_millis(300);

/// How long the pointer is on another tab before its card takes the place of
/// the open one: on its way to that one, it often crosses the tab below.
const SWITCH_DELAY: Duration = Duration::from_millis(150);

/// From there, the context is close to being compacted; the status line's own
/// colors change at the same points.
const CONTEXT_WARNING: u8 = 70;
const CONTEXT_ERROR: u8 = 85;

/// The run of a checklist: its bar, the space between its parts, and the
/// track it fills.
const RUN_BAR_HEIGHT: f32 = 4.0;
const RUN_BAR_GAP: f32 = 2.0;
const RUN_TRACK_ALPHA: f32 = 0.08;

/// Its points: how many done ones and next ones show around the one worked
/// on, their lines, and their marks.
const DONE_SHOWN: usize = 3;
const NEXT_SHOWN: usize = 2;
const BLOCKED_SHOWN: usize = 2;
const POINT_HEIGHT: f32 = 22.0;
const POINT_GAP: f32 = 8.0;
const POINT_MARK_SIZE: f32 = 12.0;
const NEXT_MARK_SIZE: f32 = 7.0;
const DONE_MARK_ALPHA: f32 = 0.75;

/// The point worked on stands on the run's color, this strong, wider than the
/// other lines by its padding.
const CURRENT_ALPHA: f32 = 0.12;
const CURRENT_PADDING: f32 = 6.0;

/// The run's smaller text, its counts and times, relative to the UI font size.
const RUN_SMALL_SCALE: f32 = 0.6875;

/// What the daemon's list does not tell of a tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct TabDetails {
    branch: Option<String>,
    worktree: Option<git_branch::Worktree>,
    /// As last seen: Claude hides it behind its dialogs.
    status: Option<StatusLine>,
}

/// `parts`, with what `separator` makes between each two.
fn joined(parts: Vec<gpui::Div>, separator: impl Fn() -> gpui::Div) -> Vec<gpui::Div> {
    let mut joined = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            joined.push(separator());
        }
        joined.push(part);
    }
    joined
}

/// How long ago something was seen happen, in a few characters.
fn ago(elapsed: Duration) -> String {
    match elapsed.as_secs() / 60 {
        0 => "<1 min".to_string(),
        minutes @ 1..60 => format!("{minutes} min"),
        minutes => format!("{} h {:02}", minutes / 60, minutes % 60),
    }
}

/// The last `columns` characters of a name, an ellipsis in place of the first
/// ones: what tells two branches apart is at the end.
fn without_start(name: &str, columns: usize) -> String {
    let kept = columns.saturating_sub(1);
    let hidden = name.chars().count().saturating_sub(kept);
    std::iter::once('…')
        .chain(name.chars().skip(hidden))
        .collect()
}

/// How far the slide is when `progress` of the whole is over, of which `pause`
/// is spent at the start. All from 0 to 1.
pub(super) fn slid(progress: f32, pause: f32) -> f32 {
    ease_in_out(((progress - pause) / (1.0 - pause)).clamp(0.0, 1.0))
}

/// Where the card says a tab in `worktree` is: in its project, as if the
/// worktree were the repository itself, when Claude Code put it there, under
/// `.claude/worktrees/<name>`. One elsewhere keeps its own path.
fn project_path(cwd: &str, worktree: &git_branch::Worktree) -> String {
    if !worktree.root.starts_with(&worktree.repository) {
        return cwd.to_string();
    }
    match Path::new(cwd).strip_prefix(&worktree.root) {
        Ok(inside) if inside.as_os_str().is_empty() => worktree.repository.display().to_string(),
        Ok(inside) => worktree.repository.join(inside).display().to_string(),
        Err(_) => cwd.to_string(),
    }
}

/// The worktree a tab is in: its name after an icon, as the branch has one,
/// in Claude's darker orange as the project's path above.
fn worktree_line(worktree: &git_branch::Worktree, line: gpui::Div, room: f32) -> gpui::Div {
    let orange = rgb(WORKTREE_COLOR);
    line.debug_selector(|| "worktree".to_string())
        .max_w(px(room))
        .text_color(orange)
        .child(
            svg()
                .flex_none()
                .path(assets::FOLDER)
                .size(px(BRANCH_ICON_SIZE))
                .text_color(orange),
        )
        .child(SharedString::from(worktree.name.clone()))
}

/// What a card gives to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copied {
    Folder,
    Branch,
}

#[derive(Default)]
pub(super) struct TabCards {
    /// The tab whose card is open.
    open: Option<SessionId>,
    /// Whether the pointer is on the card, and on the line of the branch.
    has_pointer: bool,
    on_branch: bool,
    /// What was just copied from it.
    copied: Option<Copied>,
    copied_task: Option<Task<()>>,
    opening: Option<Task<()>>,
    closing: Option<Task<()>>,
    closed_at: Option<Instant>,
    details: HashMap<SessionId, TabDetails>,
}

impl TabCards {
    /// Forgets the tabs that are gone.
    pub(super) fn retain(&mut self, sessions: &[SessionInfo]) {
        self.details
            .retain(|id, _| sessions.iter().any(|session| session.id == *id));
    }

    /// The background of the account's badge in a tab's status line, as last
    /// seen.
    pub(super) fn account_color(&self, id: SessionId) -> Option<Color> {
        let status = self.details.get(&id)?.status.as_ref()?;
        let (_, badge) = status.account.as_ref()?.colors?;
        Some(badge)
    }
}

impl Workspace {
    /// The pointer came over a tab, or left it.
    pub(super) fn hover_tab(&mut self, id: SessionId, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_tab = Some(id);
            let cards = &mut self.tab_cards;
            let warm = cards
                .closed_at
                .is_some_and(|closed| closed.elapsed() < WARM);
            let delay = match cards.open {
                // Back from its card.
                Some(open) if open == id => {
                    cards.opening = None;
                    cx.notify();
                    return;
                }
                Some(_) => SWITCH_DELAY,
                None if warm => Duration::ZERO,
                None => OPEN_DELAY,
            };
            if delay.is_zero() {
                self.open_tab_card(id, cx);
            } else {
                cards.opening = Some(cx.spawn(async move |workspace, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = workspace.update(cx, |workspace, cx| workspace.open_tab_card(id, cx));
                }));
            }
        } else {
            if self.hovered_tab == Some(id) {
                self.hovered_tab = None;
                self.tab_cards.opening = None;
            }
            self.close_tab_card_soon(cx);
        }
        cx.notify();
    }

    /// Closes the card, until the pointer comes over a tab again.
    pub(super) fn close_tab_card(&mut self) {
        self.tab_cards.opening = None;
        self.put_card_away();
    }

    /// Closes the card; the one about to open still does.
    fn put_card_away(&mut self) {
        let cards = &mut self.tab_cards;
        cards.closing = None;
        cards.has_pointer = false;
        cards.on_branch = false;
        cards.copied = None;
        if cards.open.take().is_some() {
            cards.closed_at = Some(Instant::now());
        }
    }

    /// Closes the card unless the pointer is, by then, on it or on its tab.
    fn close_tab_card_soon(&mut self, cx: &mut Context<Self>) {
        self.tab_cards.closing = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(CLOSE_DELAY).await;
            let _ = workspace.update(cx, |workspace, cx| {
                let cards = &workspace.tab_cards;
                if !cards.has_pointer && cards.open != workspace.hovered_tab {
                    workspace.put_card_away();
                    cx.notify();
                }
            });
        }));
    }

    /// The pointer came over the card, or left it.
    fn hover_card(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.tab_cards.has_pointer = hovered;
        if hovered {
            self.tab_cards.opening = None;
        } else {
            self.close_tab_card_soon(cx);
        }
    }

    /// Puts a detail of the card on the clipboard and says so for a moment.
    fn copy_detail(&mut self, copied: Copied, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.tab_cards.copied = Some(copied);
        self.tab_cards.copied_task = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(COPIED_DURATION).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.tab_cards.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens a tab's card with what is known of it, and asks for the rest.
    fn open_tab_card(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        self.fetch_details(session, cx);
        self.close_tab_card();
        self.tab_cards.open = Some(id);
        cx.notify();
    }

    /// Looks at the tabs where Claude got to work since the list was `before`:
    /// their star takes the color of the account.
    pub(super) fn fetch_details_at_work(&self, before: &[SessionInfo], cx: &mut Context<Self>) {
        let works =
            |session: &SessionInfo| self.tab_claude_state(session) == Some(ClaudeState::Working);
        for session in self.sessions.iter().filter(|session| works(session)) {
            let worked = |other: &SessionInfo| other.id == session.id && works(other);
            if !before.iter().any(worked) {
                self.fetch_details(session, cx);
            }
        }
    }

    /// Asks, in the background, for what the daemon's list does not tell.
    fn fetch_details(&self, session: &SessionInfo, cx: &mut Context<Self>) {
        let (id, cwd, kind) = (session.id, session.cwd.clone(), session.kind);
        let config = self.daemon.clone();
        let found = cx.background_executor().spawn(async move {
            let screen = (kind == SessionKind::Claude)
                .then(|| link::screen(&config, id))
                .flatten();
            TabDetails {
                branch: git_branch::current(Path::new(&cwd)),
                worktree: git_branch::worktree(Path::new(&cwd)),
                status: screen
                    .and_then(|screen| status_line::read(&screen.lines, screen.cols as usize)),
            }
        });
        cx.spawn(async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update(cx, |workspace, cx| {
                let known = workspace.tab_cards.details.entry(id).or_default();
                known.branch = found.branch;
                known.worktree = found.worktree;
                known.status = found.status.or(known.status.take());
                cx.notify();
            });
        })
        .detach();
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
                .child(self.tab_card(session, details, cx)),
        )
    }

    fn tab_card(
        &self,
        session: &SessionInfo,
        details: &TabDetails,
        cx: &Context<Self>,
    ) -> Deferred {
        let theme = &self.theme;
        let detail_size = px(self.settings.ui_font_size * DETAIL_SCALE);
        let detail = || {
            div()
                .flex()
                .items_center()
                .gap(px(DETAIL_GAP))
                .font_family(self.settings.buffer_font_family.clone())
                .text_size(detail_size)
                .text_color(theme.text_faint())
        };
        // As wide as its text, so that the button comes right after; on several
        // lines past the room there is. The width is told: left to shrink, a
        // text without spaces goes down to a character per line.
        let room = CARD_WIDTH
            - 2.0 * (CARD_PADDING + CARD_BORDER)
            - DETAIL_GAP
            - (COPY_BUTTON_SIZE - 2.0 * COPY_OVERFLOW);
        let folder = |text: SharedString| {
            div()
                .debug_selector(|| "folder".to_string())
                .flex_none()
                .max_w(px(room))
                .child(text)
        };
        let title = SharedString::from(display_title(session).to_string());
        let home = crate::paths::home_dir().display().to_string();
        let orange = rgb(WORKTREE_COLOR);
        let in_worktree = details.worktree.is_some();
        let shown = match &details.worktree {
            Some(worktree) => project_path(&session.cwd, worktree),
            None => session.cwd.clone(),
        };
        let path = SharedString::from(short_path(&shown, &home));
        let exited = session.exited.map(|status| match status {
            Some(code) => format!("exited with code {code}"),
            None => "ended by a signal".to_string(),
        });
        let branch = details.branch.clone().map(|branch| {
            detail()
                .id("branch-line")
                .group(DETAIL_GROUP)
                .on_hover(cx.listener(|workspace, hovered: &bool, _, cx| {
                    workspace.tab_cards.on_branch = *hovered;
                    cx.notify();
                }))
                .text_color(theme.text_accent)
                .child(
                    svg()
                        .flex_none()
                        .path(assets::GIT_BRANCH)
                        .size(px(BRANCH_ICON_SIZE))
                        .text_color(theme.text_accent),
                )
                .child(self.branch_name(&branch, room - BRANCH_ICON_SIZE - DETAIL_GAP, cx))
                .child(self.copy_button(Copied::Branch, branch, cx))
        });
        let chips = details.status.as_ref().map(|status| self.chips(status));
        let card = div()
            .id("tab-card")
            .debug_selector(|| "tab-card".to_string())
            // Nothing in here reaches the terminal below, the keyboard
            // included.
            .occlude()
            .cursor_default()
            .on_hover(cx.listener(|workspace, hovered: &bool, _, cx| {
                workspace.hover_card(*hovered, cx);
            }))
            .w(px(CARD_WIDTH))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(CARD_PADDING))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_lg()
            .text_color(theme.text)
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .line_height(relative(1.4))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                detail()
                    .group(DETAIL_GROUP)
                    .when(in_worktree, |line| line.text_color(orange))
                    .child(folder(path))
                    .child(self.copy_button(Copied::Folder, session.cwd.clone(), cx)),
            )
            .children(
                details
                    .worktree
                    .as_ref()
                    .map(|worktree| worktree_line(worktree, detail(), room)),
            )
            .children(branch)
            .children(exited.map(|exited| detail().child(SharedString::from(exited))))
            .children(chips)
            .children(
                self.tab_run(session)
                    .map(|run| self.run_section(session, run)),
            );
        deferred(
            anchored()
                .snap_to_window_with_margin(px(WINDOW_MARGIN))
                .child(card),
        )
        .with_priority(1)
    }

    /// The checklist Claude works through: how far it is, the points done
    /// last, the one worked on with what Claude is about to do, the next ones,
    /// and those that are blocked.
    fn run_section(&self, session: &SessionInfo, run: &Run) -> gpui::Div {
        let theme = &self.theme;
        let small = px(self.settings.ui_font_size * RUN_SMALL_SCALE);
        let color = self.run_color(session, run);
        let now = Instant::now();
        let total = run.points.len();
        let done = run.count(PointState::Done);
        let blocked = run.count(PointState::Blocked);
        let to_go = total - done - blocked;
        let share = |count: usize| relative(count as f32 / total as f32);

        // The checklist, from the tab's folder when it is in there.
        let home = crate::paths::home_dir().display().to_string();
        let path = match Path::new(&run.path).strip_prefix(&session.cwd) {
            Ok(inside) => inside.display().to_string(),
            Err(_) => short_path(&run.path, &home),
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(POINT_GAP))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(self.settings.buffer_font_family.clone())
                    .text_size(small)
                    .text_color(theme.text_faint())
                    .child(path),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(done.to_string())
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.text_muted)
                            .child(format!(" / {total}")),
                    ),
            );
        let part = |count: usize, color: Rgba| {
            div()
                .flex_none()
                .h_full()
                .w(share(count))
                .rounded(px(RUN_BAR_HEIGHT / 2.0))
                .bg(color)
        };
        let bar = div()
            .flex()
            .gap(px(RUN_BAR_GAP))
            .h(px(RUN_BAR_HEIGHT))
            .rounded(px(RUN_BAR_HEIGHT / 2.0))
            .overflow_hidden()
            .bg(Rgba {
                a: RUN_TRACK_ALPHA,
                ..theme.text
            })
            .when(done > 0, |bar| bar.child(part(done, color)))
            .when(blocked > 0, |bar| bar.child(part(blocked, theme.error)));
        let mut counts = Vec::new();
        if blocked > 0 {
            counts.push(
                div()
                    .text_color(theme.error)
                    .child(format!("{blocked} blocked")),
            );
        }
        counts.push(div().child(match to_go {
            0 => "All done".to_string(),
            _ => format!("{to_go} to go"),
        }));
        let counts = div()
            .flex()
            .gap(px(DETAIL_GAP))
            .text_size(small)
            .text_color(theme.text_muted)
            .children(joined(counts, || div().child("·")));

        // Around the point worked on, in the checklist's order.
        let current = run
            .points
            .iter()
            .position(|point| point.state == PointState::Open);
        let before = &run.points[..current.unwrap_or(total)];
        let mut done_last: Vec<&Point> = before
            .iter()
            .filter(|point| point.state == PointState::Done)
            .rev()
            .take(DONE_SHOWN)
            .collect();
        done_last.reverse();
        let next: Vec<&Point> = current
            .map(|at| {
                run.points[at + 1..]
                    .iter()
                    .filter(|point| point.state == PointState::Open)
                    .take(NEXT_SHOWN)
                    .collect()
            })
            .unwrap_or_default();
        let line = || {
            div()
                .flex()
                .items_center()
                .gap(px(POINT_GAP))
                .h(px(POINT_HEIGHT))
        };
        let label = |point: &Point| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(point.label.clone())
        };
        let time = |elapsed: Duration| div().flex_none().text_size(small).child(ago(elapsed));
        let mark = || {
            div()
                .flex_none()
                .size(px(POINT_MARK_SIZE))
                .flex()
                .items_center()
                .justify_center()
        };
        let done_lines = done_last.into_iter().map(|point| {
            line()
                .text_color(theme.text_faint())
                .child(
                    svg()
                        .flex_none()
                        .path(assets::CHECK)
                        .size(px(POINT_MARK_SIZE))
                        .text_color(Rgba {
                            a: DONE_MARK_ALPHA,
                            ..theme.success
                        }),
                )
                .child(label(point))
                .children(
                    run.ticked_at
                        .get(&point.label)
                        .map(|ticked| time(now - *ticked)),
                )
        });
        let current_block = current.map(|at| {
            let doing = self.doing(session.id).map(str::to_string);
            div()
                .debug_selector(|| "run-current".to_string())
                .flex()
                .flex_col()
                .mx(px(-CURRENT_PADDING))
                .px(px(CURRENT_PADDING))
                .rounded(px(8.0))
                .bg(Rgba {
                    a: CURRENT_ALPHA,
                    ..color
                })
                .child(
                    line()
                        .child(mark().children(self.render_status_of(session.id)))
                        .child(label(&run.points[at]).font_weight(FontWeight::SEMIBOLD))
                        .children(
                            run.current_since()
                                .map(|since| time(now - since).text_color(color)),
                        ),
                )
                .children(doing.map(|doing| {
                    div()
                        .pl(px(POINT_MARK_SIZE + POINT_GAP))
                        .pb(px(CURRENT_PADDING))
                        .min_w_0()
                        .truncate()
                        .font_family(self.settings.buffer_font_family.clone())
                        .text_size(small)
                        .text_color(theme.text_muted)
                        .child(doing)
                }))
        });
        let next_lines = next.into_iter().map(|point| {
            line()
                .text_color(theme.text_muted)
                .child(
                    mark().child(
                        div()
                            .size(px(NEXT_MARK_SIZE))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.icon_muted),
                    ),
                )
                .child(label(point))
        });
        let blocked_points: Vec<&Point> = run
            .points
            .iter()
            .filter(|point| point.state == PointState::Blocked)
            .collect();
        let hidden = blocked_points.len().saturating_sub(BLOCKED_SHOWN);
        let blocked_lines = blocked_points.into_iter().take(BLOCKED_SHOWN).map(|point| {
            line()
                .child(
                    svg()
                        .flex_none()
                        .path(assets::PROHIBIT)
                        .size(px(POINT_MARK_SIZE))
                        .text_color(theme.error),
                )
                .child(label(point))
        });
        let blocked_footer = (blocked > 0).then(|| {
            div()
                .mt(px(CURRENT_PADDING))
                .pt(px(POINT_GAP / 2.0))
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .children(blocked_lines)
                .when(hidden > 0, |footer| {
                    footer.child(
                        div()
                            .text_size(small)
                            .text_color(theme.text_muted)
                            .child(format!("{hidden} more blocked")),
                    )
                })
        });

        div()
            .debug_selector(|| "tab-run".to_string())
            .flex()
            .flex_col()
            .gap(px(DETAIL_GAP))
            .mt(px(CURRENT_PADDING))
            .pt(px(POINT_GAP))
            .border_t_1()
            .border_color(theme.border)
            .child(header)
            .child(bar)
            .child(counts)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(self.settings.ui_font_size * DETAIL_SCALE))
                    .children(done_lines)
                    .children(current_block)
                    .children(next_lines)
                    .children(blocked_footer),
            )
    }

    /// A branch, always on one line. One too long for the `room` there is loses
    /// its start; under the pointer it shows it, then slides to its end.
    fn branch_name(&self, branch: &str, room: f32, cx: &Context<Self>) -> gpui::Div {
        // In the terminal's font every character is as wide.
        let text_system = cx.text_system();
        let family = SharedString::from(self.settings.buffer_font_family.clone());
        let size = px(self.settings.ui_font_size * DETAIL_SCALE);
        let character = text_system
            .advance(text_system.resolve_font(&font(family)), size, 'm')
            .map_or(size * 0.6, |advance| advance.width);
        let columns = (px(room) / character).floor() as usize;
        let length = branch.chars().count();
        let name = SharedString::from(branch.to_string());

        let line = div()
            .debug_selector(|| "branch".to_string())
            .flex_none()
            .whitespace_nowrap();
        if length <= columns {
            return line.child(name);
        }
        let line = line.w(px(room)).overflow_hidden();
        if !self.tab_cards.on_branch {
            return line.child(SharedString::from(without_start(branch, columns)));
        }
        let hidden = character * length as f32 - px(room);
        let slide = Duration::from_secs_f32(f32::from(hidden) / SLIDE_SPEED);
        let whole = SLIDE_PAUSE + slide;
        let pause = SLIDE_PAUSE.div_duration_f32(whole);
        line.child(
            div()
                .debug_selector(|| "sliding-branch".to_string())
                .relative()
                .child(name)
                .with_animation(
                    "slide",
                    Animation::new(whole).with_easing(move |progress| slid(progress, pause)),
                    move |name, slid| name.left(-hidden * slid),
                ),
        )
    }

    /// Copies `text`. Shown while its line is hovered; a check then takes the
    /// place of the icon for a moment.
    fn copy_button(&self, what: Copied, text: String, cx: &Context<Self>) -> Stateful<gpui::Div> {
        let copied = self.tab_cards.copied == Some(what);
        let name = match what {
            Copied::Folder => "copy-folder",
            Copied::Branch => "copy-branch",
        };
        copy_button(name, DETAIL_GROUP, copied, &self.theme)
            .debug_selector(|| name.to_string())
            .m(px(-COPY_OVERFLOW))
            .on_click(cx.listener(move |workspace, _, _, cx| {
                workspace.copy_detail(what, text.clone(), cx);
                cx.stop_propagation();
            }))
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

/// A button that copies, shown while its line, the hover group `group`, is
/// under the pointer. Once it has `copied`, a check takes the icon's place.
pub(super) fn copy_button(
    id: impl Into<ElementId>,
    group: &'static str,
    copied: bool,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    let (icon, color) = if copied {
        (assets::CHECK, theme.success)
    } else {
        (assets::COPY, theme.text_muted)
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(COPY_BUTTON_SIZE))
        .rounded(px(6.0))
        .when(!copied, |button| {
            button
                .invisible()
                .group_hover(group, |style| style.visible())
        })
        .cursor_pointer()
        .hover(|style| style.bg(theme.element_hover))
        .active(|style| style.bg(theme.element_active))
        .child(svg().path(icon).size(px(COPY_ICON_SIZE)).text_color(color))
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
    fn a_run_fills_its_tab_and_shows_in_its_card(cx: &mut TestAppContext) {
        use crate::protocol::{ClientMessage, HookEvent};

        let (daemon, config) = start_daemon("tab-card-run");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let todo = config.state_dir.join("TODO.md");
        let write = |text: &str| std::fs::write(&todo, text).unwrap();
        write("- [x] one\n- [ ] two\n- [ ] ⛔ three\n- [ ] four\n");
        // What Claude's hooks tell, as they would.
        let hook = |event, doing: Option<&str>, checklist: bool| ClientMessage::Hook {
            id,
            event,
            claude_session_id: None,
            message: None,
            cwd: None,
            config_dir: None,
            doing: doing.map(str::to_string),
            checklist: checklist.then(|| todo.display().to_string()),
        };
        let send = |message: ClientMessage, cx: &mut VisualTestContext| {
            workspace.update(cx, |workspace, cx| workspace.send(message, cx));
        };
        let done = |workspace: &Workspace| {
            let session = &workspace.sessions[0];
            workspace
                .tab_run(session)
                .map(|run| run.count(PointState::Done))
        };
        send(hook(HookEvent::UserPromptSubmit, None, false), cx);
        send(
            hook(HookEvent::PreToolUse, Some("Run the tests"), false),
            cx,
        );
        send(hook(HookEvent::PostToolUse, None, true), cx);
        wait_until(&workspace, cx, |workspace, _| done(workspace) == Some(1));

        // A quarter done: the fill takes a quarter of the tab, the count shows.
        let share = |cx: &mut VisualTestContext| {
            let tab = drawn_bounds("tab-0", cx).unwrap();
            drawn_bounds("run-fill", cx).unwrap().size.width / tab.size.width
        };
        assert!((share(cx) - 0.25).abs() < 0.01, "{}", share(cx));
        assert!(drawn_bounds("run-count", cx).is_some());
        write("- [x] one\n- [x] two\n- [ ] ⛔ three\n- [ ] four\n");
        send(hook(HookEvent::PostToolUse, None, true), cx);
        wait_until(&workspace, cx, |workspace, _| done(workspace) == Some(2));
        assert!((share(cx) - 0.5).abs() < 0.01, "{}", share(cx));

        // Its card tells the run, the point worked on first.
        let tab = drawn_bounds("tab-0", cx).unwrap().center();
        cx.simulate_mouse_move(tab, None, Modifiers::none());
        cx.executor().advance_clock(OPEN_DELAY);
        cx.run_until_parked();
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&id)
        });
        assert_eq!(open_card(&workspace, cx), Some(id));
        let working = drawn_bounds("tab-run", cx).unwrap();
        assert!(drawn_bounds("run-current", cx).is_some());

        // Nothing left to work on but a blocked point: no point is current,
        // and the card shows one more done in its place. (GPUI keeps the
        // bounds of what is no longer drawn: the run's height tells.)
        write("- [x] one\n- [x] two\n- [ ] ⛔ three\n- [x] four\n");
        send(hook(HookEvent::PostToolUse, None, true), cx);
        wait_until(&workspace, cx, |workspace, _| done(workspace) == Some(3));
        let over = drawn_bounds("tab-run", cx).unwrap();
        assert!(
            over.size.height < working.size.height,
            "{over:?} {working:?}"
        );
        daemon.shutdown();
    }

    #[test]
    fn how_long_ago_in_a_few_characters() {
        let minutes = |minutes: u64| ago(Duration::from_secs(minutes * 60 + 7));
        assert_eq!(minutes(0), "<1 min");
        assert_eq!(minutes(17), "17 min");
        assert_eq!(minutes(134), "2 h 14");
        assert_eq!(minutes(605), "10 h 05");
    }

    #[gpui::test]
    fn a_shaking_tab_whose_card_is_open_can_be_clicked(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("tab-card-shaking");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        workspace.update(cx, |workspace, cx| {
            workspace.settings.sidebar.waiting_animation = crate::settings::WaitingAnimation::Shake;
            workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
            cx.notify();
        });
        draw(cx);
        let on_first = drawn_bounds("tab-0", cx).unwrap().center();

        // Resting on it opens its card.
        cx.simulate_mouse_move(on_first, None, Modifiers::none());
        cx.executor().advance_clock(OPEN_DELAY);
        cx.run_until_parked();
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&first)
        });
        draw(cx);
        assert_eq!(open_card(&workspace, cx), Some(first));

        // The press closes the card; the click still lands.
        cx.simulate_mouse_down(on_first, MouseButton::Left, Modifiers::none());
        draw(cx);
        cx.simulate_mouse_up(on_first, MouseButton::Left, Modifiers::none());
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(first)
        });
        daemon.shutdown();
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
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let [first, second] = workspace.read_with(cx, |workspace, _| {
            [workspace.sessions[0].id, workspace.sessions[1].id]
        });
        // A status line on the first tab, the Claude one, now hidden.
        print_status_line(&workspace, first, cx);
        let status = wait_for_status(&config, first);
        assert_eq!(status.account.unwrap().name, "celavi");
        draw(cx);

        let none = Modifiers::none();
        let [on_first, on_second] =
            ["tab-0", "tab-1"].map(|name| drawn_bounds(name, cx).unwrap().center());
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
        let card = drawn_bounds("tab-card", cx).unwrap();
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_right(window));
        assert_eq!(card.left(), sidebar + px(CARD_GAP));
        assert_eq!(card.top(), drawn_bounds("tab-0", cx).unwrap().top());

        // The next one takes its place; a shell has no status line.
        cx.simulate_mouse_move(on_second, None, none);
        assert_eq!(open_card(&workspace, cx), Some(first));
        cx.executor().advance_clock(SWITCH_DELAY);
        cx.run_until_parked();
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

    #[gpui::test]
    fn the_card_tells_the_worktree_claude_is_in(cx: &mut TestAppContext) {
        use crate::protocol::{ClientMessage, HookEvent};
        let (daemon, config) = start_daemon("tab-card-worktree");
        // A repository, and a worktree Claude Code added to it.
        let repository = config.state_dir.join("repo");
        let worktree = repository.join(".claude/worktrees/fix");
        let git_dir = repository.join(".git/worktrees/fix");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/fix-it").unwrap();
        let gitdir = format!("gitdir: {}", git_dir.display());
        std::fs::write(worktree.join(".git"), gitdir).unwrap();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        // Claude tells where it is.
        let cwd = worktree.display().to_string();
        workspace.update(cx, |workspace, cx| {
            let hook = ClientMessage::Hook {
                id,
                event: HookEvent::PostToolUse,
                claude_session_id: None,
                message: None,
                cwd: Some(cwd.clone()),
                config_dir: None,
                doing: None,
                checklist: None,
            };
            workspace.send(hook, cx);
        });
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions[0].cwd == cwd
        });
        draw(cx);

        let on_tab = drawn_bounds("tab-0", cx).unwrap().center();
        cx.simulate_mouse_move(on_tab, None, Modifiers::none());
        cx.executor().advance_clock(OPEN_DELAY);
        cx.run_until_parked();
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&id)
        });
        draw(cx);
        workspace.read_with(cx, |workspace, _| {
            let details = &workspace.tab_cards.details[&id];
            assert_eq!(details.branch.as_deref(), Some("fix-it"));
            let found = details.worktree.as_ref().unwrap();
            assert_eq!(
                (found.name.as_str(), &found.repository),
                ("fix", &repository)
            );
        });
        assert!(drawn_bounds("worktree", cx).is_some());
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_claude_at_work_takes_the_color_of_its_account(cx: &mut TestAppContext) {
        use crate::protocol::{ClientMessage, HookEvent};
        let (daemon, config) = start_daemon("account-color");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        print_status_line(&workspace, id, cx);
        wait_for_status(&config, id);
        let coral = gpui::rgb(0xff5e3a);
        workspace.read_with(cx, |workspace, _| {
            assert_ne!(workspace.working_color(id), coral);
        });
        // Nobody hovers the tab: getting to work is enough.
        workspace.update(cx, |workspace, cx| {
            let hook = ClientMessage::Hook {
                id,
                event: HookEvent::UserPromptSubmit,
                claude_session_id: None,
                message: None,
                cwd: None,
                config_dir: None,
                doing: None,
                checklist: None,
            };
            workspace.send(hook, cx);
        });
        wait_until(&workspace, cx, |workspace, _| {
            workspace.working_color(id) == coral
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_card_opens_whatever_the_pointer_crossed_before(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("tab-card-cross");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in 2..=3 {
            cx.simulate_keystrokes("cmd-alt-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        draw(cx);
        let ids = workspace.read_with(cx, |workspace, _| {
            let ids = workspace.sessions.iter().map(|session| session.id);
            ids.collect::<Vec<_>>()
        });
        let none = Modifiers::none();
        let tabs = ["tab-0", "tab-1", "tab-2"].map(|name| drawn_bounds(name, cx).unwrap().center());
        // In small steps, as the time passes for real: what was planned when
        // a tab was left comes due while the next one is under the pointer.
        let rest = |delay: Duration, cx: &mut VisualTestContext| {
            let step = Duration::from_millis(10);
            for _ in 0..delay.as_millis() / step.as_millis() {
                cx.executor().advance_clock(step);
                cx.run_until_parked();
                draw(cx);
            }
        };
        // Down the list, no card open yet.
        for tab in tabs {
            cx.simulate_mouse_move(tab, None, none);
            rest(Duration::from_millis(50), cx);
        }
        rest(OPEN_DELAY, cx);
        assert_eq!(open_card(&workspace, cx), Some(ids[2]));
        // Back up, through a stop on the way shorter than the switch.
        cx.simulate_mouse_move(tabs[1], None, none);
        rest(SWITCH_DELAY - Duration::from_millis(20), cx);
        cx.simulate_mouse_move(tabs[0], None, none);
        rest(OPEN_DELAY, cx);
        assert_eq!(open_card(&workspace, cx), Some(ids[0]));
        daemon.shutdown();
    }

    #[test]
    fn a_worktree_of_claude_code_shows_as_its_project() {
        use std::path::PathBuf;
        let worktree = git_branch::Worktree {
            name: "fix".to_string(),
            root: PathBuf::from("/code/app/.claude/worktrees/fix"),
            repository: PathBuf::from("/code/app"),
        };
        let shown = |cwd: &str| project_path(cwd, &worktree);
        assert_eq!(shown("/code/app/.claude/worktrees/fix"), "/code/app");
        assert_eq!(
            shown("/code/app/.claude/worktrees/fix/src/ui"),
            "/code/app/src/ui"
        );
        // One elsewhere keeps its own path.
        let elsewhere = git_branch::Worktree {
            root: PathBuf::from("/code/app-fix"),
            ..worktree.clone()
        };
        assert_eq!(
            project_path("/code/app-fix/src", &elsewhere),
            "/code/app-fix/src"
        );
    }

    #[test]
    fn a_long_branch_loses_its_start_and_slides_to_its_end() {
        let branch = "feat/creative-print-editor-carousel";
        assert_eq!(without_start(branch, 10), "…-carousel");
        assert_eq!(without_start("été/œuvre", 6), "…œuvre");
        assert_eq!(without_start(branch, 0), "…");

        // A quarter of the time at the start, then to the end and no further.
        assert_eq!((slid(0.0, 0.25), slid(0.25, 0.25)), (0.0, 0.0));
        assert!(slid(0.4, 0.25) < slid(0.6, 0.25));
        assert_eq!(slid(1.0, 0.25), 1.0);
    }

    #[gpui::test]
    fn the_pointer_goes_to_the_card_to_copy_from_it(cx: &mut TestAppContext) {
        const BRANCH: &str = "feat/creative-print-editor-carousel-screencasts";
        let (daemon, config) = start_daemon("tab-card-copy");
        std::fs::create_dir_all(config.state_dir.join(".git")).unwrap();
        std::fs::write(
            config.state_dir.join(".git/HEAD"),
            format!("ref: refs/heads/{BRANCH}"),
        )
        .unwrap();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        draw(cx);
        let none = Modifiers::none();
        let [on_first, on_second] =
            ["tab-0", "tab-1"].map(|name| drawn_bounds(name, cx).unwrap().center());
        let wait = |delay: Duration, cx: &mut VisualTestContext| {
            cx.executor().advance_clock(delay);
            cx.run_until_parked();
            draw(cx);
        };
        cx.simulate_mouse_move(on_first, None, none);
        wait(OPEN_DELAY, cx);
        wait_until(&workspace, cx, |workspace, _| {
            workspace.tab_cards.details.contains_key(&first)
        });
        draw(cx);

        // On its way, the pointer crosses the tab below, then the gap.
        let folder = drawn_bounds("copy-folder", cx).unwrap().center();
        let branch = drawn_bounds("copy-branch", cx).unwrap().center();
        cx.simulate_mouse_move(on_second, None, none);
        wait(SWITCH_DELAY / 2, cx);
        let gap = point(
            drawn_bounds("tab-card", cx).unwrap().left() - px(4.0),
            folder.y,
        );
        cx.simulate_mouse_move(gap, None, none);
        wait(CLOSE_DELAY / 2, cx);
        cx.simulate_mouse_move(folder, None, none);
        wait(CLOSE_DELAY * 4, cx);
        assert_eq!(open_card(&workspace, cx), Some(first));

        // The branch is on one line, the folder on as many as it needs; each has
        // its button right after, within the card.
        let card = drawn_bounds("tab-card", cx).unwrap();
        let check_lines = |cx: &mut VisualTestContext| {
            let one_line = px(25.0);
            for (text, button, highest) in [
                ("branch", "copy-branch", one_line),
                ("folder", "copy-folder", px(80.0)),
            ] {
                let text = drawn_bounds(text, cx).unwrap();
                let button = drawn_bounds(button, cx).unwrap();
                assert!(text.size.width > card.size.width * 0.7, "{text:?}");
                assert!(text.size.height < highest, "{text:?}");
                assert!(button.left() >= text.right(), "{text:?} {button:?}");
                assert!(
                    button.left() - text.right() < px(6.0),
                    "{text:?} {button:?}"
                );
                assert!(button.right() <= card.right() - px(8.0), "{button:?}");
            }
        };
        check_lines(cx);
        // The same once drawn again.
        draw(cx);
        check_lines(cx);
        assert_eq!(drawn_bounds("sliding-branch", cx), None);

        // Under the pointer, the branch starts from its first character. The
        // button does not move.
        cx.simulate_mouse_move(branch, None, none);
        draw(cx);
        check_lines(cx);
        let sliding = drawn_bounds("sliding-branch", cx).unwrap();
        assert_eq!(sliding.left(), drawn_bounds("branch", cx).unwrap().left());
        assert_eq!(drawn_bounds("copy-branch", cx).unwrap().center(), branch);
        cx.simulate_mouse_move(folder, None, none);
        draw(cx);
        assert!(!workspace.read_with(cx, |workspace, _| workspace.tab_cards.on_branch));

        // The whole path, not the short one it shows. The keyboard stays in
        // the terminal.
        let copied = |cx: &mut VisualTestContext| {
            let state = workspace.read_with(cx, |workspace, _| workspace.tab_cards.copied);
            (state, cx.read_from_clipboard().and_then(|item| item.text()))
        };
        let cwd = workspace.read_with(cx, |workspace, _| workspace.sessions[0].cwd.clone());
        cx.simulate_click(folder, none);
        assert_eq!(copied(cx), (Some(Copied::Folder), Some(cwd)));
        // A button is there once its line is hovered.
        cx.simulate_click(branch, none);
        assert_eq!(copied(cx).0, Some(Copied::Folder));
        cx.simulate_mouse_move(branch, None, none);
        draw(cx);
        cx.simulate_click(branch, none);
        // The whole name, not what the line shows.
        let feature = Some(BRANCH.to_string());
        assert_eq!(copied(cx), (Some(Copied::Branch), feature.clone()));
        wait(COPIED_DURATION, cx);
        assert_eq!(copied(cx), (None, feature));
        assert_eq!(open_card(&workspace, cx), Some(first));
        let has_keyboard = cx.update(|window, cx| {
            let terminal = workspace.read(cx).focused_terminal().unwrap();
            gpui::Focusable::focus_handle(terminal, cx).is_focused(window)
        });
        assert!(has_keyboard);

        // Back on the tab it stays, elsewhere it closes.
        cx.simulate_mouse_move(on_first, None, none);
        wait(CLOSE_DELAY * 2, cx);
        assert_eq!(open_card(&workspace, cx), Some(first));
        cx.simulate_mouse_move(folder, None, none);
        cx.simulate_mouse_move(point(px(900.0), px(600.0)), None, none);
        assert_eq!(open_card(&workspace, cx), Some(first));
        wait(CLOSE_DELAY, cx);
        assert_eq!(open_card(&workspace, cx), None);

        // A draft has no card: that of the tab left for it closes too.
        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        cx.simulate_mouse_move(on_first, None, none);
        wait(OPEN_DELAY, cx);
        assert_eq!(open_card(&workspace, cx), Some(first));
        let draft = workspace.read_with(cx, |workspace, _| workspace.drafts[0].id);
        workspace.update(cx, |workspace, cx| {
            workspace.hover_tab(draft, true, cx);
            workspace.hover_tab(first, false, cx);
        });
        wait(CLOSE_DELAY, cx);
        assert_eq!(open_card(&workspace, cx), None);
        daemon.shutdown();
    }

    /// Has the shell of a tab draw what Claude Code shows below its prompt.
    fn print_status_line(workspace: &Entity<Workspace>, id: SessionId, cx: &mut VisualTestContext) {
        let script = "printf '\\033[2J\\033[H'; printf '─%.0s' $(seq $(stty size | cut -d' ' -f2)); echo; printf '  \\033[48;2;255;94;58m celavi \\033[0m Opus 5.5 high ctx 42%%\\n'\r";
        workspace.update(cx, |workspace, cx| {
            let message = crate::protocol::ClientMessage::Input {
                id,
                bytes: script.as_bytes().to_vec(),
            };
            workspace.send(message, cx);
        });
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
