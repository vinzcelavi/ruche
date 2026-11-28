//! The client's copy of a session's visible screen, kept up to date by
//! applying the daemon's frames.

use crate::protocol::{Cursor, Frame, Line, Mode};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    pub cols: u16,
    pub rows: u16,
    /// One entry per row; cells past the end of a line are blank.
    pub lines: Vec<Line>,
    pub cursor: Option<Cursor>,
    pub mode: Mode,
    pub display_offset: u32,
    pub history_size: u32,
}

impl Screen {
    /// Applies a `Snapshot` or an `Update` frame.
    pub fn apply(&mut self, frame: Frame) {
        self.cols = frame.cols;
        self.rows = frame.rows;
        self.lines.resize_with(frame.rows as usize, Line::default);
        for (row, line) in frame.lines {
            if let Some(slot) = self.lines.get_mut(row as usize) {
                *slot = line;
            }
        }
        self.cursor = frame.cursor;
        self.mode = frame.mode;
        self.display_offset = frame.display_offset;
        self.history_size = frame.history_size;
    }

    /// The screen as text, one line per row, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            let content: String = line.cells.iter().map(|cell| cell.c).collect();
            text.push_str(content.trim_end());
            text.push('\n');
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Cell;

    fn line(text: &str) -> Line {
        Line {
            wrapped: false,
            cells: text
                .chars()
                .map(|c| Cell {
                    c,
                    ..Cell::default()
                })
                .collect(),
        }
    }

    #[test]
    fn frames_apply_row_by_row() {
        let mut screen = Screen::default();
        screen.apply(Frame {
            cols: 10,
            rows: 3,
            lines: vec![(0, line("one")), (1, line("two")), (2, line(""))],
            ..Frame::default()
        });
        assert_eq!(screen.text(), "one\ntwo\n\n");
        screen.apply(Frame {
            cols: 10,
            rows: 3,
            lines: vec![(1, line("2")), (7, line("out of range"))],
            display_offset: 4,
            ..Frame::default()
        });
        assert_eq!(screen.text(), "one\n2\n\n");
        assert_eq!(screen.display_offset, 4);
        // A resize drops the rows that no longer exist.
        screen.apply(Frame {
            cols: 10,
            rows: 1,
            lines: vec![],
            ..Frame::default()
        });
        assert_eq!(screen.text(), "one\n");
    }
}
