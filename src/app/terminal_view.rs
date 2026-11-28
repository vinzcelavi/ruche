//! Draws one session's screen as a grid of cells.

use std::ops::Range;

use gpui::{
    App, Bounds, ContentMask, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, KeyDownEvent, Pixels, SharedString,
    StrikethroughStyle, TextRun, UTF16Selection, UnderlineStyle, Window, actions, canvas, div,
    fill, font, outline, point, prelude::*, px, size,
};

use crate::keys::{encode_keystroke, encode_paste};

use crate::protocol::{ClientMessage, Cursor, CursorShape, Frame, Line, SessionId};
use crate::screen::Screen;
use crate::settings::Settings;
use crate::spans::{TextSpan, TextStyle, layout_line};
use crate::theme::{TerminalColors, Theme};

actions!(terminal, [Paste, Clear]);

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
                            view.update(cx, |view, _| view.layout = Some((bounds, metrics)));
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
        Line { cells }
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

    #[gpui::test]
    fn composed_text_is_held_until_committed(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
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
