//! Notifications through `UNUserNotificationCenter`, for when Ruche runs
//! from its app bundle: they carry the app's name and icon, and clicking one
//! brings its tab back.
//!
//! The system asks the user for permission the first time a notification is
//! posted or the Dock shows a badge, not at launch.

use std::sync::Mutex;

use block2::{DynBlock, RcBlock};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, define_class, msg_send};
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use super::notifications::Notification;
use crate::protocol::SessionId;

/// Notification identifiers are this prefix followed by the session id, so
/// that a click can be traced back to its tab, and a newer notification for
/// a tab replaces the older one.
const IDENTIFIER_PREFIX: &str = "ruche-session-";

/// One of the system's alert sounds.
const SOUND: &str = "Morse";

/// Where clicks on notifications are sent.
static CLICKS: Mutex<Option<UnboundedSender<SessionId>>> = Mutex::new(None);

/// Whether the process runs from an app bundle; `UNUserNotificationCenter`
/// refuses to work otherwise.
pub fn available() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

pub fn identifier(session: SessionId) -> String {
    format!("{IDENTIFIER_PREFIX}{session}")
}

/// The session a notification identifier is about.
pub fn session_of(identifier: &str) -> Option<SessionId> {
    identifier.strip_prefix(IDENTIFIER_PREFIX)?.parse().ok()
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the delegate has
    // no state of its own and no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "RucheNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Shows notifications even while Ruche is the front app: the tab
        /// they are about is, by construction, not the one being looked at.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion_handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        /// The user clicked a notification: its tab is to be shown.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &DynBlock<dyn Fn()>,
        ) {
            let identifier = response.notification().request().identifier().to_string();
            if let Some(session) = session_of(&identifier)
                && let Some(clicks) = CLICKS.lock().unwrap().as_ref()
            {
                let _ = clicks.unbounded_send(session);
            }
            completion_handler.call(());
        }
    }
);

/// Starts listening to clicks on notifications; each yields the session to
/// show. Call once, from the main thread, and only when `available()`.
pub fn clicks() -> UnboundedReceiver<SessionId> {
    let (sender, receiver) = unbounded();
    *CLICKS.lock().unwrap() = Some(sender);
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center only keeps a weak reference; the delegate lives as long as
    // the app.
    std::mem::forget(delegate);
    receiver
}

/// What Ruche asks permission for: alerts with a sound, and the badge on its
/// icon in the Dock, which macOS hides without it.
fn permissions() -> UNAuthorizationOptions {
    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge
}

/// Asks for the permission without posting anything, for the Dock's badge.
/// The system asks the user only the first time.
pub fn ask_permission() {
    let ignore = RcBlock::new(|_: Bool, _: *mut NSError| {});
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(permissions(), &ignore);
}

/// Posts a notification. The first call makes the system ask the user for
/// permission; a refusal makes this a no-op.
pub fn post(notification: Notification) {
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let on_answer = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        if !granted.as_bool() {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notification.title));
        content.setSubtitle(&NSString::from_str(&notification.subtitle));
        content.setBody(&NSString::from_str(&notification.body));
        content.setSound(Some(&UNNotificationSound::soundNamed(&NSString::from_str(
            SOUND,
        ))));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&identifier(notification.session)),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, None);
    });
    center.requestAuthorizationWithOptions_completionHandler(permissions(), &on_answer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_carry_the_session() {
        assert_eq!(identifier(12), "ruche-session-12");
        assert_eq!(session_of("ruche-session-12"), Some(12));
        assert_eq!(session_of("ruche-session-"), None);
        assert_eq!(session_of("ruche-session-x"), None);
        assert_eq!(session_of("something-else-3"), None);
    }

    #[test]
    fn a_test_binary_is_not_a_bundle() {
        // Guards the rule that tests never reach the real notification
        // center.
        assert!(!available());
    }
}
