//! The window's root view: sidebar on the left, terminal area on the right.

use futures::StreamExt;
use gpui::{Context, Entity, FocusHandle, Focusable, Task, Window, actions, div, prelude::*, px};

use super::link::{self, LinkEvent};
use super::terminal_view::{TerminalEvent, TerminalView};
use crate::client::ConnectionWriter;
use crate::daemon::DaemonConfig;
use crate::protocol::{ClientMessage, ServerMessage, SessionId, SessionInfo, SessionKind};
use crate::settings::Settings;
use crate::theme::Theme;

actions!(workspace, [NewClaudeTab, NewShellTab]);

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
                self.sessions = sessions;
                self.sync_terminal(window, cx);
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
            ServerMessage::Exited { .. } => {}
            ServerMessage::Error { message } => eprintln!("ruche: daemon: {message}"),
        }
    }

    /// Keeps the terminal on screen consistent with the session list: shows
    /// the first session when the active one is gone, and asks an empty
    /// daemon for a first session.
    fn sync_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_session(cx);
        if active.is_some_and(|active| self.sessions.iter().any(|session| session.id == active)) {
            return;
        }
        self.terminal = None;
        window.focus(&self.focus_handle);
        if let Some(first) = self.sessions.first() {
            self.activate(first.id, window, cx);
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
    fn send(&mut self, message: ClientMessage, cx: &mut Context<Self>) {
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
            Link::Connected(_) => None,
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
        let theme = &self.theme;
        let sidebar = self.render_sidebar(cx);
        let main_area = div()
            .id("main-area")
            .flex_1()
            .h_full()
            .bg(theme.terminal.background)
            .children(link_status)
            .children(self.terminal.clone());

        div()
            .flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|workspace, _: &NewClaudeTab, _, cx| {
                workspace.new_session(SessionKind::Claude, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewShellTab, _, cx| {
                workspace.new_session(SessionKind::Shell, cx);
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
            "new_tab": { "cwd": dir, "command": "echo fake claude" },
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
}
