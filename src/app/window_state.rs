//! Where the window is, kept in the state directory so that the next launch
//! opens it there again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Bounds, Context, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};

use super::workspace::Workspace;
use crate::daemon::store::write_atomically;

pub(super) const MIN_WIDTH: f32 = 480.0;
pub(super) const MIN_HEIGHT: f32 = 320.0;

/// How much of the window's top must be on the display for the user to grab
/// it.
const REACHABLE_WIDTH: f32 = 120.0;
const REACHABLE_HEIGHT: f32 = 40.0;

/// Moves and resizes come in bursts: the file is written once they pause.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// The window, from the top left of its display. In fullscreen, the size and
/// the place it goes back to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedWindow {
    display: Option<String>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    fullscreen: bool,
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join("window.json")
}

impl SavedWindow {
    fn of(window: &Window, cx: &App) -> SavedWindow {
        let window_bounds = window.window_bounds();
        let bounds = window_bounds.get_bounds();
        SavedWindow {
            display: window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .map(|uuid| uuid.to_string()),
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            fullscreen: matches!(window_bounds, WindowBounds::Fullscreen(_)),
        }
    }

    fn load(state_dir: &Path) -> Option<SavedWindow> {
        serde_json::from_str(&std::fs::read_to_string(path(state_dir)).ok()?).ok()
    }

    fn save(&self, state_dir: &Path) {
        let json = serde_json::to_string_pretty(self).expect("plain data serializes") + "\n";
        if let Err(error) = write_atomically(&path(state_dir), &json) {
            eprintln!("ruche: cannot save the window's place: {error}");
        }
    }

    /// The same place on a display of that size. One that got smaller, or
    /// that is not the same any more, may call for a smaller window, or for
    /// the middle when the window would be out of reach.
    fn fit(&self, display: gpui::Size<Pixels>) -> Bounds<Pixels> {
        let fitted = size(
            px(self.width).min(display.width).max(px(MIN_WIDTH)),
            px(self.height).min(display.height).max(px(MIN_HEIGHT)),
        );
        let origin = point(px(self.x), px(self.y));
        let reachable = origin.x + fitted.width >= px(REACHABLE_WIDTH)
            && origin.x <= display.width - px(REACHABLE_WIDTH)
            && origin.y >= px(0.0)
            && origin.y <= display.height - px(REACHABLE_HEIGHT);
        if reachable {
            return Bounds::new(origin, fitted);
        }
        let middle = point(
            (display.width - fitted.width) / 2.0,
            (display.height - fitted.height) / 2.0,
        );
        Bounds::new(middle, fitted)
    }
}

/// Where the last run left the window, and on which display; on the main one
/// when that display is gone.
pub(super) fn restore(state_dir: &Path, cx: &App) -> Option<(WindowBounds, Option<DisplayId>)> {
    let saved = SavedWindow::load(state_dir)?;
    let same_display = cx.displays().into_iter().find(|display| {
        display.uuid().ok().map(|uuid| uuid.to_string()) == saved.display && saved.display.is_some()
    });
    let display = same_display.or_else(|| cx.primary_display())?;
    let bounds = saved.fit(display.bounds().size);
    let window_bounds = if saved.fullscreen {
        WindowBounds::Fullscreen(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    Some((window_bounds, Some(display.id())))
}

impl Workspace {
    /// Saves where the window is whenever that changes, and when the app
    /// quits right after.
    pub(super) fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |workspace, window, cx| {
            workspace.unsaved_window = Some(SavedWindow::of(window, cx));
            workspace.window_task = cx.spawn(async move |workspace, cx| {
                cx.background_executor().timer(SAVE_DELAY).await;
                let _ = workspace.update(cx, |workspace, _| workspace.save_window());
            });
        })
        .detach();
        cx.on_app_quit(|workspace, _| {
            workspace.save_window();
            async {}
        })
        .detach();
    }

    fn save_window(&mut self) {
        if let Some(window) = self.unsaved_window.take() {
            window.save(&self.daemon.state_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::workspace::test_support::*;

    fn saved(x: f32, y: f32, width: f32, height: f32) -> SavedWindow {
        SavedWindow {
            display: None,
            x,
            y,
            width,
            height,
            fullscreen: false,
        }
    }

    #[test]
    fn the_window_goes_back_where_it_was_if_it_can_be_reached() {
        let fit = |window: SavedWindow| {
            let bounds = window.fit(size(px(1440.0), px(900.0)));
            let [x, y, width, height] = [
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
            ]
            .map(f32::from);
            (x, y, width, height)
        };
        assert_eq!(
            fit(saved(100.0, 50.0, 800.0, 600.0)),
            (100.0, 50.0, 800.0, 600.0)
        );
        // Partly out of the display, on purpose.
        assert_eq!(
            fit(saved(-300.0, 50.0, 800.0, 600.0)),
            (-300.0, 50.0, 800.0, 600.0)
        );
        // From a larger display: smaller, or back to the middle.
        assert_eq!(
            fit(saved(0.0, 30.0, 2000.0, 1200.0)),
            (0.0, 30.0, 1440.0, 900.0)
        );
        assert_eq!(
            fit(saved(2000.0, 50.0, 800.0, 600.0)),
            (320.0, 150.0, 800.0, 600.0)
        );
        assert_eq!(
            fit(saved(100.0, 1100.0, 800.0, 600.0)),
            (320.0, 150.0, 800.0, 600.0)
        );
        // A file edited by hand.
        assert_eq!(
            fit(saved(10.0, 10.0, -5.0, 0.0)),
            (10.0, 10.0, MIN_WIDTH, MIN_HEIGHT)
        );
    }

    #[gpui::test]
    fn the_windows_size_outlives_the_app(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("window-state");
        let restored = |cx: &mut TestAppContext| {
            cx.update(|cx| restore(&config.state_dir, cx))
                .map(|(bounds, _)| bounds.get_bounds().size)
        };
        // Nothing saved yet, then something unreadable.
        assert_eq!(restored(cx), None);
        std::fs::write(path(&config.state_dir), "{ nope").unwrap();
        assert_eq!(restored(cx), None);

        let test_cx = cx.clone();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for width in [900.0, 950.0, 1000.0] {
            cx.simulate_resize(size(px(width), px(640.0)));
        }
        // Not at every step of a resize.
        assert_eq!(SavedWindow::load(&config.state_dir), None);
        cx.executor().advance_clock(SAVE_DELAY * 2);
        cx.run_until_parked();
        let mut test_cx = test_cx;
        assert_eq!(restored(&mut test_cx), Some(size(px(1000.0), px(640.0))));

        // Quitting does not wait for the pause.
        cx.simulate_resize(size(px(1100.0), px(700.0)));
        workspace.update(cx, |workspace, _| workspace.save_window());
        assert_eq!(restored(&mut test_cx), Some(size(px(1100.0), px(700.0))));
        daemon.shutdown();
    }
}
