//! Draws one session's screen as a grid of cells.

use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ContentMask, Context, Corner, Corners, ElementInputHandler, EntityInputHandler,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, Font, FontStyle, FontWeight, KeyDownEvent,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels,
    ScrollWheelEvent, SharedString, StrikethroughStyle, TextRun, UTF16Selection, UnderlineStyle,
    Window, actions, anchored, canvas, deferred, div, fill, font, outline, point, prelude::*, px,
    size,
};

use super::claude_pager::{END_DELAY, PAGE_TIMEOUT, SETTLE_DELAY, TO_BOTTOM, conversation};
use super::image_tags::{ImageTags, tags_in};
use super::name_editor::{NameEditor, NameEditorEvent};
use super::prompt_history::{PromptPopup, Told, word_at};
use super::prompt_jump::{PromptJump, Step};
use super::search_bar::{Highlight, SearchBar, Walk, covered_rows};
use crate::keys::{encode_keystroke, encode_paste};
use crate::mouse::{Button, MouseAction, MouseModifiers, encode_mouse, reports_mouse};
use crate::prompt_box;
use crate::protocol::{ClientMessage, Cursor, CursorShape, Frame, Line, Match, SessionId};
use crate::screen::Screen;
use crate::screen_search;
use crate::selection::{CellPoint, Granularity, Selection, exposed_corners};
use crate::settings::Settings;
use crate::spans::{TextSpan, TextStyle, layout_line};
use crate::theme::{TerminalColors, Theme};

actions!(
    terminal,
    [Copy, Paste, Clear, SelectAll, Find, FindNext, FindPrevious]
);

/// The key context terminal shortcuts are bound in.
pub const KEY_CONTEXT: &str = "Terminal";

/// What the view asks of its owner.
pub enum TerminalEvent {
    /// Send this to the daemon.
    Request(ClientMessage),
    /// The popup of the last prompts opened and waits for them.
    PromptHistoryWanted,
    /// Scroll the history to a prompt of the popup, its `index`th: the last
    /// one that reads like `prompt`, `later` of them left out.
    PromptWanted {
        index: usize,
        prompt: String,
        later: usize,
    },
    /// Look for this in the history and on the screen.
    SearchWanted(String),
    /// The search bar took the keyboard.
    SearchFocused,
}

/// How long the search waits to follow what changes on screen.
const SEARCH_INTERVAL: Duration = Duration::from_millis(200);

/// How long one stops typing before Claude Code's conversation is gone through.
const TYPING_DELAY: Duration = Duration::from_millis(400);

/// How long the thumbnail of a pasted image stays, unless the prompt is sent
/// first.
const IMAGE_PREVIEW_DURATION: Duration = Duration::from_secs(6);

/// Largest size of that thumbnail.
const IMAGE_PREVIEW_WIDTH: f32 = 360.0;
const IMAGE_PREVIEW_HEIGHT: f32 = 260.0;

/// Largest size of the picture shown on hovering an `[Image #N]`.
const HOVER_PREVIEW_WIDTH: f32 = 180.0;
const HOVER_PREVIEW_HEIGHT: f32 = 130.0;

/// ctrl-v: what makes Claude Code read an image from the clipboard itself.
const CONTROL_V: u8 = 0x16;

/// `path` as one shell word: a backslash before anything but letters,
/// digits and the punctuation paths are made of, as the macOS Terminal
/// does on a drop.
fn escape_path(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for c in path.chars() {
        if !(c.is_alphanumeric() || "_-./+@%,:=^~".contains(c)) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// What a drop of files types: their paths as shell words, each followed by
/// a space.
pub(super) fn dropped_paths(paths: &[PathBuf]) -> String {
    let words = paths
        .iter()
        .map(|path| escape_path(&path.to_string_lossy()));
    words.map(|word| word + " ").collect()
}

/// Space between the grid and the edges of the terminal area.
pub(super) const PADDING: f32 = 8.0;

/// Line height as a multiple of the font size: Zed's "comfortable" terminal
/// default.
pub(super) const LINE_HEIGHT: f32 = 1.618;

/// Thickness of the beam and underline cursors.
const CURSOR_THICKNESS: f32 = 2.0;

/// Size of one cell, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: Pixels,
    pub height: Pixels,
}

impl CellMetrics {
    pub fn measure(font: &Font, font_size: Pixels, window: &Window) -> CellMetrics {
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(font);
        let width = text_system
            .advance(font_id, font_size, 'm')
            .map(|advance| advance.width)
            .unwrap_or(font_size * 0.6);
        // Whole pixels, so that stacked background rows leave no seam.
        CellMetrics {
            width,
            height: (font_size * LINE_HEIGHT).round(),
        }
    }

    /// How many columns and rows fit in `area`; never less than a terminal
    /// can work with.
    pub fn grid_size(&self, area: gpui::Size<Pixels>) -> (u16, u16) {
        let fit = |available: Pixels, cell: Pixels| (available / cell).floor().clamp(0.0, 10_000.0);
        let cols = fit(area.width, self.width) as u16;
        let rows = fit(area.height, self.height) as u16;
        (cols.max(2), rows.max(1))
    }
}

pub struct TerminalView {
    session: SessionId,
    screen: Screen,
    theme: Theme,
    font: Font,
    font_size: Pixels,
    /// Of the search bar, which is not in the terminal's font.
    ui_font_size: f32,
    option_as_meta: bool,
    focus_handle: FocusHandle,
    /// Text being composed (dead key, input method), shown at the cursor
    /// until it is committed.
    marked_text: Option<String>,
    /// Text to paste once the session's screen is there: how to depends on
    /// what the program asked for.
    pending_paste: Option<String>,
    /// Where the grid was last painted.
    layout: Option<(Bounds<Pixels>, CellMetrics)>,
    /// The grid size the daemon was last told about.
    sent_size: Option<(u16, u16)>,
    /// Whether to keep a new size from the daemon for now.
    resize_held: bool,
    selection: Option<Selection>,
    /// The selection `cmd-a` made of Claude's prompt, as long as it is the
    /// current one: the next key replaces it, as in a text field.
    prompt_selection: Option<Selection>,
    /// Where the left button went down, while a selection drag is possible.
    drag_origin: Option<CellPoint>,
    /// The left button went down for Ruche: until it is up, the program
    /// hears nothing of it.
    owns_press: bool,
    /// A click in Claude Code, held back until the button is up: it may turn
    /// into a selection.
    held_click: Option<(CellPoint, Modifiers)>,
    /// The buttons whose press the program was told about: it hears of their
    /// release, and of no other.
    reported_buttons: Vec<Button>,
    /// The last cell reported to a program tracking the mouse.
    reported_cell: Option<CellPoint>,
    /// Wheel movement not yet turned into whole lines.
    scroll_remainder: f32,
    /// Whether this is a Claude tab: Claude Code takes images from the
    /// clipboard, and leaves dragging to Ruche's selection.
    runs_claude: bool,
    /// The image just pasted, shown as a thumbnail for a moment.
    pasted_image: Option<gpui::ImageSource>,
    /// Which picture each `[Image #N]` of this session stands for; kept by
    /// the workspace, so that it outlives the view.
    image_tags: Rc<RefCell<ImageTags>>,
    /// The `[Image #N]` under the pointer whose picture Ruche knows, and where
    /// its tag starts, in window coordinates.
    hovered_image: Option<(u32, gpui::Point<Pixels>)>,
    /// The last prompts, while the pointer is on the word `history` of Claude
    /// Code's status line, or on them.
    pub(super) prompt_popup: PromptPopup,
    /// The way back to a prompt, while Claude Code scrolls to it.
    prompt_jump: Option<PromptJump>,
    search: Option<SearchBar>,
    /// Reads the file a Finder copy put on the pasteboard; tests replace it,
    /// so as not to depend on the real pasteboard.
    copied_file: fn() -> Option<PathBuf>,
    /// Takes the thumbnail away after a while.
    preview_task: gpui::Task<()>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl TerminalView {
    pub fn new(
        session: SessionId,
        settings: &Settings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> TerminalView {
        TerminalView {
            session,
            screen: Screen::default(),
            theme: theme.clone(),
            font: font(SharedString::from(settings.buffer_font_family.clone())),
            font_size: px(settings.buffer_font_size),
            ui_font_size: settings.ui_font_size,
            option_as_meta: settings.terminal.option_as_meta,
            focus_handle: cx.focus_handle(),
            marked_text: None,
            pending_paste: None,
            layout: None,
            sent_size: None,
            resize_held: false,
            selection: None,
            prompt_selection: None,
            drag_origin: None,
            owns_press: false,
            held_click: None,
            reported_buttons: Vec::new(),
            reported_cell: None,
            scroll_remainder: 0.0,
            runs_claude: false,
            pasted_image: None,
            image_tags: Rc::default(),
            hovered_image: None,
            prompt_popup: PromptPopup::default(),
            prompt_jump: None,
            search: None,
            copied_file: if cfg!(test) {
                || None
            } else {
                super::pasteboard::copied_file
            },
            preview_task: gpui::Task::ready(()),
        }
    }

    /// Takes new settings and theme: fonts, sizes and colors change at the
    /// next paint, which also resizes the session if the cell size changed.
    pub fn apply_settings(&mut self, settings: &Settings, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        self.font = font(SharedString::from(settings.buffer_font_family.clone()));
        self.font_size = px(settings.buffer_font_size);
        self.ui_font_size = settings.ui_font_size;
        self.option_as_meta = settings.terminal.option_as_meta;
        cx.notify();
    }

    /// Tells the view whether it shows a Claude tab.
    pub fn set_runs_claude(&mut self, runs_claude: bool) {
        self.runs_claude = runs_claude;
    }

    /// Keeps the session at its size, whatever the view's, until told
    /// otherwise.
    pub fn hold_resize(&mut self, held: bool, cx: &mut Context<Self>) {
        self.resize_held = held;
        // Laid out again, the view sends the size held back: drawn from the
        // cache, it would not.
        if !held {
            cx.notify();
        }
    }

    /// Hands the view its session's image tags.
    pub fn set_image_tags(&mut self, image_tags: Rc<RefCell<ImageTags>>) {
        self.image_tags = image_tags;
    }

    /// The visible rows as text, one character per cell, so that a column
    /// is a character index.
    fn rows(&self) -> Vec<String> {
        self.screen
            .lines
            .iter()
            .map(|line| line.cells.iter().map(|cell| cell.c).collect())
            .collect()
    }

    /// Columns and rows last announced to the daemon.
    pub fn grid_size(&self) -> Option<(u16, u16)> {
        self.sent_size
    }

    #[cfg(test)]
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    #[cfg(test)]
    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// The middle of a cell, in window coordinates.
    #[cfg(test)]
    pub fn cell_center(&self, row: usize, column: usize) -> gpui::Point<Pixels> {
        let (bounds, metrics) = self.layout.unwrap();
        point(
            bounds.origin.x + metrics.width * (column as f32 + 0.5),
            bounds.origin.y + metrics.height * (row as f32 + 0.5),
        )
    }

    /// Applies a `Snapshot` or an `Update` from the daemon.
    pub fn apply(&mut self, frame: Frame, cx: &mut Context<Self>) {
        if self.selection_is_stale(&frame) {
            self.selection = None;
            self.drag_origin = None;
        }
        self.screen.apply(frame);
        if let Some(text) = self.pending_paste.take() {
            self.paste_text(text, cx);
        }
        if self.image_tags.borrow().is_waiting() {
            let rows = self.rows();
            self.image_tags
                .borrow_mut()
                .observe(rows.iter().map(String::as_str), Instant::now());
        }
        let cols = self.screen.cols as usize;
        if let Some(jump) = &mut self.prompt_jump
            && jump.pager.just_moved(&self.screen.lines, cols)
        {
            self.look_for_prompt_in(SETTLE_DELAY, cx);
        }
        self.search_again_soon(cx);
        if let Some(walk) = self.search.as_mut().and_then(|bar| bar.walk.as_mut())
            && walk.pager.just_moved(&self.screen.lines, cols)
        {
            self.look_for_match_in(SETTLE_DELAY, cx);
        }
        // The status line went elsewhere.
        if let Some(word) = self.prompt_popup.watched_word()
            && self.history_word(word) != Some(word)
        {
            self.prompt_popup.close(cx);
        }
        cx.notify();
    }

    /// Whether `frame` moves or rewrites what the selection covers. The
    /// selection lives on the rows the client holds, so it cannot follow text
    /// that scrolls.
    fn selection_is_stale(&self, frame: &Frame) -> bool {
        let Some(selection) = &self.selection else {
            return false;
        };
        let screen = &self.screen;
        if (frame.cols, frame.rows, frame.display_offset)
            != (screen.cols, screen.rows, screen.display_offset)
        {
            return true;
        }
        let (start, end) = selection.range(&screen.lines, screen.cols as usize);
        frame.lines.iter().any(|(row, line)| {
            let row = *row as usize;
            (start.row..=end.row).contains(&row) && screen.lines.get(row) != Some(line)
        })
    }

    /// The cell under a window position, clamped to the grid.
    fn cell_at(&self, position: gpui::Point<Pixels>) -> Option<CellPoint> {
        let (bounds, metrics) = self.layout?;
        let clamp = |offset: Pixels, cell: Pixels, count: u16| {
            ((offset / cell).floor().max(0.0) as usize).min(count.saturating_sub(1) as usize)
        };
        Some(CellPoint {
            row: clamp(
                position.y - bounds.origin.y,
                metrics.height,
                self.screen.rows,
            ),
            column: clamp(
                position.x - bounds.origin.x,
                metrics.width,
                self.screen.cols,
            ),
        })
    }

    /// Shows the picture of the `[Image #N]` under the pointer, when Ruche
    /// knows it; nothing while a button is held.
    fn hover_image(
        &mut self,
        position: gpui::Point<Pixels>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) {
        let hovered = self
            .layout
            .filter(|(bounds, _)| !pressed && bounds.contains(&position))
            .and_then(|(bounds, metrics)| {
                let cell = self.cell_at(position)?;
                let line = self.screen.lines.get(cell.row)?;
                let row: String = line.cells.iter().map(|cell| cell.c).collect();
                let (columns, number) = tags_in(&row)
                    .into_iter()
                    .find(|(columns, _)| columns.contains(&cell.column))?;
                self.image_tags.borrow().image(number)?;
                let start = point(
                    bounds.origin.x + metrics.width * columns.start as f32,
                    bounds.origin.y + metrics.height * cell.row as f32,
                );
                Some((number, start))
            });
        if hovered != self.hovered_image {
            self.hovered_image = hovered;
            cx.notify();
        }
    }

    /// Where the word `history` of Claude Code's status line starts, if `cell`
    /// is one of its cells.
    fn history_word(&self, cell: CellPoint) -> Option<CellPoint> {
        if !self.runs_claude || self.screen.display_offset != 0 {
            return None;
        }
        word_at(&self.rows(), self.screen.cols as usize, cell)
    }

    /// Opens the popup of the last prompts over that word, and closes it once
    /// the pointer is on neither.
    fn hover_history(
        &mut self,
        position: gpui::Point<Pixels>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) {
        let word = self
            .layout
            .filter(|(bounds, _)| !pressed && bounds.contains(&position))
            .and_then(|_| self.history_word(self.cell_at(position)?));
        if self.prompt_popup.hover(word, cx) {
            cx.emit(TerminalEvent::PromptHistoryWanted);
        }
    }

    /// Scrolls to where Claude Code shows a prompt of the popup. On the
    /// alternate screen the daemon has no history to look into: Claude Code
    /// scrolls by itself.
    pub(super) fn go_to_prompt(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((prompt, later)) = self.prompt_popup.prompt(index) else {
            return;
        };
        if self.screen.mode.alt_screen {
            let mut jump = PromptJump::new(index, prompt, later);
            let key = jump.pager.start_key();
            self.stop_paging();
            self.prompt_jump = Some(jump);
            self.input(key.into(), cx);
            self.look_for_prompt_in(END_DELAY, cx);
        } else {
            cx.emit(TerminalEvent::PromptWanted {
                index,
                prompt: prompt.to_string(),
                later,
            });
        }
    }

    /// Claude Code is no longer scrolled, to a prompt or to a match: the user
    /// does it, or something else is looked for.
    fn stop_paging(&mut self) {
        self.prompt_jump = None;
        if let Some(bar) = &mut self.search {
            bar.walk = None;
            bar.walk_soon = None;
        }
    }

    fn look_for_prompt_in(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if let Some(jump) = &mut self.prompt_jump {
            jump.pager.next = cx.spawn(async move |view, cx| {
                cx.background_executor().timer(delay).await;
                let _ = view.update(cx, Self::look_for_prompt);
            });
        }
    }

    fn look_for_prompt(&mut self, cx: &mut Context<Self>) {
        let cols = self.screen.cols as usize;
        let Some(jump) = &mut self.prompt_jump else {
            return;
        };
        let index = jump.index;
        match jump.look(&self.screen.lines, cols) {
            Step::Press(key) => {
                self.input(key.into(), cx);
                self.look_for_prompt_in(PAGE_TIMEOUT, cx);
            }
            Step::Found => {
                self.prompt_jump = None;
                self.prompt_popup.close(cx);
            }
            Step::NotFound => {
                self.prompt_jump = None;
                self.input(TO_BOTTOM.into(), cx);
                self.prompt_popup.tell(index, Told::NotFound, cx);
            }
        }
    }

    /// Whether mouse events go to the program rather than to the selection.
    /// Holding shift always keeps them for the selection.
    fn mouse_goes_to_program(&self, modifiers: &Modifiers) -> bool {
        reports_mouse(&self.screen.mode) && !modifiers.shift
    }

    fn report_mouse(
        &mut self,
        action: MouseAction,
        cell: CellPoint,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modifiers = MouseModifiers {
            shift: false,
            alt: modifiers.alt,
            control: modifiers.control,
        };
        let report = encode_mouse(action, cell.column, cell.row, modifiers, &self.screen.mode);
        if let Some(bytes) = report {
            self.input(bytes, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let (Some(cell), Some(button)) = (self.cell_at(event.position), button(event.button))
        else {
            return;
        };
        // Claude Code draws a selection of its own in fullscreen mode; in its
        // tabs the left button selects as everywhere else, and Claude only
        // gets plain clicks.
        let tracked = self.mouse_goes_to_program(&event.modifiers);
        if tracked && !(self.runs_claude && button == Button::Left) {
            self.reported_cell = Some(cell);
            self.reported_buttons.push(button);
            self.report_mouse(MouseAction::Press(button), cell, &event.modifiers, cx);
            return;
        }
        if button != Button::Left {
            return;
        }
        self.owns_press = true;
        self.held_click = (tracked && event.click_count <= 1).then_some((cell, event.modifiers));
        // One click arms a drag, two select a word, three a line.
        self.drag_origin = Some(cell);
        self.selection = match event.click_count {
            0 | 1 => None,
            2 => Some(Selection::new(cell, Granularity::Word)),
            _ => Some(Selection::new(cell, Granularity::Line)),
        };
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let pressed = event.pressed_button.is_some();
        self.hover_image(event.position, pressed, cx);
        self.hover_history(event.position, pressed, cx);
        let Some(cell) = self.cell_at(event.position) else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            // Released where nobody told.
            self.owns_press = false;
            self.held_click = None;
        }
        if !self.owns_press && self.mouse_goes_to_program(&event.modifiers) {
            // Programs want one report per cell crossed, not per pixel.
            if self.reported_cell != Some(cell) {
                self.reported_cell = Some(cell);
                let held = event.pressed_button.and_then(button);
                self.report_mouse(MouseAction::Move(held), cell, &event.modifiers, cx);
            }
            return;
        }
        let Some(origin) = self.drag_origin else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag_origin = None;
            return;
        }
        match &mut self.selection {
            Some(selection) => selection.head = cell,
            None if cell != origin => {
                self.selection = Some(Selection {
                    anchor: origin,
                    head: cell,
                    granularity: Granularity::Cell,
                });
                self.held_click = None;
            }
            None => return,
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_origin = None;
        let (Some(cell), Some(button)) = (self.cell_at(event.position), button(event.button))
        else {
            return;
        };
        if button == Button::Left && std::mem::take(&mut self.owns_press) {
            if let Some((cell, mut modifiers)) = self.held_click.take() {
                // Claude Code opens the link under a click with alt, such as
                // the pull request of its footer. Reports cannot tell cmd.
                modifiers.alt |= modifiers.platform;
                self.reported_cell = Some(cell);
                self.report_mouse(MouseAction::Press(button), cell, &modifiers, cx);
                self.report_mouse(MouseAction::Release(button), cell, &modifiers, cx);
            }
            return;
        }
        // A button pressed elsewhere (a popup, the sidebar) is not the
        // program's business, wherever it is released.
        let reported = self
            .reported_buttons
            .iter()
            .position(|reported| *reported == button);
        if let Some(index) = reported {
            self.reported_buttons.remove(index);
            if self.mouse_goes_to_program(&event.modifiers) {
                self.report_mouse(MouseAction::Release(button), cell, &event.modifiers, cx);
            }
        }
    }

    /// The wheel scrolls the history, unless the program tracks the mouse
    /// (it gets wheel reports) or sits on the alternate screen (it gets arrow
    /// keys, as there is no history to scroll there).
    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, metrics)) = self.layout else {
            return;
        };
        let delta = event.delta.pixel_delta(metrics.height).y / metrics.height;
        self.scroll_remainder += delta;
        let lines = self.scroll_remainder.trunc();
        if lines == 0.0 {
            return;
        }
        self.scroll_remainder -= lines;
        let (lines, count) = (lines as i32, lines.abs() as usize);
        let mode = self.screen.mode;
        // The user scrolls: Ruche no longer does.
        self.stop_paging();

        if self.mouse_goes_to_program(&event.modifiers) {
            let Some(cell) = self.cell_at(event.position) else {
                return;
            };
            let action = if lines > 0 {
                MouseAction::WheelUp
            } else {
                MouseAction::WheelDown
            };
            for _ in 0..count {
                self.report_mouse(action, cell, &event.modifiers, cx);
            }
        } else if mode.alt_screen {
            if mode.alternate_scroll {
                let arrow = match (lines > 0, mode.app_cursor) {
                    (true, false) => "\x1b[A",
                    (true, true) => "\x1bOA",
                    (false, false) => "\x1b[B",
                    (false, true) => "\x1bOB",
                };
                self.input(arrow.repeat(count).into_bytes(), cx);
            }
        } else {
            self.scroll_by(lines, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selection) = &self.selection {
            let text = if self.prompt_is_selected() {
                prompt_box::text(&self.screen.lines, (selection.anchor, selection.head))
            } else if self.runs_claude {
                selection.claude_text(&self.screen.lines, self.screen.cols as usize)
            } else {
                selection.text(&self.screen.lines, self.screen.cols as usize)
            };
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    /// `cmd-a` in a Claude tab: selects the text typed in the prompt, which
    /// `cmd-c` copies and the next key replaces.
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.runs_claude || self.screen.display_offset != 0 {
            return;
        }
        let cols = self.screen.cols as usize;
        let Some((start, end)) = prompt_box::typed_range(&self.screen.lines, &self.rows(), cols)
        else {
            return;
        };
        let selection = Selection {
            anchor: start,
            head: end,
            granularity: Granularity::Cell,
        };
        self.selection = Some(selection);
        self.prompt_selection = Some(selection);
        cx.notify();
    }

    fn prompt_is_selected(&self) -> bool {
        self.selection.is_some() && self.selection == self.prompt_selection
    }

    /// Drops the selection of the prompt, if it is the current one. Returns
    /// what to send first, before the key that ends it: ctrl-c, which empties
    /// Claude Code's prompt. Nothing while Claude works, as ctrl-c would then
    /// interrupt it: the key does what it always does.
    fn replace_prompt(&mut self, cx: &mut Context<Self>) -> Option<Vec<u8>> {
        let selected = self.prompt_is_selected();
        self.prompt_selection = None;
        if !selected {
            return None;
        }
        self.selection = None;
        cx.notify();
        let busy = prompt_box::is_busy(&self.rows(), self.screen.cols as usize);
        (!busy).then(|| vec![0x03])
    }

    /// Records where the grid is painted and tells the daemon when the number
    /// of cells that fit changed.
    fn set_layout(&mut self, bounds: Bounds<Pixels>, metrics: CellMetrics, cx: &mut Context<Self>) {
        self.layout = Some((bounds, metrics));
        let (cols, rows) = metrics.grid_size(bounds.size);
        if self.sent_size != Some((cols, rows)) && !self.resize_held {
            self.sent_size = Some((cols, rows));
            cx.emit(TerminalEvent::Request(ClientMessage::Resize {
                id: self.session,
                cols,
                rows,
                cell_width: f32::from(metrics.width).round() as u16,
                cell_height: f32::from(metrics.height).round() as u16,
            }));
        }
    }

    /// Sends bytes to the session, as typed.
    fn input(&self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Request(ClientMessage::Input {
            id: self.session,
            bytes,
        }));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // While composing, every key belongs to the input method.
        if self.marked_text.is_some() {
            return;
        }
        // Sending the prompt ends the preview of what was pasted in it.
        if event.keystroke.key == "enter" && self.pasted_image.take().is_some() {
            cx.notify();
        }
        // The user takes over.
        self.stop_paging();
        let encoded = encode_keystroke(&event.keystroke, &self.screen.mode, self.option_as_meta);
        if let Some(bytes) = encoded {
            let deletes = matches!(event.keystroke.key.as_str(), "backspace" | "delete");
            let bytes = match self.replace_prompt(cx) {
                // The selected prompt goes, rather than one character.
                Some(clear) if deletes => clear,
                // Any other key keeps the prompt; only the selection goes.
                _ => bytes,
            };
            self.input(bytes, cx);
            cx.stop_propagation();
        }
        // Anything else types text and comes back through the input handler.
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = item.text().filter(|text| !text.is_empty()) {
            // A file copied in the Finder comes as its name, without the
            // extension when the Finder hides it: Claude Code cannot tell
            // that it is an image. Its path says so, as on a drop.
            let image_file = (self.copied_file)()
                .filter(|path| self.runs_claude && super::pasteboard::is_image(path));
            if let Some(path) = image_file {
                self.drop_files(&[path], cx);
                return;
            }
            let mut bytes = self.replace_prompt(cx).unwrap_or_default();
            bytes.extend(encode_paste(&text, self.screen.mode.bracketed_paste));
            self.input(bytes, cx);
            return;
        }
        let image = item.into_entries().find_map(|entry| match entry {
            gpui::ClipboardEntry::Image(image) => Some(image),
            gpui::ClipboardEntry::String(_) => None,
        });
        if let Some(image) = image.filter(|_| self.runs_claude) {
            self.paste_image(image, cx);
        }
    }

    /// Pastes text that does not come from the clipboard. In a view just
    /// opened, as soon as the daemon has sent the screen.
    pub fn paste_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.screen.rows == 0 {
            self.pending_paste = Some(text);
        } else {
            self.input(encode_paste(&text, self.screen.mode.bracketed_paste), cx);
        }
    }

    /// Files dropped from the Finder, or an image copied there: their paths
    /// are pasted, escaped for a shell, as other terminals do. Claude Code
    /// turns an image's path into the image, and the thumbnail shows the first
    /// one.
    fn drop_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let text = dropped_paths(paths);
        if text.is_empty() {
            return;
        }
        if self.runs_claude {
            // In order: Claude numbers them as it reads the paths. The
            // thumbnail shows the first.
            let images: Vec<&PathBuf> = paths
                .iter()
                .filter(|path| super::pasteboard::is_image(path))
                .collect();
            for path in &images {
                self.tag_image((*path).clone().into());
            }
            if let Some(first) = images.first() {
                self.show_preview((*first).clone().into(), cx);
            }
        }
        self.input(encode_paste(&text, self.screen.mode.bracketed_paste), cx);
    }

    /// An image cannot travel through a terminal. The program is told to
    /// fetch it from the clipboard itself (ctrl-v), and a thumbnail shows
    /// the user what went in.
    fn paste_image(&mut self, image: gpui::Image, cx: &mut Context<Self>) {
        self.input(vec![CONTROL_V], cx);
        self.hand_over(Arc::new(image).into(), cx);
    }

    /// An image went to Claude: its thumbnail shows for a moment, and the
    /// `[Image #N]` Claude writes for it will show it on hover.
    fn hand_over(&mut self, image: gpui::ImageSource, cx: &mut Context<Self>) {
        self.tag_image(image.clone());
        self.show_preview(image, cx);
    }

    /// Waits for the `[Image #N]` Claude will write for `image`.
    fn tag_image(&mut self, image: gpui::ImageSource) {
        let rows = self.rows();
        self.image_tags.borrow_mut().handed_over(
            image,
            rows.iter().map(String::as_str),
            Instant::now(),
        );
    }

    /// Shows the thumbnail of what was just pasted, for a moment.
    fn show_preview(&mut self, image: gpui::ImageSource, cx: &mut Context<Self>) {
        self.pasted_image = Some(image);
        self.preview_task = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(IMAGE_PREVIEW_DURATION).await;
            let _ = view.update(cx, |view, cx| {
                view.pasted_image = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn clear(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Request(ClientMessage::Clear {
            id: self.session,
        }));
    }
}

/// The search bar.
impl TerminalView {
    /// Opens the bar, or goes back to it, its text selected.
    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.take().map(|bar| bar.query).unwrap_or_default();
        let (text, selection) = (self.theme.text, self.theme.terminal.selection);
        let editor = cx.new(|cx| NameEditor::new(query, text, selection, cx));
        let focus_handle = editor.focus_handle(cx);
        let subscriptions = vec![
            cx.observe(&editor, |view, _, cx| view.search_for_typed(cx)),
            cx.subscribe_in(&editor, window, |view, _, event, window, cx| match event {
                NameEditorEvent::Commit(_) => view.go_to_match(!window.modifiers().shift, cx),
                NameEditorEvent::Cancel => view.close_search(window, cx),
            }),
            cx.on_focus(&focus_handle, window, |_, _, cx| {
                cx.emit(TerminalEvent::SearchFocused);
            }),
        ];
        self.search = Some(SearchBar::new(editor, &self.screen, subscriptions));
        window.focus(&focus_handle);
        self.search_for_typed(cx);
        cx.notify();
    }

    /// Closes the bar and goes back to the latest output.
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some_and(|bar| bar.walked) {
            self.input(TO_BOTTOM.into(), cx);
        }
        self.scroll_by(-(self.screen.display_offset as i32), cx);
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn search_for_typed(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.search else {
            return;
        };
        let typed = bar.editor.read(cx).text();
        if bar.query != typed {
            bar.set_query(typed.to_string());
            self.ask_for_matches(cx);
        }
    }

    /// Whether Claude Code is in its fullscreen mode, where it scrolls by
    /// itself.
    fn claude_scrolls(&self) -> bool {
        self.runs_claude && self.screen.mode.alt_screen
    }

    /// Where `query` is on the screen of a program that has no history. Of
    /// Claude Code's, only the conversation counts.
    fn matches_on_screen(&self, query: &str) -> Vec<Match> {
        let lines = &self.screen.lines;
        let mut matches = screen_search::find(lines, query);
        if self.claude_scrolls() {
            let rows = conversation(lines, self.screen.cols as usize);
            matches.retain(|found| rows.contains(&(found.start.row as usize)));
        }
        matches
    }

    /// Goes through Claude Code's conversation to the next match, which is not
    /// on screen.
    fn walk(&mut self, mut walk: Walk, from_here: bool, cx: &mut Context<Self>) {
        self.stop_paging();
        let Some(bar) = &mut self.search else {
            return;
        };
        let (key, delay) = match from_here {
            true => (walk.pager.page_key(&self.screen.lines), PAGE_TIMEOUT),
            false => (walk.pager.start_key(), END_DELAY),
        };
        bar.walk = Some(walk);
        bar.walked = true;
        self.input(key.into(), cx);
        self.look_for_match_in(delay, cx);
        cx.notify();
    }

    fn look_for_match_in(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if let Some(walk) = self.search.as_mut().and_then(|bar| bar.walk.as_mut()) {
            walk.pager.next = cx.spawn(async move |view, cx| {
                cx.background_executor().timer(delay).await;
                let _ = view.update(cx, |view, cx| {
                    let cols = view.screen.cols as usize;
                    let bar = view.search.as_mut();
                    if let Some((key, delay)) =
                        bar.and_then(|bar| bar.look(&view.screen.lines, cols))
                    {
                        view.input(key.into(), cx);
                        view.look_for_match_in(delay, cx);
                    }
                    cx.notify();
                });
            });
        }
    }

    fn ask_for_matches(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &self.search else {
            return;
        };
        let alt_screen = self.screen.mode.alt_screen;
        let on_screen = alt_screen.then(|| self.matches_on_screen(&bar.query));
        let claude_scrolls = self.claude_scrolls();
        let Some(bar) = &mut self.search else {
            return;
        };
        if bar.query.is_empty() {
            bar.clear();
            cx.notify();
        } else if let Some(matches) = on_screen {
            let is_new = bar.answer(bar.query.clone(), Ok(matches));
            if is_new && claude_scrolls && !bar.has_current() {
                bar.walk_soon = Some(cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(TYPING_DELAY).await;
                    let _ = view.update(cx, |view, cx| {
                        view.walk(Walk::from_bottom(), false, cx);
                    });
                }));
            }
            cx.notify();
        } else if bar.asking {
            bar.ask_again = true;
        } else {
            bar.asking = true;
            cx.emit(TerminalEvent::SearchWanted(bar.query.clone()));
        }
    }

    /// What changes on screen may be a match, or no longer be one.
    fn search_again_soon(&mut self, cx: &mut Context<Self>) {
        // A screen is searched at once.
        if self.screen.mode.alt_screen {
            self.ask_for_matches(cx);
            return;
        }
        if let Some(bar) = &mut self.search
            && bar.refresh.is_none()
            && !bar.query.is_empty()
        {
            bar.refresh = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(SEARCH_INTERVAL).await;
                let _ = view.update(cx, |view, cx| {
                    if let Some(bar) = &mut view.search {
                        bar.refresh = None;
                        view.ask_for_matches(cx);
                    }
                });
            }));
        }
    }

    /// What the daemon answered to `SearchWanted`.
    pub(super) fn set_matches(
        &mut self,
        query: String,
        matches: Result<Vec<Match>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(bar) = &mut self.search else {
            return;
        };
        bar.asking = false;
        // The query may have changed in the meantime.
        let is_new = bar.query == query && bar.answer(query, matches);
        if std::mem::take(&mut bar.ask_again) {
            self.ask_for_matches(cx);
        }
        if is_new {
            self.show_match(cx);
        }
        cx.notify();
    }

    pub(super) fn go_to_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let claude_scrolls = self.claude_scrolls();
        if let Some(bar) = &mut self.search {
            if claude_scrolls && !bar.has_next(forward) {
                if bar.query.is_empty() || bar.walk.is_some() {
                    return;
                }
                match bar.has_current() {
                    true => self.walk(Walk::from_here(!forward), true, cx),
                    false => self.walk(Walk::from_bottom(), false, cx),
                }
                return;
            }
            bar.go(forward);
            self.show_match(cx);
            cx.notify();
        }
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        let covered = self.layout.map_or(0, |(_, metrics)| covered_rows(metrics));
        let bar = self.search.as_ref();
        if let Some(delta) = bar.and_then(|bar| bar.scroll_to_current(&self.screen, covered)) {
            self.scroll_by(delta, cx);
        }
    }

    /// Scrolls the history, towards its top when positive.
    fn scroll_by(&self, delta: i32, cx: &mut Context<Self>) {
        if delta != 0 {
            cx.emit(TerminalEvent::Request(ClientMessage::Scroll {
                id: self.session,
                delta,
            }));
        }
    }
}

fn button(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Left),
        MouseButton::Middle => Some(Button::Middle),
        MouseButton::Right => Some(Button::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// Text input from the platform: typed characters, dead keys and input
/// methods. The terminal has no document; committed text goes straight to the
/// session and only the text being composed is kept.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if !text.is_empty() {
            let mut bytes = self.replace_prompt(cx).unwrap_or_default();
            bytes.extend_from_slice(text.as_bytes());
            self.input(bytes, cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    /// Where the input method should put its candidate window: the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (bounds, metrics) = self.layout?;
        let cursor = self.screen.cursor?;
        let origin = point(
            bounds.origin.x + metrics.width * cursor.column as f32,
            bounds.origin.y + metrics.height * cursor.row as f32,
        );
        Some(Bounds::new(origin, size(metrics.width, metrics.height)))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = Grid {
            lines: self.screen.lines.clone(),
            cursor: self.screen.cursor,
            marked_text: self.marked_text.clone(),
            selection: self.selection,
            highlights: self
                .search
                .as_ref()
                .map(|bar| bar.highlights(&self.screen))
                .unwrap_or_default(),
            cols: self.screen.cols as usize,
            colors: self.theme.terminal.clone(),
            font: self.font.clone(),
            font_size: self.font_size,
            focused: self.focus_handle.is_focused(window),
        };
        let view = cx.entity();
        let focus_handle = self.focus_handle.clone();
        // The thumbnail of a pasted image, in the bottom right corner.
        let preview = self.pasted_image.clone().map(|image| {
            div()
                .absolute()
                .bottom(px(PADDING * 2.0))
                .right(px(PADDING * 2.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .bg(self.theme.terminal.background)
                .border_1()
                .border_color(self.theme.terminal.dim_foreground)
                .shadow_lg()
                .child(
                    gpui::img(image)
                        .max_w(px(IMAGE_PREVIEW_WIDTH))
                        .max_h(px(IMAGE_PREVIEW_HEIGHT))
                        .rounded(px(6.0))
                        .object_fit(gpui::ObjectFit::Contain),
                )
        });
        // The picture of the `[Image #N]` under the pointer, just above it.
        let hovered = self.hovered_image.and_then(|(number, start)| {
            let image = self.image_tags.borrow().image(number)?.clone();
            let popup = div()
                .p(px(4.0))
                .rounded(px(10.0))
                .bg(self.theme.terminal.background)
                .border_1()
                .border_color(self.theme.terminal.dim_foreground)
                .shadow_lg()
                .child(
                    gpui::img(image)
                        .max_w(px(HOVER_PREVIEW_WIDTH))
                        .max_h(px(HOVER_PREVIEW_HEIGHT))
                        .rounded(px(6.0))
                        .object_fit(gpui::ObjectFit::Contain),
                );
            Some(deferred(
                anchored()
                    .position(start - point(px(0.0), px(4.0)))
                    .anchor(Corner::BottomLeft)
                    .snap_to_window_with_margin(px(8.0))
                    .child(popup),
            ))
        });
        // The last prompts, just above the word `history`.
        let layout = self.layout;
        let word_origin = move |cell: CellPoint| {
            let (bounds, metrics) = layout?;
            Some(point(
                bounds.origin.x + metrics.width * cell.column as f32,
                bounds.origin.y + metrics.height * cell.row as f32,
            ))
        };
        let prompts = self.prompt_popup.render(
            word_origin,
            &self.theme,
            &self.font,
            self.font_size,
            window,
            cx,
        );
        let grid_area = div()
            .id("terminal-grid")
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if *hovered {
                    return;
                }
                view.prompt_popup.close_soon(cx);
                if view.hovered_image.take().is_some() {
                    cx.notify();
                }
            }))
            .size_full()
            .p(px(PADDING))
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(Self::select_all))
            .on_drop(cx.listener(|view, files: &ExternalPaths, _, cx| {
                view.drop_files(files.paths(), cx);
            }))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        let font = self.font.clone();
                        let font_size = self.font_size;
                        move |bounds, window, cx| {
                            let metrics = CellMetrics::measure(&font, font_size, window);
                            view.update(cx, |view, cx| view.set_layout(bounds, metrics, cx));
                            metrics
                        }
                    },
                    move |bounds, metrics, window, cx| {
                        let input_handler = ElementInputHandler::new(bounds, view);
                        window.handle_input(&focus_handle, input_handler, cx);
                        grid.paint(bounds, metrics, window, cx);
                    },
                )
                .size_full(),
            );
        let alt_screen = self.screen.mode.alt_screen;
        let search = self
            .search
            .as_ref()
            .map(|bar| bar.render(alt_screen, self.ui_font_size, &self.theme, cx));
        div()
            .relative()
            .size_full()
            .on_action(cx.listener(Self::find))
            // While there is something to go to, from the terminal too.
            .when(search.is_some(), |view| {
                view.on_action(cx.listener(|view, _: &FindNext, _, cx| view.go_to_match(true, cx)))
                    .on_action(
                        cx.listener(|view, _: &FindPrevious, _, cx| view.go_to_match(false, cx)),
                    )
            })
            .child(grid_area)
            .children(preview)
            .children(search)
            .children(hovered)
            .children(prompts)
    }
}

/// Radius of the selection's outer corners.
const SELECTION_RADIUS: Pixels = px(4.0);

const SEARCH_RADIUS: Pixels = px(2.0);

/// Everything one paint needs, detached from the view.
struct Grid {
    lines: Vec<Line>,
    cursor: Option<Cursor>,
    marked_text: Option<String>,
    selection: Option<Selection>,
    /// The text searched for.
    highlights: Vec<Highlight>,
    cols: usize,
    colors: TerminalColors,
    font: Font,
    font_size: Pixels,
    focused: bool,
}

impl Grid {
    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let cell_origin = |row: usize, column: usize| {
            point(
                bounds.origin.x + metrics.width * column as f32,
                bounds.origin.y + metrics.height * row as f32,
            )
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let highlights = self
                .selection
                .map(|selection| selection.highlight_rows(&self.lines, self.cols))
                .unwrap_or_default();
            for (row, line) in self.lines.iter().enumerate() {
                let (backgrounds, texts) = layout_line(line, &self.colors);
                for span in backgrounds {
                    let width = metrics.width * (span.end - span.start) as f32;
                    window.paint_quad(fill(
                        Bounds::new(cell_origin(row, span.start), size(width, metrics.height)),
                        span.color,
                    ));
                }
                for highlight in self.highlights.iter().filter(|found| found.row == row) {
                    let columns = &highlight.columns;
                    let width = metrics.width * columns.len() as f32;
                    let bounds =
                        Bounds::new(cell_origin(row, columns.start), size(width, metrics.height));
                    window.paint_quad(self.search_quad(bounds, highlight.current));
                }
                if let Some(index) = highlights.iter().position(|(other, _)| *other == row) {
                    // Neighbors only count when they are the adjacent rows.
                    let neighbor = |index: Option<usize>, expected: usize| {
                        index
                            .and_then(|index| highlights.get(index))
                            .filter(|(other, _)| *other == expected)
                            .map(|(_, columns)| columns)
                    };
                    let columns = &highlights[index].1;
                    let above = neighbor(index.checked_sub(1), row.wrapping_sub(1));
                    let below = neighbor(Some(index + 1), row + 1);
                    let [top_left, top_right, bottom_right, bottom_left] =
                        exposed_corners(above, columns, below)
                            .map(|rounded| if rounded { SELECTION_RADIUS } else { px(0.0) });
                    let width = metrics.width * columns.len() as f32;
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                cell_origin(row, columns.start),
                                size(width, metrics.height),
                            ),
                            self.colors.selection,
                        )
                        .corner_radii(Corners {
                            top_left,
                            top_right,
                            bottom_right,
                            bottom_left,
                        }),
                    );
                }
                for span in &texts {
                    self.paint_text(span, cell_origin(row, span.column), metrics, window, cx);
                }
            }
            match (self.cursor, &self.marked_text) {
                // Text being composed takes the cursor's place, underlined.
                (Some(cursor), Some(marked_text)) => {
                    let origin = cell_origin(cursor.row as usize, cursor.column as usize);
                    let width = metrics.width * marked_text.chars().count() as f32;
                    window.paint_quad(fill(
                        Bounds::new(origin, size(width, metrics.height)),
                        self.colors.background,
                    ));
                    let span = TextSpan {
                        column: cursor.column as usize,
                        text: marked_text.clone(),
                        style: TextStyle {
                            underline: true,
                            ..self.plain(self.colors.foreground)
                        },
                    };
                    self.paint_text(&span, origin, metrics, window, cx);
                }
                (Some(cursor), None) => self.paint_cursor(cursor, cell_origin, metrics, window, cx),
                (None, _) => {}
            }
        });
    }

    /// What is painted behind a match: the current one stronger, and outlined.
    fn search_quad(&self, bounds: Bounds<Pixels>, current: bool) -> PaintQuad {
        let color = self.colors.search_match;
        let quad = fill(bounds, color).corner_radii(SEARCH_RADIUS);
        if !current {
            return quad;
        }
        let stronger = gpui::Rgba {
            a: (color.a * 2.0).min(0.5).max(color.a),
            ..color
        };
        fill(bounds, stronger)
            .corner_radii(SEARCH_RADIUS)
            .border_widths(px(1.0))
            .border_color(gpui::Rgba { a: 1.0, ..color })
    }

    /// Unadorned text of the given color.
    fn plain(&self, color: gpui::Rgba) -> TextStyle {
        TextStyle {
            color,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
        }
    }

    fn paint_text(
        &self,
        span: &TextSpan,
        origin: gpui::Point<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let style = span.style;
        // Box-drawing and block characters are drawn to fill the cell, so
        // that they join from row to row whatever the line height.
        let mut characters = span.text.chars();
        if let (Some(character), None) = (characters.next(), characters.next())
            && let Some(shapes) =
                crate::box_drawing::shapes(character, metrics.width.into(), metrics.height.into())
        {
            for shape in shapes {
                let color = gpui::Rgba {
                    a: style.color.a * shape.alpha,
                    ..style.color
                };
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + px(shape.x), origin.y + px(shape.y)),
                        size(px(shape.width), px(shape.height)),
                    ),
                    color,
                ));
            }
            return;
        }
        let run = TextRun {
            len: span.text.len(),
            font: Font {
                weight: if style.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if style.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..self.font.clone()
            },
            color: style.color.into(),
            background_color: None,
            underline: style.underline.then_some(UnderlineStyle {
                thickness: px(1.0),
                color: None,
                wavy: false,
            }),
            strikethrough: style.strikeout.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            }),
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(span.text.clone()),
            self.font_size,
            &[run],
            None,
        );
        let _ = shaped.paint(origin, metrics.height, window, cx);
    }

    fn paint_cursor(
        &self,
        cursor: Cursor,
        cell_origin: impl Fn(usize, usize) -> gpui::Point<Pixels>,
        metrics: CellMetrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (row, column) = (cursor.row as usize, cursor.column as usize);
        let cell = self.lines.get(row).and_then(|line| line.cells.get(column));
        let wide = cell.is_some_and(|cell| cell.flags & crate::protocol::flags::WIDE != 0);
        let origin = cell_origin(row, column);
        let cell_size = size(metrics.width * if wide { 2.0 } else { 1.0 }, metrics.height);
        let cell_bounds = Bounds::new(origin, cell_size);
        let color = self.colors.cursor;

        // Without focus every shape becomes a hollow box, as in Zed.
        let shape = if self.focused {
            cursor.shape
        } else {
            CursorShape::HollowBlock
        };
        match shape {
            CursorShape::Block => {
                window.paint_quad(fill(cell_bounds, color));
                // The character under the cursor, redrawn in the background
                // color so that it stays readable.
                if let Some(cell) = cell.filter(|cell| cell.c != ' ') {
                    let mut text = String::from(cell.c);
                    text.extend(&cell.zerowidth);
                    let span = TextSpan {
                        column,
                        text,
                        style: self.plain(self.colors.background),
                    };
                    self.paint_text(&span, origin, metrics, window, cx);
                }
            }
            CursorShape::HollowBlock => {
                window.paint_quad(outline(cell_bounds, color, gpui::BorderStyle::default()));
            }
            CursorShape::Beam => {
                let beam = size(px(CURSOR_THICKNESS), metrics.height);
                window.paint_quad(fill(Bounds::new(origin, beam), color));
            }
            CursorShape::Underline => {
                let underline_origin =
                    point(origin.x, origin.y + metrics.height - px(CURSOR_THICKNESS));
                let underline = size(cell_size.width, px(CURSOR_THICKNESS));
                window.paint_quad(fill(Bounds::new(underline_origin, underline), color));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::claude_pager::{PAGE_DOWN, PAGE_UP, TO_TOP};
    use super::super::prompt_history::{CLOSE_DELAY, GAP, POPUP_MAX_HEIGHT};
    use super::*;
    use crate::protocol::{Cell, Color, flags};

    fn line(cells: Vec<Cell>) -> Line {
        Line {
            cells,
            wrapped: false,
        }
    }

    /// A focused view in a test window, and the requests it emits.
    fn focused_view(
        cx: &mut TestAppContext,
    ) -> (
        gpui::Entity<TerminalView>,
        std::rc::Rc<std::cell::RefCell<Vec<ClientMessage>>>,
        &mut gpui::VisualTestContext,
    ) {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(7, &Settings::default(), &theme, cx));
        let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = requests.clone();
        cx.update(|window, cx| {
            cx.bind_keys([
                gpui::KeyBinding::new("cmd-c", Copy, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-v", Paste, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-shift-k", Clear, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-a", SelectAll, Some(KEY_CONTEXT)),
                gpui::KeyBinding::new("cmd-f", Find, None),
                gpui::KeyBinding::new("cmd-g", FindNext, None),
                gpui::KeyBinding::new("cmd-shift-g", FindPrevious, None),
            ]);
            cx.subscribe(&view, move |_, event: &TerminalEvent, _| match event {
                TerminalEvent::Request(message) => sink.borrow_mut().push(message.clone()),
                TerminalEvent::PromptHistoryWanted => {}
                // As the workspace asks the daemon.
                TerminalEvent::PromptWanted { prompt, later, .. } => {
                    sink.borrow_mut().push(ClientMessage::ScrollToPrompt {
                        id: 7,
                        prompt: prompt.clone(),
                        later: *later as u32,
                    });
                }
                TerminalEvent::SearchWanted(query) => {
                    sink.borrow_mut().push(ClientMessage::Search {
                        id: 7,
                        query: query.clone(),
                    });
                }
                TerminalEvent::SearchFocused => {}
            })
            .detach();
            window.focus(&view.focus_handle(cx));
            window.draw(cx).clear();
        });
        (view, requests, cx)
    }

    fn input(text: &str) -> ClientMessage {
        ClientMessage::Input {
            id: 7,
            bytes: text.as_bytes().to_vec(),
        }
    }

    #[gpui::test]
    fn keys_and_typed_text_become_input(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        cx.simulate_keystrokes("ctrl-c up enter");
        cx.simulate_input("hé");
        assert_eq!(
            requests.take(),
            [
                input("\x03"),
                input("\x1b[A"),
                input("\r"),
                input("h"),
                input("é")
            ]
        );

        // The application cursor mode changes what arrows send.
        let frame = Frame {
            cols: 10,
            rows: 1,
            mode: crate::protocol::Mode {
                app_cursor: true,
                bracketed_paste: true,
                ..Default::default()
            },
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        cx.simulate_keystrokes("up");
        assert_eq!(requests.take(), [input("\x1bOA")]);

        cx.write_to_clipboard(gpui::ClipboardItem::new_string("two\nlines".to_string()));
        cx.simulate_keystrokes("cmd-v cmd-shift-k");
        assert_eq!(
            requests.take(),
            [
                input("\x1b[200~two\nlines\x1b[201~"),
                ClientMessage::Clear { id: 7 }
            ]
        );
    }

    fn text_line(text: &str) -> Line {
        line(
            text.chars()
                .map(|c| Cell {
                    c,
                    ..Cell::default()
                })
                .collect(),
        )
    }

    /// A 20x3 screen showing three rows of text.
    fn show_text(
        view: &gpui::Entity<TerminalView>,
        mode: crate::protocol::Mode,
        cx: &mut gpui::VisualTestContext,
    ) {
        let frame = Frame {
            cols: 20,
            rows: 3,
            lines: vec![
                (0, text_line("hello brave world")),
                (1, text_line("second row")),
                (2, text_line("third row")),
            ],
            mode,
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        cx.update(|window, cx| window.draw(cx).clear());
    }

    /// The middle of a cell, in window coordinates.
    fn cell_center(
        view: &gpui::Entity<TerminalView>,
        row: usize,
        column: usize,
        cx: &gpui::VisualTestContext,
    ) -> gpui::Point<Pixels> {
        view.read_with(cx, |view, _| view.cell_center(row, column))
    }

    fn selected_text(
        view: &gpui::Entity<TerminalView>,
        cx: &gpui::VisualTestContext,
    ) -> Option<String> {
        view.read_with(cx, |view, _| {
            view.selection
                .map(|selection| selection.text(&view.screen.lines, view.screen.cols as usize))
        })
    }

    /// Claude Code's prompt box with `prompt` typed in it, and `footer` below.
    fn show_prompt(
        view: &gpui::Entity<TerminalView>,
        prompt: &[&str],
        footer: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        let rule = "─".repeat(20);
        let mut rows = vec![rule.as_str()];
        rows.extend(prompt);
        rows.extend([rule.as_str(), footer]);
        let frame = Frame {
            cols: 20,
            rows: rows.len() as u16,
            lines: rows
                .iter()
                .enumerate()
                .map(|(row, text)| (row as u16, text_line(text)))
                .collect(),
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        cx.update(|window, cx| window.draw(cx).clear());
    }

    #[gpui::test]
    fn cmd_a_selects_the_prompt_and_the_next_key_replaces_it(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        let idle = "  ? for shortcuts";
        show_prompt(&view, &["❯\u{a0}first line", "  and second"], idle, cx);

        // Only in a Claude tab.
        cx.simulate_keystrokes("cmd-a");
        assert_eq!(selected_text(&view, cx), None);
        view.update(cx, |view, _| view.set_runs_claude(true));
        requests.take();

        // Copied without the prompt sign and the indent; Claude hears nothing.
        cx.simulate_keystrokes("cmd-a cmd-c");
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("first line\nand second"));
        assert!(requests.borrow().is_empty());

        // Deleting empties the prompt: ctrl-c, in place of the key.
        cx.simulate_keystrokes("backspace");
        assert_eq!(requests.take(), [input("\x03")]);
        assert_eq!(selected_text(&view, cx), None);
        // Typing or pasting replaces it.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("x");
        assert_eq!(requests.take(), [input("\x03x")]);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("new".to_string()));
        cx.simulate_keystrokes("cmd-a cmd-v");
        assert_eq!(requests.take(), [input("\x03new")]);

        // Any other key keeps the prompt and ends the selection.
        cx.simulate_keystrokes("cmd-a left backspace");
        assert_eq!(requests.take(), [input("\x1b[D"), input("\x7f")]);

        // While Claude works, ctrl-c would interrupt it: keys do what they
        // always do.
        show_prompt(&view, &["❯\u{a0}queued"], "  esc to interrupt", cx);
        cx.simulate_keystrokes("cmd-a backspace");
        assert_eq!(requests.take(), [input("\x7f")]);
    }

    #[gpui::test]
    fn dragging_selects_and_cmd_c_copies(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        requests.take();
        let none = Modifiers::none();

        // A plain click selects nothing.
        let start = cell_center(&view, 0, 6, cx);
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_up(start, MouseButton::Left, none);
        assert_eq!(selected_text(&view, cx), None);

        // Press, drag across two rows, release.
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(cell_center(&view, 1, 5, cx), MouseButton::Left, none);
        cx.simulate_mouse_up(cell_center(&view, 1, 5, cx), MouseButton::Left, none);
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond")
        );
        cx.update(|window, cx| window.draw(cx).clear());
        // Moving without the button held changes nothing.
        cx.simulate_mouse_move(cell_center(&view, 2, 2, cx), None, none);
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond")
        );

        cx.simulate_keystrokes("cmd-c");
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("brave world\nsecond"));
        // Selecting never talks to the session.
        assert!(requests.borrow().is_empty());
    }

    #[gpui::test]
    fn double_and_triple_clicks_select_words_and_lines(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        let click = |count: usize, position| MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        };
        let on_brave = cell_center(&view, 0, 8, cx);
        cx.simulate_event(click(2, on_brave));
        assert_eq!(selected_text(&view, cx).as_deref(), Some("brave"));
        // Dragging after the double click extends by whole words.
        cx.simulate_mouse_move(
            cell_center(&view, 1, 8, cx),
            MouseButton::Left,
            Modifiers::none(),
        );
        assert_eq!(
            selected_text(&view, cx).as_deref(),
            Some("brave world\nsecond row")
        );
        cx.simulate_mouse_up(on_brave, MouseButton::Left, Modifiers::none());

        cx.simulate_event(click(3, cell_center(&view, 2, 1, cx)));
        assert_eq!(selected_text(&view, cx).as_deref(), Some("third row"));
    }

    #[gpui::test]
    fn copying_in_a_claude_tab_joins_the_rows_claude_code_broke(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        let frame = Frame {
            cols: 24,
            rows: 2,
            lines: vec![
                (0, text_line("⏺ Claude Code breaks its")),
                (1, text_line("  rows itself.")),
            ],
            ..Frame::default()
        };
        let copy = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, _| {
                view.selection = Some(Selection {
                    anchor: CellPoint { row: 0, column: 2 },
                    head: CellPoint { row: 1, column: 20 },
                    granularity: Granularity::Cell,
                });
            });
            cx.simulate_keystrokes("cmd-c");
            cx.read_from_clipboard().and_then(|item| item.text())
        };
        view.update(cx, |view, cx| view.apply(frame, cx));
        assert_eq!(
            copy(cx).as_deref(),
            Some("Claude Code breaks its\n  rows itself.")
        );
        view.update(cx, |view, _| view.set_runs_claude(true));
        assert_eq!(
            copy(cx).as_deref(),
            Some("Claude Code breaks its rows itself.")
        );
    }

    #[gpui::test]
    fn the_selection_drops_when_its_text_changes(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        let select_first_row = |view: &mut TerminalView| {
            view.selection = Some(Selection::new(
                CellPoint { row: 0, column: 0 },
                Granularity::Line,
            ));
        };
        let update = |row: u16, text: &str, display_offset: u32| Frame {
            cols: 20,
            rows: 3,
            lines: vec![(row, text_line(text))],
            display_offset,
            ..Frame::default()
        };
        view.update(cx, |view, cx| {
            select_first_row(view);
            // Another row changes, or the same row is sent again unchanged.
            view.apply(update(2, "new third row", 0), cx);
            view.apply(update(0, "hello brave world", 0), cx);
            assert!(view.selection.is_some());
            // The selected row is rewritten.
            view.apply(update(0, "something else", 0), cx);
            assert!(view.selection.is_none());

            select_first_row(view);
            // The viewport scrolls.
            view.apply(update(2, "new third row", 4), cx);
            assert!(view.selection.is_none());
        });
    }

    #[gpui::test]
    fn the_wheel_scrolls_history_or_talks_to_the_program(cx: &mut TestAppContext) {
        use crate::protocol::Mode;
        let (view, requests, cx) = focused_view(cx);
        let wheel = |lines: f32, position| ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Lines(point(0.0, lines)),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        };

        show_text(&view, Mode::default(), cx);
        requests.take();
        let position = cell_center(&view, 1, 3, cx);
        cx.simulate_event(wheel(3.0, position));
        cx.simulate_event(wheel(-1.0, position));
        // Fractions add up to whole lines.
        cx.simulate_event(wheel(0.5, position));
        cx.simulate_event(wheel(0.5, position));
        assert_eq!(
            requests.take(),
            [
                ClientMessage::Scroll { id: 7, delta: 3 },
                ClientMessage::Scroll { id: 7, delta: -1 },
                ClientMessage::Scroll { id: 7, delta: 1 },
            ]
        );

        // A full-screen program without mouse tracking gets arrow keys.
        show_text(
            &view,
            Mode {
                alt_screen: true,
                alternate_scroll: true,
                ..Mode::default()
            },
            cx,
        );
        cx.simulate_event(wheel(2.0, position));
        assert_eq!(requests.take(), [input("\x1b[A\x1b[A")]);

        // A program tracking the mouse gets wheel reports at the pointer.
        show_text(
            &view,
            Mode {
                mouse_report_click: true,
                sgr_mouse: true,
                ..Mode::default()
            },
            cx,
        );
        cx.simulate_event(wheel(-2.0, position));
        assert_eq!(
            requests.take(),
            [input("\x1b[<65;4;2M"), input("\x1b[<65;4;2M")]
        );
    }

    #[gpui::test]
    fn mouse_tracking_programs_get_reports_instead_of_a_selection(cx: &mut TestAppContext) {
        use crate::protocol::Mode;
        let (view, requests, cx) = focused_view(cx);
        show_text(
            &view,
            Mode {
                mouse_drag: true,
                sgr_mouse: true,
                ..Mode::default()
            },
            cx,
        );
        requests.take();
        let none = Modifiers::none();
        let (from, to) = (cell_center(&view, 0, 0, cx), cell_center(&view, 1, 2, cx));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        // Still in the same cell: no second report.
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(
            requests.take(),
            [
                input("\x1b[<0;1;1M"),
                input("\x1b[<32;3;2M"),
                input("\x1b[<0;3;2m")
            ]
        );
        assert_eq!(selected_text(&view, cx), None);

        // Shift takes the mouse back for selecting.
        let shift = Modifiers {
            shift: true,
            ..Modifiers::none()
        };
        cx.simulate_mouse_down(from, MouseButton::Left, shift);
        cx.simulate_mouse_move(cell_center(&view, 0, 4, cx), MouseButton::Left, shift);
        cx.simulate_mouse_up(to, MouseButton::Left, shift);
        assert_eq!(selected_text(&view, cx).as_deref(), Some("hello"));
        assert!(requests.borrow().is_empty());
    }

    #[gpui::test]
    fn dragging_in_claude_selects_and_only_clicks_reach_it(cx: &mut TestAppContext) {
        use crate::protocol::Mode;
        let (view, requests, cx) = focused_view(cx);
        // What Claude Code asks for in fullscreen mode.
        let mode = Mode {
            alt_screen: true,
            mouse_motion: true,
            sgr_mouse: true,
            ..Mode::default()
        };
        show_text(&view, mode, cx);
        view.update(cx, |view, _| view.set_runs_claude(true));
        requests.take();
        let none = Modifiers::none();
        let (from, to) = (cell_center(&view, 0, 0, cx), cell_center(&view, 0, 4, cx));

        // A drag selects; Claude hears nothing of it, the release included.
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(selected_text(&view, cx).as_deref(), Some("hello"));
        assert!(requests.borrow().is_empty());
        // Nor when the text changes under the drag, which ends the selection.
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        view.update(cx, |view, cx| {
            let frame = Frame {
                cols: 20,
                rows: 3,
                lines: vec![(0, text_line("something else"))],
                mode,
                ..Frame::default()
            };
            view.apply(frame, cx);
        });
        cx.simulate_mouse_move(from, MouseButton::Left, none);
        cx.simulate_mouse_up(from, MouseButton::Left, none);
        assert_eq!(selected_text(&view, cx), None);
        assert!(requests.borrow().is_empty());

        // A click reaches Claude once it is over, and drops the selection.
        cx.simulate_mouse_down(to, MouseButton::Left, none);
        assert!(requests.borrow().is_empty());
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(
            requests.take(),
            [input("\x1b[<0;5;1M"), input("\x1b[<0;5;1m")]
        );
        assert_eq!(selected_text(&view, cx), None);

        // With cmd, it has the alt that makes Claude Code open a link.
        cx.simulate_click(to, Modifiers::command());
        assert_eq!(
            requests.take(),
            [input("\x1b[<8;5;1M"), input("\x1b[<8;5;1m")]
        );

        // A double click selects a word.
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: none,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_mouse_up(from, MouseButton::Left, none);
        assert_eq!(selected_text(&view, cx).as_deref(), Some("something"));
        assert!(requests.borrow().is_empty());

        // Moving without a button, and the other buttons, are Claude's.
        cx.simulate_mouse_move(cell_center(&view, 1, 2, cx), None, none);
        assert_eq!(requests.take(), [input("\x1b[<35;3;2M")]);
        cx.simulate_mouse_down(from, MouseButton::Right, none);
        cx.simulate_mouse_up(from, MouseButton::Right, none);
        assert_eq!(
            requests.take(),
            [input("\x1b[<2;1;1M"), input("\x1b[<2;1;1m")]
        );
    }

    /// A 1x1 PNG.
    fn tiny_png() -> gpui::Image {
        let bytes: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99,
            0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.to_vec())
    }

    #[gpui::test]
    fn pasting_an_image_tells_claude_to_fetch_it_and_shows_a_thumbnail(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        let has_preview = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| view.pasted_image.is_some())
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&tiny_png()));

        // In a plain shell an image paste does nothing.
        cx.simulate_keystrokes("cmd-v");
        assert!(requests.borrow().is_empty());
        assert!(!has_preview(cx));

        // In a Claude tab: ctrl-v goes to the program, the thumbnail shows.
        view.update(cx, |view, _| view.set_runs_claude(true));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(
            requests.take(),
            [ClientMessage::Input {
                id: 7,
                bytes: vec![0x16]
            }]
        );
        assert!(has_preview(cx));
        cx.update(|window, cx| window.draw(cx).clear());
        // Typing keeps it; sending the prompt takes it away.
        cx.simulate_input("what is this?");
        assert!(has_preview(cx));
        cx.simulate_keystrokes("enter");
        assert!(!has_preview(cx));

        // Left alone, it goes away by itself.
        cx.simulate_keystrokes("cmd-v");
        assert!(has_preview(cx));
        cx.executor().advance_clock(IMAGE_PREVIEW_DURATION);
        cx.run_until_parked();
        assert!(!has_preview(cx));

        // Text in the clipboard is pasted as text, as before.
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("plain".to_string()));
        requests.take();
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(requests.take(), [input("plain")]);
        assert!(!has_preview(cx));

        // A file copied in the Finder comes as its name, without the extension
        // when the Finder hides it. An image goes to Claude as its path, with
        // its thumbnail; anything else is pasted as its name.
        let paste_copied_file = |name: &str, pasted: &str, cx: &mut gpui::VisualTestContext| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(name.to_string()));
            requests.take();
            cx.simulate_keystrokes("cmd-v");
            assert_eq!(requests.take(), [input(pasted)]);
        };
        view.update(cx, |view, _| {
            view.copied_file = || Some(PathBuf::from("/Users/me/bottom panel.png"));
        });
        paste_copied_file("bottom panel", "/Users/me/bottom\\ panel.png ", cx);
        assert!(has_preview(cx));
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_keystrokes("enter");
        // Not an image: no thumbnail.
        view.update(cx, |view, _| {
            view.copied_file = || Some(PathBuf::from("/Users/me/notes.md"));
        });
        paste_copied_file("notes.md", "notes.md", cx);
        assert!(!has_preview(cx));
        // In a plain shell: the name, and no thumbnail either.
        view.update(cx, |view, _| {
            view.set_runs_claude(false);
            view.copied_file = || Some(PathBuf::from("/Users/me/bottom panel.png"));
        });
        paste_copied_file("bottom panel", "bottom panel", cx);
        assert!(!has_preview(cx));
    }

    #[test]
    fn dropped_paths_are_escaped_like_the_macos_terminal_does() {
        assert_eq!(
            escape_path("/Users/me/Downloads/bottom panel.png"),
            "/Users/me/Downloads/bottom\\ panel.png"
        );
        assert_eq!(
            escape_path("/tmp/Screenshot 2026-11-29 à 20.26.24.png"),
            "/tmp/Screenshot\\ 2026-11-29\\ à\\ 20.26.24.png"
        );
        assert_eq!(
            escape_path("/tmp/it's (1) & $HOME.txt"),
            "/tmp/it\\'s\\ \\(1\\)\\ \\&\\ \\$HOME.txt"
        );
        assert_eq!(
            escape_path("/plain/path_v2-1.0+x@y"),
            "/plain/path_v2-1.0+x@y"
        );
    }

    #[gpui::test]
    fn dropped_files_paste_their_paths_and_show_an_image(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        let drop = |paths: &[&str], cx: &mut gpui::VisualTestContext| {
            let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            view.update(cx, |view, cx| view.drop_files(&paths, cx));
            view.read_with(cx, |view, _| view.pasted_image.is_some())
        };

        // In a Claude tab: the paths, escaped, and a thumbnail of the image.
        view.update(cx, |view, _| view.set_runs_claude(true));
        let shown = drop(&["/Users/me/notes.md", "/Users/me/bottom panel.png"], cx);
        assert_eq!(
            requests.take(),
            [input("/Users/me/notes.md /Users/me/bottom\\ panel.png ")]
        );
        assert!(shown);
        cx.update(|window, cx| window.draw(cx).clear());
        cx.simulate_keystrokes("enter");
        requests.take();
        // No image among the files: no thumbnail.
        assert!(!drop(&["/Users/me/notes.md"], cx));
        assert_eq!(requests.take(), [input("/Users/me/notes.md ")]);

        // In a shell: the paths only.
        view.update(cx, |view, _| view.set_runs_claude(false));
        assert!(!drop(&["/Users/me/bottom panel.png"], cx));
        assert_eq!(requests.take(), [input("/Users/me/bottom\\ panel.png ")]);
    }

    #[gpui::test]
    fn hovering_an_image_tag_shows_its_picture(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        show_text(&view, Default::default(), cx);
        cx.update(|window, cx| window.draw(cx).clear());
        let hovered = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| {
                let (number, _) = view.hovered_image?;
                match view.image_tags.borrow().image(number)? {
                    gpui::ImageSource::Resource(gpui::Resource::Path(path)) => {
                        Some((number, path.to_string_lossy().into_owned()))
                    }
                    _ => None,
                }
            })
        };
        let over = |row: usize, column: usize, cx: &mut gpui::VisualTestContext| {
            let (bounds, metrics) = view.read_with(cx, |view, _| view.layout.unwrap());
            let position = bounds.origin
                + point(
                    metrics.width * (column as f32 + 0.5),
                    metrics.height * (row as f32 + 0.5),
                );
            cx.simulate_mouse_move(position, None, Modifiers::none());
        };

        // Two images dropped; Claude then writes their tags.
        view.update(cx, |view, cx| {
            view.set_runs_claude(true);
            let paths = [PathBuf::from("/me/a.png"), PathBuf::from("/me/b.png")];
            view.drop_files(&paths, cx);
            let frame = Frame {
                cols: 20,
                rows: 3,
                lines: vec![
                    (1, text_line("> [Image #1]")),
                    (2, text_line("  [Image #2]")),
                ],
                ..Frame::default()
            };
            view.apply(frame, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear());
        over(1, 5, cx);
        assert_eq!(hovered(cx), Some((1, "/me/a.png".to_string())));
        cx.update(|window, cx| window.draw(cx).clear());
        over(2, 11, cx);
        assert_eq!(hovered(cx), Some((2, "/me/b.png".to_string())));
        // Next to a tag, or on a row without one: nothing.
        over(2, 1, cx);
        assert_eq!(hovered(cx), None);
        over(0, 3, cx);
        assert_eq!(hovered(cx), None);
    }

    #[test]
    fn grid_size_counts_whole_cells() {
        let metrics = CellMetrics {
            width: px(7.5),
            height: px(19.0),
        };
        assert_eq!(metrics.grid_size(size(px(750.0), px(380.0))), (100, 20));
        assert_eq!(metrics.grid_size(size(px(757.4), px(398.9))), (100, 20));
        // Too small to hold anything: the minimum a terminal accepts.
        assert_eq!(metrics.grid_size(size(px(3.0), px(0.0))), (2, 1));
    }

    /// Claude Code's screen, `rows` high: its prompt box, then a status line
    /// with the word `history` at column 10 of the row before the last.
    fn claude_screen(rows: u16) -> Frame {
        let rule = "─".repeat(40);
        let last = rows - 1;
        Frame {
            cols: 40,
            rows,
            lines: (0..rows)
                .map(|row| {
                    let text = match last - row {
                        4 | 2 => rule.as_str(),
                        3 => "> history",
                        1 => " Haiku 5.5 history",
                        _ => "some history",
                    };
                    (row, text_line(text))
                })
                .collect(),
            // As in fullscreen mode, where Claude hears every move and click.
            mode: crate::protocol::Mode {
                mouse_report_click: true,
                mouse_motion: true,
                sgr_mouse: true,
                ..Default::default()
            },
            ..Frame::default()
        }
    }

    #[gpui::test]
    fn the_word_history_opens_the_last_prompts_to_scroll_to_or_to_copy(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        view.update(cx, |view, cx| {
            view.set_runs_claude(true);
            view.apply(claude_screen(30), cx);
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        draw(cx);
        let is_open = |cx: &mut gpui::VisualTestContext| {
            draw(cx);
            view.read_with(cx, |view, _| view.prompt_popup.is_open())
        };
        let pass = |cx: &mut gpui::VisualTestContext, share: f32| {
            cx.executor().advance_clock(CLOSE_DELAY.mul_f32(share));
            cx.run_until_parked();
        };
        let none = Modifiers::none();
        let hover = |position, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_move(position, None, none);
            draw(cx);
        };

        // Elsewhere, the word is ordinary text.
        for (row, column) in [(3, 6), (26, 4)] {
            hover(cell_center(&view, row, column, cx), cx);
            assert!(!is_open(cx));
        }
        let word = cell_center(&view, 28, 13, cx);
        hover(word, cx);
        assert!(is_open(cx));
        // Nothing shows before the daemon answers.
        assert!(cx.debug_bounds("prompt-history").is_none());
        let mut prompts: Vec<String> = (0..8)
            .map(|index| format!("prompt {index}\n{}", "and more words ".repeat(60)))
            .collect();
        prompts[6] = prompts[7].clone() + "until another end";
        view.update(cx, |view, cx| {
            view.prompt_popup.set_prompts(Ok(prompts.clone()), cx);
        });
        draw(cx);
        // Two draws: the list scrolls to its end once it has been laid out.
        draw(cx);
        let popup = cx.debug_bounds("prompt-history").unwrap();
        let word_top = cell_center(&view, 28, 13, cx).y
            - view.read_with(cx, |view, _| view.layout.unwrap().1.height) / 2.0;
        // On the word, to the rounding: the delay covers the rest.
        assert!((popup.bottom() - word_top).abs() <= px(1.0));
        let last = cx.debug_bounds("prompt-7").unwrap();
        assert!(last.bottom() <= popup.bottom() && last.top() > popup.top());

        // From the word to the popup, then a long stay in it. The pointer may
        // even cut a corner on its way.
        hover(cell_center(&view, 28, 20, cx), cx);
        pass(cx, 0.5);
        hover(last.center(), cx);
        pass(cx, 4.0);
        assert!(is_open(cx));

        // A click asks for the prompt, and tells how many after it look the
        // same; Claude hears nothing of it, and the keyboard stays in the
        // terminal.
        requests.take();
        for (index, later) in [(6, 1), (7, 0)] {
            let name = ["prompt-6", "prompt-7"][index - 6];
            let row = cx.debug_bounds(name).unwrap().center();
            cx.simulate_mouse_move(row, None, none);
            cx.simulate_click(row, none);
            let wanted = ClientMessage::ScrollToPrompt {
                id: 7,
                prompt: prompts[index].clone(),
                later,
            };
            assert_eq!(requests.take(), [wanted]);
            // The button at its right copies it, and only that.
            let name = ["copy-prompt-6", "copy-prompt-7"][index - 6];
            let button = cx.debug_bounds(name).unwrap();
            assert!(button.right() <= popup.right() && button.center().y < row.y);
            cx.simulate_mouse_move(button.center(), None, none);
            draw(cx);
            cx.simulate_click(button.center(), none);
            assert_eq!(requests.take(), []);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_ref(), Some(&prompts[index]));
            let told = view.read_with(cx, |view, _| view.prompt_popup.told());
            assert_eq!(told, Some((index, Told::Copied)));
        }
        cx.simulate_mouse_down(last.center(), MouseButton::Right, none);
        cx.simulate_mouse_up(last.center(), MouseButton::Right, none);
        assert_eq!(requests.take(), []);
        assert!(is_open(cx));
        assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)));

        // Back on ordinary text, it closes after a moment.
        hover(cell_center(&view, 28, 30, cx), cx);
        assert!(is_open(cx));
        pass(cx, 1.5);
        assert!(!is_open(cx));

        // Leaving the window closes it too.
        hover(word, cx);
        view.update(cx, |view, cx| {
            view.prompt_popup.set_prompts(Ok(prompts.clone()), cx);
        });
        assert!(is_open(cx));
        cx.simulate_event(gpui::MouseExitEvent {
            position: word,
            pressed_button: None,
            modifiers: none,
        });
        pass(cx, 1.5);
        assert!(!is_open(cx));

        // So does a status line that goes away, and other tabs have none.
        hover(cell_center(&view, 28, 10, cx), cx);
        hover(word, cx);
        assert!(is_open(cx));
        view.update(cx, |view, cx| view.apply(claude_screen(20), cx));
        assert!(!is_open(cx));
        view.update(cx, |view, _| view.set_runs_claude(false));
        hover(cell_center(&view, 18, 13, cx), cx);
        assert!(!is_open(cx));
    }

    /// Claude Code in fullscreen mode, 40 columns by 26 rows: a conversation
    /// that its keys scroll above the prompt box, with a first row that repeats
    /// the prompt further up, and a blank one after it.
    struct FullscreenClaude {
        conversation: Vec<Line>,
        /// How many rows of the conversation are below the screen.
        below: usize,
        /// Counts the frames: at each, the spinner turns and Claude writes one
        /// more row.
        ticks: usize,
    }

    impl FullscreenClaude {
        const VIEWPORT: usize = 18;

        /// Prompts, each followed by an answer of 30 rows.
        fn new(prompts: &[&str]) -> FullscreenClaude {
            let mut conversation = vec![text_line("Welcome"), text_line("")];
            for (number, prompt) in prompts.iter().enumerate() {
                let mut row = text_line(&format!("{:<40}", format!("❯ {prompt}")));
                for cell in &mut row.cells {
                    cell.bg = Color::Indexed(8);
                }
                conversation.extend([row, text_line("")]);
                conversation.extend((0..30).map(|row| match row % 5 {
                    4 => text_line(""),
                    _ => text_line(&format!("answer {number} row {row}")),
                }));
            }
            FullscreenClaude {
                conversation,
                below: 0,
                ticks: 0,
            }
        }

        fn top(&self) -> usize {
            self.conversation.len() - Self::VIEWPORT - self.below
        }

        fn press(&mut self, key: &str) {
            let highest = self.conversation.len() - Self::VIEWPORT;
            self.below = match key {
                PAGE_UP => (self.below + Self::VIEWPORT / 2).min(highest),
                PAGE_DOWN => self.below.saturating_sub(Self::VIEWPORT / 2),
                TO_TOP => highest,
                TO_BOTTOM => 0,
                _ => panic!("{key:?} reached Claude"),
            };
        }

        fn frame(&mut self) -> Frame {
            self.ticks += 1;
            self.conversation
                .push(text_line(&format!("more {}", self.ticks)));
            // What is on screen stays there, unless it is the latest.
            if self.below > 0 {
                self.below += 1;
            }
            let top = self.top();
            let mut lines = self.conversation[top..top + Self::VIEWPORT].to_vec();
            let is_prompt = |line: &&Line| line.cells.first().is_some_and(|cell| cell.c == '❯');
            let above = self.conversation[..top].iter().rfind(is_prompt);
            if let Some(prompt) = above.filter(|_| self.below > 0) {
                lines[0] = prompt.clone();
                lines[1] = text_line("");
            }
            let rule = "─".repeat(40);
            let spinner = format!("✻ Thinking… {}", self.ticks);
            lines.extend(
                [
                    "",
                    &spinner,
                    "  a task",
                    "",
                    &rule,
                    "❯ merge",
                    &rule,
                    " Opus history",
                ]
                .map(text_line),
            );
            Frame {
                cols: 40,
                rows: lines.len() as u16,
                lines: (0..).zip(lines).collect(),
                mode: crate::protocol::Mode {
                    alt_screen: true,
                    ..Default::default()
                },
                ..Frame::default()
            }
        }
    }

    impl FullscreenClaude {
        /// Answers the keys it gets until there are no more and `done` holds.
        fn play(
            &mut self,
            view: &gpui::Entity<TerminalView>,
            requests: &std::cell::RefCell<Vec<ClientMessage>>,
            cx: &mut gpui::VisualTestContext,
            done: impl Fn(&TerminalView) -> bool,
        ) {
            let mut keys = 0;
            loop {
                cx.run_until_parked();
                for request in requests.take() {
                    if let ClientMessage::Input { bytes, .. } = request {
                        keys += 1;
                        self.press(std::str::from_utf8(&bytes).unwrap());
                    }
                }
                // Frames come whether it scrolled or not.
                for _ in 0..2 {
                    view.update(cx, |view, cx| view.apply(self.frame(), cx));
                    cx.executor().advance_clock(SETTLE_DELAY);
                    cx.run_until_parked();
                }
                if requests.borrow().is_empty() {
                    if view.read_with(cx, |view, _| done(view)) {
                        return;
                    }
                    cx.executor().advance_clock(END_DELAY);
                }
                assert!(keys < 200, "Claude is scrolled for ever");
            }
        }
    }

    #[gpui::test]
    fn in_fullscreen_mode_the_search_goes_through_claudes_conversation(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        let mut claude = FullscreenClaude::new(&["first", "merge", "second", "merge", "third"]);
        view.update(cx, |view, cx| {
            view.set_runs_claude(true);
            view.apply(claude.frame(), cx);
        });
        let rested = |view: &TerminalView| {
            let bar = view.search.as_ref().unwrap();
            bar.walk.is_none() && bar.walk_soon.is_none()
        };
        let status = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| view.search.as_ref().unwrap().status(true))
        };
        // Which row of the conversation the current match is on.
        let current = |claude: &FullscreenClaude, cx: &mut gpui::VisualTestContext| {
            let row = view.read_with(cx, |view, _| {
                let highlights = view.search.as_ref().unwrap().highlights(&view.screen);
                highlights.iter().find(|found| found.current).unwrap().row
            });
            claude.top() + row
        };
        // Prompts are 32 rows apart, from the third row on.
        let prompt = |number: usize| 2 + number * 32;
        let answer = |number: usize, row: usize| prompt(number) + 2 + row;
        cx.simulate_keystrokes("cmd-f");
        requests.take();

        // Not on screen: nothing moves while one types, then Claude goes up to
        // the latest one.
        cx.simulate_input("ROW 7");
        assert_eq!(status(cx), "Searching…");
        assert_eq!(requests.take(), []);
        claude.play(&view, &requests, cx, rested);
        assert_eq!(current(&claude, cx), answer(4, 7));

        // Each in turn, up, then around; then down, and around again.
        for number in [3, 2, 1, 0, 4, 3] {
            view.update(cx, |view, cx| view.go_to_match(false, cx));
            claude.play(&view, &requests, cx, rested);
            assert_eq!(current(&claude, cx), answer(number, 7));
        }
        for number in [4, 0, 1, 2, 3, 4] {
            view.update(cx, |view, cx| view.go_to_match(true, cx));
            claude.play(&view, &requests, cx, rested);
            assert_eq!(current(&claude, cx), answer(number, 7));
        }
        assert!(status(cx).ends_with(" on screen"));

        // Neither the prompt box nor the first row, which repeats a prompt,
        // count: both say `merge`.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("merge");
        claude.play(&view, &requests, cx, rested);
        for number in [3, 1, 3, 1] {
            assert_eq!(current(&claude, cx), prompt(number));
            view.update(cx, |view, cx| view.go_to_match(false, cx));
            claude.play(&view, &requests, cx, rested);
        }

        // No row is skipped from one page to the next, whichever way.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("answer 2");
        claude.play(&view, &requests, cx, rested);
        let rows: Vec<usize> = (0..30).filter(|row| row % 5 != 4).collect();
        let mut visited = vec![current(&claude, cx)];
        for forward in [false, true] {
            for _ in 1..rows.len() {
                view.update(cx, |view, cx| view.go_to_match(forward, cx));
                claude.play(&view, &requests, cx, rested);
                visited.push(current(&claude, cx));
            }
        }
        let up = rows.iter().rev();
        let expected: Vec<usize> = up.chain(&rows[1..]).map(|row| answer(2, *row)).collect();
        assert_eq!(visited, expected);

        // What does not scroll is there at every page: that is no news. Down
        // from the top, only the way around comes back to it.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("a task");
        for _ in 0..2 {
            view.update(cx, |view, cx| view.go_to_match(true, cx));
            claude.play(&view, &requests, cx, rested);
            assert_eq!(claude.top(), 0);
        }

        // Nowhere: back to the bottom. What is typed then is looked for anew.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("lost");
        claude.play(&view, &requests, cx, rested);
        assert_eq!(status(cx), "No matches");
        assert_eq!(claude.below, 0);
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("first");
        claude.play(&view, &requests, cx, rested);
        assert_eq!(current(&claude, cx), prompt(0));

        // Typing stops a walk, and escape takes Claude back.
        view.update(cx, |view, cx| view.go_to_match(false, cx));
        requests.take();
        cx.simulate_input("!");
        cx.executor().advance_clock(TYPING_DELAY / 2);
        cx.run_until_parked();
        assert_eq!(requests.take(), []);
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(TYPING_DELAY);
        cx.run_until_parked();
        assert_eq!(requests.take(), [input(TO_BOTTOM)]);
    }

    #[gpui::test]
    fn in_fullscreen_mode_claude_is_scrolled_up_to_the_prompt(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        let shown = ["first", "merge", "second", "merge", "third", "merge"];
        let mut claude = FullscreenClaude::new(&shown);
        let history = ["lost"]
            .iter()
            .chain(&shown)
            .map(|prompt| prompt.to_string());
        let history: Vec<String> = history.collect();
        view.update(cx, |view, cx| {
            view.set_runs_claude(true);
            view.apply(claude.frame(), cx);
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        // Clicks a prompt, then plays Claude until it gets no more keys.
        let mut go_to = |index: usize, cx: &mut gpui::VisualTestContext| {
            draw(cx);
            cx.simulate_mouse_move(cell_center(&view, 25, 8, cx), None, Modifiers::none());
            view.update(cx, |view, cx| {
                view.prompt_popup.set_prompts(Ok(history.clone()), cx);
            });
            requests.take();
            view.update(cx, |view, cx| view.go_to_prompt(index, cx));
            claude.play(&view, &requests, cx, |view| view.prompt_jump.is_none());
            let popup = &view.read_with(cx, |view, _| {
                let popup = &view.prompt_popup;
                (popup.is_open(), popup.told())
            });
            let frame = claude.frame();
            let rows: Vec<String> = frame
                .lines
                .iter()
                .map(|(_, line)| line.cells.iter().map(|cell| cell.c).collect::<String>())
                .collect();
            (claude.top(), rows, *popup)
        };

        // Each `merge` is told from the others, whatever the screen showed
        // before; the prompt box and the first row do not count.
        for (index, prompt) in [(6, 5), (2, 1), (4, 3), (1, 0), (5, 4), (3, 2)] {
            let (top, rows, popup) = go_to(index, cx);
            let row = (2 + prompt * 32usize).checked_sub(top).unwrap();
            assert!(
                row > 0 && row < FullscreenClaude::VIEWPORT,
                "{row}: {rows:#?}"
            );
            assert!(rows[row].starts_with(&format!("❯ {}", shown[prompt])));
            assert_eq!(popup, (false, None));
        }

        // One that is not there: back to the bottom, and the popup says so.
        let (_, rows, popup) = go_to(0, cx);
        assert!(rows[17].starts_with("more "), "{rows:#?}");
        assert_eq!(popup, (true, Some((0, Told::NotFound))));

        // A key stops it on its way.
        requests.take();
        view.update(cx, |view, cx| view.go_to_prompt(1, cx));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(END_DELAY + PAGE_TIMEOUT);
        cx.run_until_parked();
        assert_eq!(requests.take(), [input(TO_BOTTOM), input("\x1b")]);
    }

    #[gpui::test]
    fn a_long_history_scrolls_in_a_popup_of_bounded_height(cx: &mut TestAppContext) {
        let (view, _, cx) = focused_view(cx);
        view.update(cx, |view, cx| {
            view.set_runs_claude(true);
            view.apply(claude_screen(40), cx);
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        draw(cx);
        cx.simulate_mouse_move(cell_center(&view, 38, 13, cx), None, Modifiers::none());
        draw(cx);
        let prompts: Vec<String> = (0..40).map(|index| format!("prompt {index}")).collect();
        view.update(cx, |view, cx| {
            view.prompt_popup.set_prompts(Ok(prompts), cx)
        });
        draw(cx);
        draw(cx);
        let popup = cx.debug_bounds("prompt-history").unwrap();
        assert!(popup.size.height <= px(POPUP_MAX_HEIGHT + GAP));
        // Open on the latest, the first ones further up.
        let last = cx.debug_bounds("prompt-39").unwrap();
        assert!(last.bottom() <= popup.bottom() && last.top() > popup.top());
        assert!(cx.debug_bounds("prompt-0").unwrap().bottom() < popup.top());
    }

    #[gpui::test]
    fn cmd_f_searches_as_one_types_and_scrolls_to_the_matches(cx: &mut TestAppContext) {
        use crate::protocol::HistoryPoint;
        let (view, requests, cx) = focused_view(cx);
        let frame = |display_offset| Frame {
            cols: 20,
            rows: 10,
            lines: vec![(4, text_line("a row to find"))],
            display_offset,
            history_size: 100,
            ..Frame::default()
        };
        view.update(cx, |view, cx| view.apply(frame(0), cx));
        let full = view.read_with(cx, |view, _| view.grid_size().unwrap());
        requests.take();
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        let search = |query: &str| ClientMessage::Search {
            id: 7,
            query: query.to_string(),
        };
        let scroll = |delta| ClientMessage::Scroll { id: 7, delta };
        let at = |row| {
            let point = |column| HistoryPoint { row, column };
            Match {
                start: point(2),
                end: point(4),
            }
        };
        let answer = |query: &str, rows: &[u32], cx: &mut gpui::VisualTestContext| {
            let matches = rows.iter().map(|row| at(*row)).collect();
            view.update(cx, |view, cx| {
                view.set_matches(query.to_string(), Ok(matches), cx);
            });
        };
        let status = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| view.search.as_ref().unwrap().status(false))
        };

        // The bar lies over the bottom of the grid, which keeps its size: the
        // program has nothing to redraw.
        cx.simulate_keystrokes("cmd-f");
        draw(cx);
        let bar = cx.debug_bounds("search-bar").unwrap();
        let last_row = cell_center(&view, usize::from(full.1) - 1, 0, cx);
        assert!(bar.top() < last_row.y && bar.left() > last_row.x);
        assert_eq!(requests.take(), []);

        // Nothing typed reaches the program. One search at a time: what is
        // typed meanwhile is looked for next, and the late answer is dropped.
        cx.simulate_input("row");
        assert_eq!(requests.take(), [search("r")]);
        answer("r", &[1, 2, 3], cx);
        assert_eq!(status(cx), "");
        assert_eq!(requests.take(), [search("row")]);
        answer("row", &[10, 50, 104], cx);
        assert_eq!(status(cx), "3 of 3");
        assert_eq!(requests.take(), []);

        // Enter goes down, and around; shift-enter and the buttons too.
        cx.simulate_keystrokes("enter");
        assert_eq!(status(cx), "1 of 3");
        assert_eq!(requests.take(), [scroll(95)]);
        view.update(cx, |view, cx| view.apply(frame(95), cx));
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_modifiers_change(Modifiers::none());
        assert_eq!(status(cx), "3 of 3");
        assert_eq!(requests.take(), [scroll(-94)]);
        draw(cx);
        for (button, expected) in [("previous-match", "2 of 3"), ("next-match", "3 of 3")] {
            let button = cx.debug_bounds(button).unwrap().center();
            cx.simulate_click(button, Modifiers::none());
            assert_eq!(status(cx), expected);
        }
        // So do cmd-g and cmd-shift-g, from the terminal as well as from the
        // bar; the program hears nothing of them.
        for from_terminal in [false, true] {
            if from_terminal {
                cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
                draw(cx);
            }
            requests.take();
            cx.simulate_keystrokes("cmd-g");
            assert_eq!(status(cx), "1 of 3");
            cx.simulate_keystrokes("cmd-shift-g");
            assert_eq!(status(cx), "3 of 3");
            let is_input = |request: &ClientMessage| matches!(request, ClientMessage::Input { .. });
            assert!(!requests.take().iter().any(is_input));
        }

        // New output is searched too, not at each frame, and moves nothing.
        for _ in 0..3 {
            view.update(cx, |view, cx| view.apply(frame(95), cx));
        }
        cx.executor().advance_clock(SEARCH_INTERVAL);
        cx.run_until_parked();
        assert_eq!(requests.take(), [search("row")]);
        answer("row", &[10, 50, 104, 120], cx);
        assert_eq!(status(cx), "3 of 4");
        assert_eq!(requests.take(), []);

        // Again: the text is kept, selected.
        cx.simulate_keystrokes("cmd-f");
        assert_eq!(requests.take(), [search("row")]);
        answer("row", &[], cx);
        assert_eq!(status(cx), "No matches");
        cx.simulate_keystrokes("backspace");
        assert_eq!(status(cx), "");
        assert_eq!(requests.take(), []);

        // Escape: back to the bottom, and to the program.
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert_eq!(requests.take(), [scroll(-95)]);
        assert!(view.read_with(cx, |view, _| view.search.is_none()));
        cx.simulate_input("x");
        assert_eq!(requests.take(), [input("x")]);

        // So does its cross.
        cx.simulate_keystrokes("cmd-f");
        draw(cx);
        let cross = cx.debug_bounds("close-search").unwrap().center();
        cx.simulate_click(cross, Modifiers::none());
        assert!(view.read_with(cx, |view, _| view.search.is_none()));
        requests.take();
        cx.simulate_input("y");
        assert_eq!(requests.take(), [input("y")]);
    }

    #[gpui::test]
    fn a_button_pressed_elsewhere_is_not_reported_when_released(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        view.update(cx, |view, cx| view.apply(claude_screen(20), cx));
        cx.update(|window, cx| window.draw(cx).clear());
        requests.take();
        let cell = cell_center(&view, 0, 0, cx);
        cx.simulate_mouse_up(cell, MouseButton::Left, Modifiers::none());
        assert_eq!(requests.take(), []);
        cx.simulate_mouse_down(cell, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(cell, MouseButton::Left, Modifiers::none());
        assert_eq!(
            requests.take(),
            [input("\x1b[<0;1;1M"), input("\x1b[<0;1;1m")]
        );
    }

    #[gpui::test]
    fn the_daemon_is_told_when_the_grid_size_changes(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        let expected = |view: &TerminalView| {
            let (bounds, metrics) = view.layout.unwrap();
            let (cols, rows) = metrics.grid_size(bounds.size);
            ClientMessage::Resize {
                id: 7,
                cols,
                rows,
                cell_width: f32::from(metrics.width).round() as u16,
                cell_height: f32::from(metrics.height).round() as u16,
            }
        };
        // The first paint (before this test could listen) recorded the size.
        let first = view.read_with(cx, |view, _| {
            let ClientMessage::Resize { cols, rows, .. } = expected(view) else {
                unreachable!()
            };
            assert_eq!(view.sent_size, Some((cols, rows)));
            expected(view)
        });
        // Painting again at the same size says nothing.
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(requests.borrow().is_empty());

        cx.simulate_resize(size(px(400.0), px(300.0)));
        cx.update(|window, cx| window.draw(cx).clear());
        let second = view.read_with(cx, |view, _| expected(view));
        assert_ne!(second, first);
        assert_eq!(requests.take(), [second]);
    }

    #[gpui::test]
    fn composed_text_is_held_until_committed(cx: &mut TestAppContext) {
        let (view, requests, cx) = focused_view(cx);
        requests.take();
        // A dead key: the accent is marked, nothing is sent yet.
        view.update_in(cx, |view, window, cx| {
            view.replace_and_mark_text_in_range(None, "^", None, window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(0..1));
        });
        assert!(requests.borrow().is_empty());
        cx.update(|window, cx| window.draw(cx).clear());
        // The next key completes it.
        view.update_in(cx, |view, window, cx| {
            view.replace_text_in_range(None, "ê", window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
        });
        assert_eq!(requests.take(), [input("ê")]);
    }

    /// Runs the whole paint path on a frame using every kind of cell and each
    /// cursor shape. The test platform draws nothing; this catches panics and
    /// out-of-range accesses.
    #[gpui::test]
    fn painting_a_busy_frame_does_not_panic(cx: &mut TestAppContext) {
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let (view, cx) =
            cx.add_window_view(|_, cx| TerminalView::new(1, &Settings::default(), &theme, cx));
        let cells = vec![
            Cell {
                c: 'a',
                ..Cell::default()
            },
            Cell {
                c: '漢',
                flags: flags::WIDE | flags::BOLD,
                ..Cell::default()
            },
            Cell {
                flags: flags::WIDE_SPACER,
                ..Cell::default()
            },
            Cell {
                c: 'x',
                fg: Color::Indexed(200),
                bg: Color::Rgb(9, 9, 9),
                flags: flags::INVERSE | flags::UNDERLINE | flags::ITALIC,
                ..Cell::default()
            },
            Cell {
                c: 'e',
                zerowidth: vec!['\u{301}'],
                flags: flags::DIM | flags::STRIKEOUT,
                ..Cell::default()
            },
        ];
        let shapes = [
            Some(CursorShape::Block),
            Some(CursorShape::Beam),
            Some(CursorShape::Underline),
            Some(CursorShape::HollowBlock),
            None,
        ];
        for (index, shape) in shapes.into_iter().enumerate() {
            let frame = Frame {
                cols: 10,
                rows: 3,
                lines: vec![
                    (0, line(cells.clone())),
                    (1, line(Vec::new())),
                    (2, line(cells.clone())),
                ],
                // On the wide character, then past the end of a line.
                cursor: shape.map(|shape| Cursor {
                    row: index as u16 % 3,
                    column: 1 + index as u16 * 4,
                    shape,
                }),
                ..Frame::default()
            };
            view.update(cx, |view, cx| view.apply(frame, cx));
            cx.update(|window, cx| window.draw(cx).clear());
        }
        assert_eq!(view.read_with(cx, |view, _| view.screen.lines.len()), 3);
    }
}
