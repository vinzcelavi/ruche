//! The left panel: one row per session, and the button that opens a new one.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, BorderStyle, Bounds, ClickEvent, ContentMask, Context,
    DragMoveEvent, FontWeight, HighlightStyle, Hsla, MouseButton, MouseDownEvent, Pixels, Point,
    Rgba, SharedString, Stateful, StyledText, TextRun, Window, anchored, canvas, deferred, div,
    fill, font, img, linear_color_stop, linear_gradient, point, prelude::*, px, quad, relative,
    rgb, size, svg,
};

use super::About;
use super::animation;
use super::assets;
use super::drafts::{Draft, is_draft};
use super::pixel_sphere;
use super::processes::{SHIMMER_CYCLE, band_light};
use super::project_icons::PROJECT_ICON_SIZE;
use super::runs::Run;
use super::tab_card::{CARD_GAP, SLIDE_PAUSE, SLIDE_SPEED, slid};
use super::tab_git::{Author, TabGit};
use super::workspace::Workspace;
use crate::checklist::PointState;
use crate::groups::{Project, Section};
use crate::protocol::{ClaudeState, SessionId, SessionInfo, SessionKind};
use crate::settings::WaitingAnimation;
use crate::surfaces::{RowColors, Surfaces, visible_on};
use crate::theme::{Appearance, Theme};

/// Height of the strip left free above the terminals, where the system moves
/// the window on a drag. Without the sidebar, the traffic lights are there.
pub(super) const TITLE_BAR_HEIGHT: f32 = 34.0;

/// Where the sidebar's list starts, from the window's top: below the traffic
/// lights.
pub(super) const HEADER_HEIGHT: f32 = 40.0;

/// A floating sidebar: its distance to the window's edges, and the radius of
/// its corners, which follow the window's at that distance.
pub(super) const CARD_MARGIN: f32 = 8.0;
pub(super) const CARD_RADIUS: f32 = WINDOW_RADIUS - CARD_MARGIN;

/// Radius of the window's corners, as macOS cuts them (measured on macOS 27).
const WINDOW_RADIUS: f32 = 16.0;

/// Thickness of the frame painted around a translucent card. Enough for the
/// frame's own rounded corners to stay out of sight.
const CARD_FRAME: f32 = 32.0;

/// Height of a project row and of the bottom bar's buttons.
pub(super) const ROW_HEIGHT: f32 = 32.0;

/// Corner radius of a tab: generously rounded.
const TAB_RADIUS: f32 = 10.0;

/// Side of the icons in the bottom bar, and of the one that closes a tab.
const BOTTOM_ICON_SIZE: f32 = 18.0;
const CLOSE_ICON_SIZE: f32 = 12.0;

/// Panel labels are a notch smaller than the UI font size, as in Zed.
pub(super) const LABEL_SCALE: f32 = 0.875;

/// Around the buttons of the bottom bar.
pub(super) const BOTTOM_BAR_PADDING: f32 = 8.0;

/// The bottom bar floats over the end of the list, which fades out under it
/// over that height, its own included.
const BOTTOM_BAR_HEIGHT: f32 = ROW_HEIGHT + 2.0 * BOTTOM_BAR_PADDING;
const BOTTOM_FADE_HEIGHT: f32 = BOTTOM_BAR_HEIGHT + 24.0;

/// Over the buttons, a line of the text's color, that faint at its middle and
/// gone at its ends.
const BOTTOM_LINE_ALPHA: f32 = 0.15;

/// Between the bottom bar's buttons, the app's mark: the bee of its icon, its
/// wings outlined in a light theme, and its name, in the sections' color. The
/// bee's side, the gap, the name's size relative to the UI font size, and how
/// much of the whole shows.
const BRAND_BEE_SIZE: f32 = 16.0;
const BRAND_GAP: f32 = 6.0;
const BRAND_SCALE: f32 = 0.8125;
const BRAND_OPACITY: f32 = 0.85;

/// Room left and right of the mark, for the background of its hover.
const BRAND_PADDING_X: f32 = 8.0;

/// Height of a section's label ("PINNED", "PROJECTS", "TABS", "DRAFTS"), and the
/// part of it that keeps the label away from the section above.
pub(super) const SECTION_HEIGHT: f32 = 38.0;
const SECTION_GAP: f32 = 10.0;

/// Section labels are smaller than the tabs, relative to the UI font size.
const SECTION_SCALE: f32 = 0.6875;

/// And a notch more discreet than the title of a hidden tab.
const SECTION_ALPHA: f32 = 0.8;

/// Side of the icon of the small buttons: a project's plus and the one that
/// adds a project.
const SMALL_ICON_SIZE: f32 = 14.0;

/// Between two rows of the list.
pub(super) const ROW_GAP: f32 = 2.0;

/// How far a project's tabs are from the left of the list.
const PROJECT_INDENT: f32 = 12.0;

/// The line that shows where a dragged tab will land: its thickness, and the
/// side of the ring at its start.
const DROP_LINE_WIDTH: f32 = 2.0;
const DROP_RING_SIZE: f32 = 8.0;

/// How much of a dragged row's ghost shows.
const GHOST_OPACITY: f32 = 0.75;

/// What a context menu of the sidebar is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MenuTarget {
    Tab(SessionId),
    /// By path.
    Project(String),
}

/// Where a tab's session is with respect to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabState {
    /// In the pane that has the keyboard.
    Focused,
    /// In another pane.
    OnScreen,
    Hidden,
}

/// A row of a block of the list: a section's label, a project, a tab or a
/// draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockRow {
    /// "PINNED", "TABS" or "DRAFTS".
    Label(&'static str),
    /// "PROJECTS", with the button that adds a project.
    Projects,
    /// The project's own row, at the top of its block.
    Project,
    /// A tab, at `index` among the tabs of the sidebar.
    Tab {
        id: SessionId,
        index: usize,
        state: TabState,
    },
    Draft {
        id: SessionId,
        state: TabState,
    },
}

impl BlockRow {
    /// Which view draws the row, when it has one of its own.
    fn key(&self, section: &Section) -> Option<RowKey> {
        match (self, section) {
            (BlockRow::Project, Section::Project(path)) => Some(RowKey::Project(path.clone())),
            (BlockRow::Tab { id, .. } | BlockRow::Draft { id, .. }, _) => Some(RowKey::Tab(*id)),
            _ => None,
        }
    }
}

/// A row of the list drawn as a view of its own: a tab's or a draft's, by
/// its id, or a project's, by its path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    Tab(SessionId),
    Project(String),
}

/// Names the hover group of a tab row: hovering the row reveals its close
/// button.
const TAB_GROUP: &str = "tab";

/// The same for a project row and its plus button.
const PROJECT_GROUP: &str = "project";

/// The zone around a project's plus button: hovering it lights the button.
const PLUS_GROUP: &str = "plus";

/// Line height of a tab's title, relative to its size.
const LINE_HEIGHT: f32 = 1.35;

/// Space above and below a tab's title.
const TAB_PADDING_Y: f32 = 6.5;

/// Sides: between the list and the panel's edges, and inside a tab.
const LIST_PADDING_X: f32 = 8.0;
const TAB_PADDING_X: f32 = 10.0;

/// Between the status icon and the text.
const ICON_GAP: f32 = 8.0;

/// The fill of a tab whose Claude works through a checklist, as far as it
/// went: how strong it is where it starts, at its front, and its front's edge.
const RUN_FILL_START: f32 = 0.04;
const RUN_FILL_FRONT: f32 = 0.18;
const RUN_FILL_EDGE: f32 = 0.45;

/// The count of a run's points beside the title, relative to the UI font size.
const RUN_COUNT_SCALE: f32 = 0.625;

/// Width over which a text too long for its tab fades out.
const FADE_WIDTH: f32 = 24.0;

/// The close button, and the room it takes at the right of a hovered tab.
const CLOSE_BUTTON_SIZE: f32 = 20.0;
const CLOSE_ROOM: f32 = CLOSE_BUTTON_SIZE + 4.0;

/// Glyphs Claude Code puts before its terminal title: a half circle turning
/// while it works, a star at rest. The sidebar draws its own status icon
/// instead, and never shows them, whatever the tab.
const CLAUDE_TITLE_GLYPHS: [&str; 3] = ["◐ ", "◑ ", "✳ "];

/// What a title of Claude Code's starts with: its glyphs, or `>` / `*` in a
/// mode of its own, which only mean Claude in a Claude tab.
const CLAUDE_TITLE_PREFIXES: [&str; 5] = ["◐ ", "◑ ", "✳ ", "> ", "* "];

/// Those it shows while it works.
const WORKING_TITLE_PREFIXES: [&str; 2] = ["◐ ", "◑ "];

/// The one it shows once it rests or waits on the user.
const RESTING_TITLE_PREFIX: &str = "✳ ";

/// Whether a tab shows the same `after` as `before`: nothing changed but the
/// glyph that turns before Claude's title while it works, which no tab shows.
pub(super) fn turned_alike(before: &SessionInfo, after: &SessionInfo) -> bool {
    let turning = |session: &SessionInfo| {
        WORKING_TITLE_PREFIXES
            .iter()
            .find_map(|prefix| session.title.strip_prefix(prefix))
            .map(str::to_string)
    };
    let still = |session: &SessionInfo| SessionInfo {
        title: String::new(),
        ..session.clone()
    };
    before == after
        || turning(before).is_some_and(|title| turning(after) == Some(title))
            && still(before) == still(after)
}

/// Height of a tab row for a UI font size: a line and some room.
pub(super) fn tab_height(ui_font_size: f32) -> f32 {
    (ui_font_size * LABEL_SCALE * LINE_HEIGHT + 2.0 * TAB_PADDING_Y).round()
}

/// The branch under a tab's title: its size against the UI font, the room
/// above it, and its icon.
const BRANCH_SCALE: f32 = 0.6875;
const BRANCH_GAP: f32 = 1.0;
const BRANCH_ICON_SIZE: f32 = 12.0;
const BRANCH_ICON_GAP: f32 = 5.0;

/// The dot of a tab whose Claude finished while the user was elsewhere, in
/// the honey of Ruche's bee (`assets/icon/bee.svg`), and the room it takes at
/// the end of the title.
const UNREAD_COLOR: u32 = 0xf09a39;
const UNREAD_DOT_SIZE: f32 = 7.0;
const UNREAD_ROOM: f32 = UNREAD_DOT_SIZE + ICON_GAP;

pub(super) fn unread_dot() -> gpui::Div {
    div()
        .flex_none()
        .size(px(UNREAD_DOT_SIZE))
        .rounded_full()
        .bg(rgb(UNREAD_COLOR))
}

/// What tells the row that has the keyboard: a run fills the background of its
/// tab, only the outline is left. It goes around the row, which must be
/// positioned, in the gap that sets it apart from the others.
const FOCUS_RING_WIDTH: f32 = ROW_GAP;

fn focus_ring(color: Rgba) -> gpui::Div {
    div()
        .debug_selector(|| "focus-ring".to_string())
        .absolute()
        .inset(px(-FOCUS_RING_WIDTH))
        .rounded(px(TAB_RADIUS + FOCUS_RING_WIDTH))
        .border(px(FOCUS_RING_WIDTH))
        .border_color(color)
}

/// The picture of the last commit's author, as a badge on the tab's icon: its
/// side, and the ring of the row's color that sets it off the icon.
const AUTHOR_SIZE: f32 = 11.0;
const AUTHOR_RING: f32 = 1.5;

/// Height of a tab row that shows its branch under its title.
pub(super) fn tall_tab_height(ui_font_size: f32) -> f32 {
    let title = ui_font_size * LABEL_SCALE * LINE_HEIGHT;
    let branch = ui_font_size * BRANCH_SCALE * LINE_HEIGHT;
    (title + BRANCH_GAP + branch + 2.0 * TAB_PADDING_Y).round()
}

/// The title to show, without what Claude Code prefixes it with: its glyphs
/// in any tab, as Claude may be started by hand in a terminal tab, and its
/// other prefixes in a Claude tab.
pub(super) fn display_title(session: &SessionInfo) -> &str {
    let prefixes: &[&str] = match session.kind {
        SessionKind::Claude => &CLAUDE_TITLE_PREFIXES,
        _ => &CLAUDE_TITLE_GLYPHS,
    };
    prefixes
        .iter()
        .find_map(|prefix| session.title.strip_prefix(prefix))
        .unwrap_or(&session.title)
}

/// Whether Claude is in a tab. It leaves a plain shell behind when it ends;
/// only its hooks, or the title it sets, tell that it is there. In a terminal
/// tab, where Claude may be started by hand, it is there while the shell's
/// `process` is Claude Code's, or anything under a title with its glyphs:
/// the name the user gave the tab hides the title, and a title the shell
/// never resets outlives Claude.
pub(super) fn has_claude(session: &SessionInfo, process: Option<&str>) -> bool {
    let titled = |prefixes: &[&str]| {
        prefixes
            .iter()
            .any(|prefix| session.title.starts_with(prefix))
    };
    session.exited.is_none()
        && match session.kind {
            SessionKind::Claude => session.claude_state.is_some() || titled(&CLAUDE_TITLE_PREFIXES),
            _ => process.is_some_and(|process| {
                super::processes::is_claude(process) || titled(&CLAUDE_TITLE_GLYPHS)
            }),
        }
}

/// What Claude is doing in a tab: what its hooks said, unless its title shows
/// it at work, or at rest. A Claude started by hand in the tab, or with another
/// configuration, has no hooks of Ruche's; the title is there all the same. And
/// no hook tells when the user interrupts Claude. A terminal tab's title only
/// counts while its shell `runs` something, as in `has_claude`.
pub(super) fn claude_state(session: &SessionInfo, runs: bool) -> Option<ClaudeState> {
    let is_claude = session.kind == SessionKind::Claude || runs;
    let works = is_claude
        && WORKING_TITLE_PREFIXES
            .iter()
            .any(|prefix| session.title.starts_with(prefix));
    let rests = is_claude && session.title.starts_with(RESTING_TITLE_PREFIX);
    match session.claude_state {
        Some(ClaudeState::Waiting) => Some(ClaudeState::Waiting),
        _ if works => Some(ClaudeState::Working),
        Some(ClaudeState::Working) if rests => Some(ClaudeState::Done),
        state => state,
    }
}

/// A directory as it is shown: the home directory is `~`.
pub(super) fn short_path(cwd: &str, home: &str) -> String {
    match cwd.strip_prefix(home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => cwd.to_string(),
    }
}

/// How much a glyph centered at `x` fades when the text has `available`
/// width: nothing before the fade, fully gone at the edge.
fn fade_at(x: f32, available: f32) -> f32 {
    ((x - (available - FADE_WIDTH)) / FADE_WIDTH).clamp(0.0, 1.0)
}

/// `text` on one line, its end fading out when it is wider than
/// `available`. The glyphs themselves fade, so the effect holds over the
/// translucent backgrounds of the blurred themes.
fn fading_text(
    text: SharedString,
    family: SharedString,
    size: Pixels,
    available: f32,
    window: &mut Window,
) -> StyledText {
    let run = TextRun {
        len: text.len(),
        font: font(family),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let layout = window.text_system().layout_line(&text, size, &[run], None);
    if f32::from(layout.width) <= available {
        return StyledText::new(text);
    }
    let highlights: Vec<_> = text
        .char_indices()
        .filter_map(|(start, c)| {
            let end = start + c.len_utf8();
            let middle = f32::from(layout.x_for_index(start) + layout.x_for_index(end)) / 2.0;
            let fade = fade_at(middle, available);
            (fade > 0.0).then(|| {
                let style = HighlightStyle {
                    fade_out: Some(fade),
                    ..HighlightStyle::default()
                };
                (start..end, style)
            })
        })
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

/// How much of its color the title where Claude works keeps out of the band
/// of light, and how wide that band is, against the title's width.
const SHIMMER_DIM: f32 = 0.45;
const SHIMMER_TITLE_BAND: f32 = 0.4;
const SHIMMER_MIN_BAND: f32 = 40.0;

/// How lit a glyph whose middle is at `x` is, in a title `width` wide, at
/// `progress` of a cycle: 1 at the middle of a band that crosses the title
/// from left to right, 0 out of it.
fn shimmer_light(x: f32, width: f32, progress: f32) -> f32 {
    let band = (width * SHIMMER_TITLE_BAND).max(SHIMMER_MIN_BAND);
    let middle = -band / 2.0 + progress * (width + band);
    (1.0 - (x - middle).abs() / (band / 2.0)).clamp(0.0, 1.0)
}

/// How a glyph of a working title is drawn, `lit` by the band and faded out
/// by `fade` at the end of a long title. GPUI lays a highlight's color over
/// the text's, so a translucent one would change nothing: the color is set
/// whole, and dimmed by fading it out.
fn shimmer_style(color: Rgba, lit: f32, fade: f32) -> HighlightStyle {
    let kept = (1.0 - fade) * (SHIMMER_DIM + (1.0 - SHIMMER_DIM) * lit);
    HighlightStyle {
        color: Some(color.into()),
        fade_out: Some(1.0 - kept),
        ..HighlightStyle::default()
    }
}

/// How far a run went, as the tab's background: a fill from the left, in
/// `color`, stronger toward its front. None before the first point is done.
fn run_fill(run: &Run, color: Rgba) -> Option<gpui::Div> {
    let done = run.count(PointState::Done);
    if done == 0 {
        return None;
    }
    let fraction = done as f32 / run.points.len() as f32;
    let faded = |alpha: f32| Rgba { a: alpha, ..color };
    let fill = div()
        .debug_selector(|| "run-fill".to_string())
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(relative(fraction))
        .rounded_l(px(TAB_RADIUS))
        .bg(linear_gradient(
            90.0,
            linear_color_stop(faded(RUN_FILL_START), 0.0),
            linear_color_stop(faded(RUN_FILL_FRONT), 1.0),
        ));
    Some(if fraction < 1.0 {
        fill.border_r_1().border_color(faded(RUN_FILL_EDGE))
    } else {
        fill.rounded_r(px(TAB_RADIUS))
    })
}

/// What a plus button opens: Claude, or a shell with alt, as `cmd-alt-t`.
fn clicked_kind(event: &ClickEvent) -> SessionKind {
    if event.modifiers().alt {
        SessionKind::Shell
    } else {
        SessionKind::Claude
    }
}

/// The icon of a plus button, or the one that tells it opens a shell.
fn new_tab_icon(shell: bool) -> &'static str {
    if shell {
        assets::TERMINAL
    } else {
        assets::PLUS
    }
}

/// Claude's own orange, for a Claude at work whose account has no color.
const CLAUDE_COLOR: u32 = 0xd97757;

/// The status color: `working`, the account's, while Claude works, the warning
/// color when it waits for the user, gray otherwise.
fn status_color(theme: &Theme, state: Option<ClaudeState>, working: Rgba) -> Rgba {
    match state {
        Some(ClaudeState::Working) => working,
        Some(ClaudeState::Waiting) => theme.warning,
        Some(ClaudeState::Done) | None => theme.icon_muted,
    }
}

/// Room kept for a tab's icon, so that the titles beside them line up.
const ICON_WIDTH: f32 = 16.0;

/// Side of the sphere of a tab where Claude is, in that room: on a Retina
/// screen, its pixels and the room between them fall on whole pixels. And
/// of a draft's pencil.
const SPHERE_SIZE: f32 = 12.0;
const PENCIL_SIZE: f32 = 12.0;

/// How far toward white a pixel of a Claude at work goes as it lights up:
/// less on a light theme, where white would not show.
const FLASH_DARK: f32 = 0.85;
const FLASH_LIGHT: f32 = 0.45;

/// A terminal's icon, in that room too: `>_` in pixels on the grid of a
/// sphere, 5 by 5, so that it is no bigger and its pixels line up with those
/// of the spheres above and below. Row by row from the top, `#` lit, `@`
/// white, as the shine of a sphere at its top left.
const PROMPT: [&str; 5] = ["@....", ".#...", "..#..", ".#...", "#.###"];

/// `color` as a sphere's pixels take it, `white` of the way to white, its
/// alpha left out.
fn sphere_color(color: Rgba, white: f32) -> u32 {
    let channel = |value: f32| {
        let whitened = value + (1.0 - value) * white;
        (whitened.clamp(0.0, 1.0) * 255.0).round() as u32
    };
    channel(color.r) << 16 | channel(color.g) << 8 | channel(color.b)
}

/// How far toward white a pixel goes as it lights up, on a theme of that
/// `appearance`.
fn flash(appearance: Appearance) -> f32 {
    match appearance {
        Appearance::Light => FLASH_LIGHT,
        Appearance::Dark => FLASH_DARK,
    }
}

/// Paints pixels from the top left of `bounds`, each its square (left, top,
/// side) and its color, at `alpha`. On whole pixels of the screen, for sharp
/// ones.
fn paint_pixels(
    bounds: Bounds<Pixels>,
    pixels: impl IntoIterator<Item = ((f64, f64, f64), u32)>,
    alpha: f32,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let snap = |value: Pixels| px((f32::from(value) * scale).round() / scale);
    let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
    for ((left, top, side), color) in pixels {
        let square = Bounds::new(
            origin + point(px(left as f32), px(top as f32)),
            size(px(side as f32), px(side as f32)),
        );
        window.paint_quad(fill(
            square,
            Rgba {
                a: alpha,
                ..rgb(color)
            },
        ));
    }
}

/// Paints the sphere of tab `id` at the top left of `bounds`, in `color`.
/// While its Claude works, `time` seconds into its sparkle, its pixels
/// light up toward `bright`.
fn paint_sphere(
    bounds: Bounds<Pixels>,
    id: SessionId,
    color: Rgba,
    sparkle: Option<(u32, f64)>,
    window: &mut Window,
) {
    let dark = sphere_color(color, 0.0);
    let pixels = pixel_sphere::pixels()
        .into_iter()
        .enumerate()
        .map(|(index, pixel)| {
            let lit = match sparkle {
                Some((bright, time)) => {
                    let light = pixel_sphere::pixel_light(id as usize, index, time);
                    pixel_sphere::working_pixel(dark, bright, light, pixel)
                }
                None => pixel_sphere::lit(dark, pixel),
            };
            (pixel.square(f64::from(SPHERE_SIZE)), lit)
        });
    paint_pixels(bounds, pixels, color.a, window);
}

/// The lit pixels of `PROMPT`: their squares, and how far across the prompt
/// their middles are, from 0 to 1.
fn prompt_pixels() -> impl Iterator<Item = ((f64, f64, f64), f32, bool)> {
    let (width, _) = prompt_size();
    PROMPT.iter().enumerate().flat_map(move |(row, line)| {
        line.chars()
            .enumerate()
            .filter(|(_, pixel)| *pixel != '.')
            .map(move |(column, pixel)| {
                let square = pixel_sphere::square(column, row, f64::from(SPHERE_SIZE));
                let (left, _, side) = square;
                let across = ((left + side / 2.0) / f64::from(width)) as f32;
                (square, across, pixel == '@')
            })
    })
}

/// The width and height of `PROMPT`.
fn prompt_size() -> (f32, f32) {
    let (columns, rows) = (PROMPT[0].len(), PROMPT.len());
    let (left, top, side) = pixel_sphere::square(columns - 1, rows - 1, f64::from(SPHERE_SIZE));
    ((left + side) as f32, (top + side) as f32)
}

/// Paints `PROMPT` at the top left of `bounds`, in `color`. While the shell
/// runs something, at `progress` of a cycle, a band of light sweeps it
/// toward `bright`.
fn paint_prompt(
    bounds: Bounds<Pixels>,
    color: Rgba,
    sweep: Option<(u32, f32)>,
    window: &mut Window,
) {
    paint_pixels(bounds, prompt_colors(color, sweep), color.a, window);
}

/// Each pixel of `PROMPT` and its color, as `paint_prompt` paints them. The
/// white one stays so, band or not.
fn prompt_colors(color: Rgba, sweep: Option<(u32, f32)>) -> Vec<((f64, f64, f64), u32)> {
    let dark = sphere_color(color, 0.0);
    let white = sphere_color(color, pixel_sphere::SHINE);
    let pixels = prompt_pixels().map(|(square, across, shines)| {
        let lit = match sweep {
            _ if shines => white,
            Some((bright, progress)) => {
                pixel_sphere::mix(dark, bright, band_light(progress, across))
            }
            None => dark,
        };
        (square, lit)
    });
    pixels.collect()
}

/// The icon at the left of a tab where Claude is: a sphere of pixels in
/// `color`, as in the Dock, whose pixels light up and fade back while it
/// works, and which shakes when it `wiggles`, or keeps still otherwise.
fn status_icon(
    id: SessionId,
    state: Option<ClaudeState>,
    color: Rgba,
    appearance: Appearance,
    wiggles: bool,
) -> AnyElement {
    let slot = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(ICON_WIDTH));
    let sphere = move |sparkle: Option<(u32, f64)>| {
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| paint_sphere(bounds, id, color, sparkle, window),
        )
        .size(px(SPHERE_SIZE))
    };
    if state != Some(ClaudeState::Working) {
        let still = div().flex_none().child(sphere(None));
        if wiggles {
            return slot
                .child(super::waiting::shaking(still.relative()))
                .into_any_element();
        }
        return slot.child(still).into_any_element();
    }
    let bright = sphere_color(color, flash(appearance));
    slot.child(sphere(Some((bright, animation::now()))))
        .into_any_element()
}

/// What to call a project: its folder's name, or the path when several
/// projects share that name.
fn project_label(projects: &[Project], project: &Project) -> String {
    let same_name = |other: &&Project| other.name() == project.name();
    if projects.iter().filter(same_name).count() > 1 {
        let home = crate::paths::home_dir().display().to_string();
        return short_path(&project.path, &home);
    }
    project.name().to_string()
}

/// What a row shows before its buttons: its icon and its title, side by
/// side, which shake together when the row calls for the user.
fn row_content() -> gpui::Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(ICON_GAP))
}

/// `content`, shaking or not. Only what a row shows shakes, never the row:
/// wrapped in an animation, the row would move in the tree of elements, and
/// a click pressed before the move and released after would be lost.
fn shaken(shakes: bool, content: gpui::Div) -> AnyElement {
    match shakes {
        true => super::waiting::shaking(content.relative()).into_any_element(),
        false => content.into_any_element(),
    }
}

/// What a collapsed project shows of its tabs: one that waits for the user
/// first, then one that works.
fn project_state(states: impl Iterator<Item = ClaudeState>) -> Option<ClaudeState> {
    states
        .filter(|state| *state != ClaudeState::Done)
        .max_by_key(|state| *state == ClaudeState::Waiting)
}

/// A tab being dragged to another place in the list.
struct DraggedTab {
    id: SessionId,
    /// Where the tab was in the sidebar when the drag started.
    index: usize,
    ghost: DragGhost,
}

/// A project being dragged to another place among the projects.
struct DraggedProject {
    path: String,
    /// Its rank among the projects when the drag started.
    index: usize,
    ghost: DragGhost,
}

/// What a dragged tab or project is over: another one, by its index among
/// the tabs of the sidebar or among the projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropTarget {
    Tab(usize),
    Project(usize),
}

/// Where a tab or a project dragged over another one will land: before or
/// after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DropLine {
    target: DropTarget,
    after: bool,
}

impl DropLine {
    /// What is dragged, from `from`, takes the place of `target`: after it
    /// going down, before it going up. Over itself it stays.
    fn new(from: usize, target: DropTarget) -> Option<DropLine> {
        let (DropTarget::Tab(over) | DropTarget::Project(over)) = target;
        (from != over).then_some(DropLine {
            target,
            after: from < over,
        })
    }
}

/// What follows the pointer during those drags: a see-through copy of the
/// row, at its size, the title where the row has it.
#[derive(Clone)]
struct DragGhost {
    title: SharedString,
    width: f32,
    height: f32,
    /// From the ghost's left edge to its title.
    title_x: f32,
    font_family: SharedString,
    font_size: f32,
    text_color: Rgba,
    background: Rgba,
}

impl Render for DragGhost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Drawn apart from the sidebar: it inherits none of its text style.
        let available = self.width - self.title_x - TAB_PADDING_X;
        let title = fading_text(
            self.title.clone(),
            self.font_family.clone(),
            px(self.font_size),
            available,
            window,
        );
        div()
            .flex()
            .items_center()
            .w(px(self.width))
            .h(px(self.height))
            .pl(px(self.title_x))
            .pr(px(TAB_PADDING_X))
            .rounded(px(TAB_RADIUS))
            .bg(self.background)
            .opacity(GHOST_OPACITY)
            .font_family(self.font_family.clone())
            .text_size(px(self.font_size))
            .line_height(px(self.font_size * LINE_HEIGHT))
            .text_color(self.text_color)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(title),
            )
    }
}

/// Fills the window's left side, up to the right edge of a floating sidebar,
/// and the sidebar itself. Every pixel is painted once, so that translucent
/// colors do not add up: around a translucent card, the fill is a frame, the
/// border of a larger card.
fn paint_card(bounds: Bounds<Pixels>, surfaces: Surfaces, window: &mut Window) {
    let card = Bounds::new(
        bounds.origin + point(px(CARD_MARGIN), px(CARD_MARGIN)),
        bounds.size - size(px(CARD_MARGIN), px(2.0 * CARD_MARGIN)),
    );
    let around = surfaces.terminal;
    if around.a >= 1.0 {
        window.paint_quad(fill(bounds, around));
    } else {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(quad(
                card.dilate(px(CARD_FRAME)),
                px(CARD_RADIUS + CARD_FRAME),
                Rgba { a: 0.0, ..around },
                px(CARD_FRAME),
                around,
                BorderStyle::Solid,
            ));
        });
    }
    window.paint_quad(fill(card, surfaces.sidebar).corner_radii(px(CARD_RADIUS)));
}

impl Workspace {
    /// The space between the window's edges and the sidebar.
    fn sidebar_margin(&self) -> f32 {
        if self.settings.sidebar.floating {
            CARD_MARGIN
        } else {
            0.0
        }
    }

    /// Where the sidebar is in the window when it is shown.
    pub(super) fn sidebar_bounds(&self, window: &Window) -> Bounds<Pixels> {
        let margin = px(self.sidebar_margin());
        Bounds::new(
            point(margin, margin),
            size(
                px(self.sidebar_width()),
                window.viewport_size().height - margin * 2.0,
            ),
        )
    }

    /// What fills the window's regions.
    pub(super) fn surfaces(&self) -> Surfaces {
        Surfaces::new(
            &self.theme,
            self.settings.sidebar.floating,
            self.window_opacity(),
        )
    }

    fn row_colors(&self) -> RowColors {
        RowColors::new(
            &self.theme,
            self.settings.sidebar.floating,
            self.window_opacity().is_some_and(|opacity| opacity < 1.0),
        )
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let surfaces = self.surfaces();
        let margin = self.sidebar_margin();
        let floating = self.settings.sidebar.floating;
        let rows = self.render_blocks(cx);
        let tabs = div()
            .id("tabs")
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .px(px(LIST_PADDING_X))
            .overflow_y_scroll()
            // Dropped below the last tab: goes to the end.
            .on_drop(cx.listener(|workspace, dragged: &DraggedTab, _, cx| {
                workspace.move_tab(dragged.id, usize::MAX, cx);
            }))
            .children(rows)
            // Scrolled to the end, the last tab rests above the bar's fade.
            .child(div().flex_none().h(px(BOTTOM_FADE_HEIGHT)));
        // Always there, unlike a project's: alt changes its icon under the
        // pointer only, not each time the keyboard uses alt.
        let new_tab = self
            .bottom_button(
                "new-tab",
                new_tab_icon(self.alt_held && self.new_tab_hovered),
            )
            .on_hover(cx.listener(|workspace, hovered, _, cx| {
                workspace.new_tab_hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|workspace, event: &ClickEvent, _, cx| {
                workspace.new_session(clicked_kind(event), cx);
            }));
        let gear = self
            .bottom_button("settings", assets::GEAR)
            .on_click(cx.listener(|workspace, _, window, cx| {
                workspace.toggle_settings(window, cx);
            }));
        // The app's mark, centered: the buttons on its sides are as wide. A
        // button too, that opens the About panel; the hover's background is
        // not faded with the mark.
        let bee = match self.theme.appearance {
            Appearance::Light => assets::BEE_OUTLINED,
            Appearance::Dark => assets::BEE,
        };
        let mark = div()
            .flex()
            .items_center()
            .gap(px(BRAND_GAP))
            .opacity(BRAND_OPACITY)
            .text_size(px(self.settings.ui_font_size * BRAND_SCALE))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.label_color())
            .child(img(bee).flex_none().size(px(BRAND_BEE_SIZE)))
            .child("Ruche");
        let row_colors = self.row_colors();
        let brand = div()
            .id("brand")
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(BRAND_PADDING_X))
            .rounded(px(TAB_RADIUS))
            .hover(|style| style.bg(row_colors.hover))
            .active(|style| style.bg(row_colors.active))
            .cursor_pointer()
            .on_click(|_, window, cx| window.dispatch_action(Box::new(About), cx))
            .child(mark);
        // Over the list: the tabs fade out above the buttons, and no click
        // reaches those hidden under them; the wheel still scrolls the list.
        let buttons = div()
            .flex()
            .items_center()
            .justify_between()
            .p(px(BOTTOM_BAR_PADDING))
            .block_mouse_except_scroll()
            .child(new_tab)
            .child(brand)
            .child(gear);
        let fade = linear_gradient(
            180.0,
            linear_color_stop(
                Rgba {
                    a: 0.0,
                    ..surfaces.sidebar
                },
                0.0,
            ),
            linear_color_stop(
                surfaces.sidebar,
                1.0 - BOTTOM_BAR_HEIGHT / BOTTOM_FADE_HEIGHT,
            ),
        );
        let line_color = Rgba {
            a: BOTTOM_LINE_ALPHA,
            ..self.theme.text
        };
        let clear = Rgba {
            a: 0.0,
            ..line_color
        };
        let half = |from: Rgba, to: Rgba| {
            div().flex_1().h_full().bg(linear_gradient(
                90.0,
                linear_color_stop(from, 0.0),
                linear_color_stop(to, 1.0),
            ))
        };
        let line = div()
            .flex()
            .flex_none()
            .h(px(1.0))
            .mx(px(LIST_PADDING_X))
            .child(half(clear, line_color))
            .child(half(line_color, clear));
        let bottom_bar = div()
            .absolute()
            .left(px(margin))
            .right_0()
            .bottom(px(margin))
            .h(px(BOTTOM_FADE_HEIGHT))
            .flex()
            .flex_col()
            .justify_end()
            .bg(fade)
            .when(floating, |bar| bar.rounded_b(px(CARD_RADIUS)))
            .child(line)
            .child(buttons);

        div()
            .id("sidebar")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(margin + self.sidebar_width()))
            .h_full()
            .pt(px(HEADER_HEIGHT))
            .pb(px(margin))
            .pl(px(margin))
            .map(|sidebar| match floating {
                true => sidebar.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| paint_card(bounds, surfaces, window),
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
                false => sidebar.bg(surfaces.sidebar),
            })
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .child(tabs)
            .child(bottom_bar)
            .child(self.render_keep_awake())
            .children(
                self.menu
                    .as_ref()
                    .map(|(target, position)| self.render_menu(target, *position, cx)),
            )
    }

    fn bottom_button(&self, id: &'static str, icon: &'static str) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let colors = self.row_colors();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ROW_HEIGHT))
            .rounded(px(TAB_RADIUS))
            .hover(|style| style.bg(colors.hover))
            .active(|style| style.bg(colors.active))
            .cursor_pointer()
            .child(
                svg()
                    .path(icon)
                    .size(px(BOTTOM_ICON_SIZE))
                    .text_color(theme.text_muted),
            )
    }

    /// The sections of the sidebar, from top to bottom, each with the index
    /// of its first tab among all the tabs, collapsed projects included as
    /// `move_tab` counts them, and its tabs.
    pub(super) fn sections(&self) -> Vec<(Section, usize, Vec<SessionId>)> {
        let mut first = 0;
        self.arranged_tabs()
            .into_iter()
            .map(|(section, ids)| {
                let start = first;
                first += ids.len();
                (section, start, ids)
            })
            .collect()
    }

    /// The project a section is, if it is one.
    fn section_project(&self, section: &Section) -> Option<&Project> {
        match (section, &self.groups) {
            (Section::Project(path), Some(groups)) => groups.project(path),
            _ => None,
        }
    }

    /// What a section's block shows, from top to bottom: its tabs from
    /// `first` on, `active` the one with the keyboard.
    fn block_rows(
        &self,
        section: &Section,
        first: usize,
        ids: &[SessionId],
        active: Option<SessionId>,
    ) -> Vec<BlockRow> {
        let mut rows = Vec::new();
        let project = self.section_project(section);
        if project.is_some() {
            rows.push(BlockRow::Project);
        }
        if *section == Section::Pinned && !ids.is_empty() {
            rows.push(BlockRow::Label("PINNED"));
        }
        let has_terminals = ids.iter().any(|id| !is_draft(*id));
        if *section == Section::Loose && has_terminals && self.groups.is_some() {
            rows.push(BlockRow::Label("TABS"));
        }
        if !project.is_some_and(|project| project.collapsed) {
            for (offset, id) in ids.iter().enumerate() {
                let state = if active == Some(*id) {
                    TabState::Focused
                } else if self.is_on_screen(*id) {
                    TabState::OnScreen
                } else {
                    TabState::Hidden
                };
                if self.draft(*id).is_some() {
                    let is_first = self.drafts[0].id == *id;
                    if is_first && self.groups.is_some() {
                        rows.push(BlockRow::Label("DRAFTS"));
                    }
                    rows.push(BlockRow::Draft { id: *id, state });
                } else if self.sessions.iter().any(|session| session.id == *id) {
                    let index = first + offset;
                    rows.push(BlockRow::Tab {
                        id: *id,
                        index,
                        state,
                    });
                }
            }
        }
        // Between the pinned tabs and the first project, there even when
        // there is no project yet.
        if *section == Section::Pinned && self.groups.is_some() {
            rows.push(BlockRow::Projects);
        }
        rows
    }

    /// How high a row of a block is drawn.
    fn row_height(&self, row: &BlockRow) -> f32 {
        let ui_font_size = self.settings.ui_font_size;
        match row {
            BlockRow::Label(_) | BlockRow::Projects => SECTION_HEIGHT,
            BlockRow::Project => ROW_HEIGHT,
            // Compact, the branch stays out.
            BlockRow::Tab { id, .. }
                if !self.settings.sidebar.compact && self.git.contains_key(id) =>
            {
                tall_tab_height(ui_font_size)
            }
            BlockRow::Tab { .. } | BlockRow::Draft { .. } => tab_height(ui_font_size),
        }
    }

    /// How high a section's block is drawn, from its tabs from `first` on:
    /// a cached view is placed before it is drawn. A section that shows no
    /// row has no block.
    pub(super) fn block_height(
        &self,
        section: &Section,
        first: usize,
        ids: &[SessionId],
    ) -> Option<f32> {
        let rows = self.block_rows(section, first, ids, None);
        let heights = rows.iter().map(|row| self.row_height(row));
        let gaps = ROW_GAP * rows.len().checked_sub(1)? as f32;
        Some(heights.sum::<f32>() + gaps)
    }

    /// The rows of the sidebar drawn as views of their own: its tabs, its
    /// drafts and its projects, those of collapsed projects left out.
    pub(super) fn row_keys(&self) -> Vec<RowKey> {
        self.sections()
            .into_iter()
            .flat_map(|(section, first, ids)| {
                let rows = self.block_rows(&section, first, &ids, None);
                rows.into_iter()
                    .filter_map(|row| row.key(&section))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// A block of the list: a section's rows, its tabs from `first` on, one
    /// under the other, each a view of its own but its labels. A section
    /// that shows no row has none.
    pub(super) fn render_block(
        &self,
        section: &Section,
        first: usize,
        ids: &[SessionId],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let active = self.active_session(cx);
        let rows: Vec<AnyElement> = self
            .block_rows(section, first, ids, active)
            .into_iter()
            .filter_map(|row| match row {
                BlockRow::Label(label) => Some(self.section_label(label).into_any_element()),
                BlockRow::Projects => {
                    let add_project = self
                        .small_button("add-project", assets::FOLDER_PLUS)
                        .on_click(cx.listener(|workspace, _, window, cx| {
                            workspace.choose_project(window, cx);
                        }));
                    Some(
                        self.section_label("PROJECTS")
                            .child(add_project)
                            .into_any_element(),
                    )
                }
                BlockRow::Project | BlockRow::Tab { .. } | BlockRow::Draft { .. } => {
                    // A project's tabs are set in from the list's left.
                    let indent = match (row, section) {
                        (BlockRow::Tab { .. }, Section::Project(_)) => PROJECT_INDENT,
                        _ => 0.0,
                    };
                    let key = row.key(section)?;
                    self.render_row_view(&key, self.row_height(&row), indent)
                }
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        let name = match section {
            Section::Pinned => "block-pinned".to_string(),
            Section::Project(path) => format!("block-{path}"),
            Section::Loose => "block-loose".to_string(),
        };
        let block = match section {
            Section::Project(path) => self.render_project_block(path.clone(), rows, cx),
            Section::Pinned | Section::Loose => div()
                .id(SharedString::from(name.clone()))
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(ROW_GAP))
                .children(rows),
        };
        // As wide as the list, as high as its rows: `block_height`.
        Some(block.w_full().debug_selector(|| name).into_any_element())
    }

    /// A row of the list, found by its key: a project's, a tab's or a
    /// draft's, filling the bounds its view is given.
    pub(super) fn render_row(
        &self,
        key: &RowKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.active_session(cx);
        let found = self
            .sections()
            .into_iter()
            .find_map(|(section, first, ids)| {
                let rows = self.block_rows(&section, first, &ids, active);
                let row = rows
                    .into_iter()
                    .find(|row| row.key(&section).as_ref() == Some(key))?;
                Some((section, ids, row))
            });
        let Some((section, ids, row)) = found else {
            return div().into_any_element();
        };
        let project = self.section_project(&section);
        let row = match row {
            BlockRow::Project => project.and_then(|project| {
                let projects = &self.groups.as_ref()?.projects;
                let label = project_label(projects, project);
                let index = projects
                    .iter()
                    .position(|other| other.path == project.path)
                    .unwrap_or_default();
                Some(self.render_project(project, index, label, &ids, window, cx))
            }),
            BlockRow::Tab { id, index, state } => {
                let indent = match project {
                    Some(_) => PROJECT_INDENT,
                    None => 0.0,
                };
                let session = self.sessions.iter().find(|session| session.id == id);
                session.map(|session| self.render_tab(index, session, state, indent, window, cx))
            }
            BlockRow::Draft { id, state } => self
                .draft(id)
                .map(|draft| self.render_draft(draft, state, window, cx)),
            BlockRow::Label(_) | BlockRow::Projects => None,
        };
        match row {
            Some(row) => row.w_full().into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// A project's row and its tabs. Another project dropped anywhere on them
    /// takes their place; a line shows on which side it will land.
    fn render_project_block(
        &self,
        path: String,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let target = self.groups.as_ref().and_then(|groups| {
            groups
                .projects
                .iter()
                .position(|project| project.path == path)
                .map(DropTarget::Project)
        });
        let drop_line = target.and_then(|target| self.drop_line_at(target, cx));
        div()
            .id(SharedString::from(format!("project-block-{path}")))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(ROW_GAP))
            .when_some(target, |block, target| {
                block.on_drag_move(cx.listener(
                    move |workspace, event: &DragMoveEvent<DraggedProject>, _, cx| {
                        let over = event.bounds.contains(&event.event.position);
                        let from = event.drag(cx).index;
                        workspace.follow_drag(target, from, over, cx);
                    },
                ))
            })
            .on_drop(
                cx.listener(move |workspace, dragged: &DraggedProject, _, cx| {
                    workspace.drop_line = None;
                    workspace.edit_groups(|groups| groups.move_project(&dragged.path, &path), cx);
                    cx.stop_propagation();
                }),
            )
            .children(rows)
            .children(drop_line.map(|line| self.render_drop_line(line.after)))
    }

    /// The color of the sections' labels, and of the app's name.
    fn label_color(&self) -> Rgba {
        Rgba {
            a: self.theme.text_muted.a * SECTION_ALPHA,
            ..self.theme.text_muted
        }
    }

    fn section_label(&self, label: &'static str) -> gpui::Div {
        let color = self.label_color();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(SECTION_HEIGHT))
            .pt(px(SECTION_GAP))
            .px(px(TAB_PADDING_X))
            .text_size(px(self.settings.ui_font_size * SECTION_SCALE))
            .text_color(color)
            .child(label)
    }

    fn small_button(&self, id: &'static str, icon: &'static str) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let colors = self.row_colors();
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(CLOSE_BUTTON_SIZE))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(colors.active))
            .child(
                svg()
                    .path(icon)
                    .size(px(SMALL_ICON_SIZE))
                    .text_color(theme.text_muted),
            )
    }

    /// A project's row: a click folds or unfolds it, a tab dropped on it goes
    /// in, dragging it moves the project. Folded, it stands for its tabs `ids`.
    fn render_project(
        &self,
        project: &Project,
        index: usize,
        label: String,
        ids: &[SessionId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let colors = self.row_colors();
        let collapsed = project.collapsed;
        let in_project = |id: SessionId| ids.contains(&id);
        let tabs = || {
            self.sessions
                .iter()
                .filter(|session| collapsed && in_project(session.id))
        };
        let state = project_state(tabs().filter_map(|session| self.tab_claude_state(session)));
        // The tab it comes from: its account gives the color.
        let shown =
            tabs().find(|session| state.is_some() && self.tab_claude_state(session) == state);
        let holds_focus = collapsed && self.active_session(cx).is_some_and(in_project);
        let waiting = tabs()
            .any(|session| self.calls_for_user(session))
            .then_some(self.settings.sidebar.waiting_animation);
        let glows = waiting == Some(WaitingAnimation::Glow);
        let tinted = waiting == Some(WaitingAnimation::ShakeTint);
        let hovered = self.hovered_project.as_deref() == Some(project.path.as_str());
        let mut available = self.sidebar_width()
            - 2.0 * (LIST_PADDING_X + TAB_PADDING_X)
            - PROJECT_ICON_SIZE
            - ICON_GAP;
        if hovered {
            available -= CLOSE_BUTTON_SIZE + ICON_GAP;
        }
        if shown.is_some() {
            available -= ICON_WIDTH + ICON_GAP;
        }
        let unread = tabs().any(|session| self.unread.contains(&session.id));
        if unread {
            available -= UNREAD_ROOM;
        }
        let dragged = DraggedProject {
            path: project.path.clone(),
            index,
            ghost: self.drag_ghost(label.clone().into(), ROW_HEIGHT, 0.0, PROJECT_ICON_SIZE),
        };
        let name = fading_text(
            label.into(),
            self.settings.ui_font_family.clone().into(),
            px(self.settings.ui_font_size * LABEL_SCALE),
            available,
            window,
        );
        let accent = theme.text_accent;
        let path = project.path.clone();
        let on_click = cx.listener({
            let path = path.clone();
            move |workspace, _: &ClickEvent, _, cx| {
                workspace.edit_groups(|groups| groups.toggle_collapsed(&path), cx);
            }
        });
        let on_drop = cx.listener({
            let path = path.clone();
            move |workspace, dragged: &DraggedTab, _, cx| {
                workspace.move_to_section(dragged.id, &Section::Project(path.clone()), cx);
                cx.stop_propagation();
            }
        });
        let on_right_click = cx.listener({
            let path = path.clone();
            move |workspace, event: &MouseDownEvent, _, cx| {
                workspace.menu = Some((MenuTarget::Project(path.clone()), event.position));
                cx.notify();
                cx.stop_propagation();
            }
        });
        let on_new_tab = cx.listener(move |workspace, event: &ClickEvent, window, cx| {
            workspace.new_session_in(clicked_kind(event), path.clone(), window, cx);
            cx.stop_propagation();
        });
        div()
            .id(SharedString::from(format!("project-{}", project.path)))
            .on_drag(dragged, |dragged, _, _, cx| {
                cx.new(|_| dragged.ghost.clone())
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ICON_GAP))
            .h(px(ROW_HEIGHT))
            .px(px(TAB_PADDING_X))
            .rounded(px(TAB_RADIUS))
            .cursor_pointer()
            .group(PROJECT_GROUP)
            .on_hover(cx.listener({
                let path = project.path.clone();
                move |workspace, hovered: &bool, _, cx| {
                    if *hovered {
                        workspace.hovered_project = Some(path.clone());
                    } else if workspace.hovered_project.as_ref() == Some(&path) {
                        workspace.hovered_project = None;
                    }
                    cx.notify();
                }
            }))
            .text_color(theme.text)
            .when(holds_focus, |row| {
                row.relative().bg(colors.selected).child(focus_ring(accent))
            })
            .when(!holds_focus, |row| {
                row.hover(|style| style.bg(colors.hover))
            })
            .drag_over::<DraggedTab>(move |style, _, _, _| style.border_1().border_color(accent))
            .on_drop(on_drop)
            .on_click(on_click)
            .on_mouse_down(MouseButton::Right, on_right_click)
            .when(glows, |row| {
                row.relative()
                    .text_color(theme.warning)
                    .child(super::waiting::glowing(theme.warning, TAB_RADIUS))
            })
            .when(tinted, |row| {
                let tint = super::waiting::tint(theme.warning, TAB_RADIUS);
                row.relative().child(super::waiting::shaking(tint))
            })
            .child(shaken(
                waiting.is_some() && !glows,
                row_content()
                    .child(self.render_project_icon(project))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(name),
                    )
                    .children(unread.then(unread_dot))
                    // In the column of the tabs' dots, its middle on theirs.
                    .children(shown.map(|session| {
                        div()
                            .flex_none()
                            .mr(px(-(ICON_WIDTH - UNREAD_DOT_SIZE) / 2.0))
                            .child(self.render_status(session))
                    })),
            ))
            // Only under the pointer: what it shows makes room for it then.
            .when(hovered, |row| {
                // The click zone is larger than the button: the row's height, up
                // to its right edge, and the gap on the left.
                row.child(
                    div()
                        .id("new-project-tab-zone")
                        .group(PLUS_GROUP)
                        .flex()
                        .flex_none()
                        .items_center()
                        .h_full()
                        .ml(px(-ICON_GAP))
                        .pl(px(ICON_GAP))
                        .mr(px(-TAB_PADDING_X))
                        .pr(px(TAB_PADDING_X))
                        // Else a press released next to it clicks the row.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(on_new_tab)
                        .child(
                            self.small_button("new-project-tab", new_tab_icon(self.alt_held))
                                .group_hover(PLUS_GROUP, |style| style.bg(colors.active)),
                        ),
                )
            })
    }

    /// The menu a right click on a tab or a project opens. A click anywhere
    /// else closes it.
    fn render_menu(
        &self,
        target: &MenuTarget,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let items = match target {
            MenuTarget::Tab(id) => self.tab_menu_items(*id, cx),
            MenuTarget::Project(path) => {
                let (claude, shell, removed) = (path.clone(), path.clone(), path.clone());
                vec![
                    self.menu_item("New Claude Tab", cx, move |workspace, window, cx| {
                        workspace.new_session_in(SessionKind::Claude, claude.clone(), window, cx);
                    }),
                    self.menu_item("New Shell Tab", cx, move |workspace, window, cx| {
                        workspace.new_session_in(SessionKind::Shell, shell.clone(), window, cx);
                    }),
                    self.menu_item("Remove Project", cx, move |workspace, _, cx| {
                        workspace.edit_groups(|groups| groups.remove_project(&removed), cx);
                    }),
                ]
            }
        };
        let menu = div()
            .id("sidebar-menu")
            .occlude()
            .p(px(4.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_md()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|workspace, _, _, cx| {
                workspace.menu = None;
                cx.notify();
            }))
            .children(items);
        deferred(anchored().position(position).child(menu)).with_priority(1)
    }

    /// What one can do with a tab: pin it, file it under a project, hand
    /// Claude another folder.
    fn tab_menu_items(&self, id: SessionId, cx: &mut Context<Self>) -> Vec<Stateful<gpui::Div>> {
        let mut items = Vec::new();
        if let Some(groups) = &self.groups {
            let section = groups.section(id);
            items.push(if section == Section::Pinned {
                self.menu_item("Unpin", cx, move |workspace, _, cx| {
                    workspace.edit_groups(|groups| groups.unpin(id), cx);
                })
            } else {
                self.menu_item("Pin", cx, move |workspace, _, cx| {
                    workspace.edit_groups(|groups| groups.place(id, &Section::Pinned), cx);
                })
            });
            for project in &groups.projects {
                let target = Section::Project(project.path.clone());
                if target != section {
                    let label = format!("Move to {}", project_label(&groups.projects, project));
                    items.push(self.menu_item(label, cx, move |workspace, _, cx| {
                        workspace.move_to_section(id, &target, cx);
                    }));
                }
            }
            if matches!(section, Section::Project(_)) {
                items.push(
                    self.menu_item("Remove from Project", cx, move |workspace, _, cx| {
                        workspace.move_to_section(id, &Section::Loose, cx);
                    }),
                );
            }
        }
        // Claude Code can be handed more folders while it runs.
        if self.can_add_folder(id) {
            items.push(self.menu_item(
                "Add Folder to Claude…",
                cx,
                move |workspace, window, cx| {
                    workspace.add_folder(id, window, cx);
                },
            ));
        }
        items
    }

    fn can_add_folder(&self, id: SessionId) -> bool {
        self.sessions.iter().any(|session| {
            session.id == id && session.kind == SessionKind::Claude && session.exited.is_none()
        })
    }

    /// A line of a menu; clicking it closes the menu, then runs `action`.
    fn menu_item(
        &self,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Stateful<gpui::Div> {
        let label = label.into();
        div()
            .id(label.clone())
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|style| style.bg(self.theme.element_hover))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.menu = None;
                action(workspace, window, cx);
                cx.notify();
            }))
            .child(label)
    }

    fn render_tab(
        &self,
        index: usize,
        session: &SessionInfo,
        state: TabState,
        indent: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let id = session.id;
        let title: SharedString = display_title(session).to_string().into();
        let dragged = DraggedTab {
            id,
            index,
            ghost: self.drag_ghost(
                title.clone(),
                tab_height(self.settings.ui_font_size),
                indent,
                ICON_WIDTH,
            ),
        };
        let renaming = matches!(&self.renaming, Some((renamed, _)) if *renamed == id);
        let drop_line = self.drop_line_at(DropTarget::Tab(index), cx);
        let claude = has_claude(session, self.processes.running(id));
        let run = self.tab_run(session);
        let card = self.render_tab_card(
            session,
            self.sidebar_width() - LIST_PADDING_X - indent + CARD_GAP,
            cx,
        );
        let waiting = (claude && self.calls_for_user(session))
            .then_some(self.settings.sidebar.waiting_animation);
        let glows = waiting == Some(WaitingAnimation::Glow);
        let tinted = waiting == Some(WaitingAnimation::ShakeTint);
        let shakes = waiting.is_some() && !glows;
        let warning = self.theme.warning;
        // Where Claude works, a band of light crosses the title.
        let shimmer = (claude && self.tab_claude_state(session) == Some(ClaudeState::Working))
            .then_some(match state {
                TabState::Hidden => self.theme.text_muted,
                _ => self.theme.text,
            });
        let git = self.git.get(&id).cloned();
        // Compact, the branch and the author's badge stay out.
        let compact = self.settings.sidebar.compact;
        let author = git
            .as_ref()
            .and_then(|git| git.author.clone())
            .filter(|_| !compact);
        let git = git.filter(|_| !compact);
        let ui_font_size = self.settings.ui_font_size;
        self.tab_row(id, state, cx)
            .when(git.is_some(), |row| {
                row.h(px(tall_tab_height(ui_font_size)))
            })
            .debug_selector(|| format!("tab-{index}"))
            .on_drag(dragged, |dragged, _, _, cx| {
                cx.new(|_| dragged.ghost.clone())
            })
            .child(self.tab_drop_zone(index, cx))
            .children(drop_line.map(|line| self.render_drop_line(line.after)))
            .on_click(
                cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        workspace.start_rename(id, window, cx);
                    } else {
                        workspace.activate(id, window, cx);
                    }
                }),
            )
            .when(self.groups.is_some() || self.can_add_folder(id), |tab| {
                tab.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |workspace, event: &MouseDownEvent, _, cx| {
                        workspace.menu = Some((MenuTarget::Tab(id), event.position));
                        workspace.close_tab_card();
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
            })
            .when(glows, |row| {
                row.text_color(warning)
                    .child(super::waiting::glowing(warning, TAB_RADIUS))
            })
            .when(tinted, |row| {
                let tint = super::waiting::tint(warning, TAB_RADIUS);
                row.child(super::waiting::shaking(tint))
            })
            .children(run.and_then(|run| run_fill(run, self.run_color(session, run))))
            .children((state == TabState::Focused).then(|| focus_ring(self.theme.text_accent)))
            .child(shaken(
                shakes,
                row_content()
                    .when(git.is_some(), |content| content.items_start())
                    // On the title's line.
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(ui_font_size * LABEL_SCALE * LINE_HEIGHT))
                            .child(if claude {
                                self.render_status(session)
                            } else {
                                self.terminal_icon(session)
                            })
                            .children(author.map(|author| self.author_badge(&author, state))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(BRANCH_GAP))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(ICON_GAP))
                                    .child(self.render_tab_title(
                                        session, title, renaming, indent, shimmer, window,
                                    ))
                                    .children(run.map(|run| self.run_count(run)))
                                    // The close button takes its place
                                    // on the same hover that shows it.
                                    .children(self.unread.contains(&id).then(|| {
                                        unread_dot()
                                            .group_hover(TAB_GROUP, |style| style.invisible())
                                    })),
                            )
                            .children(git.map(|git| self.branch_line(id, git, indent, window))),
                    ),
            ))
            .children(card)
            .when(!renaming, |tab| tab.child(self.close_button(id, cx)))
    }

    /// The ghost of a row `height` high and `indent` in from the list's left,
    /// its title after an icon `icon_width` wide.
    fn drag_ghost(
        &self,
        title: SharedString,
        height: f32,
        indent: f32,
        icon_width: f32,
    ) -> DragGhost {
        DragGhost {
            title,
            width: self.sidebar_width() - 2.0 * LIST_PADDING_X - indent,
            height,
            title_x: TAB_PADDING_X + icon_width + ICON_GAP,
            font_family: self.settings.ui_font_family.clone().into(),
            font_size: self.settings.ui_font_size * LABEL_SCALE,
            text_color: self.theme.text_muted,
            background: self.row_colors().selected,
        }
    }

    /// Where a dragged tab is dropped on the tab at `index`: the row and the
    /// gaps on both sides, so that a drop between two rows goes by the
    /// nearest. It takes the place of that tab; a line shows on which side
    /// it will land.
    fn tab_drop_zone(&self, index: usize, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-ROW_GAP))
            .bottom(px(-ROW_GAP))
            .on_drag_move(cx.listener(
                move |workspace, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    let from = event.drag(cx).index;
                    workspace.follow_drag(DropTarget::Tab(index), from, over, cx);
                },
            ))
            .on_drop(cx.listener(move |workspace, dragged: &DraggedTab, _, cx| {
                workspace.drop_line = None;
                workspace.move_tab(dragged.id, index, cx);
                cx.stop_propagation();
            }))
    }

    /// Hears every move of a drag from `from`, for `target`: the line goes
    /// there while the pointer is `over` it, and away when it leaves.
    fn follow_drag(&mut self, target: DropTarget, from: usize, over: bool, cx: &mut Context<Self>) {
        let line = if over {
            DropLine::new(from, target)
        } else if self.drop_line.is_some_and(|line| line.target == target) {
            None
        } else {
            return;
        };
        if self.drop_line != line {
            self.drop_line = line;
            cx.notify();
        }
    }

    /// The line to show next to `target`, while something is dragged.
    fn drop_line_at(&self, target: DropTarget, cx: &Context<Self>) -> Option<DropLine> {
        self.drop_line
            .filter(|line| line.target == target && cx.has_active_drag())
    }

    /// The line that shows a dragged tab or project will land `after` this
    /// one, or before it: in the gap between two rows, a ring at its start.
    /// Painted after the rows, so that the next one does not hide its ring.
    fn render_drop_line(&self, after: bool) -> impl IntoElement {
        let color = self.theme.text_accent;
        // The line's middle is that of the gap.
        let offset = px(-(ROW_GAP + DROP_RING_SIZE) / 2.0);
        let line = div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(DROP_RING_SIZE))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .size(px(DROP_RING_SIZE))
                    .rounded_full()
                    .border_2()
                    .border_color(color),
            )
            .child(div().flex_1().h(px(DROP_LINE_WIDTH)).bg(color));
        deferred(match after {
            true => line.bottom(offset),
            false => line.top(offset),
        })
    }

    /// The icon of a tab where Claude is not: `>_` in pixels, as big as a
    /// sphere's. While the shell runs something, a band of light sweeps its
    /// pixels; once that is over, they turn to the warning color and shake,
    /// until the user comes to the tab.
    fn terminal_icon(&self, session: &SessionInfo) -> AnyElement {
        let id = session.id;
        let slot = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(ICON_WIDTH));
        let (width, height) = prompt_size();
        let prompt = move |color: Rgba, sweep: Option<(u32, f32)>| {
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| paint_prompt(bounds, color, sweep, window),
            )
            .w(px(width))
            .h(px(height))
        };
        let alive = session.exited.is_none();
        if alive && self.processes.finished(id) {
            let prompt = div().relative().child(prompt(self.theme.warning, None));
            return slot
                .child(super::waiting::shaking(prompt))
                .into_any_element();
        }
        // The gray of a sphere at rest.
        let muted = self.theme.icon_muted;
        if !(alive && self.processes.runs(id)) {
            return slot.child(prompt(muted, None)).into_any_element();
        }
        let bright = sphere_color(muted, flash(self.theme.appearance));
        let progress = animation::progress(SHIMMER_CYCLE);
        slot.child(prompt(muted, Some((bright, progress))))
            .into_any_element()
    }

    /// What Claude is doing in a tab, a terminal tab where it was started by
    /// hand included.
    pub(super) fn tab_claude_state(&self, session: &SessionInfo) -> Option<ClaudeState> {
        claude_state(session, self.processes.runs(session.id))
    }

    /// The color of a run: Claude's while it works, the waiting color while
    /// it waits, green once no point is left to work on, gray otherwise.
    pub(super) fn run_color(&self, session: &SessionInfo, run: &Run) -> Rgba {
        match self.tab_claude_state(session) {
            Some(ClaudeState::Waiting) => self.theme.warning,
            Some(ClaudeState::Working) => self.working_color(session.id),
            _ if run.finished() => self.theme.success,
            _ => self.theme.icon_muted,
        }
    }

    /// How many points of a run are done, of how many, beside the title. The
    /// close button takes its place on the same hover that shows it.
    fn run_count(&self, run: &Run) -> gpui::Div {
        div()
            .debug_selector(|| "run-count".to_string())
            .flex_none()
            .flex()
            .text_size(px(self.settings.ui_font_size * RUN_COUNT_SCALE))
            .text_color(self.theme.text_muted)
            .child(run.count(PointState::Done).to_string())
            .child(
                div()
                    .text_color(self.theme.text_faint())
                    .child(format!("/{}", run.points.len())),
            )
            .group_hover(TAB_GROUP, |style| style.invisible())
    }

    /// Whether a tab calls for the user, with the animation of
    /// `sidebar.waiting_animation`: its Claude waits, and the user is not in
    /// that tab already. There, it keeps the waiting color, still.
    pub(super) fn calls_for_user(&self, session: &SessionInfo) -> bool {
        self.tab_claude_state(session) == Some(ClaudeState::Waiting)
            && self.focused != Some(session.id)
    }

    /// What Claude is doing in a tab, if it is still there, as an icon.
    pub(super) fn render_status_of(&self, id: SessionId) -> Option<AnyElement> {
        let session = self.sessions.iter().find(|session| session.id == id)?;
        Some(self.render_status(session))
    }

    /// What Claude is doing in a tab, as an icon.
    fn render_status(&self, session: &SessionInfo) -> AnyElement {
        let state = self.tab_claude_state(session);
        let color = status_color(&self.theme, state, self.working_color(session.id));
        let wiggles = self.calls_for_user(session)
            && self.settings.sidebar.waiting_animation == WaitingAnimation::Glow;
        status_icon(session.id, state, color, self.theme.appearance, wiggles)
    }

    /// The color of a Claude at work: that of its account in the status line,
    /// made to show on the sidebar, or Claude's orange.
    pub(super) fn working_color(&self, id: SessionId) -> Rgba {
        match self.tab_cards.account_color(id) {
            Some(color) => visible_on(self.theme.terminal.resolve(color), self.surfaces().sidebar),
            None => rgb(CLAUDE_COLOR),
        }
    }

    /// A draft's row, below the terminals: a pencil and its first line.
    fn render_draft(
        &self,
        draft: &Draft,
        state: TabState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let id = draft.id;
        let title = draft.title(cx);
        let pencil = svg()
            .path(assets::PENCIL)
            .size(px(PENCIL_SIZE))
            .text_color(self.theme.text_muted);
        self.tab_row(id, state, cx)
            .children((state == TabState::Focused).then(|| focus_ring(self.theme.text_accent)))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.activate(id, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(px(ICON_WIDTH))
                    .child(pencil),
            )
            .child(
                self.title_line()
                    .child(self.fading_title(id, title.into(), 0.0, window)),
            )
            .child(self.close_button(id, cx))
    }

    /// What the rows of all tabs have in common. A project's are set in from
    /// the list's left by the view that holds them.
    fn tab_row(
        &self,
        id: SessionId,
        state: TabState,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = &self.theme;
        let colors = self.row_colors();
        div()
            .id(("tab", id as usize))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ICON_GAP))
            .h(px(tab_height(self.settings.ui_font_size)))
            .px(px(TAB_PADDING_X))
            .rounded(px(TAB_RADIUS))
            .cursor_pointer()
            .group(TAB_GROUP)
            .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                workspace.hover_tab(id, *hovered, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|workspace, _, _, cx| {
                    workspace.close_tab_card();
                    cx.notify();
                }),
            )
            // The tab with the keyboard has its own background, and a ring over
            // it; tabs shown in other panes keep the bright text, hidden ones
            // are muted.
            .map(|tab| match state {
                TabState::Focused => tab.bg(colors.selected).text_color(theme.text),
                TabState::OnScreen => tab
                    .text_color(theme.text)
                    .hover(|style| style.bg(colors.hover)),
                TabState::Hidden => tab
                    .text_color(theme.text_muted)
                    .hover(|style| style.bg(colors.hover).text_color(theme.text)),
            })
    }

    /// Shown while the row is hovered, over the end of the text; closing asks
    /// first when something still runs in the tab, or is written there.
    fn close_button(&self, id: SessionId, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let colors = self.row_colors();
        div()
            .id(("close-tab", id as usize))
            .absolute()
            .right(px(TAB_PADDING_X - 4.0))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .child(
                div()
                    .id(("close-tab-button", id as usize))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(CLOSE_BUTTON_SIZE))
                    .rounded(px(6.0))
                    .invisible()
                    .group_hover(TAB_GROUP, |style| style.visible())
                    .hover(|style| style.bg(colors.active))
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        workspace.close(id, window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        svg()
                            .path(assets::CLOSE)
                            .size(px(CLOSE_ICON_SIZE))
                            .text_color(self.theme.text_muted),
                    ),
            )
    }

    /// The line a tab's title is on.
    fn title_line(&self) -> gpui::Div {
        let size = self.settings.ui_font_size * LABEL_SCALE;
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(size))
            .line_height(px(size * LINE_HEIGHT))
    }

    /// A title that fades out when it is too long, before the close button of
    /// a hovered tab.
    fn fading_title(
        &self,
        id: SessionId,
        title: SharedString,
        indent: f32,
        window: &mut Window,
    ) -> StyledText {
        let family = self.settings.ui_font_family.clone().into();
        let size = px(self.settings.ui_font_size * LABEL_SCALE);
        fading_text(
            title,
            family,
            size,
            self.title_text_room(id, indent),
            window,
        )
    }

    /// The width a tab's title has, before its dot when it shows one.
    fn title_text_room(&self, id: SessionId, indent: f32) -> f32 {
        match self.shows_unread(id) {
            true => self.title_room(id, indent) - UNREAD_ROOM,
            false => self.title_room(id, indent),
        }
    }

    /// A title where Claude works: dimmed, and crossed over and over by a band
    /// that lights it in `color`, as Claude Code's own text shimmers; its end
    /// fades out as any title's when it is too long.
    fn shimmering_title(
        &self,
        id: SessionId,
        title: SharedString,
        indent: f32,
        color: Rgba,
        window: &mut Window,
    ) -> gpui::Div {
        let size = px(self.settings.ui_font_size * LABEL_SCALE);
        let room = self.title_text_room(id, indent);
        let run = TextRun {
            len: title.len(),
            font: font(self.settings.ui_font_family.clone()),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let layout = window.text_system().layout_line(&title, size, &[run], None);
        let width = f32::from(layout.width).min(room);
        // Each glyph, and where its middle is.
        let glyphs: Vec<(Range<usize>, f32)> = title
            .char_indices()
            .map(|(start, c)| {
                let end = start + c.len_utf8();
                let middle = f32::from(layout.x_for_index(start) + layout.x_for_index(end)) / 2.0;
                (start..end, middle)
            })
            .collect();
        let progress = animation::progress(SHIMMER_CYCLE);
        let highlights = glyphs.iter().map(|(range, middle)| {
            let lit = shimmer_light(*middle, width, progress);
            let style = shimmer_style(color, lit, fade_at(*middle, room));
            (range.clone(), style)
        });
        div().child(StyledText::new(title).with_highlights(highlights.collect::<Vec<_>>()))
    }

    /// The width a tab's title has, after its icon and, while the tab is
    /// hovered, before its close button.
    fn title_room(&self, id: SessionId, indent: f32) -> f32 {
        let room = self.sidebar_width()
            - 2.0 * (LIST_PADDING_X + TAB_PADDING_X)
            - ICON_WIDTH
            - ICON_GAP
            - indent;
        match self.hovered_tab == Some(id) {
            true => room - CLOSE_ROOM,
            false => room,
        }
    }

    /// A tab's branch under its title: the branch icon, then its name in the
    /// terminal's font, both in a gray fainter than any title. A name too long
    /// fades out; under the pointer, as on the tab's card, it shows its start,
    /// then slides to its end.
    fn branch_line(
        &self,
        id: SessionId,
        git: TabGit,
        indent: f32,
        window: &mut Window,
    ) -> gpui::Div {
        let size = self.settings.ui_font_size * BRANCH_SCALE;
        let family: SharedString = self.settings.buffer_font_family.clone().into();
        let room = self.title_room(id, indent) - BRANCH_ICON_SIZE - BRANCH_ICON_GAP;
        let gray = self.theme.text_faint();
        let name: SharedString = git.branch.into();
        let run = TextRun {
            len: name.len(),
            font: font(family.clone()),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = f32::from(
            window
                .text_system()
                .layout_line(&name, px(size), &[run], None)
                .width,
        );
        let hidden = width - room;
        let name = if self.hovered_tab == Some(id) && hidden > 0.0 {
            let slide = Duration::from_secs_f32(hidden / SLIDE_SPEED);
            let whole = SLIDE_PAUSE + slide;
            let pause = SLIDE_PAUSE.div_duration_f32(whole);
            div().w(px(room)).overflow_hidden().child(
                div()
                    .debug_selector(|| "sliding-branch".to_string())
                    .relative()
                    .child(name)
                    .with_animation(
                        ("branch-slide", id as usize),
                        Animation::new(whole).with_easing(move |progress| slid(progress, pause)),
                        move |name, slid| name.left(px(-hidden * slid)),
                    ),
            )
        } else {
            div().min_w_0().overflow_hidden().child(fading_text(
                name,
                family.clone(),
                px(size),
                room,
                window,
            ))
        };
        div()
            .flex()
            .items_center()
            .gap(px(BRANCH_ICON_GAP))
            .overflow_hidden()
            .whitespace_nowrap()
            .font_family(family.clone())
            .text_size(px(size))
            .line_height(px(size * LINE_HEIGHT))
            .text_color(gray)
            .child(
                svg()
                    .flex_none()
                    .path(assets::GIT_BRANCH)
                    .size(px(BRANCH_ICON_SIZE))
                    .text_color(gray),
            )
            .child(name)
    }

    /// Who made the last commit of a tab's branch, the user included, unless
    /// Claude, as a badge at the bottom right of the tab's icon: their
    /// picture, or their initials on a color of their own when GitHub has
    /// none to give, in a ring of the row's color.
    fn author_badge(&self, author: &Author, state: TabState) -> gpui::Div {
        let sidebar = Rgba {
            a: 1.0,
            ..self.surfaces().sidebar
        };
        let ring = match state {
            TabState::Focused => {
                Rgba::from(Hsla::from(sidebar).blend(Hsla::from(self.row_colors().selected)))
            }
            _ => sidebar,
        };
        let badge = div()
            .absolute()
            .right(px(-AUTHOR_RING - 4.0))
            .bottom(px(-AUTHOR_RING))
            .size(px(AUTHOR_SIZE + 2.0 * AUTHOR_RING))
            .p(px(AUTHOR_RING))
            .rounded_full()
            .bg(ring);
        if let Some(picture) = &author.picture {
            return badge.child(img(picture.clone()).size_full().rounded_full());
        }
        let mut hasher = DefaultHasher::new();
        author.name.hash(&mut hasher);
        // Among the six colors of the terminal's palette, black and white
        // left out.
        let color = self.theme.terminal.ansi[1 + (hasher.finish() % 6) as usize];
        badge.child(
            div()
                .size_full()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(color)
                .text_color(self.theme.terminal.background)
                .font_family(self.settings.ui_font_family.clone())
                .text_size(px(AUTHOR_SIZE * 0.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child(author.initials.clone()),
        )
    }

    /// A tab's title, or its editor while it is renamed.
    fn render_tab_title(
        &self,
        session: &SessionInfo,
        title: SharedString,
        renaming: bool,
        indent: f32,
        shimmer: Option<Rgba>,
        window: &mut Window,
    ) -> gpui::Div {
        let line = self.title_line();
        if let (Some((_, editor)), true) = (&self.renaming, renaming) {
            return line.child(editor.clone());
        }
        // A session whose process is gone says so.
        let exited = session.exited.is_some();
        let title = if exited {
            format!("exited · {title}").into()
        } else {
            title
        };
        if let (Some(color), false) = (shimmer, exited) {
            return line.child(self.shimmering_title(session.id, title, indent, color, window));
        }
        line.when(exited, |line| line.italic())
            .child(self.fading_title(session.id, title, indent, window))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::app::workspace::test_support::*;
    use crate::settings::Settings;

    fn click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    }

    /// The middle of the `index`th tab row, when no tab is in a group: the
    /// list starts with the "Projects" and "Tabs" labels.
    fn tab_center(index: usize) -> gpui::Point<gpui::Pixels> {
        let height = tab_height(Settings::default().ui_font_size);
        let labels = 2.0 * (SECTION_HEIGHT + 2.0);
        let y = HEADER_HEIGHT + labels + (height + 2.0) * index as f32 + height / 2.0;
        point(px(60.0), px(y))
    }

    #[gpui::test]
    fn the_plus_button_opens_a_tab_and_clicking_a_tab_shows_it(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("sidebar");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap());

        // The button sits at the bottom left of the sidebar.
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
        let inset = px(BOTTOM_BAR_PADDING + ROW_HEIGHT / 2.0);
        click(sidebar.bottom_left() + point(inset, -inset), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2 && screen_text(workspace, cx).contains("fake claude")
        });
        let second = workspace.read_with(cx, |workspace, cx| {
            // The new tab is last, of the Claude kind, and on screen.
            assert_eq!(workspace.sessions[1].kind, SessionKind::Claude);
            assert_eq!(workspace.active_session(cx), Some(workspace.sessions[1].id));
            workspace.sessions[1].id
        });
        assert_ne!(first, second);
        // Something only the second tab's screen holds.
        cx.simulate_input("echo only-second-$((1+1))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("only-second-2")
        });

        click(tab_center(0), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            let text = screen_text(workspace, cx);
            workspace.active_session(cx) == Some(first)
                && text.contains("fake claude")
                && !text.contains("only-second-2")
        });
        // The ring goes around the tab shown, outside of it.
        let around = |tab, cx: &mut VisualTestContext| {
            drawn_bounds(tab, cx).map(|tab| tab.dilate(px(FOCUS_RING_WIDTH)))
        };
        assert_eq!(drawn_bounds("focus-ring", cx), around("tab-0", cx));
        click(tab_center(1), cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(second)
                && screen_text(workspace, cx).contains("only-second-2")
        });
        assert_eq!(drawn_bounds("focus-ring", cx), around("tab-1", cx));
        daemon.shutdown();
    }

    fn right_click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    }

    #[gpui::test]
    fn a_tab_in_a_repository_shows_its_branch_under_its_title(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("branch-line");
        // A repository of its own, without a commit: git must not climb into
        // Ruche's, whose last commit's author would be looked for on GitHub.
        let init = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .arg(&config.state_dir)
            .status();
        assert!(init.unwrap().success());
        let head = config.state_dir.join(".git/HEAD");
        std::fs::write(head, "ref: refs/heads/feat/lines\n").unwrap();
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let ui_font_size = Settings::default().ui_font_size;
        let height = |cx: &mut VisualTestContext| drawn_bounds("tab-0", cx).unwrap().size.height;
        assert_eq!(height(cx), px(tab_height(ui_font_size)));

        workspace.update(cx, |workspace, cx| workspace.watch_git(cx));
        wait_until(&workspace, cx, |workspace, _| {
            workspace.git.get(&id).map(|git| git.branch.as_str()) == Some("feat/lines")
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(height(cx), px(tall_tab_height(ui_font_size)));

        // Someone made the last commit: their initials sit on the icon,
        // GitHub having no picture to give here.
        workspace.update(cx, |workspace, cx| {
            let git = workspace.git.get_mut(&id).unwrap();
            assert_eq!(git.author, None);
            git.author = Some(Author {
                name: "Ada Lovelace".to_string(),
                initials: "AL".to_string(),
                picture: None,
            });
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(height(cx), px(tall_tab_height(ui_font_size)));

        // A branch too long for its line slides, only under the pointer.
        let sliding = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
            drawn_bounds("sliding-branch", cx).is_some()
        };
        workspace.update(cx, |workspace, cx| {
            let git = workspace.git.get_mut(&id).unwrap();
            git.branch = "feat/a-branch-whose-name-goes-on-and-on-past-the-sidebar".to_string();
            cx.notify();
        });
        assert!(!sliding(cx));
        workspace.update(cx, |workspace, cx| {
            workspace.hovered_tab = Some(id);
            cx.notify();
        });
        // GPUI keeps the bounds of what it drew in an earlier frame: once
        // seen, the slide cannot be told gone this way.
        assert!(sliding(cx));
        workspace.update(cx, |workspace, cx| {
            workspace.hovered_tab = None;
            cx.notify();
        });

        // Compact, each tab keeps to one line.
        workspace.update(cx, |workspace, cx| {
            workspace.settings.sidebar.compact = true;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(height(cx), px(tab_height(ui_font_size)));
        daemon.shutdown();
    }

    #[test]
    fn a_terminals_prompt_takes_the_room_of_a_sphere() {
        // As wide and tall: centered in the same room, its pixels fall on
        // the columns and rows of the spheres above and below.
        assert_eq!(prompt_size(), (SPHERE_SIZE, SPHERE_SIZE));
        assert!(PROMPT.iter().all(|row| row.len() == PROMPT.len()));
    }

    #[test]
    fn a_terminals_prompt_is_gray_with_a_white_pixel_at_its_top_left() {
        let gray = rgb(0x6c7086);
        let white = sphere_color(gray, pixel_sphere::SHINE);
        let colors = prompt_colors(gray, None);
        let whites: Vec<_> = colors.iter().filter(|(_, color)| *color == white).collect();
        assert_eq!(whites.len(), 1);
        assert_eq!(
            whites[0].0,
            pixel_sphere::square(0, 0, f64::from(SPHERE_SIZE))
        );
        assert!(
            colors
                .iter()
                .all(|(_, color)| [white, 0x6c7086].contains(color))
        );
        // A band crossing it leaves the white one white.
        let swept = prompt_colors(gray, Some((0xffffff, 0.3)));
        assert_eq!(swept[0], colors[0]);
    }

    #[test]
    fn a_band_of_light_crosses_a_working_title() {
        let width = 200.0;
        // In its middle, out of it, and coming in from the left at first.
        let band = width * SHIMMER_TITLE_BAND;
        let at_middle = |x: f32| (x + band / 2.0) / (width + band);
        assert_eq!(shimmer_light(100.0, width, at_middle(100.0)), 1.0);
        assert_eq!(shimmer_light(190.0, width, at_middle(100.0)), 0.0);
        assert_eq!(shimmer_light(0.0, width, 0.0), 0.0);
        assert!(shimmer_light(0.0, width, 0.1) > 0.0);
        // A short title still gets a band a few letters wide.
        assert!(shimmer_light(30.0, 40.0, 0.5) > 0.0);
    }

    #[test]
    fn a_working_title_is_dimmed_out_of_the_band() {
        // As GPUI draws a glyph: the highlight laid over the text's style.
        let drawn = |lit: f32, fade: f32| {
            let style = gpui::TextStyle {
                color: rgb(0xcdd6f4).into(),
                ..gpui::TextStyle::default()
            };
            style
                .highlight(shimmer_style(rgb(0xcdd6f4), lit, fade))
                .color
                .a
        };
        assert!((drawn(1.0, 0.0) - 1.0).abs() < 1e-3);
        assert!((drawn(0.0, 0.0) - SHIMMER_DIM).abs() < 1e-3);
        assert!(drawn(1.0, 0.5) < 0.51);
    }

    #[gpui::test]
    fn a_tab_where_claude_starts_working_moves_up_and_stays(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("activity-order");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in 2..=3 {
            cx.simulate_keystrokes("cmd-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        let folder = config.state_dir.display().to_string();
        workspace.update(cx, |workspace, cx| {
            let ids: Vec<SessionId> = workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect();
            workspace.edit_groups(|groups| groups.add_project(folder.clone()), cx);
            for id in ids {
                workspace.move_to_section(id, &Section::Project(folder.clone()), cx);
            }
        });
        let project = |workspace: &Workspace| {
            let sections = workspace.arranged_tabs();
            sections
                .into_iter()
                .find(|(section, _)| matches!(section, Section::Project(_)))
                .map(|(_, tabs)| tabs)
                .unwrap_or_default()
        };
        wait_until(&workspace, cx, |workspace, _| project(workspace).len() == 3);
        let [a, b, c]: [SessionId; 3] = workspace
            .read_with(cx, |workspace, _| project(workspace))
            .try_into()
            .unwrap();
        let set = set_claude_state;
        // Claude starts in the last tab: it goes first.
        workspace.update(cx, |workspace, cx| {
            set(workspace, c, ClaudeState::Working, cx)
        });
        wait_until(&workspace, cx, |workspace, _| {
            project(workspace) == [c, a, b]
        });
        // Done there, it stays; a run starting in another goes above it.
        workspace.update(cx, |workspace, cx| set(workspace, c, ClaudeState::Done, cx));
        workspace.update(cx, |workspace, cx| {
            set(workspace, b, ClaudeState::Working, cx)
        });
        wait_until(&workspace, cx, |workspace, _| {
            project(workspace) == [b, c, a]
        });
        daemon.shutdown();
    }

    /// The daemon's lists carry no state in tests: it is set by hand, as the
    /// hooks would.
    fn set_claude_state(
        workspace: &mut Workspace,
        id: SessionId,
        state: ClaudeState,
        cx: &mut Context<Workspace>,
    ) {
        let before = workspace.sessions.clone();
        for session in &mut workspace.sessions {
            if session.id == id {
                session.claude_state = Some(state);
            }
        }
        workspace.bring_up_started_runs(&before, cx);
    }

    #[gpui::test]
    fn a_loose_tab_where_claude_starts_working_moves_up_a_pinned_one_does_not(
        cx: &mut TestAppContext,
    ) {
        let (daemon, config) = start_daemon("activity-order-loose");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in 2..=4 {
            cx.simulate_keystrokes("cmd-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        let [a, b, c, d]: [SessionId; 4] = workspace
            .read_with(cx, |workspace, _| {
                workspace
                    .sessions
                    .iter()
                    .map(|session| session.id)
                    .collect::<Vec<_>>()
            })
            .try_into()
            .unwrap();
        workspace.update(cx, |workspace, cx| {
            for id in [a, b] {
                workspace.edit_groups(|groups| groups.place(id, &Section::Pinned), cx);
            }
        });
        let section = |workspace: &Workspace, wanted: Section| {
            let sections = workspace.arranged_tabs();
            sections
                .into_iter()
                .find(|(section, _)| *section == wanted)
                .map(|(_, tabs)| tabs)
                .unwrap_or_default()
        };
        wait_until(&workspace, cx, |workspace, _| {
            section(workspace, Section::Pinned) == [a, b]
                && section(workspace, Section::Loose) == [c, d]
        });

        // Claude starts in the last loose tab: it goes first, and stays.
        workspace.update(cx, |workspace, cx| {
            set_claude_state(workspace, d, ClaudeState::Working, cx)
        });
        wait_until(&workspace, cx, |workspace, _| {
            section(workspace, Section::Loose) == [d, c]
        });
        workspace.update(cx, |workspace, cx| {
            set_claude_state(workspace, d, ClaudeState::Done, cx)
        });
        // A pinned one stays where it was put.
        workspace.update(cx, |workspace, cx| {
            set_claude_state(workspace, b, ClaudeState::Working, cx)
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(section(workspace, Section::Pinned), [a, b]);
            assert_eq!(section(workspace, Section::Loose), [d, c]);
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_waiting_tab_can_be_clicked_whatever_its_animation(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("click-waiting");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2 && workspace.active_session(cx) != Some(first)
        });
        let second = workspace.read_with(cx, |workspace, _| workspace.sessions[1].id);
        for animation in [
            WaitingAnimation::Shake,
            WaitingAnimation::ShakeTint,
            WaitingAnimation::Glow,
        ] {
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.activate(second, window, cx);
                workspace.settings.sidebar.waiting_animation = animation;
                workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear());
            click(tab_center(0), cx);
            wait_until(&workspace, cx, |workspace, cx| {
                workspace.active_session(cx) == Some(first)
            });
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn right_clicking_a_claude_tab_opens_its_menu(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("tab-menu");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let menu = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| {
                workspace.menu.clone().map(|(target, _)| target)
            })
        };

        right_click(tab_center(0), cx);
        assert_eq!(menu(cx), Some(MenuTarget::Tab(first)));
        // A click elsewhere closes it.
        cx.update(|window, cx| window.draw(cx).clear());
        click(point(px(400.0), px(300.0)), cx);
        assert_eq!(menu(cx), None);

        // With a daemon that keeps no groups, a plain shell has nothing to
        // offer, and the list has no labels.
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        workspace.update(cx, |workspace, _| workspace.groups = None);
        cx.update(|window, _| window.refresh());
        cx.update(|window, cx| window.draw(cx).clear());
        let labels = point(px(0.0), px(2.0 * (SECTION_HEIGHT + 2.0)));
        right_click(tab_center(1) - labels, cx);
        assert_eq!(menu(cx), None);
        right_click(tab_center(0) - labels, cx);
        assert_eq!(menu(cx), Some(MenuTarget::Tab(first)));
        daemon.shutdown();
    }

    /// A row of the list, to find where it is.
    enum Row {
        Label,
        Project,
        Tab,
    }

    /// The middle of the last of `rows`, which start at the top of the list.
    fn row_center(rows: &[Row]) -> gpui::Point<gpui::Pixels> {
        let height = |row: &Row| match row {
            Row::Label => SECTION_HEIGHT,
            Row::Project => ROW_HEIGHT,
            Row::Tab => tab_height(Settings::default().ui_font_size),
        };
        let (last, above) = rows.split_last().unwrap();
        let above: f32 = above.iter().map(|row| height(row) + 2.0).sum();
        point(px(60.0), px(HEADER_HEIGHT + above + height(last) / 2.0))
    }

    /// Right-clicks, then clicks the first line of the menu.
    fn first_menu_item(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        right_click(position, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        click(position + point(px(16.0), px(16.0)), cx);
        cx.update(|window, cx| window.draw(cx).clear());
    }

    #[gpui::test]
    fn tabs_are_filed_under_projects_and_pinned(cx: &mut TestAppContext) {
        use Row::{Label, Project, Tab};
        let (daemon, config) = start_daemon("projects");
        let folder = config.state_dir.join("my project");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.display().to_string();
        let in_project = Section::Project(folder.clone());
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let section = |id: SessionId, cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| {
                workspace.groups.as_ref().unwrap().section(id)
            })
        };
        let active = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap())
        };

        // The project's plus opens a Claude tab in its folder, filed there.
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.add_project(folder.clone()), cx);
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
        let project_row = row_center(&[Label, Project]);
        let plus = point(
            sidebar.right() - px(LIST_PADDING_X + TAB_PADDING_X + CLOSE_BUTTON_SIZE / 2.0),
            project_row.y,
        );
        cx.simulate_mouse_move(plus, None, Modifiers::none());
        cx.update(|window, cx| window.draw(cx).clear());
        click(plus, cx);
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let second = active(cx);
        assert_ne!(second, first);
        assert_eq!(section(second, cx), in_project);
        assert_eq!(section(first, cx), Section::Loose);
        workspace.read_with(cx, |workspace, _| {
            let session = workspace.sessions.iter().find(|s| s.id == second).unwrap();
            assert_eq!(session.kind, SessionKind::Claude);
            assert!(session.cwd.ends_with("my project"), "{}", session.cwd);
        });

        // The shortcuts follow the sidebar, where the project comes first.
        cx.simulate_keystrokes("cmd-2");
        assert_eq!(active(cx), first);
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(active(cx), second);

        // Folded, its tab is out of reach of the shortcuts...
        click(project_row, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(active(cx), first);
        cx.simulate_keystrokes("cmd-shift-]");
        assert_eq!(active(cx), first);
        // ...and showing it unfolds the project.
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate(second, window, cx);
            assert!(!workspace.groups.as_ref().unwrap().is_collapsed(&in_project));
        });
        cx.update(|window, cx| window.draw(cx).clear());

        // Dropped on the project's row, the other tab joins it, at the end.
        drag(
            row_center(&[Label, Project, Tab, Label, Tab]),
            project_row,
            cx,
        );
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions.last().map(|session| session.id) == Some(first)
        });
        assert_eq!(section(first, cx), in_project);
        // Dropped below the list, it leaves it.
        drag(
            row_center(&[Label, Project, Tab, Tab]),
            row_center(&[Label, Project, Tab, Tab, Tab, Tab]),
            cx,
        );
        assert_eq!(section(first, cx), Section::Loose);
        cx.update(|window, cx| window.draw(cx).clear());

        // Pinned from the menu, a tab goes on top and knows its project.
        first_menu_item(row_center(&[Label, Project, Tab]), cx);
        assert_eq!(section(second, cx), Section::Pinned);
        // The app relaunched finds the same arrangement.
        let groups = workspace.read_with(cx, |workspace, _| workspace.groups.clone());
        let (again, cx) = open_workspace(&config, cx);
        wait_until(&again, cx, |workspace, _| workspace.groups == groups);
        let cx = &mut *cx;
        wait_until(&again, cx, |workspace, _| workspace.sessions.len() == 2);
        first_menu_item(row_center(&[Label, Tab]), cx);
        again.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.groups.as_ref().unwrap().section(second),
                in_project
            );
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_click_that_just_misses_the_plus_button_does_not_fold_the_project(cx: &mut TestAppContext) {
        use Row::{Label, Project};
        let (daemon, config) = start_daemon("plus-zone");
        let folder = config.state_dir.join("my project");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.display().to_string();
        let in_project = Section::Project(folder.clone());
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.add_project(folder), cx);
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
        let middle = row_center(&[Label, Project]).y;
        let row_right = sidebar.right() - px(LIST_PADDING_X);
        let button_left = row_right - px(TAB_PADDING_X + CLOSE_BUTTON_SIZE);
        let edge = px(ROW_HEIGHT / 2.0 - 1.0);
        let folded = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| {
                workspace.groups.as_ref().unwrap().is_collapsed(&in_project)
            })
        };

        // Right of the button, above it, under it, and in the gap on its left.
        let around = [
            point(row_right - px(1.0), middle),
            point(button_left + px(10.0), middle - edge),
            point(button_left + px(10.0), middle + edge),
            point(button_left - px(ICON_GAP - 1.0), middle),
        ];
        for (index, position) in around.into_iter().enumerate() {
            cx.simulate_mouse_move(position, None, Modifiers::none());
            cx.update(|window, cx| window.draw(cx).clear());
            click(position, cx);
            assert!(!folded(cx), "folded by the click {index}");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == index + 2
            });
            cx.update(|window, cx| window.draw(cx).clear());
        }

        // Pressed on the button and released next to it: nothing happens.
        let inside = point(button_left + px(1.0), middle);
        let outside = point(button_left - px(ICON_GAP + 1.0), middle);
        cx.simulate_mouse_move(inside, None, Modifiers::none());
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
        assert!(!folded(cx), "folded by a press on the button");

        // The rest of the row still folds the project.
        click(outside, cx);
        assert!(folded(cx));
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_drafts_have_a_label_of_their_own(cx: &mut TestAppContext) {
        use Row::{Label, Project, Tab};
        let (daemon, config) = start_daemon("draft-label");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let terminal = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        cx.simulate_keystrokes("cmd-n");
        let click_row = |rows: &[Row], cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
            click(row_center(rows), cx);
            workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap())
        };
        // Projects, then the tabs, then the drafts.
        assert_eq!(click_row(&[Label, Label, Tab], cx), terminal);
        assert!(is_draft(click_row(&[Label, Label, Tab, Label, Tab], cx)));

        // No label for the tabs once they are all in a project.
        let folder = config.state_dir.display().to_string();
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.add_project(folder.clone()), cx);
            workspace.move_to_section(terminal, &Section::Project(folder), cx);
        });
        assert_eq!(click_row(&[Label, Project, Tab], cx), terminal);
        assert!(is_draft(click_row(&[Label, Project, Tab, Label, Tab], cx)));
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_bottom_bar_floats_over_the_end_of_the_list(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("bottom-bar");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_resize(size(px(900.0), px(330.0)));
        for count in 2..=8 {
            cx.simulate_keystrokes("cmd-alt-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        cx.simulate_keystrokes("cmd-1");
        cx.update(|window, cx| window.draw(cx).clear());
        let active = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap())
        };
        let first = active(cx);
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
        // Between the two buttons, over a tab: the click is the bar's.
        let bar = point(
            sidebar.center().x,
            sidebar.bottom() - px(BOTTOM_BAR_HEIGHT / 2.0),
        );
        let under = (0..8).any(|index| {
            let name = Box::leak(format!("tab-{index}").into_boxed_str());
            drawn_bounds(name, cx).is_some_and(|tab| tab.contains(&bar))
        });
        assert!(under, "no tab under the bar");
        click(bar, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(active(cx), first);
        // Above the buttons, in the fade, tabs can still be clicked.
        click(bar - point(px(0.0), px(BOTTOM_BAR_HEIGHT)), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        assert_ne!(active(cx), first);
        // Scrolled to the end, the last tab is clear of the fade.
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: tab_center(0),
            delta: gpui::ScrollDelta::Lines(point(0.0, -100.0)),
            ..gpui::ScrollWheelEvent::default()
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let last = drawn_bounds("tab-7", cx).expect("the last tab is drawn");
        assert!(
            last.bottom() <= sidebar.bottom() - px(BOTTOM_FADE_HEIGHT),
            "{last:?} under the fade of {sidebar:?}"
        );
        daemon.shutdown();
    }

    #[gpui::test]
    fn alt_makes_the_plus_buttons_open_a_shell(cx: &mut TestAppContext) {
        use Row::{Label, Project};
        let (daemon, config) = start_daemon("alt-plus");
        let folder = config.state_dir.join("my project");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.display().to_string();
        let in_project = Section::Project(folder.clone());
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.add_project(folder), cx);
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let sidebar = cx.update(|window, cx| workspace.read(cx).sidebar_bounds(window));
        // The kind, section and folder of the tab opened last.
        let opened = |count: usize, cx: &mut VisualTestContext| {
            wait_until(&workspace, cx, |workspace, cx| {
                workspace.sessions.len() == count
                    && workspace.active_session(cx) == workspace.sessions.last().map(|s| s.id)
            });
            cx.update(|window, cx| window.draw(cx).clear());
            workspace.read_with(cx, |workspace, _| {
                let session = workspace.sessions.last().unwrap();
                let section = workspace.groups.as_ref().unwrap().section(session.id);
                (session.kind, section, session.cwd.ends_with("my project"))
            })
        };

        let project_row = row_center(&[Label, Project]);
        let plus = point(
            sidebar.right() - px(LIST_PADDING_X + TAB_PADDING_X + CLOSE_BUTTON_SIZE / 2.0),
            project_row.y,
        );
        cx.simulate_mouse_move(plus, None, Modifiers::none());
        cx.simulate_modifiers_change(Modifiers::alt());
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(workspace.read_with(cx, |workspace, _| workspace.alt_held));
        cx.simulate_click(plus, Modifiers::alt());
        assert_eq!(
            opened(2, cx),
            (SessionKind::Shell, in_project.clone(), true)
        );

        // The second line of the project's menu does the same.
        cx.simulate_modifiers_change(Modifiers::none());
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(!workspace.read_with(cx, |workspace, _| workspace.alt_held));
        right_click(project_row, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        click(project_row + point(px(16.0), px(44.0)), cx);
        assert_eq!(opened(3, cx), (SessionKind::Shell, in_project, true));

        // The plus of the bottom bar: in no project.
        let inset = px(BOTTOM_BAR_PADDING + ROW_HEIGHT / 2.0);
        let bottom_plus = point(sidebar.left() + inset, sidebar.bottom() - inset);
        cx.simulate_mouse_move(bottom_plus, None, Modifiers::none());
        assert!(workspace.read_with(cx, |workspace, _| workspace.new_tab_hovered));
        cx.simulate_click(bottom_plus, Modifiers::alt());
        assert_eq!(opened(4, cx), (SessionKind::Shell, Section::Loose, false));
        cx.simulate_click(bottom_plus, Modifiers::none());
        assert_eq!(opened(5, cx), (SessionKind::Claude, Section::Loose, false));
        daemon.shutdown();
    }

    #[gpui::test]
    fn dragging_a_project_moves_it_with_its_tabs(cx: &mut TestAppContext) {
        use Row::{Label, Project, Tab};
        let (daemon, config) = start_daemon("project-drag");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        workspace.update(cx, |workspace, cx| {
            let id = workspace.sessions[0].id;
            workspace.edit_groups(
                |groups| {
                    for path in ["/a", "/b", "/c"] {
                        groups.add_project(path.to_string());
                    }
                    groups.place(id, &Section::Project("/b".to_string()));
                },
                cx,
            );
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let order = |workspace: &Workspace| -> Vec<String> {
            let projects = &workspace.groups.as_ref().unwrap().projects;
            projects
                .iter()
                .map(|project| project.path.clone())
                .collect()
        };
        let check = |expected: [&str; 3], cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, _| {
                assert_eq!(order(workspace), expected);
                // A drag is not a click: nothing folds.
                let groups = workspace.groups.as_ref().unwrap();
                assert!(groups.projects.iter().all(|project| !project.collapsed));
            });
            cx.update(|window, cx| window.draw(cx).clear());
        };

        // Held over the tab of the next project: a line after that project;
        // over itself, none. Dropped there, it stays and the line goes.
        let first = row_center(&[Label, Project]);
        let next_tab = row_center(&[Label, Project, Project, Tab]);
        let none = Modifiers::none();
        cx.simulate_mouse_down(first, MouseButton::Left, none);
        hold_over(first + point(px(0.0), px(6.0)), &workspace, cx);
        assert_eq!(
            hold_over(next_tab, &workspace, cx),
            Some(DropLine {
                target: DropTarget::Project(1),
                after: true,
            })
        );
        assert_eq!(hold_over(first, &workspace, cx), None);
        cx.simulate_mouse_up(first, MouseButton::Left, none);
        check(["/a", "/b", "/c"], cx);
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.drop_line),
            None
        );

        // Down, onto the tab of the next project: it lands after both.
        drag(first, next_tab, cx);
        check(["/b", "/a", "/c"], cx);
        // Up from the end, onto the first row.
        drag(
            row_center(&[Label, Project, Tab, Project, Project]),
            first,
            cx,
        );
        check(["/c", "/b", "/a"], cx);
        // Onto itself, or out of the projects: it stays.
        drag(first, first + point(px(10.0), px(0.0)), cx);
        check(["/c", "/b", "/a"], cx);
        drag(first, row_center(&[Label]), cx);
        check(["/c", "/b", "/a"], cx);

        // The app relaunched finds the same order.
        let (again, cx) = open_workspace(&config, cx);
        wait_until(&again, cx, |workspace, _| {
            workspace.groups.is_some() && order(workspace) == ["/c", "/b", "/a"]
        });
        daemon.shutdown();
    }

    #[test]
    fn projects_with_the_same_name_show_their_path() {
        let mut groups = crate::groups::Groups::default();
        for path in ["/a/web", "/b/web", "/b/api"] {
            groups.add_project(path.to_string());
        }
        let labels: Vec<String> = groups
            .projects
            .iter()
            .map(|project| project_label(&groups.projects, project))
            .collect();
        assert_eq!(labels, ["/a/web", "/b/web", "api"]);
    }

    #[test]
    fn a_folded_project_shows_the_tab_that_needs_the_user_first() {
        use ClaudeState::{Done, Waiting, Working};
        let state = |states: &[ClaudeState]| project_state(states.iter().copied());
        assert_eq!(state(&[Working, Waiting, Working]), Some(Waiting));
        assert_eq!(state(&[Done, Working]), Some(Working));
        assert_eq!(state(&[Done]), None);
        assert_eq!(state(&[]), None);
    }

    fn double_click(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
    }

    #[gpui::test]
    fn double_click_renames_a_tab(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("rename");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let automatic = workspace.read_with(cx, |workspace, _| workspace.sessions[0].title.clone());
        assert_eq!(automatic, "w-rename");
        let title_becomes = |expected: &'static str, cx: &mut VisualTestContext| {
            wait_until(&workspace, cx, move |workspace, _| {
                workspace.renaming.is_none() && workspace.sessions[0].title == expected
            });
        };

        // Typing replaces the selected title; enter commits.
        double_click(tab_center(0), cx);
        assert!(workspace.read_with(cx, |workspace, _| workspace.renaming.is_some()));
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_input("résumé!");
        cx.simulate_keystrokes("backspace enter");
        title_becomes("résumé", cx);
        // The keyboard is back in the terminal.
        cx.simulate_input("echo back-$((2+3))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("back-5")
        });

        // Escape leaves the name alone.
        double_click(tab_center(0), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_input("discarded");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        title_becomes("résumé", cx);

        // A click in the name places the caret there: the tab neither takes
        // it as its own nor ends the rename.
        double_click(tab_center(0), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        click(tab_center(0), cx);
        assert!(workspace.read_with(cx, |workspace, _| workspace.renaming.is_some()));
        cx.simulate_input("+");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| {
            workspace.renaming.is_none() && workspace.sessions[0].title.contains('+')
        });
        let title = workspace.read_with(cx, |workspace, _| workspace.sessions[0].title.clone());
        assert!(!title.starts_with('+') && !title.ends_with('+'), "{title}");
        assert_eq!(title.replace('+', ""), "résumé");

        // Emptying the name brings the automatic title back.
        double_click(tab_center(0), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_keystrokes("backspace enter");
        title_becomes("w-rename", cx);
        daemon.shutdown();
    }

    fn drag(
        from: gpui::Point<gpui::Pixels>,
        to: gpui::Point<gpui::Pixels>,
        cx: &mut VisualTestContext,
    ) {
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        // A first small move starts the drag, the second brings it over the
        // target.
        cx.simulate_mouse_move(from + point(px(0.0), px(6.0)), MouseButton::Left, none);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_mouse_up(to, MouseButton::Left, none);
    }

    #[gpui::test]
    fn dragging_a_tab_reorders_the_list(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("drag");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in [2, 3] {
            cx.simulate_keystrokes("cmd-alt-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        let ids = |workspace: &Workspace| -> Vec<SessionId> {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        };
        let before = workspace.read_with(cx, |workspace, _| ids(workspace));
        let active = workspace.read_with(cx, |workspace, cx| workspace.active_session(cx));

        // First tab onto the third: it lands after it.
        drag(tab_center(0), tab_center(2), cx);
        let expected = vec![before[1], before[2], before[0]];
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == expected);
        // Last tab onto the first: it lands before it.
        drag(tab_center(2), tab_center(0), cx);
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == before);
        // Dropped in the empty space under the tabs: goes last.
        drag(tab_center(0), tab_center(6), cx);
        let expected = vec![before[1], before[2], before[0]];
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == expected);
        // Dropped in the gap between the first two tabs: it goes by the
        // nearest one, not to the end.
        let height = tab_height(Settings::default().ui_font_size);
        let gap = tab_center(0) + point(px(0.0), px((height + ROW_GAP) / 2.0));
        drag(tab_center(2), gap, cx);
        let expected = vec![before[1], before[0], before[2]];
        wait_until(&workspace, cx, |workspace, _| ids(workspace) == expected);
        // Reordering never changes which tab is on screen.
        assert_eq!(
            workspace.read_with(cx, |workspace, cx| workspace.active_session(cx)),
            active
        );
        daemon.shutdown();
    }

    /// Moves the mouse, its button held, to `position`; tells where the drop
    /// line is then.
    fn hold_over(
        position: gpui::Point<gpui::Pixels>,
        workspace: &gpui::Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> Option<DropLine> {
        cx.simulate_mouse_move(position, MouseButton::Left, Modifiers::none());
        cx.update(|window, cx| window.draw(cx).clear());
        workspace.read_with(cx, |workspace, _| workspace.drop_line)
    }

    #[gpui::test]
    fn a_dragged_tab_shows_where_it_will_land(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("drop-line");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in [2, 3] {
            cx.simulate_keystrokes("cmd-alt-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count
            });
        }
        let none = Modifiers::none();
        let move_to = |position, cx: &mut VisualTestContext| hold_over(position, &workspace, cx);
        let line = |index, after| {
            Some(DropLine {
                target: DropTarget::Tab(index),
                after,
            })
        };

        // The middle tab, moved down over the last one: after it; up over the
        // first: before it.
        cx.simulate_mouse_down(tab_center(1), MouseButton::Left, none);
        move_to(tab_center(1) + point(px(0.0), px(6.0)), cx);
        assert_eq!(move_to(tab_center(2), cx), line(2, true));
        assert_eq!(move_to(tab_center(0), cx), line(0, false));
        // Over itself, or out of the tabs: nowhere.
        assert_eq!(move_to(tab_center(1), cx), None);
        move_to(tab_center(0), cx);
        assert_eq!(move_to(tab_center(6), cx), None);
        // Dropped: the line goes with the drag.
        move_to(tab_center(2), cx);
        cx.simulate_mouse_up(tab_center(2), MouseButton::Left, none);
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.drop_line),
            None
        );
        daemon.shutdown();
    }

    #[test]
    fn a_still_claude_is_gray_unless_it_waits() {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let working = rgb(CLAUDE_COLOR);
        let color = |state| status_color(&theme, state, working);
        assert_eq!(color(Some(ClaudeState::Working)), working);
        assert_eq!(color(Some(ClaudeState::Waiting)), theme.warning);
        assert_eq!(color(Some(ClaudeState::Done)), theme.icon_muted);
        assert_eq!(color(None), theme.icon_muted);
        assert_ne!(theme.warning, theme.icon_muted);
    }

    fn info(kind: SessionKind, title: &str) -> SessionInfo {
        SessionInfo {
            id: 1,
            kind,
            title: title.to_string(),
            cwd: "/".to_string(),
            exited: None,
            claude_state: None,
        }
    }

    #[test]
    fn no_tab_shows_the_glyph_of_claudes_title() {
        fn shown(kind: SessionKind, title: &str) -> String {
            display_title(&info(kind, title)).to_string()
        }
        for prefix in CLAUDE_TITLE_PREFIXES {
            assert_eq!(
                shown(SessionKind::Claude, &format!("{prefix}Fix it")),
                "Fix it"
            );
        }
        assert_eq!(shown(SessionKind::Claude, "Plain"), "Plain");
        // Only the first glyph.
        assert_eq!(shown(SessionKind::Claude, "✳ * notes"), "* notes");
        // A Claude started by hand in a terminal tab sets the same titles.
        for glyph in CLAUDE_TITLE_GLYPHS {
            assert_eq!(
                shown(SessionKind::Shell, &format!("{glyph}Fix it")),
                "Fix it"
            );
        }
        // What a shell may well put there itself stays.
        assert_eq!(shown(SessionKind::Shell, "> prompt"), "> prompt");
        assert_eq!(shown(SessionKind::Shell, "* notes"), "* notes");
    }

    #[test]
    fn a_claude_without_hooks_is_seen_at_work_by_its_title() {
        use ClaudeState::{Done, Waiting, Working};
        let state = |title: &str, hooks: Option<ClaudeState>| {
            claude_state(
                &SessionInfo {
                    claude_state: hooks,
                    ..info(SessionKind::Claude, title)
                },
                true,
            )
        };
        assert_eq!(state("◐ Fix it", None), Some(Working));
        assert_eq!(state("◑ Fix it", None), Some(Working));
        assert_eq!(state("✳ Fix it", None), None);
        // At work again without a new prompt, after a background task.
        assert_eq!(state("◐ Fix it", Some(Done)), Some(Working));
        // The hooks know better when it waits, and when the title is the
        // user's.
        assert_eq!(state("◐ Fix it", Some(Waiting)), Some(Waiting));
        assert_eq!(state("My tab", Some(Working)), Some(Working));
        // Interrupted: still at work for the hooks, at rest for the title.
        assert_eq!(state("✳ Fix it", Some(Working)), Some(Done));
        // In a terminal tab whose shell is back at its prompt, the title left
        // there means nothing.
        assert_eq!(
            claude_state(&info(SessionKind::Shell, "◐ build"), false),
            None
        );
    }

    #[test]
    fn a_shell_left_by_claude_is_not_shown_as_claude() {
        let claude = |title: &str| has_claude(&info(SessionKind::Claude, title), Some("make"));
        assert!(claude("✳ Claude Code"));
        assert!(claude("◐ Fix it"));
        assert!(!claude("me@mac:~/code/ruche"));
        assert!(!claude("ruche"));
        // Under the user's own name, the hooks still tell.
        assert!(has_claude(
            &SessionInfo {
                claude_state: Some(ClaudeState::Done),
                ..info(SessionKind::Claude, "My tab")
            },
            None
        ));
        assert!(!has_claude(
            &SessionInfo {
                exited: Some(None),
                ..info(SessionKind::Claude, "✳ Claude Code")
            },
            Some("2.1.337")
        ));
    }

    #[test]
    fn a_claude_started_by_hand_in_a_terminal_tab_is_shown_as_claude() {
        let terminal = |title: &str| info(SessionKind::Shell, title);
        let runs = Some("make");
        assert!(has_claude(&terminal("✳ Fix it"), runs));
        assert!(has_claude(&terminal("◐ Fix it"), runs));
        assert_eq!(
            claude_state(&terminal("◐ Fix it"), true),
            Some(ClaudeState::Working)
        );
        assert_eq!(claude_state(&terminal("✳ Fix it"), true), None);
        // Claude is gone: the shell is back at its prompt, under the title
        // Claude left.
        assert!(!has_claude(&terminal("✳ Fix it"), None));
        // What a shell may well put there itself.
        assert!(!has_claude(&terminal("> prompt"), runs));
        assert!(!has_claude(&terminal("* notes"), runs));
        assert!(!has_claude(&terminal("cargo build"), runs));
        // Under the name the user gave the tab, Claude is told by its process.
        assert!(has_claude(&terminal("Explos"), Some("2.1.337")));
        assert!(has_claude(&terminal("Explos"), Some("claude")));
        assert!(!has_claude(&terminal("Explos"), Some("vim")));
    }

    #[test]
    fn claude_code_is_told_by_its_process_name() {
        use super::super::processes::is_claude;
        assert!(is_claude("claude"));
        assert!(is_claude("2.1.337"));
        assert!(is_claude("2.2"));
        for other in [
            "node",
            "zsh",
            "2",
            "2.",
            ".1",
            "v2.1.0",
            "2.1.0-beta",
            "python3.12",
        ] {
            assert!(!is_claude(other), "{other}");
        }
    }

    #[test]
    fn the_home_directory_is_a_tilde() {
        assert_eq!(short_path("/Users/me", "/Users/me"), "~");
        assert_eq!(
            short_path("/Users/me/code/ruche", "/Users/me"),
            "~/code/ruche"
        );
        assert_eq!(
            short_path("/Users/meg/code", "/Users/me"),
            "/Users/meg/code"
        );
        assert_eq!(short_path("/tmp", "/Users/me"), "/tmp");
    }

    #[test]
    fn text_fades_over_the_last_pixels() {
        assert_eq!(fade_at(0.0, 100.0), 0.0);
        assert_eq!(fade_at(100.0 - FADE_WIDTH, 100.0), 0.0);
        assert_eq!(fade_at(100.0 - FADE_WIDTH / 2.0, 100.0), 0.5);
        assert_eq!(fade_at(100.0, 100.0), 1.0);
        assert_eq!(fade_at(140.0, 100.0), 1.0);
    }

    #[gpui::test]
    fn a_waiting_tab_stops_calling_once_the_user_is_in_it(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("calls");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let calls = |cx: &mut gpui::VisualTestContext, focused: bool| {
            workspace.update(cx, |workspace, cx| {
                let session = workspace.sessions[0].clone();
                workspace.sessions[0].claude_state = Some(ClaudeState::Waiting);
                workspace.focused = focused.then_some(session.id);
                cx.notify();
                workspace.calls_for_user(&workspace.sessions[0])
            })
        };
        assert!(calls(cx, false));
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(!calls(cx, true));
        cx.update(|window, cx| window.draw(cx).clear());
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_sidebar_follows_the_claude_state(cx: &mut TestAppContext) {
        use crate::protocol::{ClientMessage, HookEvent};
        let (daemon, config) = start_daemon("dot");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.sessions[0].claude_state),
            None
        );

        // Stand in for `ruche hook`, then let the sidebar draw each state
        // (the working dot is animated).
        for (event, expected) in [
            (HookEvent::UserPromptSubmit, Some(ClaudeState::Working)),
            (HookEvent::Notification, Some(ClaudeState::Waiting)),
            (HookEvent::Stop, Some(ClaudeState::Done)),
            (HookEvent::SessionEnd, None),
        ] {
            workspace.update(cx, |workspace, cx| {
                let hook = ClientMessage::Hook {
                    id,
                    event,
                    claude_session_id: None,
                    message: None,
                    cwd: None,
                    config_dir: None,
                    doing: None,
                    checklist: None,
                };
                workspace.send(hook, cx);
            });
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions[0].claude_state == expected
            });
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn clicking_tabs_with_a_split(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("sidebar-split");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // Three tabs; the first and the third share the screen.
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        cx.simulate_keystrokes("cmd-1 cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 3);
        let ids: Vec<SessionId> = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        });
        let on_screen = |workspace: &Workspace| -> Vec<bool> {
            workspace
                .sessions
                .iter()
                .map(|session| workspace.is_on_screen(session.id))
                .collect()
        };
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(on_screen(workspace), [true, false, true]);
            assert_eq!(workspace.active_session(cx), Some(ids[2]));
        });

        // A tab that is on screen: the keyboard goes to its pane, nothing
        // else moves.
        click(tab_center(0), cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.active_session(cx), Some(ids[0]));
            assert_eq!(on_screen(workspace), [true, false, true]);
        });
        // A hidden tab: it replaces the session of the focused pane.
        click(tab_center(1), cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.active_session(cx), Some(ids[1]));
            assert_eq!(on_screen(workspace), [false, true, true]);
        });
        // The sidebar draws the three states.
        cx.update(|window, cx| window.draw(cx).clear());
        daemon.shutdown();
    }
}
