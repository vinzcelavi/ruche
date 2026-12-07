//! The standard About panel of macOS: the icon, the name, the version, what
//! Ruche is made of and who made it.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSAttributedString, NSDictionary, NSString};

/// Under the version: what Ruche is, and what it stands on.
const CREDITS: &str = "A terminal that looks like Zed and shows nothing but terminals, \
made for Claude Code. Its sessions live in a daemon and survive quitting the app.\n\n\
Built in Rust on GPUI, the UI framework of the Zed editor, with alacritty_terminal.";

/// At the bottom of the panel.
const COPYRIGHT: &str = "© 2026 Vincent Bianciotto";

/// `NSTextAlignmentCenter`, whose value depends on the processor.
#[cfg(target_arch = "x86_64")]
const CENTER: isize = 2;
#[cfg(not(target_arch = "x86_64"))]
const CENTER: isize = 1;

/// Shows the panel. On the main thread, and outside of any update of the app:
/// the window that loses the keyboard tells GPUI about it.
pub fn show() {
    // AppKit's names for the options. Without an empty build number, the panel
    // repeats the version in parentheses.
    let strings = [
        ("ApplicationName", "Ruche"),
        ("ApplicationVersion", env!("CARGO_PKG_VERSION")),
        ("Version", ""),
        ("Copyright", COPYRIGHT),
    ];
    let object = |string: Retained<NSString>| Retained::into_super(Retained::into_super(string));
    let mut keys: Vec<_> = strings
        .iter()
        .map(|(key, _)| NSString::from_str(key))
        .collect();
    let mut values: Vec<_> = strings
        .iter()
        .map(|(_, value)| object(NSString::from_str(value)))
        .collect();
    keys.push(NSString::from_str("Credits"));
    values.push(Retained::into_super(Retained::into_super(credits())));
    let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
    let options = NSDictionary::<NSString, AnyObject>::from_retained_objects(&keys, &values);
    // SAFETY: both are plain AppKit calls on the shared application, which
    // GPUI runs; the dictionary holds the strings the panel expects, and an
    // attributed string for the credits.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*app, orderFrontStandardAboutPanelWithOptions: &*options];
    }
}

/// The credits, centered, in the small secondary text of the panel. Without a
/// color they would be black, even in dark mode.
fn credits() -> Retained<NSAttributedString> {
    // SAFETY: AppKit's class methods for a font, a color and a paragraph
    // style, each under the attribute name that expects it.
    unsafe {
        let font: Retained<AnyObject> = msg_send![class!(NSFont), systemFontOfSize: 11.0f64];
        let color: Retained<AnyObject> = msg_send![class!(NSColor), secondaryLabelColor];
        let style: Retained<AnyObject> = msg_send![class!(NSMutableParagraphStyle), new];
        let _: () = msg_send![&*style, setAlignment: CENTER];
        let keys = ["NSFont", "NSColor", "NSParagraphStyle"].map(NSString::from_str);
        let attributes = NSDictionary::<NSString, AnyObject>::from_retained_objects(
            &keys.each_ref().map(|key| &**key),
            &[font, color, style],
        );
        NSAttributedString::new_with_attributes(&NSString::from_str(CREDITS), &attributes)
    }
}
