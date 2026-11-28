//! Box-drawing and block characters drawn as rectangles filling their cell,
//! instead of font glyphs. Glyphs stop at the font's own height, so with a
//! comfortable line height they leave gaps between rows: borders turn into
//! dashes and block art (like Claude Code's logo) falls apart.

/// A rectangle inside a cell, in pixels from the cell's top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Opacity, for the shade characters.
    pub alpha: f32,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Shape {
    Shape {
        x,
        y,
        width,
        height,
        alpha: 1.0,
    }
}

/// The rectangles that draw `character` in a cell of the given size, or
/// `None` when the character is left to the font (anything outside the
/// covered ranges, and dashed, double or diagonal lines).
pub fn shapes(character: char, cell_width: f32, cell_height: f32) -> Option<Vec<Shape>> {
    let (w, h) = (cell_width, cell_height);
    match character {
        '\u{2500}'..='\u{257f}' => lines(character, w, h),
        '\u{2580}'..='\u{259f}' => Some(blocks(character, w, h)),
        _ => None,
    }
}

/// Block elements, U+2580 to U+259F.
fn blocks(character: char, w: f32, h: f32) -> Vec<Shape> {
    let code = character as u32;
    let eighths = |count: u32| count as f32 / 8.0;
    let quadrant = |left: bool, top: bool| {
        rect(
            if left { 0.0 } else { w / 2.0 },
            if top { 0.0 } else { h / 2.0 },
            w / 2.0,
            h / 2.0,
        )
    };
    let (upper_left, upper_right) = (quadrant(true, true), quadrant(false, true));
    let (lower_left, lower_right) = (quadrant(true, false), quadrant(false, false));
    match code {
        // Upper half.
        0x2580 => vec![rect(0.0, 0.0, w, h / 2.0)],
        // Lower one eighth to full block.
        0x2581..=0x2588 => {
            let height = h * eighths(code - 0x2580);
            vec![rect(0.0, h - height, w, height)]
        }
        // Left seven eighths down to one eighth.
        0x2589..=0x258f => vec![rect(0.0, 0.0, w * eighths(0x2590 - code), h)],
        // Right half.
        0x2590 => vec![rect(w / 2.0, 0.0, w / 2.0, h)],
        // Light, medium and dark shade.
        0x2591..=0x2593 => {
            vec![Shape {
                alpha: 0.25 * (code - 0x2590) as f32,
                ..rect(0.0, 0.0, w, h)
            }]
        }
        // Upper one eighth, right one eighth.
        0x2594 => vec![rect(0.0, 0.0, w, h / 8.0)],
        0x2595 => vec![rect(w * 7.0 / 8.0, 0.0, w / 8.0, h)],
        // Quadrants.
        0x2596 => vec![lower_left],
        0x2597 => vec![lower_right],
        0x2598 => vec![upper_left],
        0x2599 => vec![upper_left, lower_left, lower_right],
        0x259a => vec![upper_left, lower_right],
        0x259b => vec![upper_left, upper_right, lower_left],
        0x259c => vec![upper_left, upper_right, lower_right],
        0x259d => vec![upper_right],
        0x259e => vec![upper_right, lower_left],
        _ => vec![upper_right, lower_left, lower_right],
    }
}

/// Line weights towards each side of the cell: 0 none, 1 light, 2 heavy.
struct Arms {
    up: u8,
    right: u8,
    down: u8,
    left: u8,
}

/// Solid light and heavy lines, corners (rounded ones drawn square), tees,
/// crosses and half lines.
fn arms(character: char) -> Option<Arms> {
    let (up, right, down, left) = match character {
        '─' => (0, 1, 0, 1),
        '━' => (0, 2, 0, 2),
        '│' => (1, 0, 1, 0),
        '┃' => (2, 0, 2, 0),
        '┌' | '╭' => (0, 1, 1, 0),
        '┐' | '╮' => (0, 0, 1, 1),
        '└' | '╰' => (1, 1, 0, 0),
        '┘' | '╯' => (1, 0, 0, 1),
        '┏' => (0, 2, 2, 0),
        '┓' => (0, 0, 2, 2),
        '┗' => (2, 2, 0, 0),
        '┛' => (2, 0, 0, 2),
        '├' => (1, 1, 1, 0),
        '┤' => (1, 0, 1, 1),
        '┬' => (0, 1, 1, 1),
        '┴' => (1, 1, 0, 1),
        '┼' => (1, 1, 1, 1),
        '┣' => (2, 2, 2, 0),
        '┫' => (2, 0, 2, 2),
        '┳' => (0, 2, 2, 2),
        '┻' => (2, 2, 0, 2),
        '╋' => (2, 2, 2, 2),
        '╴' => (0, 0, 0, 1),
        '╵' => (1, 0, 0, 0),
        '╶' => (0, 1, 0, 0),
        '╷' => (0, 0, 1, 0),
        '╸' => (0, 0, 0, 2),
        '╹' => (2, 0, 0, 0),
        '╺' => (0, 2, 0, 0),
        '╻' => (0, 0, 2, 0),
        _ => return None,
    };
    Some(Arms {
        up,
        right,
        down,
        left,
    })
}

fn lines(character: char, w: f32, h: f32) -> Option<Vec<Shape>> {
    let arms = arms(character)?;
    let light = (w / 8.0).round().max(1.0);
    let thickness = |weight: u8| light * f32::from(weight);
    // Lines run through the middle of the cell, on whole pixels.
    let start = |length: f32, thick: f32| ((length - thick) / 2.0).floor();
    let mut shapes = Vec::new();
    if arms.up > 0 {
        let thick = thickness(arms.up);
        shapes.push(rect(start(w, thick), 0.0, thick, start(h, light) + light));
    }
    if arms.down > 0 {
        let thick = thickness(arms.down);
        let top = start(h, light);
        shapes.push(rect(start(w, thick), top, thick, h - top));
    }
    if arms.left > 0 {
        let thick = thickness(arms.left);
        shapes.push(rect(0.0, start(h, thick), start(w, light) + light, thick));
    }
    if arms.right > 0 {
        let thick = thickness(arms.right);
        let left = start(w, light);
        shapes.push(rect(left, start(h, thick), w - left, thick));
    }
    Some(shapes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 8.0;
    const H: f32 = 20.0;

    fn one(character: char) -> Shape {
        let shapes = shapes(character, W, H).unwrap();
        assert_eq!(shapes.len(), 1, "{character}");
        shapes[0]
    }

    #[test]
    fn blocks_fill_their_share_of_the_cell() {
        assert_eq!(one('█'), rect(0.0, 0.0, W, H));
        assert_eq!(one('▀'), rect(0.0, 0.0, W, H / 2.0));
        assert_eq!(one('▄'), rect(0.0, H / 2.0, W, H / 2.0));
        assert_eq!(one('▁'), rect(0.0, H * 7.0 / 8.0, W, H / 8.0));
        assert_eq!(one('▌'), rect(0.0, 0.0, W / 2.0, H));
        assert_eq!(one('▐'), rect(W / 2.0, 0.0, W / 2.0, H));
        assert_eq!(one('▏'), rect(0.0, 0.0, W / 8.0, H));
        assert_eq!(one('▘'), rect(0.0, 0.0, W / 2.0, H / 2.0));
        assert_eq!(one('▗'), rect(W / 2.0, H / 2.0, W / 2.0, H / 2.0));
        assert_eq!(shapes('▛', W, H).unwrap().len(), 3);
        assert_eq!(shapes('▚', W, H).unwrap().len(), 2);
        assert_eq!(one('░').alpha, 0.25);
        assert_eq!(one('▓').alpha, 0.75);
    }

    #[test]
    fn lines_reach_the_edges_of_the_cell() {
        // A vertical line spans the whole height: rows join without a gap.
        let vertical = shapes('│', W, H).unwrap();
        let top = vertical
            .iter()
            .map(|shape| shape.y)
            .fold(f32::MAX, f32::min);
        let bottom = vertical
            .iter()
            .map(|shape| shape.y + shape.height)
            .fold(0.0, f32::max);
        assert_eq!((top, bottom), (0.0, H));
        let horizontal = shapes('─', W, H).unwrap();
        let left = horizontal
            .iter()
            .map(|shape| shape.x)
            .fold(f32::MAX, f32::min);
        let right = horizontal
            .iter()
            .map(|shape| shape.x + shape.width)
            .fold(0.0, f32::max);
        assert_eq!((left, right), (0.0, W));
        // Both are one pixel thick at this size, and cross at the same pixel
        // as a corner's arms.
        assert!(vertical.iter().all(|shape| shape.width == 1.0));
        assert!(horizontal.iter().all(|shape| shape.height == 1.0));
        let corner = shapes('╭', W, H).unwrap();
        assert_eq!(corner.len(), 2);
        assert_eq!(corner[0].x, vertical[0].x);
        assert_eq!(corner[1].y, horizontal[0].y);
        // Heavy lines are twice as thick.
        assert!(
            shapes('━', W, H)
                .unwrap()
                .iter()
                .all(|shape| shape.height == 2.0)
        );
        assert_eq!(shapes('┼', W, H).unwrap().len(), 4);
    }

    #[test]
    fn the_rest_is_left_to_the_font() {
        for character in ['a', ' ', '═', '║', '┄', '╱', '●', '漢'] {
            assert_eq!(shapes(character, W, H), None, "{character}");
        }
    }
}
