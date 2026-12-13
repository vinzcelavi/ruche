//! The popup over the word `history` of Claude Code's status line: the
//! prompts of the conversation, each a click away in the terminal, with a
//! button that copies it.

use std::time::Duration;

use gpui::{
    Bounds, ClipboardItem, Context, Corner, Deferred, DispatchPhase, Font, LineFragment,
    MouseExitEvent, Pixels, Point, Rgba, ScrollHandle, SharedString, Task, Window, anchored,
    canvas, deferred, div, fill, point, prelude::*, px, size,
};

use super::tab_card::{COPY_BUTTON_SIZE, copy_button};
use super::terminal_view::{LINE_HEIGHT, TerminalView};
use crate::prompt_search::Needle;
use crate::selection::CellPoint;
use crate::status_line::last_rule;
use crate::theme::Theme;

const WORD: &str = "history";

/// The popup, inside its border, and what is left at the sides of a prompt.
/// Past its height, the prompts scroll.
const POPUP_WIDTH: f32 = 440.0;
pub(super) const POPUP_MAX_HEIGHT: f32 = 480.0;
const PANEL_PADDING: f32 = 4.0;
const ROW_PADDING: f32 = 8.0;

/// What a prompt shows at its right, and the hover group that reveals it.
const ROW_BUTTON_INSET: f32 = 4.0;
const ROW_GROUP: &str = "prompt";

/// Between the word and the popup, and between the popup and the window's
/// edges.
pub(super) const GAP: f32 = 4.0;
const WINDOW_MARGIN: f32 = 8.0;

/// How long the popup waits for the pointer, on its way from the word. A tab's
/// card waits as long.
pub(super) const CLOSE_DELAY: Duration = Duration::from_millis(250);

/// How long a prompt says that it was copied, or not found.
pub(super) const COPIED_DURATION: Duration = Duration::from_millis(1500);

/// The scrollbar's thumb, inside the popup's padding: clear of the text.
const THUMB_WIDTH: f32 = 4.0;
const THUMB_INSET: f32 = 3.0;
const THUMB_MIN_HEIGHT: f32 = 24.0;

/// More than two lines hold, whatever the font.
const PREVIEW_LENGTH: usize = 300;

/// Where the word under `cell` starts, if it is the status line's: on its
/// own, on a row below the prompt box. `rows` has one character per cell.
pub(super) fn word_at(rows: &[String], cols: usize, cell: CellPoint) -> Option<CellPoint> {
    let rule = last_rule(rows, cols)?;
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

/// Where the scrollbar's thumb goes along the right edge of `panel`, scrolled
/// `offset` down out of `max_offset`. `None` when nothing is hidden.
fn thumb(panel: Bounds<Pixels>, offset: Pixels, max_offset: Pixels) -> Option<Bounds<Pixels>> {
    if max_offset <= px(0.0) {
        return None;
    }
    let track = panel.size.height - px(2.0 * THUMB_INSET);
    let shown = panel.size.height / (panel.size.height + max_offset);
    let height = (track * shown).max(px(THUMB_MIN_HEIGHT)).min(track);
    let progress = (offset / max_offset).clamp(0.0, 1.0);
    Some(Bounds::new(
        point(
            panel.right() - px(THUMB_INSET + THUMB_WIDTH),
            panel.top() + px(THUMB_INSET) + (track - height) * progress,
        ),
        size(px(THUMB_WIDTH), height),
    ))
}

/// What a prompt says for a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    Copied,
    NotFound,
}

/// The popup while it is open.
struct Open {
    /// Where the word starts.
    word: CellPoint,
    /// The prompts, oldest first, or why there are none to show. `None` until
    /// the daemon answers.
    prompts: Option<Result<Vec<String>, String>>,
    has_pointer: bool,
    /// The prompt that says something, and what.
    told: Option<(usize, Told)>,
    scroll: ScrollHandle,
}

#[derive(Default)]
pub(super) struct PromptPopup {
    open: Option<Open>,
    /// Closes the popup in a moment.
    closing: Option<Task<()>>,
    told_task: Option<Task<()>>,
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
            told: None,
            scroll: ScrollHandle::new(),
        });
        true
    }

    #[cfg(test)]
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// What a prompt of the open popup says.
    #[cfg(test)]
    pub(super) fn told(&self) -> Option<(usize, Told)> {
        self.open.as_ref()?.told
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

    /// A prompt, and how many of those after it read the same on screen.
    pub(super) fn prompt(&self, index: usize) -> Option<(&str, usize)> {
        let prompts = self.open.as_ref()?.prompts.as_ref()?.as_ref().ok()?;
        let prompt = prompts.get(index)?;
        let needle = Needle::new(prompt);
        let later = prompts[index + 1..]
            .iter()
            .filter(|later| needle.matches(later))
            .count();
        Some((prompt, later))
    }

    /// Puts a whole prompt on the clipboard and says so.
    pub(super) fn copy(&mut self, index: usize, cx: &mut Context<TerminalView>) {
        if let Some((prompt, _)) = self.prompt(index) {
            cx.write_to_clipboard(ClipboardItem::new_string(prompt.to_string()));
            self.tell(index, Told::Copied, cx);
        }
    }

    /// Has a prompt say something for a moment.
    pub(super) fn tell(&mut self, index: usize, told: Told, cx: &mut Context<TerminalView>) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.told = Some((index, told));
        self.told_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_DURATION).await;
            let _ = view.update(cx, |view, cx| {
                if let Some(open) = &mut view.prompt_popup.open {
                    open.told = None;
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
        // The text leaves its room to the button.
        let text_width = width - px(2.0 * (1.0 + PANEL_PADDING + ROW_PADDING) + COPY_BUTTON_SIZE);
        let rows = match open.prompts.as_ref()? {
            Ok(prompts) if prompts.is_empty() => vec![note("No prompt in this conversation yet")],
            Ok(prompts) => prompts
                .iter()
                .enumerate()
                .map(|(index, prompt)| {
                    let told = open.told.filter(|(at, _)| *at == index);
                    let told = told.map(|(_, told)| told);
                    let aside = div()
                        .absolute()
                        .top(px(ROW_BUTTON_INSET))
                        .right(px(ROW_BUTTON_INSET));
                    let aside = if told == Some(Told::NotFound) {
                        aside
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(theme.warning)
                            .text_color(theme.elevated_surface)
                            .child("Not found")
                    } else {
                        let copied = told == Some(Told::Copied);
                        aside.child(
                            copy_button(("copy-prompt", index), ROW_GROUP, copied, theme)
                                .debug_selector(|| format!("copy-prompt-{index}"))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.prompt_popup.copy(index, cx);
                                    cx.stop_propagation();
                                })),
                        )
                    };
                    div()
                        .id(("prompt", index))
                        .debug_selector(|| format!("prompt-{index}"))
                        .group(ROW_GROUP)
                        .relative()
                        .flex_none()
                        .px(px(ROW_PADDING))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.element_hover))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.go_to_prompt(index, cx);
                        }))
                        .whitespace_nowrap()
                        .children(two_lines(
                            preview(prompt),
                            text_width,
                            font.clone(),
                            font_size,
                            window,
                        ))
                        .child(aside)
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
            .max_h(
                (origin.y - px(GAP + WINDOW_MARGIN))
                    .min(px(POPUP_MAX_HEIGHT))
                    .max(px(0.0)),
            )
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
        // Drawn over the panel once it is laid out, so that it follows the
        // scrolling; it takes no clicks.
        let scroll = open.scroll.clone();
        let thumb_color = Rgba {
            a: theme.text_muted.a * 0.4,
            ..theme.text_muted
        };
        let scrollbar = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let offset = -scroll.offset().y;
                if let Some(thumb) = thumb(bounds, offset, scroll.max_offset().height) {
                    window.paint_quad(fill(thumb, thumb_color).corner_radii(px(THUMB_WIDTH / 2.0)));
                }
            },
        );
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
            .child(
                div()
                    .relative()
                    .child(panel)
                    .child(scrollbar.absolute().inset_0()),
            );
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
    fn the_thumb_shows_what_part_is_in_view() {
        let panel = Bounds::new(point(px(100.0), px(50.0)), size(px(440.0), px(206.0)));
        // All in view: no thumb.
        assert_eq!(thumb(panel, px(0.0), px(0.0)), None);
        // Half of it in view, at the top, then at the bottom.
        let top = thumb(panel, px(0.0), px(206.0)).unwrap();
        assert_eq!(top.origin, point(px(533.0), px(53.0)));
        assert_eq!(top.size, size(px(4.0), px(100.0)));
        let bottom = thumb(panel, px(206.0), px(206.0)).unwrap();
        assert_eq!(bottom.bottom(), px(253.0));
        // Long lists keep a thumb big enough to see.
        let long = thumb(panel, px(1000.0), px(100_000.0)).unwrap();
        assert_eq!(long.size.height, px(THUMB_MIN_HEIGHT));
    }

    #[test]
    fn previews_are_short_and_on_one_line() {
        assert_eq!(preview("  fix\n\tthe   tests \n"), "fix the tests");
        assert!(preview(&"word ".repeat(10_000)).chars().count() <= PREVIEW_LENGTH + 5);
        assert_eq!(preview(&"é".repeat(10_000)).chars().count(), PREVIEW_LENGTH);
    }
}
