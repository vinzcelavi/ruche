//! `Term` → the frames sent to clients.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as GridLine};
use alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color as TermColor, CursorShape as TermCursorShape, NamedColor,
};

use crate::protocol::{Cell, Color, Cursor, CursorShape, Frame, Line, Mode, flags};

/// Builds a frame holding the given viewport rows (all of them when `rows` is
/// `None`), plus cursor, modes and scroll position.
pub fn frame<T>(term: &Term<T>, rows: Option<&[usize]>) -> Frame {
    let grid = term.grid();
    let display_offset = grid.display_offset();
    let screen_lines = term.screen_lines();
    let line_at = |row: usize| (row as u16, line(term, row as i32 - display_offset as i32));
    let lines = match rows {
        Some(rows) => rows
            .iter()
            .filter(|row| **row < screen_lines)
            .map(|row| line_at(*row))
            .collect(),
        None => (0..screen_lines).map(line_at).collect(),
    };

    Frame {
        cols: term.columns() as u16,
        rows: screen_lines as u16,
        lines,
        cursor: cursor(term),
        mode: mode(*term.mode()),
        display_offset: display_offset as u32,
        history_size: grid.history_size() as u32,
    }
}

/// A row of the grid: 0 is the top of the screen when it is not scrolled, the
/// history is above.
pub fn line<T>(term: &Term<T>, row: i32) -> Line {
    let grid_line = &term.grid()[GridLine(row)];
    let mut cells: Vec<Cell> = (0..term.columns())
        .map(|column| convert_cell(&grid_line[Column(column)]))
        .collect();
    let blank = Cell::default();
    while cells.last() == Some(&blank) {
        cells.pop();
    }
    // The terminal marks a soft-wrapped row on its last cell.
    let wrapped = term.columns() > 0
        && grid_line[Column(term.columns() - 1)]
            .flags
            .contains(Flags::WRAPLINE);
    Line { cells, wrapped }
}

fn cursor<T>(term: &Term<T>) -> Option<Cursor> {
    if !term.mode().contains(TermMode::SHOW_CURSOR) {
        return None;
    }
    let shape = match term.cursor_style().shape {
        TermCursorShape::Block => CursorShape::Block,
        TermCursorShape::Underline => CursorShape::Underline,
        TermCursorShape::Beam => CursorShape::Beam,
        TermCursorShape::HollowBlock => CursorShape::HollowBlock,
        TermCursorShape::Hidden => return None,
    };
    let grid = term.grid();
    let mut point = grid.cursor.point;
    if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
        point.column -= 1;
    }
    let row = point.line.0 + grid.display_offset() as i32;
    if row < 0 || row >= term.screen_lines() as i32 {
        return None;
    }
    Some(Cursor {
        row: row as u16,
        column: point.column.0 as u16,
        shape,
    })
}

fn mode(mode: TermMode) -> Mode {
    Mode {
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        app_keypad: mode.contains(TermMode::APP_KEYPAD),
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        focus_in_out: mode.contains(TermMode::FOCUS_IN_OUT),
        alt_screen: mode.contains(TermMode::ALT_SCREEN),
        alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
        mouse_report_click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
        mouse_drag: mode.contains(TermMode::MOUSE_DRAG),
        mouse_motion: mode.contains(TermMode::MOUSE_MOTION),
        sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
        utf8_mouse: mode.contains(TermMode::UTF8_MOUSE),
    }
}

fn convert_cell(cell: &TermCell) -> Cell {
    const FLAG_MAP: [(Flags, u16); 9] = [
        (Flags::BOLD, flags::BOLD),
        (Flags::ITALIC, flags::ITALIC),
        (Flags::ALL_UNDERLINES, flags::UNDERLINE),
        (Flags::INVERSE, flags::INVERSE),
        (Flags::DIM, flags::DIM),
        (Flags::HIDDEN, flags::HIDDEN),
        (Flags::STRIKEOUT, flags::STRIKEOUT),
        (Flags::WIDE_CHAR, flags::WIDE),
        (Flags::WIDE_CHAR_SPACER, flags::WIDE_SPACER),
    ];
    let mut wire_flags = 0;
    for (term_flag, wire_flag) in FLAG_MAP {
        if cell.flags.intersects(term_flag) {
            wire_flags |= wire_flag;
        }
    }
    Cell {
        c: cell.c,
        zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
        fg: convert_color(cell.fg),
        bg: convert_color(cell.bg),
        flags: wire_flags,
    }
}

fn convert_color(color: TermColor) -> Color {
    match color {
        TermColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        TermColor::Indexed(index) => Color::Indexed(index),
        TermColor::Named(NamedColor::Background) => Color::Background,
        TermColor::Named(named) => match named as usize {
            index @ 0..16 => Color::Indexed(index as u8),
            // The dim variants of the eight base colors; dimming itself is
            // carried by the cell's DIM flag.
            index
                if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                    .contains(&index) =>
            {
                Color::Indexed((index - NamedColor::DimBlack as usize) as u8)
            }
            _ => Color::Foreground,
        },
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;

    struct Size;

    impl Dimensions for Size {
        fn total_lines(&self) -> usize {
            4
        }

        fn screen_lines(&self) -> usize {
            4
        }

        fn columns(&self) -> usize {
            10
        }
    }

    fn term(bytes: &[u8]) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &Size, VoidListener);
        let mut processor: Processor = Processor::new();
        processor.advance(&mut term, bytes);
        term
    }

    #[test]
    fn cells_colors_and_attributes() {
        let term = term(
            b"a\x1b[1;31mb\x1b[0;4;38;5;200mc\x1b[0;7;48;2;1;2;3md\x1b[0m\xe6\xbc\xa2e\xcc\x81\r\n  x  ",
        );
        let frame = frame(&term, None);
        assert_eq!((frame.cols, frame.rows), (10, 4));
        assert_eq!(frame.lines.len(), 4);
        let cells = &frame.lines[0].1.cells;
        assert_eq!(
            cells[0],
            Cell {
                c: 'a',
                ..Cell::default()
            }
        );
        assert_eq!(
            cells[1],
            Cell {
                c: 'b',
                fg: Color::Indexed(1),
                flags: flags::BOLD,
                ..Cell::default()
            }
        );
        assert_eq!(
            cells[2],
            Cell {
                c: 'c',
                fg: Color::Indexed(200),
                flags: flags::UNDERLINE,
                ..Cell::default()
            }
        );
        assert_eq!(
            cells[3],
            Cell {
                c: 'd',
                bg: Color::Rgb(1, 2, 3),
                flags: flags::INVERSE,
                ..Cell::default()
            }
        );
        assert_eq!((cells[4].c, cells[4].flags), ('漢', flags::WIDE));
        assert_eq!(cells[5].flags, flags::WIDE_SPACER);
        assert_eq!(
            (cells[6].c, cells[6].zerowidth.as_slice()),
            ('e', &['\u{301}'][..])
        );
        assert_eq!(cells.len(), 7);
        // Trailing blanks are trimmed, leading ones kept.
        assert_eq!(frame.lines[1].1.cells.len(), 3);
        assert!(frame.lines[2].1.cells.is_empty());
        assert_eq!(
            frame.cursor,
            Some(Cursor {
                row: 1,
                column: 5,
                shape: CursorShape::Block
            })
        );
    }

    #[test]
    fn soft_wrapped_rows_are_marked() {
        let term = term(b"0123456789abc\r\nshort");
        let frame = frame(&term, None);
        assert!(frame.lines[0].1.wrapped);
        assert!(!frame.lines[1].1.wrapped);
        assert!(!frame.lines[2].1.wrapped);
    }

    #[test]
    fn modes_cursor_visibility_and_partial_rows() {
        let term = term(b"one\r\ntwo\x1b[?25l\x1b[?1h\x1b[?2004h\x1b[?1000h\x1b[?1006h");
        let frame = frame(&term, Some(&[1, 9]));
        assert_eq!(frame.lines.len(), 1);
        assert_eq!(frame.lines[0].0, 1);
        assert_eq!(frame.cursor, None);
        assert!(frame.mode.app_cursor && frame.mode.bracketed_paste);
        assert!(frame.mode.mouse_report_click && frame.mode.sgr_mouse);
        assert!(!frame.mode.alt_screen && !frame.mode.mouse_motion);
    }

    #[test]
    fn scrolled_back_viewport() {
        use alacritty_terminal::grid::Scroll;
        let mut term = term(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        term.scroll_display(Scroll::Delta(2));
        let frame = frame(&term, None);
        assert_eq!((frame.display_offset, frame.history_size), (2, 2));
        let first: Vec<char> = frame
            .lines
            .iter()
            .map(|(_, line)| line.cells[0].c)
            .collect();
        assert_eq!(first, ['1', '2', '3', '4']);
        // The cursor sits on the last line, now two rows below the viewport.
        assert_eq!(frame.cursor, None);
    }
}
