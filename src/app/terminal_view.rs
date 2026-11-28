//! Draws one session's screen as a grid of cells.

use std::ops::Range;

use gpui::{
    App, Bounds, ContentMask, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, KeyDownEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollWheelEvent, SharedString,
    StrikethroughStyle, TextRun, UTF16Selection, UnderlineStyle, Window, actions, canvas, div,
    fill, font, outline, point, prelude::*, px, size,
};

use crate::keys::{encode_keystroke, encode_paste};
use crate::mouse::{Button, MouseAction, MouseModifiers, encode_mouse, reports_mouse};
use crate::protocol::{ClientMessage, Cursor, CursorShape, Frame, Line, SessionId};
use crate::screen::Screen;
use crate::selection::{CellPoint, Granularity, Selection};
use crate::settings::Settings;
use crate::spans::{TextSpan, TextStyle, layout_line};
use crate::theme::{TerminalColors, Theme};

actions!(terminal, [Copy, Paste, Clear]);

/// The key context terminal shortcuts are bound in.
pub const KEY_CONTEXT: &str = "Terminal";

/// What the view asks of its owner.
pub enum TerminalEvent {
    /// Send this to the daemon.
    Request(ClientMessage),
}

/// Space between the grid and the edges of the terminal area.
const PADDING: f32 = 8.0;

/// Line height as a multiple of the font size: Zed's "comfortable" terminal
/// default.
const LINE_HEIGHT: f32 = 1.618;

/// Thickness of the beam and underline cursors.
const CURSOR_THICKNESS: f32 = 2.0;

/// Size of one cell, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: Pixels,
    pub height: Pixels,
}

impl CellMetrics {
    pub fn measure(font: &Font, font_size: Pixels, window: &Window) -> CellMetrics {
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(font);
        let width = text_system
            .advance(font_id, font_size, 'm')
            .map(|advance| advance.width)
            .unwrap_or(font_size * 0.6);
        // Whole pixels, so that stacked background rows leave no seam.
        CellMetrics {
            width,
            height: (font_size * LINE_HEIGHT).round(),
        }
    }

    /// How many columns and rows fit in `area`; never less than a terminal
    /// can work with.
    pub fn grid_size(&self, area: gpui::Size<Pixels>) -> (u16, u16) {
        let fit = |available: Pixels, cell: Pixels| (available / cell).floor().clamp(0.0, 10_000.0);
        let cols = fit(area.width, self.width) as u16;
        let rows = fit(area.height, self.height) as u16;
        (cols.max(2), rows.max(1))
    }
}

pub struct TerminalView {
    session: SessionId,
    screen: Screen,
    colors: TerminalColors,
    font: Font,
    font_size: Pixels,
    option_as_meta: bool,
    focus_handle: FocusHandle,
    /// Text being composed (dead key, input method), shown at the cursor
    /// until it is committed.
    marked_text: Option<String>,
    /// Where the grid was last painted.
    layout: Option<(Bounds<Pixels>, CellMetrics)>,
    /// The grid size the daemon was last told about.
    sent_size: Option<(u16, u16)>,
    selection: Option<Selection>,
    /// Where the left button went down, while a selection drag is possible.
    drag_origin: Option<CellPoint>,
    /// The last cell reported to a program tracking the mouse.
    reported_cell: Option<CellPoint>,
    /// Wheel movement not yet turned into whole lines.
    scroll_remainder: f32,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    pub fn new(
        session: SessionId,
        settings: &Settings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> TerminalView {
        TerminalView {
            session,
            screen: Screen::default(),
            colors: theme.terminal.clone(),
            font: font(SharedString::from(settings.buffer_font_family.clone())),
            font_size: px(settings.buffer_font_size),
            option_as_meta: settings.terminal.option_as_meta,
            focus_handle: cx.focus_handle(),
            marked_text: None,
            layout: None,
            sent_size: None,
            selection: None,
            drag_origin: None,
            reported_cell: None,
            scroll_remainder: 0.0,
        }
    }

    /// Takes new settings and theme: fonts, sizes and colors change at the
    /// next paint, which also resizes the session if the cell size changed.
    pub fn apply_settings(&mut self, settings: &Settings, theme: &Theme, cx: &mut Context<Self>) {
        self.colors = theme.terminal.clone();
        self.font = font(SharedString::from(settings.buffer_font_family.clone()));
        self.font_size = px(settings.buffer_font_size);
        self.option_as_meta = settings.terminal.option_as_meta;
        cx.notify();
    }

    /// Columns and rows last announced to the daemon.
    pub fn grid_size(&self) -> Option<(u16, u16)> {
        self.sent_size
    }

    #[cfg(test)]
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Applies a `Snapshot` or an `Update` from the daemon.
    pub fn apply(&mut self, frame: Frame, cx: &mut Context<Self>) {
        if self.selection_is_stale(&frame) {
            self.selection = None;
            self.drag_origin = None;
        }
        self.screen.apply(frame);
        cx.notify();
    }

    /// Whether `frame` moves or rewrites what the selection covers. The
    /// selection lives on the rows the client holds, so it cannot follow text
    /// that scrolls.
    fn selection_is_stale(&self, frame: &Frame) -> bool {
        let Some(selection) = &self.selection else {
            return false;
        };
        let screen = &self.screen;
        if (frame.cols, frame.rows, frame.display_offset)
            != (screen.cols, screen.rows, screen.display_offset)
        {
            return true;
        }
        let (start, end) = selection.range(&screen.lines, screen.cols as usize);
        frame.lines.iter().any(|(row, line)| {
            let row = *row as usize;
            (start.row..=end.row).contains(&row) && screen.lines.get(row) != Some(line)
        })
    }

    /// The cell under a window position, clamped to the grid.
    fn cell_at(&self, position: gpui::Point<Pixels>) -> Option<CellPoint> {
        let (bounds, metrics) = self.layout?;
        let clamp = |offset: Pixels, cell: Pixels, count: u16| {
            ((offset / cell).floor().max(0.0) as usize).min(count.saturating_sub(1) as usize)
        };
        Some(CellPoint {
            row: clamp(
                position.y - bounds.origin.y,
                metrics.height,
                self.screen.rows,
            ),
            column: clamp(
                position.x - bounds.origin.x,
                metrics.width,
                self.screen.cols,
            ),
        })
    }

    /// Whether mouse events go to the program rather than to the selection.
    /// Holding shift always keeps them for the selection.
    fn mouse_goes_to_program(&self, modifiers: &Modifiers) -> bool {
        reports_mouse(&self.screen.mode) && !modifiers.shift
    }

    fn report_mouse(
        &mut self,
        action: MouseAction,
        cell: CellPoint,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modifiers = MouseModifiers {
            shift: false,
            alt: modifiers.alt,
            control: modifiers.control,
        };
        let report = encode_mouse(action, cell.column, cell.row, modifiers, &self.screen.mode);
        if let Some(bytes) = report {
            self.input(bytes, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let (Some(cell), Some(button)) = (self.cell_at(event.position), button(event.button))
        else {
            return;
        };
        if self.mouse_goes_to_program(&event.modifiers) {
            self.reported_cell = Some(cell);
            self.report_mouse(MouseAction::Press(button), cell, &event.modifiers, cx);
            return;
        }
        if button != Button::Left {
            return;
        }
        // One click arms a drag, two select a word, three a line.
        self.drag_origin = Some(cell);
        self.selection = match event.click_count {
            0 | 1 => None,
            2 => Some(Selection::new(cell, Granularity::Word)),
            _ => Some(Selection::new(cell, Granularity::Line)),
        };
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.cell_at(event.position) else {
            return;
        };
        if self.mouse_goes_to_program(&event.modifiers) {
            // Programs want one report per cell crossed, not per pixel.
            if self.reported_cell != Some(cell) {
                self.reported_cell = Some(cell);
                let held = event.pressed_button.and_then(button);
                self.report_mouse(MouseAction::Move(held), cell, &event.modifiers, cx);
            }
            return;
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag_origin = None;
            return;
        }
        match &mut self.selection {
            Some(selection) => selection.head = cell,
            None if cell != origin => {
                self.selection = Some(Selection {
                    anchor: origin,
                    head: cell,
                    granularity: Granularity::Cell,
                });
            }
            None => return,
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_origin = None;
        let (Some(cell), Some(button)) = (self.cell_at(event.position), button(event.button))
        else {
            return;
        };
        if self.mouse_goes_to_program(&event.modifiers) {
            self.report_mouse(MouseAction::Release(button), cell, &event.modifiers, cx);
        }
    }

    /// The wheel scrolls the history, unless the program tracks the mouse
    /// (it gets wheel reports) or sits on the alternate screen (it gets arrow
    /// keys, as there is no history to scroll there).
    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, metrics)) = self.layout else {
            return;
        };
        let delta = event.delta.pixel_delta(metrics.height).y / metrics.height;
        self.scroll_remainder += delta;
        let lines = self.scroll_remainder.trunc();
        if lines == 0.0 {
            return;
        }
        self.scroll_remainder -= lines;
        let (lines, count) = (lines as i32, lines.abs() as usize);
        let mode = self.screen.mode;

        if self.mouse_goes_to_program(&event.modifiers) {
            let Some(cell) = self.cell_at(event.position) else {
                return;
            };
            let action = if lines > 0 {
                MouseAction::WheelUp
            } else {
                MouseAction::WheelDown
            };
            for _ in 0..count {
                self.report_mouse(action, cell, &event.modifiers, cx);
            }
        } else if mode.alt_screen {
            if mode.alternate_scroll {
                let arrow = match (lines > 0, mode.app_cursor) {
                    (true, false) => "\x1b[A",
                    (true, true) => "\x1bOA",
                    (false, false) => "\x1b[B",
                    (false, true) => "\x1bOB",
                };
                self.input(arrow.repeat(count).into_bytes(), cx);
            }
        } else {
            cx.emit(TerminalEvent::Request(ClientMessage::Scroll {
                id: self.session,
                delta: lines,
            }));
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selection) = &self.selection {
            let text = selection.text(&self.screen.lines, self.screen.cols as usize);
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    /// Records where the grid is painted and tells the daemon when the number
    /// of cells that fit changed.
    fn set_layout(&mut self, bounds: Bounds<Pixels>, metrics: CellMetrics, cx: &mut Context<Self>) {
        self.layout = Some((bounds, metrics));
        let (cols, rows) = metrics.grid_size(bounds.size);
        if self.sent_size != Some((cols, rows)) {
            self.sent_size = Some((cols, rows));
            cx.emit(TerminalEvent::Request(ClientMessage::Resize {
                id: self.session,
                cols,
                rows,
                cell_width: f32::from(metrics.width).round() as u16,
                cell_height: f32::from(metrics.height).round() as u16,
            }));
        }
    }

    /// Sends bytes to the session, as typed.
    fn input(&self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Request(ClientMessage::Input {
            id: self.session,
            bytes,
        }));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // While composing, every key belongs to the input method.
        if self.marked_text.is_some() {
            return;
        }
        let encoded = encode_keystroke(&event.keystroke, &self.screen.mode, self.option_as_meta);
        if let Some(bytes) = encoded {
            self.input(bytes, cx);
            cx.stop_propagation();
        }
        // Anything else types text and comes back through the input handler.
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if !text.is_empty() {
            self.input(encode_paste(&text, self.screen.mode.bracketed_paste), cx);
        }
    }

    fn clear(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Request(ClientMessage::Clear {
            id: self.session,
        }));
    }
}

fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// Text input from the platform: typed characters, dead keys and input
/// methods. The terminal has no document; committed text goes straight to the
/// session and only the text being composed is kept.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if !text.is_empty() {
            self.input(text.as_bytes().to_vec(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    /// Where the input method should put its candidate window: the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (bounds, metrics) = self.layout?;
        let cursor = self.screen.cursor?;
        let origin = point(
            bounds.origin.x + metrics.width * cursor.column as f32,
            bounds.origin.y + metrics.height * cursor.row as f32,
        );
        Some(Bounds::new(origin, size(metrics.width, metrics.height)))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = Grid {
            lines: self.screen.lines.clone(),
            cursor: self.screen.cursor,
            marked_text: self.marked_text.clone(),
            selection: self.selection,
            cols: self.screen.cols as usize,
            colors: self.colors.clone(),
            font: self.font.clone(),
            font_size: self.font_size,
            focused: self.focus_handle.is_focused(window),
        };
        let view = cx.entity();
        let focus_handle = self.focus_handle.clone();
        div()
            .size_full()
            .p(px(PADDING))
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::clear))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        let font = self.font.clone();
                        let font_size = self.font_size;
                        move |bounds, window, cx| {
                            let metrics = CellMetrics::measure(&font, font_size, window);
                            view.update(cx, |view, cx| view.set_layout(bounds, metrics, cx));
                            metrics
                        }
                    },
                    move |bounds, metrics, window, cx| {
                        let input_handler = ElementInputHandler::new(bounds, view);
                        window.handle_input(&focus_handle, input_handler, cx);
                        grid.paint(bounds, metrics, window, cx);
                    },
                )
                .size_full(),
            )
    }
}

/// Everything one paint needs, detached from the view.
struct Grid {
    lines: Vec<Line>,
    cursor: Option<Cursor>,
    marked_text: Option<String>,
    selection: Option<Selection>,
    cols: usize,
    colors: TerminalColors,
    font: Font,
    font_size: Pixels,
    focused: bool,
}

impl Grid {
    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let cell_origin = |row: usize, column: usize| {
            point(
                bounds.origin.x + metrics.width * column as f32,
                bounds.origin.y + metrics.height * row as f32,
            )
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (row, line) in self.lines.iter().enumerate() {
                let (backgrounds, texts) = layout_line(line, &self.colors);
                for span in backgrounds {
                    let width = metrics.width * (span.end - span.start) as f32;
                    window.paint_quad(fill(
                        Bounds::new(cell_origin(row, span.start), size(width, metrics.height)),
                        span.color,
                    ));
                }
                let selected = self
                    .selection
                    .and_then(|selection| selection.columns_on_row(row, &self.lines, self.cols));
                if let Some(columns) = selected {
                    let width = metrics.width * columns.len() as f32;
                    window.paint_quad(fill(
                        Bounds::new(cell_origin(row, columns.start), size(width, metrics.height)),
                        self.colors.selection,
                    ));
                }
                for span in &texts {
                    self.paint_text(span, cell_origin(row, span.column), metrics, window, cx);
                }
            }
            match (self.cursor, &self.marked_text) {
                // Text being composed takes the cursor's place, underlined.
                (Some(cursor), Some(marked_text)) => {
                    let origin = cell_origin(cursor.row as usize, cursor.column as usize);
                    let width = metrics.width * marked_text.chars().count() as f32;
                    window.paint_quad(fill(
                        Bounds::new(origin, size(width, metrics.height)),
                        self.colors.background,
                    ));
                    let span = TextSpan {
                        column: cursor.column as usize,
                        text: marked_text.clone(),
                        style: TextStyle {
                            underline: true,
                            ..self.plain(self.colors.foreground)
                        },
                    };
                    self.paint_text(&span, origin, metrics, window, cx);
                }
                (Some(cursor), None) => self.paint_cursor(cursor, cell_origin, metrics, window, cx),
                (None, _) => {}
            }
        });
    }

    /// Unadorned text of the given color.
    fn plain(&self, color: gpui::Rgba) -> TextStyle {
        TextStyle {
            color,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
        }
    }

    fn paint_text(
        &self,
        span: &TextSpan,
        origin: gpui::Point<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let style = span.style;
        // Box-drawing and block characters are drawn to fill the cell, so
        // that they join from row to row whatever the line height.
        let mut characters = span.text.chars();
        if let (Some(character), None) = (characters.next(), characters.next())
            && let Some(shapes) =
                crate::box_drawing::shapes(character, metrics.width.into(), metrics.height.into())
        {
            for shape in shapes {
                let color = gpui::Rgba {
                    a: style.color.a * shape.alpha,
                    ..style.color
                };
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + px(shape.x), origin.y + px(shape.y)),
                        size(px(shape.width), px(shape.height)),
                    ),
                    color,
                ));
            }
            return;
        }
        let run = TextRun {
            len: span.text.len(),
            font: Font {
                weight: if style.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if style.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..self.font.clone()
            },
            color: style.color.into(),
            background_color: None,
            underline: style.underline.then_some(UnderlineStyle {
                thickness: px(1.0),
                color: None,
                wavy: false,
            }),
            strikethrough: style.strikeout.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            }),
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(span.text.clone()),
            self.font_size,
            &[run],
            None,
        );
        let _ = shaped.paint(origin, metrics.height, window, cx);
    }

    fn paint_cursor(
        &self,
        cursor: Cursor,
        cell_origin: impl Fn(usize, usize) -> gpui::Point<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (row, column) = (cursor.row as usize, cursor.column as usize);
        let cell = self.lines.get(row).and_then(|line| line.cells.get(column));
        let wide = cell.is_some_and(|cell| cell.flags & crate::protocol::flags::WIDE != 0);
        let origin = cell_origin(row, column);
        let cell_size = size(metrics.width * if wide { 2.0 } else { 1.0 }, metrics.height);
        let cell_bounds = Bounds::new(origin, cell_size);
        let color = self.colors.cursor;

        // Without focus every shape becomes a hollow box, as in Zed.
        let shape = if self.focused {
            cursor.shape
        } else {
            CursorShape::HollowBlock
        };
        match shape {
            CursorShape::Block => {
                window.paint_quad(fill(cell_bounds, color));
                // The character under the cursor, redrawn in the background
                // color so that it stays readable.
                if let Some(cell) = cell.filter(|cell| cell.c != ' ') {
                    let mut text = String::from(cell.c);
                    text.extend(&cell.zerowidth);
                    let span = TextSpan {
                        column,
                        text,
                        style: self.plain(self.colors.background),
                    };
                    self.paint_text(&span, origin, metrics, window, cx);
                }
            }
            CursorShape::HollowBlock => {
                window.paint_quad(outline(cell_bounds, color, gpui::BorderStyle::default()));
            }
            CursorShape::Beam => {
                let beam = size(px(CURSOR_THICKNESS), metrics.height);
                window.paint_quad(fill(Bounds::new(origin, beam), color));
            }
            CursorShape::Underline => {
                let underline_origin =
                    point(origin.x, origin.y + metrics.height - px(CURSOR_THICKNESS));
                let underline = size(cell_size.width, px(CURSOR_THICKNESS));
                window.paint_quad(fill(Bounds::new(underline_origin, underline), color));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::protocol::{Cell, Color, flags};

    fn line(cells: Vec<Cell>) -> Line {
        Line {
            cells,
            wrapped: false,
        }
    }

    /// A focused view in a test window, and the requests it emits.
    fn focused_view(
        cx: &mut TestAppContext,
    ) -> (
        gpui::Entity<TerminalView>,
        std::rc::Rc<std::cell::RefCell<Vec<ClientMessage>>>,
        &mut gpui::VisualTestContext,
    ) {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(7, &Settings::default(), &theme, cx));
        let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = requests.clone();
        cx.update(|window, cx| {
            cx.bind_keys([
                gpui::KeyBinding::new("cmd-c", Copy, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-v", Paste, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-k", Clear, Some(KEY_CONTEXT)),
            ]);
            cx.subscribe(&view, move |_, event: &TerminalEvent, _| match event {
                TerminalEvent::Request(message) => sink.borrow_mut().push(message.clone()),
            })
            .detach();
            window.focus(&view.focus_handle(cx));
            window.draw(cx).clear();
        });
        (view, requests, cx)
    }

    fn input(text: &str) -> ClientMessage {
        ClientMessage::Input {
            id: 7,
            bytes: text.as_bytes().to_vec(),
        }
    }

    #[gpui::test]
    fn keys_and_typed_text_become_input(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        cx.simulate_keystrokes("ctrl-c up enter");
        cx.simulate_input("hé");
        assert_eq!(
            requests.take(),
            [
                input("\x03"),
                input("\x1b[A"),
                input("\r"),
                input("h"),
                input("é")
            ]
        );

        // The application cursor mode changes what arrows send.
        let frame = Frame {
            cols: 10,
            rows: 1,
            mode: crate::protocol::Mode {
                app_cursor: true,
                bracketed_paste: true,
                ..Default::default()
            },
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        cx.simulate_keystrokes("up");
        assert_eq!(requests.take(), [input("\x1bOA")]);

        cx.write_to_clipboard(gpui::ClipboardItem::new_string("two\nlines".to_string()));
        cx.simulate_keystrokes("cmd-v cmd-k");
        assert_eq!(
            requests.take(),
            [
                input("\x1b[200~two\nlines\x1b[201~"),
                ClientMessage::Clear { id: 7 }
            ]
        );
    }

    fn text_line(text: &str) -> Line {
        line(
            text.chars()
                .map(|c| Cell {
                    c,
                    ..Cell::default()
                })
                .collect(),
        )
    }

    /// A 20x3 screen showing three rows of text.
    fn show_text(
        view: &gpui::Entity<TerminalView>,
        mode: crate::protocol::Mode,
        cx: &mut gpui::VisualTestContext,
    ) {
        let frame = Frame {
            cols: 20,
            rows: 3,
            lines: vec![
                (0, text_line("hello brave world")),
                (1, text_line("second row")),
                (2, text_line("third row")),
            ],
            mode,
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        cx.update(|window, cx| window.draw(cx).clear());
    }

    /// The middle of a cell, in window coordinates.
    fn cell_center(
        view: &gpui::Entity<TerminalView>,
        row: usize,
        column: usize,
        cx: &gpui::VisualTestContext,
    ) -> gpui::Point<Pixels> {
        view.read_with(cx, |view, _| {
            let (bounds, metrics) = view.layout.unwrap();
            point(
                bounds.origin.x + metrics.width * (column as f32 + 0.5),
                bounds.origin.y + metrics.height * (row as f32 + 0.5),
            )
        })
    }

    fn selected_text(
        view: &gpui::Entity<TerminalView>,
        cx: &gpui::VisualTestContext,
    ) -> Option<String> {
        view.read_with(cx, |view, _| {
            view.selection
                .map(|selection| selection.text(&view.screen.lines, view.screen.cols as usize))
        })
    }

    #[gpui::test]
    fn dragging_selects_and_cmd_c_copies(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        requests.take();
        let none = Modifiers::none();

        // A plain click selects nothing.
        let start = cell_center(&view, 0, 6, cx);
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_up(start, MouseButton::Left, none);
        assert_eq!(selected_text(&view, cx), None);

        // Press, drag across two rows, release.
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(cell_center(&view, 1, 5, cx), MouseButton::Left, none);
        cx.simulate_mouse_up(cell_center(&view, 1, 5, cx), MouseButton::Left, none);
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond")
        );
        cx.update(|window, cx| window.draw(cx).clear());
        // Moving without the button held changes nothing.
        cx.simulate_mouse_move(cell_center(&view, 2, 2, cx), None, none);
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond")
        );

        cx.simulate_keystrokes("cmd-c");
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("brave world\nsecond"));
        // Selecting never talks to the session.
        assert!(requests.borrow().is_empty());
    }

    #[gpui::test]
    fn double_and_triple_clicks_select_words_and_lines(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        let click = |count: usize, position| MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        };
        let on_brave = cell_center(&view, 0, 8, cx);
        cx.simulate_event(click(2, on_brave));
        assert_eq!(selected_text(&view, cx).as_deref(), Some("brave"));
        // Dragging after the double click extends by whole words.
        cx.simulate_mouse_move(
            cell_center(&view, 1, 8, cx),
            MouseButton::Left,
            Modifiers::none(),
        );
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond row")
        );
        cx.simulate_mouse_up(on_brave, MouseButton::Left, Modifiers::none());

        cx.simulate_event(click(3, cell_center(&view, 2, 1, cx)));
        assert_eq!(selected_text(&view, cx).as_deref(), Some("third row"));
    }

    #[gpui::test]
    fn the_selection_drops_when_its_text_changes(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        let select_first_row = |view: &mut TerminalView| {
            view.selection = Some(Selection::new(
                CellPoint { row: 0, column: 0 },
                Granularity::Line,
            ));
        };
        let update = |row: u16, text: &str, display_offset: u32| Frame {
            cols: 20,
            rows: 3,
            lines: vec![(row, text_line(text))],
            display_offset,
            ..Frame::default()
        };
        view.update(cx, |view, cx| {
            select_first_row(view);
            // Another row changes, or the same row is sent again unchanged.
            view.apply(update(2, "new third row", 0), cx);
            view.apply(update(0, "hello brave world", 0), cx);
            assert!(view.selection.is_some());
            // The selected row is rewritten.
            view.apply(update(0, "something else", 0), cx);
            assert!(view.selection.is_none());

            select_first_row(view);
            // The viewport scrolls.
            view.apply(update(2, "new third row", 4), cx);
            assert!(view.selection.is_none());
        });
    }

    #[gpui::test]
    fn the_wheel_scrolls_history_or_talks_to_the_program(cx: &mut TestAppContext) {
        use crate::protocol::Mode;
        let (view, requests, cx) = focused_view(cx);
        let wheel = |lines: f32, position| ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Lines(point(0.0, lines)),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        };

        show_text(&view, Mode::default(), cx);
        requests.take();
        let position = cell_center(&view, 1, 3, cx);
        cx.simulate_event(wheel(3.0, position));
        cx.simulate_event(wheel(-1.0, position));
        // Fractions add up to whole lines.
        cx.simulate_event(wheel(0.5, position));
        cx.simulate_event(wheel(0.5, position));
        assert_eq!(
            requests.take(),
            [
                ClientMessage::Scroll { id: 7, delta: 3 },
                ClientMessage::Scroll { id: 7, delta: -1 },
                ClientMessage::Scroll { id: 7, delta: 1 },
            ]
        );

        // A full-screen program without mouse tracking gets arrow keys.
        show_text(
            &view,
            Mode {
                alt_screen: true,
                alternate_scroll: true,
                ..Mode::default()
            },
            cx,
        );
        cx.simulate_event(wheel(2.0, position));
        assert_eq!(requests.take(), [input("\x1b[A\x1b[A")]);

        // A program tracking the mouse gets wheel reports at the pointer.
        show_text(
            &view,
            Mode {
                mouse_report_click: true,
                sgr_mouse: true,
                ..Mode::default()
            },
            cx,
        );
        cx.simulate_event(wheel(-2.0, position));
        assert_eq!(
            requests.take(),
            [input("\x1b[<65;4;2M"), input("\x1b[<65;4;2M")]
        );
    }

    #[gpui::test]
    fn mouse_tracking_programs_get_reports_instead_of_a_selection(cx: &mut TestAppContext) {
        use crate::protocol::Mode;
        let (view, requests, cx) = focused_view(cx);
        show_text(
            &view,
            Mode {
                mouse_drag: true,
                sgr_mouse: true,
                ..Mode::default()
            },
            cx,
        );
        requests.take();
        let none = Modifiers::none();
        let (from, to) = (cell_center(&view, 0, 0, cx), cell_center(&view, 1, 2, cx));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        // Still in the same cell: no second report.
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(
            requests.take(),
            [
                input("\x1b[<0;1;1M"),
                input("\x1b[<32;3;2M"),
                input("\x1b[<0;3;2m")
            ]
        );
        assert_eq!(selected_text(&view, cx), None);

        // Shift takes the mouse back for selecting.
        let shift = Modifiers {
            shift: true,
            ..Modifiers::none()
        };
        cx.simulate_mouse_down(from, MouseButton::Left, shift);
        cx.simulate_mouse_move(cell_center(&view, 0, 4, cx), MouseButton::Left, shift);
        cx.simulate_mouse_up(to, MouseButton::Left, shift);
        assert_eq!(selected_text(&view, cx).as_deref(), Some("hello"));
        assert!(requests.borrow().is_empty());
    }

    #[test]
    fn grid_size_counts_whole_cells() {
        let metrics = CellMetrics {
            width: px(7.5),
            height: px(19.0),
        };
        assert_eq!(metrics.grid_size(size(px(750.0), px(380.0))), (100, 20));
        assert_eq!(metrics.grid_size(size(px(757.4), px(398.9))), (100, 20));
        // Too small to hold anything: the minimum a terminal accepts.
        assert_eq!(metrics.grid_size(size(px(3.0), px(0.0))), (2, 1));
    }

    #[gpui::test]
    fn the_daemon_is_told_when_the_grid_size_changes(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        let expected = |view: &TerminalView| {
            let (bounds, metrics) = view.layout.unwrap();
            let (cols, rows) = metrics.grid_size(bounds.size);
            ClientMessage::Resize {
                id: 7,
                cols,
                rows,
                cell_width: f32::from(metrics.width).round() as u16,
                cell_height: f32::from(metrics.height).round() as u16,
            }
        };
        // The first paint (before this test could listen) recorded the size.
        let first = view.read_with(cx, |view, _| {
            let ClientMessage::Resize { cols, rows, .. } = expected(view) else {
                unreachable!()
            };
            assert_eq!(view.sent_size, Some((cols, rows)));
            expected(view)
        });
        // Painting again at the same size says nothing.
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(requests.borrow().is_empty());

        cx.simulate_resize(size(px(400.0), px(300.0)));
        cx.update(|window, cx| window.draw(cx).clear());
        let second = view.read_with(cx, |view, _| expected(view));
        assert_ne!(second, first);
        assert_eq!(requests.take(), [second]);
    }

    #[gpui::test]
    fn composed_text_is_held_until_committed(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        // A dead key: the accent is marked, nothing is sent yet.
        view.update_in(cx, |view, window, cx| {
            view.replace_and_mark_text_in_range(None, "^", None, window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(0..1));
        });
        assert!(requests.borrow().is_empty());
        cx.update(|window, cx| window.draw(cx).clear());
        // The next key completes it.
        view.update_in(cx, |view, window, cx| {
            view.replace_text_in_range(None, "ê", window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
        });
        assert_eq!(requests.take(), [input("ê")]);
    }

    /// Runs the whole paint path on a frame using every kind of cell and each
    /// cursor shape. The test platform draws nothing; this catches panics and
    /// out-of-range accesses.
    #[gpui::test]
    fn painting_a_busy_frame_does_not_panic(cx: &mut TestAppContext) {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(1, &Settings::default(), &theme, cx));
        let cells = vec![
            Cell {
                c: 'a',
                ..Cell::default()
            },
            Cell {
                c: '漢',
                flags: flags::WIDE | flags::BOLD,
                ..Cell::default()
            },
            Cell {
                flags: flags::WIDE_SPACER,
                ..Cell::default()
            },
            Cell {
                c: 'x',
                fg: Color::Indexed(200),
                bg: Color::Rgb(9, 9, 9),
                flags: flags::INVERSE | flags::UNDERLINE | flags::ITALIC,
                ..Cell::default()
            },
            Cell {
                c: 'e',
                zerowidth: vec!['\u{301}'],
                flags: flags::DIM | flags::STRIKEOUT,
                ..Cell::default()
            },
        ];
        let shapes = [
            Some(CursorShape::Block),
            Some(CursorShape::Beam),
            Some(CursorShape::Underline),
            Some(CursorShape::HollowBlock),
            None,
        ];
        for (index, shape) in shapes.into_iter().enumerate() {
            let frame = Frame {
                cols: 10,
                rows: 3,
                lines: vec![
                    (0, line(cells.clone())),
                    (1, line(Vec::new())),
                    (2, line(cells.clone())),
                ],
                // On the wide character, then past the end of a line.
                cursor: shape.map(|shape| Cursor {
                    row: index as u16 % 3,
                    column: 1 + index as u16 * 4,
                    shape,
                }),
                ..Frame::default()
            };
            view.update(cx, |view, cx| view.apply(frame, cx));
            cx.update(|window, cx| window.draw(cx).clear());
        }
        assert_eq!(view.read_with(cx, |view, _| view.screen.lines.len()), 3);
    }
}
