//! Ruche's tile in the Dock: its icon, with a dot for each Claude that waits
//! for the user, in yellow, then for each at work, in orange, as the sidebar
//! colors them. Each dot is the sphere of pixels of the tabs (`pixel_sphere`),
//! in neon colors. The dots sit on a dark pill in the top right corner, where
//! the system puts a badge: on the icon's own yellow and orange, they would
//! not show. Ruche draws it all itself: macOS shows an app's badge only once
//! its notifications are allowed badges.

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::pixel_sphere::{lit, pixel_light, pixels, working_pixel};
use super::waiting::DockBadge;

/// The pill, in fractions of the tile's side: how tall, and the side of its
/// dots and the room between them.
const HEIGHT: f64 = 0.24;
const DOT: f64 = 0.13;
const GAP: f64 = 0.025;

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

/// How many pixels the icon's bitmap has a point: a Retina screen's.
const ICON_SCALE: f64 = 2.0;

thread_local! {
    /// Ruche's icon, drawn once into a bitmap, and the size it was drawn
    /// for. Drawn from the app's own icon at each frame, it cost the main
    /// thread more than all the rest of the tile.
    static ICON: RefCell<Option<(NSSize, Retained<AnyObject>)>> = const { RefCell::new(None) };
}

/// A pixel of a Claude at work, from a neon orange to near white as it
/// lights up.
const WORKING_DARK: u32 = 0xff5000;
const WORKING_LIT: u32 = 0xfff3c0;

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
pub(super) fn show(badge: DockBadge, time: f64) {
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

/// Ruche's icon as a bitmap of `size`, drawn the first time and kept.
///
/// # Safety
///
/// On the main thread, as all AppKit drawing.
unsafe fn icon(size: NSSize) -> Option<Retained<AnyObject>> {
    if let Some(icon) = ICON.with_borrow(|icon| {
        icon.as_ref()
            .filter(|(drawn_for, _)| *drawn_for == size)
            .map(|(_, icon)| icon.clone())
    }) {
        return Some(icon);
    }
    // SAFETY: AppKit class methods and drawing calls, into a bitmap of our
    // own.
    unsafe {
        let app_icon: Option<Retained<AnyObject>> = msg_send![
            class!(NSImage),
            imageNamed: &*NSString::from_str("NSApplicationIcon")
        ];
        let app_icon = app_icon?;
        let pixels = |points: f64| (points * ICON_SCALE).round() as isize;
        let bitmap: Allocated<AnyObject> = msg_send![class!(NSBitmapImageRep), alloc];
        let bitmap: Option<Retained<AnyObject>> = msg_send![
            bitmap,
            initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
            pixelsWide: pixels(size.width),
            pixelsHigh: pixels(size.height),
            bitsPerSample: 8isize,
            samplesPerPixel: 4isize,
            hasAlpha: Bool::YES,
            isPlanar: Bool::NO,
            colorSpaceName: &*NSString::from_str("NSDeviceRGBColorSpace"),
            bytesPerRow: 0isize,
            bitsPerPixel: 0isize
        ];
        let bitmap = bitmap?;
        let _: () = msg_send![&*bitmap, setSize: size];
        let context: Option<Retained<AnyObject>> = msg_send![
            class!(NSGraphicsContext),
            graphicsContextWithBitmapImageRep: &*bitmap
        ];
        let _: () = msg_send![class!(NSGraphicsContext), saveGraphicsState];
        let _: () = msg_send![class!(NSGraphicsContext), setCurrentContext: context.as_deref()];
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let _: () = msg_send![&*app_icon, drawInRect: frame];
        let _: () = msg_send![class!(NSGraphicsContext), restoreGraphicsState];
        let icon: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
        let icon: Retained<AnyObject> = msg_send![icon, initWithSize: size];
        let _: () = msg_send![&*icon, addRepresentation: &*bitmap];
        ICON.set(Some((size, icon.clone())));
        Some(icon)
    }
}

/// Ruche's icon with its dots, as an image of `size` drawn anew at whatever
/// scale the Dock needs.
///
/// # Safety
///
/// On the main thread, as all AppKit drawing.
unsafe fn dotted_icon(dots: Vec<u32>, size: NSSize, time: f64) -> Retained<AnyObject> {
    // SAFETY: AppKit class methods and drawing calls; the drawing handler
    // runs on the main thread, while the image draws.
    unsafe {
        let icon = icon(size);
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
                for (index, pixel) in pixels().into_iter().enumerate() {
                    let color = match *color {
                        WORKING => {
                            let light = pixel_light(dot, index, time);
                            working_pixel(WORKING_DARK, WORKING_LIT, light, pixel)
                        }
                        color => lit(color, pixel),
                    };
                    // From the dot's top, up from the tile's bottom.
                    let (left, top, side) = pixel.square(frame.size.width);
                    let square = NSRect::new(
                        NSPoint::new(
                            frame.origin.x + left,
                            frame.origin.y + frame.size.height - top - side,
                        ),
                        NSSize::new(side, side),
                    );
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
