//! The list of the Claudes that are open, to go to one of them: those at work
//! first, then the ones that ran last.

use gpui::{Context, Window};

use super::picker::{Choice, Item, PickerKind};
use super::sidebar::{display_title, has_claude, short_path};
use super::workspace::Workspace;
use crate::protocol::{ClaudeState, SessionId, SessionInfo};

impl Workspace {
    /// Puts the tabs whose Claude is at work at the front of `recent_runs`,
    /// and forgets the tabs that are gone: once one stops, those still at work
    /// pass it.
    pub(super) fn note_recent_runs(&mut self) {
        let at_work: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|session| self.is_at_work(session))
            .map(|session| session.id)
            .collect();
        let sessions = &self.sessions;
        self.recent_runs
            .retain(|id| !at_work.contains(id) && sessions.iter().any(|session| session.id == *id));
        self.recent_runs.splice(0..0, at_work);
    }

    /// Whether a tab's Claude is in the middle of a run: working, or waiting
    /// for the user.
    fn is_at_work(&self, session: &SessionInfo) -> bool {
        matches!(
            self.tab_claude_state(session),
            Some(ClaudeState::Working | ClaudeState::Waiting)
        )
    }

    /// `cmd-k`: opens the list, or closes it.
    pub(super) fn toggle_claudes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_picker(
            PickerKind::Claudes,
            |workspace, _, _, _| workspace.claudes(),
            window,
            cx,
        );
    }

    /// Those waiting for the user, then those working, then the ones whose
    /// run ended last. The tab where the user is follows the same rule.
    fn claudes(&self) -> Vec<Item> {
        let mut claudes: Vec<&SessionInfo> = self
            .arranged_tabs()
            .into_iter()
            .flat_map(|(_, ids)| ids)
            .filter_map(|id| self.sessions.iter().find(|session| session.id == id))
            .filter(|session| has_claude(session, self.processes.running(session.id)))
            .collect();
        // Stable: those at work, and those not seen at work since the launch,
        // keep the order of the sidebar.
        claudes.sort_by_key(|session| {
            let at_work = self.is_at_work(session);
            let waits = self.tab_claude_state(session) == Some(ClaudeState::Waiting);
            let rank = if at_work {
                0
            } else {
                self.recent_runs
                    .iter()
                    .position(|id| *id == session.id)
                    .unwrap_or(self.recent_runs.len())
            };
            (!at_work, !waits, rank)
        });
        claudes
            .into_iter()
            .map(|session| Item {
                name: display_title(session).to_string(),
                detail: self.whereabouts(session),
                choice: Choice::Claude(session.id),
            })
            .collect()
    }

    /// Where a tab is: its project, or its folder when it is in none, and its
    /// branch.
    fn whereabouts(&self, session: &SessionInfo) -> String {
        let groups = self.groups.as_ref();
        let project = groups.and_then(|groups| groups.project_of(session.id));
        let place = match project {
            Some(project) => project.name().to_string(),
            None => {
                let home = crate::paths::home_dir().display().to_string();
                let path = short_path(&session.cwd, &home);
                path.rsplit('/').next().unwrap_or_default().to_string()
            }
        };
        match self.git.get(&session.id) {
            Some(git) => format!("{place} · {}", git.branch),
            None => place,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::link::LinkEvent;
    use crate::app::tab_git::TabGit;
    use crate::app::workspace::test_support::*;
    use crate::protocol::{ClaudeState, ServerMessage, SessionId, SessionKind};

    #[gpui::test]
    fn cmd_k_goes_to_a_claude_those_at_work_first(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("claudes");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for count in 2..=6 {
            cx.simulate_keystrokes("cmd-t");
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions.len() == count && workspace.pending_creates.is_empty()
            });
        }
        // The names and states Claude would give them, one of them a shell. The
        // daemon is not asked: its own list would come and replace this one.
        let ids: Vec<SessionId> = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        });
        let name = |workspace: &mut Workspace, at: usize, title: &str, state| {
            workspace.sessions[at].title = title.to_string();
            workspace.sessions[at].claude_state = state;
        };
        workspace.update(cx, |workspace, _| {
            // Both at work, then the first one stops, then the other: the
            // latter ran last.
            let working = Some(ClaudeState::Working);
            name(workspace, 0, "◐ Fix the sidebar", working);
            name(workspace, 4, "◐ Read the logs", working);
            workspace.note_recent_runs();
            name(workspace, 0, "✳ Fix the sidebar", Some(ClaudeState::Done));
            workspace.note_recent_runs();
            name(workspace, 4, "✳ Read the logs", Some(ClaudeState::Done));
            workspace.note_recent_runs();

            name(workspace, 1, "◐ Write the docs", working);
            name(
                workspace,
                2,
                "✳ Ship the search",
                Some(ClaudeState::Waiting),
            );
            name(workspace, 3, "zsh", None);
            workspace.sessions[3].kind = SessionKind::Shell;
            // Not seen at work since the launch.
            name(workspace, 5, "✳ Plan the release", Some(ClaudeState::Done));
            workspace.note_recent_runs();
            workspace.sessions[0].cwd = "/x/honey".to_string();
            let git = TabGit {
                branch: "hive".to_string(),
                author: None,
            };
            workspace.git.insert(ids[1], git);
        });
        // Where the user is goes by the same rule.
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate(ids[1], window, cx)
        });

        // Who waits, who works, then the latest runs.
        let order = [
            "Ship the search",
            "Write the docs",
            "Read the logs",
            "Fix the sidebar",
            "Plan the release",
        ];
        cx.simulate_keystrokes("cmd-k");
        assert_eq!(picker_names(&workspace, cx).unwrap(), order);
        // The same keys close it, the palette's change the list.
        cx.simulate_keystrokes("cmd-k");
        assert_eq!(picker_names(&workspace, cx), None);
        cx.simulate_keystrokes("cmd-k cmd-shift-p");
        let commands = picker_names(&workspace, cx).unwrap();
        assert!(commands.contains(&"Clear Terminal".to_string()));
        cx.simulate_keystrokes("cmd-k enter");
        assert_eq!(picker_names(&workspace, cx), None);
        let focused = |workspace: &Workspace, _: &gpui::App| workspace.focused;
        assert_eq!(workspace.read_with(cx, focused), Some(ids[2]));
        // It has the keyboard, the search of the list no longer does.
        workspace.update_in(cx, |workspace, window, cx| {
            let terminal = workspace.focused_terminal().unwrap();
            assert!(gpui::Focusable::focus_handle(terminal.read(cx), cx).is_focused(window));
        });

        // Found by its folder or its branch as well as by its title.
        for (typed, found, id) in [
            ("honey", "Fix the sidebar", ids[0]),
            ("hive", "Write the docs", ids[1]),
            ("logs", "Read the logs", ids[4]),
        ] {
            cx.simulate_keystrokes("cmd-k");
            cx.simulate_input(typed);
            assert_eq!(picker_names(&workspace, cx).unwrap()[0], found);
            cx.simulate_keystrokes("enter");
            assert_eq!(workspace.read_with(cx, focused), Some(id));
        }

        // One closed while the list shows it is nowhere to go.
        cx.simulate_keystrokes("cmd-k");
        cx.simulate_input("ship");
        workspace.update_in(cx, |workspace, window, cx| {
            let mut sessions = workspace.sessions.clone();
            sessions.remove(2);
            let message = ServerMessage::Sessions(sessions);
            workspace.on_link_event(LinkEvent::Message(message), window, cx);
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(picker_names(&workspace, cx), None);
        assert_eq!(workspace.read_with(cx, focused), Some(ids[4]));
        daemon.shutdown();
    }
}
