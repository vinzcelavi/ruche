//! The GPUI app: one window with the tab sidebar and the terminal area.

mod about;
mod animation;
mod assets;
mod bundle_notifications;
mod claude_pager;
mod claude_switcher;
mod command_palette;
mod commands;
mod dock_tile;
mod draft_editor;
mod drafts;
mod drag;
mod image_tags;
mod keep_awake;
mod link;
mod name_editor;
mod notifications;
mod opacity_slider;
mod pasteboard;
mod picker;
mod pixel_sphere;
mod processes;
mod project_icons;
mod prompt_history;
mod prompt_jump;
mod runs;
mod search_bar;
mod settings_panel;
mod sidebar;
mod sidebar_edge;
mod sidebar_views;
mod tab_card;
mod tab_git;
mod terminal_view;
mod unread;
mod waiting;
mod window_state;
mod workspace;

use std::path::Path;

use gpui::{
    App, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, point, prelude::*, px, size,
};
use workspace::Workspace;

use crate::daemon::DaemonConfig;
use crate::fonts;
use crate::settings::Settings;
use crate::theme::{Appearance, BackgroundAppearance, Theme};

actions!(ruche, [About, Hide, HideOthers, ShowAll, Quit]);

/// macOS's light or dark appearance, in the theme's terms.
fn system_appearance(appearance: WindowAppearance) -> Appearance {
    match appearance {
        WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
    }
}

/// Where extra themes live: `themes/` next to the settings file.
fn themes_dir(settings_path: &Path) -> std::path::PathBuf {
    settings_path.with_file_name("themes")
}

/// How the window is composited: as the theme wants, unless the settings give
/// an opacity, a blur or both.
fn window_background(
    theme: &Theme,
    opacity: Option<f32>,
    blur: Option<bool>,
) -> WindowBackgroundAppearance {
    let opaque = match opacity {
        Some(opacity) => opacity >= 1.0,
        None => theme.background_appearance == BackgroundAppearance::Opaque,
    };
    if opaque {
        WindowBackgroundAppearance::Opaque
    } else if blur.unwrap_or(theme.background_appearance == BackgroundAppearance::Blurred) {
        WindowBackgroundAppearance::Blurred
    } else {
        // What is behind stays sharp.
        WindowBackgroundAppearance::Transparent
    }
}

fn window_options(theme: &Theme, settings: &Settings, state_dir: &Path, cx: &App) -> WindowOptions {
    // As the last run left it, or in the middle of the screen.
    let (window_bounds, display_id) = window_state::restore(state_dir, cx).unwrap_or_else(|| {
        let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
        (WindowBounds::Windowed(bounds), None)
    });
    WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some("Ruche".into()),
            appears_transparent: true,
            // Inside the sidebar, floating or not: GPUI does not move them
            // once the window is open.
            traffic_light_position: Some(point(px(18.0), px(18.0))),
        }),
        window_background: window_background(theme, settings.window.opacity, settings.window.blur),
        window_min_size: Some(size(
            px(window_state::MIN_WIDTH),
            px(window_state::MIN_HEIGHT),
        )),
        ..Default::default()
    }
}

/// Every keyboard shortcut of the app.
fn bind_keys(cx: &mut App) {
    let terminal = Some(terminal_view::KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", workspace::ToggleSettings, None),
        KeyBinding::new("cmd-k", workspace::GoToClaude, None),
        KeyBinding::new("cmd-shift-p", workspace::TogglePalette, None),
        KeyBinding::new("cmd-s", workspace::ToggleSidebar, None),
        KeyBinding::new("cmd-=", workspace::ZoomIn, None),
        KeyBinding::new("cmd-+", workspace::ZoomIn, None),
        KeyBinding::new("cmd--", workspace::ZoomOut, None),
        KeyBinding::new("cmd-0", workspace::ZoomReset, None),
        KeyBinding::new("cmd-t", workspace::NewClaudeTab, None),
        KeyBinding::new("cmd-shift-t", workspace::NewAccountTab, None),
        KeyBinding::new("cmd-alt-t", workspace::NewShellTab, None),
        KeyBinding::new("cmd-n", workspace::NewDraft, None),
        KeyBinding::new("cmd-shift-s", draft_editor::SaveAs, None),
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
        KeyBinding::new("cmd-shift-k", terminal_view::Clear, terminal),
        // From the search bar too, which is not the terminal itself.
        KeyBinding::new("cmd-f", terminal_view::Find, None),
        KeyBinding::new("cmd-g", terminal_view::FindNext, None),
        KeyBinding::new("cmd-shift-g", terminal_view::FindPrevious, None),
        KeyBinding::new("cmd-a", terminal_view::SelectAll, terminal),
    ]);
}

/// Runs the app until it quits.
pub fn run() {
    Application::new()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            if let Err(error) = fonts::register(cx) {
                eprintln!("ruche: cannot register the embedded fonts: {error}");
            }
            let settings = Settings::load();
            let theme = Theme::resolve(
                &settings,
                system_appearance(cx.window_appearance()),
                &themes_dir(&Settings::default_path()),
            );

            cx.on_action(|_: &About, cx| {
                cx.spawn(async move |_| about::show()).detach();
            });
            cx.on_action(|_: &Hide, cx| cx.hide());
            cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
            cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
            cx.on_action(|_: &Quit, cx| cx.quit());
            bind_keys(cx);
            cx.set_menus(vec![
                Menu {
                    name: "Ruche".into(),
                    items: vec![
                        commands::item(About),
                        MenuItem::separator(),
                        commands::item(workspace::ToggleSettings),
                        MenuItem::separator(),
                        commands::item(Hide),
                        commands::item(HideOthers),
                        commands::item(ShowAll),
                        MenuItem::separator(),
                        // The plain quit last, where macOS puts it.
                        commands::item(workspace::QuitAndStopAll),
                        commands::item(Quit),
                    ],
                },
                Menu {
                    name: "File".into(),
                    items: vec![
                        commands::item(workspace::NewClaudeTab),
                        commands::item(workspace::NewAccountTab),
                        commands::item(workspace::NewShellTab),
                        commands::item(workspace::NewDraft),
                        MenuItem::separator(),
                        commands::item(draft_editor::SaveAs),
                        commands::item(workspace::CloseTab),
                        MenuItem::separator(),
                        commands::item(workspace::SplitRight),
                        commands::item(workspace::SplitDown),
                        commands::item(workspace::NextTab),
                        commands::item(workspace::PreviousTab),
                    ],
                },
                Menu {
                    name: "View".into(),
                    items: vec![
                        commands::item(workspace::GoToClaude),
                        commands::item(workspace::TogglePalette),
                        commands::item(workspace::ToggleSidebar),
                        MenuItem::separator(),
                        commands::item(terminal_view::Find),
                        commands::item(terminal_view::FindNext),
                        commands::item(terminal_view::FindPrevious),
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

            let daemon = DaemonConfig::from_env();
            let options = window_options(&theme, &settings, &daemon.state_dir, cx);
            cx.open_window(options, |window, cx| {
                cx.new(|cx| Workspace::new(settings, theme, daemon, window, cx))
            })
            .expect("the main window opens");
            cx.activate(true);
        });
}
