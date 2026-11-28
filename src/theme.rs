//! Zed theme JSON → the handful of colors Ruche draws with.
//!
//! The file format is Zed's (`https://zed.dev/schema/themes/v0.2.0.json`): a
//! family holding several themes, each with a flat `style` map. Only the keys
//! Ruche uses are read; everything else (syntax, players, editor) is ignored.

use gpui::Rgba;
use serde_json::Value;

use crate::protocol::Color;
use crate::settings::{Settings, ThemeMode};

/// The theme family shipped in the binary.
pub const BUILTIN_FAMILY: &str = include_str!("../assets/themes/catppuccin-blur.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

/// `background.appearance`: how the window background is composited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundAppearance {
    Opaque,
    Transparent,
    Blurred,
}

/// Colors of the terminal grid (`terminal.*`).
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalColors {
    pub background: Rgba,
    pub foreground: Rgba,
    pub dim_foreground: Rgba,
    pub bright_foreground: Rgba,
    /// The 16 ANSI colors: 0-7 normal, 8-15 bright.
    pub ansi: [Rgba; 16],
    /// Dim variants of the 8 normal colors.
    pub dim_ansi: [Rgba; 8],
    /// The cursor (`players[0].cursor`).
    pub cursor: Rgba,
    /// Background of selected text (`players[0].selection`).
    pub selection: Rgba,
}

impl TerminalColors {
    /// The actual color of a cell color sent by the daemon.
    pub fn resolve(&self, color: Color) -> Rgba {
        match color {
            Color::Foreground => self.foreground,
            Color::Background => self.background,
            Color::Rgb(r, g, b) => rgb8(r, g, b),
            Color::Indexed(index) => match index {
                0..16 => self.ansi[index as usize],
                // The 6x6x6 color cube.
                16..232 => {
                    let index = index - 16;
                    let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
                    rgb8(level(index / 36), level(index / 6 % 6), level(index % 6))
                }
                // The 24-step gray ramp.
                232.. => {
                    let gray = 8 + 10 * (index - 232);
                    rgb8(gray, gray, gray)
                }
            },
        }
    }

    /// The dimmed version of a foreground color.
    pub fn resolve_dim(&self, color: Color) -> Rgba {
        match color {
            Color::Foreground => self.dim_foreground,
            Color::Indexed(index @ 0..8) => self.dim_ansi[index as usize],
            other => {
                let color = self.resolve(other);
                Rgba {
                    a: color.a * 0.7,
                    ..color
                }
            }
        }
    }
}

fn rgb8(r: u8, g: u8, b: u8) -> Rgba {
    gpui::rgb(u32::from_be_bytes([0, r, g, b]))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub appearance: Appearance,
    pub background_appearance: BackgroundAppearance,
    pub background: Rgba,
    pub title_bar_background: Rgba,
    pub panel_background: Rgba,
    pub border: Rgba,
    pub border_variant: Rgba,
    pub element_hover: Rgba,
    pub element_active: Rgba,
    pub element_selected: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_accent: Rgba,
    pub icon_muted: Rgba,
    pub warning: Rgba,
    pub error: Rgba,
    pub success: Rgba,
    pub terminal: TerminalColors,
}

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

impl Theme {
    /// The theme used when the settings name one that does not exist.
    pub const DEFAULT: &str = "Catppuccin Mocha (Blue Blur+)";

    /// The theme the settings ask for. An unknown name falls back to the
    /// built-in default, with a word on stderr.
    pub fn for_settings(settings: &Settings) -> Theme {
        // "system" follows the macOS appearance from M7's second item on;
        // dark until then.
        let name = match settings.theme.mode {
            ThemeMode::Light => &settings.theme.light,
            ThemeMode::Dark | ThemeMode::System => &settings.theme.dark,
        };
        Theme::builtin(name).unwrap_or_else(|error| {
            eprintln!("ruche: {error}; using the default theme");
            Theme::builtin(Theme::DEFAULT).expect("the default theme is built in")
        })
    }

    /// Loads a theme of the built-in family.
    pub fn builtin(name: &str) -> Result<Theme, String> {
        Theme::from_family_json(BUILTIN_FAMILY, name)
    }

    /// Picks the theme called `name` in a Zed theme family file.
    pub fn from_family_json(json: &str, name: &str) -> Result<Theme, String> {
        let family: Value =
            serde_json::from_str(json).map_err(|error| format!("invalid theme JSON: {error}"))?;
        let theme = family["themes"]
            .as_array()
            .ok_or("theme family has no `themes` array")?
            .iter()
            .find(|theme| theme["name"] == name)
            .ok_or_else(|| format!("theme `{name}` not found"))?;
        let style = &theme["style"];
        let color = |key: &str| -> Result<Rgba, String> {
            let hex = style[key]
                .as_str()
                .ok_or_else(|| format!("theme `{name}`: missing `{key}`"))?;
            parse_hex(hex).ok_or_else(|| format!("theme `{name}`: `{key}` is not a color: {hex}"))
        };

        let player_color = |key: &str| -> Result<Rgba, String> {
            let hex = style["players"][0][key]
                .as_str()
                .ok_or_else(|| format!("theme `{name}`: missing `players[0].{key}`"))?;
            parse_hex(hex)
                .ok_or_else(|| format!("theme `{name}`: `players[0].{key}` is not a color: {hex}"))
        };

        let mut ansi = [Rgba::default(); 16];
        let mut dim_ansi = [Rgba::default(); 8];
        for (index, ansi_name) in ANSI_NAMES.iter().enumerate() {
            ansi[index] = color(&format!("terminal.ansi.{ansi_name}"))?;
            ansi[index + 8] = color(&format!("terminal.ansi.bright_{ansi_name}"))?;
            dim_ansi[index] = color(&format!("terminal.ansi.dim_{ansi_name}"))?;
        }

        Ok(Theme {
            name: name.to_string(),
            appearance: match theme["appearance"].as_str() {
                Some("light") => Appearance::Light,
                _ => Appearance::Dark,
            },
            background_appearance: match style["background.appearance"].as_str() {
                Some("blurred") => BackgroundAppearance::Blurred,
                Some("transparent") => BackgroundAppearance::Transparent,
                _ => BackgroundAppearance::Opaque,
            },
            background: color("background")?,
            title_bar_background: color("title_bar.background")?,
            panel_background: color("panel.background")?,
            border: color("border")?,
            border_variant: color("border.variant")?,
            element_hover: color("element.hover")?,
            element_active: color("element.active")?,
            element_selected: color("element.selected")?,
            text: color("text")?,
            text_muted: color("text.muted")?,
            text_accent: color("text.accent")?,
            icon_muted: color("icon.muted")?,
            warning: color("warning")?,
            error: color("error")?,
            success: color("success")?,
            terminal: TerminalColors {
                background: color("terminal.background")?,
                foreground: color("terminal.foreground")?,
                dim_foreground: color("terminal.dim_foreground")?,
                bright_foreground: color("terminal.bright_foreground")?,
                ansi,
                dim_ansi,
                cursor: player_color("cursor")?,
                selection: player_color("selection")?,
            },
        })
    }
}

/// Parses `#rrggbb` or `#rrggbbaa`.
fn parse_hex(hex: &str) -> Option<Rgba> {
    let digits = hex.strip_prefix('#')?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(gpui::rgb(value)),
        8 => Some(gpui::rgba(value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mocha_terminal_background_and_blur() {
        let theme = Theme::builtin("Catppuccin Mocha (Blue Blur+)").unwrap();
        assert_eq!(theme.terminal.background, gpui::rgb(0x1e1e2e));
        assert_eq!(theme.background_appearance, BackgroundAppearance::Blurred);
        assert_eq!(theme.appearance, Appearance::Dark);
        assert_eq!(theme.background, gpui::rgba(0x1e1e2edd));
        assert_eq!(theme.terminal.ansi[1], gpui::rgb(0xf38ba8));
        assert_eq!(theme.terminal.ansi[15], gpui::rgb(0xa6adc8));
    }

    #[test]
    fn cell_colors_resolve_against_the_theme_and_the_xterm_palette() {
        let colors = Theme::builtin(Theme::DEFAULT).unwrap().terminal;
        assert_eq!(colors.cursor, gpui::rgb(0xf5e0dc));
        assert_eq!(colors.selection, gpui::rgba(0x585b7080));
        assert_eq!(colors.resolve(Color::Foreground), gpui::rgb(0xcdd6f4));
        assert_eq!(colors.resolve(Color::Background), gpui::rgb(0x1e1e2e));
        assert_eq!(colors.resolve(Color::Indexed(4)), gpui::rgb(0x89b4fa));
        assert_eq!(colors.resolve(Color::Indexed(12)), gpui::rgb(0x89b4fa));
        assert_eq!(colors.resolve(Color::Rgb(1, 2, 3)), gpui::rgb(0x010203));
        // Cube corners, one mid value, and both ends of the gray ramp.
        assert_eq!(colors.resolve(Color::Indexed(16)), gpui::rgb(0x000000));
        assert_eq!(colors.resolve(Color::Indexed(231)), gpui::rgb(0xffffff));
        assert_eq!(colors.resolve(Color::Indexed(208)), gpui::rgb(0xff8700));
        assert_eq!(colors.resolve(Color::Indexed(232)), gpui::rgb(0x080808));
        assert_eq!(colors.resolve(Color::Indexed(255)), gpui::rgb(0xeeeeee));
        assert_eq!(colors.resolve_dim(Color::Foreground), gpui::rgb(0x7f849c));
        assert_eq!(colors.resolve_dim(Color::Indexed(1)), colors.dim_ansi[1]);
        assert!(colors.resolve_dim(Color::Rgb(255, 0, 0)).a < 1.0);
    }

    #[test]
    fn every_builtin_theme_loads() {
        let family: Value = serde_json::from_str(BUILTIN_FAMILY).unwrap();
        for theme in family["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            Theme::builtin(name).unwrap_or_else(|error| panic!("{error}"));
        }
        assert_eq!(
            Theme::builtin("Catppuccin Latte (Blue Blur+)")
                .unwrap()
                .appearance,
            Appearance::Light
        );
    }

    #[test]
    fn unknown_theme_and_bad_colors_are_errors() {
        assert!(Theme::builtin("Nope").is_err());
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("1e1e2e"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }
}
