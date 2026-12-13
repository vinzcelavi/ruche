//! A list to pick from, over the window: a field, and what matches the text
//! typed in it. The command palette and the list of the Claudes are two of them.

use std::cmp::Reverse;

use gpui::{
    Action, Context, Deferred, Entity, FocusHandle, Focusable, HighlightStyle, KeyDownEvent, Rgba,
    ScrollHandle, StyledText, Subscription, Window, anchored, deferred, div, point, prelude::*, px,
};

use super::name_editor::{NameEditor, NameEditorEvent};
use super::sidebar::{LABEL_SCALE, unread_dot};
use super::workspace::Workspace;
use crate::protocol::SessionId;

const WIDTH: f32 = 560.0;
const TOP: f32 = 80.0;
const WINDOW_MARGIN: f32 = 8.0;
const FIELD_HEIGHT: f32 = 42.0;
const ROW_HEIGHT: f32 = 30.0;
const ROW_PADDING: f32 = 10.0;
const LIST_HEIGHT: f32 = 12.0 * ROW_HEIGHT;
const LIST_PADDING: f32 = 6.0;

/// How much of the text's color the selected row takes, and the one under the
/// pointer. The theme's own selection hardly shows on an opaque surface.
const SELECTED_ALPHA: f32 = 0.13;
const HOVERED_ALPHA: f32 = 0.06;

/// What a character of the query is worth in a name: at the start of a word,
/// right after the one before it, or anywhere else.
const WORD_START: i32 = 8;
const IN_A_ROW: i32 = 6;
const ANYWHERE: i32 = 1;

/// A score, and where the characters that make it are, in bytes.
type Matched = (i32, Vec<usize>);

/// How well `query` matches `name`: each of its words does, in any order.
/// `None` when one does not.
fn fuzzy(query: &str, name: &str) -> Option<Matched> {
    let mut score = 0;
    let mut places = Vec::new();
    for word in query.split_whitespace() {
        let (word_score, word_places) = fuzzy_word(word, name)?;
        score += word_score;
        places.extend(word_places);
    }
    places.sort();
    places.dedup();
    Some((score, places))
}

/// A character as it is compared: whatever its case, and without the accents
/// of French, which one leaves out when typing fast.
fn plain(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'â' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        c => c,
    }
}

/// How well a word matches `name`, and where each of its characters is: all of
/// them, in order. `None` when one is missing.
fn fuzzy_word(word: &str, name: &str) -> Option<Matched> {
    let name: Vec<(usize, char)> = name.char_indices().map(|(at, c)| (at, plain(c))).collect();
    let worth = |index: usize| match index.checked_sub(1) {
        Some(before) if name[before].1.is_alphanumeric() => ANYWHERE,
        _ => WORD_START,
    };
    // For the word up to the current character: the best score with it on each
    // character of the name, and the places that make it.
    let mut best: Option<Vec<Option<Matched>>> = None;
    for wanted in word.chars().map(plain) {
        let next = (0..name.len()).map(|index| {
            if name[index].1 != wanted {
                return None;
            }
            let (score, mut places) = match &best {
                None => (0, Vec::new()),
                Some(best) => (0..index)
                    .filter_map(|before| {
                        let (score, places) = best[before].as_ref()?;
                        let in_a_row = if before + 1 == index { IN_A_ROW } else { 0 };
                        Some((score + in_a_row, places))
                    })
                    .max_by_key(|(score, _)| *score)
                    .map(|(score, places)| (score, places.clone()))?,
            };
            places.push(name[index].0);
            Some((score + worth(index), places))
        });
        best = Some(next.collect());
    }
    match best {
        None => Some((0, Vec::new())),
        Some(best) => best.into_iter().flatten().max_by_key(|(score, _)| *score),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerKind {
    Commands,
    Claudes,
}

impl PickerKind {
    fn placeholder(self) -> &'static str {
        match self {
            PickerKind::Commands => "Run a command…",
            PickerKind::Claudes => "Go to a Claude…",
        }
    }
}

/// What picking an item does.
pub(super) enum Choice {
    /// Runs an action from where the keyboard was. `keys` is its shortcut.
    Command {
        action: Box<dyn Action>,
        keys: Option<String>,
    },
    /// Goes to a Claude's tab.
    Claude(SessionId),
}

pub(super) struct Item {
    pub(super) name: String,
    /// What else is said of it, at its right. What is typed may be in there too.
    pub(super) detail: String,
    pub(super) choice: Choice,
}

/// An item that matches what is typed.
struct Found {
    /// Its place in `Picker::items`.
    item: usize,
    /// The characters that match, in bytes: in its name, then in its detail.
    places: (Vec<usize>, Vec<usize>),
}

/// What the list holds while it is open.
pub(super) struct Picker {
    pub(super) kind: PickerKind,
    editor: Entity<NameEditor>,
    /// What had the keyboard before.
    focus: FocusHandle,
    /// In the order they have while nothing is typed.
    items: Vec<Item>,
    /// The text of the editor, as last seen.
    query: String,
    /// The best first.
    found: Vec<Found>,
    selected: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Picker {
    fn filter(&mut self) {
        let mut found: Vec<(i32, Found)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let text = format!("{} {}", item.name, item.detail);
                let (score, places) = fuzzy(&self.query, &text)?;
                let detail = item.name.len() + 1;
                let (name, rest): (Vec<_>, Vec<_>) =
                    places.into_iter().partition(|at| *at < detail);
                let rest = rest.into_iter().map(|at| at - detail).collect();
                let found = Found {
                    item: index,
                    places: (name, rest),
                };
                Some((score, found))
            })
            .collect();
        // Stable: those that match as well keep their order.
        found.sort_by_key(|(score, _)| Reverse(*score));
        self.found = found.into_iter().map(|(_, found)| found).collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    /// The names shown, from the top.
    #[cfg(test)]
    pub(super) fn names(&self) -> Vec<String> {
        let name = |found: &Found| self.items[found.item].name.clone();
        self.found.iter().map(name).collect()
    }

    #[cfg(test)]
    pub(super) fn item(&self, name: &str) -> &Item {
        let item = self.items.iter().find(|item| item.name == name);
        item.unwrap_or_else(|| panic!("no {name}"))
    }

    #[cfg(test)]
    pub(super) fn selected(&self) -> usize {
        self.selected
    }
}

impl Workspace {
    /// Opens the list of `kind`, its items made by `items`, or closes it. It
    /// takes the place of the other list.
    pub(super) fn toggle_picker(
        &mut self,
        kind: PickerKind,
        items: impl FnOnce(&Workspace, &FocusHandle, &Window, &gpui::App) -> Vec<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.picker.as_ref().map(|picker| picker.kind);
        self.close_picker(window, cx);
        if open == Some(kind) {
            return;
        }
        let focus = window
            .focused(cx)
            .unwrap_or_else(|| self.focus_handle.clone());
        let items = items(self, &focus, window, cx);
        let (text, selection) = (self.theme.text, self.theme.terminal.selection);
        let editor = cx.new(|cx| NameEditor::new(String::new(), text, selection, cx));
        let handle = editor.focus_handle(cx);
        let subscriptions = vec![
            cx.observe(&editor, |workspace, editor, cx| {
                if let Some(picker) = &mut workspace.picker
                    && picker.query != editor.read(cx).text()
                {
                    picker.query = editor.read(cx).text().to_string();
                    picker.filter();
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &editor,
                window,
                |workspace, _, event, window, cx| match event {
                    NameEditorEvent::Commit(_) => workspace.pick_selected(window, cx),
                    NameEditorEvent::Cancel => workspace.close_picker(window, cx),
                },
            ),
            // The keyboard went elsewhere, to another tab for instance. It did
            // not when the whole window lost it.
            cx.on_blur(&handle, window, |workspace, window, cx| {
                let focused = window.focused(cx);
                if let Some(picker) = &workspace.picker
                    && focused != Some(picker.editor.focus_handle(cx))
                {
                    workspace.picker = None;
                    cx.notify();
                }
            }),
        ];
        let mut picker = Picker {
            kind,
            editor,
            focus,
            items,
            query: String::new(),
            found: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        picker.filter();
        self.picker = Some(picker);
        window.focus(&handle);
        cx.notify();
    }

    /// Closes the list and gives the keyboard back.
    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker.take() {
            window.focus(&picker.focus);
            cx.notify();
        }
    }

    fn pick_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &self.picker
            && let Some(found) = picker.found.get(picker.selected)
        {
            self.pick(found.item, window, cx);
        }
    }

    /// Closes the list and does what its item says.
    fn pick(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let Item { name, choice, .. } = picker.items.swap_remove(item);
        self.close_picker(window, cx);
        match choice {
            Choice::Command { action, .. } => self.run_command(name, action, window, cx),
            // It may have been closed in the meantime.
            Choice::Claude(id) if self.sessions.iter().any(|session| session.id == id) => {
                self.activate(id, window, cx);
            }
            Choice::Claude(_) => {}
        }
    }

    /// Up and down go through the items, and around.
    fn on_picker_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let count = picker.found.len();
        let step = match event.keystroke.key.as_str() {
            "up" => count.saturating_sub(1),
            "down" => 1,
            _ => return,
        };
        if count > 0 {
            picker.selected = (picker.selected + step) % count;
            picker.scroll.scroll_to_item(picker.selected);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_picker(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let picker = self.picker.as_ref()?;
        let theme = &self.theme;
        let viewport = window.viewport_size();
        let width = px(WIDTH).min(viewport.width - px(2.0 * WINDOW_MARGIN));
        let room = viewport.height - px(TOP + FIELD_HEIGHT + WINDOW_MARGIN);
        let accent = HighlightStyle {
            color: Some(theme.text_accent.into()),
            ..HighlightStyle::default()
        };
        let highlighted = |text: &str, places: &[usize]| {
            let places = places.iter().map(|at| {
                let length = text[*at..].chars().next().map_or(0, char::len_utf8);
                (*at..at + length, accent)
            });
            StyledText::new(text.to_string()).with_highlights(places)
        };
        let veil = |alpha: f32| Rgba {
            a: alpha,
            ..theme.text
        };
        let aside = || div().flex_none().text_color(theme.text_faint());
        let rows = picker.found.iter().enumerate().map(|(index, found)| {
            let item = &picker.items[found.item];
            let picked = found.item;
            let row = div()
                .id(("item", picked))
                .debug_selector(|| format!("item-{index}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .h(px(ROW_HEIGHT))
                .px(px(ROW_PADDING))
                .rounded(px(6.0))
                .cursor_pointer()
                .map(|row| match index == picker.selected {
                    true => row.bg(veil(SELECTED_ALPHA)),
                    false => row.hover(|style| style.bg(veil(HOVERED_ALPHA))),
                })
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.pick(picked, window, cx);
                }));
            let name = div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(highlighted(&item.name, &found.places.0));
            match &item.choice {
                Choice::Command { keys, .. } => row
                    .child(name)
                    .children(keys.clone().map(|keys| aside().child(keys))),
                Choice::Claude(id) => row
                    .children(self.render_status_of(*id))
                    .child(name)
                    .children(self.unread.contains(id).then(unread_dot))
                    .child(
                        aside()
                            .max_w(width * 0.45)
                            .truncate()
                            .child(highlighted(&item.detail, &found.places.1)),
                    ),
            }
        });
        let list = div()
            .id("items")
            .flex()
            .flex_col()
            .max_h(px(LIST_HEIGHT + 2.0 * LIST_PADDING).min(room).max(px(0.0)))
            .p(px(LIST_PADDING))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll)
            .children(rows);
        let hint = |text: &'static str| div().text_color(theme.text_faint()).child(text);
        let field = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(FIELD_HEIGHT))
            .px(px(LIST_PADDING + ROW_PADDING))
            .border_b_1()
            .border_color(theme.border)
            .children(
                picker
                    .query
                    .is_empty()
                    .then(|| hint(picker.kind.placeholder()).absolute()),
            )
            .child(picker.editor.clone());
        let nothing = picker.found.is_empty().then(|| {
            let text = match picker.items.is_empty() {
                true => "No Claude is open",
                false => "Nothing matches",
            };
            hint(text)
                .px(px(LIST_PADDING + ROW_PADDING))
                .pb(px(ROW_PADDING))
        });
        let panel = div()
            .id("picker")
            .debug_selector(|| "picker".to_string())
            .occlude()
            .capture_key_down(cx.listener(Self::on_picker_key))
            .on_mouse_down_out(cx.listener(|workspace, _, window, cx| {
                workspace.close_picker(window, cx);
            }))
            .flex()
            .flex_col()
            .w(width)
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated_surface)
            .shadow_lg()
            .text_color(theme.text)
            .text_size(px(self.settings.ui_font_size * LABEL_SCALE))
            .child(field)
            .child(list)
            .children(nothing);
        Some(
            deferred(
                anchored()
                    .position(point((viewport.width - width) / 2.0, px(TOP)))
                    .child(panel),
            )
            .with_priority(2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(query: &str, names: &[&'a str]) -> &'a str {
        let score = |name: &&&str| fuzzy(query, name).map(|(score, _)| score);
        let mut found: Vec<&&str> = names.iter().filter(|name| score(name).is_some()).collect();
        found.sort_by_key(|name| Reverse(score(name)));
        found.first().map_or("", |name| name)
    }

    #[test]
    fn what_is_typed_matches_the_starts_of_words_and_runs_of_letters_first() {
        let names = [
            "New Claude Tab",
            "Split Right",
            "Close Tab",
            "Clear Terminal",
            "Next Tab",
        ];
        assert_eq!(best("ct", &names), "New Claude Tab");
        assert_eq!(best("clo", &names), "Close Tab");
        assert_eq!(best("SPLIT r", &names), "Split Right");
        assert_eq!(best("term", &names), "Clear Terminal");
        assert_eq!(best("nt", &names), "New Claude Tab");
        assert_eq!(best("next", &names), "Next Tab");
        assert_eq!(best("tabs", &names), "");
        // The run of letters rather than the first ones there are.
        assert_eq!(fuzzy("ter", "Clear Terminal").unwrap().1, [6, 7, 8]);
        // In bytes.
        assert_eq!(fuzzy("…", "é Settings…").unwrap().1, [11]);
        assert_eq!(fuzzy(" ", "Copy").unwrap(), (0, vec![]));
        // Words in any order, with or without their accents.
        let claude = "Répondre aux offres ruche · main";
        assert!(fuzzy("ruche repondre", claude).is_some());
        assert!(fuzzy("Répondre", claude).is_some());
        assert!(fuzzy("ruche logs", claude).is_none());
        assert_eq!(fuzzy("n ne", "New").unwrap().1, [0, 1]);
    }
}
