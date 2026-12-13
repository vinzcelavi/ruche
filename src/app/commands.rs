//! The names of the actions, shared by the menus and the command palette.

use gpui::{Action, MenuItem};

use super::draft_editor::SaveAs;
use super::terminal_view::{Clear, Copy, Find, FindNext, FindPrevious, Paste, SelectAll};
use super::workspace::*;
use super::{About, Hide, HideOthers, Quit, ShowAll};

/// Every action the user can run, in the order the palette has for them.
pub(super) fn all() -> Vec<(&'static str, Box<dyn Action>)> {
    fn named(name: &'static str, action: impl Action) -> (&'static str, Box<dyn Action>) {
        (name, Box::new(action))
    }
    vec![
        named("Go to Claude…", GoToClaude),
        named("New Claude Tab", NewClaudeTab),
        named("New Claude Tab, Other Account", NewAccountTab),
        named("New Shell Tab", NewShellTab),
        named("New Draft", NewDraft),
        named("Save Draft As…", SaveAs),
        named("Close Tab", CloseTab),
        named("Split Right", SplitRight),
        named("Split Down", SplitDown),
        named("Find in Terminal", Find),
        named("Find Next", FindNext),
        named("Find Previous", FindPrevious),
        named("Clear Terminal", Clear),
        named("Copy", Copy),
        named("Paste", Paste),
        named("Select All", SelectAll),
        named("Next Tab", NextTab),
        named("Previous Tab", PreviousTab),
        named("Go to Tab 1", ActivateTab1),
        named("Go to Tab 2", ActivateTab2),
        named("Go to Tab 3", ActivateTab3),
        named("Go to Tab 4", ActivateTab4),
        named("Go to Tab 5", ActivateTab5),
        named("Go to Tab 6", ActivateTab6),
        named("Go to Tab 7", ActivateTab7),
        named("Go to Tab 8", ActivateTab8),
        named("Go to Tab 9", ActivateTab9),
        named("Go to Left Pane", FocusPaneLeft),
        named("Go to Right Pane", FocusPaneRight),
        named("Go to Pane Above", FocusPaneUp),
        named("Go to Pane Below", FocusPaneDown),
        named("Command Palette", TogglePalette),
        named("Toggle Sidebar", ToggleSidebar),
        named("Zoom In", ZoomIn),
        named("Zoom Out", ZoomOut),
        named("Reset Zoom", ZoomReset),
        named("Settings…", ToggleSettings),
        named("About Ruche", About),
        named("Hide Ruche", Hide),
        named("Hide Others", HideOthers),
        named("Show All", ShowAll),
        named("Quit and Stop All Sessions", QuitAndStopAll),
        named("Quit Ruche", Quit),
    ]
}

/// A menu item that runs `action`, under its name.
pub(super) fn item(action: impl Action) -> MenuItem {
    let (name, _) = all()
        .into_iter()
        .find(|(_, known)| known.partial_eq(&action))
        .expect("every action has a name");
    MenuItem::action(name, action)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn every_action_has_a_name_of_its_own(cx: &mut TestAppContext) {
        let all = all();
        let registered: Vec<&str> = cx.update(|cx| {
            let names = cx.all_action_names().iter().copied();
            names
                .filter(|name| {
                    ["ruche::", "workspace::", "terminal::", "draft::"]
                        .iter()
                        .any(|namespace| name.starts_with(namespace))
                })
                .collect()
        });
        for action in &registered {
            let count = all.iter().filter(|(_, known)| known.name() == *action);
            assert_eq!(count.count(), 1, "{action}");
        }
        assert_eq!(registered.len(), all.len());
        let mut names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len());
    }
}
