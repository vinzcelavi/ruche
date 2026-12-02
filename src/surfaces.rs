//! What fills each region of the window, from the theme and the settings.
//! Pure logic, shared by the views and their tests.

use gpui::Rgba;

use crate::theme::Theme;

/// How much lighter than the terminals a floating sidebar is.
const CARD_STEP: f32 = 0.045;

/// Under this difference with what is below, a row's color does not show.
const VISIBLE_STEP: f32 = 0.025;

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
    pub fn new(theme: &Theme, floating: bool) -> Surfaces {
        let terminal = theme.terminal.background;
        if floating {
            Surfaces {
                window: None,
                sidebar: notch_lighter(terminal),
                terminal,
            }
        } else {
            Surfaces {
                window: Some(theme.background),
                sidebar: theme.panel_background,
                terminal,
            }
        }
    }
}

/// The colors of the sidebar's rows and buttons, over its background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowColors {
    pub hover: Rgba,
    pub active: Rgba,
    pub selected: Rgba,
}

impl RowColors {
    /// The theme's own, made for its panels. Over a floating sidebar, which
    /// is not one of the theme's colors, those that would not show are
    /// replaced by a veil of the text's color.
    pub fn new(theme: &Theme, floating: bool) -> RowColors {
        let sidebar = Rgba {
            a: 1.0,
            ..Surfaces::new(theme, floating).sidebar
        };
        let visible = |color: Rgba, alpha: f32| {
            if !floating || difference(sidebar, sidebar.blend(color)) >= VISIBLE_STEP {
                color
            } else {
                Rgba {
                    a: alpha,
                    ..theme.text
                }
            }
        };
        RowColors {
            hover: visible(theme.element_hover, 0.05),
            active: visible(theme.element_active, 0.12),
            selected: visible(theme.element_selected, 0.09),
        }
    }
}

/// A little lighter; a little darker when there is no room above.
fn notch_lighter(color: Rgba) -> Rgba {
    let room = 1.0 - (color.r + color.g + color.b) / 3.0;
    let step = if room >= CARD_STEP {
        CARD_STEP
    } else {
        -CARD_STEP
    };
    let shift = |channel: f32| (channel + step).clamp(0.0, 1.0);
    Rgba {
        r: shift(color.r),
        g: shift(color.g),
        b: shift(color.b),
        a: color.a,
    }
}

/// The largest difference between two colors' channels.
fn difference(a: Rgba, b: Rgba) -> f32 {
    [a.r - b.r, a.g - b.g, a.b - b.b]
        .into_iter()
        .fold(0.0, |largest, step| largest.max(step.abs()))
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
                Surfaces::new(&theme, false),
                Surfaces {
                    window: Some(theme.background),
                    sidebar: theme.panel_background,
                    terminal: theme.terminal.background,
                }
            );
            let rows = RowColors::new(&theme, false);
            assert_eq!(rows.selected, theme.element_selected);
        }
    }

    #[test]
    fn a_floating_sidebar_stands_out_in_every_theme() {
        for theme in builtin_themes() {
            let surfaces = Surfaces::new(&theme, true);
            assert_eq!(surfaces.window, None, "{}", theme.name);
            assert_eq!(surfaces.terminal, theme.terminal.background);
            assert_eq!(surfaces.sidebar.a, surfaces.terminal.a);
            let step = difference(surfaces.sidebar, surfaces.terminal);
            assert!(step >= CARD_STEP - 0.001, "{}: {step}", theme.name);

            let rows = RowColors::new(&theme, true);
            for (color, name) in [(rows.hover, "hover"), (rows.selected, "selected")] {
                let step = difference(surfaces.sidebar, surfaces.sidebar.blend(color));
                assert!(step >= VISIBLE_STEP, "{}: {name} {step}", theme.name);
            }
        }
        // Lighter on a dark theme, darker only where white is too close.
        let lighter = |name: &str| {
            let surfaces = Surfaces::new(&Theme::builtin(name).unwrap(), true);
            surfaces.sidebar.g > surfaces.terminal.g
        };
        assert!(lighter(Theme::DEFAULT));
        assert!(lighter("Catppuccin Latte (Blue Blur+)"));
        assert!(!lighter("Vercel Light"));
    }
}
