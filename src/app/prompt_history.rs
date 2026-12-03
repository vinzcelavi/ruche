//! The popup over the word `history` of Claude Code's status line: the last
//! prompts of the conversation, each a click away from the clipboard.

use std::time::Duration;

use gpui::{
    ClipboardItem, Context, Corner, Deferred, DispatchPhase, Font, LineFragment, MouseExitEvent,
    Pixels, Point, ScrollHandle, SharedString, Task, Window, anchored, canvas, deferred, div,
    point, prelude::*, px,
};

use super::terminal_view::{LINE_HEIGHT, TerminalView};
use crate::selection::CellPoint;
use crate::theme::Theme;

const WORD: &str = "history";

/// What Claude Code draws above and below its prompt, across the screen.
const RULE: char = '─';

/// The popup, inside its border, and what is left at the sides of a prompt.
const POPUP_WIDTH: f32 = 440.0;
const PANEL_PADDING: f32 = 4.0;
const ROW_PADDING: f32 = 8.0;

/// Between the word and the popup, and between the popup and the window's
/// edges.
const GAP: f32 = 4.0;
const WINDOW_MARGIN: f32 = 8.0;

/// How long the popup waits for the pointer, on its way from the word.
pub(super) const CLOSE_DELAY: Duration = Duration::from_millis(250);

/// How long a prompt says that it was copied.
const COPIED_DURATION: Duration = Duration::from_millis(1500);

/// More than two lines hold, whatever the font.
const PREVIEW_LENGTH: usize = 300;

/// Where the word under `cell` starts, if it is the status line's: on its
/// own, on a row below the prompt box. `rows` has one character per cell.
pub(super) fn word_at(rows: &[String], cols: usize, cell: CellPoint) -> Option<CellPoint> {
    let rule = rows.iter().rposition(|row| {
        row.chars().count() == cols && cols > 0 && row.chars().all(|c| c == RULE)
    })?;
    if cell.row <= rule {
        return None;
    }
    let row: Vec<char> = rows.get(cell.row)?.chars().collect();
    let blank = |index: Option<usize>| {
        index
            .and_then(|index| row.get(index))
            .is_none_or(|c| c.is_whitespace())
    };
    let length = WORD.len();
    (0..row.len().saturating_sub(length - 1))
        .find(|start| {
            (*start..start + length).contains(&cell.column)
                && row[*start..start + length].iter().copied().eq(WORD.chars())
                && blank(start.checked_sub(1))
                && blank(Some(start + length))
        })
        .map(|column| CellPoint {
            row: cell.row,
            column,
        })
}

/// The beginning of a prompt, on one line.
fn preview(prompt: &str) -> String {
    let mut preview = String::new();
    for word in prompt.split_whitespace() {
        if !preview.is_empty() {
            preview.push(' ');
        }
        preview.extend(word.chars().take(PREVIEW_LENGTH));
        if preview.chars().count() >= PREVIEW_LENGTH {
            break;
        }
    }
    preview
}

/// `text` on two lines of `width` at most, with an ellipsis where it is cut.
/// GPUI's own, on several lines, does not count the room lost at their ends.
fn two_lines(
    text: String,
    width: Pixels,
    font: Font,
    font_size: Pixels,
    window: &Window,
) -> Vec<SharedString> {
    let mut wrapper = window.text_system().line_wrapper(font, font_size);
    let end = wrapper
        .wrap_line(&[LineFragment::text(&text)], width)
        .next()
        .map(|boundary| boundary.ix);
    let Some(end) = end else {
        return vec![text.into()];
    };
    let (first, rest) = text.split_at(end);
    let rest = SharedString::from(rest.trim_start().to_string());
    vec![
        first.trim_end().to_string().into(),
        wrapper.truncate_line(rest, width, "…", &mut Vec::new()),
    ]
}

/// The popup while it is open.
struct Open {
    /// Where the word starts.
    word: CellPoint,
    /// The prompts, oldest first, or why there are none to show. `None` until
    /// the daemon answers.
    prompts: Option<Result<Vec<String>, String>>,
    has_pointer: bool,
    /// The prompt just copied.
    copied: Option<usize>,
    scroll: ScrollHandle,
}

#[derive(Default)]
pub(super) struct PromptPopup {
    open: Option<Open>,
    /// Closes the popup in a moment.
    closing: Option<Task<()>>,
    copied_task: Option<Task<()>>,
}

impl PromptPopup {
    /// The pointer is over the word that starts at `word`, or over no such
    /// word. Returns whether that opens the popup: its prompts are then
    /// wanted.
    pub(super) fn hover(
        &mut self,
        word: Option<CellPoint>,
        cx: &mut Context<TerminalView>,
    ) -> bool {
        let Some(word) = word else {
            self.close_soon(cx);
            return false;
        };
        self.closing = None;
        if self.open.as_ref().is_some_and(|open| open.word == word) {
            return false;
        }
        self.open = Some(Open {
            word,
            prompts: None,
            has_pointer: false,
            copied: None,
            scroll: ScrollHandle::new(),
        });
        true
    }

    #[cfg(test)]
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The prompts of the open popup.
    #[cfg(test)]
    pub(super) fn prompts(&self) -> Option<Result<Vec<String>, String>> {
        self.open.as_ref()?.prompts.clone()
    }

    /// What the daemon answered.
    pub(super) fn set_prompts(
        &mut self,
        prompts: Result<Vec<String>, String>,
        cx: &mut Context<TerminalView>,
    ) {
        if let Some(open) = &mut self.open {
            open.prompts = Some(prompts);
            // The latest are at the bottom.
            open.scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    /// Where the word of the open popup starts, unless the pointer is in the
    /// popup, which then stays whatever happens on screen.
    pub(super) fn watched_word(&self) -> Option<CellPoint> {
        self.open
            .as_ref()
            .filter(|open| !open.has_pointer)
            .map(|open| open.word)
    }

    /// Closes the popup unless the pointer comes back to it, or to the word,
    /// in the meantime.
    pub(super) fn close_soon(&mut self, cx: &mut Context<TerminalView>) {
        if self.closing.is_some() || self.watched_word().is_none() {
            return;
        }
        self.closing = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(CLOSE_DELAY).await;
            let _ = view.update(cx, |view, cx| view.prompt_popup.close(cx));
        }));
    }

    pub(super) fn close(&mut self, cx: &mut Context<TerminalView>) {
        self.closing = None;
        if self.open.take().is_some() {
            cx.notify();
        }
    }

    fn set_has_pointer(&mut self, has_pointer: bool, cx: &mut Context<TerminalView>) {
        if let Some(open) = &mut self.open {
            open.has_pointer = has_pointer;
        }
        if has_pointer {
            self.closing = None;
        } else {
            self.close_soon(cx);
        }
    }

    /// Puts a whole prompt on the clipboard and says so for a moment.
    fn copy(&mut self, index: usize, cx: &mut Context<TerminalView>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(prompt) = open
            .prompts
            .as_ref()
            .and_then(|prompts| prompts.as_ref().ok()?.get(index))
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(prompt.clone()));
        open.copied = Some(index);
        self.copied_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_DURATION).await;
            let _ = view.update(cx, |view, cx| {
                if let Some(open) = &mut view.prompt_popup.open {
                    open.copied = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// The popup, its bottom on the top of the word, in the terminal's font:
    /// the prompts read as they were typed. `word_origin` tells where a cell is
    /// in the window.
    pub(super) fn render(
        &self,
        word_origin: impl Fn(CellPoint) -> Option<Point<Pixels>>,
        theme: &Theme,
        font: &Font,
        font_size: Pixels,
        window: &Window,
        cx: &mut Context<TerminalView>,
    ) -> Option<Deferred> {
        let open = self.open.as_ref()?;
        let origin = word_origin(open.word)?;
        let note = |text: &str| {
            div()
                .px(px(ROW_PADDING))
                .py(px(6.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(text.to_string()))
                .into_any_element()
        };
        let width = px(POPUP_WIDTH).min(window.viewport_size().width - px(2.0 * WINDOW_MARGIN));
        let text_width = width - px(2.0 * (1.0 + PANEL_PADDING + ROW_PADDING));
        let rows = match open.prompts.as_ref()? {
            Ok(prompts) if prompts.is_empty() => vec![note("No prompt in this conversation yet")],
            Ok(prompts) => prompts
                .iter()
                .enumerate()
                .map(|(index, prompt)| {
                    let copied = open.copied == Some(index);
                    div()
                        .id(("prompt", index))
                        .debug_selector(|| format!("prompt-{index}"))
                        .relative()
                        .flex_none()
                        .px(px(ROW_PADDING))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.element_hover))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.prompt_popup.copy(index, cx);
                        }))
                        .whitespace_nowrap()
                        .children(two_lines(
                            preview(prompt),
                            text_width,
                            font.clone(),
                            font_size,
                            window,
                        ))
                        .when(copied, |row| {
                            row.child(
                                div()
                                    .absolute()
                                    .top(px(4.0))
                                    .right(px(4.0))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(theme.text_accent)
                                    .text_color(theme.elevated_surface)
                                    .child("Copied"),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
            Err(reason) => vec![note(reason)],
        };
        let panel = div()
            .id("prompts")
            .flex()
            .flex_col()
            .w(width)
            .max_h((origin.y - px(GAP + WINDOW_MARGIN)).max(px(0.0)))
            .overflow_y_scroll()
            .track_scroll(&open.scroll)
            .p(px(PANEL_PADDING))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(font.family.clone())
            .text_size(font_size)
            .line_height((font_size * LINE_HEIGHT).round())
            .children(rows);
        // Leaving the window is leaving the popup, or the word.
        let view = cx.entity();
        let window_exit = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |view, cx| {
                            view.prompt_popup.set_has_pointer(false, cx);
                        });
                    }
                });
            },
        );
        // The gap belongs to the popup: the pointer crosses it without
        // leaving. Nothing in here reaches the terminal.
        let popup = div()
            .id("prompt-history")
            .debug_selector(|| "prompt-history".to_string())
            .occlude()
            .pb(px(GAP))
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                view.prompt_popup.set_has_pointer(*hovered, cx);
            }))
            .child(window_exit.absolute().size_0())
            .child(panel);
        Some(
            deferred(
                anchored()
                    .position(point(origin.x, origin.y))
                    .anchor(Corner::BottomLeft)
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(popup),
            )
            .with_priority(1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rows: &[&str], row: usize, column: usize) -> Option<usize> {
        let rows: Vec<String> = rows.iter().map(|row| row.to_string()).collect();
        let word = word_at(&rows, 20, CellPoint { row, column })?;
        assert_eq!(word.row, row);
        Some(word.column)
    }

    #[test]
    fn the_word_counts_on_its_own_below_the_prompt_box() {
        let rule = "─".repeat(20);
        let rows = [
            "  history  ",
            &rule,
            "❯ history",
            &rule,
            "  [é] history",
            "history rehistory",
            " history.jsonl",
        ];
        // Each of its cells, and only them.
        assert_eq!(at(&rows, 4, 5), None);
        for column in 6..13 {
            assert_eq!(at(&rows, 4, column), Some(6));
        }
        assert_eq!(at(&rows, 4, 13), None);
        assert_eq!(at(&rows, 5, 3), Some(0));
        // Part of another word, or above the last rule.
        assert_eq!(at(&rows, 5, 12), None);
        assert_eq!(at(&rows, 6, 3), None);
        assert_eq!(at(&rows, 2, 4), None);
        assert_eq!(at(&rows, 0, 4), None);
        // A rule that does not cross the screen is ordinary text.
        assert_eq!(at(&["───", "history"], 1, 2), None);
        assert_eq!(at(&["history"], 0, 2), None);
        assert_eq!(at(&rows, 40, 2), None);
    }

    #[test]
    fn previews_are_short_and_on_one_line() {
        assert_eq!(preview("  fix\n\tthe   tests \n"), "fix the tests");
        assert!(preview(&"word ".repeat(10_000)).chars().count() <= PREVIEW_LENGTH + 5);
        assert_eq!(preview(&"é".repeat(10_000)).chars().count(), PREVIEW_LENGTH);
    }
}
