//! The window's root view: sidebar on the left, terminal area on the right.

use futures::StreamExt;
use gpui::{
    Context, Entity, FocusHandle, Focusable, PromptLevel, Task, Window, actions, div, prelude::*,
    px,
};

use super::link::{self, LinkEvent};
use super::name_editor::{NameEditor, NameEditorEvent};
use super::notifications::{self, Notification};
use super::terminal_view::{TerminalEvent, TerminalView};
use crate::client::ConnectionWriter;
use crate::daemon::DaemonConfig;
use crate::protocol::{
    ClaudeState, ClientMessage, ServerMessage, SessionId, SessionInfo, SessionKind,
};
use crate::settings::Settings;
use crate::theme::Theme;

actions!(
    workspace,
    [
        QuitAndStopAll,
        NewClaudeTab,
        NewShellTab,
        CloseTab,
        PreviousTab,
        NextTab,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
    ]
);

enum Link {
    Connecting,
    Connected(ConnectionWriter),
    /// Why there is no daemon to talk to.
    Failed(String),
}

pub struct Workspace {
    pub(super) settings: Settings,
    pub(super) theme: Theme,
    daemon: DaemonConfig,
    link: Link,
    /// Forwards the link's events; dropped (and so cancelled) on reconnect.
    link_task: Task<()>,
    /// The daemon's sessions, in tab order.
    pub(super) sessions: Vec<SessionInfo>,
    /// The session on screen.
    terminal: Option<Entity<TerminalView>>,
    /// The tab being renamed and its editor.
    pub(super) renaming: Option<(SessionId, Entity<NameEditor>)>,
    /// Posts a notification; replaced in tests, which must stay silent.
    pub(super) notifier: Box<dyn Fn(Notification)>,
    /// Holds the keyboard when no terminal does, so that shortcuts still
    /// reach the workspace.
    focus_handle: FocusHandle,
    /// Whether this connection already asked for a first session, so that an
    /// empty daemon gets exactly one.
    asked_for_first_session: bool,
}

impl Workspace {
    pub fn new(
        settings: Settings,
        theme: Theme,
        daemon: DaemonConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Workspace {
        let mut workspace = Workspace {
            settings,
            theme,
            daemon,
            link: Link::Connecting,
            link_task: Task::ready(()),
            sessions: Vec::new(),
            terminal: None,
            renaming: None,
            notifier: if cfg!(test) {
                Box::new(|_| {})
            } else {
                Box::new(notifications::post)
            },
            focus_handle: cx.focus_handle(),
            asked_for_first_session: false,
        };
        window.focus(&workspace.focus_handle);
        workspace.connect(window, cx);
        workspace
    }

    /// (Re)connects to the daemon, starting it when it is not running.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        self.sessions.clear();
        self.terminal = None;
        self.asked_for_first_session = false;
        let mut events = link::start(self.daemon.clone());
        self.link_task = cx.spawn_in(window, async move |workspace, cx| {
            while let Some(event) = events.next().await {
                let updated = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.on_link_event(event, window, cx)
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        cx.notify();
    }

    fn on_link_event(&mut self, event: LinkEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            LinkEvent::Connected(writer) => {
                self.link = Link::Connected(writer);
                self.send(ClientMessage::List, cx);
            }
            LinkEvent::Message(message) => self.on_message(message, window, cx),
            LinkEvent::Lost(reason) => {
                self.link = Link::Failed(reason);
                self.terminal = None;
                window.focus(&self.focus_handle);
            }
        }
        cx.notify();
    }

    fn on_message(&mut self, message: ServerMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Sessions(sessions) => {
                let active = self.active_session(cx);
                let active_index = self
                    .sessions
                    .iter()
                    .position(|session| Some(session.id) == active);
                self.sessions = sessions;
                self.sync_terminal(active_index, window, cx);
            }
            ServerMessage::Created { id } => self.activate(id, window, cx),
            ServerMessage::Snapshot { id, frame } | ServerMessage::Update { id, frame } => {
                if let Some(terminal) = self
                    .terminal
                    .as_ref()
                    .filter(|terminal| terminal.read(cx).session() == id)
                {
                    terminal.update(cx, |terminal, cx| terminal.apply(frame, cx));
                }
            }
            ServerMessage::Busy { id, process } => self.confirm_close(id, &process, window, cx),
            ServerMessage::Status {
                id,
                state: Some(ClaudeState::Waiting),
                message,
            } => {
                self.notify_waiting(id, message, window, cx);
            }
            ServerMessage::Exited { .. } | ServerMessage::Status { .. } => {}
            ServerMessage::Error { message } => eprintln!("ruche: daemon: {message}"),
        }
    }

    /// Keeps the terminal on screen consistent with the session list. When
    /// the active session is gone, its neighbor takes over: the tab now at
    /// `previous_index` (where the active one was), else the last one. An
    /// empty daemon is asked for a first session, once.
    fn sync_terminal(
        &mut self,
        previous_index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_session(cx);
        if active.is_some_and(|active| self.sessions.iter().any(|session| session.id == active)) {
            return;
        }
        self.terminal = None;
        window.focus(&self.focus_handle);
        let neighbor = self
            .sessions
            .get(previous_index.unwrap_or(0))
            .or(self.sessions.last())
            .map(|session| session.id);
        if let Some(neighbor) = neighbor {
            self.activate(neighbor, window, cx);
        } else if !self.asked_for_first_session {
            self.asked_for_first_session = true;
            self.send(
                ClientMessage::Create {
                    kind: SessionKind::Shell,
                    cwd: None,
                    cols: 80,
                    rows: 24,
                },
                cx,
            );
        }
    }

    /// `cmd-w`: asks the daemon to close the tab on screen. The daemon
    /// answers `Busy` instead when something still runs in it.
    fn close_active(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active_session(cx) {
            self.send(ClientMessage::Close { id, force: false }, cx);
        }
    }

    /// Asks before closing a tab that still runs `process`.
    fn confirm_close(
        &mut self,
        id: SessionId,
        process: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.title.clone())
            .unwrap_or_default();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Close “{title}”?"),
            Some(&format!(
                "{process} is still running in this tab and will be stopped."
            )),
            &["Close", "Cancel"],
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            if answer.await == Ok(0) {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.send(ClientMessage::Close { id, force: true }, cx);
                });
            }
        })
        .detach();
    }

    /// Double click on a tab: its title becomes an editor holding the
    /// current title.
    pub(super) fn start_rename(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        let (title, text_color, selection_color) = (
            session.title.clone(),
            self.theme.text,
            self.theme.terminal.selection,
        );
        let editor = cx.new(|cx| NameEditor::new(title, text_color, selection_color, cx));
        cx.subscribe_in(&editor, window, move |workspace, _, event, window, cx| {
            let name = match event {
                NameEditorEvent::Commit(name) => Some(name.clone()),
                NameEditorEvent::Cancel => None,
            };
            workspace.finish_rename(id, name, window, cx);
        })
        .detach();
        // Clicking elsewhere keeps what was typed.
        cx.on_blur(
            &editor.focus_handle(cx),
            window,
            move |workspace, window, cx| {
                let Some((renamed, editor)) = &workspace.renaming else {
                    return;
                };
                if *renamed == id {
                    let name = editor.read(cx).text().to_string();
                    workspace.finish_rename(id, Some(name), window, cx);
                }
            },
        )
        .detach();
        window.focus(&editor.focus_handle(cx));
        self.renaming = Some((id, editor));
        cx.notify();
    }

    /// Ends the rename; `name` is sent to the daemon unless the edit was
    /// cancelled. A blank name brings the automatic title back.
    fn finish_rename(
        &mut self,
        id: SessionId,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming.take().is_none() {
            return;
        }
        if let Some(name) = name {
            let name = Some(name.trim().to_string()).filter(|name| !name.is_empty());
            self.send(ClientMessage::Rename { id, name }, cx);
        }
        match &self.terminal {
            Some(terminal) => window.focus(&terminal.focus_handle(cx)),
            None => window.focus(&self.focus_handle),
        }
        cx.notify();
    }

    /// Moves a tab to `target` (an index in the current order) and asks the
    /// daemon to keep the new order.
    pub(super) fn move_tab(&mut self, id: SessionId, target: usize, cx: &mut Context<Self>) {
        let mut ids: Vec<SessionId> = self.sessions.iter().map(|session| session.id).collect();
        let Some(from) = ids.iter().position(|other| *other == id) else {
            return;
        };
        let target = target.min(ids.len() - 1);
        if from == target {
            return;
        }
        ids.remove(from);
        ids.insert(target, id);
        self.send(ClientMessage::Reorder { ids }, cx);
    }

    /// Claude started waiting in a tab: tells the user, unless they are
    /// looking at that tab.
    fn notify_waiting(
        &mut self,
        id: SessionId,
        message: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self.active_session(cx) == Some(id);
        if !notifications::should_notify(on_screen, window.is_window_active()) {
            return;
        }
        let subtitle = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.title.clone())
            .unwrap_or_default();
        let body = message.unwrap_or_else(|| "Claude is waiting for you".to_string());
        (self.notifier)(Notification { subtitle, body });
    }

    /// Asks the daemon to stop every session and itself. The tabs stay on
    /// file and come back, with new processes, at the next launch.
    fn stop_all(&mut self, cx: &mut Context<Self>) {
        self.send(ClientMessage::Shutdown, cx);
    }

    /// Runs an exited session's command again in the same tab.
    fn restart(&mut self, id: SessionId, cx: &mut Context<Self>) {
        self.send(ClientMessage::Restart { id }, cx);
        // The restarted session is a new one on the daemon's side: ask for
        // its screen again.
        if self.active_session(cx) == Some(id) {
            self.send(ClientMessage::Attach { id }, cx);
        }
    }

    /// The bar shown under a terminal whose process is gone: what happened,
    /// and the two ways out.
    fn render_exited_bar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let active = self.active_session(cx)?;
        let session = self.sessions.iter().find(|session| session.id == active)?;
        let status = session.exited?;
        let theme = &self.theme;
        let message = match status {
            Some(code) => format!("Process exited with code {code}"),
            None => "Process ended by a signal".to_string(),
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .text_color(theme.text)
                .hover(|style| style.bg(theme.element_hover))
                .active(|style| style.bg(theme.element_active))
                .cursor_pointer()
                .child(label)
        };
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme.panel_background)
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(self.settings.ui_font_size * 0.875))
                .text_color(theme.text_muted)
                .child(div().flex_1().child(message))
                .child(button("restart-session", "Restart").on_click(
                    cx.listener(move |workspace, _, _, cx| workspace.restart(active, cx)),
                ))
                .child(button("close-session", "Close").on_click(cx.listener(
                    move |workspace, _, _, cx| {
                        workspace.send(
                            ClientMessage::Close {
                                id: active,
                                force: false,
                            },
                            cx,
                        );
                    },
                ))),
        )
    }

    /// Shows the tab at `index` (0-based), if there is one.
    fn activate_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.sessions.get(index).map(|session| session.id) {
            self.activate(id, window, cx);
        }
    }

    /// Shows the next (`step` 1) or previous (`step` -1) tab, wrapping around.
    fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_session(cx);
        let Some(index) = self
            .sessions
            .iter()
            .position(|session| Some(session.id) == active)
        else {
            return;
        };
        let count = self.sessions.len() as isize;
        self.activate_index(
            (index as isize + step).rem_euclid(count) as usize,
            window,
            cx,
        );
    }

    /// The session on screen, if any.
    pub(super) fn active_session(&self, cx: &gpui::App) -> Option<SessionId> {
        self.terminal
            .as_ref()
            .map(|terminal| terminal.read(cx).session())
    }

    /// Asks the daemon for a new session, at the size of the one on screen.
    /// It is shown once the daemon confirms it.
    pub(super) fn new_session(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        let (cols, rows) = self
            .terminal
            .as_ref()
            .and_then(|terminal| terminal.read(cx).grid_size())
            .unwrap_or((80, 24));
        self.send(
            ClientMessage::Create {
                kind,
                cwd: None,
                cols,
                rows,
            },
            cx,
        );
    }

    /// Puts a session on screen and gives it the keyboard.
    pub(super) fn activate(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.active_session(cx);
        if previous == Some(id) {
            return;
        }
        if let Some(previous) = previous {
            self.send(ClientMessage::Detach { id: previous }, cx);
        }
        let terminal = cx.new(|cx| TerminalView::new(id, &self.settings, &self.theme, cx));
        cx.subscribe(&terminal, |workspace, _, event, cx| match event {
            TerminalEvent::Request(message) => workspace.send(message.clone(), cx),
        })
        .detach();
        window.focus(&terminal.focus_handle(cx));
        self.terminal = Some(terminal);
        self.send(ClientMessage::Attach { id }, cx);
        cx.notify();
    }

    /// Sends a request; a failed write means the daemon is gone.
    pub(super) fn send(&mut self, message: ClientMessage, cx: &mut Context<Self>) {
        let Link::Connected(writer) = &mut self.link else {
            return;
        };
        if let Err(error) = writer.send(&message) {
            self.link = Link::Failed(format!("connection lost: {error}"));
            cx.notify();
        }
    }

    /// What the main area shows while there is no daemon.
    fn render_link_status(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let theme = &self.theme;
        let status = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted);
        match &self.link {
            Link::Connected(_) if self.terminal.is_some() => None,
            Link::Connected(_) => Some(
                status
                    .child("No open tab")
                    .child("cmd-t opens Claude, cmd-shift-t a shell"),
            ),
            Link::Connecting => Some(status.child("Connecting to the daemon…")),
            Link::Failed(reason) => {
                Some(
                    status
                        .child(
                            div()
                                .text_color(theme.error)
                                .child(format!("No daemon: {reason}")),
                        )
                        .child(format!("See {}", self.daemon.log_path().display()))
                        .child(
                            div()
                                .id("retry")
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.border)
                                .text_color(theme.text)
                                .hover(|style| style.bg(theme.element_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(|workspace, _, window, cx| {
                                    workspace.connect(window, cx)
                                }))
                                .child("Retry"),
                        ),
                )
            }
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link_status = self.render_link_status(cx);
        let exited_bar = self.render_exited_bar(cx);
        let theme = &self.theme;
        let sidebar = self.render_sidebar(cx);
        let main_area = div()
            .id("main-area")
            .flex_1()
            .h_full()
            .relative()
            .bg(theme.terminal.background)
            .children(link_status)
            .children(self.terminal.clone())
            .children(exited_bar);

        div()
            .flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|workspace, _: &QuitAndStopAll, _, cx| {
                workspace.stop_all(cx);
                cx.quit();
            }))
            .on_action(cx.listener(|workspace, _: &NewClaudeTab, _, cx| {
                workspace.new_session(SessionKind::Claude, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewShellTab, _, cx| {
                workspace.new_session(SessionKind::Shell, cx);
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, _, cx| workspace.close_active(cx)))
            .on_action(cx.listener(|workspace, _: &PreviousTab, window, cx| {
                workspace.step_tab(-1, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NextTab, window, cx| {
                workspace.step_tab(1, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab1, window, cx| {
                workspace.activate_index(0, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab2, window, cx| {
                workspace.activate_index(1, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab3, window, cx| {
                workspace.activate_index(2, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab4, window, cx| {
                workspace.activate_index(3, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab5, window, cx| {
                workspace.activate_index(4, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab6, window, cx| {
                workspace.activate_index(5, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab7, window, cx| {
                workspace.activate_index(6, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab8, window, cx| {
                workspace.activate_index(7, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ActivateTab9, window, cx| {
                workspace.activate_index(8, window, cx);
            }))
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(self.settings.ui_font_family.clone())
            .text_size(px(self.settings.ui_font_size))
            .child(sidebar)
            .child(main_area)
    }
}

/// What the workspace tests share: a daemon on a scratch directory and a
/// workspace window connected to it.
#[cfg(test)]
pub(super) mod test_support {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::Workspace;
    use crate::daemon::{Daemon, DaemonConfig};
    use crate::settings::Settings;
    use crate::theme::Theme;

    /// A daemon on a fresh directory under `target/tmp`, whose sessions run
    /// `/bin/sh` and whose Claude tabs run `echo fake claude`; never the real
    /// `claude`.
    pub fn start_daemon(name: &str) -> (Daemon, DaemonConfig) {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("w-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings = serde_json::json!({
            "terminal": { "shell": { "program": "/bin/sh" } },
            "new_tab": { "cwd": dir, "command": "echo fake claude", "status_hooks": false },
        });
        let config = DaemonConfig {
            settings_path: dir.join("settings.json"),
            state_dir: dir,
        };
        std::fs::write(&config.settings_path, settings.to_string()).unwrap();
        (Daemon::start(config.clone()).unwrap(), config)
    }

    pub fn open_workspace<'a>(
        config: &DaemonConfig,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Workspace>, &'a mut VisualTestContext) {
        // The link thread wakes the app from outside the test scheduler.
        cx.executor().allow_parking();
        let settings = Settings::load_from(&config.settings_path);
        let theme = Theme::builtin(Theme::DEFAULT).unwrap();
        let config = config.clone();
        cx.update(crate::app::bind_keys);
        cx.add_window_view(|window, cx| Workspace::new(settings, theme, config, window, cx))
    }

    /// Redraws and lets the app run until `done` holds.
    pub fn wait_until(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
        done: impl Fn(&Workspace, &gpui::App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.update(|window, cx| window.draw(cx).clear());
            cx.run_until_parked();
            if workspace.read_with(cx, |workspace, cx| done(workspace, cx)) {
                return;
            }
            assert!(Instant::now() < deadline, "the workspace never got there");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits for the first session to be on screen and sized.
    pub fn wait_for_first_session(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        wait_until(workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 1
                && workspace
                    .terminal
                    .as_ref()
                    .is_some_and(|terminal| terminal.read(cx).screen().rows > 0)
        });
    }

    /// The text on screen in the active terminal.
    pub fn screen_text(workspace: &Workspace, cx: &gpui::App) -> String {
        workspace
            .terminal
            .as_ref()
            .map(|terminal| terminal.read(cx).screen().text())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::test_support::*;
    use super::*;

    #[gpui::test]
    fn an_empty_daemon_gets_one_shell_shown_at_the_view_size(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("first");
        let (workspace, cx) = open_workspace(&config, cx);
        // The session is created, shown, and resized from 80x24 to what fits.
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.terminal.as_ref().is_some_and(|terminal| {
                let screen = terminal.read(cx).screen();
                screen.rows > 0 && (screen.cols, screen.rows) != (80, 24)
            })
        });
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.sessions.len(), 1);
            assert_eq!(workspace.sessions[0].kind, SessionKind::Shell);
            assert!(matches!(workspace.link, Link::Connected(_)));
        });
        daemon.shutdown();
        // Losing the daemon shows the error state.
        wait_until(&workspace, cx, |workspace, _| {
            matches!(workspace.link, Link::Failed(_)) && workspace.terminal.is_none()
        });
    }

    #[gpui::test]
    fn cmd_t_opens_a_claude_tab_and_cmd_shift_t_a_shell(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("new-tabs");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);

        // The fake command runs, then the shell stays in the same tab.
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2 && screen_text(workspace, cx).contains("fake claude")
        });
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.sessions[1].kind, SessionKind::Claude);
            assert_eq!(workspace.active_session(cx), Some(workspace.sessions[1].id));
        });
        cx.simulate_input("echo stay-$((40+2))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("stay-42")
        });

        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 3
                && workspace.active_session(cx) == Some(workspace.sessions[2].id)
        });
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.sessions[2].kind, SessionKind::Shell);
            assert!(!screen_text(workspace, cx).contains("fake claude"));
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn tab_shortcuts_switch_tabs(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("switch");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 3
                && workspace.active_session(cx) == Some(workspace.sessions[2].id)
        });
        let active_index = |workspace: &Entity<Workspace>, cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                let active = workspace.active_session(cx);
                workspace
                    .sessions
                    .iter()
                    .position(|session| Some(session.id) == active)
            })
        };

        cx.simulate_keystrokes("cmd-1");
        assert_eq!(active_index(&workspace, cx), Some(0));
        cx.simulate_keystrokes("cmd-3");
        assert_eq!(active_index(&workspace, cx), Some(2));
        // No ninth tab: nothing happens.
        cx.simulate_keystrokes("cmd-9");
        assert_eq!(active_index(&workspace, cx), Some(2));
        // Next and previous wrap around.
        cx.simulate_keystrokes("cmd-}");
        assert_eq!(active_index(&workspace, cx), Some(0));
        cx.simulate_keystrokes("cmd-{");
        assert_eq!(active_index(&workspace, cx), Some(2));
        cx.simulate_keystrokes("cmd-{");
        assert_eq!(active_index(&workspace, cx), Some(1));
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(active_index(&workspace, cx), Some(2));
        daemon.shutdown();
    }

    /// Lets the app run until a confirmation dialog is up.
    fn wait_for_prompt(cx: &mut gpui::VisualTestContext) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !cx.has_pending_prompt() {
            assert!(
                std::time::Instant::now() < deadline,
                "no confirmation was asked"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn cmd_w_closes_idle_tabs_and_asks_for_busy_ones(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("close-tab");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2
                && workspace.active_session(cx) == Some(workspace.sessions[1].id)
        });
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);

        // Keys typed before a shell has set up its terminal can be lost, as
        // in any terminal: wait for the prompt.
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains('$')
        });
        // Something runs in the second tab: cat, proven by its echo. The
        // marker says the shell has handed the terminal over; keys typed
        // while it is still switching modes may not reach cat as a line.
        cx.simulate_input("echo handed-$((1+1)); cat");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("handed-2")
        });
        cx.simulate_input("ping");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).matches("ping").count() == 2
        });
        cx.simulate_keystrokes("cmd-w");
        wait_for_prompt(cx);
        let (message, detail) = cx.pending_prompt().unwrap();
        assert!(message.starts_with("Close"), "{message}");
        assert!(detail.contains("cat is still running"), "{detail}");

        // Cancel keeps the tab.
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.sessions.len()),
            2
        );

        // Confirming closes it; the neighbor takes the screen.
        cx.simulate_keystrokes("cmd-w");
        wait_for_prompt(cx);
        cx.simulate_prompt_answer("Close");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 1 && workspace.active_session(cx) == Some(first)
        });

        // An idle shell closes without a question; no tab is left.
        cx.simulate_keystrokes("cmd-w");
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions.is_empty() && workspace.terminal.is_none()
        });
        assert!(!cx.has_pending_prompt());
        // Shortcuts still work with nothing on screen.
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions.len() == 1 && workspace.terminal.is_some()
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn an_exited_tab_can_be_restarted_or_closed(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton, point};
        let (daemon, config) = start_daemon("exited");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2 && screen_text(workspace, cx).contains("fake claude")
        });
        let exited = |workspace: &Workspace| workspace.sessions[1].exited;

        // The shell left behind by the fake command exits too: the tab stays.
        cx.simulate_input("exit 4");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| {
            exited(workspace) == Some(Some(4))
        });
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.sessions.len()),
            2
        );

        // The bar's buttons sit at the bottom right of the window; the
        // window is wide, so clicking by position needs their real place:
        // Restart is the one before last. Clicking it runs the command again.
        let size = cx.update(|window, _| window.viewport_size());
        let click = |x_from_right: f32, cx: &mut gpui::VisualTestContext| {
            let position = point(size.width - px(x_from_right), size.height - px(14.0));
            cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
        };
        cx.update(|window, cx| window.draw(cx).clear());
        click(90.0, cx);
        wait_until(&workspace, cx, |workspace, cx| {
            exited(workspace).is_none() && screen_text(workspace, cx).contains("fake claude")
        });

        // Exit again, then Close: the tab goes away without a question.
        cx.simulate_input("exit");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| {
            exited(workspace) == Some(Some(0))
        });
        cx.update(|window, cx| window.draw(cx).clear());
        click(30.0, cx);
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 1);
        assert!(!cx.has_pending_prompt());
        daemon.shutdown();
    }

    #[gpui::test]
    fn relaunching_the_app_finds_the_same_tabs(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("relaunch");
        // First run of the app: three tabs, the last one renamed and moved
        // first, something on its screen.
        let (titles, screen) = {
            let (workspace, cx) = open_workspace(&config, cx);
            wait_for_first_session(&workspace, cx);
            cx.simulate_keystrokes("cmd-t");
            wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
            cx.simulate_keystrokes("cmd-t");
            wait_until(&workspace, cx, |workspace, cx| {
                workspace.sessions.len() == 3 && screen_text(workspace, cx).contains("fake claude")
            });
            cx.simulate_input("echo kept-$((20+3))");
            cx.simulate_keystrokes("enter");
            wait_until(&workspace, cx, |workspace, cx| {
                screen_text(workspace, cx).contains("kept-23")
            });
            workspace.update(cx, |workspace, cx| {
                let id = workspace.sessions[2].id;
                workspace.send(
                    ClientMessage::Rename {
                        id,
                        name: Some("mine".to_string()),
                    },
                    cx,
                );
                workspace.move_tab(id, 0, cx);
            });
            wait_until(&workspace, cx, |workspace, _| {
                workspace.sessions[0].title == "mine"
            });
            let state = workspace.read_with(cx, |workspace, cx| {
                let titles: Vec<String> = workspace
                    .sessions
                    .iter()
                    .map(|session| session.title.clone())
                    .collect();
                (titles, screen_text(workspace, cx))
            });
            // Quit: the window and its workspace go away.
            cx.update(|window, _| window.remove_window());
            state
        };
        cx.run_until_parked();

        // Second run: the daemon still has everything.
        let (workspace, cx) = open_workspace(&config, cx);
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 3 && screen_text(workspace, cx) == screen
        });
        workspace.read_with(cx, |workspace, cx| {
            let found: Vec<String> = workspace
                .sessions
                .iter()
                .map(|session| session.title.clone())
                .collect();
            assert_eq!(found, titles);
            // The first tab is the one shown.
            assert_eq!(workspace.active_session(cx), Some(workspace.sessions[0].id));
            assert!(
                workspace
                    .sessions
                    .iter()
                    .all(|session| session.exited.is_none())
            );
        });
        // And the shell in it still answers.
        cx.simulate_input("echo alive-$((30+4))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("alive-34")
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn stopping_everything_ends_the_daemon_and_keeps_the_tabs_on_file(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("stop-all");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        workspace.update(cx, |workspace, cx| workspace.stop_all(cx));
        // The daemon stops by itself; the app notices it lost it.
        daemon.wait();
        wait_until(&workspace, cx, |workspace, _| {
            matches!(workspace.link, Link::Failed(_))
        });
        assert!(!config.socket_path().exists());
        let saved = std::fs::read_to_string(config.sessions_path()).unwrap();
        assert!(saved.contains("\"kind\": \"Shell\""), "{saved}");
    }

    #[gpui::test]
    fn a_waiting_tab_notifies_unless_it_is_being_looked_at(cx: &mut TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        use crate::protocol::HookEvent;
        let (daemon, config) = start_daemon("notify");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-shift-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 2
                && workspace.active_session(cx) == Some(workspace.sessions[1].id)
        });
        let posted: Rc<RefCell<Vec<Notification>>> = Rc::default();
        let sink = posted.clone();
        let (hidden, shown) = workspace.update(cx, |workspace, _| {
            workspace.notifier = Box::new(move |notification| sink.borrow_mut().push(notification));
            (workspace.sessions[0].id, workspace.sessions[1].id)
        });
        // Claude asks something in tab `id`, then the user answers.
        let ask = |id: SessionId, message: Option<&str>, cx: &mut gpui::VisualTestContext| {
            let message = message.map(str::to_string);
            workspace.update(cx, |workspace, cx| {
                let notification = ClientMessage::Hook {
                    id,
                    event: HookEvent::Notification,
                    claude_session_id: None,
                    message,
                };
                workspace.send(notification, cx);
            });
            let index = if id == hidden { 0 } else { 1 };
            wait_until(&workspace, cx, move |workspace, _| {
                workspace.sessions[index].claude_state == Some(ClaudeState::Waiting)
            });
            workspace.update(cx, |workspace, cx| {
                let prompt = ClientMessage::Hook {
                    id,
                    event: HookEvent::UserPromptSubmit,
                    claude_session_id: None,
                    message: None,
                };
                workspace.send(prompt, cx);
            });
            wait_until(&workspace, cx, move |workspace, _| {
                workspace.sessions[index].claude_state == Some(ClaudeState::Working)
            });
        };

        // The tab on screen, in the active window: the user sees it.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.is_window_active()));
        ask(shown, Some("look at me"), cx);
        assert!(posted.borrow().is_empty());

        // A tab that is not on screen.
        ask(hidden, Some("Claude needs your permission to use Bash"), cx);
        let title = workspace.read_with(cx, |workspace, _| workspace.sessions[0].title.clone());
        assert_eq!(
            posted.take(),
            [Notification {
                subtitle: title,
                body: "Claude needs your permission to use Bash".to_string(),
            }]
        );

        // The tab on screen, but the window is in the background.
        cx.deactivate_window();
        ask(shown, None, cx);
        assert_eq!(posted.take()[0].body, "Claude is waiting for you");
        daemon.shutdown();
    }
}
