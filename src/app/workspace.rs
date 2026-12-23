//! The window's root view: sidebar on the left, terminal area on the right.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::rc::Rc;

use futures::StreamExt;
use gpui::{
    AnyElement, AnyView, Bounds, Context, Entity, FocusHandle, Focusable, ModifiersChangedEvent,
    MouseButton, MouseMoveEvent, PathPromptOptions, Pixels, PromptLevel, StyleRefinement, Task,
    Window, actions, canvas, div, prelude::*, px, relative,
};

use super::drafts::{Draft, is_draft};
use super::drag::Drag;
use super::image_tags::ImageTags;
use super::link::{self, LinkEvent, PromptScroll};
use super::name_editor::{NameEditor, NameEditorEvent};
use super::notifications::{self, Notification};
use super::picker::Picker;
use super::processes::Processes;
use super::project_icons::ProjectIcon;
use super::prompt_history::Told;
use super::runs::Run;
use super::settings_panel::SettingsPanel;
use super::sidebar::{DropLine, MenuTarget, RowKey, display_title, turned_alike};
use super::sidebar_views::{SidebarBlock, SidebarRow};
use super::tab_card::TabCards;
use super::tab_git::TabGit;
use super::terminal_view::{TerminalEvent, TerminalView};
use super::waiting::DockBadge;
use super::window_state::SavedWindow;
use crate::client::ConnectionWriter;
use crate::daemon::DaemonConfig;
use crate::groups::{Groups, Section};
use crate::layout::{Axis, Direction, Layout, Rect, SavedLayout};
use crate::protocol::{
    ACCOUNTS_VERSION, ACTIVITY_VERSION, Activity, ClaudeState, ClientMessage, PROCESSES_VERSION,
    ServerMessage, SessionId, SessionInfo, SessionKind,
};
use crate::settings::Settings;
use crate::surfaces::opaque_panel;
use crate::theme::Theme;

actions!(
    workspace,
    [
        QuitAndStopAll,
        ToggleSettings,
        GoToClaude,
        TogglePalette,
        ToggleSidebar,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        NewClaudeTab,
        NewAccountTab,
        NewShellTab,
        NewDraft,
        CloseTab,
        SplitRight,
        SplitDown,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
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

/// How often the settings file is looked at.
const SETTINGS_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// How far the zoom goes, in points around the settings' font sizes.
const MIN_ZOOM: f32 = -6.0;
const MAX_ZOOM: f32 = 24.0;

/// The settings with the zoom applied to both font sizes.
fn zoomed(mut settings: Settings, zoom: f32) -> Settings {
    settings.buffer_font_size = (settings.buffer_font_size + zoom).max(6.0);
    settings.ui_font_size = (settings.ui_font_size + zoom).max(8.0);
    settings
}

/// Whether a message from the daemon changes what the workspace draws
/// itself, `sessions` being the tabs before it. A terminal's frame only
/// changes its view, which redraws itself; Claude's title turning while it
/// works (`◐`, `◑`) changes nothing the sidebar shows.
fn shows_in_workspace(sessions: &[SessionInfo], message: &ServerMessage) -> bool {
    match message {
        ServerMessage::Snapshot { .. } | ServerMessage::Update { .. } => false,
        ServerMessage::Sessions(after) => {
            sessions.len() != after.len()
                || !sessions
                    .iter()
                    .zip(after)
                    .all(|(before, after)| turned_alike(before, after))
        }
        _ => true,
    }
}

enum Link {
    Connecting,
    Connected(ConnectionWriter),
    /// Why there is no daemon to talk to.
    Failed(String),
}

pub struct Workspace {
    pub(super) settings: Settings,
    pub(super) theme: Theme,
    pub(super) daemon: DaemonConfig,
    link: Link,
    /// Forwards the link's events; dropped (and so cancelled) on reconnect.
    link_task: Task<()>,
    /// Points added to both font sizes by `cmd-+` / `cmd--`. Lasts until
    /// the app quits; the settings file is not touched.
    zoom: f32,
    /// Watches the settings file.
    settings_task: Task<()>,
    /// Where the window is, when the file does not say so yet, and what will
    /// write it.
    pub(super) unsaved_window: Option<SavedWindow>,
    pub(super) window_task: Task<()>,
    /// Shows the tab of a notification the user clicked.
    notification_task: Task<()>,
    /// The daemon's sessions, in tab order.
    pub(super) sessions: Vec<SessionInfo>,
    /// How the terminal area is divided between the tabs on screen.
    pub(super) layout: Option<Layout>,
    /// One view per session on screen.
    panes: HashMap<SessionId, Entity<TerminalView>>,
    /// The drafts, in tab order: after every session.
    pub(super) drafts: Vec<Draft>,
    /// Saves them in a moment.
    pub(super) drafts_task: Task<()>,
    /// The pane that holds the keyboard, or held it last.
    pub(super) focused: Option<SessionId>,
    /// The terminal that held it last: where a draft goes.
    pub(super) last_terminal: Option<SessionId>,
    /// What the Dock's badge shows.
    pub(super) dock_badge: DockBadge,
    /// Whether the dots of the Claudes at work sparkle in the Dock now.
    pub(super) dock_sparkles: bool,
    /// Whether the window is drawn anew a few times a second, for what moves
    /// in the sidebar.
    pub(super) animating: bool,
    /// What the shells of the tabs run, when the daemon tells.
    pub(super) processes: Processes,
    /// What Claude does in each tab, as the daemon last told.
    pub(super) activities: HashMap<SessionId, Activity>,
    /// The checklists Claude works through, by tab.
    pub(super) runs: HashMap<SessionId, Run>,
    /// The tabs whose Claude finished while the user was elsewhere.
    pub(super) unread: HashSet<SessionId>,
    /// Sessions asked for and not yet confirmed by the daemon. Between the
    /// daemon's new list and its confirmation, the new tab is listed but not
    /// on screen yet. Each with the project it goes in, if any.
    pub(super) pending_creates: VecDeque<Option<String>>,
    /// A split asked for and not yet confirmed by the daemon: the pane to
    /// cut and the axis. The next session created fills the new half.
    pending_split: Option<(SessionId, Axis)>,
    /// The divider being dragged, as its split's path in the layout.
    dragged_divider: Option<Vec<bool>>,
    /// Where the terminal area was last painted.
    main_bounds: Option<Bounds<Pixels>>,
    /// Whether the daemon has told which layout it kept from the last run.
    /// Until then nothing is put on screen.
    layout_received: bool,
    /// The layout the daemon holds, to tell it only about changes.
    sent_layout: Option<SavedLayout>,
    /// The tab being renamed and its editor.
    pub(super) renaming: Option<(SessionId, Entity<NameEditor>)>,
    /// How the sidebar arranges the tabs. `None` until the daemon tells, and
    /// for good with one too old to keep groups: there are none then.
    pub(super) groups: Option<Groups>,
    /// The icon of each project, by path. `None` while it is looked for, and
    /// for good when the folder has none.
    pub(super) project_icons: HashMap<String, Option<ProjectIcon>>,
    /// What the open context menu is about, and where it was right-clicked.
    pub(super) menu: Option<(MenuTarget, gpui::Point<Pixels>)>,
    /// The settings panel, while it is open.
    pub(super) settings_panel: Option<SettingsPanel>,
    /// The command palette, or the list of the Claudes, while it is open.
    pub(super) picker: Option<Picker>,
    /// The names of the commands run from the palette, the latest first.
    pub(super) recent_commands: Vec<String>,
    /// The tabs whose Claude ran, the latest first: those at work in the last
    /// session list lead. Not saved: a relaunch starts it over.
    pub(super) recent_runs: Vec<SessionId>,
    /// Whether `cmd-s` (or a drag of its edge) put the sidebar away. Not
    /// saved: a relaunch shows it.
    pub(super) sidebar_hidden: bool,
    /// What the window itself is dragging.
    pub(super) drag: Option<Drag>,
    /// The tab under the pointer: its text makes room for the close button.
    pub(super) hovered_tab: Option<SessionId>,
    /// The project under the pointer, by its path: its row makes room for
    /// its plus button.
    pub(super) hovered_project: Option<String>,
    /// Where the tab or project dragged in the sidebar would land, while it
    /// is over another one.
    pub(super) drop_line: Option<DropLine>,
    /// The card that shows beside it.
    pub(super) tab_cards: TabCards,
    /// The views of the sidebar's list: a block per section, and in them a
    /// row per tab, draft and project.
    pub(super) sidebar_blocks: HashMap<Section, Entity<SidebarBlock>>,
    pub(super) sidebar_rows: HashMap<RowKey, Entity<SidebarRow>>,
    /// What git says of each tab's folder, and what keeps reading it.
    pub(super) git: HashMap<SessionId, TabGit>,
    pub(super) git_task: Task<()>,
    /// Whether macOS is kept from sleeping, and the change being made to that
    /// while the user is asked for a password.
    pub(super) sleep_disabled: bool,
    pub(super) sleep_change: Option<Task<()>>,
    /// Whether alt was held at the last render: a plus button under the
    /// pointer then shows that it opens a shell.
    pub(super) alt_held: bool,
    /// Whether the pointer is on the plus of the bottom bar.
    pub(super) new_tab_hovered: bool,
    /// Per session, which picture each `[Image #N]` stands for; here rather
    /// than in the view, which goes away with its pane.
    image_tags: HashMap<SessionId, Rc<RefCell<ImageTags>>>,
    /// Posts a notification; replaced in tests, which must stay silent.
    pub(super) notifier: Box<dyn Fn(Notification)>,
    /// Holds the keyboard when no terminal does, so that shortcuts still
    /// reach the workspace.
    pub(super) focus_handle: FocusHandle,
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
            zoom: 0.0,
            settings_task: Task::ready(()),
            unsaved_window: None,
            window_task: Task::ready(()),
            notification_task: Task::ready(()),
            sessions: Vec::new(),
            layout: None,
            panes: HashMap::new(),
            drafts: Vec::new(),
            drafts_task: Task::ready(()),
            focused: None,
            last_terminal: None,
            dock_badge: DockBadge::default(),
            dock_sparkles: false,
            animating: false,
            processes: Processes::default(),
            activities: HashMap::new(),
            runs: HashMap::new(),
            unread: HashSet::new(),
            pending_creates: VecDeque::new(),
            pending_split: None,
            dragged_divider: None,
            main_bounds: None,
            layout_received: false,
            sent_layout: None,
            renaming: None,
            groups: None,
            project_icons: HashMap::new(),
            menu: None,
            settings_panel: None,
            picker: None,
            recent_commands: Vec::new(),
            recent_runs: Vec::new(),
            sidebar_hidden: false,
            drag: None,
            hovered_tab: None,
            hovered_project: None,
            drop_line: None,
            alt_held: false,
            new_tab_hovered: false,
            tab_cards: TabCards::default(),
            sidebar_blocks: HashMap::new(),
            sidebar_rows: HashMap::new(),
            git: HashMap::new(),
            git_task: Task::ready(()),
            sleep_disabled: false,
            sleep_change: None,
            image_tags: HashMap::new(),
            notifier: if cfg!(test) {
                Box::new(|_| {})
            } else {
                Box::new(notifications::post)
            },
            focus_handle: cx.focus_handle(),
            asked_for_first_session: false,
        };
        window.focus(&workspace.focus_handle);
        // The sidebar's views are drawn again only when notified.
        cx.observe(&cx.entity(), |workspace, _, cx| {
            workspace.notify_sidebar(cx)
        })
        .detach();
        workspace.watch_settings(window, cx);
        workspace.watch_window(window, cx);
        workspace.restore_drafts(window, cx);
        workspace.watch_notification_clicks(window, cx);
        if !cfg!(test) {
            workspace.watch_git(cx);
            workspace.watch_sleep(cx);
        }
        workspace.connect(window, cx);
        workspace
    }

    /// Looks at the settings file and the themes directory twice a second
    /// and applies what changed.
    /// Polling one small file costs nothing and needs no file-event
    /// machinery.
    fn watch_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.daemon.settings_path.clone();
        // The settings by content; the theme files by name, size and date.
        let fingerprint = move || {
            let mut themes: Vec<_> = std::fs::read_dir(super::themes_dir(&path))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let metadata = entry.metadata().ok()?;
                    Some((entry.file_name(), metadata.len(), metadata.modified().ok()))
                })
                .collect();
            themes.sort();
            (std::fs::read_to_string(&path).ok(), themes)
        };
        // macOS switching between light and dark matters to "system".
        cx.observe_window_appearance(window, |workspace, window, cx| {
            workspace.reload_settings(window, cx);
        })
        .detach();
        self.settings_task = cx.spawn_in(window, async move |workspace, cx| {
            let mut seen = fingerprint();
            loop {
                cx.background_executor().timer(SETTINGS_POLL_INTERVAL).await;
                let current = fingerprint();
                if current == seen {
                    continue;
                }
                seen = current;
                let reloaded = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.reload_settings(window, cx)
                });
                if reloaded.is_err() {
                    break;
                }
            }
        });
    }

    /// From the app bundle, a click on a notification brings the app to the
    /// front with that notification's tab.
    fn watch_notification_clicks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(test) || !super::bundle_notifications::available() {
            return;
        }
        let mut clicks = super::bundle_notifications::clicks();
        self.notification_task = cx.spawn_in(window, async move |workspace, cx| {
            while let Some(session) = clicks.next().await {
                let shown = workspace.update_in(cx, |workspace, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                    if workspace.sessions.iter().any(|known| known.id == session) {
                        workspace.activate(session, window, cx);
                    }
                });
                if shown.is_err() {
                    break;
                }
            }
        });
    }

    /// `cmd-+` / `cmd--` / `cmd-0`: makes the text of the terminal and of the
    /// sidebar bigger or smaller, or puts it back to the settings' sizes.
    fn set_zoom(&mut self, zoom: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.reload_settings(window, cx);
    }

    /// Reads the settings again and applies them to everything on screen.
    pub(super) fn reload_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = zoomed(Settings::load_from(&self.daemon.settings_path), self.zoom);
        let theme = Theme::resolve(
            &settings,
            super::system_appearance(window.appearance()),
            &super::themes_dir(&self.daemon.settings_path),
        );
        if settings == self.settings && theme == self.theme {
            return;
        }
        self.settings = settings;
        self.theme = theme;
        self.apply_window_background(window);
        for terminal in self.panes.values() {
            terminal.update(cx, |terminal, cx| {
                terminal.apply_settings(&self.settings, &self.theme, cx);
            });
        }
        for draft in &self.drafts {
            draft.editor.update(cx, |editor, cx| {
                editor.apply_settings(&self.settings, &self.theme, cx);
            });
        }
        cx.notify();
    }

    /// (Re)connects to the daemon, starting it when it is not running.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        self.sessions.clear();
        self.clear_panes();
        self.layout_received = false;
        self.groups = None;
        self.processes.clear();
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

    pub(super) fn on_link_event(
        &mut self,
        event: LinkEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LinkEvent::Connected(writer) => {
                self.link = Link::Connected(writer);
                self.send(ClientMessage::List, cx);
                self.send(ClientMessage::GetLayout, cx);
                self.watch_processes(window, cx);
            }
            LinkEvent::Message(message) => {
                let shows = shows_in_workspace(&self.sessions, &message);
                self.on_message(message, window, cx);
                if !shows {
                    return;
                }
            }
            LinkEvent::Lost(reason) => {
                self.link = Link::Failed(reason);
                self.clear_panes();
                window.focus(&self.focus_handle);
            }
        }
        cx.notify();
    }

    /// Asks the daemon to tell what the shells run, and what Claude does, if
    /// it knows how: an older one would hang up at the request, and the icons
    /// and the runs then simply show nothing.
    fn watch_processes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.daemon.clone();
        let version = cx
            .background_executor()
            .spawn(async move { link::version(&config) });
        cx.spawn_in(window, async move |workspace, cx| {
            let version = version.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if version >= PROCESSES_VERSION {
                    workspace.send(ClientMessage::WatchProcesses, cx);
                }
                if version >= ACTIVITY_VERSION {
                    workspace.send(ClientMessage::WatchActivity, cx);
                }
            });
        })
        .detach();
    }

    fn on_message(&mut self, message: ServerMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Sessions(sessions) => {
                let active_index = self.active_index(cx);
                let before = std::mem::replace(&mut self.sessions, sessions);
                let sessions = &self.sessions;
                self.image_tags
                    .retain(|id, _| sessions.iter().any(|session| session.id == *id));
                self.tab_cards.retain(&self.sessions);
                self.processes
                    .retain(|id| sessions.iter().any(|session| session.id == id));
                self.retain_activities();
                self.fetch_details_at_work(&before, cx);
                self.note_finished_runs(&before);
                self.note_recent_runs();
                self.bring_up_started_runs(&before, cx);
                // The saved layout decides what goes on screen first.
                if self.layout_received {
                    self.sync_panes(active_index, window, cx);
                }
            }
            ServerMessage::Groups(groups) => {
                self.groups = Some(groups);
                self.load_project_icons(cx);
            }
            ServerMessage::Layout(saved) => self.on_saved_layout(saved, window, cx),
            ServerMessage::Created { id } => self.on_created(id, window, cx),
            ServerMessage::Snapshot { id, frame } | ServerMessage::Update { id, frame } => {
                if let Some(terminal) = self.panes.get(&id) {
                    terminal.update(cx, |terminal, cx| terminal.apply(frame, cx));
                }
            }
            ServerMessage::Busy { id, process } => self.confirm_close(id, &process, window, cx),
            ServerMessage::Status {
                id,
                state: Some(state),
                message,
            } => {
                self.notify_claude(id, state, message, window);
            }
            ServerMessage::Exited { .. } | ServerMessage::Status { .. } => {}
            // Asked for on connections of their own (see `link`).
            ServerMessage::PromptHistory { .. }
            | ServerMessage::Version(_)
            | ServerMessage::ScrolledToPrompt { .. }
            | ServerMessage::Matches { .. } => {}
            ServerMessage::EditWanted { id, path } => self.edit_in_draft(id, path, window, cx),
            // For `ruche edit`.
            ServerMessage::EditDone { .. } => {}
            ServerMessage::Error { message } => eprintln!("ruche: daemon: {message}"),
            ServerMessage::Processes(running) => self.processes.update(running, self.focused),
            ServerMessage::Activities(activities) => {
                self.on_activities(activities);
                cx.notify();
            }
        }
    }

    /// Forgets everything on screen (the daemon is gone or about to be asked
    /// again).
    fn clear_panes(&mut self) {
        self.layout = None;
        self.panes.clear();
        self.focused = None;
        self.pending_creates.clear();
        self.pending_split = None;
        self.dragged_divider = None;
    }

    /// The daemon's answer at connection: the layout of the last run. What
    /// is left of it (sessions may be gone) goes on screen.
    fn on_saved_layout(
        &mut self,
        saved: Option<SavedLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.layout_received, true) {
            return;
        }
        self.sent_layout = saved.clone();
        let exists = |id: SessionId| self.has_tab(id);
        if let Some(saved) = saved.and_then(|saved| saved.retain(&exists)) {
            for id in saved.root.sessions() {
                self.show(id, window, cx);
            }
            self.layout = Some(saved.root);
            self.focus_pane(saved.focused, window, cx);
        }
        self.sync_panes(None, window, cx);
    }

    /// Tells the daemon how the window is divided, when that changed.
    fn save_layout(&mut self, cx: &mut Context<Self>) {
        if !self.layout_received {
            return;
        }
        let current = self
            .layout
            .clone()
            .zip(self.focused)
            .map(|(root, focused)| SavedLayout { root, focused });
        if current != self.sent_layout {
            self.sent_layout = current.clone();
            self.send(ClientMessage::SetLayout { layout: current }, cx);
        }
    }

    /// Keeps the panes consistent with the session list. Panes whose session
    /// is gone close and their neighbors take the room. When nothing is left
    /// on screen, the tab now at `previous_index` (where the focused one
    /// was) is shown, else the last one. An empty daemon is asked for a
    /// first Claude tab, once.
    pub(super) fn sync_panes(
        &mut self,
        previous_index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut panes, layout) = (std::mem::take(&mut self.panes), self.layout.take());
        panes.retain(|id, _| self.has_tab(*id));
        self.panes = panes;
        self.layout = layout.and_then(|layout| layout.retain(&|id| self.has_tab(id)));
        if self
            .pending_split
            .is_some_and(|(target, _)| !self.has_tab(target))
        {
            self.pending_split = None;
        }

        if let Some(layout) = &self.layout {
            // The focused pane closed: the first pane left takes over.
            if !self.focused.is_some_and(|focused| layout.contains(focused)) {
                let first = layout.sessions()[0];
                self.focus_pane(first, window, cx);
            }
            self.save_layout(cx);
            return;
        }
        self.focused = None;
        self.save_layout(cx);
        window.focus(&self.focus_handle);
        let tabs = self.visible_tabs();
        let neighbor = tabs
            .get(previous_index.unwrap_or(0))
            .or(tabs.last())
            .copied()
            // All that is left is in collapsed projects.
            .or(self.sessions.last().map(|session| session.id));
        if let Some(neighbor) = neighbor {
            self.activate(neighbor, window, cx);
        } else if !self.asked_for_first_session {
            self.asked_for_first_session = true;
            self.create(SessionKind::Claude, None, None, (80, 24), cx);
        }
    }

    /// The daemon confirmed a session this app asked for: it fills the half
    /// of a pending split, or takes the focused pane.
    fn on_created(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_creates.pop_front().flatten() {
            self.edit_groups(|groups| groups.place(id, &Section::Project(path)), cx);
        }
        let split = self.pending_split.take().and_then(|(target, axis)| {
            let layout = self.layout.as_mut()?;
            layout.split(target, axis, id).then_some(())
        });
        if split.is_some() {
            self.show(id, window, cx);
            self.focus_pane(id, window, cx);
        } else {
            self.activate(id, window, cx);
        }
    }

    /// `cmd-d` / `cmd-shift-d`: cuts the focused pane in two; a new shell
    /// takes the new half once the daemon has started it.
    fn split(&mut self, axis: Axis, cx: &mut Context<Self>) {
        let Some(target) = self.focused else {
            return;
        };
        self.pending_split = Some((target, axis));
        self.new_session(SessionKind::Shell, cx);
    }

    /// Moves the keyboard to the pane next to the focused one.
    fn focus_direction(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let neighbor = self
            .layout
            .as_ref()
            .zip(self.focused)
            .and_then(|(layout, focused)| layout.neighbor(focused, direction));
        if let Some(neighbor) = neighbor {
            self.focus_pane(neighbor, window, cx);
        }
    }

    /// Gives the keyboard to a pane.
    fn focus_pane(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_focused(id);
        if let Some(handle) = self.pane_focus(id, cx) {
            window.focus(&handle);
        }
        self.save_layout(cx);
        cx.notify();
    }

    fn set_focused(&mut self, id: SessionId) {
        self.focused = Some(id);
        self.processes.seen(id);
        self.unread.remove(&id);
        if !is_draft(id) {
            self.last_terminal = Some(id);
        }
    }

    /// What takes the keyboard in a pane.
    fn pane_focus(&self, id: SessionId, cx: &gpui::App) -> Option<FocusHandle> {
        let terminal = self.panes.get(&id).map(|view| view.focus_handle(cx));
        terminal.or_else(|| Some(self.draft(id)?.editor.focus_handle(cx)))
    }

    /// Creates the view of a session that just got a pane, and attaches to
    /// it. A draft has its view already.
    fn show(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if is_draft(id) {
            return;
        }
        let claude = self
            .sessions
            .iter()
            .any(|session| session.id == id && session.kind == SessionKind::Claude);
        let image_tags = self.image_tags.entry(id).or_default().clone();
        let terminal = cx.new(|cx| {
            let mut terminal = TerminalView::new(id, &self.settings, &self.theme, cx);
            terminal.set_runs_claude(claude);
            terminal.hold_resize(self.edge_drag().is_some(), cx);
            terminal.set_image_tags(image_tags);
            terminal
        });
        cx.subscribe(
            &terminal,
            move |workspace, terminal, event, cx| match event {
                TerminalEvent::Request(message) => workspace.send(message.clone(), cx),
                TerminalEvent::PromptHistoryWanted => workspace.fetch_prompts(id, &terminal, cx),
                TerminalEvent::PromptWanted {
                    index,
                    prompt,
                    later,
                } => {
                    workspace.scroll_to_prompt(id, &terminal, *index, prompt.clone(), *later, cx);
                }
                TerminalEvent::SearchWanted(query) => {
                    workspace.search(id, &terminal, query.clone(), cx);
                }
                TerminalEvent::SearchFocused => workspace.focus_followed(id, cx),
            },
        )
        .detach();
        self.follow_focus(id, &terminal.focus_handle(cx), window, cx);
        self.panes.insert(id, terminal);
        self.send(ClientMessage::Attach { id }, cx);
    }

    /// Clicking in a pane focuses its view; the workspace follows.
    pub(super) fn follow_focus(
        &self,
        id: SessionId,
        handle: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_focus_in(handle, window, move |workspace, _, cx| {
            workspace.focus_followed(id, cx);
        })
        .detach();
    }

    /// Something in a pane took the keyboard.
    fn focus_followed(&mut self, id: SessionId, cx: &mut Context<Self>) {
        if self.focused != Some(id) && self.is_on_screen(id) {
            self.set_focused(id);
            self.save_layout(cx);
            cx.notify();
        }
    }

    /// Gives a view the last prompts of its Claude conversation, once the
    /// daemon has read them.
    fn fetch_prompts(
        &self,
        id: SessionId,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        let config = self.daemon.clone();
        let terminal = terminal.downgrade();
        let prompts = cx
            .background_executor()
            .spawn(async move { link::prompt_history(&config, id) });
        cx.spawn(async move |_, cx| {
            let prompts = prompts.await;
            let _ = terminal.update(cx, |terminal, cx| {
                terminal.prompt_popup.set_prompts(prompts, cx);
            });
        })
        .detach();
    }

    /// Has the daemon scroll to a prompt of the popup, which closes once it
    /// did. A daemon that cannot leaves it to be copied.
    fn scroll_to_prompt(
        &self,
        id: SessionId,
        terminal: &Entity<TerminalView>,
        index: usize,
        prompt: String,
        later: usize,
        cx: &mut Context<Self>,
    ) {
        let config = self.daemon.clone();
        let terminal = terminal.downgrade();
        let scroll = cx
            .background_executor()
            .spawn(async move { link::scroll_to_prompt(&config, id, prompt, later) });
        cx.spawn(async move |_, cx| {
            let scroll = scroll.await;
            let _ = terminal.update(cx, |terminal, cx| match scroll {
                PromptScroll::Done => terminal.prompt_popup.close(cx),
                PromptScroll::NotFound => terminal.prompt_popup.tell(index, Told::NotFound, cx),
                PromptScroll::OldDaemon => terminal.prompt_popup.copy(index, cx),
            });
        })
        .detach();
    }

    /// Has the daemon look for a text in a tab, for its search bar.
    fn search(
        &self,
        id: SessionId,
        terminal: &Entity<TerminalView>,
        query: String,
        cx: &mut Context<Self>,
    ) {
        let config = self.daemon.clone();
        let terminal = terminal.downgrade();
        let matches = cx.background_executor().spawn({
            let query = query.clone();
            async move { link::search(&config, id, query) }
        });
        cx.spawn(async move |_, cx| {
            let matches = matches.await;
            let _ = terminal.update(cx, |terminal, cx| {
                terminal.set_matches(query, matches, cx);
            });
        })
        .detach();
    }

    /// While the sidebar's edge is dragged, the sessions keep their size: the
    /// programs in them would redraw at every step.
    pub(super) fn hold_resizes(&self, held: bool, cx: &mut Context<Self>) {
        for terminal in self.panes.values() {
            terminal.update(cx, |terminal, cx| terminal.hold_resize(held, cx));
        }
    }

    /// Drops the view of a session that lost its pane.
    fn hide(&mut self, id: SessionId, cx: &mut Context<Self>) {
        if self.panes.remove(&id).is_some() {
            self.send(ClientMessage::Detach { id }, cx);
        }
    }

    /// A divider is being dragged: its split follows the pointer.
    fn drag_divider(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(path), Some(bounds), Some(layout)) =
            (&self.dragged_divider, self.main_bounds, &mut self.layout)
        else {
            return;
        };
        let area = Rect {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        };
        let Some(divider) = layout
            .dividers(area)
            .into_iter()
            .find(|divider| &divider.path == path)
        else {
            return;
        };
        let share = match divider.axis {
            Axis::Horizontal => (f32::from(position.x) - divider.area.x) / divider.area.width,
            Axis::Vertical => (f32::from(position.y) - divider.area.y) / divider.area.height,
        };
        layout.set_ratio(path, (share.clamp(0.0, 1.0) * 1000.0).round() as u16);
        cx.notify();
    }

    /// `cmd-w`: closes the tab with the keyboard.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_session(cx) {
            self.close(id, window, cx);
        }
    }

    /// Asks the daemon to close a tab. The daemon answers `Busy` instead
    /// when something still runs in it, and the user is asked.
    pub(super) fn close(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if is_draft(id) {
            self.close_draft(id, window, cx);
        } else {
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
            .map(|session| display_title(session).to_string())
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
            display_title(session).to_string(),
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
                if matches!(&workspace.renaming, Some((renamed, _)) if *renamed == id) {
                    workspace.commit_rename(window, cx);
                }
            },
        )
        .detach();
        window.focus(&editor.focus_handle(cx));
        self.renaming = Some((id, editor));
        cx.notify();
    }

    /// Ends the rename under way, if any, with what was typed.
    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, editor)) = &self.renaming {
            let (id, name) = (*id, editor.read(cx).text().to_string());
            self.finish_rename(id, Some(name), window, cx);
        }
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
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// Gives the keyboard back to the focused pane.
    pub(super) fn focus_terminal(&self, window: &mut Window, cx: &gpui::App) {
        let handle = self.focused.and_then(|id| self.pane_focus(id, cx));
        window.focus(handle.as_ref().unwrap_or(&self.focus_handle));
    }

    /// Asks for a folder, then has Claude Code in the tab add it to its
    /// working directories. The tab comes on screen, since Claude asks there
    /// for a confirmation.
    pub(super) fn add_folder(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.activate(id, window, cx);
                let path = path.display().to_string();
                workspace.send(ClientMessage::AddDir { id, path }, cx);
            });
        })
        .detach();
    }

    /// The tabs as the sidebar shows them, by section.
    pub(super) fn arranged_tabs(&self) -> Vec<(Section, Vec<SessionId>)> {
        let order: Vec<SessionId> = self.sessions.iter().map(|session| session.id).collect();
        let mut sections = match &self.groups {
            Some(groups) => groups.arrange(&order),
            None => vec![(Section::Loose, order)],
        };
        // The drafts come last, after the loose tabs.
        if let Some((_, loose)) = sections.last_mut() {
            loose.extend(self.drafts.iter().map(|draft| draft.id));
        }
        sections
    }

    /// The tabs one can see in the sidebar, from top to bottom: those of
    /// collapsed projects are left out.
    fn visible_tabs(&self) -> Vec<SessionId> {
        self.arranged_tabs()
            .into_iter()
            .filter(|(section, _)| {
                !self
                    .groups
                    .as_ref()
                    .is_some_and(|groups| groups.is_collapsed(section))
            })
            .flat_map(|(_, tabs)| tabs)
            .collect()
    }

    /// Changes how the sidebar arranges the tabs, and has the daemon keep it.
    pub(super) fn edit_groups(&mut self, edit: impl FnOnce(&mut Groups), cx: &mut Context<Self>) {
        let Some(groups) = &mut self.groups else {
            return;
        };
        let before = groups.clone();
        edit(groups);
        if *groups != before {
            let groups = groups.clone();
            self.send(ClientMessage::SetGroups { groups }, cx);
            self.load_project_icons(cx);
            cx.notify();
        }
    }

    /// Moves a tab where the tab at `target` is (an index in the sidebar,
    /// collapsed projects included), in the same section. Past the last one,
    /// it goes to the end, out of any project.
    pub(super) fn move_tab(&mut self, id: SessionId, target: usize, cx: &mut Context<Self>) {
        let mut ids: Vec<SessionId> = self
            .arranged_tabs()
            .into_iter()
            .flat_map(|(_, tabs)| tabs)
            .collect();
        let Some(from) = ids.iter().position(|other| *other == id) else {
            return;
        };
        if from == target {
            return;
        }
        let section = match (ids.get(target), &self.groups) {
            (Some(other), Some(groups)) => groups.section(*other),
            _ => Section::Loose,
        };
        ids.remove(from);
        ids.insert(target.min(ids.len()), id);
        self.reorder(ids, cx);
        self.edit_groups(|groups| groups.place(id, &section), cx);
    }

    /// Moves the tabs whose Claude started working since `before` to the
    /// top of their project, or of the tabs in none, where they stay once
    /// Claude is done: the latest runs gather there, and no tab goes back and
    /// forth. Pinned tabs keep the order given by hand. The first list of a
    /// connection starts nothing.
    pub(super) fn bring_up_started_runs(&mut self, before: &[SessionInfo], cx: &mut Context<Self>) {
        let Some(groups) = self.groups.clone() else {
            return;
        };
        if before.is_empty() {
            return;
        }
        let working =
            |session: &SessionInfo| self.tab_claude_state(session) == Some(ClaudeState::Working);
        let started: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|session| working(session))
            .filter(|session| {
                !before
                    .iter()
                    .any(|old| old.id == session.id && working(old))
            })
            .map(|session| session.id)
            .filter(|id| groups.section(*id) != Section::Pinned)
            .collect();
        if started.is_empty() {
            return;
        }
        let mut order: Vec<SessionId> = self
            .arranged_tabs()
            .into_iter()
            .flat_map(|(_, tabs)| tabs)
            .collect();
        for id in started {
            let section = groups.section(id);
            let first = order
                .iter()
                .position(|other| groups.section(*other) == section);
            let from = order.iter().position(|other| *other == id);
            if let (Some(first), Some(from)) = (first, from) {
                let id = order.remove(from);
                order.insert(first, id);
            }
        }
        self.reorder(order, cx);
    }

    /// Moves a tab to the end of a section.
    pub(super) fn move_to_section(
        &mut self,
        id: SessionId,
        section: &Section,
        cx: &mut Context<Self>,
    ) {
        let mut ids: Vec<SessionId> = self.sessions.iter().map(|session| session.id).collect();
        ids.retain(|other| *other != id);
        ids.push(id);
        self.reorder(ids, cx);
        self.edit_groups(|groups| groups.place(id, section), cx);
    }

    /// Asks the daemon to keep a new tab order.
    fn reorder(&mut self, mut ids: Vec<SessionId>, cx: &mut Context<Self>) {
        ids.retain(|id| !is_draft(*id));
        if !ids
            .iter()
            .eq(self.sessions.iter().map(|session| &session.id))
        {
            self.send(ClientMessage::Reorder { ids }, cx);
        }
    }

    /// Asks for a folder and adds it to the sidebar as a project.
    pub(super) fn choose_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add Project".into()),
        });
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = workspace.update(cx, |workspace, cx| {
                let path = path.display().to_string();
                workspace.edit_groups(|groups| groups.add_project(path), cx);
            });
        })
        .detach();
    }

    /// Claude's state changed in a tab: tells the user when it is their turn,
    /// unless they are looking at that tab.
    fn notify_claude(
        &mut self,
        id: SessionId,
        state: ClaudeState,
        message: Option<String>,
        window: &mut Window,
    ) {
        let on_screen = self.panes.contains_key(&id);
        if !notifications::should_notify(on_screen, window.is_window_active()) {
            return;
        }
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        let Some(body) = notifications::body(state, message) else {
            return;
        };
        let folder = Path::new(&session.cwd).file_name().unwrap_or_default();
        (self.notifier)(Notification {
            session: id,
            title: display_title(session).to_string(),
            subtitle: folder.to_string_lossy().into_owned(),
            body,
        });
    }

    /// Asks the daemon to stop every session and itself. The tabs stay on
    /// file and come back, with new processes, at the next launch.
    fn stop_all(&mut self, cx: &mut Context<Self>) {
        self.send(ClientMessage::Shutdown, cx);
    }

    /// "Quit and Stop All Sessions", once the user says so: it ends whatever
    /// runs in every tab, which a slip toward the plain quit must not cost.
    fn confirm_stop_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            "Quit and stop all sessions?",
            Some(
                "Everything running in the tabs stops, Claude included. The tabs come back at \
                 the next launch: Claude resumes its conversations, shells start afresh.",
            ),
            &["Quit and Stop All", "Cancel"],
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            if answer.await == Ok(0) {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.stop_all(cx);
                    cx.quit();
                });
            }
        })
        .detach();
    }

    /// Runs an exited session's command again in the same tab.
    fn restart(&mut self, id: SessionId, cx: &mut Context<Self>) {
        self.send(ClientMessage::Restart { id }, cx);
        // The restarted session is a new one on the daemon's side: ask for
        // its screen again.
        if self.panes.contains_key(&id) {
            self.send(ClientMessage::Attach { id }, cx);
        }
    }

    /// The bar shown under a terminal whose process is gone: what happened,
    /// and the two ways out.
    fn render_exited_bar(&self, active: SessionId, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let session = self.sessions.iter().find(|session| session.id == active)?;
        let status = session.exited?;
        let theme = &self.theme;
        let message = match status {
            Some(code) => format!("Process exited with code {code}"),
            None => "Process ended by a signal".to_string(),
        };
        let button = |name: &'static str, label: &'static str| {
            div()
                .id((name, active as usize))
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
                .bg(opaque_panel(theme))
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

    /// Shows the tab at `index` (0-based) in the sidebar, if there is one.
    fn activate_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.visible_tabs().get(index) {
            self.activate(*id, window, cx);
        }
    }

    /// Shows the next (`step` 1) or previous (`step` -1) tab of the sidebar,
    /// wrapping around.
    fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.visible_tabs();
        if tabs.is_empty() {
            return;
        }
        let active = self.active_session(cx);
        let index = tabs
            .iter()
            .position(|id| Some(*id) == active)
            // From a tab in a collapsed project: the first one.
            .map_or(0, |index| {
                (index as isize + step).rem_euclid(tabs.len() as isize) as usize
            });
        self.activate(tabs[index], window, cx);
    }

    /// The tab in the focused pane, if any.
    pub(super) fn active_session(&self, _cx: &gpui::App) -> Option<SessionId> {
        self.focused
    }

    /// Where that tab is among those one can see in the sidebar.
    pub(super) fn active_index(&self, cx: &gpui::App) -> Option<usize> {
        let active = self.active_session(cx);
        self.visible_tabs()
            .iter()
            .position(|id| Some(*id) == active)
    }

    /// Whether a tab has a pane.
    pub(super) fn is_on_screen(&self, id: SessionId) -> bool {
        self.layout
            .as_ref()
            .is_some_and(|layout| layout.contains(id))
    }

    /// Whether a session or a draft has this id.
    fn has_tab(&self, id: SessionId) -> bool {
        self.draft(id).is_some() || self.sessions.iter().any(|session| session.id == id)
    }

    /// Whether the daemon has answered: tabs can then come on screen.
    pub(super) fn is_ready(&self) -> bool {
        matches!(self.link, Link::Connected(_)) && self.layout_received
    }

    /// The view in the focused pane.
    pub(super) fn focused_terminal(&self) -> Option<&Entity<TerminalView>> {
        self.panes.get(&self.focused?)
    }

    /// Asks the daemon for a new session, at the size of the focused pane.
    /// It is shown once the daemon confirms it.
    pub(super) fn new_session(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        let size = self.new_session_size(cx);
        self.create(kind, None, None, size, cx);
    }

    /// `cmd-shift-t`: opens Claude with the other account of the settings, in
    /// that account's folder.
    fn new_account_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.settings.new_tab.accounts.first() else {
            // Nothing to choose: the answer does not matter.
            drop(window.prompt(
                PromptLevel::Info,
                "There is no other account",
                Some("Add one to `new_tab.accounts` in settings.json."),
                &["OK"],
                cx,
            ));
            return;
        };
        self.new_session_as(account.name.clone(), None, window, cx);
    }

    /// Opens Claude with an account, in a project if any. Asks first whether
    /// the daemon knows accounts: an older one would open the usual one
    /// without a word.
    fn new_session_as(
        &mut self,
        account: String,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.daemon.clone();
        let version = cx
            .background_executor()
            .spawn(async move { link::version(&config) });
        cx.spawn_in(window, async move |workspace, cx| {
            let version = version.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                if version >= ACCOUNTS_VERSION {
                    let size = workspace.new_session_size(cx);
                    let account = Some(account);
                    workspace.create(SessionKind::Claude, project, account, size, cx);
                } else {
                    workspace.offer_usual_account(&account, project, window, cx);
                }
            });
        })
        .detach();
    }

    /// The daemon is too old for accounts: says what to do, and offers the one
    /// it can open.
    fn offer_usual_account(
        &mut self,
        account: &str,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("“{account}” needs a newer daemon"),
            Some(
                "The one running was started by an older build and only opens the usual \
                 account. Use “Quit and Stop All Sessions” in the Ruche menu once, then open \
                 Ruche again.",
            ),
            &["Cancel", "Open the Usual Account"],
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            if answer.await == Ok(1) {
                let _ = workspace.update(cx, |workspace, cx| {
                    let size = workspace.new_session_size(cx);
                    workspace.create(SessionKind::Claude, project, None, size, cx);
                });
            }
        })
        .detach();
    }

    /// Opens a tab in a project: it starts in its folder, Claude with the
    /// account the settings give that folder.
    pub(super) fn new_session_in(
        &mut self,
        kind: SessionKind,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !Path::new(&project).is_dir() {
            // Nothing to choose: the answer does not matter.
            drop(window.prompt(
                PromptLevel::Warning,
                "This project’s folder is gone",
                Some(&project),
                &["OK"],
                cx,
            ));
            return;
        }
        match self.settings.new_tab.account_for(Path::new(&project)) {
            Some(account) if kind == SessionKind::Claude => {
                self.new_session_as(account.name.clone(), Some(project), window, cx);
            }
            _ => {
                let size = self.new_session_size(cx);
                self.create(kind, Some(project), None, size, cx);
            }
        }
    }

    fn new_session_size(&self, cx: &gpui::App) -> (u16, u16) {
        self.focused_terminal()
            .and_then(|terminal| terminal.read(cx).grid_size())
            .unwrap_or((80, 24))
    }

    fn create(
        &mut self,
        kind: SessionKind,
        project: Option<String>,
        account: Option<String>,
        (cols, rows): (u16, u16),
        cx: &mut Context<Self>,
    ) {
        self.pending_creates.push_back(project.clone());
        // Out of any project, an account opens in its own folder.
        let cwd = project.or_else(|| {
            let accounts = &self.settings.new_tab.accounts;
            let account = accounts
                .iter()
                .find(|other| Some(&other.name) == account.as_ref())?;
            let folder = account.folders.first()?;
            Path::new(folder).is_dir().then(|| folder.clone())
        });
        self.send(
            ClientMessage::Create {
                kind,
                cwd,
                cols,
                rows,
                account,
            },
            cx,
        );
    }

    /// Gives a session the keyboard. One that is already on screen is just
    /// focused; a hidden one takes the place of the focused pane's session.
    /// A collapsed project opens to show it.
    pub(super) fn activate(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_groups(|groups| groups.reveal(id), cx);
        if !self.is_on_screen(id) {
            let replaced = self.focused.filter(|focused| {
                self.layout
                    .as_mut()
                    .is_some_and(|layout| layout.replace(*focused, id))
            });
            match replaced {
                Some(previous) => self.hide(previous, cx),
                None => {
                    // Nothing on screen yet.
                    for previous in self.panes.keys().copied().collect::<Vec<_>>() {
                        self.hide(previous, cx);
                    }
                    self.layout = Some(Layout::Pane(id));
                }
            }
            self.show(id, window, cx);
        }
        self.focus_pane(id, window, cx);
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
            Link::Connected(_) if self.layout.is_some() => None,
            Link::Connected(_) => Some(
                status
                    .child("No open tab")
                    .child("cmd-t opens Claude, cmd-alt-t a shell, cmd-n a draft"),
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

impl Workspace {
    /// Draws a layout: panes as terminal views, splits as two parts with a
    /// divider between them. `path` is where this node sits in the tree.
    fn render_layout(
        &self,
        layout: &Layout,
        path: &mut Vec<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let (axis, ratio, first, second) = match layout {
            Layout::Pane(id) => {
                // Drawn again only when it changes: a frame for the sidebar's
                // animations, a few times a second, keeps what it painted.
                let terminal = self.panes.get(id).map(|terminal| {
                    AnyView::from(terminal.clone()).cached(StyleRefinement::default().size_full())
                });
                return div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .children(terminal)
                    .children(self.draft(*id).map(|draft| draft.editor.clone()))
                    .children(self.render_exited_bar(*id, cx))
                    .into_any_element();
            }
            Layout::Split {
                axis,
                ratio,
                first,
                second,
            } => (*axis, *ratio, first, second),
        };
        path.push(false);
        let first = self.render_layout(first, path, cx);
        path.pop();
        path.push(true);
        let second = self.render_layout(second, path, cx);
        path.pop();

        // A grabbable strip with the visible line in its middle.
        let divider_path = path.clone();
        let divider_id = path
            .iter()
            .fold(1usize, |id, second| id << 1 | usize::from(*second));
        let line = div().bg(theme.border);
        let divider = div()
            .id(("divider", divider_id))
            .flex()
            .flex_none()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, _, _, cx| {
                    workspace.dragged_divider = Some(divider_path.clone());
                    cx.stop_propagation();
                }),
            );
        let share = relative(f32::from(ratio) / 1000.0);
        let split = div().flex().size_full();
        let first_part = div().flex_none().overflow_hidden().child(first);
        let second_part = div().flex_1().overflow_hidden().child(second);
        match axis {
            Axis::Horizontal => split
                .flex_row()
                .child(first_part.w(share).h_full())
                .child(
                    divider
                        .w(px(DIVIDER_GRIP))
                        .h_full()
                        .cursor_col_resize()
                        .child(line.w(px(1.0)).h_full()),
                )
                .child(second_part.h_full().min_w_0()),
            Axis::Vertical => split
                .flex_col()
                .child(first_part.h(share).w_full())
                .child(
                    divider
                        .h(px(DIVIDER_GRIP))
                        .w_full()
                        .flex_col()
                        .cursor_row_resize()
                        .child(line.h(px(1.0)).w_full()),
                )
                .child(second_part.w_full().min_h_0()),
        }
        .into_any_element()
    }
}

/// Thickness of the strip that grabs a divider; the line drawn is 1 px.
const DIVIDER_GRIP: f32 = 5.0;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.alt_held = window.modifiers().alt;
        self.update_dock_badge(cx);
        self.animate(cx);
        if self.is_sidebar_shown() {
            self.sync_sidebar_views(cx);
        }
        let link_status = self.render_link_status(cx);
        let panes = self
            .layout
            .as_ref()
            .map(|layout| self.render_layout(layout, &mut Vec::new(), cx));
        let theme = &self.theme;
        let surfaces = self.surfaces();
        let sidebar = self.is_sidebar_shown().then(|| self.render_sidebar(cx));
        let settings_panel = self.render_settings_panel(window, cx);
        let picker = self.render_picker(window, cx);
        let workspace = cx.entity();
        // Under the transparent title bar the system moves the window on a
        // drag; a terminal there would start selecting text as well. The
        // strip keeps that band free, as the sidebar does for its own top.
        let title_strip = div().flex_none().h(px(super::sidebar::TITLE_BAR_HEIGHT));
        let content = div()
            .id("panes")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            // Remembers where the panes are, for dragging dividers.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        workspace.update(cx, |workspace, _| workspace.main_bounds = Some(bounds));
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_move(cx.listener(|workspace, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    workspace.drag_divider(event.position, cx);
                } else {
                    workspace.dragged_divider = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|workspace, _, _, cx| {
                    // The drag is over: its result is worth keeping.
                    if workspace.dragged_divider.take().is_some() {
                        workspace.save_layout(cx);
                    }
                }),
            )
            .children(link_status)
            .children(panes);
        let main_area = div()
            .id("main-area")
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .bg(surfaces.terminal)
            .child(title_strip)
            .child(content);

        div()
            .flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_modifiers_changed(
                cx.listener(|workspace, event: &ModifiersChangedEvent, _, cx| {
                    if event.modifiers.alt != workspace.alt_held {
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|workspace, _: &QuitAndStopAll, window, cx| {
                workspace.confirm_stop_all(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ToggleSettings, window, cx| {
                workspace.toggle_settings(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &GoToClaude, window, cx| {
                workspace.toggle_claudes(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &TogglePalette, window, cx| {
                workspace.toggle_palette(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ToggleSidebar, window, cx| {
                workspace.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ZoomIn, window, cx| {
                workspace.set_zoom(workspace.zoom + 1.0, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ZoomOut, window, cx| {
                workspace.set_zoom(workspace.zoom - 1.0, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &ZoomReset, window, cx| {
                workspace.set_zoom(0.0, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewClaudeTab, _, cx| {
                workspace.new_session(SessionKind::Claude, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewAccountTab, window, cx| {
                workspace.new_account_session(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewShellTab, _, cx| {
                workspace.new_session(SessionKind::Shell, cx);
            }))
            .on_action(cx.listener(|workspace, _: &NewDraft, window, cx| {
                workspace.new_draft(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, window, cx| {
                workspace.close_active(window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &SplitRight, _, cx| {
                workspace.split(Axis::Horizontal, cx);
            }))
            .on_action(cx.listener(|workspace, _: &SplitDown, _, cx| {
                workspace.split(Axis::Vertical, cx);
            }))
            .on_action(cx.listener(|workspace, _: &FocusPaneLeft, window, cx| {
                workspace.focus_direction(Direction::Left, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &FocusPaneRight, window, cx| {
                workspace.focus_direction(Direction::Right, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &FocusPaneUp, window, cx| {
                workspace.focus_direction(Direction::Up, window, cx);
            }))
            .on_action(cx.listener(|workspace, _: &FocusPaneDown, window, cx| {
                workspace.focus_direction(Direction::Down, window, cx);
            }))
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
            .when_some(surfaces.window, |root, color| root.bg(color))
            .text_color(theme.text)
            .font_family(self.settings.ui_font_family.clone())
            .text_size(px(self.settings.ui_font_size))
            .child(self.render_drag_listener(cx))
            .children(sidebar)
            .child(main_area)
            .children(self.render_sidebar_edge(window, cx))
            .children(settings_panel)
            .children(picker)
            .children(self.render_drag_cover())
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
    /// `claude`. It ends with a failure, so that the shell stays behind it, as
    /// it does when Claude fails.
    pub fn start_daemon(name: &str) -> (Daemon, DaemonConfig) {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("w-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings = serde_json::json!({
            "terminal": { "shell": { "program": "/bin/sh" } },
            "new_tab": { "cwd": dir, "command": "echo fake claude; false", "status_hooks": false },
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
            // A tab the daemon has listed but not confirmed yet is not on
            // screen: nothing is settled until it is.
            let settled = workspace.read_with(cx, |workspace, cx| {
                workspace.pending_creates.is_empty() && done(workspace, cx)
            });
            if settled {
                return;
            }
            assert!(Instant::now() < deadline, "the workspace never got there");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Where the element `debug_selector` names is drawn now. GPUI records
    /// it only when it draws the element, in one of the two frames it takes
    /// turns with: a cached view drawn from its cache, such as a block of
    /// the sidebar, leaves it as it was a few frames ago. So the whole window
    /// is drawn anew first.
    pub fn drawn_bounds(
        selector: &'static str,
        cx: &mut VisualTestContext,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
        cx.debug_bounds(selector)
    }

    /// What the open list shows, the palette or the Claudes, from the top.
    /// `None` while there is none.
    pub fn picker_names(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> Option<Vec<String>> {
        cx.update(|window, cx| window.draw(cx).clear());
        workspace.read_with(cx, |workspace, _| {
            workspace.picker.as_ref().map(|picker| picker.names())
        })
    }

    /// Waits for the first session to be on screen and sized.
    pub fn wait_for_first_session(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
        wait_until(workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 1
                && workspace
                    .focused_terminal()
                    .is_some_and(|terminal| terminal.read(cx).screen().rows > 0)
        });
    }

    /// The text on screen in the active terminal.
    pub fn screen_text(workspace: &Workspace, cx: &gpui::App) -> String {
        workspace
            .focused_terminal()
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
    fn an_empty_daemon_gets_one_claude_tab_shown_at_the_view_size(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("first");
        let (workspace, cx) = open_workspace(&config, cx);
        // The session is created, shown, and resized from 80x24 to what fits.
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.focused_terminal().is_some_and(|terminal| {
                let screen = terminal.read(cx).screen();
                screen.rows > 0 && (screen.cols, screen.rows) != (80, 24)
            })
        });
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.sessions.len(), 1);
            assert_eq!(workspace.sessions[0].kind, SessionKind::Claude);
            assert!(matches!(workspace.link, Link::Connected(_)));
        });
        daemon.shutdown();
        // Losing the daemon shows the error state.
        wait_until(&workspace, cx, |workspace, _| {
            matches!(workspace.link, Link::Failed(_)) && workspace.focused_terminal().is_none()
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

        cx.simulate_keystrokes("cmd-alt-t");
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
    fn tabs_open_with_the_account_of_the_shortcut_or_of_the_folder(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("accounts");
        let [work, home] = ["work/app", "home"].map(|name| config.state_dir.join(name));
        for folder in [&work, &home] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let set_accounts = |accounts: serde_json::Value| {
            crate::settings::save_setting(&config.settings_path, "new_tab", "accounts", &accounts)
                .unwrap();
        };
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);

        // Without any, the shortcut tells where to add one.
        cx.simulate_keystrokes("cmd-shift-t");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Ok");
        set_accounts(serde_json::json!([{
            "name": "work",
            "command": "echo hello from work; false",
            "folders": [config.state_dir.join("work")],
        }]));
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.reload_settings(window, cx);
        });
        let shows = |count: usize, text: &'static str, cx: &mut gpui::VisualTestContext| {
            wait_until(&workspace, cx, move |workspace, cx| {
                workspace.sessions.len() == count && screen_text(workspace, cx).contains(text)
            });
        };
        cx.simulate_keystrokes("cmd-shift-t");
        shows(2, "hello from work", cx);
        // In the account's folder, but in no project.
        workspace.read_with(cx, |workspace, _| {
            let session = &workspace.sessions[1];
            assert!(session.cwd.ends_with("/work"), "{}", session.cwd);
            let groups = workspace.groups.as_ref().unwrap();
            assert_eq!(groups.section(session.id), Section::Loose);
        });
        cx.simulate_keystrokes("cmd-t");
        shows(3, "fake claude", cx);
        // A project's plus goes by its folder.
        for (count, folder, text) in [(4, &work, "hello from work"), (5, &home, "fake claude")] {
            let folder = folder.display().to_string();
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.edit_groups(|groups| groups.add_project(folder.clone()), cx);
                workspace.new_session_in(SessionKind::Claude, folder, window, cx);
            });
            shows(count, text, cx);
        }

        // An older daemon would open the usual account without a word.
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.offer_usual_account("work", None, window, cx);
        });
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Open the Usual Account");
        shows(6, "fake claude", cx);
        daemon.shutdown();
    }

    #[gpui::test]
    fn tab_shortcuts_switch_tabs(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("switch");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
        cx.simulate_keystrokes("cmd-alt-t");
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

    #[gpui::test]
    fn the_prompts_shown_over_history_are_a_click_away(cx: &mut TestAppContext) {
        use crate::protocol::HookEvent;
        let (daemon, config) = start_daemon("prompt-history");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let entries = ["fix it", "lost"]
            .map(|prompt| format!(r#"{{"display":"{prompt}","sessionId":"conv-1"}}"#));
        std::fs::write(config.state_dir.join("history.jsonl"), entries.join("\n")).unwrap();
        workspace.update(cx, |workspace, cx| {
            let hook = ClientMessage::Hook {
                id: workspace.sessions[0].id,
                event: HookEvent::UserPromptSubmit,
                claude_session_id: Some("conv-1".to_string()),
                message: None,
                cwd: None,
                config_dir: Some(config.state_dir.display().to_string()),
                doing: None,
                checklist: None,
            };
            workspace.send(hook, cx);
        });
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions[0].claude_state.is_some()
        });

        // A prompt on its background, far above a rule across the screen, then
        // the word at the start of a row.
        cx.simulate_input(
            r"printf '\033[48;5;8m> fix it \033[0m\n'; seq 200; printf '\033[2J\033[H'; printf '─%.0s' $(seq $(stty size | cut -d' ' -f2)); echo history",
        );
        cx.simulate_keystrokes("enter");
        let position = |workspace: &Workspace, cx: &gpui::App| {
            let terminal = workspace.focused_terminal()?.read(cx);
            let row = terminal
                .screen()
                .text()
                .lines()
                .position(|line| line.trim_end() == "history")?;
            Some(terminal.cell_center(row, 2))
        };
        wait_until(&workspace, cx, |workspace, cx| {
            position(workspace, cx).is_some()
        });
        let word = workspace.read_with(cx, |workspace, cx| position(workspace, cx).unwrap());
        cx.simulate_mouse_move(word, None, gpui::Modifiers::none());
        wait_until(&workspace, cx, |workspace, cx| {
            let terminal = workspace.focused_terminal().unwrap().read(cx);
            let prompts = ["fix it", "lost"].map(str::to_string).to_vec();
            terminal.prompt_popup.prompts() == Some(Ok(prompts))
        });

        // One that is nowhere says so, the other comes on screen.
        let go_to = |index: usize, cx: &mut gpui::VisualTestContext| {
            let terminal =
                workspace.read_with(cx, |workspace, _| workspace.focused_terminal().cloned());
            terminal
                .unwrap()
                .update(cx, |terminal, cx| terminal.go_to_prompt(index, cx));
        };
        go_to(1, cx);
        wait_until(&workspace, cx, |workspace, cx| {
            let popup = &workspace.focused_terminal().unwrap().read(cx).prompt_popup;
            popup.told() == Some((1, Told::NotFound))
        });
        go_to(0, cx);
        wait_until(&workspace, cx, |workspace, cx| {
            let terminal = workspace.focused_terminal().unwrap().read(cx);
            !terminal.prompt_popup.is_open() && terminal.screen().text().contains("\n> fix it\n")
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn cmd_f_finds_what_scrolled_away_in_the_focused_pane(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("search");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
        cx.simulate_input("seq -f 'row %g.' 200");
        cx.simulate_keystrokes("enter");
        let text = |workspace: &Workspace, cx: &gpui::App| {
            let terminal = workspace.focused_terminal().unwrap().read(cx);
            terminal.screen().text()
        };
        wait_until(&workspace, cx, |workspace, cx| {
            text(workspace, cx).contains("row 200.\n")
        });
        let searched = workspace.read_with(cx, |workspace, _| workspace.focused);

        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("ROW 42.");
        wait_until(&workspace, cx, |workspace, cx| {
            text(workspace, cx).contains("row 42.\n")
        });

        // The search bar is part of its pane: a click on it goes there. GPUI
        // tells of the focus in an active window only.
        cx.update(|window, _| window.activate_window());
        cx.simulate_keystrokes("cmd-alt-left");
        assert_ne!(
            workspace.read_with(cx, |workspace, _| workspace.focused),
            searched
        );
        let bar = drawn_bounds("search-bar", cx).unwrap();
        let field = gpui::point(bar.left() + gpui::px(40.0), bar.center().y);
        cx.simulate_click(field, gpui::Modifiers::none());
        cx.update(|window, cx| window.draw(cx).clear());
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.focused),
            searched
        );

        cx.simulate_keystrokes("escape");
        wait_until(&workspace, cx, |workspace, cx| {
            text(workspace, cx).contains("row 200.\n")
        });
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
        cx.simulate_keystrokes("cmd-alt-t");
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
            workspace.sessions.is_empty() && workspace.focused_terminal().is_none()
        });
        assert!(!cx.has_pending_prompt());
        // Shortcuts still work with nothing on screen.
        cx.simulate_keystrokes("cmd-alt-t");
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions.len() == 1 && workspace.focused_terminal().is_some()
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

        // The shell left behind by the fake command is killed: the tab stays.
        cx.simulate_input("kill -9 $$");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| {
            exited(workspace) == Some(None)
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

        // Killed again, then Close: the tab goes away without a question.
        cx.simulate_input("kill -9 $$");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| {
            exited(workspace) == Some(None)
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
        // Asked first: cancelled, nothing stops.
        cx.dispatch_action(QuitAndStopAll);
        cx.simulate_prompt_answer("Cancel");
        assert!(!cx.has_pending_prompt());
        cx.simulate_input("echo still-$((20+1))");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains("still-21")
        });
        cx.dispatch_action(QuitAndStopAll);
        cx.simulate_prompt_answer("Quit and Stop All");
        cx.run_until_parked();
        // The daemon stops by itself; the app notices it lost it.
        daemon.wait();
        wait_until(&workspace, cx, |workspace, _| {
            matches!(workspace.link, Link::Failed(_))
        });
        assert!(!config.socket_path().exists());
        let saved = std::fs::read_to_string(config.sessions_path()).unwrap();
        assert!(saved.contains("\"kind\": \"Claude\""), "{saved}");
    }

    #[gpui::test]
    fn claude_notifies_unless_its_tab_is_being_looked_at(cx: &mut TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        use crate::protocol::HookEvent;
        let (daemon, config) = start_daemon("notify");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-t");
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
        // By id: a tab where Claude starts working moves up.
        let session = |workspace: &Workspace, id: SessionId| {
            let mut sessions = workspace.sessions.iter();
            sessions.find(|session| session.id == id).cloned().unwrap()
        };
        // Claude asks something in tab `id`, then the user answers.
        let ask = |id: SessionId, message: Option<&str>, cx: &mut gpui::VisualTestContext| {
            let message = message.map(str::to_string);
            workspace.update(cx, |workspace, cx| {
                let notification = ClientMessage::Hook {
                    id,
                    event: HookEvent::Notification,
                    claude_session_id: None,
                    message,
                    cwd: None,
                    config_dir: None,
                    doing: None,
                    checklist: None,
                };
                workspace.send(notification, cx);
            });
            wait_until(&workspace, cx, move |workspace, _| {
                session(workspace, id).claude_state == Some(ClaudeState::Waiting)
            });
            workspace.update(cx, |workspace, cx| {
                let prompt = ClientMessage::Hook {
                    id,
                    event: HookEvent::UserPromptSubmit,
                    claude_session_id: None,
                    message: None,
                    cwd: None,
                    config_dir: None,
                    doing: None,
                    checklist: None,
                };
                workspace.send(prompt, cx);
            });
            wait_until(&workspace, cx, move |workspace, _| {
                session(workspace, id).claude_state == Some(ClaudeState::Working)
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
        let (title, folder) = workspace.read_with(cx, |workspace, _| {
            let session = session(workspace, hidden);
            let folder = Path::new(&session.cwd).file_name().unwrap_or_default();
            (session.title.clone(), folder.to_string_lossy().into_owned())
        });
        assert_eq!(
            posted.take(),
            [Notification {
                session: hidden,
                title,
                subtitle: folder,
                body: "Claude needs your permission to use Bash".to_string(),
            }]
        );

        // The tab on screen, but the window is in the background.
        cx.deactivate_window();
        ask(shown, None, cx);
        assert_eq!(posted.take()[0].body, "Claude is waiting for you");

        // The end of a turn.
        workspace.update(cx, |workspace, cx| {
            let hook = ClientMessage::Hook {
                id: hidden,
                event: HookEvent::Stop,
                claude_session_id: None,
                message: None,
                cwd: None,
                config_dir: None,
                doing: None,
                checklist: None,
            };
            workspace.send(hook, cx);
        });
        wait_until(&workspace, cx, |workspace, _| {
            session(workspace, hidden).claude_state == Some(ClaudeState::Done)
        });
        let bodies: Vec<String> = posted.take().into_iter().map(|told| told.body).collect();
        assert_eq!(bodies, ["Claude has finished"]);
        daemon.shutdown();
    }

    /// The text on screen in the pane showing `id`.
    fn pane_text(workspace: &Workspace, id: SessionId, cx: &gpui::App) -> String {
        workspace
            .panes
            .get(&id)
            .map(|terminal| terminal.read(cx).screen().text())
            .unwrap_or_default()
    }

    /// Types a command in the focused pane once its shell shows a prompt.
    fn run_in_focused_pane(
        workspace: &Entity<Workspace>,
        command: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        wait_until(workspace, cx, |workspace, cx| {
            screen_text(workspace, cx).contains('$')
        });
        cx.simulate_input(command);
        cx.simulate_keystrokes("enter");
    }

    #[gpui::test]
    fn splits_show_several_sessions_and_the_keyboard_moves_between_them(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("splits");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let first = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);

        // Split right: a new shell on the right, with the keyboard.
        cx.simulate_keystrokes("cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
        let second = workspace.read_with(cx, |workspace, _| workspace.sessions[1].id);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.focused, Some(second));
            assert_eq!(
                workspace.layout,
                Some(Layout::Split {
                    axis: Axis::Horizontal,
                    ratio: 500,
                    first: Box::new(Layout::Pane(first)),
                    second: Box::new(Layout::Pane(second)),
                })
            );
        });
        // Split down the right pane: three panes.
        cx.simulate_keystrokes("cmd-shift-d");
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 3);
        let third = workspace.read_with(cx, |workspace, _| workspace.sessions[2].id);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.focused, Some(third));
            assert_eq!(
                workspace.layout.as_ref().unwrap().sessions(),
                [first, second, third]
            );
        });

        // Each pane has its own session; typing goes to the focused one only.
        run_in_focused_pane(&workspace, "echo in-third-$((1+2))", cx);
        wait_until(&workspace, cx, |workspace, cx| {
            pane_text(workspace, third, cx).contains("in-third-3")
        });
        cx.simulate_keystrokes("cmd-alt-up");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.focused),
            Some(second)
        );
        cx.simulate_keystrokes("cmd-alt-left");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.focused),
            Some(first)
        );
        // Nothing further left.
        cx.simulate_keystrokes("cmd-alt-left");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.focused),
            Some(first)
        );
        run_in_focused_pane(&workspace, "echo in-first-$((2+2))", cx);
        wait_until(&workspace, cx, |workspace, cx| {
            pane_text(workspace, first, cx).contains("in-first-4")
        });
        workspace.read_with(cx, |workspace, cx| {
            assert!(!pane_text(workspace, first, cx).contains("in-third"));
            assert!(!pane_text(workspace, third, cx).contains("in-first"));
            assert!(!pane_text(workspace, second, cx).contains("in-"));
            // Narrower panes, narrower terminals.
            let cols = |id| workspace.panes[&id].read(cx).screen().cols;
            assert!(cols(first) > 10 && cols(second) > 10);
        });

        // Closing the focused pane gives its room back and moves the
        // keyboard to a pane that is left.
        cx.simulate_keystrokes("cmd-alt-right");
        cx.simulate_keystrokes("cmd-w");
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.layout.as_ref().unwrap().sessions(),
                [first, third]
            );
            assert_eq!(workspace.focused, Some(first));
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_new_tab_takes_the_focused_pane_and_hidden_tabs_stay_alive(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("split-replace");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-d");
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
        let (first, second) = workspace.read_with(cx, |workspace, _| {
            (workspace.sessions[0].id, workspace.sessions[1].id)
        });

        // cmd-t: the Claude tab replaces the focused (right) pane's shell.
        cx.simulate_keystrokes("cmd-t");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.sessions.len() == 3 && screen_text(workspace, cx).contains("fake claude")
        });
        let third = workspace.read_with(cx, |workspace, _| workspace.sessions[2].id);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.layout.as_ref().unwrap().sessions(),
                [first, third]
            );
            assert_eq!(workspace.focused, Some(third));
            // The replaced shell is off screen, not closed.
            assert!(!workspace.panes.contains_key(&second));
            assert!(
                workspace
                    .sessions
                    .iter()
                    .any(|session| session.id == second)
            );
        });

        // Going to a tab that is on screen only moves the keyboard; going to
        // the hidden one swaps it into the focused pane.
        cx.simulate_keystrokes("cmd-1");
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.focused, Some(first));
            assert_eq!(
                workspace.layout.as_ref().unwrap().sessions(),
                [first, third]
            );
        });
        cx.simulate_keystrokes("cmd-2");
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.focused, Some(second));
            assert_eq!(
                workspace.layout.as_ref().unwrap().sessions(),
                [second, third]
            );
        });
        daemon.shutdown();
    }

    #[gpui::test]
    fn dragging_a_divider_resizes_the_panes(cx: &mut TestAppContext) {
        use gpui::{Modifiers, point};
        let (daemon, config) = start_daemon("divider");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        cx.simulate_keystrokes("cmd-d");
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.panes.len() == 2
                && workspace
                    .panes
                    .values()
                    .all(|pane| pane.read(cx).screen().cols > 0)
        });
        let (first, second) = workspace.read_with(cx, |workspace, _| {
            (workspace.sessions[0].id, workspace.sessions[1].id)
        });
        let bounds = workspace.read_with(cx, |workspace, _| workspace.main_bounds.unwrap());
        let cols = |workspace: &Workspace, id: SessionId, cx: &gpui::App| {
            workspace.panes[&id].read(cx).grid_size().unwrap().0
        };
        let even = workspace.read_with(cx, |workspace, cx| cols(workspace, first, cx));

        // Grab the divider in the middle of the area and pull it to a quarter.
        let at = |share: f32| {
            point(
                bounds.origin.x + bounds.size.width * share + px(DIVIDER_GRIP / 2.0),
                bounds.origin.y + bounds.size.height / 2.0,
            )
        };
        let none = Modifiers::none();
        cx.simulate_mouse_down(at(0.5), MouseButton::Left, none);
        assert!(workspace.read_with(cx, |workspace, _| workspace.dragged_divider.is_some()));
        cx.simulate_mouse_move(at(0.4), MouseButton::Left, none);
        cx.simulate_mouse_move(at(0.25), MouseButton::Left, none);
        cx.simulate_mouse_up(at(0.25), MouseButton::Left, none);
        let ratio = workspace.read_with(cx, |workspace, _| {
            assert!(workspace.dragged_divider.is_none());
            match workspace.layout.as_ref().unwrap() {
                Layout::Split { ratio, .. } => *ratio,
                Layout::Pane(_) => panic!("no split"),
            }
        });
        assert!((240..=260).contains(&ratio), "ratio {ratio}");
        // The terminals follow: the left one shrank, the right one grew.
        wait_until(&workspace, cx, move |workspace, cx| {
            cols(workspace, first, cx) < even && cols(workspace, second, cx) > even
        });
        // Moving the mouse afterwards, button up, changes nothing.
        cx.simulate_mouse_move(at(0.8), None, none);
        let after = workspace.read_with(cx, |workspace, _| workspace.layout.clone());
        assert!(matches!(after, Some(Layout::Split { ratio: kept, .. }) if kept == ratio));
        daemon.shutdown();
    }

    #[gpui::test]
    fn relaunching_the_app_finds_the_same_split(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("relaunch-split");
        // First run: three panes, the first tab hidden behind a new one,
        // the keyboard in the top right pane.
        let (layout, focused) = {
            let (workspace, cx) = open_workspace(&config, cx);
            wait_for_first_session(&workspace, cx);
            cx.simulate_keystrokes("cmd-alt-t");
            wait_until(&workspace, cx, |workspace, _| workspace.sessions.len() == 2);
            cx.simulate_keystrokes("cmd-d");
            wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
            cx.simulate_keystrokes("cmd-shift-d");
            wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 3);
            cx.simulate_keystrokes("cmd-alt-up");
            workspace.update(cx, |workspace, cx| {
                workspace.layout.as_mut().unwrap().set_ratio(&[], 300);
                workspace.save_layout(cx);
            });
            let state = workspace.read_with(cx, |workspace, _| {
                assert_eq!(workspace.sessions.len(), 4);
                assert_eq!(workspace.layout.as_ref().unwrap().sessions().len(), 3);
                (
                    workspace.layout.clone().unwrap(),
                    workspace.focused.unwrap(),
                )
            });
            // Quit only once the daemon has it on file: it reads this
            // window's messages on another thread than the one that will
            // answer the next window.
            let expected = SavedLayout {
                root: state.0.clone(),
                focused: state.1,
            };
            let sent = workspace.read_with(cx, |workspace, _| workspace.sent_layout.clone());
            assert_eq!(sent, Some(expected.clone()));
            let on_file = || {
                let json = std::fs::read_to_string(config.sessions_path()).unwrap_or_default();
                let saved: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
                serde_json::from_value::<SavedLayout>(saved["layout"].clone()).ok()
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while on_file().as_ref() != Some(&expected) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the layout never reached the file"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            cx.update(|window, _| window.remove_window());
            state
        };
        cx.run_until_parked();

        // Second run: same panes, same ratio, same pane with the keyboard.
        let (workspace, cx) = open_workspace(&config, cx);
        wait_until(&workspace, cx, |workspace, _| {
            workspace.layout.as_ref() == Some(&layout) && workspace.focused == Some(focused)
        });
        wait_until(&workspace, cx, |workspace, cx| {
            workspace.panes.len() == 3
                && workspace
                    .panes
                    .values()
                    .all(|pane| pane.read(cx).screen().rows > 0)
        });

        // A pane's session closed while the app was away simply is not there
        // at the launch after that.
        let closed = layout.sessions()[2];
        workspace.update(cx, |workspace, cx| {
            workspace.send(
                ClientMessage::Close {
                    id: closed,
                    force: true,
                },
                cx,
            );
        });
        wait_until(&workspace, cx, |workspace, _| workspace.panes.len() == 2);
        daemon.shutdown();
    }

    #[gpui::test]
    fn editing_the_settings_file_changes_the_running_app(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("live-settings");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // Wait for the terminal to have told the daemon its size.
        wait_until(&workspace, cx, |workspace, cx| {
            workspace
                .focused_terminal()
                .is_some_and(|terminal| terminal.read(cx).screen().cols > 80)
        });
        let cols_before = workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.theme.name, Theme::DEFAULT);
            assert_eq!(workspace.settings.sidebar.width, 220.0);
            workspace.focused_terminal().unwrap().read(cx).screen().cols
        });

        // Like saving the file in an editor.
        let edited = serde_json::json!({
            "terminal": { "shell": { "program": "/bin/sh" } },
            "new_tab": { "cwd": config.state_dir, "command": "echo fake claude; false", "status_hooks": false },
            "theme": { "mode": "light" },
            "buffer_font_size": 24,
            "ui_font_size": 18,
            "sidebar": { "width": 300 },
        });
        std::fs::write(&config.settings_path, edited.to_string()).unwrap();
        // The watcher's timer runs on the test clock.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            cx.executor().advance_clock(SETTINGS_POLL_INTERVAL);
            cx.update(|window, cx| window.draw(cx).clear());
            cx.run_until_parked();
            let done = workspace.read_with(cx, |workspace, cx| {
                workspace.settings.sidebar.width == 300.0
                    && workspace.focused_terminal().unwrap().read(cx).screen().cols < cols_before
            });
            if done {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the settings never applied"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.theme.name, "Catppuccin Latte (Blue Blur+)");
            assert_eq!(workspace.settings.ui_font_size, 18.0);
            assert_eq!(workspace.settings.buffer_font_size, 24.0);
        });

        // A broken file changes nothing that was not already the default,
        // and the app keeps running.
        std::fs::write(&config.settings_path, "{ broken").unwrap();
        for _ in 0..3 {
            cx.executor().advance_clock(SETTINGS_POLL_INTERVAL);
            cx.update(|window, cx| window.draw(cx).clear());
            cx.run_until_parked();
        }
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.settings.sidebar.width),
            220.0
        );
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_theme_file_dropped_in_the_themes_directory_can_be_used_at_once(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("live-theme");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        // Lets the watcher's timer (on the test clock) see the files.
        let wait_for_theme = |name: &'static str, cx: &mut gpui::VisualTestContext| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while workspace.read_with(cx, |workspace, _| workspace.theme.name != name) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "theme {name} never applied"
                );
                cx.executor().advance_clock(SETTINGS_POLL_INTERVAL);
                cx.update(|window, cx| window.draw(cx).clear());
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let write_settings = |theme: &str| {
            let settings = serde_json::json!({
                "terminal": { "shell": { "program": "/bin/sh" } },
                "new_tab": { "cwd": config.state_dir, "command": "echo fake claude; false", "status_hooks": false },
                "theme": { "mode": "dark", "dark": theme },
            });
            std::fs::write(&config.settings_path, settings.to_string()).unwrap();
        };

        // The settings name a theme that does not exist yet: the default
        // stays. Then the file appears.
        write_settings("Dropped In");
        for _ in 0..3 {
            cx.executor().advance_clock(SETTINGS_POLL_INTERVAL);
            cx.run_until_parked();
        }
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.theme.name.clone()),
            Theme::DEFAULT
        );
        let themes = config.state_dir.join("themes");
        std::fs::create_dir(&themes).unwrap();
        let family = r##"{ "name": "Mine", "themes": [{ "name": "Dropped In", "appearance": "dark",
            "style": { "background": "#101010", "text": "#e0e0e0", "terminal.background": "#000000" } }] }"##;
        std::fs::write(themes.join("mine.json"), family).unwrap();
        wait_for_theme("Dropped In", cx);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.theme.terminal.background, gpui::rgb(0x000000));
            assert_eq!(workspace.theme.text, gpui::rgb(0xe0e0e0));
        });

        // Removing the file goes back to the default.
        std::fs::remove_file(themes.join("mine.json")).unwrap();
        wait_for_theme(Theme::DEFAULT, cx);
        daemon.shutdown();
    }

    #[gpui::test]
    fn cmd_plus_and_minus_zoom_the_text(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("zoom");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let sizes = |workspace: &Workspace| {
            (
                workspace.settings.buffer_font_size,
                workspace.settings.ui_font_size,
            )
        };
        assert_eq!(
            workspace.read_with(cx, |workspace, _| sizes(workspace)),
            (12.0, 16.0)
        );
        wait_until(&workspace, cx, |workspace, cx| {
            workspace
                .focused_terminal()
                .is_some_and(|terminal| terminal.read(cx).screen().cols > 80)
        });
        let cols = |workspace: &Workspace, cx: &gpui::App| {
            workspace
                .focused_terminal()
                .unwrap()
                .read(cx)
                .grid_size()
                .unwrap()
                .0
        };
        let before = workspace.read_with(cx, |workspace, cx| cols(workspace, cx));

        cx.simulate_keystrokes("cmd-= cmd-+ cmd-=");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| sizes(workspace)),
            (15.0, 19.0)
        );
        // Bigger text, fewer columns.
        wait_until(&workspace, cx, move |workspace, cx| {
            cols(workspace, cx) < before
        });
        cx.simulate_keystrokes("cmd-- cmd--");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| sizes(workspace)),
            (13.0, 17.0)
        );
        cx.simulate_keystrokes("cmd-0");
        assert_eq!(
            workspace.read_with(cx, |workspace, _| sizes(workspace)),
            (12.0, 16.0)
        );
        wait_until(&workspace, cx, move |workspace, cx| {
            cols(workspace, cx) == before
        });
        // The zoom stops somewhere.
        for _ in 0..40 {
            cx.simulate_keystrokes("cmd--");
        }
        assert_eq!(
            workspace.read_with(cx, |workspace, _| sizes(workspace)),
            (6.0, 10.0)
        );
        daemon.shutdown();
    }
}
