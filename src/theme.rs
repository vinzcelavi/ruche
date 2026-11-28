//! Zed theme JSON → the handful of colors Ruche draws with.
//!
//! The file format is Zed's (`https://zed.dev/schema/themes/v0.2.0.json`): a
//! family holding several themes, each with a flat `style` map. Only the keys
//! Ruche uses are read; everything else (syntax, players, editor) is ignored.

use gpui::Rgba;
use serde_json::Value;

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
