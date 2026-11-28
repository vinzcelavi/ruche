//! A row of cells → what to paint: background rectangles and runs of text.
//! Pure logic, shared by the terminal view and its tests.

use gpui::Rgba;

use crate::protocol::{Cell, Color, Line, flags};
use crate::theme::TerminalColors;

/// A stretch of cells sharing a background other than the terminal's own.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundSpan {
    /// First column, and one past the last.
    pub start: usize,
    pub end: usize,
    pub color: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// Text painted in one go, starting at `column`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpan {
    pub column: usize,
    pub text: String,
    pub style: TextStyle,
}

/// Foreground and background of a cell once inverse, dim and hidden are
/// applied. The background is `None` when it is the terminal's own.
pub fn cell_colors(cell: &Cell, colors: &TerminalColors) -> (Rgba, Option<Rgba>) {
    let mut foreground = if cell.flags & flags::DIM != 0 {
        colors.resolve_dim(cell.fg)
    } else {
        colors.resolve(cell.fg)
    };
    let mut background = (cell.bg != Color::Background).then(|| colors.resolve(cell.bg));
    if cell.flags & flags::INVERSE != 0 {
        let swapped = background.unwrap_or(colors.background);
        background = Some(foreground);
        foreground = swapped;
    }
    if cell.flags & flags::HIDDEN != 0 {
        foreground = background.unwrap_or(colors.background);
    }
    (foreground, background)
}

/// Splits a row into background spans and text spans.
///
/// Plain ASCII cells of the same style are batched. Anything else (wide
/// characters, symbols, combining marks) gets a span of its own: such glyphs
/// may come from a fallback font whose advance is not the cell width, and
/// would push the rest of a batch off the grid.
pub fn layout_line(line: &Line, colors: &TerminalColors) -> (Vec<BackgroundSpan>, Vec<TextSpan>) {
    let mut backgrounds: Vec<BackgroundSpan> = Vec::new();
    let mut texts: Vec<TextSpan> = Vec::new();
    // Whether the last text span may still take more cells.
    let mut batch_open = false;

    for (column, cell) in line.cells.iter().enumerate() {
        let (foreground, background) = cell_colors(cell, colors);
        if let Some(color) = background {
            match backgrounds.last_mut() {
                Some(last) if last.end == column && last.color == color => last.end += 1,
                _ => backgrounds.push(BackgroundSpan {
                    start: column,
                    end: column + 1,
                    color,
                }),
            }
        }

        let style = TextStyle {
            color: foreground,
            bold: cell.flags & flags::BOLD != 0,
            italic: cell.flags & flags::ITALIC != 0,
            underline: cell.flags & flags::UNDERLINE != 0,
            strikeout: cell.flags & flags::STRIKEOUT != 0,
        };
        let draws_nothing = cell.flags & flags::WIDE_SPACER != 0
            || (cell.c == ' ' && cell.zerowidth.is_empty() && !style.underline && !style.strikeout);
        if draws_nothing {
            batch_open = false;
            continue;
        }

        let batchable =
            cell.c.is_ascii() && cell.zerowidth.is_empty() && cell.flags & flags::WIDE == 0;
        match texts.last_mut() {
            Some(last)
                if batchable
                    && batch_open
                    && last.style == style
                    && last.column + last.text.len() == column =>
            {
                last.text.push(cell.c);
            }
            _ => {
                let mut text = String::from(cell.c);
                text.extend(&cell.zerowidth);
                texts.push(TextSpan {
                    column,
                    text,
                    style,
                });
                batch_open = batchable;
            }
        }
    }
    (backgrounds, texts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn colors() -> TerminalColors {
        Theme::builtin(Theme::DEFAULT).unwrap().terminal
    }

    fn cell(c: char) -> Cell {
        Cell {
            c,
            ..Cell::default()
        }
    }

    #[test]
    fn ascii_of_one_style_is_batched_and_blanks_split_it() {
        let colors = colors();
        let red = Cell {
            c: 'r',
            fg: Color::Indexed(1),
            ..Cell::default()
        };
        let line = Line {
            wrapped: false,
            cells: vec![
                cell('a'),
                cell('b'),
                cell(' '),
                cell('c'),
                red.clone(),
                red,
                cell('d'),
            ],
        };
        let (backgrounds, texts) = layout_line(&line, &colors);
        assert!(backgrounds.is_empty());
        let summary: Vec<(usize, &str)> = texts
            .iter()
            .map(|span| (span.column, span.text.as_str()))
            .collect();
        assert_eq!(summary, [(0, "ab"), (3, "c"), (4, "rr"), (6, "d")]);
        assert_eq!(texts[0].style.color, colors.foreground);
        assert_eq!(texts[2].style.color, colors.ansi[1]);
    }

    #[test]
    fn wide_and_non_ascii_cells_stand_alone() {
        let colors = colors();
        let wide = Cell {
            c: '漢',
            flags: flags::WIDE,
            ..Cell::default()
        };
        let spacer = Cell {
            flags: flags::WIDE_SPACER,
            ..Cell::default()
        };
        let accented = Cell {
            c: 'e',
            zerowidth: vec!['\u{301}'],
            ..Cell::default()
        };
        let line = Line {
            wrapped: false,
            cells: vec![
                cell('a'),
                wide,
                spacer,
                cell('b'),
                cell('─'),
                cell('─'),
                accented,
                cell('c'),
            ],
        };
        let (_, texts) = layout_line(&line, &colors);
        let summary: Vec<(usize, &str)> = texts
            .iter()
            .map(|span| (span.column, span.text.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (0, "a"),
                (1, "漢"),
                (3, "b"),
                (4, "─"),
                (5, "─"),
                (6, "e\u{301}"),
                (7, "c")
            ]
        );
    }

    #[test]
    fn backgrounds_merge_and_inverse_swaps() {
        let colors = colors();
        let on_blue = Cell {
            c: 'x',
            bg: Color::Indexed(4),
            ..Cell::default()
        };
        let blank_on_blue = Cell {
            bg: Color::Indexed(4),
            ..Cell::default()
        };
        let inverse = Cell {
            c: 'i',
            flags: flags::INVERSE,
            ..Cell::default()
        };
        let line = Line {
            wrapped: false,
            cells: vec![cell('a'), on_blue.clone(), blank_on_blue, on_blue, inverse],
        };
        let (backgrounds, texts) = layout_line(&line, &colors);
        assert_eq!(
            backgrounds,
            [
                BackgroundSpan {
                    start: 1,
                    end: 4,
                    color: colors.ansi[4]
                },
                BackgroundSpan {
                    start: 4,
                    end: 5,
                    color: colors.foreground
                },
            ]
        );
        assert_eq!(texts.last().unwrap().style.color, colors.background);
    }

    #[test]
    fn dim_hidden_and_decorated_blanks() {
        let colors = colors();
        let dim = Cell {
            c: 'd',
            fg: Color::Indexed(2),
            flags: flags::DIM,
            ..Cell::default()
        };
        let hidden = Cell {
            c: 'h',
            flags: flags::HIDDEN,
            ..Cell::default()
        };
        let underlined_blank = Cell {
            flags: flags::UNDERLINE,
            ..Cell::default()
        };
        let bold_italic = Cell {
            c: 'b',
            flags: flags::BOLD | flags::ITALIC,
            ..Cell::default()
        };
        assert_eq!(cell_colors(&dim, &colors).0, colors.dim_ansi[2]);
        assert_eq!(cell_colors(&hidden, &colors).0, colors.background);

        let line = Line {
            wrapped: false,
            cells: vec![underlined_blank, bold_italic],
        };
        let (_, texts) = layout_line(&line, &colors);
        assert_eq!(texts.len(), 2);
        assert!(texts[0].style.underline && texts[0].text == " ");
        assert!(texts[1].style.bold && texts[1].style.italic);
    }
}
