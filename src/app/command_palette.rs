//! The command palette: every action that can run from where the keyboard is,
//! by its name.

use gpui::{Action, Context, KeyBinding, Window};

use super::commands;
use super::picker::{Choice, Item, PickerKind};
use super::workspace::{TogglePalette, Workspace};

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

impl Workspace {
    /// `cmd-shift-p`: opens the palette, or closes it.
    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_picker(
            PickerKind::Commands,
            |workspace, focus, window, cx| {
                let available = window.available_actions(cx);
                let recent = &workspace.recent_commands;
                let mut commands: Vec<Item> = commands::all()
                    .into_iter()
                    .filter(|(_, action)| {
                        !action.partial_eq(&TogglePalette)
                            && available.iter().any(|other| other.partial_eq(&**action))
                    })
                    .map(|(name, action)| Item {
                        name: name.to_string(),
                        detail: String::new(),
                        choice: Choice::Command {
                            keys: window
                                .highest_precedence_binding_for_action_in(&*action, focus)
                                .map(|binding| keys(&binding)),
                            action,
                        },
                    })
                    .collect();
                // Stable: the rest keeps the order of the table.
                commands.sort_by_key(|command| {
                    let rank = recent.iter().position(|name| *name == command.name);
                    rank.unwrap_or(recent.len())
                });
                commands
            },
            window,
            cx,
        );
    }

    /// Runs a command of the palette, from where the keyboard is again.
    pub(super) fn run_command(
        &mut self,
        name: String,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recent_commands.retain(|recent| *recent != name);
        self.recent_commands.insert(0, name);
        window.dispatch_action(action, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, point, px};

    use super::super::workspace::test_support::{
        drawn_bounds, open_workspace, picker_names as shown, start_daemon, wait_for_first_session,
        wait_until,
    };
    use super::super::workspace::{NextTab, ToggleSettings};
    use super::*;

    #[test]
    fn shortcuts_read_as_in_the_menus() {
        let shown = |shortcut| keys(&KeyBinding::new(shortcut, NextTab, None));
        assert_eq!(shown("cmd-shift-k"), "⇧⌘K");
        assert_eq!(shown("ctrl-tab"), "⌃⇥");
        assert_eq!(shown("cmd-alt-left"), "⌥⌘←");
        assert_eq!(shown("cmd-,"), "⌘,");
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
        cx.simulate_keystrokes("enter cmd-shift-p");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[..2], ["Go to Claude…", "New Claude Tab"]);
        for name in ["Clear Terminal", "Find in Terminal", "Settings…"] {
            assert!(names.iter().any(|shown| shown == name), "no {name}");
        }
        for name in ["Save Draft As…", "Command Palette"] {
            assert!(!names.iter().any(|shown| shown == name), "{name} is there");
        }
        workspace.read_with(cx, |workspace, _| {
            let picker = workspace.picker.as_ref().unwrap();
            let keys = |name| match &picker.item(name).choice {
                Choice::Command { keys, .. } => keys.clone(),
                Choice::Claude(_) => panic!("{name} is a Claude"),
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
        cx.simulate_keystrokes("cmd-shift-p");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[..2], ["Clear Terminal", "Go to Claude…"]);
        cx.simulate_input("zzz");
        assert_eq!(shown(&workspace, cx), Some(vec![]));
        cx.simulate_keystrokes("down enter escape");
        assert_eq!(shown(&workspace, cx), None);

        // The arrows go around; a click runs too.
        cx.simulate_keystrokes("cmd-shift-p");
        cx.simulate_input("sett");
        assert_eq!(shown(&workspace, cx).unwrap()[0], "Settings…");
        cx.simulate_keystrokes("backspace backspace backspace backspace up");
        let (selected, count) = workspace.read_with(cx, |workspace, _| {
            let picker = workspace.picker.as_ref().unwrap();
            (picker.selected(), picker.names().len())
        });
        assert_eq!(selected, count - 1);
        cx.simulate_keystrokes("down");
        cx.simulate_input("new draft");
        let row = drawn_bounds("item-0", cx).unwrap();
        cx.simulate_click(row.center(), Modifiers::none());
        assert_eq!(shown(&workspace, cx), None);
        workspace.read_with(cx, |workspace, _| assert_eq!(workspace.drafts.len(), 1));

        // In a draft, its own commands, and what is typed next is for it.
        cx.simulate_keystrokes("cmd-shift-p");
        let names = shown(&workspace, cx).unwrap();
        assert_eq!(names[..2], ["New Draft", "Go to Claude…"]);
        assert!(
            names.contains(&"Save Draft As…".to_string())
                && !names.contains(&"Clear Terminal".to_string())
        );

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
        for close in ["cmd-shift-p", "escape", ""] {
            cx.simulate_keystrokes("cmd-shift-p");
            assert!(shown(&workspace, cx).is_some());
            assert_ne!(cx.update(|window, cx| window.focused(cx)), before);
            if close.is_empty() {
                let palette = drawn_bounds("picker", cx).unwrap();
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
