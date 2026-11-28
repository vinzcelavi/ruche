//! The GPUI app: one window with the tab sidebar and the terminal area.

use gpui::{
    App, Application, Bounds, Context, KeyBinding, Menu, MenuItem, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, div, point, prelude::*, px,
    size,
};

use crate::fonts;
use crate::settings::{Settings, ThemeMode};
use crate::theme::{BackgroundAppearance, Theme};

actions!(ruche, [Quit]);

/// Height of the strip left free at the top of the sidebar for the traffic
/// lights; it also serves as the window's drag handle.
const TITLE_BAR_HEIGHT: f32 = 34.0;

/// The window's root view.
struct Workspace {
    settings: Settings,
    theme: Theme,
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let sidebar = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.settings.sidebar.width))
            .h_full()
            .pt(px(TITLE_BAR_HEIGHT))
            .bg(theme.panel_background)
            .border_r_1()
            .border_color(theme.border);
        let main_area = div()
            .id("main-area")
            .flex_1()
            .h_full()
            .bg(theme.terminal.background);

        div()
            .flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(self.settings.ui_font_family.clone())
            .text_size(px(self.settings.ui_font_size))
            .child(sidebar)
            .child(main_area)
    }
}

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

/// Runs the app until it quits.
pub fn run() {
    Application::new().run(|cx: &mut App| {
        if let Err(error) = fonts::register(cx) {
            eprintln!("ruche: cannot register the embedded fonts: {error}");
        }
        let settings = Settings::load();
        let theme = load_theme(&settings);

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus(vec![Menu {
            name: "Ruche".into(),
            items: vec![MenuItem::action("Quit Ruche", Quit)],
        }]);
        // Closing the window quits the app; the sessions live in the daemon.
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = window_options(&theme, cx);
        cx.open_window(options, |_, cx| cx.new(|_| Workspace { settings, theme }))
            .expect("the main window opens");
        cx.activate(true);
    });
}
