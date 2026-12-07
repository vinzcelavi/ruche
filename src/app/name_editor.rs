//! The one-line editor that replaces a tab's title while it is renamed.
//!
//! The whole name starts selected, so typing right away replaces it. The
//! caret moves with the arrows and the mouse, with the usual macOS keys;
//! enter commits, escape cancels. The name is drawn in the font of the title
//! line around the editor.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, DispatchPhase, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, ShapedLine, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::text_buffer::{TextBuffer, Unit};

const CARET_WIDTH: Pixels = px(1.0);

pub enum NameEditorEvent {
    Commit(String),
    Cancel,
}

pub struct NameEditor {
    buffer: TextBuffer,
    focus_handle: FocusHandle,
    text_color: Rgba,
    selection_color: Rgba,
    /// Where the editor was last painted, and the font and size it drew the
    /// name in.
    painted: Option<(Bounds<Pixels>, Font, Pixels)>,
    /// How far the name is scrolled to the left, when it is wider than the
    /// editor: the caret stays in view.
    scroll: Pixels,
    /// While the left button is down: what it selected, which dragging
    /// extends by the same unit.
    drag: Option<(Range<usize>, Unit)>,
}

impl EventEmitter<NameEditorEvent> for NameEditor {}

/// A tab title is one line: line ends and other control characters become
/// a space between what they separated.
fn one_line(text: &str) -> String {
    let parts: Vec<&str> = text
        .split(char::is_control)
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" ")
}

impl NameEditor {
    pub fn new(
        text: String,
        text_color: Rgba,
        selection_color: Rgba,
        cx: &mut Context<Self>,
    ) -> NameEditor {
        let mut buffer = TextBuffer::new(text);
        buffer.select(0, buffer.text().len());
        NameEditor {
            buffer,
            focus_handle: cx.focus_handle(),
            text_color,
            selection_color,
            painted: None,
            scroll: px(0.0),
            drag: None,
        }
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// The name shaped as it was last painted. `None` before the first paint.
    fn shape(&self, window: &Window) -> Option<(Bounds<Pixels>, ShapedLine)> {
        let (bounds, font, font_size) = self.painted.clone()?;
        let text = self.buffer.text();
        let marked = self.buffer.marked().unwrap_or(text.len()..text.len());
        let run = |range: Range<usize>, underlined: bool| TextRun {
            len: range.len(),
            font: font.clone(),
            color: self.text_color.into(),
            background_color: None,
            underline: underlined.then_some(UnderlineStyle {
                thickness: px(1.0),
                color: None,
                wavy: false,
            }),
            strikethrough: None,
        };
        let runs: Vec<TextRun> = [
            run(0..marked.start, false),
            run(marked.clone(), true),
            run(marked.end..text.len(), false),
        ]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect();
        let line = window
            .text_system()
            .shape_line(text.to_string().into(), font_size, &runs, None);
        Some((bounds, line))
    }

    /// The offset nearest to a window position.
    fn offset_under(&self, position: Point<Pixels>, window: &Window) -> Option<usize> {
        let (bounds, line) = self.shape(window)?;
        Some(line.closest_index_for_x(position.x - bounds.origin.x + self.scroll))
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        // While composing, every key belongs to the input method.
        if self.buffer.is_composing() || modifiers.control {
            return;
        }
        let (command, word, extend) = (modifiers.platform, modifiers.alt, modifiers.shift);
        let buffer = &mut self.buffer;
        let (head, end) = (buffer.head(), buffer.text().len());
        let selection = buffer.selection();
        let backward = match () {
            _ if command => 0,
            _ if word => buffer.previous_word(head),
            _ => buffer.previous(head),
        };
        let forward = match () {
            _ if command => end,
            _ if word => buffer.next_word(head),
            _ => buffer.next(head),
        };
        // Without shift, an arrow leaves the selection by its side.
        let leaves = !selection.is_empty() && !extend && !command && !word;
        match event.keystroke.key.as_str() {
            "enter" => cx.emit(NameEditorEvent::Commit(buffer.text().to_string())),
            "escape" => cx.emit(NameEditorEvent::Cancel),
            "left" if leaves => buffer.move_to(selection.start, false),
            "right" if leaves => buffer.move_to(selection.end, false),
            "left" => buffer.move_to(backward, extend),
            "right" => buffer.move_to(forward, extend),
            "up" | "home" => buffer.move_to(0, extend),
            "down" | "end" => buffer.move_to(end, extend),
            "backspace" => buffer.delete_to(backward),
            "delete" => buffer.delete_to(forward),
            "a" if command => buffer.select(0, end),
            "c" | "x" if command => {
                if !selection.is_empty() {
                    let selected = buffer.selected_text().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(selected));
                    if event.keystroke.key == "x" {
                        buffer.delete_to(head);
                    }
                }
            }
            "v" if command => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    buffer.paste(&one_line(&text));
                }
            }
            "z" if command && extend => buffer.redo(),
            "z" if command => buffer.undo(),
            // Text, which comes back through the input handler, or a shortcut
            // that is not the editor's.
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The tab around would take it as a click on itself, or a drag.
        cx.stop_propagation();
        window.focus(&self.focus_handle);
        let Some(offset) = self.offset_under(event.position, window) else {
            return;
        };
        let unit = match event.click_count {
            0 | 1 => Unit::Caret,
            2 => Unit::Word,
            _ => Unit::Line,
        };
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

    /// Wherever the mouse is in the window: a drag goes on past the editor.
    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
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
        cx.notify();
    }

    /// Records where the editor is painted, in which font, and scrolls the
    /// caret into view.
    fn prepare_paint(&mut self, bounds: Bounds<Pixels>, window: &Window) -> Option<ShapedLine> {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        self.painted = Some((bounds, style.font(), font_size));
        let (_, line) = self.shape(window)?;
        let room = bounds.size.width - CARET_WIDTH;
        let caret = line.x_for_index(self.buffer.head());
        let furthest = (line.width - room).max(px(0.0));
        self.scroll = self
            .scroll
            .min(caret)
            .max(caret - room)
            .clamp(px(0.0), furthest);
        Some(line)
    }

    fn paint(&self, bounds: Bounds<Pixels>, line: &ShapedLine, window: &mut Window, cx: &mut App) {
        let origin = point(bounds.origin.x - self.scroll, bounds.origin.y);
        let height = bounds.size.height;
        let selection = self.buffer.selection();
        if !selection.is_empty() {
            let left = line.x_for_index(selection.start);
            let right = line.x_for_index(selection.end);
            window.paint_quad(fill(
                Bounds::new(point(origin.x + left, origin.y), size(right - left, height)),
                self.selection_color,
            ));
        }
        let _ = line.paint(origin, height, window, cx);
        if self.focus_handle.is_focused(window) {
            let x = origin.x + line.x_for_index(self.buffer.head());
            window.paint_quad(fill(
                Bounds::new(point(x, origin.y), size(CARET_WIDTH, height)),
                self.text_color,
            ));
        }
    }
}

impl Focusable for NameEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Text input from the platform: typed characters, dead keys, the accents of a
/// held key and input methods. Ranges are in UTF-16.
impl EntityInputHandler for NameEditor {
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
        let text = one_line(text);
        if !text.is_empty() {
            self.buffer.replace_utf16(range, &text);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.compose(range, text, selected);
        cx.notify();
    }

    /// Where the input method should put its window.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (bounds, line) = self.shape(window)?;
        let range = self.buffer.range_from_utf16(range);
        let left = bounds.origin.x - self.scroll + line.x_for_index(range.start);
        let right = bounds.origin.x - self.scroll + line.x_for_index(range.end);
        Some(Bounds::new(
            point(left, bounds.origin.y),
            size((right - left).max(CARET_WIDTH), bounds.size.height),
        ))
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

impl Render for NameEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .w_full()
            // The height of the title line the editor stands in.
            .h(window.line_height())
            .cursor_text()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        move |bounds, window, cx| {
                            view.update(cx, |view, _| view.prepare_paint(bounds, window))
                        }
                    },
                    move |bounds, line, window, cx| {
                        let focus_handle = view.read(cx).focus_handle.clone();
                        let input_handler = ElementInputHandler::new(bounds, view.clone());
                        window.handle_input(&focus_handle, input_handler, cx);
                        window.on_mouse_event({
                            let view = view.clone();
                            move |event: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Bubble {
                                    view.update(cx, |view, cx| {
                                        view.on_mouse_move(event, window, cx);
                                    });
                                }
                            }
                        });
                        let Some(line) = line else {
                            return;
                        };
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            view.update(cx, |view, cx| view.paint(bounds, &line, window, cx));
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

    /// An editor with the keyboard, and what it last said.
    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<NameEditor>,
        Rc<RefCell<Option<String>>>,
        &'a mut VisualTestContext,
    ) {
        let text = text.to_string();
        let (editor, cx) = cx.add_window_view(|window, cx| {
            let color = Rgba::default();
            let editor = NameEditor::new(text, color, color, cx);
            window.focus(&editor.focus_handle);
            editor
        });
        let said = Rc::new(RefCell::new(None));
        cx.update(|_, cx| {
            let said = said.clone();
            cx.subscribe(&editor, move |_, event: &NameEditorEvent, _| {
                *said.borrow_mut() = Some(match event {
                    NameEditorEvent::Commit(name) => name.clone(),
                    NameEditorEvent::Cancel => "cancelled".to_string(),
                });
            })
            .detach();
        });
        cx.simulate_resize(size(px(400.0), px(100.0)));
        cx.update(|window, cx| window.draw(cx).clear());
        cx.run_until_parked();
        (editor, said, cx)
    }

    fn text(editor: &Entity<NameEditor>, cx: &mut VisualTestContext) -> String {
        editor.read_with(cx, |editor, _| editor.text().to_string())
    }

    fn head(editor: &Entity<NameEditor>, cx: &mut VisualTestContext) -> usize {
        editor.read_with(cx, |editor, _| editor.buffer.head())
    }

    fn selected(editor: &Entity<NameEditor>, cx: &mut VisualTestContext) -> String {
        editor.read_with(cx, |editor, _| editor.buffer.selected_text().to_string())
    }

    /// Just after the left edge of the character at an offset, on screen.
    fn place(
        editor: &Entity<NameEditor>,
        offset: usize,
        cx: &mut VisualTestContext,
    ) -> Point<Pixels> {
        editor.update_in(cx, |editor, window, _| {
            let (bounds, line) = editor.shape(window).unwrap();
            point(
                bounds.origin.x - editor.scroll + line.x_for_index(offset) + px(1.0),
                bounds.center().y,
            )
        })
    }

    #[gpui::test]
    fn the_caret_moves_with_the_usual_keys(cx: &mut TestAppContext) {
        let (editor, said, cx) = open("Plugin Figma", cx);
        // The name starts selected; an arrow leaves it by its side.
        assert_eq!(selected(&editor, cx), "Plugin Figma");
        cx.simulate_keystrokes("right left left");
        assert_eq!(head(&editor, cx), "Plugin Fig".len());
        cx.simulate_input("ue");
        assert_eq!(text(&editor, cx), "Plugin Figuema");
        cx.simulate_keystrokes("alt-left alt-left shift-alt-right");
        assert_eq!(selected(&editor, cx), "Plugin");
        cx.simulate_keystrokes("cmd-x end");
        cx.simulate_input(" ");
        cx.simulate_keystrokes("cmd-v cmd-left delete");
        assert_eq!(text(&editor, cx), "Figuema Plugin");
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(text(&editor, cx), " Figuema Plugin");
        cx.simulate_keystrokes("cmd-right shift-home backspace");
        assert_eq!(text(&editor, cx), "");

        // Pasted lines make one name.
        cx.write_to_clipboard(ClipboardItem::new_string("one\ntwo\r\n".into()));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(text(&editor, cx), "one two");
        assert_eq!(*said.borrow(), None);
        cx.simulate_keystrokes("enter");
        assert_eq!(said.borrow().as_deref(), Some("one two"));
    }

    #[gpui::test]
    fn the_mouse_places_the_caret_and_selects(cx: &mut TestAppContext) {
        let (editor, _, cx) = open("one two three", cx);
        let none = Modifiers::none();
        let two = place(&editor, 4, cx);
        cx.simulate_click(two, none);
        assert_eq!(head(&editor, cx), 4);
        cx.simulate_input("+");
        assert_eq!(text(&editor, cx), "one +two three");

        // A drag, past the editor too.
        let two = place(&editor, 5, cx);
        let three = place(&editor, "one +two th".len(), cx);
        cx.simulate_mouse_down(two, MouseButton::Left, none);
        cx.simulate_mouse_move(three, MouseButton::Left, none);
        assert_eq!(selected(&editor, cx), "two th");
        cx.simulate_mouse_move(point(px(-50.0), px(300.0)), MouseButton::Left, none);
        assert_eq!(selected(&editor, cx), "one +");
        cx.simulate_mouse_up(two, MouseButton::Left, none);
        cx.simulate_mouse_move(three, None, none);
        assert_eq!(selected(&editor, cx), "one +");
        cx.simulate_click(three, Modifiers::shift());
        assert_eq!(selected(&editor, cx), "two th");

        // A double click takes a word, a triple one the whole name.
        let press = |count: usize, cx: &mut VisualTestContext| {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: three,
                modifiers: none,
                click_count: count,
                first_mouse: false,
            });
        };
        press(2, cx);
        assert_eq!(selected(&editor, cx), "three");
        press(3, cx);
        assert_eq!(selected(&editor, cx), "one +two three");
    }

    #[gpui::test]
    fn a_long_name_scrolls_to_the_caret(cx: &mut TestAppContext) {
        let long = "word ".repeat(40);
        let (editor, _, cx) = open(&long, cx);
        let scroll = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
            editor.read_with(cx, |editor, _| editor.scroll)
        };
        // It opens on the caret, at the end.
        assert!(scroll(cx) > px(100.0));
        cx.simulate_keystrokes("home");
        assert_eq!(scroll(cx), px(0.0));
    }

    #[test]
    fn control_characters_become_spaces() {
        assert_eq!(one_line("a\r\nb\tc\n"), "a b c");
        assert_eq!(one_line("\n"), "");
        assert_eq!(one_line(" kept "), " kept ");
    }
}
