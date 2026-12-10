//! Ruche's tile in the Dock: its icon, with a dot for each Claude that waits
//! for the user, in yellow, then for each at work, in orange, as the sidebar
//! colors them. Each dot is a sphere of pixels, like LEDs lit from the top
//! left: those of a Claude at work light up and go dark, each on a beat of
//! its own. The dots sit on a dark pill in the top right corner, where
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
const HEIGHT: f64 = 0.275;
const DOT: f64 = 0.15;
const GAP: f64 = 0.028;

/// At most that many dots: those that wait come first.
const MAX_DOTS: usize = 5;

/// The pill's dark, the sidebar's, and the dots' colors: a neon yellow for
/// a Claude that waits, Claude's orange for one at work, whose pixels
/// `working_pixel` colors. Fuller than the sidebar's: shaded as spheres,
/// paler ones turn gray.
const PILL: u32 = 0x1e1e2e;
const WAITING: u32 = 0xffd400;
const WORKING: u32 = 0xd97757;

/// `NSImageScaleProportionallyUpOrDown`.
const SCALE_TO_FIT: usize = 3;

/// The pixels of a dot: so many a side, with that much room between them,
/// against their own side, those of the corners left out for a disc.
const PIXELS: usize = 5;
const PIXEL_GAP: f64 = 0.25;

/// Where the light comes from, toward the viewer: the top left. And how dark
/// the far side of the sphere gets, a little, for its colors to stay neon,
/// and how far its shine goes to white.
const LIGHT: [f32; 3] = [-0.45, 0.55, 0.7];
const SHADE_FLOOR: f32 = 0.88;
const SHINE: f32 = 0.9;

/// A pixel of a Claude at work, from a neon orange to near white as it
/// lights up, and how lit it is at least: a little, the dark already bright.
const WORKING_DARK: u32 = 0xff5000;
const WORKING_LIT: u32 = 0xfff3c0;
const LIGHT_FLOOR: f32 = 0.12;

/// A pixel of a dot: where it goes, and how the sphere's light falls on it,
/// from `SHADE_FLOOR` on its far side to 1 facing the light.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pixel {
    square: NSRect,
    shade: f32,
    /// How far toward white its shine takes it, from 0 to 1.
    shine: f32,
}

/// The pixels of a dot in its `frame`, row by row from the bottom: a disc,
/// shaded as a sphere lit from the top left.
fn pixels(frame: NSRect) -> Vec<Pixel> {
    let count = PIXELS as f64;
    let side = frame.size.width / (count + (count - 1.0) * PIXEL_GAP);
    let step = side * (1.0 + PIXEL_GAP);
    let middle = (count - 1.0) / 2.0;
    let [x, y, z] = LIGHT;
    let length = (x * x + y * y + z * z).sqrt();
    (0..PIXELS * PIXELS)
        .filter_map(|index| {
            let (column, row) = ((index % PIXELS) as f64, (index / PIXELS) as f64);
            // From the middle, -1 to 1 on each axis, up being up.
            let (u, v) = ((column - middle) / middle, (row - middle) / middle);
            let reach = u * u + v * v;
            if reach > 1.3 {
                return None;
            }
            let depth = (1.0 - reach.min(1.0)).sqrt();
            let facing = ((u as f32 * x + v as f32 * y + depth as f32 * z) / length).max(0.0);
            Some(Pixel {
                square: NSRect::new(
                    NSPoint::new(frame.origin.x + column * step, frame.origin.y + row * step),
                    NSSize::new(side, side),
                ),
                shade: SHADE_FLOOR + (1.0 - SHADE_FLOOR) * facing,
                shine: SHINE * facing.powi(8),
            })
        })
        .collect()
}

/// `color` as the sphere's light falls on a pixel.
fn lit(color: u32, pixel: Pixel) -> u32 {
    let [_, red, green, blue] = color.to_be_bytes();
    let channel = |value: u8| {
        let shaded = f32::from(value) * pixel.shade;
        (shaded + (255.0 - shaded) * pixel.shine).round().min(255.0) as u32
    };
    channel(red) << 16 | channel(green) << 8 | channel(blue)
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

/// The color of a pixel of a Claude at work, lit `light` from 0 to 1: its
/// dark as the sphere's light falls on it, its light its own, as an LED's,
/// which no shade dims: shaded, a near white turns gray.
fn working_pixel(light: f32, pixel: Pixel) -> u32 {
    let [dark, bright] = [lit(WORKING_DARK, pixel), WORKING_LIT].map(u32::to_be_bytes);
    let channel = |index: usize| {
        let (from, to) = (f32::from(dark[index]), f32::from(bright[index]));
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
                for (index, pixel) in pixels(frame).into_iter().enumerate() {
                    let color = match *color {
                        WORKING => working_pixel(pixel_light(dot, index, time), pixel),
                        color => lit(color, pixel),
                    };
                    let path: Retained<AnyObject> =
                        msg_send![class!(NSBezierPath), bezierPathWithRect: pixel.square];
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
    fn a_dot_is_a_disc_of_pixels_lit_from_the_top_left() {
        let frame = NSRect::new(NSPoint::new(10.0, 20.0), NSSize::new(11.0, 11.0));
        let disc = pixels(frame);
        // Its corners left out, all of it inside the dot.
        assert_eq!(disc.len(), PIXELS * PIXELS - 4);
        let inside = |pixel: &Pixel| {
            let square = pixel.square;
            square.origin.x >= 10.0 - 1e-9
                && square.origin.y >= 20.0 - 1e-9
                && square.origin.x + square.size.width <= 21.0 + 1e-9
                && square.origin.y + square.size.height <= 31.0 + 1e-9
        };
        assert!(disc.iter().all(inside));
        // Brighter toward the light, darker away from it.
        let at = |x: f64, y: f64| {
            disc.iter()
                .min_by(|one, other| {
                    let distance = |pixel: &&Pixel| {
                        (pixel.square.origin.x - x).abs() + (pixel.square.origin.y - y).abs()
                    };
                    distance(one).total_cmp(&distance(other))
                })
                .unwrap()
        };
        assert!(at(10.0, 31.0).shade > at(21.0, 20.0).shade);
        assert!(
            disc.iter()
                .all(|pixel| (SHADE_FLOOR..=1.0).contains(&pixel.shade))
        );
        // The shine takes the brightest toward white, and darkens nothing.
        let brightest = *disc
            .iter()
            .max_by(|a, b| a.shade.total_cmp(&b.shade))
            .unwrap();
        assert!(
            lit(WAITING, brightest)
                >= lit(
                    WAITING,
                    Pixel {
                        shine: 0.0,
                        ..brightest
                    }
                )
        );
        assert_eq!(
            lit(
                0xffffff,
                Pixel {
                    shade: 1.0,
                    shine: 0.0,
                    ..brightest
                }
            ),
            0xffffff
        );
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
        // Its dark shaded as the sphere, its light its own, even on the far side.
        let square = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let facing = Pixel {
            square,
            shade: 1.0,
            shine: 0.0,
        };
        let far = Pixel {
            shade: SHADE_FLOOR,
            ..facing
        };
        assert_eq!(working_pixel(0.0, facing), WORKING_DARK);
        assert_eq!(working_pixel(0.0, far), lit(WORKING_DARK, far));
        assert_eq!(working_pixel(1.0, facing), WORKING_LIT);
        assert_eq!(working_pixel(1.0, far), WORKING_LIT);
    }

    #[test]
    fn the_pill_sits_top_right_and_fits_the_tile() {
        // One dot: a round pill in the corner, the dot in its middle.
        let one = layout(100.0, 1);
        let [x, y, width, height] = [
            one.pill.origin.x,
            one.pill.origin.y,
            one.pill.size.width,
            one.pill.size.height,
        ];
        let near = |value: f64, expected: f64| (value - expected).abs() < 1e-9;
        assert!(near(width, 27.5) && near(height, 27.5));
        assert!(near(x, 72.5) && near(y, 72.5));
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
