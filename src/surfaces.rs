//! What fills each region of the window, from the theme and the settings.
//! Pure logic, shared by the views and their tests.

use gpui::{Hsla, Rgba};

use crate::theme::Theme;

/// How much darker than the terminals a floating sidebar is, at least.
const CARD_STEP: f32 = 0.045;

/// Terminals under this brightness are nearly black, and a darker card would
/// be a hole: it is lighter than them instead, by less, as light shows more.
const NEARLY_BLACK: f32 = 0.1;
const LIGHTER_STEP: f32 = 8.0 / 255.0;

/// Under this difference with what is below, a row's color does not show.
const VISIBLE_STEP: f32 = 0.025;

/// Under this difference with what is below, the tab with the keyboard is not
/// found at a glance.
const SELECTED_STEP: f32 = 0.07;

/// What an icon needs to be told from its background (WCAG 2, 1.4.11).
const ICON_CONTRAST: f32 = 3.0;

/// The backgrounds of the window's regions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    /// Behind the whole window, the other two painted over it.
    pub window: Option<Rgba>,
    pub sidebar: Rgba,
    /// The terminals, and what is around a floating sidebar.
    pub terminal: Rgba,
}

impl Surfaces {
    /// `opacity` is the settings' say on the whole window: the theme's colors
    /// are then made opaque, and each region gets that opacity once. Without
    /// it, the theme's own translucency stays. A floating sidebar lets through
    /// as much as the terminals around it.
    pub fn new(theme: &Theme, floating: bool, opacity: Option<f32>) -> Surfaces {
        if !floating && opacity.is_none() {
            return Surfaces {
                window: Some(theme.background),
                sidebar: theme.panel_background,
                terminal: theme.terminal_area,
            };
        }
        let terminal = match opacity {
            Some(opacity) => Rgba {
                a: opacity,
                ..theme.terminal.background
            },
            None => theme.terminal_area,
        };
        let sidebar = if floating {
            card(theme)
        } else {
            opaque_panel(theme)
        };
        Surfaces {
            window: None,
            sidebar: Rgba {
                a: terminal.a,
                ..sidebar
            },
            terminal,
        }
    }
}

/// The color of a floating sidebar: the theme's panels', when they are dark
/// enough next to the terminals for the card to stand out, else the terminals'
/// made darker, or lighter when they are nearly black.
fn card(theme: &Theme) -> Rgba {
    let (panel, terminal) = (opaque_panel(theme), theme.terminal.background);
    let brightness = |color: Rgba| (color.r + color.g + color.b) / 3.0;
    if brightness(terminal) - brightness(panel) >= CARD_STEP {
        return panel;
    }
    let step = if brightness(terminal) >= NEARLY_BLACK {
        -CARD_STEP
    } else {
        LIGHTER_STEP
    };
    let shift = |channel: f32| (channel + step).clamp(0.0, 1.0);
    Rgba {
        r: shift(terminal.r),
        g: shift(terminal.g),
        b: shift(terminal.b),
        a: 1.0,
    }
}

/// The largest difference between two colors' channels.
fn difference(a: Rgba, b: Rgba) -> f32 {
    [a.r - b.r, a.g - b.g, a.b - b.b]
        .into_iter()
        .fold(0.0, |largest, step| largest.max(step.abs()))
}

/// The WCAG contrast ratio of two opaque colors, from 1 to 21.
fn contrast(a: Rgba, b: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = |color: Rgba| {
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    };
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// `color` as it is when an icon of it shows on `background`, else the closest
/// lighter or darker shade that does.
pub fn visible_on(color: Rgba, background: Rgba) -> Rgba {
    let (white, black) = (gpui::rgb(0xffffff), gpui::rgb(0x000000));
    let step = if contrast(white, background) > contrast(black, background) {
        0.01
    } else {
        -0.01
    };
    let mut shade = color;
    let mut hsla = Hsla::from(color);
    while contrast(shade, background) < ICON_CONTRAST && (0.0..=1.0).contains(&hsla.l) {
        hsla.l += step;
        shade = hsla.into();
    }
    shade
}

/// The theme's panel color with nothing showing through.
pub fn opaque_panel(theme: &Theme) -> Rgba {
    Rgba {
        a: 1.0,
        ..theme.background
    }
    .blend(theme.panel_background)
}

/// The colors of the sidebar's rows and buttons, over its background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowColors {
    pub hover: Rgba,
    pub active: Rgba,
    pub selected: Rgba,
}

impl RowColors {
    /// The theme's own, made for its panels. A light veil of the text's color
    /// replaces those that would not show on a floating sidebar, and all of them
    /// over a window that `lets_through`: GPUI adds the opacities of what it
    /// paints, and the row would come out solid. The veil also replaces a
    /// selection too faint to be found at a glance, as Catppuccin's is.
    pub fn new(theme: &Theme, floating: bool, lets_through: bool) -> RowColors {
        let card = card(theme);
        let veil = |alpha: f32| Rgba {
            a: alpha,
            ..theme.text
        };
        let pick = |color: Rgba, alpha: f32| {
            let shows = !floating || difference(card, card.blend(color)) >= VISIBLE_STEP;
            if shows && !lets_through {
                color
            } else {
                veil(alpha)
            }
        };
        let below = if floating { card } else { opaque_panel(theme) };
        let selected = if difference(below, below.blend(theme.element_selected)) >= SELECTED_STEP {
            pick(theme.element_selected, 0.135)
        } else {
            veil(0.135)
        };
        RowColors {
            hover: pick(theme.element_hover, 0.075),
            active: pick(theme.element_active, 0.18),
            selected,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn builtin_themes() -> Vec<Theme> {
        Theme::all(Path::new("/nonexistent"))
    }

    #[test]
    fn a_fixed_sidebar_keeps_the_themes_colors() {
        for theme in builtin_themes() {
            assert_eq!(
                Surfaces::new(&theme, false, None),
                Surfaces {
                    window: Some(theme.background),
                    sidebar: theme.panel_background,
                    terminal: theme.terminal.background,
                }
            );
            let rows = RowColors::new(&theme, false, false);
            assert_eq!(rows.hover, theme.element_hover);
            assert_eq!(rows.active, theme.element_active);
        }
    }

    #[test]
    fn the_selected_row_stands_out_in_every_theme() {
        for theme in builtin_themes() {
            for floating in [false, true] {
                let below = if floating {
                    card(&theme)
                } else {
                    opaque_panel(&theme)
                };
                let selected = RowColors::new(&theme, floating, false).selected;
                let step = difference(below, below.blend(selected));
                assert!(step >= SELECTED_STEP, "{} {floating}: {step}", theme.name);
            }
        }
        // A theme whose selection shows keeps it; Catppuccin's barely does.
        let selected = |name: &str| {
            let theme = Theme::builtin(name).unwrap();
            let rows = RowColors::new(&theme, true, false);
            (rows.selected, theme.element_selected)
        };
        let (rows, own) = selected("Ayu Dark");
        assert_eq!(rows, own);
        let (rows, own) = selected("Catppuccin Mocha (Blue Blur+)");
        assert_ne!(rows, own);
    }

    #[test]
    fn a_floating_sidebar_stands_out_in_every_theme() {
        for theme in builtin_themes() {
            let surfaces = Surfaces::new(&theme, true, None);
            assert_eq!(surfaces.window, None, "{}", theme.name);
            assert_eq!(surfaces.terminal, theme.terminal.background);
            assert_eq!(surfaces.sidebar.a, 1.0);
            let step = difference(surfaces.sidebar, surfaces.terminal);
            assert!(step >= LIGHTER_STEP - 0.001, "{}: {step}", theme.name);

            let rows = RowColors::new(&theme, true, false);
            for (color, name) in [(rows.hover, "hover"), (rows.selected, "selected")] {
                let step = difference(surfaces.sidebar, surfaces.sidebar.blend(color));
                assert!(step >= VISIBLE_STEP, "{}: {name} {step}", theme.name);
            }
        }
        // Darker, but for the themes that are nearly black.
        let darker = |name: &str| {
            let surfaces = Surfaces::new(&Theme::builtin(name).unwrap(), true, None);
            surfaces.sidebar.g < surfaces.terminal.g
        };
        assert!(darker("Catppuccin Macchiato (Blue Blur+)"));
        assert!(darker("Catppuccin Latte (Blue Blur+)"));
        assert!(!darker("Vercel Dark"));
        let ayu = Surfaces::new(&Theme::builtin("Ayu Dark").unwrap(), true, None);
        assert!(difference(ayu.sidebar, gpui::rgb(0x15181e)) < 0.002);
    }

    #[test]
    fn a_brand_color_shows_on_every_sidebar() {
        let (purple, coral) = (gpui::rgb(0x4801a0), gpui::rgb(0xff5e3a));
        for theme in builtin_themes() {
            let sidebar = Surfaces::new(&theme, true, None).sidebar;
            for color in [purple, coral, gpui::rgb(0x000000), gpui::rgb(0xffffff)] {
                let shade = visible_on(color, sidebar);
                let ratio = contrast(shade, sidebar);
                assert!(ratio >= ICON_CONTRAST, "{}: {ratio}", theme.name);
            }
        }
        let sidebar = |name: &str| {
            let theme = Theme::builtin(name).unwrap();
            Surfaces::new(&theme, true, None).sidebar
        };
        // Only what does not show changes, and it keeps its hue.
        let (dark, light) = (
            sidebar(Theme::DEFAULT),
            sidebar("Catppuccin Latte (Blue Blur+)"),
        );
        assert_eq!(visible_on(coral, dark), coral);
        assert_eq!(visible_on(purple, light), purple);
        let lighter = Hsla::from(visible_on(purple, dark));
        assert!(lighter.l > Hsla::from(purple).l);
        assert!((lighter.h - Hsla::from(purple).h).abs() < 0.01);
    }

    #[test]
    fn an_opacity_applies_once_to_each_region_of_any_theme() {
        for theme in builtin_themes() {
            let solid = Surfaces::new(&theme, true, Some(1.0));
            let through = Surfaces::new(&theme, true, Some(0.7));
            assert_eq!((solid.window, through.window), (None, None));
            for (solid, through) in [
                (solid.sidebar, through.sidebar),
                (solid.terminal, through.terminal),
            ] {
                assert_eq!((solid.a, through.a), (1.0, 0.7), "{}", theme.name);
                assert_eq!(Rgba { a: 1.0, ..through }, solid);
            }
            // The rows add little to it.
            let rows = RowColors::new(&theme, true, true);
            for color in [rows.hover, rows.active, rows.selected] {
                assert!(color.a > 0.0 && color.a <= 0.2, "{}", theme.name);
            }
        }
    }
}
