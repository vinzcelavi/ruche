//! Ruche's tile in the Dock: its icon, with a badge drawn on it. macOS shows
//! an app's own badge only when its notifications are allowed badges, which
//! it asks the user once, when the app first asks to notify; Ruche draws its
//! badge itself instead, in the proportions and the red of the system's.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// The badge, in fractions of the tile's side: how tall, how large its text,
/// and the room on each side of the text. Measured on the system's own.
const HEIGHT: f64 = 0.4;
const FONT: f64 = 0.2;
const PADDING: f64 = 0.1;

/// The system's badge red, in Display P3.
const RED: [f64; 3] = [0xd7 as f64 / 255.0, 0.0, 0x15 as f64 / 255.0];

/// `NSImageScaleProportionallyUpOrDown`.
const SCALE_TO_FIT: usize = 3;

/// Where the badge goes on a tile of side `tile`, origin at the bottom left,
/// and the size of its font, for a text `text_width` wide at `FONT` of the
/// tile. In the top right corner, round around a short text; a text too wide
/// for the tile gets a smaller font.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    frame: NSRect,
    font_size: f64,
}

fn layout(tile: f64, text_width: f64) -> Layout {
    let height = tile * HEIGHT;
    let padding = tile * PADDING;
    let scale = ((tile - 2.0 * padding) / text_width.max(f64::EPSILON)).min(1.0);
    let width = (text_width * scale + 2.0 * padding).max(height);
    Layout {
        frame: NSRect::new(
            NSPoint::new(tile - width, tile - height),
            NSSize::new(width, height),
        ),
        font_size: tile * FONT * scale,
    }
}

/// Shows `label` in a badge on Ruche's tile; `None` brings back the plain
/// icon. On the main thread.
pub(super) fn show(label: Option<String>) {
    // SAFETY: plain AppKit calls on the shared application, which GPUI runs,
    // on the main thread.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let tile: Retained<AnyObject> = msg_send![&*app, dockTile];
        match label {
            Some(label) => {
                let size: NSSize = msg_send![&*tile, size];
                let image = badged_icon(label, size);
                let view: Retained<AnyObject> =
                    msg_send![class!(NSImageView), imageViewWithImage: &*image];
                let _: () = msg_send![&*view, setFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)];
                let _: () = msg_send![&*view, setImageScaling: SCALE_TO_FIT];
                let _: () = msg_send![&*tile, setContentView: &*view];
            }
            None => {
                let none: Option<&AnyObject> = None;
                let _: () = msg_send![&*tile, setContentView: none];
            }
        }
        let _: () = msg_send![&*tile, display];
    }
}

/// Ruche's icon with `label` in a badge, as an image of `size` drawn anew at
/// whatever scale the Dock needs.
///
/// # Safety
///
/// On the main thread, as all AppKit drawing.
unsafe fn badged_icon(label: String, size: NSSize) -> Retained<AnyObject> {
    // SAFETY: AppKit class methods and drawing calls; the drawing handler
    // runs on the main thread, while the image draws.
    unsafe {
        let icon: Option<Retained<AnyObject>> = msg_send![
            class!(NSImage),
            imageNamed: &*NSString::from_str("NSApplicationIcon")
        ];
        let text = NSString::from_str(&label);
        let draw = RcBlock::new(move |bounds: NSRect| -> Bool {
            if let Some(icon) = &icon {
                let _: () = msg_send![&**icon, drawInRect: bounds];
            }
            let side = bounds.size.width.min(bounds.size.height);
            let measured: NSSize = msg_send![&*text, sizeWithAttributes: &*attributes(side * FONT)];
            let Layout { frame, font_size } = layout(side, measured.width);
            let attributes = attributes(font_size);
            let [red, green, blue] = RED;
            let red: Retained<AnyObject> = msg_send![
                class!(NSColor),
                colorWithDisplayP3Red: red,
                green: green,
                blue: blue,
                alpha: 1.0f64
            ];
            let _: () = msg_send![&*red, setFill];
            let radius = frame.size.height / 2.0;
            let pill: Retained<AnyObject> = msg_send![
                class!(NSBezierPath),
                bezierPathWithRoundedRect: frame,
                xRadius: radius,
                yRadius: radius
            ];
            let _: () = msg_send![&*pill, fill];
            // Centered on the height of its figures, as the system's: the
            // text is drawn from the bottom of its line, under the baseline.
            let text_size: NSSize = msg_send![&*text, sizeWithAttributes: &*attributes];
            let font: Retained<AnyObject> = msg_send![class!(NSFont), systemFontOfSize: font_size];
            let cap_height: f64 = msg_send![&*font, capHeight];
            let descender: f64 = msg_send![&*font, descender];
            let at = NSPoint::new(
                frame.origin.x + (frame.size.width - text_size.width) / 2.0,
                frame.origin.y + (frame.size.height - cap_height) / 2.0 + descender,
            );
            let _: () = msg_send![&*text, drawAtPoint: at, withAttributes: &*attributes];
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

/// White system text of `font_size`.
///
/// # Safety
///
/// On the main thread.
unsafe fn attributes(font_size: f64) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: AppKit's class methods for a font and a color, each under the
    // attribute name that expects it.
    unsafe {
        let font: Retained<AnyObject> = msg_send![class!(NSFont), systemFontOfSize: font_size];
        let white: Retained<AnyObject> = msg_send![class!(NSColor), whiteColor];
        let keys = ["NSFont", "NSColor"].map(NSString::from_str);
        NSDictionary::from_retained_objects(&keys.each_ref().map(|key| &**key), &[font, white])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_sits_top_right_and_fits_the_tile() {
        // A short text: a round badge in the corner, at the full font.
        let short = layout(100.0, 13.0);
        assert_eq!(short.frame.size, NSSize::new(40.0, 40.0));
        assert_eq!(short.frame.origin, NSPoint::new(60.0, 60.0));
        assert_eq!(short.font_size, 20.0);
        // Wider: a pill that grows to the left.
        let wide = layout(100.0, 50.0);
        assert_eq!(wide.frame.size.width, 70.0);
        assert_eq!(wide.frame.origin.x, 30.0);
        // Too wide: the whole width, with a smaller font.
        let too_wide = layout(100.0, 160.0);
        assert_eq!(too_wide.frame.size.width, 100.0);
        assert_eq!(too_wide.frame.origin.x, 0.0);
        assert_eq!(too_wide.font_size, 20.0 * 0.5);
    }
}
