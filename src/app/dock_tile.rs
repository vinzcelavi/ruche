//! Ruche's tile in the Dock: its icon, with a dot for each Claude that waits
//! for the user, in yellow, then for each at work, in orange, as the sidebar
//! colors them. Each dot is a square of pixels, like LEDs: those of a Claude
//! at work light up and go dark, each on a beat of its own. The dots sit on a dark pill in the top right corner, where
//! the system puts a badge: on the icon's own yellow and orange, they would
//! not show. Ruche draws it all itself: macOS shows an app's badge only once
//! its notifications are allowed badges.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::waiting::DockBadge;

/// The pill, in fractions of the tile's side: how tall, and the side of its
/// dots and the room between them.
const HEIGHT: f64 = 0.24;
const DOT: f64 = 0.11;
const GAP: f64 = 0.045;

/// At most that many dots: those that wait come first.
const MAX_DOTS: usize = 5;

/// The pill's dark, the sidebar's, and the dots' colors: the theme's
/// warning yellow for a Claude that waits, Claude's orange for one at work.
const PILL: u32 = 0x1e1e2e;
const WAITING: u32 = 0xf9e2af;
const WORKING: u32 = 0xd97757;

/// `NSImageScaleProportionallyUpOrDown`.
const SCALE_TO_FIT: usize = 3;

/// The pixels of a dot: so many a side, with that much room between them,
/// against their own side.
const PIXELS: usize = 3;
const PIXEL_GAP: f64 = 0.35;

/// A pixel of a Claude at work, from dark to lit, and how lit it is at
/// least, for the dot to keep its color.
const WORKING_DARK: u32 = 0xa8492a;
const WORKING_LIT: u32 = 0xffd0a0;
const LIGHT_FLOOR: f32 = 0.3;

/// Where the pixels of a dot go in its `frame`, row by row.
fn pixels(frame: NSRect) -> Vec<NSRect> {
    let count = PIXELS as f64;
    let side = frame.size.width / (count + (count - 1.0) * PIXEL_GAP);
    let step = side * (1.0 + PIXEL_GAP);
    (0..PIXELS * PIXELS)
        .map(|index| {
            let (column, row) = ((index % PIXELS) as f64, (index / PIXELS) as f64);
            NSRect::new(
                NSPoint::new(frame.origin.x + column * step, frame.origin.y + row * step),
                NSSize::new(side, side),
            )
        })
        .collect()
}

/// Two numbers from 0 to 1 that stay with a pixel of a dot.
fn seeds(dot: usize, pixel: usize) -> (f32, f32) {
    let mut hash =
        (dot as u32).wrapping_mul(0x9e37_79b1) ^ (pixel as u32).wrapping_mul(0x85eb_ca77);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2c1b_3c6d);
    hash ^= hash >> 12;
    let unit = |bits: u32| (bits & 0xffff) as f32 / 65535.0;
    (unit(hash), unit(hash >> 16))
}

/// How lit a pixel of a Claude at work is, `time` seconds in: it lights up
/// and goes dark on a beat of its own, between one and two seconds long,
/// never below `LIGHT_FLOOR`.
fn pixel_light(dot: usize, pixel: usize, time: f32) -> f32 {
    let (beat, phase) = seeds(dot, pixel);
    let period = 1.0 + beat;
    let wave = (std::f32::consts::TAU * (time / period + phase))
        .sin()
        .max(0.0);
    LIGHT_FLOOR + (1.0 - LIGHT_FLOOR) * wave * wave
}

/// The color of a pixel of a Claude at work, lit `light` from 0 to 1.
fn working_pixel(light: f32) -> u32 {
    let [dark, lit] = [WORKING_DARK, WORKING_LIT].map(u32::to_be_bytes);
    let channel = |index: usize| {
        let (from, to) = (f32::from(dark[index]), f32::from(lit[index]));
        (from + (to - from) * light).round() as u32
    };
    channel(1) << 16 | channel(2) << 8 | channel(3)
}

/// The dots' colors, in order: those that wait, then those at work.
fn dots(badge: DockBadge) -> Vec<u32> {
    std::iter::repeat_n(WAITING, badge.waiting)
        .chain(std::iter::repeat_n(WORKING, badge.working))
        .take(MAX_DOTS)
        .collect()
}

/// Where the pill and `count` dots go on a tile of side `tile`, origin at
/// the bottom left: in the top right corner, round around a single dot,
/// growing to the left.
#[derive(Debug, Clone, PartialEq)]
struct Layout {
    pill: NSRect,
    dots: Vec<NSRect>,
}

fn layout(tile: f64, count: usize) -> Layout {
    let (height, dot, gap) = (tile * HEIGHT, tile * DOT, tile * GAP);
    let padding = (height - dot) / 2.0;
    let row = count as f64 * dot + count.saturating_sub(1) as f64 * gap;
    let width = (row + 2.0 * padding).max(height);
    let pill = NSRect::new(
        NSPoint::new(tile - width, tile - height),
        NSSize::new(width, height),
    );
    let left = pill.origin.x + (width - row) / 2.0;
    let dots = (0..count)
        .map(|index| {
            NSRect::new(
                NSPoint::new(left + index as f64 * (dot + gap), pill.origin.y + padding),
                NSSize::new(dot, dot),
            )
        })
        .collect();
    Layout { pill, dots }
}

/// Shows on Ruche's tile a dot for each Claude that waits or works, as they
/// are `time` seconds into their sparkle; none brings back the plain icon.
/// On the main thread.
pub(super) fn show(badge: DockBadge, time: f32) {
    let dots = dots(badge);
    // SAFETY: plain AppKit calls on the shared application, which GPUI runs,
    // on the main thread.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let tile: Retained<AnyObject> = msg_send![&*app, dockTile];
        if dots.is_empty() {
            let none: Option<&AnyObject> = None;
            let _: () = msg_send![&*tile, setContentView: none];
        } else {
            let size: NSSize = msg_send![&*tile, size];
            let image = dotted_icon(dots, size, time);
            // The view already there takes the new image: a few times a
            // second while Claudes work.
            let view: Option<Retained<AnyObject>> = msg_send![&*tile, contentView];
            let view = view.filter(|view| {
                let image_view: Bool = msg_send![&**view, isKindOfClass: class!(NSImageView)];
                image_view.as_bool()
            });
            match view {
                Some(view) => {
                    let _: () = msg_send![&*view, setImage: &*image];
                }
                None => {
                    let view: Retained<AnyObject> =
                        msg_send![class!(NSImageView), imageViewWithImage: &*image];
                    let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
                    let _: () = msg_send![&*view, setFrame: frame];
                    let _: () = msg_send![&*view, setImageScaling: SCALE_TO_FIT];
                    let _: () = msg_send![&*tile, setContentView: &*view];
                }
            }
        }
        let _: () = msg_send![&*tile, display];
    }
}

/// Ruche's icon with its dots, as an image of `size` drawn anew at whatever
/// scale the Dock needs.
///
/// # Safety
///
/// On the main thread, as all AppKit drawing.
unsafe fn dotted_icon(dots: Vec<u32>, size: NSSize, time: f32) -> Retained<AnyObject> {
    // SAFETY: AppKit class methods and drawing calls; the drawing handler
    // runs on the main thread, while the image draws.
    unsafe {
        let icon: Option<Retained<AnyObject>> = msg_send![
            class!(NSImage),
            imageNamed: &*NSString::from_str("NSApplicationIcon")
        ];
        let draw = RcBlock::new(move |bounds: NSRect| -> Bool {
            if let Some(icon) = &icon {
                let _: () = msg_send![&**icon, drawInRect: bounds];
            }
            let side = bounds.size.width.min(bounds.size.height);
            let Layout { pill, dots: frames } = layout(side, dots.len());
            let radius = pill.size.height / 2.0;
            let path: Retained<AnyObject> = msg_send![
                class!(NSBezierPath),
                bezierPathWithRoundedRect: pill,
                xRadius: radius,
                yRadius: radius
            ];
            fill(&path, PILL);
            for (dot, (frame, color)) in frames.into_iter().zip(&dots).enumerate() {
                for (pixel, square) in pixels(frame).into_iter().enumerate() {
                    let color = match *color {
                        WORKING => working_pixel(pixel_light(dot, pixel, time)),
                        color => color,
                    };
                    let path: Retained<AnyObject> =
                        msg_send![class!(NSBezierPath), bezierPathWithRect: square];
                    fill(&path, color);
                }
            }
            Bool::YES
        });
        msg_send![
            class!(NSImage),
            imageWithSize: size,
            flipped: Bool::NO,
            drawingHandler: &*draw
        ]
    }
}

/// Fills `path` with the sRGB `color`.
///
/// # Safety
///
/// On the main thread, while an image draws.
unsafe fn fill(path: &AnyObject, color: u32) {
    let [_, red, green, blue] = color.to_be_bytes().map(|byte| f64::from(byte) / 255.0);
    // SAFETY: AppKit's class method for a color, and plain drawing calls.
    unsafe {
        let color: Retained<AnyObject> = msg_send![
            class!(NSColor),
            colorWithSRGBRed: red,
            green: green,
            blue: blue,
            alpha: 1.0f64
        ];
        let _: () = msg_send![&*color, setFill];
        let _: () = msg_send![path, fill];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waiting_come_first_and_the_dots_are_few() {
        let badge = |working, waiting| DockBadge { working, waiting };
        assert!(dots(badge(0, 0)).is_empty());
        assert_eq!(dots(badge(2, 1)), [WAITING, WORKING, WORKING]);
        assert_eq!(dots(badge(9, 2)).len(), MAX_DOTS);
        assert_eq!(dots(badge(9, 2))[..2], [WAITING, WAITING]);
    }

    #[test]
    fn a_dot_is_a_square_of_pixels_inside_it() {
        let frame = NSRect::new(NSPoint::new(10.0, 20.0), NSSize::new(11.0, 11.0));
        let squares = pixels(frame);
        assert_eq!(squares.len(), PIXELS * PIXELS);
        assert_eq!(squares[0].origin, frame.origin);
        let last = squares[PIXELS * PIXELS - 1];
        assert!((last.origin.x + last.size.width - 21.0).abs() < 1e-9);
        assert!((last.origin.y + last.size.height - 31.0).abs() < 1e-9);
    }

    #[test]
    fn the_pixels_of_a_claude_at_work_light_up_each_on_its_own_beat() {
        let lights: Vec<f32> = (0..40)
            .map(|step| pixel_light(0, 4, step as f32 * 0.05))
            .collect();
        assert!(
            lights
                .iter()
                .all(|light| (LIGHT_FLOOR..=1.0).contains(light))
        );
        assert!(lights.iter().any(|light| *light > 0.9));
        assert!(lights.iter().any(|light| *light < LIGHT_FLOOR + 0.05));
        // Not all together.
        let at = |pixel| pixel_light(0, pixel, 0.7);
        assert!((0..PIXELS * PIXELS).any(|pixel| (at(pixel) - at(0)).abs() > 0.2));
        assert_eq!(working_pixel(0.0), WORKING_DARK);
        assert_eq!(working_pixel(1.0), WORKING_LIT);
    }

    #[test]
    fn the_pill_sits_top_right_and_fits_the_tile() {
        // One dot: a round pill in the corner, the dot in its middle.
        let one = layout(100.0, 1);
        assert_eq!(one.pill.size, NSSize::new(24.0, 24.0));
        assert_eq!(one.pill.origin, NSPoint::new(76.0, 76.0));
        let dot = one.dots[0];
        let middle = |rect: NSRect| {
            (
                rect.origin.x + rect.size.width / 2.0,
                rect.origin.y + rect.size.height / 2.0,
            )
        };
        let (x, y) = middle(dot);
        let (pill_x, pill_y) = middle(one.pill);
        assert!((x - pill_x).abs() < 1e-9 && (y - pill_y).abs() < 1e-9);
        // The most dots: a pill that grows to the left, inside the tile.
        let most = layout(100.0, MAX_DOTS);
        assert_eq!(most.dots.len(), MAX_DOTS);
        assert!(most.pill.origin.x >= 0.0);
        assert_eq!(most.pill.origin.x + most.pill.size.width, 100.0);
        let last = most.dots[MAX_DOTS - 1];
        assert!(last.origin.x + last.size.width <= 100.0);
    }
}
