//! Zed theme JSON → the handful of colors Ruche draws with.
//!
//! The file format is Zed's (`https://zed.dev/schema/themes/v0.2.0.json`): a
//! family holding several themes, each with a flat `style` map. Only the keys
//! Ruche uses are read; everything else (players, editor) is ignored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::Rgba;
use serde_json::Value;

use crate::protocol::Color;
use crate::settings::{Settings, ThemeMode};

/// The theme families shipped in the binary. Those under `zed/` come from
/// `scripts/vendor-themes.py`.
const BUILTIN_FAMILIES: [&str; 14] = [
    include_str!("../assets/themes/catppuccin-blur.json"),
    include_str!("../assets/themes/noctis-obscuro.json"),
    include_str!("../assets/themes/zed/ayu.json"),
    include_str!("../assets/themes/zed/catppuccin.json"),
    include_str!("../assets/themes/zed/dracula.json"),
    include_str!("../assets/themes/zed/everforest.json"),
    include_str!("../assets/themes/zed/github.json"),
    include_str!("../assets/themes/zed/gruvbox.json"),
    include_str!("../assets/themes/zed/kanagawa.json"),
    include_str!("../assets/themes/zed/nord.json"),
    include_str!("../assets/themes/zed/one.json"),
    include_str!("../assets/themes/zed/rose-pine.json"),
    include_str!("../assets/themes/zed/tokyo-night.json"),
    include_str!("../assets/themes/zed/vercel.json"),
];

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
    /// Opaque, whatever the window lets through: text is drawn in this color,
    /// and popups on it.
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
    /// Background of the text searched for (`search.match_background`).
    pub search_match: Rgba,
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
    /// What fills the terminals' area: their background, translucent when the
    /// theme wants it so.
    pub terminal_area: Rgba,
    /// Of what floats over the rest: menus, the settings panel. Opaque.
    pub elevated_surface: Rgba,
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
    /// The colors of code, by the name of what they color, such as `string`
    /// or `punctuation.bracket`.
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

/// How the theme draws one kind of token.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxStyle {
    pub color: Rgba,
    pub italic: bool,
}

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

impl Theme {
    /// The theme used when the settings name one that does not exist.
    pub const DEFAULT: &str = "Catppuccin Mocha (Blue Blur+)";

    /// How the theme draws a kind of token: its own style for `capture`, or
    /// for the most precise name it has above it, as Zed looks it up
    /// (`punctuation.bracket`, then `punctuation`).
    pub fn syntax_style(&self, capture: &str) -> Option<SyntaxStyle> {
        let mut name = capture;
        loop {
            if let Some(style) = self.syntax.get(name) {
                return Some(*style);
            }
            name = &name[..name.rfind('.')?];
        }
    }

    /// For text more discreet than `text_muted`: the same color, closer to
    /// what it is drawn on, be it light or dark.
    pub fn text_faint(&self) -> Rgba {
        Rgba {
            a: self.text_muted.a * 0.6,
            ..self.text_muted
        }
    }

    /// The theme the settings ask for: the light or dark one, "system"
    /// following `system`. Themes in `themes_dir` come before the built-in
    /// ones, so a file can also replace a built-in theme. An unknown name
    /// falls back to the built-in default, with a word on stderr.
    pub fn resolve(settings: &Settings, system: Appearance, themes_dir: &Path) -> Theme {
        let light = match settings.theme.mode {
            ThemeMode::Light => true,
            ThemeMode::Dark => false,
            ThemeMode::System => system == Appearance::Light,
        };
        let name = if light {
            &settings.theme.light
        } else {
            &settings.theme.dark
        };
        Theme::find(name, themes_dir).unwrap_or_else(|| {
            eprintln!("ruche: theme `{name}` not found; using the default theme");
            Theme::builtin(Theme::DEFAULT).expect("the default theme is built in")
        })
    }

    /// Every theme there is, by name. A file of `themes_dir` hides the
    /// built-in themes it replaces; themes that do not load are left out.
    pub fn all(themes_dir: &Path) -> Vec<Theme> {
        let files = theme_files(themes_dir);
        let families = files
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok());
        let mut themes: Vec<Theme> = Vec::new();
        for json in families.chain(BUILTIN_FAMILIES.map(str::to_string)) {
            let Ok(family) = parse_family(&json) else {
                continue;
            };
            for theme in family
                .iter()
                .filter_map(|theme| Theme::from_json(theme).ok())
            {
                if themes.iter().all(|known| known.name != theme.name) {
                    themes.push(theme);
                }
            }
        }
        themes.sort_by_key(|theme| theme.name.to_lowercase());
        themes
    }

    /// Looks for a theme by name in the files of `themes_dir`, then in the
    /// built-in families.
    fn find(name: &str, themes_dir: &Path) -> Option<Theme> {
        for file in theme_files(themes_dir) {
            let loaded = std::fs::read_to_string(&file)
                .map_err(|error| ThemeError::Invalid(error.to_string()))
                .and_then(|json| Theme::from_family_json(&json, name));
            match loaded {
                Ok(theme) => return Some(theme),
                Err(ThemeError::NotFound) => {}
                Err(error) => eprintln!("ruche: {}: {error}", file.display()),
            }
        }
        Theme::builtin(name).ok()
    }

    /// Loads a built-in theme.
    pub fn builtin(name: &str) -> Result<Theme, ThemeError> {
        BUILTIN_FAMILIES
            .iter()
            .map(|family| Theme::from_family_json(family, name))
            .find(|loaded| *loaded != Err(ThemeError::NotFound))
            .unwrap_or(Err(ThemeError::NotFound))
    }

    /// Picks the theme called `name` in a Zed theme family file.
    pub fn from_family_json(json: &str, name: &str) -> Result<Theme, ThemeError> {
        parse_family(json)?
            .iter()
            .find(|theme| theme["name"] == name)
            .ok_or(ThemeError::NotFound)
            .and_then(Theme::from_json)
    }

    /// Reads one theme of a family.
    ///
    /// Only `background` and `text` are required. Zed themes leave out keys
    /// freely (Zed has its own defaults); each missing key falls back to a
    /// neighbor: panel and title bar to the background, terminal colors to
    /// the editor ones, ANSI colors to the xterm palette, bright and dim
    /// variants to their base color.
    fn from_json(theme: &Value) -> Result<Theme, ThemeError> {
        let name = theme["name"]
            .as_str()
            .ok_or_else(|| ThemeError::Invalid("a theme has no name".to_string()))?;
        let style = &theme["style"];
        // A key that is absent or null is `None`; one that is not a color is
        // an error.
        let optional = |value: &Value, key: &str| -> Result<Option<Rgba>, ThemeError> {
            match value.as_str() {
                None => Ok(None),
                Some(hex) => parse_hex(hex).map(Some).ok_or_else(|| {
                    ThemeError::Invalid(format!("theme `{name}`: `{key}` is not a color: {hex}"))
                }),
            }
        };
        let color = |key: &str| optional(&style[key], key);
        let required = |key: &str| {
            color(key)?
                .ok_or_else(|| ThemeError::Invalid(format!("theme `{name}`: missing `{key}`")))
        };
        let faded = |color: Rgba, alpha: f32| Rgba {
            a: color.a * alpha,
            ..color
        };

        let background = required("background")?;
        let text = required("text")?;
        let text_muted = color("text.muted")?.unwrap_or(text);
        let text_accent = color("text.accent")?.unwrap_or(text);
        let border = color("border")?.unwrap_or(faded(text, 0.15));
        let foreground = color("terminal.foreground")?.unwrap_or(text);
        let terminal_area = color("terminal.background")?.unwrap_or(Rgba {
            a: 1.0,
            ..background
        });
        let terminal_background = Rgba {
            a: 1.0,
            ..terminal_area
        };

        let mut ansi = [Rgba::default(); 16];
        let mut dim_ansi = [Rgba::default(); 8];
        for (index, ansi_name) in ANSI_NAMES.iter().enumerate() {
            let base = color(&format!("terminal.ansi.{ansi_name}"))?
                .unwrap_or(gpui::rgb(XTERM_ANSI[index]));
            ansi[index] = base;
            ansi[index + 8] = match color(&format!("terminal.ansi.bright_{ansi_name}"))? {
                Some(bright) => bright,
                // A theme that sets the base color wants its own shade for
                // the bright one too; otherwise xterm's.
                None if style[format!("terminal.ansi.{ansi_name}")].is_string() => base,
                None => gpui::rgb(XTERM_ANSI[index + 8]),
            };
            dim_ansi[index] =
                color(&format!("terminal.ansi.dim_{ansi_name}"))?.unwrap_or(faded(base, 0.7));
        }
        let warning = color("warning")?.unwrap_or(ansi[3]);
        let player = &style["players"][0];
        // A kind of token whose color cannot be read is left plain, rather
        // than the whole theme refused.
        let syntax = style["syntax"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                let color = value["color"].as_str().and_then(parse_hex)?;
                let italic = value["font_style"] == "italic";
                Some((key.clone(), SyntaxStyle { color, italic }))
            })
            .collect();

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
            background,
            title_bar_background: color("title_bar.background")?.unwrap_or(background),
            panel_background: color("panel.background")?.unwrap_or(background),
            terminal_area,
            elevated_surface: Rgba {
                a: 1.0,
                ..color("elevated_surface.background")?.unwrap_or(terminal_background)
            },
            border,
            border_variant: color("border.variant")?.unwrap_or(border),
            element_hover: color("element.hover")?.unwrap_or(faded(text, 0.08)),
            element_active: color("element.active")?.unwrap_or(faded(text, 0.14)),
            element_selected: color("element.selected")?.unwrap_or(faded(text, 0.11)),
            text,
            text_muted,
            text_accent,
            icon_muted: color("icon.muted")?.unwrap_or(text_muted),
            warning,
            error: color("error")?.unwrap_or(ansi[1]),
            success: color("success")?.unwrap_or(ansi[2]),
            terminal: TerminalColors {
                background: terminal_background,
                foreground,
                dim_foreground: color("terminal.dim_foreground")?.unwrap_or(faded(foreground, 0.7)),
                bright_foreground: color("terminal.bright_foreground")?.unwrap_or(foreground),
                ansi,
                dim_ansi,
                cursor: optional(&player["cursor"], "players[0].cursor")?.unwrap_or(text),
                selection: optional(&player["selection"], "players[0].selection")?
                    .unwrap_or(faded(text_accent, 0.3)),
                search_match: color("search.match_background")?.unwrap_or(faded(warning, 0.3)),
            },
            syntax,
        })
    }
}

/// The `*.json` files of a directory, in name order.
fn theme_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
}

/// The themes of a family file.
fn parse_family(json: &str) -> Result<Vec<Value>, ThemeError> {
    let family = crate::settings::parse_jsonc(json)
        .map_err(|error| ThemeError::Invalid(format!("invalid theme JSON: {error}")))?;
    family["themes"]
        .as_array()
        .cloned()
        .ok_or_else(|| ThemeError::Invalid("no `themes` array".to_string()))
}

/// Why a theme could not be loaded from a family file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    /// The file is fine but holds no theme of that name.
    NotFound,
    Invalid(String),
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeError::NotFound => write!(formatter, "theme not found"),
            ThemeError::Invalid(reason) => write!(formatter, "{reason}"),
        }
    }
}

/// The xterm colors for the 16 ANSI slots, used where a theme sets none.
const XTERM_ANSI: [u32; 16] = [
    0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5, 0x7f7f7f,
    0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
];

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
    fn code_takes_the_syntax_colors_as_zed_looks_them_up() {
        let theme = Theme::builtin("Catppuccin Mocha (Blue Blur+)").unwrap();
        let style = |capture: &str| theme.syntax_style(capture).unwrap();
        assert_eq!(style("string").color, gpui::rgb(0xa6e3a1));
        assert!(style("comment").italic);
        assert!(!style("string").italic);
        // Through the names above it, down to none.
        assert_eq!(style("property.json_key").color, style("property").color);
        assert_eq!(theme.syntax_style("nothing.like.it"), None);
    }

    #[test]
    fn cell_colors_resolve_against_the_theme_and_the_xterm_palette() {
        let colors = Theme::builtin(Theme::DEFAULT).unwrap().terminal;
        assert_eq!(colors.cursor, gpui::rgb(0xf5e0dc));
        assert_eq!(colors.selection, gpui::rgba(0x585b7080));
        assert_eq!(colors.search_match, gpui::rgba(0x94e2d533));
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
        let mut names = Vec::new();
        for theme in BUILTIN_FAMILIES
            .iter()
            .flat_map(|json| parse_family(json).unwrap())
        {
            let loaded = Theme::from_json(&theme).unwrap_or_else(|error| panic!("{error}"));
            // What text is drawn on is opaque.
            for background in [loaded.terminal.background, loaded.elevated_surface] {
                assert_eq!(background.a, 1.0, "{}", loaded.name);
            }
            assert_eq!(Theme::builtin(&loaded.name).unwrap(), loaded);
            names.push(loaded.name);
        }
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count, "two themes have the same name");
        assert_eq!(
            Theme::builtin("Catppuccin Latte (Blue Blur+)")
                .unwrap()
                .appearance,
            Appearance::Light
        );
    }

    #[test]
    fn unknown_theme_and_bad_colors_are_errors() {
        assert_eq!(Theme::builtin("Nope"), Err(ThemeError::NotFound));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("1e1e2e"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
        assert!(matches!(
            Theme::from_family_json("{ nope", "x"),
            Err(ThemeError::Invalid(_))
        ));
        let bad_color = r##"{ "themes": [{ "name": "x", "style": { "background": "#000000", "text": "red" } }] }"##;
        assert!(matches!(
            Theme::from_family_json(bad_color, "x"),
            Err(ThemeError::Invalid(_))
        ));
        let no_text = r##"{ "themes": [{ "name": "x", "style": { "background": "#000000" } }] }"##;
        assert!(matches!(
            Theme::from_family_json(no_text, "x"),
            Err(ThemeError::Invalid(_))
        ));
    }

    /// A theme as sparse as third-party Zed themes can be, with a comment
    /// and a trailing comma as hand-edited files have.
    const SPARSE_FAMILY: &str = r##"{
        // A family with one theme.
        "name": "Sparse",
        "themes": [{
            "name": "Sparse Light",
            "appearance": "light",
            "style": {
                "background": "#fafafaee",
                "text": "#202020",
                "text.accent": "#0055cc",
                "border": null,
                "terminal.ansi.red": "#aa0000",
            },
        }],
    }"##;

    #[test]
    fn missing_keys_fall_back_to_neighbors() {
        let theme = Theme::from_family_json(SPARSE_FAMILY, "Sparse Light").unwrap();
        assert_eq!(theme.appearance, Appearance::Light);
        assert_eq!(theme.background_appearance, BackgroundAppearance::Opaque);
        assert_eq!(theme.panel_background, theme.background);
        assert_eq!(theme.title_bar_background, theme.background);
        assert_eq!(theme.elevated_surface, gpui::rgb(0xfafafa));
        assert_eq!(theme.text_muted, theme.text);
        assert_eq!(
            theme.border,
            Rgba {
                a: 0.15,
                ..theme.text
            }
        );
        // The terminal is opaque even under a translucent window background.
        assert_eq!(theme.terminal.background, gpui::rgb(0xfafafa));
        assert_eq!(theme.terminal.foreground, theme.text);
        assert_eq!(theme.terminal.cursor, theme.text);
        assert_eq!(
            theme.terminal.selection,
            Rgba {
                a: 0.3,
                ..theme.text_accent
            }
        );
        // The one ANSI color set carries to its bright variant; the others
        // are xterm's.
        assert_eq!(theme.terminal.ansi[1], gpui::rgb(0xaa0000));
        assert_eq!(theme.terminal.ansi[9], gpui::rgb(0xaa0000));
        assert_eq!(theme.terminal.ansi[2], gpui::rgb(0x00cd00));
        assert_eq!(theme.terminal.ansi[10], gpui::rgb(0x00ff00));
        assert_eq!(theme.error, theme.terminal.ansi[1]);
        assert!(theme.terminal.dim_ansi[1].a < 1.0);
    }

    fn themes_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("themes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_mode_picks_light_or_dark_and_system_follows_macos() {
        let dir = themes_dir("mode");
        let mut settings = Settings::default();
        let resolve = |settings: &Settings, system| Theme::resolve(settings, system, &dir).name;
        assert_eq!(
            resolve(&settings, Appearance::Light),
            "Catppuccin Mocha (Blue Blur+)"
        );
        settings.theme.mode = ThemeMode::Light;
        assert_eq!(
            resolve(&settings, Appearance::Dark),
            "Catppuccin Latte (Blue Blur+)"
        );
        settings.theme.mode = ThemeMode::System;
        assert_eq!(
            resolve(&settings, Appearance::Dark),
            "Catppuccin Mocha (Blue Blur+)"
        );
        assert_eq!(
            resolve(&settings, Appearance::Light),
            "Catppuccin Latte (Blue Blur+)"
        );
        // A name nobody knows: the default.
        settings.theme.dark = "Nope".to_string();
        assert_eq!(resolve(&settings, Appearance::Dark), Theme::DEFAULT);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn themes_in_the_user_directory_are_found_first() {
        let dir = themes_dir("extra");
        std::fs::write(dir.join("sparse.json"), SPARSE_FAMILY).unwrap();
        std::fs::write(dir.join("broken.json"), "{ not a theme").unwrap();
        std::fs::write(dir.join("notes.txt"), "not even json").unwrap();
        let mut settings = Settings::default();
        settings.theme.mode = ThemeMode::Light;
        settings.theme.light = "Sparse Light".to_string();
        let theme = Theme::resolve(&settings, Appearance::Dark, &dir);
        assert_eq!(
            (theme.name.as_str(), theme.text),
            ("Sparse Light", gpui::rgb(0x202020))
        );

        // It is listed with the built-in ones, in order.
        let names = |dir: &Path| -> Vec<String> {
            Theme::all(dir)
                .into_iter()
                .map(|theme| theme.name)
                .collect()
        };
        let all = names(&dir);
        let position = |name: &str| all.iter().position(|other| other == name).unwrap();
        assert!(position("Ayu Dark") < position("Sparse Light"));
        assert!(position("Sparse Light") < position("Tokyo Night"));

        // A file may replace a built-in theme.
        let replacement = SPARSE_FAMILY.replace("Sparse Light", "Catppuccin Latte (Blue Blur+)");
        std::fs::write(dir.join("a-override.json"), replacement).unwrap();
        settings.theme.light = "Catppuccin Latte (Blue Blur+)".to_string();
        assert_eq!(names(&dir), all);
        assert_eq!(
            Theme::resolve(&settings, Appearance::Dark, &dir).text,
            gpui::rgb(0x202020)
        );
        // A directory that does not exist is just empty.
        let theme = Theme::resolve(&settings, Appearance::Dark, &dir.join("missing"));
        assert_ne!(theme.text, gpui::rgb(0x202020));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
