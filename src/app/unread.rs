//! The tabs whose Claude finished while the user was elsewhere: a dot shows
//! on them until the user comes to the tab.

use crate::protocol::{ClaudeState, SessionId, SessionInfo};

use super::workspace::Workspace;

impl Workspace {
    /// Notes the tabs whose Claude went from work to rest since `before`,
    /// unless the user had the keyboard there, and forgets the tabs that are
    /// gone.
    pub(super) fn note_finished_runs(&mut self, before: &[SessionInfo]) {
        let worked = |id: SessionId| {
            before
                .iter()
                .find(|session| session.id == id)
                .is_some_and(|session| self.tab_claude_state(session) == Some(ClaudeState::Working))
        };
        let finished: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|session| self.tab_claude_state(session) == Some(ClaudeState::Done))
            .map(|session| session.id)
            .filter(|id| worked(*id) && self.focused != Some(*id))
            .collect();
        self.unread.extend(finished);
        let sessions = &self.sessions;
        self.unread
            .retain(|id| sessions.iter().any(|session| session.id == *id));
    }

    /// Whether a tab shows its dot: it has one, and is not hovered, when its
    /// close button takes that place.
    pub(super) fn shows_unread(&self, id: SessionId) -> bool {
        self.unread.contains(&id) && self.hovered_tab != Some(id)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::workspace::test_support::*;

    #[gpui::test]
    fn a_run_that_ends_elsewhere_leaves_a_dot_until_the_tab_is_seen(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("unread");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        let [first, second] = workspace.read_with(cx, |workspace, _| {
            [workspace.sessions[0].id, workspace.sessions[1].id]
        });
        // Both Claudes finish; the user is at the second tab.
        let finish = |workspace: &mut Workspace, index: usize| {
            let mut before = workspace.sessions.clone();
            before[index].claude_state = Some(ClaudeState::Working);
            workspace.sessions[index].claude_state = Some(ClaudeState::Done);
            workspace.note_finished_runs(&before);
        };
        workspace.update(cx, |workspace, _| {
            assert_eq!(workspace.focused, Some(second));
            finish(workspace, 0);
            finish(workspace, 1);
            assert!(workspace.unread.contains(&first));
            assert!(!workspace.unread.contains(&second));
            // Still at rest: nothing new.
            let before = workspace.sessions.clone();
            workspace.unread.clear();
            workspace.note_finished_runs(&before);
            assert!(workspace.unread.is_empty());
            finish(workspace, 0);
        });
        // The dot is drawn on the tab.
        cx.update(|window, cx| window.draw(cx).clear());

        // Coming to the tab takes the dot away.
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate(first, window, cx);
        });
        assert!(!workspace.read_with(cx, |workspace, _| workspace.unread.contains(&first)));
        daemon.shutdown();
    }
}
