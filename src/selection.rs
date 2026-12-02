//! Text selection on the rows the client holds: which cells are selected and
//! what text that is.

use std::ops::Range;

use crate::protocol::{Cell, Line, flags};

/// Characters that end a word on double-click, besides whitespace.
const WORD_SEPARATORS: &str = ",│`|:\"'()[]{}<>";

/// A cell of the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellPoint {
    pub row: usize,
    pub column: usize,
}

/// What a selection grows by: single click, double click, triple click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    Cell,
    Word,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Where the mouse went down, and where it is now.
    pub anchor: CellPoint,
    pub head: CellPoint,
    pub granularity: Granularity,
}

impl Selection {
    pub fn new(point: CellPoint, granularity: Granularity) -> Selection {
        Selection {
            anchor: point,
            head: point,
            granularity,
        }
    }

    /// First and last selected cells, both included, once both ends are
    /// widened to the granularity.
    pub fn range(&self, lines: &[Line], cols: usize) -> (CellPoint, CellPoint) {
        let (start, end) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        let last_column = cols.saturating_sub(1);
        match self.granularity {
            Granularity::Cell => (start, end),
            Granularity::Line => (
                CellPoint {
                    row: start.row,
                    column: 0,
                },
                CellPoint {
                    row: end.row,
                    column: last_column,
                },
            ),
            Granularity::Word => {
                let word = |point: CellPoint| match lines.get(point.row) {
                    Some(line) => word_at(line, point.column.min(last_column)),
                    None => (point.column, point.column),
                };
                (
                    CellPoint {
                        row: start.row,
                        column: word(start).0,
                    },
                    CellPoint {
                        row: end.row,
                        column: word(end).1,
                    },
                )
            }
        }
    }

    /// The selected columns of `row` as `start..end`, if any.
    pub fn columns_on_row(
        &self,
        row: usize,
        lines: &[Line],
        cols: usize,
    ) -> Option<std::ops::Range<usize>> {
        let (start, end) = self.range(lines, cols);
        if row < start.row || row > end.row {
            return None;
        }
        let first = if row == start.row { start.column } else { 0 };
        let last = if row == end.row {
            end.column
        } else {
            cols.saturating_sub(1)
        };
        Some(first..(last + 1).min(cols))
    }

    /// The selected text. Rows end with a line break unless the terminal
    /// wrapped them; trailing blanks of a row are dropped.
    pub fn text(&self, lines: &[Line], cols: usize) -> String {
        let (start, end) = self.range(lines, cols);
        let mut text = String::new();
        for row in start.row..=end.row.min(lines.len().saturating_sub(1)) {
            let Some(columns) = self.columns_on_row(row, lines, cols) else {
                continue;
            };
            let line = &lines[row];
            let mut row_text = String::new();
            for column in columns {
                match line.cells.get(column) {
                    Some(cell) if cell.flags & flags::WIDE_SPACER != 0 => {}
                    Some(cell) => {
                        row_text.push(cell.c);
                        row_text.extend(&cell.zerowidth);
                    }
                    None => row_text.push(' '),
                }
            }
            if line.wrapped && row != end.row {
                text.push_str(&row_text);
            } else {
                text.push_str(row_text.trim_end());
                if row != end.row {
                    text.push('\n');
                }
            }
        }
        text
    }

    /// The selection as it is drawn: each row's selected cells up to its
    /// last character, rather than to the edge of the window. A blank row
    /// inside the selection keeps one cell, so that the shape stays whole.
    pub fn highlight_rows(&self, lines: &[Line], cols: usize) -> Vec<(usize, Range<usize>)> {
        let (_, end) = self.range(lines, cols);
        (0..lines.len())
            .filter_map(|row| {
                let columns = self.columns_on_row(row, lines, cols)?;
                let text_end = lines[row]
                    .cells
                    .iter()
                    .rposition(|cell| !cell.c.is_whitespace())
                    .map_or(0, |last| last + 1);
                let stop = columns.end.min(text_end);
                if stop > columns.start {
                    Some((row, columns.start..stop))
                } else if row != end.row && columns.start < cols {
                    Some((row, columns.start..columns.start + 1))
                } else {
                    None
                }
            })
            .collect()
    }
}

/// Which corners of a highlighted row are rounded: those that no row above
/// or below covers, so that the rows draw one shape. Order: top left, top
/// right, bottom right, bottom left.
pub fn exposed_corners(
    above: Option<&Range<usize>>,
    row: &Range<usize>,
    below: Option<&Range<usize>>,
) -> [bool; 4] {
    let covers = |other: Option<&Range<usize>>, column: usize| {
        other.is_some_and(|other| other.contains(&column))
    };
    let (first, last) = (row.start, row.end.saturating_sub(1));
    [
        !covers(above, first),
        !covers(above, last),
        !covers(below, last),
        !covers(below, first),
    ]
}

fn is_word_cell(cell: Option<&Cell>) -> bool {
    cell.is_some_and(|cell| {
        cell.flags & flags::WIDE_SPACER != 0
            || !(cell.c.is_whitespace() || WORD_SEPARATORS.contains(cell.c))
    })
}

/// First and last columns of the word under `column`. On a separator or a
/// blank, the "word" is that single cell.
pub fn word_at(line: &Line, column: usize) -> (usize, usize) {
    if !is_word_cell(line.cells.get(column)) {
        return (column, column);
    }
    let mut start = column;
    while start > 0 && is_word_cell(line.cells.get(start - 1)) {
        start -= 1;
    }
    let mut end = column;
    while is_word_cell(line.cells.get(end + 1)) {
        end += 1;
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        Line {
            cells: text
                .chars()
                .map(|c| Cell {
                    c,
                    ..Cell::default()
                })
                .collect(),
            wrapped: false,
        }
    }

    fn point(row: usize, column: usize) -> CellPoint {
        CellPoint { row, column }
    }

    fn select(anchor: CellPoint, head: CellPoint, granularity: Granularity) -> Selection {
        Selection {
            anchor,
            head,
            granularity,
        }
    }

    #[test]
    fn cell_selection_in_both_directions() {
        let lines = vec![line("hello world"), line("second line"), line("third")];
        let forward = select(point(0, 6), point(1, 5), Granularity::Cell);
        assert_eq!(forward.text(&lines, 20), "world\nsecond");
        let backward = select(point(1, 5), point(0, 6), Granularity::Cell);
        assert_eq!(backward.text(&lines, 20), "world\nsecond");
        assert_eq!(forward.columns_on_row(0, &lines, 20), Some(6..20));
        assert_eq!(forward.columns_on_row(1, &lines, 20), Some(0..6));
        assert_eq!(forward.columns_on_row(2, &lines, 20), None);
        // Past the end of the text: blanks, trimmed.
        let beyond = select(point(2, 3), point(2, 15), Granularity::Cell);
        assert_eq!(beyond.text(&lines, 20), "rd");
    }

    #[test]
    fn words_and_lines() {
        let lines = vec![line("cd ~/code/ruche && ls (now)"), line("  indented text")];
        assert_eq!(word_at(&lines[0], 5), (3, 14));
        assert_eq!(word_at(&lines[0], 2), (2, 2));
        assert_eq!(word_at(&lines[0], 23), (23, 25));
        assert_eq!(word_at(&lines[0], 60), (60, 60));

        let word = Selection::new(point(0, 8), Granularity::Word);
        assert_eq!(word.text(&lines, 40), "~/code/ruche");
        // Dragging after a double click extends word by word.
        let words = select(point(0, 8), point(1, 4), Granularity::Word);
        assert_eq!(
            words.text(&lines, 40),
            "~/code/ruche && ls (now)\n  indented"
        );

        let whole = Selection::new(point(1, 6), Granularity::Line);
        assert_eq!(whole.text(&lines, 40), "  indented text");
        assert_eq!(whole.columns_on_row(1, &lines, 40), Some(0..40));
        let two = select(point(1, 6), point(0, 0), Granularity::Line);
        assert_eq!(
            two.text(&lines, 40),
            "cd ~/code/ruche && ls (now)\n  indented text"
        );
    }

    #[test]
    fn wrapped_rows_join_and_wide_characters_count_once() {
        let mut first = line("a long comma");
        first.wrapped = true;
        let lines = vec![first, line("nd line"), line("next")];
        let all = select(point(0, 0), point(2, 3), Granularity::Cell);
        assert_eq!(all.text(&lines, 12), "a long command line\nnext");

        let wide = Line {
            cells: vec![
                Cell {
                    c: '漢',
                    flags: flags::WIDE,
                    ..Cell::default()
                },
                Cell {
                    flags: flags::WIDE_SPACER,
                    ..Cell::default()
                },
                Cell {
                    c: 'e',
                    zerowidth: vec!['\u{301}'],
                    ..Cell::default()
                },
            ],
            wrapped: false,
        };
        let selection = select(point(0, 0), point(0, 2), Granularity::Cell);
        assert_eq!(
            selection.text(std::slice::from_ref(&wide), 10),
            "漢e\u{301}"
        );
        // The spacer belongs to the word of its wide character.
        assert_eq!(word_at(&wide, 1), (0, 2));
    }

    #[test]
    fn highlights_stop_at_the_end_of_each_rows_text() {
        let lines = [
            line("first line"),
            line("ab   "),
            line(""),
            line("last row here"),
        ];
        let selection = Selection {
            anchor: CellPoint { row: 0, column: 6 },
            head: CellPoint { row: 3, column: 3 },
            granularity: Granularity::Cell,
        };
        assert_eq!(
            selection.highlight_rows(&lines, 40),
            [(0, 6..10), (1, 0..2), (2, 0..1), (3, 0..4)]
        );
        // Past the text of the last row, nothing is drawn there.
        let past_the_end = Selection {
            anchor: CellPoint { row: 0, column: 0 },
            head: CellPoint { row: 1, column: 30 },
            granularity: Granularity::Cell,
        };
        assert_eq!(
            past_the_end.highlight_rows(&lines[..3], 40),
            [(0, 0..10), (1, 0..2)]
        );
    }

    #[test]
    fn only_corners_no_neighbor_covers_are_rounded() {
        // Alone: all four.
        assert_eq!(exposed_corners(None, &(2..8), None), [true; 4]);
        // Under a wider row: the top corners are covered.
        assert_eq!(
            exposed_corners(Some(&(0..10)), &(2..8), None),
            [false, false, true, true]
        );
        // Over a shorter row: the bottom right corner is out of it.
        assert_eq!(
            exposed_corners(None, &(0..10), Some(&(0..4))),
            [true, true, true, false]
        );
        // A row starting where the one above ends shares no corner with it.
        assert_eq!(
            exposed_corners(Some(&(0..3)), &(3..6), None),
            [true, true, true, true]
        );
    }
}
