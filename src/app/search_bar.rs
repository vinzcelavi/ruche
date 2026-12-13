//! The bar at the top of a terminal that searches its history and its screen.
//! The daemon finds the text; the bar keeps which match is the current one, and
//! tells the terminal what to highlight and where to scroll.

use std::ops::Range;

use gpui::{Context, Entity, Subscription, Task, div, prelude::*, px, svg};

use super::assets;
use super::name_editor::NameEditor;
use super::terminal_view::{PADDING, TerminalView};
use crate::protocol::{HistoryPoint, Match};
use crate::screen::Screen;
use crate::theme::Theme;

const HEIGHT: f32 = 38.0;
const FIELD_HEIGHT: f32 = 26.0;
/// In a narrow pane, what the bar says is cut first.
const FIELD_MIN_WIDTH: f32 = 80.0;
const BUTTON_SIZE: f32 = 22.0;
const ICON_SIZE: f32 = 13.0;

/// The daemon tells this many matches at most, the last ones.
const MAX_MATCHES: usize = crate::daemon::session::MAX_MATCHES;

/// Part of a match on a row of the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Highlight {
    pub(super) row: usize,
    pub(super) columns: Range<usize>,
    pub(super) current: bool,
}

pub(super) struct SearchBar {
    pub(super) editor: Entity<NameEditor>,
    /// What to look for: the text of the editor, as last seen.
    pub(super) query: String,
    /// What the matches are those of. `None` before the first answer.
    answered: Option<String>,
    matches: Vec<Match>,
    /// Why there are no matches to show, when the daemon cannot search.
    error: Option<String>,
    current: Option<usize>,
    /// The current match is the last one that does not start after it: the end
    /// of the screen when the bar opened, then the match last gone to.
    anchor: HistoryPoint,
    /// The daemon is searching. What changes in the meantime is asked for once
    /// it has answered.
    pub(super) asking: bool,
    pub(super) ask_again: bool,
    /// Searches again soon: the screen changed.
    pub(super) refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SearchBar {
    pub(super) fn new(
        editor: Entity<NameEditor>,
        screen: &Screen,
        subscriptions: Vec<Subscription>,
    ) -> SearchBar {
        SearchBar {
            editor,
            query: String::new(),
            answered: None,
            matches: Vec::new(),
            error: None,
            current: None,
            anchor: HistoryPoint {
                row: first_row(screen) + u32::from(screen.rows),
                column: 0,
            },
            asking: false,
            ask_again: false,
            refresh: None,
            _subscriptions: subscriptions,
        }
    }

    /// Takes the matches of `query`. Returns whether it is a new one: its
    /// current match is then to be shown.
    pub(super) fn answer(&mut self, query: String, matches: Result<Vec<Match>, String>) -> bool {
        (self.matches, self.error) = match matches {
            Ok(matches) => (matches, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let before = self
            .matches
            .partition_point(|found| found.start <= self.anchor);
        self.current = (!self.matches.is_empty()).then(|| before.saturating_sub(1));
        self.answered.replace(query) != self.answered
    }

    /// Forgets the matches: there is nothing to look for.
    pub(super) fn clear(&mut self) {
        self.matches.clear();
        self.answered = None;
        self.error = None;
        self.current = None;
    }

    /// Goes to the match after the current one, or to the one before; past the
    /// last one comes the first.
    pub(super) fn go(&mut self, forward: bool) {
        let count = self.matches.len();
        if let Some(current) = self.current {
            let next = (current + if forward { 1 } else { count - 1 }) % count;
            self.current = Some(next);
            self.anchor = self.matches[next].start;
        }
    }

    /// How far to scroll, as `ClientMessage::Scroll` counts it, for the current
    /// match to be on screen: in its middle, unless it is there already.
    pub(super) fn scroll_to_current(&self, screen: &Screen) -> Option<i32> {
        let row = self.matches[self.current?].start.row;
        let (first, rows) = (first_row(screen), u32::from(screen.rows));
        if (first..first + rows).contains(&row) {
            return None;
        }
        let middle = row.saturating_sub(rows / 2).min(screen.history_size);
        Some(first as i32 - middle as i32)
    }

    /// The matches on screen, from the top.
    pub(super) fn highlights(&self, screen: &Screen) -> Vec<Highlight> {
        let first = first_row(screen);
        let end = first + u32::from(screen.rows);
        let from = self.matches.partition_point(|found| found.end.row < first);
        self.matches[from..]
            .iter()
            .take_while(|found| found.start.row < end)
            .enumerate()
            .flat_map(|(index, found)| {
                let rows = found.start.row.max(first)..(found.end.row + 1).min(end);
                rows.map(move |row| Highlight {
                    row: (row - first) as usize,
                    columns: if row == found.start.row {
                        found.start.column as usize
                    } else {
                        0
                    }..if row == found.end.row {
                        found.end.column as usize + 1
                    } else {
                        screen.cols as usize
                    },
                    current: self.current == Some(from + index),
                })
            })
            .collect()
    }

    /// What the bar says of the matches.
    pub(super) fn status(&self, alt_screen: bool) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        // Programs such as vim, or Claude Code in fullscreen mode, scroll by
        // themselves: the terminal has only their screen.
        let place = if alt_screen { " on screen" } else { "" };
        match (self.current, self.matches.len()) {
            (Some(current), MAX_MATCHES) => format!("{} of {MAX_MATCHES}+{place}", current + 1),
            (Some(current), count) => format!("{} of {count}{place}", current + 1),
            (None, _) if self.answered.is_some() => format!("No matches{place}"),
            (None, _) => String::new(),
        }
    }

    pub(super) fn render(
        &self,
        alt_screen: bool,
        theme: &Theme,
        cx: &mut Context<TerminalView>,
    ) -> gpui::Div {
        let button = |name: &'static str, icon: &'static str, forward: bool| {
            div()
                .id(name)
                .debug_selector(|| name.to_string())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(BUTTON_SIZE))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme.element_hover))
                .active(|style| style.bg(theme.element_active))
                .on_click(cx.listener(move |view, _, _, cx| view.go_to_match(forward, cx)))
                .child(
                    svg()
                        .path(icon)
                        .size(px(ICON_SIZE))
                        .text_color(theme.text_muted),
                )
        };
        div()
            .debug_selector(|| "search-bar".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(HEIGHT))
            .px(px(PADDING))
            .border_b_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w(px(FIELD_MIN_WIDTH))
                    .h(px(FIELD_HEIGHT))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .child(self.editor.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "search-status".to_string())
                    .px(px(6.0))
                    .truncate()
                    .text_color(if self.error.is_some() {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .child(self.status(alt_screen)),
            )
            .child(button("previous-match", assets::CARET_UP, false))
            .child(button("next-match", assets::CARET_DOWN, true))
    }
}

/// The first row on screen, counted from the top of the history.
fn first_row(screen: &Screen) -> u32 {
    screen.history_size.saturating_sub(screen.display_offset)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn found(start: (u32, u16), end: (u32, u16)) -> Match {
        let point = |(row, column)| HistoryPoint { row, column };
        Match {
            start: point(start),
            end: point(end),
        }
    }

    fn screen(display_offset: u32) -> Screen {
        Screen {
            cols: 20,
            rows: 10,
            history_size: 100,
            display_offset,
            ..Screen::default()
        }
    }

    fn bar(screen: &Screen, cx: &mut TestAppContext) -> SearchBar {
        let color = gpui::rgb(0);
        let editor = cx.new(|cx| NameEditor::new(String::new(), color, color, cx));
        SearchBar::new(editor, screen, Vec::new())
    }

    #[gpui::test]
    fn the_search_starts_from_the_end_of_the_screen_and_goes_around(cx: &mut TestAppContext) {
        // Rows 50 to 59.
        let screen = screen(50);
        let mut bar = bar(&screen, cx);
        assert_eq!(bar.status(false), "");
        let matches = vec![
            found((4, 0), (4, 2)),
            found((30, 0), (30, 2)),
            found((80, 0), (80, 2)),
        ];
        assert!(bar.answer("abc".to_string(), Ok(matches.clone())));
        assert_eq!(bar.status(false), "2 of 3");
        // Row 30 in the middle: from row 25 on, 25 further up.
        assert_eq!(bar.scroll_to_current(&screen), Some(25));
        bar.go(true);
        assert_eq!(bar.status(false), "3 of 3");
        assert_eq!(bar.scroll_to_current(&screen), Some(-25));
        bar.go(true);
        assert_eq!(bar.status(false), "1 of 3");
        // No further than the top.
        assert_eq!(bar.scroll_to_current(&screen), Some(50));
        bar.go(false);
        bar.go(false);
        assert_eq!(bar.status(false), "2 of 3");

        // The same search again, as the output goes on: the same match, and
        // nothing to scroll to.
        let mut more = matches;
        more.insert(0, found((2, 0), (2, 2)));
        more.push(found((90, 0), (90, 2)));
        assert!(!bar.answer("abc".to_string(), Ok(more)));
        assert_eq!(bar.status(false), "3 of 5");

        assert!(bar.answer("abcd".to_string(), Ok(Vec::new())));
        assert_eq!(bar.status(true), "No matches on screen");
        assert_eq!(bar.scroll_to_current(&screen), None);
        bar.go(true);
        let many = vec![found((1, 0), (1, 0)); MAX_MATCHES];
        bar.answer("a".to_string(), Ok(many));
        assert_eq!(bar.status(false), "10000 of 10000+");
        bar.answer("ab".to_string(), Err("no".to_string()));
        assert_eq!(bar.status(false), "no");
    }

    #[gpui::test]
    fn highlights_are_where_the_screen_shows_the_matches(cx: &mut TestAppContext) {
        let screen = screen(50);
        let mut bar = bar(&screen, cx);
        bar.answer(
            "abc".to_string(),
            Ok(vec![
                found((48, 0), (48, 2)),
                found((49, 18), (50, 0)),
                found((52, 3), (52, 5)),
                found((59, 19), (60, 1)),
                found((60, 3), (60, 5)),
            ]),
        );
        let highlight = |row, columns, current| Highlight {
            row,
            columns,
            current,
        };
        assert_eq!(
            bar.highlights(&screen),
            [
                highlight(0, 0..1, false),
                highlight(2, 3..6, false),
                highlight(9, 19..20, true),
            ]
        );
        assert_eq!(bar.scroll_to_current(&screen), None);
    }
}
