//! The text of a draft while it is edited: what is selected, what an edit does
//! to it and how to undo it. Pure data; `app::draft_editor` draws it.
//!
//! Positions are byte offsets between two characters as the reader sees them
//! (grapheme clusters). Those of the platform's text input are in UTF-16.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// How many steps can be undone.
const UNDO_LIMIT: usize = 500;

/// Edits of the same kind in a row are undone together, except the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Typing,
    Deleting,
    Other,
}

#[derive(Debug, Clone)]
struct Snapshot {
    text: String,
    anchor: usize,
    head: usize,
}

/// What a click selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Caret,
    Word,
    Line,
}

#[derive(Debug, Default)]
pub struct TextBuffer {
    text: String,
    /// Where the selection starts, and where the caret is. The same when
    /// nothing is selected.
    anchor: usize,
    head: usize,
    /// The part being composed (dead key, input method).
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The kind of the last edit, unless the next one starts a new step.
    last_edit: Option<Edit>,
    revision: usize,
}

impl TextBuffer {
    /// The caret starts at the end.
    pub fn new(text: String) -> TextBuffer {
        let end = text.len();
        TextBuffer {
            text,
            anchor: end,
            head: end,
            ..TextBuffer::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Changes whenever the text does.
    pub fn revision(&self) -> usize {
        self.revision
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn head(&self) -> usize {
        self.head
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn select(&mut self, anchor: usize, head: usize) {
        self.anchor = anchor;
        self.head = head;
        self.marked = None;
        self.last_edit = None;
    }

    /// Moves the caret; `extend` selects up to there.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.select(if extend { self.anchor } else { offset }, offset);
    }

    /// The offset one character before.
    pub fn previous(&self, offset: usize) -> usize {
        let character = self.text[..offset].graphemes(true).next_back();
        offset - character.map_or(0, str::len)
    }

    /// The offset one character after.
    pub fn next(&self, offset: usize) -> usize {
        let character = self.text[offset..].graphemes(true).next();
        offset + character.map_or(0, str::len)
    }

    /// The start of the word before.
    pub fn previous_word(&self, offset: usize) -> usize {
        let mut characters = self.text[..offset].graphemes(true).rev().peekable();
        let mut start = offset;
        while let Some(character) = characters.next_if(|character| !is_word(character)) {
            start -= character.len();
        }
        while let Some(character) = characters.next_if(|character| is_word(character)) {
            start -= character.len();
        }
        start
    }

    /// The end of the word after.
    pub fn next_word(&self, offset: usize) -> usize {
        let mut characters = self.text[offset..].graphemes(true).peekable();
        let mut end = offset;
        while let Some(character) = characters.next_if(|character| !is_word(character)) {
            end += character.len();
        }
        while let Some(character) = characters.next_if(|character| is_word(character)) {
            end += character.len();
        }
        end
    }

    /// What a click at `offset` selects. A line comes with its line end.
    pub fn unit_at(&self, offset: usize, unit: Unit) -> Range<usize> {
        let line_start = self.text[..offset].rfind('\n').map_or(0, |end| end + 1);
        let line_end = self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |length| offset + length);
        match unit {
            Unit::Caret => offset..offset,
            Unit::Line => line_start..(line_end + 1).min(self.text.len()),
            Unit::Word => {
                // Past the end of a line, its last word.
                let at = if offset == line_end && offset > line_start {
                    self.previous(offset)
                } else {
                    offset
                };
                let Some(clicked) = self.text[at..line_end].graphemes(true).next() else {
                    return offset..offset;
                };
                let alike = |character: &&str| {
                    is_word(character) == is_word(clicked)
                        && is_blank(character) == is_blank(clicked)
                };
                let length = |characters: &mut dyn Iterator<Item = &str>| {
                    characters.map(str::len).sum::<usize>()
                };
                let before = length(
                    &mut self.text[line_start..at]
                        .graphemes(true)
                        .rev()
                        .take_while(alike),
                );
                let after = length(&mut self.text[at..line_end].graphemes(true).take_while(alike));
                at - before..at + after
            }
        }
    }

    /// Text from the keyboard, in place of the selection.
    pub fn type_text(&mut self, text: &str) {
        self.edit(self.selection(), text, Edit::Typing);
    }

    /// Text from elsewhere, in place of the selection: undone on its own.
    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.edit(self.selection(), &text, Edit::Other);
    }

    /// Deletes the selection, or else what is between the caret and `offset`.
    pub fn delete_to(&mut self, offset: usize) {
        let selection = self.selection();
        if selection.is_empty() {
            let range = offset.min(self.head)..offset.max(self.head);
            self.edit(range, "", Edit::Deleting);
        } else {
            self.edit(selection, "", Edit::Other);
        }
    }

    fn edit(&mut self, range: Range<usize>, text: &str, kind: Edit) {
        if range.is_empty() && text.is_empty() {
            return;
        }
        let joins = self.marked.is_some() || (kind != Edit::Other && self.last_edit == Some(kind));
        if !joins {
            self.undo.push(self.snapshot());
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.text.replace_range(range.clone(), text);
        self.head = range.start + text.len();
        self.anchor = self.head;
        self.marked = None;
        // Typing is undone a word at a time.
        let ends_word = kind == Edit::Typing && text.ends_with(char::is_whitespace);
        self.last_edit = (!ends_word).then_some(kind);
        self.revision += 1;
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.select(snapshot.anchor, snapshot.head);
        self.revision += 1;
    }

    pub fn undo(&mut self) {
        if let Some(before) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.restore(before);
        }
    }

    pub fn redo(&mut self) {
        if let Some(after) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.restore(after);
        }
    }

    /// Text from the platform's input: in place of `range` when it names one,
    /// else of what is being composed, else of the selection.
    pub fn replace_utf16(&mut self, range: Option<Range<usize>>, text: &str) {
        self.edit(self.input_range(range), text, Edit::Typing);
    }

    /// The same for text still being composed. `selected` is within it.
    pub fn compose(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = self.input_range(range);
        let start = range.start;
        self.edit(range, text, Edit::Typing);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        if let Some(selected) = selected {
            self.anchor = start + from_utf16(text, selected.start);
            self.head = start + from_utf16(text, selected.end);
        }
    }

    /// Keeps what was being composed as it is.
    pub fn unmark(&mut self) {
        self.marked = None;
    }

    fn input_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|range| self.range_from_utf16(range))
            .or(self.marked.clone())
            .unwrap_or(self.selection())
    }

    pub fn range_from_utf16(&self, range: Range<usize>) -> Range<usize> {
        let start = from_utf16(&self.text, range.start);
        start..from_utf16(&self.text, range.end).max(start)
    }

    pub fn range_to_utf16(&self, range: Range<usize>) -> Range<usize> {
        let units = |offset: usize| self.text[..offset].encode_utf16().count();
        units(range.start)..units(range.end)
    }
}

/// The byte offset of a UTF-16 one, which is cut to the text.
fn from_utf16(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += character.len_utf16();
    }
    text.len()
}

fn is_word(character: &str) -> bool {
    character.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

fn is_blank(character: &str) -> bool {
    character.starts_with(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> TextBuffer {
        TextBuffer::new(text.to_string())
    }

    #[test]
    fn the_caret_moves_by_what_the_reader_sees_as_a_character() {
        // A letter with a combining accent, then a family of four.
        let text = "e\u{301}👨‍👩‍👧‍👦!";
        let buffer = buffer(text);
        let family = "e\u{301}".len();
        assert_eq!(buffer.next(0), family);
        assert_eq!(buffer.next(family), text.len() - 1);
        assert_eq!(buffer.previous(text.len() - 1), family);
        assert_eq!(buffer.previous(family), 0);
        // Nowhere to go.
        assert_eq!(buffer.previous(0), 0);
        assert_eq!(buffer.next(text.len()), text.len());
    }

    #[test]
    fn words_stop_at_punctuation_and_cross_lines() {
        let buffer = buffer("déjà vu,\n  l'été");
        let at = |part: &str| buffer.text().find(part).unwrap();
        assert_eq!(buffer.next_word(0), "déjà".len());
        assert_eq!(buffer.next_word("déjà".len()), at(","));
        assert_eq!(buffer.next_word(at(",")), at("'"));
        assert_eq!(buffer.previous_word(buffer.text().len()), at("été"));
        assert_eq!(buffer.previous_word(at("l'")), at("vu"));
        assert_eq!(buffer.previous_word(0), 0);
        assert_eq!(buffer.next_word(buffer.text().len()), buffer.text().len());
    }

    #[test]
    fn clicks_select_a_word_or_a_line() {
        let buffer = buffer("fix  été: now\n\nend");
        let select = |offset: usize, unit: Unit| &buffer.text()[buffer.unit_at(offset, unit)];
        let summer = buffer.text().find('é').unwrap();
        assert_eq!(select(summer + 2, Unit::Word), "été");
        assert_eq!(select(4, Unit::Word), "  ");
        assert_eq!(select(summer + "été".len(), Unit::Word), ":");
        // Past the end of the line, then on an empty one.
        let end = buffer.text().find('\n').unwrap();
        assert_eq!(select(end, Unit::Word), "now");
        assert_eq!(select(end + 1, Unit::Word), "");
        assert_eq!(select(2, Unit::Line), "fix  été: now\n");
        assert_eq!(select(end + 1, Unit::Line), "\n");
        assert_eq!(select(end + 3, Unit::Line), "end");
        assert_eq!(select(2, Unit::Caret), "");
    }

    #[test]
    fn typing_and_deleting_replace_the_selection() {
        let mut buffer = buffer("one two");
        buffer.select(7, 4);
        assert_eq!(buffer.selected_text(), "two");
        buffer.type_text("2");
        assert_eq!((buffer.text(), buffer.head()), ("one 2", 5));
        buffer.delete_to(buffer.previous(buffer.head()));
        assert_eq!(buffer.text(), "one ");
        buffer.select(0, 4);
        buffer.delete_to(0);
        assert_eq!(buffer.text(), "");
        // Nothing left to delete: nothing happens.
        let revision = buffer.revision();
        buffer.delete_to(0);
        assert_eq!(buffer.revision(), revision);
        // Line ends of other systems.
        buffer.paste("a\r\nb\rc");
        assert_eq!(buffer.text(), "a\nb\nc");
    }

    #[test]
    fn undo_goes_back_a_word_at_a_time() {
        let mut buffer = buffer("");
        for character in ["h", "i", " ", "y", "o", "u"] {
            buffer.type_text(character);
        }
        buffer.paste(" all");
        for _ in 0..4 {
            buffer.delete_to(buffer.previous(buffer.head()));
        }
        let mut seen = Vec::new();
        for _ in 0..5 {
            buffer.undo();
            seen.push(buffer.text().to_string());
        }
        assert_eq!(seen, ["hi you all", "hi you", "hi ", "", ""]);
        buffer.redo();
        buffer.redo();
        assert_eq!((buffer.text(), buffer.head()), ("hi you", 6));
        // Another edit, and what was undone is gone.
        buffer.type_text("!");
        buffer.redo();
        assert_eq!(buffer.text(), "hi you!");
        // Moving the caret starts a new step.
        buffer.move_to(0, false);
        buffer.type_text("¡");
        buffer.undo();
        assert_eq!(buffer.text(), "hi you!");
    }

    #[test]
    fn a_dead_key_is_composed_in_place_and_undone_with_its_letter() {
        let mut buffer = buffer("🐝 f");
        buffer.compose(None, "^", Some(1..1));
        assert_eq!(buffer.text(), "🐝 f^");
        assert_eq!(buffer.marked(), Some(6..7));
        buffer.replace_utf16(None, "ê");
        assert_eq!((buffer.text(), buffer.marked()), ("🐝 fê", None));
        buffer.undo();
        assert_eq!(buffer.text(), "🐝 f");

        // The accents of a held key name what they replace, in UTF-16.
        assert_eq!(buffer.range_to_utf16(5..6), 3..4);
        buffer.replace_utf16(Some(3..4), "F");
        assert_eq!(buffer.text(), "🐝 F");
        // Out of the text: cut to it.
        assert_eq!(buffer.range_from_utf16(3..99), 5..6);
        // A composition given up leaves nothing.
        buffer.compose(None, "´", None);
        buffer.compose(None, "", None);
        assert_eq!((buffer.text(), buffer.marked()), ("🐝 F", None));
    }
}
