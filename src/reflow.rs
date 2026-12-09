//! Claude Code breaks its text to the window's width itself: it writes real
//! line breaks and indents the next row, where the terminal would have
//! wrapped the row and marked it so. A copied paragraph would come out cut
//! in rows. This guesses, from the rows alone, where Claude Code broke them,
//! so that a copy in a Claude tab joins them again.

use crate::protocol::{Cell, Line, flags};

/// What starts a list item, or one of Claude Code's own rows (a message, the
/// prompt, a tool's result), when a blank follows it.
const BULLETS: &[char] = &['-', '*', '+', '•', '◦', '▪', '⏺', '❯', '⎿'];

/// What joins `row` to the next one, when Claude Code broke the row there to
/// fit the window: a space between two words, nothing inside a word longer
/// than a row. `None` for a line break of the text itself.
pub fn joint(lines: &[Line], row: usize, cols: usize) -> Option<&'static str> {
    let (line, next) = (lines.get(row)?, lines.get(row + 1)?);
    let end = text_end(line);
    let indent = first_text_cell(next)?;
    // Claude Code's own rows start at the left edge, its text never does.
    if end == 0 || indent == 0 || starts_item(next, indent) || is_frame(line) || is_frame(next) {
        return None;
    }
    // The rest of a broken row starts where its text did, or left of it when
    // that text is indented within its block: code, a list item.
    if indent > text_start(line)? {
        return None;
    }
    // Claude Code breaks a row where the next word does not fit. One column
    // of slack, in case it keeps the last one free.
    let word = run_end(next, indent) - indent;
    if end + 1 + word < cols {
        return None;
    }
    // A row filled to the edge by a word that goes on: the cut a word longer
    // than a row gets. Two words that merely fill the row are far shorter.
    let last_word = end - run_start(line, end);
    if end + 1 >= cols && last_word + word >= cols.saturating_sub(indent) {
        Some("")
    } else {
        Some(" ")
    }
}

/// Drops the indent all the lines of `text` share: Claude Code's margin, and
/// that of a block of code. The first line is left out when the selection
/// began within its row, since its indent is not in the text.
pub fn dedent(text: &str, first_line_partial: bool) -> String {
    let skip = usize::from(first_line_partial);
    let lines: Vec<&str> = text.split('\n').collect();
    let indent = |line: &str| line.chars().take_while(|c| c.is_whitespace()).count();
    let margin = lines
        .iter()
        .skip(skip)
        .filter(|line| !line.trim().is_empty())
        .map(|line| indent(line))
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| match line.char_indices().nth(margin) {
            Some((byte, _)) if index >= skip => &line[byte..],
            None if index >= skip => "",
            _ => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_blank(cell: &Cell) -> bool {
    cell.flags & flags::WIDE_SPACER == 0 && cell.c.is_whitespace()
}

/// The number of cells up to the row's last character.
fn text_end(line: &Line) -> usize {
    line.cells
        .iter()
        .rposition(|cell| !is_blank(cell))
        .map_or(0, |last| last + 1)
}

fn first_text_cell(line: &Line) -> Option<usize> {
    line.cells.iter().position(|cell| !is_blank(cell))
}

/// Where the run of characters at `column` ends: the next blank cell.
fn run_end(line: &Line, column: usize) -> usize {
    line.cells[column..]
        .iter()
        .position(is_blank)
        .map_or(line.cells.len(), |length| column + length)
}

/// Where the run of characters that ends at `end` starts.
fn run_start(line: &Line, end: usize) -> usize {
    line.cells[..end]
        .iter()
        .rposition(is_blank)
        .map_or(0, |blank| blank + 1)
}

/// Whether the run at `column` is a bullet, or a number such as `1.`, with a
/// blank after it.
fn starts_item(line: &Line, column: usize) -> bool {
    let end = run_end(line, column);
    let token: String = line.cells[column..end].iter().map(|cell| cell.c).collect();
    let mut chars = token.chars();
    let is_bullet = match (chars.next(), chars.next()) {
        (Some(c), None) => BULLETS.contains(&c),
        _ => {
            let number = token.strip_suffix(['.', ')']).unwrap_or_default();
            (1..=2).contains(&number.len()) && number.chars().all(|c| c.is_ascii_digit())
        }
    };
    is_bullet && end < line.cells.len()
}

/// Where the row's text starts: its first character, or past the bullet
/// that starts it.
fn text_start(line: &Line) -> Option<usize> {
    let first = first_text_cell(line)?;
    if !starts_item(line, first) {
        return Some(first);
    }
    let after = run_end(line, first);
    Some(
        line.cells[after..]
            .iter()
            .position(|cell| !is_blank(cell))
            .map_or(line.cells.len(), |blanks| after + blanks),
    )
}

/// Whether the row belongs to a table or a box: it starts or ends with a
/// line-drawing character.
fn is_frame(line: &Line) -> bool {
    let is_drawing = |cell: &Cell| ('\u{2500}'..='\u{259f}').contains(&cell.c);
    let mut text = line.cells.iter().filter(|cell| !is_blank(cell));
    text.next().is_some_and(is_drawing) || text.next_back().is_some_and(is_drawing)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: usize = 40;

    fn lines(rows: &[&str]) -> Vec<Line> {
        rows.iter()
            .map(|row| Line {
                cells: row
                    .chars()
                    .map(|c| Cell {
                        c,
                        ..Cell::default()
                    })
                    .collect(),
                wrapped: false,
            })
            .collect()
    }

    /// The joint after each row but the last.
    fn joints(rows: &[&str]) -> Vec<Option<&'static str>> {
        let lines = lines(rows);
        (0..rows.len() - 1)
            .map(|row| joint(&lines, row, COLS))
            .collect()
    }

    #[test]
    fn rows_broken_before_a_word_that_does_not_fit_join() {
        assert_eq!(
            joints(&[
                // 38 cells: "but" would make 42.
                "⏺ The terminal wraps long rows itself,",
                // 40 cells, the whole width: "and" no longer fits.
                "  but Claude Code breaks them on its own",
                "  and indents the next row.",
            ]),
            [Some(" "), Some(" ")]
        );
        // Prompts and list items go on under their text, or under the bullet.
        assert_eq!(
            joints(&[
                "❯\u{a0}a prompt written by the user, long",
                "  enough to be cut.",
            ]),
            [Some(" ")]
        );
        assert_eq!(
            joints(&[
                "  - First item, long enough to be cut",
                "    across two rows.",
                "  2. Second item, long enough to be cut",
                "  across two rows.",
            ]),
            [Some(" "), None, Some(" ")]
        );
        // Code goes on at the edge of its block, left of its own indent.
        assert_eq!(
            joints(&["      let sum = alpha + beta + gamma +", "  delta;"]),
            [Some(" ")]
        );
    }

    #[test]
    fn line_breaks_of_the_text_stay() {
        assert_eq!(
            joints(&[
                // The next word would have fitted.
                "⏺ A short line.",
                "  Another one.",
                // Blank rows, a new item, a row at the left edge.
                "",
                "  - An item long enough to reach the end",
                "  - of the row, then a second item.",
                "✻ Worked for 3s, which is a long time to",
                "⏺ Bash(ls)",
                "  ⎿  Cargo.toml",
                // Further right than the text above: a block of its own.
                "  The text that comes before the code is",
                "      code();",
            ]),
            [None; 9]
        );
    }

    #[test]
    fn tables_and_boxes_never_join() {
        let rule = "─".repeat(COLS);
        assert_eq!(
            joints(&[
                "  │ Name                 │ Value         │",
                "  │ x                    │ 1             │",
                &rule,
                "  text",
            ]),
            [None, None, None]
        );
    }

    #[test]
    fn a_word_longer_than_a_row_joins_without_a_space() {
        assert_eq!(
            joints(&[
                "⏺ https://example.com/a/very/long/path/t",
                "  hat/never/ends.html, said the page.",
            ]),
            [Some("")]
        );
        // Two words that end at the edge are not one.
        assert_eq!(
            joints(&["  These words fill the row up to its end", "  exactly."]),
            [Some(" ")]
        );
    }

    #[test]
    fn dedent_drops_the_shared_margin() {
        assert_eq!(
            dedent("  one\n\n    two\n  three", false),
            "one\n\n  two\nthree"
        );
        // The first line started within its row: kept as it is.
        assert_eq!(
            dedent("first\n  second\n    third", true),
            "first\nsecond\n  third"
        );
        assert_eq!(dedent("\u{a0} prompt\n  more", false), "prompt\nmore");
        assert_eq!(dedent("⏺ kept\n  as is", false), "⏺ kept\n  as is");
    }
}
