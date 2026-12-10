//! The editor of a draft: plain text with line numbers, wrapped to the pane,
//! and the usual macOS keys. What is written there goes to a terminal with
//! `cmd-enter`, to a file with `cmd-shift-s`, or out through the clipboard.
//! Files dropped on it put their paths in the text.
//! `settings.json` in a draft is colored as Zed colors JSON.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, ElementInputHandler, EntityInputHandler,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, Font, FontStyle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba,
    ScrollWheelEvent, SharedString, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    WrappedLine, actions, canvas, div, fill, font, point, prelude::*, px, size,
};

use super::terminal_view::{CellMetrics, PADDING, dropped_paths};
use crate::highlight;
use crate::settings::Settings;
use crate::text_buffer::{TextBuffer, Unit};
use crate::theme::{SyntaxStyle, Theme};

actions!(draft, [SaveAs]);

/// What the tab key types, and `cmd-]` puts before a line.
const TAB: &str = "  ";

/// On the clipboard, beside lines copied whole with nothing selected: pasted
/// above the caret's line, as Zed does.
const WHOLE_LINES: &str = "ruche-whole-lines";

const CARET_WIDTH: Pixels = px(2.0);

/// Room for the line numbers, in digits, whatever the number of lines; and
/// between them and the text.
const MIN_DIGITS: usize = 3;
const GUTTER_GAP: f32 = 2.0;

/// How much the line of the caret stands out.
const CURRENT_LINE_ALPHA: f32 = 0.05;

const PLACEHOLDER: &str = "Write here. cmd-enter puts it in the terminal, without sending it.";

pub(super) enum DraftEvent {
    /// The text is not what it was.
    Changed,
    /// `cmd-enter`.
    Send,
    /// `cmd-shift-s`.
    SaveAs,
}

pub(super) struct DraftEditor {
    buffer: TextBuffer,
    theme: Theme,
    font: Font,
    font_size: Pixels,
    focus_handle: FocusHandle,
    /// Where the editor was last painted.
    bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled.
    scroll: Pixels,
    /// Whether the next paint scrolls to the caret.
    reveal_caret: bool,
    /// Where the caret was when it started to go up or down: it stays in
    /// that column past shorter lines.
    goal_x: Option<Pixels>,
    /// While the left button is down: what it selected, which dragging
    /// extends by the same unit.
    drag: Option<(Range<usize>, Unit)>,
    /// Whether the text is JSON with comments, to color.
    jsonc: bool,
}

impl EventEmitter<DraftEvent> for DraftEditor {}

/// A row on screen: a line of the text, or a part of one that is wrapped.
#[derive(Debug, Clone)]
struct Row {
    /// Which line, and where it starts in the text.
    line: usize,
    line_start: usize,
    /// What it shows of the text, without the line end.
    range: Range<usize>,
    /// Where it starts in its line, were the line not wrapped.
    x: Pixels,
    /// Whether the line goes on below.
    wrapped: bool,
}

/// Where everything is, for the text and the width of the moment.
struct TextLayout {
    metrics: CellMetrics,
    /// From the left of the editor to the text.
    gutter: Pixels,
    lines: Vec<WrappedLine>,
    /// Never empty.
    rows: Vec<Row>,
}

impl TextLayout {
    /// The row that shows an offset. Where a line is wrapped, the lower one.
    fn row_of(&self, offset: usize) -> usize {
        let after = self.rows.partition_point(|row| row.range.start <= offset);
        after.saturating_sub(1)
    }

    /// From the start of the text to an offset of that row.
    fn x_of(&self, row: usize, offset: usize) -> Pixels {
        let row = &self.rows[row];
        let line = &self.lines[row.line].unwrapped_layout;
        line.x_for_index(offset - row.line_start) - row.x
    }

    /// The offset nearest to `x` on that row.
    fn offset_at(&self, row: usize, x: Pixels, buffer: &TextBuffer) -> usize {
        let row = &self.rows[row];
        let line = &self.lines[row.line].unwrapped_layout;
        let offset = row.line_start + line.closest_index_for_x(x.max(px(0.0)) + row.x);
        offset.clamp(row.range.start, self.row_end(row, buffer))
    }

    /// The last place for the caret on a row. Where the line is wrapped, the
    /// end of the row is the start of the next one.
    fn row_end(&self, row: &Row, buffer: &TextBuffer) -> usize {
        if row.wrapped {
            buffer.previous(row.range.end).max(row.range.start)
        } else {
            row.range.end
        }
    }

    fn height(&self) -> Pixels {
        self.metrics.height * self.rows.len() as f32
    }
}

impl DraftEditor {
    pub(super) fn new(
        text: String,
        settings: &Settings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> DraftEditor {
        DraftEditor {
            buffer: TextBuffer::new(text),
            theme: theme.clone(),
            font: font(SharedString::from(settings.buffer_font_family.clone())),
            font_size: px(settings.buffer_font_size),
            focus_handle: cx.focus_handle(),
            bounds: None,
            scroll: px(0.0),
            reveal_caret: true,
            goal_x: None,
            drag: None,
            jsonc: false,
        }
    }

    /// Colors the text as JSON with comments, from now on.
    pub(super) fn color_as_jsonc(&mut self, cx: &mut Context<Self>) {
        self.jsonc = true;
        cx.notify();
    }

    pub(super) fn apply_settings(
        &mut self,
        settings: &Settings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) {
        self.theme = theme.clone();
        self.font = font(SharedString::from(settings.buffer_font_family.clone()));
        self.font_size = px(settings.buffer_font_size);
        cx.notify();
    }

    pub(super) fn text(&self) -> &str {
        self.buffer.text()
    }

    /// Shapes the text for the width it was last painted at. The text system
    /// keeps the lines that did not change, so this is cheap enough to do
    /// whenever a place is needed. `None` before the first paint.
    fn lay_out(&self, window: &Window) -> Option<TextLayout> {
        let bounds = self.bounds?;
        let metrics = CellMetrics::measure(&self.font, self.font_size, window);
        let text = self.buffer.text();
        let line_count = text.split('\n').count();
        let digits = line_count.to_string().len().max(MIN_DIGITS);
        let gutter = px(PADDING) + metrics.width * (digits as f32 + GUTTER_GAP);
        let width = (bounds.size.width - gutter - px(PADDING)).max(metrics.width);

        let marked = self.buffer.marked().unwrap_or(text.len()..text.len());
        let runs = self.runs(text, marked);
        let lines = window
            .text_system()
            .shape_text(
                text.to_string().into(),
                self.font_size,
                &runs,
                Some(width),
                None,
            )
            .ok()?
            .into_vec();

        let mut rows = Vec::new();
        let mut line_start = 0;
        for (line, shaped) in lines.iter().enumerate() {
            // Where each row of the line starts, in the line.
            let breaks = shaped.wrap_boundaries().iter().map(|boundary| {
                let glyph = &shaped.runs()[boundary.run_ix].glyphs[boundary.glyph_ix];
                (glyph.index, glyph.position.x)
            });
            let starts: Vec<_> = std::iter::once((0, px(0.0))).chain(breaks).collect();
            for (index, (start, x)) in starts.iter().enumerate() {
                let next = starts.get(index + 1).map(|(start, _)| *start);
                rows.push(Row {
                    line,
                    line_start,
                    range: line_start + start..line_start + next.unwrap_or(shaped.len()),
                    x: *x,
                    wrapped: next.is_some(),
                });
            }
            line_start += shaped.len() + 1;
        }
        Some(TextLayout {
            metrics,
            gutter,
            lines,
            rows,
        })
    }

    /// The offset under a window position; past the edges, the nearest.
    fn offset_under(&self, position: Point<Pixels>, window: &Window) -> Option<usize> {
        let bounds = self.bounds?;
        let layout = self.lay_out(window)?;
        let y = position.y - bounds.origin.y - px(PADDING) + self.scroll;
        let row = (y / layout.metrics.height).floor().max(0.0) as usize;
        let x = position.x - bounds.origin.x - layout.gutter;
        Some(layout.offset_at(row.min(layout.rows.len() - 1), x, &self.buffer))
    }

    /// Moves the caret by rows as they are on screen. Past the first or the
    /// last one, to the end of the text.
    fn move_rows(&mut self, rows: isize, extend: bool, window: &Window) {
        let Some(layout) = self.lay_out(window) else {
            return;
        };
        let head = self.buffer.head();
        let row = layout.row_of(head);
        let goal_x = self.goal_x.unwrap_or_else(|| layout.x_of(row, head));
        let target = row as isize + rows;
        // The column is forgotten at both ends.
        let (offset, goal_x) = if target < 0 {
            (0, None)
        } else if target as usize >= layout.rows.len() {
            (self.buffer.text().len(), None)
        } else {
            let offset = layout.offset_at(target as usize, goal_x, &self.buffer);
            (offset, Some(goal_x))
        };
        self.buffer.move_to(offset, extend);
        self.goal_x = goal_x;
    }

    /// Both ends of the row of the caret.
    fn row_ends(&self, window: &Window) -> (usize, usize) {
        let head = self.buffer.head();
        self.lay_out(window).map_or((head, head), |layout| {
            let row = &layout.rows[layout.row_of(head)];
            (row.range.start, layout.row_end(row, &self.buffer))
        })
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        // While composing, every key belongs to the input method.
        if self.buffer.is_composing() || modifiers.control {
            return;
        }
        let (command, word, extend) = (modifiers.platform, modifiers.alt, modifiers.shift);
        let revision = self.buffer.revision();
        let goal_x = self.goal_x.take();
        let head = self.buffer.head();
        let selection = self.buffer.selection();
        // Where a key that goes one way leads to.
        let backward = |editor: &Self, window: &Window| match () {
            _ if command => editor.row_ends(window).0,
            _ if word => editor.buffer.previous_word(head),
            _ => editor.buffer.previous(head),
        };
        let forward = |editor: &Self, window: &Window| match () {
            _ if command => editor.row_ends(window).1,
            _ if word => editor.buffer.next_word(head),
            _ => editor.buffer.next(head),
        };
        // Without shift, an arrow leaves the selection by its side.
        let leaves = !selection.is_empty() && !extend && !command && !word;
        match event.keystroke.key.as_str() {
            // Zed's keys for lines.
            "enter" if command && extend => self.buffer.newline_above(),
            "k" if command && extend => self.buffer.delete_lines(),
            key @ ("up" | "down") if word && !command => {
                if extend {
                    self.buffer.duplicate_lines(key == "down");
                } else {
                    self.buffer.move_lines(key == "up");
                }
            }
            "[" if command && !extend => self.buffer.indent(TAB, true),
            "]" if command && !extend => self.buffer.indent(TAB, false),
            "left" if leaves => self.buffer.move_to(selection.start, false),
            "right" if leaves => self.buffer.move_to(selection.end, false),
            "left" => self.buffer.move_to(backward(self, window), extend),
            "right" => self.buffer.move_to(forward(self, window), extend),
            "up" if command => self.buffer.move_to(0, extend),
            "down" if command => self.buffer.move_to(self.buffer.text().len(), extend),
            key @ ("up" | "down" | "pageup" | "pagedown") => {
                self.goal_x = goal_x;
                let page = self.page_rows(window);
                let rows = match key {
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -page,
                    _ => page,
                };
                self.move_rows(rows, extend, window);
            }
            "home" => self.buffer.move_to(self.row_ends(window).0, extend),
            "end" => self.buffer.move_to(self.row_ends(window).1, extend),
            "backspace" => {
                // At the start of the row, `cmd-backspace` joins it to the one
                // above.
                let target = backward(self, window);
                let target = if target == head {
                    self.buffer.previous(head)
                } else {
                    target
                };
                self.buffer.delete_to(target);
            }
            "delete" => self.buffer.delete_to(forward(self, window)),
            "enter" if command => cx.emit(DraftEvent::Send),
            "enter" => self.buffer.type_text("\n"),
            "tab" if !command && !word && !extend => self.buffer.type_text(TAB),
            "a" if command => self.buffer.select(0, self.buffer.text().len()),
            "c" if command => self.copy(cx),
            "x" if command => {
                self.copy(cx);
                if selection.is_empty() {
                    self.buffer.delete_lines();
                } else {
                    self.buffer.delete_to(head);
                }
            }
            "v" if command => {
                let item = cx.read_from_clipboard();
                let lines = item.as_ref().and_then(|item| item.metadata());
                let lines = selection.is_empty() && lines.is_some_and(|lines| lines == WHOLE_LINES);
                match item.and_then(|item| item.text()) {
                    Some(text) if lines => self.buffer.paste_lines(&text),
                    Some(text) => self.buffer.paste(&text),
                    None => {}
                }
            }
            "z" if command && extend => self.buffer.redo(),
            "z" if command => self.buffer.undo(),
            _ => {
                // Text, which comes back through the input handler, or a
                // shortcut that is not the editor's.
                self.goal_x = goal_x;
                return;
            }
        }
        cx.stop_propagation();
        self.after_edit(revision, cx);
    }

    /// The selection, or else the caret's line.
    fn copy(&self, cx: &mut Context<Self>) {
        let text = self.buffer.selected_text();
        cx.write_to_clipboard(if text.is_empty() {
            let lines = WHOLE_LINES.to_string();
            ClipboardItem::new_string_with_metadata(self.buffer.lines_text(), lines)
        } else {
            ClipboardItem::new_string(text.to_string())
        });
    }

    /// How many rows a page is.
    fn page_rows(&self, window: &Window) -> isize {
        let height = CellMetrics::measure(&self.font, self.font_size, window).height;
        let rows = self
            .bounds
            .map_or(1.0, |bounds| bounds.size.height / height);
        (rows as isize - 1).max(1)
    }

    /// Shows the caret, and tells when the text is no longer the one of
    /// `revision`.
    fn after_edit(&mut self, revision: usize, cx: &mut Context<Self>) {
        if self.buffer.revision() != revision {
            self.goal_x = None;
            cx.emit(DraftEvent::Changed);
        }
        self.reveal_caret = true;
        cx.notify();
    }

    /// Files dropped from the Finder: their paths go where they fell, typed as
    /// a drop in the terminal types them, so that Claude Code finds the files
    /// once the draft is pasted there.
    fn drop_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let text = dropped_paths(paths);
        if text.is_empty() {
            return;
        }
        window.focus(&self.focus_handle);
        let revision = self.buffer.revision();
        if let Some(offset) = self.offset_under(window.mouse_position(), window) {
            self.buffer.move_to(offset, false);
        }
        self.buffer.paste(&text);
        self.after_edit(revision, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let Some(offset) = self.offset_under(event.position, window) else {
            return;
        };
        let unit = match event.click_count {
            0 | 1 => Unit::Caret,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        self.goal_x = None;
        if event.modifiers.shift {
            self.buffer.move_to(offset, true);
            let anchor = self.buffer.anchor();
            self.drag = Some((anchor..anchor, Unit::Caret));
        } else {
            let clicked = self.buffer.unit_at(offset, unit);
            self.buffer.select(clicked.start, clicked.end);
            self.drag = Some((clicked, unit));
        }
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let Some((origin, unit)) = self.drag.clone() else {
            return;
        };
        let Some(offset) = self.offset_under(event.position, window) else {
            return;
        };
        let reached = self.buffer.unit_at(offset, unit);
        if reached.start < origin.start {
            self.buffer.select(origin.end, reached.start);
        } else {
            self.buffer
                .select(origin.start, reached.end.max(origin.end));
        }
        self.reveal_caret = true;
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = None;
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = CellMetrics::measure(&self.font, self.font_size, window).height;
        // Kept within the text by the next paint.
        self.scroll -= event.delta.pixel_delta(line).y;
        cx.notify();
    }

    /// Records where the editor is painted, scrolls as needed, and gathers
    /// what the paint needs.
    fn prepare_paint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Option<(TextLayout, Pixels)> {
        // Another size wraps the text elsewhere.
        self.reveal_caret |= self.bounds.map(|before| before.size) != Some(bounds.size);
        self.bounds = Some(bounds);
        let layout = self.lay_out(window)?;
        let visible = bounds.size.height - px(2.0 * PADDING);
        if std::mem::take(&mut self.reveal_caret) {
            let top = layout.metrics.height * layout.row_of(self.buffer.head()) as f32;
            let bottom = top + layout.metrics.height;
            self.scroll = self.scroll.min(top).max(bottom - visible);
        }
        let furthest = (layout.height() - visible).max(px(0.0));
        self.scroll = self.scroll.clamp(px(0.0), furthest);
        Some((layout, self.scroll))
    }

    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        layout: &TextLayout,
        scroll: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let height = layout.metrics.height;
        let selection = self.buffer.selection();
        let caret_row = layout.row_of(self.buffer.head());
        let caret_line = layout.rows[caret_row].line;
        let top = |row: usize| bounds.origin.y + px(PADDING) - scroll + height * row as f32;
        let text_x = bounds.origin.x + layout.gutter;
        let is_visible =
            |top: Pixels, height: Pixels| top + height > bounds.top() && top < bounds.bottom();

        for (index, row) in layout.rows.iter().enumerate() {
            let top = top(index);
            if !is_visible(top, height) {
                continue;
            }
            if row.line == caret_line {
                let color = Rgba {
                    a: CURRENT_LINE_ALPHA,
                    ..self.theme.terminal.foreground
                };
                let whole_row = size(bounds.size.width, height);
                window.paint_quad(fill(
                    Bounds::new(point(bounds.origin.x, top), whole_row),
                    color,
                ));
            }
            let start = selection.start.max(row.range.start);
            let end = selection.end.min(row.range.end);
            // Past its last character, a selected line end shows as well.
            let takes_line_end =
                !row.wrapped && (selection.start..selection.end).contains(&row.range.end);
            if start < end || takes_line_end {
                let left = layout.x_of(index, start);
                let mut right = layout.x_of(index, end);
                if takes_line_end {
                    right += layout.metrics.width / 2.0;
                }
                window.paint_quad(fill(
                    Bounds::new(point(text_x + left, top), size(right - left, height)),
                    self.theme.terminal.selection,
                ));
            }
            if row.range.start == row.line_start {
                let color = if row.line == caret_line {
                    self.theme.text_accent
                } else {
                    self.theme.text_faint()
                };
                let number = self.shape(&(row.line + 1).to_string(), color, window);
                let right = text_x - layout.metrics.width * GUTTER_GAP;
                let _ = number.paint(point(right - number.width, top), height, window, cx);
            }
        }

        let mut first_row = 0;
        for line in &layout.lines {
            let rows = line.wrap_boundaries().len() + 1;
            let line_top = top(first_row);
            if is_visible(line_top, height * rows as f32) {
                let origin = point(text_x, line_top);
                let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
            }
            first_row += rows;
        }
        if self.buffer.text().is_empty() {
            let placeholder = self.shape(PLACEHOLDER, self.theme.text_faint(), window);
            let _ = placeholder.paint(point(text_x, top(0)), height, window, cx);
        }
        if self.focus_handle.is_focused(window) {
            let x = text_x + layout.x_of(caret_row, self.buffer.head());
            window.paint_quad(fill(
                Bounds::new(point(x, top(caret_row)), size(CARET_WIDTH, height)),
                self.theme.terminal.cursor,
            ));
        }
    }

    /// A line that is not part of the text.
    /// The runs of the whole text: its colors, and what is being composed
    /// (`marked`) underlined.
    fn runs(&self, text: &str, marked: Range<usize>) -> Vec<TextRun> {
        let tokens = match self.jsonc {
            true => highlight::jsonc(text),
            false => Vec::new(),
        };
        let mut cuts = vec![0, text.len(), marked.start, marked.end];
        cuts.extend(
            tokens
                .iter()
                .flat_map(|(range, _)| [range.start, range.end]),
        );
        cuts.sort_unstable();
        cuts.dedup();
        let run = |range: Range<usize>, style: Option<SyntaxStyle>| TextRun {
            len: range.len(),
            font: match style {
                Some(style) if style.italic => Font {
                    style: FontStyle::Italic,
                    ..self.font.clone()
                },
                _ => self.font.clone(),
            },
            color: style
                .map_or(self.theme.terminal.foreground, |style| style.color)
                .into(),
            background_color: None,
            underline: marked.contains(&range.start).then_some(UnderlineStyle {
                thickness: px(1.0),
                color: None,
                wavy: false,
            }),
            strikethrough: None,
        };
        let mut tokens = tokens.into_iter().peekable();
        let mut runs: Vec<TextRun> = cuts
            .windows(2)
            .map(|cut| {
                let range = cut[0]..cut[1];
                while tokens
                    .next_if(|(token, _)| token.end <= range.start)
                    .is_some()
                {}
                let style = tokens
                    .peek()
                    .filter(|(token, _)| token.start <= range.start)
                    .and_then(|(_, kind)| self.theme.syntax_style(kind.capture()));
                run(range, style)
            })
            .collect();
        // An empty text still has its font.
        if runs.is_empty() {
            runs.push(run(0..0, None));
        }
        runs
    }

    fn shape(&self, text: &str, color: Rgba, window: &Window) -> gpui::ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: self.font.clone(),
            color: color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.to_string().into(), self.font_size, &[run], None)
    }
}

impl Focusable for DraftEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Text input from the platform: typed characters, dead keys, the accents of a
/// held key and input methods. Ranges are in UTF-16.
impl EntityInputHandler for DraftEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buffer.range_from_utf16(range);
        *adjusted_range = Some(self.buffer.range_to_utf16(range.clone()));
        Some(self.buffer.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.buffer.selection();
        Some(UTF16Selection {
            reversed: !selection.is_empty() && self.buffer.head() == selection.start,
            range: self.buffer.range_to_utf16(selection),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.buffer.marked()?;
        Some(self.buffer.range_to_utf16(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.unmark();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revision = self.buffer.revision();
        self.buffer.replace_utf16(range, text);
        self.after_edit(revision, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revision = self.buffer.revision();
        self.buffer.compose(range, text, selected);
        self.after_edit(revision, cx);
    }

    /// Where the input method should put its window.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds?;
        let layout = self.lay_out(window)?;
        let offset = self.buffer.range_from_utf16(range).start;
        let row = layout.row_of(offset);
        let origin = point(
            bounds.origin.x + layout.gutter + layout.x_of(row, offset),
            bounds.origin.y + px(PADDING) - self.scroll + layout.metrics.height * row as f32,
        );
        let cell = size(layout.metrics.width, layout.metrics.height);
        Some(Bounds::new(origin, cell))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_under(position, window)?;
        Some(self.buffer.range_to_utf16(offset..offset).start)
    }
}

impl Render for DraftEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id("draft")
            .size_full()
            .cursor_text()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|_, _: &SaveAs, _, cx| cx.emit(DraftEvent::SaveAs)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_drop(cx.listener(|editor, files: &ExternalPaths, window, cx| {
                editor.drop_files(files.paths(), window, cx);
            }))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        move |bounds, window, cx| {
                            view.update(cx, |view, _| view.prepare_paint(bounds, window))
                        }
                    },
                    move |bounds, prepared, window, cx| {
                        let focus_handle = view.read(cx).focus_handle.clone();
                        let input_handler = ElementInputHandler::new(bounds, view.clone());
                        window.handle_input(&focus_handle, input_handler, cx);
                        let Some((layout, scroll)) = prepared else {
                            return;
                        };
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            view.update(cx, |view, cx| {
                                view.paint(bounds, &layout, scroll, window, cx);
                            });
                        });
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    /// An editor with the keyboard, and how many times it said `Send`.
    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<DraftEditor>,
        Rc<RefCell<usize>>,
        &'a mut VisualTestContext,
    ) {
        let text = text.to_string();
        let (editor, cx) = cx.add_window_view(|window, cx| {
            let theme = Theme::builtin(Theme::DEFAULT).unwrap();
            let editor = DraftEditor::new(text, &Settings::default(), &theme, cx);
            window.focus(&editor.focus_handle);
            editor
        });
        let sent = Rc::new(RefCell::new(0));
        cx.update(|_, cx| {
            let sent = sent.clone();
            cx.subscribe(&editor, move |_, event: &DraftEvent, _| {
                if matches!(event, DraftEvent::Send) {
                    *sent.borrow_mut() += 1;
                }
            })
            .detach();
        });
        cx.simulate_resize(size(px(600.0), px(400.0)));
        draw(cx);
        (editor, sent, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear());
        cx.run_until_parked();
    }

    fn text(editor: &Entity<DraftEditor>, cx: &mut VisualTestContext) -> String {
        editor.read_with(cx, |editor, _| editor.text().to_string())
    }

    fn head(editor: &Entity<DraftEditor>, cx: &mut VisualTestContext) -> usize {
        editor.read_with(cx, |editor, _| editor.buffer.head())
    }

    fn selected(editor: &Entity<DraftEditor>, cx: &mut VisualTestContext) -> String {
        editor.read_with(cx, |editor, _| editor.buffer.selected_text().to_string())
    }

    /// The middle of the left edge of the character at an offset, on screen.
    fn place(
        editor: &Entity<DraftEditor>,
        offset: usize,
        cx: &mut VisualTestContext,
    ) -> Point<Pixels> {
        editor.update_in(cx, |editor, window, _| {
            let bounds = editor.bounds.unwrap();
            let layout = editor.lay_out(window).unwrap();
            let row = layout.row_of(offset);
            point(
                bounds.origin.x + layout.gutter + layout.x_of(row, offset) + px(1.0),
                bounds.origin.y + px(PADDING) - editor.scroll
                    + layout.metrics.height * (row as f32 + 0.5),
            )
        })
    }

    #[gpui::test]
    fn json_is_colored_only_when_asked(cx: &mut TestAppContext) {
        let text = "{ \"size\": 12 } // big";
        let (editor, _, cx) = open(text, cx);
        let colors = |cx: &mut VisualTestContext| {
            editor.read_with(cx, |editor, _| {
                let runs = editor.runs(text, text.len()..text.len());
                assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
                runs.iter()
                    .map(|run| (run.len, run.color, run.font.style))
                    .collect::<Vec<_>>()
            })
        };
        let plain = colors(cx);
        assert_eq!(plain.len(), 1);

        editor.update(cx, |editor, cx| editor.color_as_jsonc(cx));
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let style = |capture: &str| theme.syntax_style(capture).unwrap();
        let colored = colors(cx);
        // `"size"` is a key, `12` a number, and the comment is in italics.
        assert!(colored.contains(&(6, style("property").color.into(), FontStyle::Normal)));
        assert!(colored.contains(&(2, style("number").color.into(), FontStyle::Normal)));
        assert!(colored.contains(&(6, style("comment").color.into(), FontStyle::Italic)));
    }

    #[gpui::test]
    fn the_usual_keys_edit_the_text(cx: &mut TestAppContext) {
        let (editor, sent, cx) = open("", cx);
        cx.simulate_input("fix the header");
        cx.simulate_keystrokes("enter tab");
        cx.simulate_input("now");
        assert_eq!(text(&editor, cx), "fix the header\n  now");
        cx.simulate_keystrokes("alt-backspace cmd-backspace cmd-backspace");
        assert_eq!(text(&editor, cx), "fix the header");
        cx.simulate_keystrokes("alt-left shift-alt-left");
        assert_eq!(selected(&editor, cx), "the ");
        cx.simulate_keystrokes("cmd-x cmd-right");
        cx.simulate_input(" ");
        cx.simulate_keystrokes("cmd-v backspace");
        assert_eq!(text(&editor, cx), "fix header the");
        cx.simulate_keystrokes("cmd-z cmd-z");
        assert_eq!(text(&editor, cx), "fix header ");
        cx.simulate_keystrokes("cmd-shift-z");
        assert_eq!(text(&editor, cx), "fix header the ");

        // An arrow leaves the selection by its side.
        cx.simulate_keystrokes("cmd-a left");
        assert_eq!((head(&editor, cx), selected(&editor, cx)), (0, "".into()));
        cx.simulate_keystrokes("delete cmd-a cmd-c right cmd-v");
        assert_eq!(text(&editor, cx), "ix header the ix header the ");

        // cmd-enter is for whoever holds the editor; the text stays.
        assert_eq!(*sent.borrow(), 0);
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(*sent.borrow(), 1);
        assert_eq!(text(&editor, cx), "ix header the ix header the ");
    }

    #[gpui::test]
    fn zed_keys_edit_whole_lines(cx: &mut TestAppContext) {
        let (editor, sent, cx) = open("one\ntwo\nthree", cx);
        cx.simulate_keystrokes("alt-up cmd-shift-enter");
        cx.simulate_input("zero");
        assert_eq!(text(&editor, cx), "one\nzero\nthree\ntwo");
        cx.simulate_keystrokes("cmd-shift-k alt-up alt-up alt-shift-down");
        assert_eq!(text(&editor, cx), "three\nthree\none\ntwo");
        cx.simulate_keystrokes("cmd-] cmd-] cmd-[");
        assert_eq!(text(&editor, cx), "three\n  three\none\ntwo");

        // Nothing selected: cut and copy take the line, pasted above another.
        cx.simulate_keystrokes("cmd-x down cmd-v");
        assert_eq!(text(&editor, cx), "three\none\n  three\ntwo");
        cx.simulate_keystrokes("up up cmd-c cmd-down cmd-v");
        assert_eq!(text(&editor, cx), "three\none\n  three\none\ntwo");
        // Over a selection, it is a paste like any other.
        cx.simulate_keystrokes("shift-alt-left cmd-v");
        assert_eq!(text(&editor, cx), "three\none\n  three\none\none\n");
        assert_eq!(*sent.borrow(), 0);
    }

    #[gpui::test]
    fn the_caret_keeps_its_column_and_follows_wrapped_rows(cx: &mut TestAppContext) {
        let long = "word ".repeat(60);
        let (editor, _, cx) = open(&format!("abcdef\nab\nabcdef\n{long}"), cx);
        cx.simulate_keystrokes("cmd-up right right right right down");
        assert_eq!(head(&editor, cx), "abcdef\nab".len());
        cx.simulate_keystrokes("down");
        assert_eq!(head(&editor, cx), "abcdef\nab\nabcd".len());
        cx.simulate_keystrokes("up up up");
        assert_eq!(head(&editor, cx), 0);

        // Down the rows of the long line, from its first column: none is
        // stepped over, none holds the caret back.
        let start = "abcdef\nab\nabcdef\n".len();
        let rows = editor.update_in(cx, |editor, window, _| {
            let layout = editor.lay_out(window).unwrap();
            let rows = layout.rows.iter().filter(|row| row.line == 3);
            rows.map(|row| row.range.start).collect::<Vec<_>>()
        });
        assert!(rows.len() > 3, "{rows:?}");
        cx.simulate_keystrokes("down down down");
        for row in &rows {
            assert_eq!(head(&editor, cx), *row);
            cx.simulate_keystrokes("down");
        }
        assert_eq!(head(&editor, cx), start + long.len());
        // The end of a wrapped row is on that row.
        cx.simulate_keystrokes("cmd-up down down down cmd-right");
        assert_eq!(head(&editor, cx), rows[1] - 1);
        cx.simulate_keystrokes("cmd-left");
        assert_eq!(head(&editor, cx), start);
    }

    #[gpui::test]
    fn the_mouse_places_the_caret_and_selects(cx: &mut TestAppContext) {
        let (editor, _, cx) = open("one two\nthree four\nfive", cx);
        let none = Modifiers::none();
        let start = place(&editor, 1, cx);
        let two = place(&editor, 4, cx);
        let four = place(&editor, "one two\nthree f".len(), cx);
        cx.simulate_click(two, none);
        assert_eq!(head(&editor, cx), 4);

        // A drag, in both directions, then shift and a click.
        cx.simulate_mouse_down(two, MouseButton::Left, none);
        cx.simulate_mouse_move(four, MouseButton::Left, none);
        assert_eq!(selected(&editor, cx), "two\nthree f");
        cx.simulate_mouse_move(start, MouseButton::Left, none);
        assert_eq!(selected(&editor, cx), "ne ");
        cx.simulate_mouse_up(two, MouseButton::Left, none);
        cx.simulate_mouse_move(four, None, none);
        assert_eq!(selected(&editor, cx), "ne ");
        cx.simulate_click(two, none);
        cx.simulate_click(four, Modifiers::shift());
        assert_eq!(selected(&editor, cx), "two\nthree f");

        // Words, extended by the drag, then a line.
        let press = |count: usize, cx: &mut VisualTestContext| {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: four,
                modifiers: none,
                click_count: count,
                first_mouse: false,
            });
        };
        press(2, cx);
        assert_eq!(selected(&editor, cx), "four");
        cx.simulate_mouse_move(two, MouseButton::Left, none);
        assert_eq!(selected(&editor, cx), "two\nthree four");
        cx.simulate_mouse_up(two, MouseButton::Left, none);
        press(3, cx);
        assert_eq!(selected(&editor, cx), "three four\n");
        cx.simulate_mouse_up(four, MouseButton::Left, none);

        // Below the text: its end.
        cx.simulate_click(point(px(590.0), px(390.0)), none);
        assert_eq!(head(&editor, cx), text(&editor, cx).len());
    }

    #[gpui::test]
    fn dropped_files_put_their_paths_where_they_fall(cx: &mut TestAppContext) {
        let (editor, _, cx) = open("look at  please", cx);
        let gap = place(&editor, "look at ".len(), cx);
        cx.simulate_mouse_move(gap, None, Modifiers::none());
        // GPUI keeps its `ExternalPaths` to itself: the drop is called as its
        // listener calls it.
        let paths = ["/tmp/My shot.png", "/tmp/b.png"].map(PathBuf::from);
        editor.update_in(cx, |editor, window, cx| {
            editor.drop_files(&paths, window, cx);
        });
        let dropped = "look at /tmp/My\\ shot.png /tmp/b.png  please";
        assert_eq!(text(&editor, cx), dropped);
        // Typing goes on after them; one undo takes them away.
        cx.simulate_input("now");
        assert_eq!(text(&editor, cx), dropped.replace("  ", " now "));
        cx.simulate_keystrokes("cmd-z cmd-z");
        assert_eq!(text(&editor, cx), "look at  please");
    }

    #[gpui::test]
    fn the_view_follows_the_caret_and_the_wheel(cx: &mut TestAppContext) {
        let lines: Vec<String> = (1..=100).map(|line| format!("line {line}")).collect();
        let (editor, _, cx) = open(&lines.join("\n"), cx);
        let scroll = |cx: &mut VisualTestContext| {
            draw(cx);
            editor.read_with(cx, |editor, _| editor.scroll)
        };
        // It opens on the caret, at the end.
        let bottom = scroll(cx);
        assert!(bottom > px(400.0), "{bottom:?}");
        cx.simulate_keystrokes("cmd-up");
        assert_eq!(scroll(cx), px(0.0));
        cx.simulate_keystrokes("pagedown pagedown");
        assert!(scroll(cx) > px(100.0));

        let wheel = |lines: f32, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(300.0), px(200.0)),
                delta: gpui::ScrollDelta::Lines(point(0.0, lines)),
                ..ScrollWheelEvent::default()
            });
        };
        // No further than the text, and without moving the caret.
        let caret = head(&editor, cx);
        wheel(-500.0, cx);
        assert_eq!(scroll(cx), bottom);
        wheel(500.0, cx);
        assert_eq!(scroll(cx), px(0.0));
        assert_eq!(head(&editor, cx), caret);
        // Typing comes back to it.
        cx.simulate_input("x");
        assert!(scroll(cx) > px(0.0));
    }
}
