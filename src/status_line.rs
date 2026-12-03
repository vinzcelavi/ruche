//! What the status line of Claude Code says, read from the screen: the
//! account, the model, the effort and how full the context is.
//!
//! The line comes from the user's own script and looks like
//! ` celavi  Opus 5.5 xhigh ctx 53% [CAVEMAN]`, the account on a background of
//! its own. With another script, whatever is not recognized is left out.

use crate::protocol::{Cell, Color, Line, flags};

/// What Claude Code draws above and below its prompt, across the screen.
const RULE: char = '─';

/// Claude Code's effort levels.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq)]
pub struct StatusLine {
    pub account: Option<Account>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How full it is, in percent.
    pub context: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    /// Text and background, when the script gives it some.
    pub colors: Option<(Color, Color)>,
}

/// The last row that Claude Code's rule fills: what is below is the status
/// line.
pub fn last_rule(rows: &[String], cols: usize) -> Option<usize> {
    rows.iter()
        .rposition(|row| cols > 0 && row.chars().count() == cols && row.chars().all(|c| c == RULE))
}

/// Reads the status line of a screen. `None` when Claude shows something else,
/// or is not there.
pub fn read(lines: &[Line], cols: usize) -> Option<StatusLine> {
    let rows: Vec<String> = lines
        .iter()
        .map(|line| line.cells.iter().map(|cell| cell.c).collect())
        .collect();
    let rule = last_rule(&rows, cols)?;
    lines[rule + 1..].iter().find_map(|line| parse(&line.cells))
}

fn parse(cells: &[Cell]) -> Option<StatusLine> {
    let start = cells
        .iter()
        .position(|cell| cell.c != ' ' || cell.bg != Color::Background)?;
    let first = &cells[start];
    let badge_length = if first.bg == Color::Background {
        0
    } else {
        cells[start..]
            .iter()
            .take_while(|cell| cell.bg == first.bg)
            .count()
    };
    let (badge, rest) = cells[start..].split_at(badge_length);
    let badge_name = text(badge).trim().to_string();
    let rest = text(rest);
    let mut words: Vec<&str> = rest.split_whitespace().collect();

    let mut account = (!badge_name.is_empty()).then(|| Account {
        name: badge_name,
        colors: badge
            .iter()
            .find(|cell| cell.c != ' ')
            .map(|cell| (cell.fg, cell.bg)),
    });
    // An account without a badge is an address, or none at all.
    let plain = match words.as_slice() {
        ["no", "login", ..] => 2,
        [address, ..] if address.contains('@') => 1,
        _ => 0,
    };
    if account.is_none() && plain > 0 {
        account = Some(Account {
            name: words[..plain].join(" "),
            colors: None,
        });
        words.drain(..plain);
    }

    let percent = |word: &str| word.strip_suffix('%')?.parse::<u8>().ok();
    let context_at = words
        .windows(2)
        .position(|pair| pair[0] == "ctx" && percent(pair[1]).is_some());
    let context = context_at.and_then(|index| percent(words[index + 1]));
    if account.is_none() && context.is_none() {
        return None;
    }
    // The model is what comes before the context, or before a badge.
    let end = context_at
        .or_else(|| {
            words
                .iter()
                .position(|word| word.starts_with('[') || *word == "history")
        })
        .unwrap_or(words.len());
    words.truncate(end);
    let effort = words
        .pop_if(|word| EFFORTS.contains(word))
        .map(str::to_string);
    Some(StatusLine {
        account,
        model: (!words.is_empty()).then(|| words.join(" ")),
        effort,
        context,
    })
}

fn text(cells: &[Cell]) -> String {
    cells
        .iter()
        .filter(|cell| cell.flags & flags::WIDE_SPACER == 0)
        .map(|cell| cell.c)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORAL: Color = Color::Rgb(255, 94, 58);
    const INK: Color = Color::Rgb(2, 6, 23);

    /// A row: `badge` in its colors, then `rest`.
    fn row(badge: &str, rest: &str) -> Line {
        let cell = |c: char, fg: Color, bg: Color| Cell {
            c,
            fg,
            bg,
            ..Cell::default()
        };
        let blank = "  ".chars();
        Line {
            cells: blank
                .map(|c| cell(c, Color::Foreground, Color::Background))
                .chain(badge.chars().map(|c| cell(c, INK, CORAL)))
                .chain(
                    rest.chars()
                        .map(|c| cell(c, Color::Indexed(244), Color::Background)),
                )
                .collect(),
            wrapped: false,
        }
    }

    fn plain(text: &str) -> Line {
        let cells = text.chars().map(|c| Cell {
            c,
            ..Cell::default()
        });
        Line {
            cells: cells.collect(),
            wrapped: false,
        }
    }

    fn screen(below: Vec<Line>) -> Vec<Line> {
        let rule = plain(&"─".repeat(60));
        let mut lines = vec![
            plain("ctx 99% is in the text"),
            rule.clone(),
            plain("❯ "),
            rule,
        ];
        lines.extend(below);
        lines
    }

    #[test]
    fn the_whole_line_is_read() {
        let status = row(" celavi ", " Opus 5.5 xhigh ctx 53% [CAVEMAN] history");
        let mode = plain("  ⏵⏵ auto mode on (shift+tab to cycle)");
        assert_eq!(
            read(&screen(vec![status, mode]), 60),
            Some(StatusLine {
                account: Some(Account {
                    name: "celavi".to_string(),
                    colors: Some((INK, CORAL)),
                }),
                model: Some("Opus 5.5".to_string()),
                effort: Some("xhigh".to_string()),
                context: Some(53),
            })
        );
    }

    #[test]
    fn what_is_missing_is_left_out() {
        let read = |line: Line| read(&screen(vec![line]), 60);
        // Before the first answer, there is no context yet.
        let new = read(row(" pictarine ", " Haiku 5.5 [CAVEMAN] history")).unwrap();
        assert_eq!(new.account.unwrap().name, "pictarine");
        assert_eq!(new.model.as_deref(), Some("Haiku 5.5"));
        assert_eq!((new.effort, new.context), (None, None));

        let address = read(plain("  me@example.com Opus 5.5 low ctx 7%")).unwrap();
        let account = address.account.unwrap();
        assert_eq!(
            (account.name.as_str(), account.colors),
            ("me@example.com", None)
        );
        assert_eq!(address.model.as_deref(), Some("Opus 5.5"));
        assert_eq!(address.context, Some(7));
        let nobody = read(plain("  no login Opus 5.5 ctx 7%")).unwrap();
        assert_eq!(nobody.account.unwrap().name, "no login");
        let bare = read(plain("  Opus 5.5 max ctx 7%")).unwrap();
        assert_eq!((bare.account, bare.effort.as_deref()), (None, Some("max")));
    }

    #[test]
    fn other_screens_have_no_status_line() {
        assert_eq!(read(&screen(vec![plain("  ? for shortcuts")]), 60), None);
        assert_eq!(read(&screen(Vec::new()), 60), None);
        // No prompt box: a shell, or a dialog of Claude's.
        assert_eq!(read(&[plain("Opus 5.5 ctx 12%")], 60), None);
        assert_eq!(read(&[], 0), None);
    }
}
