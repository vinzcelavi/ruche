//! Drafts: tabs of plain text, to prepare a prompt or a message. They belong
//! to the app alone; the daemon knows terminals only. Their text is kept in
//! the state directory until the tab is closed.
//!
//! ctrl-g in Claude Code opens its prompt in one too, through `ruche edit`,
//! and the settings panel opens `settings.json` in one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Context, Entity, Focusable, PromptLevel, Window, prelude::*};
use serde::{Deserialize, Serialize};

use super::draft_editor::{DraftEditor, DraftEvent};
use super::workspace::Workspace;
use crate::daemon::store::write_atomically;
use crate::paths::home_dir;
use crate::protocol::{ClientMessage, SessionId};
use crate::settings::Settings;

/// Drafts share the layout with the sessions: their ids start far above those
/// the daemon gives.
const FIRST_DRAFT: SessionId = 1 << 63;

/// The file is written once the typing pauses.
const SAVE_DELAY: Duration = Duration::from_millis(300);

/// A title is cut there; the sidebar shows less.
const TITLE_LENGTH: usize = 80;

/// The name of a file is cut there, for the 255 bytes macOS allows.
const FILE_NAME_LENGTH: usize = 60;

pub(super) struct Draft {
    pub id: SessionId,
    pub editor: Entity<DraftEditor>,
    /// What `cmd-shift-s` last wrote to a file: closing the draft loses
    /// nothing as long as it is still the text.
    saved: Option<String>,
    /// The file it holds, when it came from ctrl-g or the settings panel.
    edit: Option<FileEdit>,
}

/// A file a draft holds, and gives back with `cmd-enter`.
#[derive(Clone)]
enum FileEdit {
    /// A prompt Claude Code handed over: its tab, and the file it reads back
    /// once the draft is gone.
    Prompt { session: SessionId, path: String },
    /// `settings.json`: written back only when it reads as settings.
    Settings(PathBuf),
}

impl Draft {
    /// What the sidebar calls it: the settings by their file's name, any
    /// other draft by its first line.
    pub(super) fn title(&self, cx: &App) -> String {
        match &self.edit {
            Some(FileEdit::Settings(_)) => "settings.json".to_string(),
            _ => title(self.editor.read(cx).text()),
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct SavedDraft {
    id: SessionId,
    text: String,
}

pub(super) fn is_draft(id: SessionId) -> bool {
    id >= FIRST_DRAFT
}

/// What the sidebar calls a draft: its first line with something on it.
pub(super) fn title(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or("Draft".to_string(), |line| {
            line.chars().take(TITLE_LENGTH).collect()
        })
}

/// The file name the save panel starts with. Without any dot but that of the
/// extension: GPUI takes `CLAUDE.md first.md` for a bug of macOS, and cuts it.
fn file_name(text: &str) -> String {
    let title = title(text).replace(['/', ':', '.'], "-");
    let name: String = title
        .trim_start_matches(['#', '-', ' '])
        .chars()
        .take(FILE_NAME_LENGTH)
        .collect();
    let name = name.trim_end();
    format!("{}.md", if name.is_empty() { "Draft" } else { name })
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join("drafts.json")
}

fn load(state_dir: &Path) -> Vec<SavedDraft> {
    let path = path(state_dir);
    let Ok(json) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&json).unwrap_or_else(|error| {
        // The next save would replace it: the text in it may matter.
        eprintln!("ruche: cannot read the drafts: {error}");
        let _ = std::fs::rename(&path, path.with_extension("json.unreadable"));
        Vec::new()
    })
}

impl Workspace {
    /// Brings back the drafts of the last run, and saves them from then on.
    pub(super) fn restore_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for saved in load(&self.daemon.state_dir) {
            self.add_draft(saved.id, saved.text, window, cx);
        }
        cx.on_app_quit(|workspace, cx| {
            workspace.save_drafts(cx);
            async {}
        })
        .detach();
    }

    fn add_draft(
        &mut self,
        id: SessionId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| DraftEditor::new(text, &self.settings, &self.theme, cx));
        cx.subscribe_in(
            &editor,
            window,
            move |workspace, _, event, window, cx| match event {
                DraftEvent::Changed => {
                    workspace.save_drafts_soon(cx);
                    // Its title may have changed.
                    cx.notify();
                }
                DraftEvent::Send => workspace.send_draft(id, window, cx),
                DraftEvent::SaveAs => workspace.save_draft_as(id, window, cx),
            },
        )
        .detach();
        self.follow_focus(id, &editor.focus_handle(cx), window, cx);
        self.drafts.push(Draft {
            id,
            editor,
            saved: None,
            edit: None,
        });
    }

    fn next_draft_id(&self) -> SessionId {
        let last = self.drafts.iter().map(|draft| draft.id).max();
        last.map_or(FIRST_DRAFT, |last| last + 1)
    }

    pub(super) fn draft(&self, id: SessionId) -> Option<&Draft> {
        self.drafts.iter().find(|draft| draft.id == id)
    }

    /// `cmd-n`: opens an empty draft, the one there is if any.
    pub(super) fn new_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_ready() {
            return;
        }
        let empty = self
            .drafts
            .iter()
            .find(|draft| draft.editor.read(cx).text().trim().is_empty())
            .map(|draft| draft.id);
        let id = empty.unwrap_or_else(|| {
            let id = self.next_draft_id();
            self.add_draft(id, String::new(), window, cx);
            id
        });
        self.activate(id, window, cx);
    }

    /// ctrl-g in Claude Code: its prompt, from the file at `path`, in a draft
    /// that takes the place of its tab. `cmd-enter` gives the text back;
    /// closing the draft leaves the prompt as it was.
    pub(super) fn edit_in_draft(
        &mut self,
        session: SessionId,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("ruche: cannot read {path}: {error}");
                self.send(ClientMessage::EditDone { path }, cx);
                return;
            }
        };
        let id = self.next_draft_id();
        self.add_draft(id, text.clone(), window, cx);
        if let Some(draft) = self.drafts.iter_mut().find(|draft| draft.id == id) {
            // Claude still has that text: closing the draft loses nothing.
            draft.saved = Some(text);
            draft.edit = Some(FileEdit::Prompt { session, path });
        }
        self.activate(id, window, cx);
    }

    /// "Open settings.json" in the settings panel: the file in a draft, the
    /// one there is if any. `cmd-enter` writes it back and applies it;
    /// closing the draft leaves the file as it was.
    pub(super) fn edit_settings_in_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.drafts.iter().find_map(|draft| match draft.edit {
            Some(FileEdit::Settings(_)) => Some(draft.id),
            _ => None,
        });
        if let Some(id) = open {
            self.activate(id, window, cx);
            return;
        }
        let path = self.daemon.settings_path.clone();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                drop(window.prompt(
                    PromptLevel::Warning,
                    "Cannot open settings.json",
                    Some(&error.to_string()),
                    &["OK"],
                    cx,
                ));
                return;
            }
        };
        let id = self.next_draft_id();
        self.add_draft(id, text.clone(), window, cx);
        if let Some(draft) = self.drafts.iter_mut().find(|draft| draft.id == id) {
            // The file has that text: closing the draft loses nothing.
            draft.saved = Some(text);
            draft.edit = Some(FileEdit::Settings(path));
            draft
                .editor
                .update(cx, |editor, cx| editor.color_as_jsonc(cx));
        }
        self.activate(id, window, cx);
    }

    /// `cmd-enter` in the draft of the settings: writes them to their file and
    /// applies them, unless they do not read as settings, which would put
    /// every setting back to its default.
    fn save_settings_draft(
        &mut self,
        id: SessionId,
        path: &Path,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let error = match Settings::from_user_json(Some(&text), &home_dir()) {
            (_, Some(error)) => Some(error),
            // In place, as the settings panel writes it: the file may be a
            // link into the user's dotfiles.
            (_, None) => std::fs::write(path, &text)
                .err()
                .map(|error| error.to_string()),
        };
        if let Some(error) = error {
            drop(window.prompt(
                PromptLevel::Warning,
                "Cannot save settings.json",
                Some(&error),
                &["OK"],
                cx,
            ));
            return;
        }
        self.delete_draft(id, window, cx);
        self.reload_settings(window, cx);
    }

    /// Closes a draft, which deletes its text: asks first when there is some
    /// that no file has.
    pub(super) fn close_draft(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.draft(id) else {
            return;
        };
        let text = draft.editor.read(cx).text();
        if text.trim().is_empty() || draft.saved.as_deref() == Some(text) {
            self.delete_draft(id, window, cx);
            return;
        }
        let answer = match draft.edit {
            Some(FileEdit::Settings(_)) => window.prompt(
                PromptLevel::Warning,
                "Discard your changes to settings.json?",
                Some("The file keeps the settings it had. cmd-enter saves them."),
                &["Discard", "Cancel"],
                cx,
            ),
            _ => window.prompt(
                PromptLevel::Warning,
                &format!("Delete “{}”?", title(text)),
                Some("The text of this draft is not kept anywhere else."),
                &["Delete", "Cancel"],
                cx,
            ),
        };
        cx.spawn_in(window, async move |workspace, cx| {
            if answer.await == Ok(0) {
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.delete_draft(id, window, cx);
                });
            }
        })
        .detach();
    }

    fn delete_draft(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.active_index(cx);
        let edit = self.draft(id).and_then(|draft| draft.edit.clone());
        self.drafts.retain(|draft| draft.id != id);
        self.save_drafts(cx);
        self.sync_panes(index, window, cx);
        // Claude Code waits for it: it reads its file again, and its tab
        // comes back.
        if let Some(FileEdit::Prompt { session, path }) = edit {
            self.send(ClientMessage::EditDone { path }, cx);
            if self.sessions.iter().any(|tab| tab.id == session) {
                self.activate(session, window, cx);
            }
        }
        cx.notify();
    }

    /// `cmd-enter`: pastes a draft in the terminal last used, which comes on
    /// screen with the keyboard. Sending it is left to the user. A draft from
    /// ctrl-g gives its text back to Claude Code instead.
    fn send_draft(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(id) else {
            return;
        };
        if let Some(FileEdit::Settings(path)) = &draft.edit {
            let (path, text) = (path.clone(), draft.editor.read(cx).text().to_string());
            self.save_settings_draft(id, &path, text, window, cx);
            return;
        }
        // A prompt of Claude Code goes back through its file.
        if let Some(FileEdit::Prompt { path, .. }) = &draft.edit {
            let text = draft.editor.read(cx).text().to_string();
            if let Err(error) = std::fs::write(path, text) {
                drop(window.prompt(
                    PromptLevel::Warning,
                    "Cannot give the prompt back to Claude",
                    Some(&error.to_string()),
                    &["OK"],
                    cx,
                ));
                return;
            }
            self.delete_draft(id, window, cx);
            return;
        }
        // A line end last would send it, in a program that takes a paste as
        // typed.
        let text = draft.editor.read(cx).text().trim_end().to_string();
        if text.is_empty() {
            return;
        }
        let runs = |id: &SessionId| {
            self.sessions
                .iter()
                .any(|session| session.id == *id && session.exited.is_none())
        };
        let on_screen = || {
            let panes = self.layout.as_ref()?.sessions();
            panes.into_iter().find(runs)
        };
        let Some(target) = self.last_terminal.filter(runs).or_else(on_screen) else {
            // Nothing to choose: the answer does not matter.
            drop(window.prompt(
                PromptLevel::Info,
                "Which terminal is this for?",
                Some("Show its tab once, then come back to the draft."),
                &["OK"],
                cx,
            ));
            return;
        };
        self.activate(target, window, cx);
        if let Some(terminal) = self.focused_terminal().cloned() {
            terminal.update(cx, |terminal, cx| terminal.paste_text(text, cx));
        }
    }

    /// `cmd-shift-s`: writes a copy of a draft where the user says, from the
    /// folder of the terminal last used. The draft is not tied to that file.
    fn save_draft_as(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(id) else {
            return;
        };
        let text = draft.editor.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        let folder = self
            .sessions
            .iter()
            .find(|session| Some(session.id) == self.last_terminal)
            .map_or(&self.settings.new_tab.cwd, |session| &session.cwd);
        let chosen = cx.prompt_for_new_path(Path::new(folder), Some(&file_name(&text)));
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = std::fs::write(&path, &text);
            let _ = workspace.update_in(cx, |workspace, window, cx| match written {
                Ok(()) => {
                    if let Some(draft) = workspace.drafts.iter_mut().find(|draft| draft.id == id) {
                        draft.saved = Some(text);
                    }
                }
                Err(error) => drop(window.prompt(
                    PromptLevel::Warning,
                    &format!("Cannot save “{}”", path.display()),
                    Some(&error.to_string()),
                    &["OK"],
                    cx,
                )),
            });
        })
        .detach();
    }

    fn save_drafts_soon(&mut self, cx: &mut Context<Self>) {
        self.drafts_task = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = workspace.update(cx, |workspace, cx| workspace.save_drafts(cx));
        });
    }

    fn save_drafts(&self, cx: &gpui::App) {
        let drafts: Vec<SavedDraft> = self
            .drafts
            .iter()
            .map(|draft| SavedDraft {
                id: draft.id,
                text: draft.editor.read(cx).text().to_string(),
            })
            .collect();
        let json = serde_json::to_string_pretty(&drafts).expect("plain data serializes") + "\n";
        if let Err(error) = write_atomically(&path(&self.daemon.state_dir), &json) {
            eprintln!("ruche: cannot save the drafts: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::app::workspace::test_support::*;

    fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> SessionId {
        workspace.read_with(cx, |workspace, cx| workspace.active_session(cx).unwrap())
    }

    fn texts(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
        workspace.read_with(cx, |workspace, cx| {
            let editors = workspace.drafts.iter().map(|draft| draft.editor.read(cx));
            editors.map(|editor| editor.text().to_string()).collect()
        })
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear());
    }

    #[test]
    fn a_draft_is_called_after_its_first_words() {
        assert_eq!(
            title("\n   \n  Fix the header \nand more"),
            "Fix the header"
        );
        assert_eq!(title(" \n"), "Draft");
        assert_eq!(title(&"é".repeat(500)).chars().count(), TITLE_LENGTH);
    }

    #[gpui::test]
    fn drafts_are_tabs_that_outlive_the_app(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("drafts");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let terminal = active(&workspace, cx);

        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        let first = active(&workspace, cx);
        assert!(is_draft(first));
        // An empty one is enough.
        cx.simulate_keystrokes("cmd-n");
        assert_eq!(active(&workspace, cx), first);
        cx.simulate_input("one");
        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        let second = active(&workspace, cx);
        assert_ne!(second, first);
        cx.simulate_input("two");
        assert_eq!(texts(&workspace, cx), ["one", "two"]);

        // After the terminals, for the shortcuts too.
        let shown: Vec<SessionId> = ["cmd-1", "cmd-2", "cmd-3"]
            .map(|keys| {
                cx.simulate_keystrokes(keys);
                draw(cx);
                active(&workspace, cx)
            })
            .into();
        assert_eq!(shown, [terminal, first, second]);

        // Written once the typing pauses, and found again with its pane.
        cx.executor().advance_clock(SAVE_DELAY * 2);
        cx.run_until_parked();
        assert_eq!(load(&config.state_dir).len(), 2);
        let (again, cx) = open_workspace(&config, cx);
        wait_until(&again, cx, |workspace, cx| {
            workspace.active_session(cx) == Some(second)
        });
        assert_eq!(texts(&again, cx), ["one", "two"]);
        cx.simulate_input("!");
        assert_eq!(texts(&again, cx), ["one", "two!"]);
        daemon.shutdown();
    }

    #[gpui::test]
    fn closing_a_draft_asks_before_deleting_text(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("draft-close");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let terminal = active(&workspace, cx);

        // Nothing in it, nothing to ask.
        cx.simulate_keystrokes("cmd-n cmd-w");
        draw(cx);
        assert!(!cx.has_pending_prompt());
        assert_eq!(active(&workspace, cx), terminal);

        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        cx.simulate_input("precious");
        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("Cancel");
        draw(cx);
        assert_eq!(texts(&workspace, cx), ["precious"]);
        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("Delete");
        draw(cx);
        assert!(texts(&workspace, cx).is_empty());
        assert_eq!(active(&workspace, cx), terminal);
        assert!(load(&config.state_dir).is_empty());
        daemon.shutdown();
    }

    #[test]
    fn a_file_is_called_after_the_draft() {
        assert_eq!(file_name("# Fix the header\nand more"), "Fix the header.md");
        assert_eq!(file_name("CLAUDE.md first"), "CLAUDE-md first.md");
        assert_eq!(file_name("../a:b"), "a-b.md");
        assert_eq!(file_name("---"), "Draft.md");
        assert!(file_name(&"🐝".repeat(500)).len() <= 255);
    }

    #[gpui::test]
    fn cmd_shift_s_writes_the_draft_to_a_file(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("draft-save");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let file = config.state_dir.join("notes.txt");

        // Only a draft can be saved, and only with something in it.
        cx.simulate_keystrokes("cmd-shift-s");
        assert!(!cx.did_prompt_for_new_path());
        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        cx.simulate_keystrokes("cmd-shift-s");
        assert!(!cx.did_prompt_for_new_path());

        cx.simulate_input("précieux");
        cx.simulate_keystrokes("cmd-shift-s");
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert!(!file.exists());

        // A folder that is not there: told, and still not saved.
        cx.simulate_keystrokes("cmd-shift-s");
        cx.simulate_new_path_selection(|_| Some(config.state_dir.join("nowhere/notes.md")));
        cx.run_until_parked();
        cx.simulate_prompt_answer("Ok");

        cx.simulate_keystrokes("cmd-shift-s");
        cx.simulate_new_path_selection(|_| Some(file.clone()));
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "précieux");
        assert_eq!(texts(&workspace, cx), ["précieux"]);

        // Closing asks only for what the file does not have.
        cx.simulate_input("!");
        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("Cancel");
        draw(cx);
        cx.simulate_keystrokes("backspace cmd-w");
        draw(cx);
        assert!(!cx.has_pending_prompt());
        assert!(texts(&workspace, cx).is_empty());
        daemon.shutdown();
    }

    #[gpui::test]
    fn cmd_enter_puts_the_draft_in_the_last_terminal(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("draft-send");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let shell = active(&workspace, cx);
        let other = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        assert_ne!(shell, other);

        cx.simulate_keystrokes("cmd-n");
        draw(cx);
        // Were it run, the shell would do the sum.
        cx.simulate_input("echo sum-$((20+22))");
        cx.simulate_keystrokes("enter enter cmd-enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("echo sum-$((20+22))")
        });
        assert_eq!(active(&workspace, cx), shell);
        assert!(!workspace.read_with(cx, screen_text).contains("sum-42"));
        // The draft is still there, and the keyboard is in the terminal.
        assert_eq!(texts(&workspace, cx), ["echo sum-$((20+22))\n\n"]);
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("sum-42")
        });

        // Beside the draft, the terminal stays where it is.
        cx.simulate_keystrokes("cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 3);
        let beside = active(&workspace, cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate(shell, window, cx);
            workspace.new_draft(window, cx);
        });
        draw(cx);
        cx.simulate_input("echo again");
        workspace.update(cx, |workspace, _| workspace.last_terminal = Some(beside));
        let draft = active(&workspace, cx);
        cx.simulate_keystrokes("cmd-enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("echo again")
        });
        assert_eq!(active(&workspace, cx), beside);
        assert!(workspace.read_with(cx, |workspace, _| workspace.is_on_screen(draft)));
        daemon.shutdown();
    }

    #[gpui::test]
    fn ctrl_g_in_claude_edits_the_prompt_in_a_draft(cx: &mut TestAppContext) {
        use crate::client::Connection;
        use crate::protocol::ServerMessage;

        let (daemon, config) = start_daemon("draft-edit");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let claude = active(&workspace, cx);
        let file = config.state_dir.join("prompt.md");
        std::fs::write(&file, "fix the bug").unwrap();
        let path = file.display().to_string();
        // What `ruche edit` does on ctrl-g, then waits for.
        let mut editor = Connection::connect(&config.socket_path()).unwrap();
        let timeout = Some(Duration::from_secs(5));
        editor.stream().set_read_timeout(timeout).unwrap();
        let edit = |editor: &mut Connection, cx: &mut VisualTestContext| {
            let wanted = ClientMessage::Edit {
                id: claude,
                path: path.clone(),
            };
            editor.send(&wanted).unwrap();
            wait_until(&workspace, cx, |workspace, _| workspace.drafts.len() == 1);
            draw(cx);
        };
        let wait_for_done = |editor: &mut Connection| loop {
            match editor.recv().unwrap() {
                Some(ServerMessage::EditDone { path: done }) => return done,
                Some(_) => {}
                None => panic!("the daemon hung up"),
            }
        };

        // The draft takes the place of the tab, with the prompt in it.
        edit(&mut editor, cx);
        assert!(is_draft(active(&workspace, cx)));
        assert_eq!(texts(&workspace, cx), ["fix the bug"]);
        // cmd-enter gives it back to Claude, whose tab comes back.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("fix the bug, then test it");
        cx.simulate_keystrokes("cmd-enter");
        draw(cx);
        assert_eq!(wait_for_done(&mut editor), path);
        let given = std::fs::read_to_string(&file).unwrap();
        assert_eq!(given, "fix the bug, then test it");
        assert_eq!(active(&workspace, cx), claude);
        assert!(texts(&workspace, cx).is_empty());

        // Closing it leaves the prompt as it was, without asking.
        edit(&mut editor, cx);
        cx.simulate_keystrokes("cmd-w");
        draw(cx);
        assert!(!cx.has_pending_prompt());
        assert_eq!(wait_for_done(&mut editor), path);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), given);
        assert_eq!(active(&workspace, cx), claude);
        daemon.shutdown();
    }

    #[gpui::test]
    fn the_settings_open_in_a_draft_that_saves_them(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("draft-settings");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let open = |cx: &mut VisualTestContext| {
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.edit_settings_in_draft(window, cx);
            });
            draw(cx);
        };
        let file = || std::fs::read_to_string(&config.settings_path).unwrap();
        let before = file();

        // The file as it is, in a draft named after it, once only.
        open(cx);
        open(cx);
        assert!(is_draft(active(&workspace, cx)));
        assert_eq!(texts(&workspace, cx), [before.as_str()]);
        let title = workspace.read_with(cx, |workspace, cx| workspace.drafts[0].title(cx));
        assert_eq!(title, "settings.json");

        // What does not read as settings stays in the draft.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("{ \"buffer_font_size\": \"big\" }");
        cx.simulate_keystrokes("cmd-enter");
        draw(cx);
        cx.simulate_prompt_answer("Ok");
        assert_eq!(file(), before);
        assert_eq!(texts(&workspace, cx).len(), 1);

        // Closing it asks, and leaves the file as it was.
        cx.simulate_keystrokes("cmd-w");
        draw(cx);
        cx.simulate_prompt_answer("Discard");
        draw(cx);
        assert!(texts(&workspace, cx).is_empty());
        assert_eq!(file(), before);

        // cmd-enter writes them, and they apply at once.
        open(cx);
        let edited = "{ \"buffer_font_size\": 20 }";
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input(edited);
        cx.simulate_keystrokes("cmd-enter");
        draw(cx);
        assert_eq!(file(), edited);
        assert!(texts(&workspace, cx).is_empty());
        let size = workspace.read_with(cx, |workspace, _| workspace.settings.buffer_font_size);
        assert_eq!(size, 20.0);
        daemon.shutdown();
    }

    #[gpui::test]
    fn an_unreadable_file_is_put_aside(_: &mut TestAppContext) {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("drafts-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir), []);
        std::fs::write(path(&dir), "{ nope").unwrap();
        assert_eq!(load(&dir), []);
        let kept = std::fs::read_to_string(dir.join("drafts.json.unreadable"));
        assert_eq!(kept.unwrap(), "{ nope");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
