//! Claude Code's prompt box, read from the screen: the rows between its last
//! two rules, the first of them starting with the prompt sign.

use crate::protocol::{Cell, Line, flags};
use crate::selection::CellPoint;
use crate::status_line::last_rule;

/// Where the text starts on each row of the box: after the sign and a space
/// on the first, after as many spaces on the others.
const TEXT_COLUMN: usize = 2;

/// What Claude Code says below its prompt while it works.
const BUSY_HINT: &str = "esc to interrupt";

/// The first and last cells of the text typed in the prompt box. `None` when
/// the box is not on screen or nothing is typed in it: the suggestion Claude
/// Code shows in an empty box is drawn dim, and is not typed.
pub fn typed_range(lines: &[Line], rows: &[String], cols: usize) -> Option<(CellPoint, CellPoint)> {
    let bottom = last_rule(rows, cols)?;
    let top = last_rule(&rows[..bottom], cols)?;
    let first = top + 1;
    let sign = lines.get(first)?.cells.get(..TEXT_COLUMN)?;
    // Claude Code puts a no-break space after its sign.
    if sign[0].c.is_whitespace() || !sign[1].c.is_whitespace() {
        return None;
    }
    let typed = |cell: &Cell| !cell.c.is_whitespace() && cell.flags & flags::DIM == 0;
    let (row, column, cell) = (first..bottom)
        .flat_map(|row| {
            lines[row]
                .cells
                .iter()
                .enumerate()
                .skip(TEXT_COLUMN)
                .map(move |(column, cell)| (row, column, cell))
        })
        .rev()
        .find(|(_, _, cell)| typed(cell))?;
    // A wide character ends on its spacer.
    let wide = usize::from(cell.flags & flags::WIDE != 0);
    Some((
        CellPoint {
            row: first,
            column: TEXT_COLUMN,
        },
        CellPoint {
            row,
            column: column + wide,
        },
    ))
}

/// The text between `start` and `end`, as `typed_range` gives them: one line
/// per row, without the indent of the box.
pub fn text(lines: &[Line], (start, end): (CellPoint, CellPoint)) -> String {
    let rows = (start.row..=end.row).filter_map(|row| {
        let cells = &lines.get(row)?.cells;
        let stop = if row == end.row {
            (end.column + 1).min(cells.len())
        } else {
            cells.len()
        };
        let row_text: String = cells
            .get(TEXT_COLUMN.min(stop)..stop)?
            .iter()
            .filter(|cell| cell.flags & flags::WIDE_SPACER == 0)
            .map(|cell| cell.c)
            .collect();
        Some(row_text.trim_end().to_string())
    });
    rows.collect::<Vec<_>>().join("\n")
}

/// Whether Claude Code is working: ctrl-c would then interrupt it rather than
/// empty the prompt.
pub fn is_busy(rows: &[String], cols: usize) -> bool {
    last_rule(rows, cols)
        .is_some_and(|rule| rows[rule + 1..].iter().any(|row| row.contains(BUSY_HINT)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: usize = 24;

    /// A row of `text`, drawn dim from column `dim_from` on.
    fn line(text: &str, dim_from: usize) -> Line {
        let mut cells: Vec<Cell> = text
            .chars()
            .enumerate()
            .map(|(column, c)| Cell {
                c,
                flags: if column >= dim_from { flags::DIM } else { 0 },
                ..Cell::default()
            })
            .collect();
        cells.resize(COLS, Cell::default());
        Line {
            cells,
            wrapped: false,
        }
    }

    /// Claude Code's bottom rows: the box with `prompt` in it, then its
    /// footer.
    fn screen(prompt: &[(&str, usize)], footer: &str) -> (Vec<Line>, Vec<String>) {
        let rule = "─".repeat(COLS);
        let mut lines = vec![line("● Done.", COLS), line(&rule, COLS)];
        lines.extend(prompt.iter().map(|(text, dim_from)| line(text, *dim_from)));
        lines.push(line(&rule, COLS));
        lines.push(line(footer, COLS));
        let rows = lines
            .iter()
            .map(|line| line.cells.iter().map(|cell| cell.c).collect())
            .collect();
        (lines, rows)
    }

    fn typed(prompt: &[(&str, usize)]) -> Option<String> {
        let (lines, rows) = screen(prompt, "  ? for shortcuts");
        typed_range(&lines, &rows, COLS).map(|range| text(&lines, range))
    }

    #[test]
    fn the_typed_text_is_what_is_not_dim() {
        // A no-break space after the sign, as Claude Code draws it.
        assert_eq!(
            typed(&[("❯\u{a0}hello world", COLS)]).as_deref(),
            Some("hello world")
        );
        assert_eq!(
            typed(&[("❯ first line", COLS), ("  and second", COLS)]).as_deref(),
            Some("first line\nand second")
        );
        // A suggestion in an empty box, or a box with nothing at all.
        assert_eq!(typed(&[("❯ Try \"fix lint\"", 2)]), None);
        assert_eq!(typed(&[("❯", COLS)]), None);
        // Whatever the sign: `!` is the shell mode.
        assert_eq!(typed(&[("! ls", COLS)]).as_deref(), Some("ls"));
    }

    #[test]
    fn no_box_no_text() {
        let (lines, rows) = screen(&[("❯ hello", COLS)], "");
        // A single rule is not a box.
        assert_eq!(typed_range(&lines[2..], &rows[2..], COLS), None);
        // A row that does not start with a sign is not the prompt.
        assert_eq!(typed(&[("  1. Yes", COLS)]), None);
    }

    #[test]
    fn claude_is_busy_while_it_says_esc_interrupts() {
        let (_, rows) = screen(&[("❯", COLS)], "  esc to interrupt");
        assert!(is_busy(&rows, COLS));
        let (_, rows) = screen(&[("❯", COLS)], "  ? for shortcuts");
        assert!(!is_busy(&rows, COLS));
        // The words in the conversation, above the box, do not count.
        let (_, mut rows) = screen(&[("❯", COLS)], "");
        rows[0] = "esc to interrupt".to_string();
        assert!(!is_busy(&rows, COLS));
    }
}
