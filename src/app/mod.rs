//! The GPUI app: one window with the tab sidebar and the terminal area.

mod link;
mod name_editor;
mod notifications;
mod sidebar;
mod terminal_view;
mod workspace;

use gpui::{
    App, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, point, prelude::*, px, size,
};
use workspace::Workspace;

use crate::daemon::DaemonConfig;
use crate::fonts;
use crate::settings::{Settings, ThemeMode};
use crate::theme::{BackgroundAppearance, Theme};

actions!(ruche, [Quit]);

/// Resolves the theme named by the settings, falling back to the built-in
/// default when the name is unknown.
fn load_theme(settings: &Settings) -> Theme {
    // "system" is resolved against the macOS appearance in M7; dark until then.
    let name = match settings.theme.mode {
        ThemeMode::Light => &settings.theme.light,
        ThemeMode::Dark | ThemeMode::System => &settings.theme.dark,
    };
    Theme::builtin(name).unwrap_or_else(|error| {
        eprintln!("ruche: {error}; using the default theme");
        Theme::builtin(Theme::DEFAULT).expect("the default theme is built in")
    })
}

fn window_options(theme: &Theme, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Ruche".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(9.0), px(9.0))),
        }),
        window_background: match theme.background_appearance {
            BackgroundAppearance::Opaque => WindowBackgroundAppearance::Opaque,
            BackgroundAppearance::Transparent => WindowBackgroundAppearance::Transparent,
            BackgroundAppearance::Blurred => WindowBackgroundAppearance::Blurred,
        },
        window_min_size: Some(size(px(480.0), px(320.0))),
        ..Default::default()
    }
}

/// Every keyboard shortcut of the app.
fn bind_keys(cx: &mut App) {
    let terminal = Some(terminal_view::KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-t", workspace::NewClaudeTab, None),
        KeyBinding::new("cmd-shift-t", workspace::NewShellTab, None),
        KeyBinding::new("cmd-w", workspace::CloseTab, None),
        KeyBinding::new("cmd-d", workspace::SplitRight, None),
        KeyBinding::new("cmd-shift-d", workspace::SplitDown, None),
        KeyBinding::new("cmd-alt-left", workspace::FocusPaneLeft, None),
        KeyBinding::new("cmd-alt-right", workspace::FocusPaneRight, None),
        KeyBinding::new("cmd-alt-up", workspace::FocusPaneUp, None),
        KeyBinding::new("cmd-alt-down", workspace::FocusPaneDown, None),
        KeyBinding::new("cmd-{", workspace::PreviousTab, None),
        KeyBinding::new("cmd-}", workspace::NextTab, None),
        KeyBinding::new("cmd-shift-[", workspace::PreviousTab, None),
        KeyBinding::new("cmd-shift-]", workspace::NextTab, None),
        KeyBinding::new("ctrl-shift-tab", workspace::PreviousTab, None),
        KeyBinding::new("ctrl-tab", workspace::NextTab, None),
        KeyBinding::new("cmd-1", workspace::ActivateTab1, None),
        KeyBinding::new("cmd-2", workspace::ActivateTab2, None),
        KeyBinding::new("cmd-3", workspace::ActivateTab3, None),
        KeyBinding::new("cmd-4", workspace::ActivateTab4, None),
        KeyBinding::new("cmd-5", workspace::ActivateTab5, None),
        KeyBinding::new("cmd-6", workspace::ActivateTab6, None),
        KeyBinding::new("cmd-7", workspace::ActivateTab7, None),
        KeyBinding::new("cmd-8", workspace::ActivateTab8, None),
        KeyBinding::new("cmd-9", workspace::ActivateTab9, None),
        KeyBinding::new("cmd-c", terminal_view::Copy, terminal),
        KeyBinding::new("cmd-v", terminal_view::Paste, terminal),
        KeyBinding::new("cmd-k", terminal_view::Clear, terminal),
    ]);
}

/// Runs the app until it quits.
pub fn run() {
    Application::new().run(|cx: &mut App| {
        if let Err(error) = fonts::register(cx) {
            eprintln!("ruche: cannot register the embedded fonts: {error}");
        }
        let settings = Settings::load();
        let theme = load_theme(&settings);

        cx.on_action(|_: &Quit, cx| cx.quit());
        bind_keys(cx);
        cx.set_menus(vec![
            Menu {
                name: "Ruche".into(),
                items: vec![
                    MenuItem::action("Quit Ruche", Quit),
                    MenuItem::action("Quit and Stop All Sessions", workspace::QuitAndStopAll),
                ],
            },
            Menu {
                name: "File".into(),
                items: vec![
                    MenuItem::action("New Claude Tab", workspace::NewClaudeTab),
                    MenuItem::action("New Shell Tab", workspace::NewShellTab),
                    MenuItem::separator(),
                    MenuItem::action("Close Tab", workspace::CloseTab),
                    MenuItem::separator(),
                    MenuItem::action("Split Right", workspace::SplitRight),
                    MenuItem::action("Split Down", workspace::SplitDown),
                    MenuItem::action("Next Tab", workspace::NextTab),
                    MenuItem::action("Previous Tab", workspace::PreviousTab),
                ],
            },
        ]);
        // Closing the window quits the app; the sessions live in the daemon.
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = window_options(&theme, cx);
        cx.open_window(options, |window, cx| {
            cx.new(|cx| Workspace::new(settings, theme, DaemonConfig::from_env(), window, cx))
        })
        .expect("the main window opens");
        cx.activate(true);
    });
}
