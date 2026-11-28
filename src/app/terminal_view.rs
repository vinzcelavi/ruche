//! Draws one session's screen as a grid of cells.

use gpui::{
    App, Bounds, ContentMask, Context, FocusHandle, Focusable, Font, FontStyle, FontWeight, Pixels,
    SharedString, StrikethroughStyle, TextRun, UnderlineStyle, Window, canvas, div, fill, font,
    outline, point, prelude::*, px, size,
};

use crate::protocol::{Cursor, CursorShape, Frame, Line, SessionId};
use crate::screen::Screen;
use crate::settings::Settings;
use crate::spans::{TextSpan, TextStyle, layout_line};
use crate::theme::{TerminalColors, Theme};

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
}

pub struct TerminalView {
    session: SessionId,
    screen: Screen,
    colors: TerminalColors,
    font: Font,
    font_size: Pixels,
    focus_handle: FocusHandle,
}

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
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Applies a `Snapshot` or an `Update` from the daemon.
    pub fn apply(&mut self, frame: Frame, cx: &mut Context<Self>) {
        self.screen.apply(frame);
        cx.notify();
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let grid = Grid {
            lines: self.screen.lines.clone(),
            cursor: self.screen.cursor,
            colors: self.colors.clone(),
            font: self.font.clone(),
            font_size: self.font_size,
            focused: self.focus_handle.is_focused(window),
        };
        div()
            .size_full()
            .p(px(PADDING))
            .track_focus(&self.focus_handle)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| grid.paint(bounds, window, cx),
                )
                .size_full(),
            )
    }
}

/// Everything one paint needs, detached from the view.
struct Grid {
    lines: Vec<Line>,
    cursor: Option<Cursor>,
    colors: TerminalColors,
    font: Font,
    font_size: Pixels,
    focused: bool,
}

impl Grid {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let metrics = CellMetrics::measure(&self.font, self.font_size, window);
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
                for span in &texts {
                    self.paint_text(span, cell_origin(row, span.column), metrics, window, cx);
                }
            }
            if let Some(cursor) = self.cursor {
                self.paint_cursor(cursor, cell_origin, metrics, window, cx);
            }
        });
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
                        style: TextStyle {
                            color: self.colors.background,
                            bold: false,
                            italic: false,
                            underline: false,
                            strikeout: false,
                        },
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
        Line { cells }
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
