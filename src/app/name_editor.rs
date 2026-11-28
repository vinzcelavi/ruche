//! The one-line editor that replaces a tab's title while it is renamed.
//!
//! Deliberately small: text is typed at the end, backspace removes, enter
//! commits, escape cancels. The whole name starts selected, so typing right
//! away replaces it.

use std::ops::Range;

use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, KeyDownEvent, Pixels, Rgba, UTF16Selection, Window, canvas, div, prelude::*, px,
};

pub enum NameEditorEvent {
    Commit(String),
    Cancel,
}

pub struct NameEditor {
    text: String,
    /// The initial name is still selected as a whole: the next edit replaces
    /// it.
    all_selected: bool,
    /// Text being composed (dead key, input method).
    marked_text: Option<String>,
    focus_handle: FocusHandle,
    text_color: Rgba,
    selection_color: Rgba,
}

impl EventEmitter<NameEditorEvent> for NameEditor {}

impl NameEditor {
    pub fn new(
        text: String,
        text_color: Rgba,
        selection_color: Rgba,
        cx: &mut Context<Self>,
    ) -> NameEditor {
        NameEditor {
            all_selected: !text.is_empty(),
            text,
            marked_text: None,
            focus_handle: cx.focus_handle(),
            text_color,
            selection_color,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn insert(&mut self, text: &str) {
        if std::mem::take(&mut self.all_selected) {
            self.text.clear();
        }
        self.text.push_str(text);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_text.is_some() {
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" => cx.emit(NameEditorEvent::Commit(self.text.clone())),
            "escape" => cx.emit(NameEditorEvent::Cancel),
            "backspace" => {
                if std::mem::take(&mut self.all_selected) {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
            // An arrow or a click-like key just drops the selection.
            "left" | "right" | "home" | "end" => self.all_selected = false,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for NameEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for NameEditor {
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
        // A tab title is one line.
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if !text.is_empty() {
            self.insert(&text);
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

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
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

impl Render for NameEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let focus_handle = self.focus_handle.clone();
        let composing = self.marked_text.clone().unwrap_or_default();
        div()
            .flex()
            .flex_1()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(self.text_color)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .when(self.all_selected, |name| name.bg(self.selection_color))
                    .child(self.text.clone()),
            )
            .child(div().underline().child(composing))
            // The caret.
            .child(div().w(px(1.0)).h(px(16.0)).bg(self.text_color))
            // Registers the platform text input for this editor.
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let input_handler = ElementInputHandler::new(bounds, view);
                        window.handle_input(&focus_handle, input_handler, cx);
                    },
                )
                .size_0(),
            )
    }
}
