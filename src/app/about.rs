//! The standard About panel of macOS: the icon, the name and the version.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSString};

/// Shows the panel. On the main thread, and outside of any update of the app:
/// the window that loses the keyboard tells GPUI about it.
pub fn show() {
    // AppKit's names for the options. Without an empty build number, the panel
    // repeats the version in parentheses.
    let options = [
        ("ApplicationName", "Ruche"),
        ("ApplicationVersion", env!("CARGO_PKG_VERSION")),
        ("Version", ""),
    ];
    let keys = options.map(|(key, _)| NSString::from_str(key));
    let values = options.map(|(_, value)| NSString::from_str(value));
    let options = NSDictionary::from_retained_objects(&keys.each_ref().map(|key| &**key), &values);
    // SAFETY: both are plain AppKit calls on the shared application, which
    // GPUI runs; the dictionary holds the strings the panel expects.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*app, orderFrontStandardAboutPanelWithOptions: &*options];
    }
}
