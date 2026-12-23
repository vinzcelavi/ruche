//! The settings panel: picks the theme, with the app itself as the preview.
//! Everything goes through `settings.json`, as if the user had edited it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Corner, Deferred, FocusHandle, KeyDownEvent, MouseDownEvent, Pixels,
    PromptLevel, Rgba, ScrollHandle, SharedString, Stateful, Window, anchored, deferred, div,
    point, prelude::*, px, size,
};

use serde_json::Value;

use super::sidebar::{BOTTOM_BAR_PADDING, LABEL_SCALE, ROW_HEIGHT};
use super::workspace::Workspace;
use crate::settings::{self, ThemeMode};
use crate::theme::{Appearance, BackgroundAppearance, Theme};

const PANEL_WIDTH: f32 = 300.0;

/// Between the panel and the edges of the terminal area.
const PANEL_MARGIN: f32 = 8.0;

/// Tallest the list of themes gets, and what the rest of the panel needs
/// when the window is too low for that.
const LIST_HEIGHT: f32 = 400.0;
const PANEL_CHROME: f32 = 120.0 + OPTIONS_HEIGHT;

/// The options under the themes: a row each (floating, compact, opacity,
/// blur, keep awake), with some room around.
const OPTION_ROW_HEIGHT: f32 = 32.0;
const OPTIONS_PADDING: f32 = 6.0;
const OPTIONS_HEIGHT: f32 = 5.0 * OPTION_ROW_HEIGHT + 2.0 * OPTIONS_PADDING;

/// A switch, and the knob that slides in it.
const SWITCH_WIDTH: f32 = 34.0;
const SWITCH_HEIGHT: f32 = 20.0;
const KNOB_SIZE: f32 = 16.0;

const THEME_ROW_HEIGHT: f32 = 36.0;

const MODES: [(ThemeMode, &str, &str); 3] = [
    (ThemeMode::Dark, "dark", "Dark"),
    (ThemeMode::Light, "light", "Light"),
    (ThemeMode::System, "system", "System"),
];

/// What the panel holds while it is open.
pub(super) struct SettingsPanel {
    /// Read when the panel opens.
    themes: Vec<Theme>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    /// Where the opacity slider was last painted.
    slider: Rc<Cell<Bounds<Pixels>>>,
}

/// How tall the list of themes may be in this window.
fn list_height(window: &Window) -> f32 {
    (f32::from(window.viewport_size().height) - PANEL_CHROME).clamp(0.0, LIST_HEIGHT)
}

impl Workspace {
    /// `cmd-,` and the gear: opens the panel, or closes it.
    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_panel.is_some() {
            self.close_settings(window, cx);
            return;
        }
        let panel = SettingsPanel {
            themes: Theme::all(&super::themes_dir(&self.daemon.settings_path)),
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            slider: Rc::default(),
        };
        window.focus(&panel.focus_handle);
        self.settings_panel = Some(panel);
        self.center_theme(window);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_panel = None;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// The themes to choose from: the dark or the light ones, whichever the
    /// app shows at the moment.
    fn offered_themes(&self, window: &Window) -> Vec<&Theme> {
        let appearance = self.shown_appearance(window);
        self.settings_panel
            .iter()
            .flat_map(|panel| &panel.themes)
            .filter(|theme| theme.appearance == appearance)
            .collect()
    }

    fn shown_appearance(&self, window: &Window) -> Appearance {
        match self.settings.theme.mode {
            ThemeMode::Dark => Appearance::Dark,
            ThemeMode::Light => Appearance::Light,
            ThemeMode::System => super::system_appearance(window.appearance()),
        }
    }

    /// Where the current theme is in the list.
    fn theme_index(&self, window: &Window) -> Option<usize> {
        self.offered_themes(window)
            .iter()
            .position(|theme| theme.name == self.theme.name)
    }

    /// Puts the current theme in the middle of a list that just appeared.
    /// `scroll_to_item` does nothing there: it needs the list to have been
    /// drawn once. GPUI keeps the offset within the list.
    fn center_theme(&self, window: &Window) {
        if let (Some(panel), Some(index)) = (&self.settings_panel, self.theme_index(window)) {
            let middle = (index as f32 + 0.5) * THEME_ROW_HEIGHT;
            let offset = list_height(window) / 2.0 - middle;
            panel.scroll.set_offset(point(px(0.0), px(offset)));
        }
    }

    /// Writes `section.key` in the settings file, then applies the file.
    pub(super) fn set_setting(
        &mut self,
        section: &str,
        key: &str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.daemon.settings_path.clone();
        if let Err(error) = settings::save_setting(&path, section, key, &value) {
            // Nothing to choose: the answer does not matter.
            drop(window.prompt(
                PromptLevel::Warning,
                "The settings could not be saved",
                Some(&format!("{}: {error}", path.display())),
                &["OK"],
                cx,
            ));
            return;
        }
        self.reload_settings(window, cx);
    }

    fn pick_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = match self.shown_appearance(window) {
            Appearance::Dark => "dark",
            Appearance::Light => "light",
        };
        self.set_setting("theme", key, name.into(), window, cx);
    }

    /// Up and down go through the themes, escape and enter close.
    fn on_settings_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            "escape" | "enter" => {
                self.close_settings(window, cx);
                return;
            }
            _ => return,
        };
        let themes = self.offered_themes(window);
        let current = themes
            .iter()
            .position(|theme| theme.name == self.theme.name);
        let next = current.map_or(Some(0), |index| index.checked_add_signed(step));
        let name = next
            .and_then(|index| themes.get(index))
            .map(|theme| theme.name.clone());
        if let Some(name) = name {
            self.pick_theme(&name, window, cx);
            if let (Some(panel), Some(index)) = (&self.settings_panel, self.theme_index(window)) {
                panel.scroll.scroll_to_item(index);
            }
        }
    }

    pub(super) fn render_settings_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let panel = self.settings_panel.as_ref()?;
        let theme = &self.theme;
        let viewport = window.viewport_size();

        let modes = MODES.map(|(mode, value, label)| {
            let chosen = self.settings.theme.mode == mode;
            div()
                .id(value)
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .map(|button| match chosen {
                    true => button.bg(theme.element_selected),
                    false => button
                        .text_color(theme.text_muted)
                        .hover(|style| style.bg(theme.element_hover)),
                })
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.set_setting("theme", "mode", value.into(), window, cx);
                    workspace.center_theme(window);
                }))
                .child(label)
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .p(px(8.0))
            .child(
                div()
                    .pl(px(4.0))
                    .text_color(theme.text_muted)
                    .child("Theme"),
            )
            .child(div().flex().gap(px(2.0)).children(modes));

        let rows: Vec<_> = self
            .offered_themes(window)
            .into_iter()
            .map(|offered| self.render_theme_row(offered, cx))
            .collect();
        let list = div()
            .id("themes")
            .flex()
            .flex_col()
            .max_h(px(list_height(window)))
            .px(px(8.0))
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .children(rows);

        let blur = self
            .settings
            .window
            .blur
            .unwrap_or(theme.background_appearance == BackgroundAppearance::Blurred);
        let options = div()
            .flex()
            .flex_col()
            .flex_none()
            .px(px(12.0))
            .py(px(OPTIONS_PADDING))
            .border_t_1()
            .border_color(theme.border)
            .child(self.switch_row(
                "Floating sidebar",
                ("sidebar", "floating"),
                self.settings.sidebar.floating,
                cx,
            ))
            .child(self.switch_row(
                "Compact sidebar",
                ("sidebar", "compact"),
                self.settings.sidebar.compact,
                cx,
            ))
            .child(
                self.option_row("Opacity")
                    .child(self.render_opacity_slider(panel.slider.clone(), cx)),
            )
            .child(self.switch_row("Blur", ("window", "blur"), blur, cx))
            // Not in the settings file: macOS holds it.
            .child(
                self.option_row("Keep awake, lid closed").child(
                    self.switch("keep-awake", self.sleep_disabled)
                        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_sleep(cx))),
                ),
            );

        let open_file = div()
            .id("open-settings-file")
            .flex_none()
            .m(px(8.0))
            .px(px(4.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(|style| style.bg(theme.element_hover).text_color(theme.text))
            .on_click(cx.listener(|workspace, _, window, cx| {
                workspace.close_settings(window, cx);
                workspace.edit_settings_in_draft(window, cx);
            }))
            .child("Open settings.json");

        let panel = div()
            .id("settings-panel")
            .occlude()
            .track_focus(&panel.focus_handle)
            .on_key_down(cx.listener(Self::on_settings_key))
            .on_mouse_down_out(
                cx.listener(|workspace, event: &MouseDownEvent, window, cx| {
                    // The gear closes the panel by itself.
                    if !workspace.is_over_gear(event.position, window) {
                        workspace.close_settings(window, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .w(px(PANEL_WIDTH))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_lg()
            .text_color(theme.text)
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .child(header)
            .child(list)
            .child(options)
            .child(open_file);
        // Next to the sidebar, which shows the theme too; at the window's
        // edge without it.
        let corner = point(
            self.sidebar_right(window) + px(PANEL_MARGIN),
            viewport.height - px(PANEL_MARGIN),
        );
        Some(
            deferred(
                anchored()
                    .position(corner)
                    .anchor(Corner::BottomLeft)
                    .child(panel),
            )
            .with_priority(1),
        )
    }

    /// A line of the panel for one option: its name, then its control.
    fn option_row(&self, label: &'static str) -> gpui::Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(OPTION_ROW_HEIGHT))
            .child(label)
    }

    /// A yes or no option, under `section` and `key` in the settings file.
    fn switch_row(
        &self,
        label: &'static str,
        (section, key): (&'static str, &'static str),
        on: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let switch = self
            .switch(key, on)
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.set_setting(section, key, (!on).into(), window, cx);
            }));
        self.option_row(label).child(switch)
    }

    /// A switch alone; what a click does is up to the caller.
    pub(super) fn switch(&self, id: &'static str, on: bool) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let (track, knob) = match on {
            true => (theme.text_accent, theme.elevated_surface),
            false => (theme.border, theme.text_muted),
        };
        div()
            .id(id)
            .debug_selector(|| id.to_string())
            .flex()
            .flex_none()
            .items_center()
            .when(on, |track| track.justify_end())
            .w(px(SWITCH_WIDTH))
            .h(px(SWITCH_HEIGHT))
            .px(px((SWITCH_HEIGHT - KNOB_SIZE) / 2.0))
            .rounded_full()
            .bg(track)
            .cursor_pointer()
            .child(div().size(px(KNOB_SIZE)).rounded_full().bg(knob))
    }

    /// Whether a window position is on the gear, at the right end of the
    /// sidebar's bottom bar.
    fn is_over_gear(&self, position: gpui::Point<gpui::Pixels>, window: &Window) -> bool {
        if !self.is_sidebar_shown() {
            return false;
        }
        let corner = self.sidebar_bounds(window).bottom_right()
            - point(px(BOTTOM_BAR_PADDING), px(BOTTOM_BAR_PADDING));
        let button = size(px(ROW_HEIGHT), px(ROW_HEIGHT));
        Bounds::new(corner - point(button.width, button.height), button).contains(&position)
    }

    /// A theme of the list: a miniature terminal in its colors, its name.
    fn render_theme_row(&self, offered: &Theme, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let name: SharedString = offered.name.clone().into();
        let dot = |color: Rgba| div().size(px(5.0)).rounded_full().bg(color);
        let colors = &offered.terminal;
        let swatch = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(3.0))
            .w(px(44.0))
            .h(px(22.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(theme.border)
            .bg(colors.background)
            .child(dot(colors.foreground))
            .children([1, 2, 4].map(|index| dot(colors.ansi[index])));
        div()
            .id(name.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .h(px(THEME_ROW_HEIGHT))
            .px(px(6.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .map(|row| match offered.name == theme.name {
                true => row.bg(theme.element_selected),
                false => row.hover(|style| style.bg(theme.element_hover)),
            })
            .on_click(cx.listener({
                let name = name.clone();
                move |workspace, _, window, cx| workspace.pick_theme(&name, window, cx)
            }))
            .child(swatch)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(name),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::app::workspace::test_support::*;
    use crate::settings::Settings;

    fn theme_name(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
        workspace.read_with(cx, |workspace, _| workspace.theme.name.clone())
    }

    fn is_open(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| window.draw(cx).clear());
        workspace.read_with(cx, |workspace, _| workspace.settings_panel.is_some())
    }

    #[gpui::test]
    fn the_arrows_go_through_the_themes_and_the_file_follows(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("settings-panel");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        assert_eq!(theme_name(&workspace, cx), Theme::DEFAULT);

        cx.simulate_keystrokes("cmd-,");
        assert!(is_open(&workspace, cx));
        cx.simulate_keystrokes("down");
        assert_eq!(theme_name(&workspace, cx), "Dracula");
        cx.simulate_keystrokes("up up");
        assert_eq!(theme_name(&workspace, cx), "Catppuccin Mocha");
        // The file says the same, and keeps the rest.
        let saved = Settings::load_from(&config.settings_path);
        assert_eq!(saved.theme.dark, "Catppuccin Mocha");
        assert_eq!(saved.new_tab.command, "echo fake claude; false");

        // The light mode has its own theme and its own list.
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.set_setting("theme", "mode", "light".into(), window, cx);
            assert_eq!(workspace.theme.name, "Catppuccin Latte (Blue Blur+)");
            let offered = workspace.offered_themes(window);
            assert!(
                offered
                    .iter()
                    .all(|theme| theme.appearance == Appearance::Light)
            );
            workspace.pick_theme("One Light", window, cx);
        });
        let saved = Settings::load_from(&config.settings_path);
        assert_eq!(saved.theme.light, "One Light");
        assert_eq!(saved.theme.dark, "Catppuccin Mocha");

        // Closing gives the keyboard back to the terminal.
        cx.simulate_keystrokes("escape");
        assert!(!is_open(&workspace, cx));
        cx.simulate_input("echo back-$((2+3))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("back-5")
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_gear_opens_and_closes_the_panel(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("gear");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let height = cx.update(|window, _| window.viewport_size().height);
        let gear = |cx: &mut VisualTestContext| {
            let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
            let inset = px(BOTTOM_BAR_PADDING + ROW_HEIGHT / 2.0);
            sidebar.bottom_right() - point(inset, inset)
        };
        // A floating sidebar or not, the gear is where it is drawn.
        for floating in [false, true] {
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.set_setting("sidebar", "floating", floating.into(), window, cx);
            });
            cx.update(|window, cx| window.draw(cx).clear());
            let gear = gear(cx);
            cx.simulate_click(gear, Modifiers::none());
            assert!(is_open(&workspace, cx));
            cx.simulate_click(gear, Modifiers::none());
            assert!(!is_open(&workspace, cx));
        }

        // So does a click anywhere else; one inside does not.
        let gear = gear(cx);
        cx.simulate_click(gear, Modifiers::none());
        assert!(is_open(&workspace, cx));
        let sidebar_right = cx.update(|window, cx| workspace.read(cx).sidebar_right(window));
        // On the last theme of the list.
        let above_options = height - px(80.0 + OPTIONS_HEIGHT);
        let inside = point(sidebar_right + px(PANEL_MARGIN + 20.0), above_options);
        cx.simulate_click(inside, Modifiers::none());
        assert!(is_open(&workspace, cx));
        assert_ne!(theme_name(&workspace, cx), Theme::DEFAULT);
        cx.simulate_click(point(px(900.0), px(100.0)), Modifiers::none());
        assert!(!is_open(&workspace, cx));

        // Without the sidebar, the panel sits at the window's edge, where the
        // gear no longer is.
        cx.simulate_keystrokes("cmd-s cmd-,");
        assert!(is_open(&workspace, cx));
        let inside = point(px(PANEL_MARGIN + 20.0), above_options);
        cx.simulate_click(inside, Modifiers::none());
        assert!(is_open(&workspace, cx));
        cx.simulate_click(
            point(px(PANEL_MARGIN + PANEL_WIDTH + 20.0), above_options),
            Modifiers::none(),
        );
        assert!(!is_open(&workspace, cx));
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_floating_switch_applies_at_once(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("settings-floating");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let left = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| f32::from(workspace.read(cx).sidebar_bounds(window).left()))
        };
        assert_eq!(left(cx), super::super::sidebar::CARD_MARGIN);
        cx.simulate_keystrokes("cmd-,");
        assert!(is_open(&workspace, cx));
        for floating in [false, true] {
            let switch = cx.debug_bounds("floating").unwrap().center();
            cx.simulate_click(switch, Modifiers::none());
            assert!(is_open(&workspace, cx));
            assert_eq!(left(cx) > 0.0, floating);
            let saved = Settings::load_from(&config.settings_path);
            assert_eq!(saved.sidebar.floating, floating);
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_panel_opens_on_the_current_theme(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("settings-scroll");
        settings::save_setting(
            &config.settings_path,
            "theme",
            "dark",
            &"Tokyo Night".into(),
        )
        .unwrap();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.reload_settings(window, cx);
        });
        cx.simulate_keystrokes("cmd-,");
        assert!(is_open(&workspace, cx));
        let is_in_view = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear();
                let workspace = workspace.read(cx);
                let index = workspace.theme_index(window).unwrap();
                let scroll = &workspace.settings_panel.as_ref().unwrap().scroll;
                let row = scroll.bounds_for_item(index).unwrap();
                let top = row.top() + scroll.offset().y;
                top >= scroll.bounds().top() && top + row.size.height <= scroll.bounds().bottom()
            })
        };
        assert!(is_in_view(cx));
        // It stays in view through the arrows.
        for _ in 0..30 {
            cx.simulate_keystrokes("up");
        }
        assert_eq!(theme_name(&workspace, cx), "Ayu Dark");
        assert!(is_in_view(cx));
        daemon.shutdown();
    }
}
