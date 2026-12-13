//! Finds a text on a screen, for the programs that scroll by themselves: the
//! terminal has no history of theirs for the daemon to search.

use crate::protocol::{HistoryPoint, Line, Match, flags};

/// A character as it is compared: whatever its case, and all blanks alike, as
/// Claude Code uses no-break spaces here and there.
fn plain(c: char) -> char {
    match c {
        c if c.is_whitespace() => ' ',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Where `query` is in `lines`, from the top, as plain text. Rows are counted
/// from the first line; one that the terminal wrapped goes on in the next.
pub fn find(lines: &[Line], query: &str) -> Vec<Match> {
    let query: Vec<char> = query.chars().map(plain).collect();
    let mut matches = Vec::new();
    if query.is_empty() {
        return matches;
    }
    // The characters up to the end of the line, each with its first and last
    // cells.
    let mut text: Vec<(char, Match)> = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        for (column, cell) in line.cells.iter().enumerate() {
            if cell.flags & flags::WIDE_SPACER != 0 {
                continue;
            }
            let point = |column: usize| HistoryPoint {
                row: row as u32,
                column: column as u16,
            };
            let wide = usize::from(cell.flags & flags::WIDE != 0);
            let cells = Match {
                start: point(column),
                end: point(column + wide),
            };
            text.push((plain(cell.c), cells));
        }
        if line.wrapped {
            continue;
        }
        let mut at = 0;
        while let Some(found) = text.get(at..at + query.len()) {
            if found.iter().map(|(c, _)| c).eq(&query) {
                matches.push(Match {
                    start: found[0].1.start,
                    end: found[query.len() - 1].1.end,
                });
                at += query.len();
            } else {
                at += 1;
            }
        }
        text.clear();
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Cell;

    fn line(text: &str, wrapped: bool) -> Line {
        let mut cells = Vec::new();
        for c in text.chars() {
            let wide = c == '漢';
            let flags = if wide { flags::WIDE } else { 0 };
            cells.push(Cell {
                c,
                flags,
                ..Cell::default()
            });
            if wide {
                cells.push(Cell {
                    flags: flags::WIDE_SPACER,
                    ..Cell::default()
                });
            }
        }
        Line { cells, wrapped }
    }

    #[test]
    fn plain_text_is_found_whatever_its_case() {
        let lines = [
            line("❯\u{a0}Fix the (a+b) test", false),
            line("a word cut in tw", true),
            line("o, then 漢Wide漢 ones", false),
            line("aaaa", false),
        ];
        let found = |query: &str| -> Vec<[(u32, u16); 2]> {
            find(&lines, query)
                .iter()
                .map(|found| [found.start, found.end].map(|point| (point.row, point.column)))
                .collect()
        };
        assert_eq!(found("❯ FIX"), [[(0, 0), (0, 4)]]);
        assert_eq!(found("(A+B)"), [[(0, 10), (0, 14)]]);
        assert!(found("a.b").is_empty());
        assert_eq!(found("in two"), [[(1, 11), (2, 0)]]);
        assert_eq!(found("漢wide漢"), [[(2, 8), (2, 15)]]);
        // Not across the end of a line, and one after the other.
        assert!(found("testa").is_empty());
        assert_eq!(found("aa"), [[(3, 0), (3, 1)], [(3, 2), (3, 3)]]);
        assert!(found("").is_empty());
    }
}
