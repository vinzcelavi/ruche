//! How much the window lets through: the settings panel's slider, and what
//! the window's compositing becomes.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, MouseButton, MouseDownEvent, Pixels, Stateful, Window, canvas, div,
    prelude::*, px, relative,
};

use super::drag::Drag;
use super::workspace::Workspace;
use crate::settings::MIN_OPACITY;

const TRACK_WIDTH: f32 = 116.0;
const TRACK_HEIGHT: f32 = 4.0;
const KNOB_SIZE: f32 = 14.0;

/// Height of the part that takes the mouse, and room for "100%".
const SLIDER_HEIGHT: f32 = 24.0;
const VALUE_WIDTH: f32 = 40.0;

/// The slider while it is dragged.
pub(super) struct OpacityDrag {
    slider: Bounds<Pixels>,
    opacity: f32,
}

impl OpacityDrag {
    pub(super) fn move_to(&mut self, x: Pixels) {
        self.opacity = opacity_at(x, self.slider);
    }
}

/// The opacity for a pointer at `x`, in whole percents: the knob's middle
/// goes from one half of it inside the slider to the other.
fn opacity_at(x: Pixels, slider: Bounds<Pixels>) -> f32 {
    let start = slider.left() + px(KNOB_SIZE / 2.0);
    let share = ((x - start) / (slider.size.width - px(KNOB_SIZE))).clamp(0.0, 1.0);
    ((MIN_OPACITY + share * (1.0 - MIN_OPACITY)) * 100.0).round() / 100.0
}

impl Workspace {
    /// The window's opacity when the theme is not left in charge of it: the
    /// slider's while it is dragged, else the settings'.
    pub(super) fn window_opacity(&self) -> Option<f32> {
        match &self.drag {
            Some(Drag::Opacity(drag)) => Some(drag.opacity),
            _ => self.settings.window.opacity,
        }
    }

    /// Has the system composite the window as the theme and the settings ask.
    pub(super) fn apply_window_background(&self, window: &Window) {
        window.set_background_appearance(super::window_background(
            &self.theme,
            self.window_opacity(),
            self.settings.window.blur,
        ));
    }

    /// The slider was released: its value goes to the settings file.
    pub(super) fn drop_opacity(
        &mut self,
        drag: OpacityDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.window.opacity != Some(drag.opacity) {
            // Through whole percents, so that the file reads 0.7.
            let opacity = f64::from((drag.opacity * 100.0).round()) / 100.0;
            self.set_setting("window", "opacity", opacity.into(), window, cx);
        }
        self.apply_window_background(window);
    }

    /// The slider and its percentage. `bounds` remembers where the slider is
    /// painted.
    pub(super) fn render_opacity_slider(
        &self,
        bounds: Rc<Cell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = &self.theme;
        let opacity = self
            .window_opacity()
            .unwrap_or(theme.terminal_area.a.clamp(MIN_OPACITY, 1.0));
        let share = (opacity - MIN_OPACITY) / (1.0 - MIN_OPACITY);
        let painted = bounds.clone();
        // The knob's left edge goes over what the knob leaves of the width.
        let before_knob = div().flex_none().h_full().w(relative(share));
        let slider: Stateful<gpui::Div> = div()
            .id("opacity")
            .debug_selector(|| "opacity".to_string())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w(px(TRACK_WIDTH))
            .h(px(SLIDER_HEIGHT))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &MouseDownEvent, window, cx| {
                    let slider = bounds.get();
                    workspace.drag = Some(Drag::Opacity(OpacityDrag {
                        slider,
                        opacity: opacity_at(event.position.x, slider),
                    }));
                    workspace.apply_window_background(window);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                canvas(move |bounds, _, _| painted.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .h(px(TRACK_HEIGHT))
                    .rounded_full()
                    .bg(theme.border),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(KNOB_SIZE / 2.0 + share * (TRACK_WIDTH - KNOB_SIZE)))
                    .h(px(TRACK_HEIGHT))
                    .rounded_full()
                    .bg(theme.text_accent),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(TRACK_WIDTH - KNOB_SIZE))
                    .h(px(KNOB_SIZE))
                    .flex()
                    .child(before_knob)
                    .child(
                        div()
                            .flex_none()
                            .size(px(KNOB_SIZE))
                            .rounded_full()
                            .bg(theme.text),
                    ),
            );
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(slider)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(VALUE_WIDTH))
                    .text_color(theme.text_muted)
                    .child(format!("{:.0}%", opacity * 100.0)),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, WindowBackgroundAppearance, point, size};

    use super::*;
    use crate::app::window_background;
    use crate::app::workspace::test_support::*;
    use crate::settings::Settings;
    use crate::theme::Theme;

    #[test]
    fn the_slider_goes_from_the_minimum_to_opaque() {
        let slider = Bounds::new(point(px(100.0), px(0.0)), size(px(114.0), px(24.0)));
        let at = |x: f32| opacity_at(px(x), slider);
        assert_eq!(at(107.0), MIN_OPACITY);
        assert_eq!(at(0.0), MIN_OPACITY);
        assert_eq!(at(157.0), 0.65);
        assert_eq!(at(207.0), 1.0);
        assert_eq!(at(900.0), 1.0);
    }

    #[test]
    fn the_window_is_composited_as_the_theme_and_the_settings_ask() {
        use WindowBackgroundAppearance::{Blurred, Opaque, Transparent};
        let blurred = Theme::builtin(Theme::DEFAULT).unwrap();
        let opaque = Theme::builtin("One Dark").unwrap();
        // Left alone, the theme decides.
        assert_eq!(window_background(&blurred, None, None), Blurred);
        assert_eq!(window_background(&opaque, None, None), Opaque);
        assert_eq!(window_background(&blurred, None, Some(false)), Transparent);
        assert_eq!(window_background(&opaque, None, Some(true)), Opaque);
        // With an opacity, any theme lets through; blurred or sharp.
        for theme in [&blurred, &opaque] {
            assert_eq!(window_background(theme, Some(0.7), Some(true)), Blurred);
            assert_eq!(
                window_background(theme, Some(0.7), Some(false)),
                Transparent
            );
            assert_eq!(window_background(theme, Some(1.0), Some(true)), Opaque);
        }
        assert_eq!(window_background(&blurred, Some(0.7), None), Blurred);
        assert_eq!(window_background(&opaque, Some(0.7), None), Transparent);
    }

    #[gpui::test]
    fn the_slider_applies_live_and_saves_on_release(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("opacity");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let saved = || std::fs::read_to_string(&config.settings_path).unwrap();
        let before = saved();
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.window_opacity()),
            None
        );
        cx.simulate_keystrokes("cmd-,");
        cx.update(|window, cx| window.draw(cx).clear());
        let slider = cx.debug_bounds("opacity").unwrap();
        let none = Modifiers::none();

        cx.simulate_mouse_down(slider.center(), MouseButton::Left, none);
        // Out of the panel, to the far left.
        for (x, expected) in [(slider.center().x, 0.65), (px(1.0), MIN_OPACITY)] {
            cx.simulate_mouse_move(point(x, px(50.0)), MouseButton::Left, none);
            cx.update(|window, cx| window.draw(cx).clear());
            workspace.read_with(cx, |workspace, _| {
                assert_eq!(workspace.window_opacity(), Some(expected));
                assert_eq!(workspace.surfaces().terminal.a, expected);
                assert_eq!(workspace.surfaces().sidebar.a, expected);
                assert!(workspace.settings_panel.is_some());
            });
            assert_eq!(saved(), before);
        }
        cx.simulate_mouse_move(slider.center(), MouseButton::Left, none);
        cx.simulate_mouse_up(slider.center(), MouseButton::Left, none);
        assert!(saved().contains(r#""opacity": 0.65"#), "{}", saved());
        let opacity = || Settings::load_from(&config.settings_path).window.opacity;
        assert_eq!(opacity(), Some(0.65));

        // The blur switch starts from what the theme does.
        for expected in [false, true] {
            let switch = cx.debug_bounds("blur").unwrap().center();
            cx.simulate_click(switch, none);
            cx.update(|window, cx| window.draw(cx).clear());
            let saved = Settings::load_from(&config.settings_path);
            assert_eq!(saved.window.blur, Some(expected));
            assert_eq!(saved.window.opacity, Some(0.65));
        }
        daemon.shutdown();
    }
}
