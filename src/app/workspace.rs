//! The window's root view: sidebar on the left, terminal area on the right.

use futures::StreamExt;
use gpui::{Context, Entity, Focusable, Task, Window, div, prelude::*, px};

use super::link::{self, LinkEvent};
use super::terminal_view::{TerminalEvent, TerminalView};
use crate::client::ConnectionWriter;
use crate::daemon::DaemonConfig;
use crate::protocol::{ClientMessage, ServerMessage, SessionId, SessionInfo, SessionKind};
use crate::settings::Settings;
use crate::theme::Theme;

/// Height of the strip left free at the top of the sidebar for the traffic
/// lights; it also serves as the window's drag handle.
const TITLE_BAR_HEIGHT: f32 = 34.0;

enum Link {
    Connecting,
    Connected(ConnectionWriter),
    /// Why there is no daemon to talk to.
    Failed(String),
}

pub struct Workspace {
    settings: Settings,
    theme: Theme,
    daemon: DaemonConfig,
    link: Link,
    /// Forwards the link's events; dropped (and so cancelled) on reconnect.
    link_task: Task<()>,
    /// The daemon's sessions, in tab order.
    sessions: Vec<SessionInfo>,
    /// The session on screen.
    terminal: Option<Entity<TerminalView>>,
    /// Whether this connection already asked for a first session, so that an
    /// empty daemon gets exactly one.
    asked_for_first_session: bool,
}

impl Workspace {
    pub fn new(
        settings: Settings,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Workspace {
        let mut workspace = Workspace {
            settings,
            theme,
            daemon: DaemonConfig::from_env(),
            link: Link::Connecting,
            link_task: Task::ready(()),
            sessions: Vec::new(),
            terminal: None,
            asked_for_first_session: false,
        };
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
        let active = self
            .terminal
            .as_ref()
            .map(|terminal| terminal.read(cx).session());
        if active.is_some_and(|active| self.sessions.iter().any(|session| session.id == active)) {
            return;
        }
        self.terminal = None;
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

    /// Puts a session on screen and gives it the keyboard.
    fn activate(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.terminal.take() {
            let previous = previous.read(cx).session();
            if previous == id {
                return;
            }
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
        let sidebar = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.settings.sidebar.width))
            .h_full()
            .pt(px(TITLE_BAR_HEIGHT))
            .bg(theme.panel_background)
            .border_r_1()
            .border_color(theme.border);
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
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(self.settings.ui_font_family.clone())
            .text_size(px(self.settings.ui_font_size))
            .child(sidebar)
            .child(main_area)
    }
}
