//! The command palette: every action that can run from where the keyboard is,
//! by its name, filtered as one types.

use std::cmp::Reverse;

use gpui::{
    Action, Context, Deferred, Entity, FocusHandle, Focusable, HighlightStyle, KeyBinding,
    KeyDownEvent, ScrollHandle, StyledText, Subscription, Window, anchored, deferred, div, point,
    prelude::*, px,
};

use super::commands;
use super::name_editor::{NameEditor, NameEditorEvent};
use super::sidebar::LABEL_SCALE;
use super::workspace::{TogglePalette, Workspace};

const WIDTH: f32 = 500.0;
const TOP: f32 = 80.0;
const WINDOW_MARGIN: f32 = 8.0;
const FIELD_HEIGHT: f32 = 42.0;
const ROW_HEIGHT: f32 = 30.0;
const LIST_HEIGHT: f32 = 12.0 * ROW_HEIGHT;
const LIST_PADDING: f32 = 6.0;

/// What a character of the query is worth in a name: at the start of a word,
/// right after the one before it, or anywhere else.
const WORD_START: i32 = 8;
const IN_A_ROW: i32 = 6;
const ANYWHERE: i32 = 1;

/// A score, and where the characters that make it are, in bytes.
type Matched = (i32, Vec<usize>);

/// How well `query` matches `name`, and where each of its characters is: all
/// of them, in order, spaces and case left aside. `None` when one is missing.
fn fuzzy(query: &str, name: &str) -> Option<Matched> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let name: Vec<(usize, char)> = name.char_indices().map(|(at, c)| (at, lower(c))).collect();
    let worth = |index: usize| match index.checked_sub(1) {
        Some(before) if name[before].1.is_alphanumeric() => ANYWHERE,
        _ => WORD_START,
    };
    // For the query up to the current character: the best score with it on each
    // character of the name, and the places that make it.
    let mut best: Option<Vec<Option<Matched>>> = None;
    for wanted in query.chars().filter(|c| !c.is_whitespace()).map(lower) {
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

/// The keys of a shortcut, as macOS writes them in its menus.
fn keys(binding: &KeyBinding) -> String {
    let mut text = String::new();
    for keystroke in binding.keystrokes() {
        let modifiers = keystroke.modifiers();
        for (held, sign) in [
            (modifiers.control, '⌃'),
            (modifiers.alt, '⌥'),
            (modifiers.shift, '⇧'),
            (modifiers.platform, '⌘'),
        ] {
            if held {
                text.push(sign);
            }
        }
        match keystroke.key() {
            "left" => text.push('←'),
            "right" => text.push('→'),
            "up" => text.push('↑'),
            "down" => text.push('↓'),
            "tab" => text.push('⇥'),
            key => text.push_str(&key.to_uppercase()),
        }
    }
    text
}

struct Command {
    name: &'static str,
    action: Box<dyn Action>,
    keys: Option<String>,
}

/// A command that matches what is typed.
struct Found {
    /// Its place in `Palette::commands`.
    command: usize,
    /// The characters of its name that match, in bytes.
    places: Vec<usize>,
}

/// What the palette holds while it is open.
pub(super) struct Palette {
    editor: Entity<NameEditor>,
    /// What had the keyboard before: the actions run from there.
    focus: FocusHandle,
    commands: Vec<Command>,
    /// The text of the editor, as last seen.
    query: String,
    /// The best first.
    found: Vec<Found>,
    selected: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Palette {
    /// Looks for what is typed; the commands in `recent` come before those that
    /// match as well.
    fn filter(&mut self, recent: &[&'static str]) {
        let mut found: Vec<(i32, usize, Found)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| {
                let (score, places) = fuzzy(&self.query, command.name)?;
                let rank = recent.iter().position(|name| *name == command.name);
                let found = Found {
                    command: index,
                    places,
                };
                Some((score, rank.unwrap_or(recent.len()), found))
            })
            .collect();
        // Stable: the rest keeps the order of the commands.
        found.sort_by_key(|(score, rank, _)| (Reverse(*score), *rank));
        self.found = found.into_iter().map(|(_, _, found)| found).collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }
}

impl Workspace {
    /// `cmd-k`: opens the palette, or closes it.
    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        let focus = window
            .focused(cx)
            .unwrap_or_else(|| self.focus_handle.clone());
        let available = window.available_actions(cx);
        let commands = commands::all()
            .into_iter()
            .filter(|(_, action)| {
                !action.partial_eq(&TogglePalette)
                    && available.iter().any(|other| other.partial_eq(&**action))
            })
            .map(|(name, action)| Command {
                name,
                keys: window
                    .highest_precedence_binding_for_action_in(&*action, &focus)
                    .map(|binding| keys(&binding)),
                action,
            })
            .collect();
        let (text, selection) = (self.theme.text, self.theme.terminal.selection);
        let editor = cx.new(|cx| NameEditor::new(String::new(), text, selection, cx));
        let handle = editor.focus_handle(cx);
        let subscriptions = vec![
            cx.observe(&editor, |workspace, editor, cx| {
                let recent = &workspace.recent_commands;
                if let Some(palette) = &mut workspace.palette
                    && palette.query != editor.read(cx).text()
                {
                    palette.query = editor.read(cx).text().to_string();
                    palette.filter(recent);
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &editor,
                window,
                |workspace, _, event, window, cx| match event {
                    NameEditorEvent::Commit(_) => workspace.run_selected_command(window, cx),
                    NameEditorEvent::Cancel => workspace.close_palette(window, cx),
                },
            ),
            // The keyboard went elsewhere, to another tab for instance. It did
            // not when the whole window lost it.
            cx.on_blur(&handle, window, |workspace, window, cx| {
                let focused = window.focused(cx);
                if let Some(palette) = &workspace.palette
                    && focused != Some(palette.editor.focus_handle(cx))
                {
                    workspace.palette = None;
                    cx.notify();
                }
            }),
        ];
        let mut palette = Palette {
            editor,
            focus,
            commands,
            query: String::new(),
            found: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        palette.filter(&self.recent_commands);
        self.palette = Some(palette);
        window.focus(&handle);
        cx.notify();
    }

    /// Closes the palette and gives the keyboard back.
    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = self.palette.take() {
            window.focus(&palette.focus);
            cx.notify();
        }
    }

    fn run_selected_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.palette
            && let Some(found) = palette.found.get(palette.selected)
        {
            self.run_command(found.command, window, cx);
        }
    }

    /// Runs a command of the palette from where the keyboard was, and closes
    /// the palette.
    fn run_command(&mut self, command: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette else {
            return;
        };
        let Command { name, action, .. } = &palette.commands[command];
        let (name, action) = (*name, action.boxed_clone());
        self.recent_commands.retain(|recent| *recent != name);
        self.recent_commands.insert(0, name);
        self.close_palette(window, cx);
        window.dispatch_action(action, cx);
    }

    /// Up and down go through the commands, and around.
    fn on_palette_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let count = palette.found.len();
        let step = match event.keystroke.key.as_str() {
            "up" => count.saturating_sub(1),
            "down" => 1,
            _ => return,
        };
        if count > 0 {
            palette.selected = (palette.selected + step) % count;
            palette.scroll.scroll_to_item(palette.selected);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_palette(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let palette = self.palette.as_ref()?;
        let theme = &self.theme;
        let viewport = window.viewport_size();
        let width = px(WIDTH).min(viewport.width - px(2.0 * WINDOW_MARGIN));
        let room = viewport.height - px(TOP + FIELD_HEIGHT + WINDOW_MARGIN);
        let accent = HighlightStyle {
            color: Some(theme.text_accent.into()),
            ..HighlightStyle::default()
        };
        let rows = palette.found.iter().enumerate().map(|(index, found)| {
            let Command { name, keys, .. } = &palette.commands[found.command];
            let command = found.command;
            let places = found.places.iter().map(|at| {
                let length = name[*at..].chars().next().map_or(0, char::len_utf8);
                (*at..at + length, accent)
            });
            div()
                .id(*name)
                .debug_selector(|| format!("command-{index}"))
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(px(ROW_HEIGHT))
                .px(px(10.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .map(|row| match index == palette.selected {
                    true => row.bg(theme.element_selected),
                    false => row.hover(|style| style.bg(theme.element_hover)),
                })
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.run_command(command, window, cx);
                }))
                .child(StyledText::new(*name).with_highlights(places))
                .children(
                    keys.clone()
                        .map(|keys| div().text_color(theme.text_muted).child(keys)),
                )
        });
        let list = div()
            .id("commands")
            .flex()
            .flex_col()
            .max_h(px(LIST_HEIGHT + 2.0 * LIST_PADDING).min(room).max(px(0.0)))
            .p(px(LIST_PADDING))
            .overflow_y_scroll()
            .track_scroll(&palette.scroll)
            .children(rows);
        let hint = |text: &'static str| div().text_color(theme.text_muted).child(text);
        let field = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(FIELD_HEIGHT))
            .px(px(LIST_PADDING + 10.0))
            .border_b_1()
            .border_color(theme.border)
            .children(
                palette
                    .query
                    .is_empty()
                    .then(|| hint("Run a command…").absolute()),
            )
            .child(palette.editor.clone());
        let nothing = palette.found.is_empty().then(|| {
            hint("No such command")
                .px(px(LIST_PADDING + 10.0))
                .pb(px(10.0))
        });
        let panel = div()
            .id("command-palette")
            .debug_selector(|| "command-palette".to_string())
            .occlude()
            .capture_key_down(cx.listener(Self::on_palette_key))
            .on_mouse_down_out(cx.listener(|workspace, _, window, cx| {
                workspace.close_palette(window, cx);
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
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::super::workspace::test_support::{
        drawn_bounds, open_workspace, start_daemon, wait_for_first_session, wait_until,
    };
    use super::super::workspace::{NextTab, ToggleSettings};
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
    }

    #[test]
    fn shortcuts_read_as_in_the_menus() {
        let shown = |shortcut| keys(&KeyBinding::new(shortcut, NextTab, None));
        assert_eq!(shown("cmd-shift-k"), "⇧⌘K");
        assert_eq!(shown("ctrl-tab"), "⌃⇥");
        assert_eq!(shown("cmd-alt-left"), "⌥⌘←");
        assert_eq!(shown("cmd-,"), "⌘,");
    }

    /// The names the palette shows, from the top. `None` while it is closed.
    fn shown(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> Option<Vec<&'static str>> {
        cx.update(|window, cx| window.draw(cx).clear());
        workspace.read_with(cx, |workspace, _| {
            let palette = workspace.palette.as_ref()?;
            let name = |found: &Found| palette.commands[found.command].name;
            Some(palette.found.iter().map(name).collect())
        })
    }

    #[gpui::test]
    fn commands_run_from_where_the_keyboard_was(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("palette");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear();
        });

        // In a terminal, its commands too, but not those of a draft.
        cx.simulate_input("echo before");
        cx.simulate_keystrokes("enter cmd-k");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[0], "New Claude Tab");
        for name in ["Clear Terminal", "Find in Terminal", "Settings…"] {
            assert!(names.contains(&name), "no {name}");
        }
        for name in ["Save Draft As…", "Command Palette"] {
            assert!(!names.contains(&name), "{name} is there");
        }
        workspace.read_with(cx, |workspace, _| {
            let commands = &workspace.palette.as_ref().unwrap().commands;
            let keys = |name| {
                let command = commands.iter().find(|command| command.name == name);
                command.unwrap().keys.clone()
            };
            assert_eq!(keys("Clear Terminal").as_deref(), Some("⇧⌘K"));
            assert_eq!(keys("New Claude Tab").as_deref(), Some("⌘T"));
            assert_eq!(keys("Quit and Stop All Sessions"), None);
        });

        // It is the terminal that is cleared, and that gets the keyboard back.
        let text = |workspace: &Workspace, cx: &gpui::App| {
            let terminal = workspace.focused_terminal().unwrap().read(cx);
            terminal.screen().text()
        };
        wait_until(&workspace, cx, |workspace, cx| {
            text(workspace, cx).contains("\nbefore\n")
        });
        cx.simulate_input("clear");
        assert_eq!(shown(&workspace, cx).unwrap()[0], "Clear Terminal");
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(&workspace, cx), None);
        wait_until(&workspace, cx, |workspace, cx| {
            !text(workspace, cx).contains("before")
        });
        cx.simulate_input("echo after");
        wait_until(&workspace, cx, |workspace, cx| {
            text(workspace, cx).contains("echo after")
        });

        // What ran last comes first, until something is typed.
        cx.simulate_keystrokes("cmd-k");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[..2], ["Clear Terminal", "New Claude Tab"]);
        cx.simulate_input("zzz");
        assert_eq!(shown(&workspace, cx), Some(vec![]));
        cx.simulate_keystrokes("down enter escape");
        assert_eq!(shown(&workspace, cx), None);

        // The arrows go around; a click runs too.
        cx.simulate_keystrokes("cmd-k");
        cx.simulate_input("sett");
        assert_eq!(shown(&workspace, cx).unwrap()[0], "Settings…");
        cx.simulate_keystrokes("backspace backspace backspace backspace up");
        let (selected, count) = workspace.read_with(cx, |workspace, _| {
            let palette = workspace.palette.as_ref().unwrap();
            (palette.selected, palette.found.len())
        });
        assert_eq!(selected, count - 1);
        cx.simulate_keystrokes("down");
        cx.simulate_input("new draft");
        let row = drawn_bounds("command-0", cx).unwrap();
        cx.simulate_click(row.center(), Modifiers::none());
        assert_eq!(shown(&workspace, cx), None);
        workspace.read_with(cx, |workspace, _| assert_eq!(workspace.drafts.len(), 1));

        // In a draft, its own commands, and what is typed next is for it.
        cx.simulate_keystrokes("cmd-k");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[..2], ["New Draft", "New Claude Tab"]);
        assert!(names.contains(&"Save Draft As…") && !names.contains(&"Clear Terminal"));

        // Another tab: the keyboard is elsewhere, the palette goes.
        cx.simulate_keystrokes("cmd-1");
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(shown(&workspace, cx), None);
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_palette_gives_the_keyboard_back_to_what_had_it(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("palette-focus");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // Above the settings panel, then closed by the same keys, by escape
        // and by a click elsewhere.
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(ToggleSettings), cx);
        });
        cx.update(|window, cx| window.draw(cx).clear());
        let before = cx.update(|window, cx| window.focused(cx));
        for close in ["cmd-k", "escape", ""] {
            cx.simulate_keystrokes("cmd-k");
            assert!(shown(&workspace, cx).is_some());
            assert_ne!(cx.update(|window, cx| window.focused(cx)), before);
            if close.is_empty() {
                let palette = drawn_bounds("command-palette", cx).unwrap();
                let beside = palette.bottom_right() + point(px(20.0), px(20.0));
                cx.simulate_click(beside, Modifiers::none());
                assert_eq!(shown(&workspace, cx), None);
            } else {
                cx.simulate_keystrokes(close);
                assert_eq!(shown(&workspace, cx), None);
                assert_eq!(cx.update(|window, cx| window.focused(cx)), before);
            }
        }
        daemon.shutdown();
    }
}
