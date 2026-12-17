//! The daemon's socket server: one instance per state directory, any number
//! of clients.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::claude::{self, shell_quote};
use super::log::log;
use super::prompt_history::{self, PROMPT_COUNT};
use super::session::{Session, SessionEvent, SessionOptions};
use super::store::{SavedSession, SavedState, write_atomically};
use crate::groups::Groups;
use crate::layout::SavedLayout;
use crate::paths;
use crate::protocol::{
    self, Activity, ClaudeState, ClientMessage, HookEvent, ServerMessage, SessionId, SessionInfo,
    SessionKind, read_frame, write_frame,
};
use crate::settings::{Settings, expand_tilde};

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Holds the socket, the lock, the log and the saved sessions.
    pub state_dir: PathBuf,
    pub settings_path: PathBuf,
}

impl DaemonConfig {
    pub fn from_env() -> DaemonConfig {
        DaemonConfig {
            state_dir: paths::state_dir(),
            settings_path: Settings::default_path(),
        }
    }

    pub fn socket_path(&self) -> PathBuf {
        self.state_dir.join("daemon.sock")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.state_dir.join("daemon.lock")
    }

    pub fn sessions_path(&self) -> PathBuf {
        self.state_dir.join("sessions.json")
    }

    pub fn log_path(&self) -> PathBuf {
        self.state_dir.join("daemon.log")
    }
}

type ClientId = u64;

struct Client {
    sender: Sender<ServerMessage>,
    /// Kept to hang up on the client when the daemon stops.
    stream: UnixStream,
    /// Asked to be told what the shells run.
    watches_processes: bool,
    /// Asked to be told what Claude does in each session.
    watches_activity: bool,
}

#[derive(Default)]
struct State {
    clients: HashMap<ClientId, Client>,
    next_client_id: ClientId,
    /// In tab order.
    sessions: Vec<Arc<Session>>,
    next_session_id: SessionId,
    /// How the app divides its window, kept for its next launch.
    layout: Option<SavedLayout>,
    /// How its sidebar arranges the tabs, kept for it too.
    groups: Groups,
    /// What `sessions.json` holds, to skip writes that would change nothing.
    saved_json: String,
    /// The `ruche edit`s waiting for the app, by the file they edit.
    edits: HashMap<String, (ClientId, Sender<ServerMessage>)>,
    /// What the shells ran at the last look, as last told to the clients that
    /// watch.
    processes: Vec<(SessionId, String)>,
}

impl State {
    fn session(&self, id: SessionId) -> Option<Arc<Session>> {
        self.sessions
            .iter()
            .find(|session| session.id() == id)
            .cloned()
    }

    fn broadcast(&self, message: &ServerMessage) {
        for client in self.clients.values() {
            let _ = client.sender.send(message.clone());
        }
    }

    /// What Claude does in each session that tells something.
    fn activities(&self) -> Vec<Activity> {
        self.sessions
            .iter()
            .filter_map(|session| {
                let state = session.state();
                (state.doing.is_some() || state.checklist.is_some()).then(|| Activity {
                    id: session.id(),
                    doing: state.doing.clone(),
                    checklist: state.checklist.clone(),
                    checklist_edits: state.checklist_edits,
                })
            })
            .collect()
    }

    /// Tells the clients that watch what Claude does.
    fn tell_activities(&self) {
        let message = ServerMessage::Activities(self.activities());
        for client in self
            .clients
            .values()
            .filter(|client| client.watches_activity)
        {
            let _ = client.sender.send(message.clone());
        }
    }

    /// The tabs as they go to `sessions.json`.
    fn saved_state(&self) -> SavedState {
        let sessions = self.sessions.iter().map(|session| {
            let state = session.state();
            SavedSession {
                id: session.id(),
                kind: session.kind(),
                cwd: state.cwd.display().to_string(),
                name: state.name.clone(),
                claude_session_id: state.claude_session_id.clone(),
                account: state.account.clone(),
            }
        });
        let groups = self.groups.clone().retain(|id| self.session(id).is_some());
        SavedState::new(sessions.collect(), self.layout.clone(), groups)
    }

    fn sessions_message(&self) -> ServerMessage {
        ServerMessage::Sessions(
            self.sessions
                .iter()
                .map(|session| session_info(session))
                .collect(),
        )
    }
}

fn session_info(session: &Session) -> SessionInfo {
    let state = session.state();
    let cwd = state.claude_cwd.as_ref().unwrap_or(&state.cwd);
    // The user's name wins, then the program's title, then the directory's
    // name.
    let title = state
        .name
        .clone()
        .or_else(|| state.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| {
            cwd.file_name()
                .unwrap_or(cwd.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
    SessionInfo {
        id: session.id(),
        kind: session.kind(),
        title,
        cwd: cwd.display().to_string(),
        exited: state.exited,
        claude_state: state.claude_state,
    }
}

struct Inner {
    config: DaemonConfig,
    /// Ruche's settings file for Claude Code, when it could be written.
    claude_settings: Option<PathBuf>,
    /// `ruche edit`, Claude Code's `$VISUAL` in Ruche's tabs.
    editor: Option<String>,
    state: Mutex<State>,
    stopping: AtomicBool,
    /// The sessions hung up by `stop`, kept until their processes are gone.
    stopped_sessions: Mutex<Vec<Arc<Session>>>,
}

/// How long a stopping daemon waits for its sessions' processes to end.
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// A running daemon. Dropping the handle does not stop it; `shutdown` does.
pub struct Daemon {
    inner: Arc<Inner>,
    accept_thread: JoinHandle<()>,
    /// Held for the daemon's whole life: it is what makes it the only one.
    _lock: File,
}

impl Daemon {
    /// Takes the state directory's lock, binds the socket and starts
    /// accepting clients. Fails with `AddrInUse` when a daemon already runs
    /// there.
    pub fn start(config: DaemonConfig) -> io::Result<Daemon> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&config.state_dir)?;
        let lock = acquire_lock(&config)?;
        // Holding the lock proves no daemon is alive here: a socket file left
        // behind is stale (crash, kill -9) and nobody listens on it.
        let socket_path = config.socket_path();
        match std::fs::remove_file(&socket_path) {
            Ok(()) => log("removed a stale socket"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&socket_path)?;
        log(format!("listening on {}", socket_path.display()));

        let claude_settings = std::env::current_exe()
            .and_then(|program| claude::write_settings(&config.state_dir, &program))
            .inspect_err(|error| log(format!("no hooks file, tabs will have no status: {error}")))
            .ok();
        // Claude Code cuts its `$VISUAL` at spaces: a path with one cannot be
        // in it.
        let editor = std::env::current_exe()
            .ok()
            .map(|program| program.display().to_string())
            .filter(|program| !program.contains(char::is_whitespace))
            .map(|program| format!("{program} edit"));
        let inner = Arc::new(Inner {
            config,
            claude_settings,
            editor,
            state: Mutex::new(State::default()),
            stopping: AtomicBool::new(false),
            stopped_sessions: Mutex::new(Vec::new()),
        });
        inner.restore();
        let ticker_inner = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("ticker".to_string())
            .spawn(move || tick_loop(&ticker_inner))?;
        let accept_inner = inner.clone();
        let accept_thread = std::thread::Builder::new()
            .name("accept".to_string())
            .spawn(move || accept_loop(&accept_inner, &listener))?;
        Ok(Daemon {
            inner,
            accept_thread,
            _lock: lock,
        })
    }

    pub fn config(&self) -> &DaemonConfig {
        &self.inner.config
    }

    /// Blocks until the daemon stops (a client asked for it) and its
    /// sessions' processes are gone.
    pub fn wait(self) {
        let _ = self.accept_thread.join();
        for session in self.inner.stopped_sessions.lock().unwrap().drain(..) {
            session.wait_until(STOP_TIMEOUT, |state| state.exited.is_some());
        }
    }

    /// Stops accepting, hangs up on every client, closes every session and
    /// removes the socket.
    pub fn shutdown(self) {
        self.inner.stop();
        self.wait();
    }
}

/// How long a starting daemon keeps trying to take the lock. A daemon that
/// just stopped can still be seen holding it for an instant: a child it (or
/// its host process) forked holds a copy of the descriptor until it execs.
const LOCK_PATIENCE: std::time::Duration = std::time::Duration::from_millis(300);

/// Takes the exclusive lock and records our pid in the lock file.
fn acquire_lock(config: &DaemonConfig) -> io::Result<File> {
    let mut lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(config.lock_path())?;
    let deadline = std::time::Instant::now() + LOCK_PATIENCE;
    // SAFETY: flock on a descriptor we own.
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::WouldBlock {
            return Err(error);
        }
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "a daemon is already running",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    lock.set_len(0)?;
    writeln!(lock, "{}", std::process::id())?;
    Ok(lock)
}

/// How often the daemon looks at what no event announces: the shells'
/// working directories, and what they run.
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

fn tick_loop(inner: &std::sync::Weak<Inner>) {
    loop {
        std::thread::sleep(TICK_INTERVAL);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let mut state = inner.state.lock().unwrap();
        if inner.stopping.load(Ordering::SeqCst) {
            return;
        }
        let mut moved = false;
        for session in &state.sessions {
            moved |= session.refresh_cwd();
        }
        if moved {
            inner.announce(&mut state);
        }
        let processes: Vec<_> = state
            .sessions
            .iter()
            .filter_map(|session| Some((session.id(), session.foreground_process()?)))
            .collect();
        if processes != state.processes {
            state.processes = processes;
            let message = ServerMessage::Processes(state.processes.clone());
            for client in state
                .clients
                .values()
                .filter(|client| client.watches_processes)
            {
                let _ = client.sender.send(message.clone());
            }
        }
    }
}

fn accept_loop(inner: &Arc<Inner>, listener: &UnixListener) {
    for stream in listener.incoming() {
        if inner.stopping.load(Ordering::SeqCst) {
            break;
        }
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                log(format!("accept failed: {error}"));
                continue;
            }
        };
        let client_inner = inner.clone();
        let spawned = std::thread::Builder::new()
            .name("client".to_string())
            .spawn(move || {
                if let Err(error) = serve_client(&client_inner, stream) {
                    log(format!("client error: {error}"));
                }
            });
        if let Err(error) = spawned {
            log(format!("cannot start a client thread: {error}"));
        }
    }
}

/// Reads the client's requests until it hangs up. Everything sent to the
/// client goes through a channel drained by a writer thread, so a slow client
/// never blocks a session.
fn serve_client(inner: &Arc<Inner>, stream: UnixStream) -> io::Result<()> {
    let (sender, receiver) = mpsc::channel::<ServerMessage>();
    let mut writer = stream.try_clone()?;
    std::thread::Builder::new()
        .name("client-writer".to_string())
        .spawn(move || {
            for message in receiver {
                if write_frame(&mut writer, &message).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(Shutdown::Both);
        })?;

    let id = {
        let mut state = inner.state.lock().unwrap();
        let id = state.next_client_id;
        state.next_client_id += 1;
        state.clients.insert(
            id,
            Client {
                sender: sender.clone(),
                stream: stream.try_clone()?,
                watches_processes: false,
                watches_activity: false,
            },
        );
        id
    };

    let mut reader = BufReader::new(stream);
    let result = loop {
        match read_frame::<_, ClientMessage>(&mut reader) {
            Ok(Some(message)) => inner.handle(id, &sender, message),
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    let mut state = inner.state.lock().unwrap();
    state.clients.remove(&id);
    state.edits.retain(|_, (waiter, _)| *waiter != id);
    for session in &state.sessions {
        session.detach(id);
    }
    drop(state);
    result
}

impl Inner {
    /// Stops the daemon: no new client, every client hung up, every session
    /// hung up, socket removed. `sessions.json` is left as it is. Safe to
    /// call more than once.
    fn stop(&self) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        let sessions = {
            let mut state = self.state.lock().unwrap();
            for client in state.clients.values() {
                let _ = client.stream.shutdown(Shutdown::Both);
            }
            std::mem::take(&mut state.sessions)
        };
        for session in &sessions {
            session.close();
        }
        *self.stopped_sessions.lock().unwrap() = sessions;
        // Wakes the accept loop so that it sees the flag, then the socket
        // can go.
        let _ = UnixStream::connect(self.config.socket_path());
        let _ = std::fs::remove_file(self.config.socket_path());
        log("stopped");
    }

    /// After any change to the tabs: saves them, then tells every client.
    fn announce(&self, state: &mut State) {
        self.persist(state);
        state.broadcast(&state.sessions_message());
    }

    /// Writes `sessions.json` if the tabs differ from what it holds.
    fn persist(&self, state: &mut State) {
        let json = state.saved_state().to_json();
        if json == state.saved_json {
            return;
        }
        match write_atomically(&self.config.sessions_path(), &json) {
            Ok(()) => state.saved_json = json,
            Err(error) => log(format!("cannot save the sessions: {error}")),
        }
    }

    fn handle(
        self: &Arc<Self>,
        client: ClientId,
        sender: &Sender<ServerMessage>,
        message: ClientMessage,
    ) {
        if let Err(message) = self.try_handle(client, sender, message) {
            let _ = sender.send(ServerMessage::Error { message });
        }
    }

    fn try_handle(
        self: &Arc<Self>,
        client: ClientId,
        sender: &Sender<ServerMessage>,
        message: ClientMessage,
    ) -> Result<(), String> {
        let session = |id: SessionId| {
            let found = self.state.lock().unwrap().session(id);
            found.ok_or_else(|| format!("no such session: {id}"))
        };
        match message {
            ClientMessage::List => {
                let _ = sender.send(self.state.lock().unwrap().sessions_message());
            }
            ClientMessage::Create {
                kind,
                cwd,
                cols,
                rows,
                account,
            } => {
                let id = self.create(kind, cwd, account, cols, rows)?;
                let _ = sender.send(ServerMessage::Created { id });
            }
            ClientMessage::Attach { id } => session(id)?.attach(client, sender.clone()),
            ClientMessage::Detach { id } => session(id)?.detach(client),
            ClientMessage::Input { id, bytes } => session(id)?
                .input(&bytes)
                .map_err(|error| format!("input failed: {error}"))?,
            ClientMessage::Resize {
                id,
                cols,
                rows,
                cell_width,
                cell_height,
            } => {
                if cols < 2 || rows < 1 {
                    return Err(format!("invalid size: {cols}x{rows}"));
                }
                session(id)?.resize(cols, rows, cell_width, cell_height)
            }
            ClientMessage::Scroll { id, delta } => session(id)?.scroll(delta),
            ClientMessage::ScrollToPrompt { id, prompt, later } => {
                let found = session(id)?.scroll_to_prompt(&prompt, later as usize);
                let _ = sender.send(ServerMessage::ScrolledToPrompt { id, found });
            }
            ClientMessage::Search { id, query } => {
                let matches = session(id)?.search(&query);
                let _ = sender.send(ServerMessage::Matches { id, matches });
            }
            ClientMessage::Rename { id, name } => {
                let session = session(id)?;
                session.state().name = name
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty());
                let mut state = self.state.lock().unwrap();
                self.announce(&mut state);
            }
            ClientMessage::Restart { id } => self.restart(id)?,
            ClientMessage::GetLayout => {
                let state = self.state.lock().unwrap();
                let _ = sender.send(ServerMessage::Groups(state.groups.clone()));
                let _ = sender.send(ServerMessage::Layout(state.layout.clone()));
            }
            ClientMessage::SetLayout { layout } => {
                let mut state = self.state.lock().unwrap();
                state.layout = layout;
                self.persist(&mut state);
            }
            ClientMessage::SetGroups { groups } => {
                let mut state = self.state.lock().unwrap();
                state.groups = groups;
                self.persist(&mut state);
            }
            ClientMessage::Hook {
                id,
                event,
                claude_session_id,
                message,
                cwd,
                config_dir,
                doing,
                checklist,
            } => {
                let session = session(id)?;
                let (conversation_changed, state_change, cwd_changed, activity_changed) = {
                    let mut session_state = session.state();
                    // Any hook can tell which conversation the tab holds; it
                    // changes when the user resumes another one or clears.
                    let conversation_changed = claude_session_id.is_some()
                        && session_state.claude_session_id != claude_session_id;
                    if conversation_changed {
                        session_state.claude_session_id = claude_session_id;
                    }
                    // Known while a Claude with these hooks runs: one started
                    // by hand afterwards has another conversation, unseen.
                    session_state.claude_config_dir = match event {
                        HookEvent::SessionEnd => None,
                        _ => config_dir
                            .map(PathBuf::from)
                            .or(session_state.claude_config_dir.take()),
                    };
                    let next = ClaudeState::after(session_state.claude_state, event);
                    let state_change = (next != session_state.claude_state).then_some(next);
                    session_state.claude_state = next;
                    let cwd_changed = match event {
                        HookEvent::SessionEnd => {
                            let had = session_state.claude_cwd.is_some();
                            session_state.forget_claude_cwd();
                            had
                        }
                        _ => session_state.report_claude_cwd(cwd.map(PathBuf::from)),
                    };
                    let before = (
                        session_state.doing.clone(),
                        session_state.checklist.clone(),
                        session_state.checklist_edits,
                    );
                    // Another conversation works through another checklist.
                    if conversation_changed {
                        session_state.checklist = None;
                        session_state.doing = None;
                    }
                    match event {
                        HookEvent::PreToolUse => session_state.doing = doing,
                        HookEvent::UserPromptSubmit | HookEvent::Stop | HookEvent::SessionEnd => {
                            session_state.doing = None
                        }
                        _ => {}
                    }
                    if let Some(checklist) = checklist {
                        session_state.checklist = Some(checklist);
                        session_state.checklist_edits += 1;
                    }
                    let activity_changed = before
                        != (
                            session_state.doing.clone(),
                            session_state.checklist.clone(),
                            session_state.checklist_edits,
                        );
                    (
                        conversation_changed,
                        state_change,
                        cwd_changed,
                        activity_changed,
                    )
                };
                let mut state = self.state.lock().unwrap();
                if let Some(next) = state_change {
                    state.broadcast(&ServerMessage::Status {
                        id,
                        state: next,
                        message,
                    });
                    self.announce(&mut state);
                } else if cwd_changed {
                    self.announce(&mut state);
                } else if conversation_changed {
                    self.persist(&mut state);
                }
                if activity_changed {
                    state.tell_activities();
                }
            }
            ClientMessage::GetPromptHistory { id } => {
                let session = session(id)?;
                let (config_dir, conversation) = {
                    let state = session.state();
                    (
                        state.claude_config_dir.clone(),
                        state.claude_session_id.clone(),
                    )
                };
                let prompts = match (config_dir, conversation) {
                    (Some(config_dir), Some(conversation)) => {
                        prompt_history::last_prompts(&config_dir, &conversation, PROMPT_COUNT)
                            .map_err(|error| format!("cannot read the history: {error}"))?
                    }
                    _ => return Err(NO_HOOKS.to_string()),
                };
                let _ = sender.send(ServerMessage::PromptHistory { id, prompts });
            }
            ClientMessage::Edit { id, path } => {
                let mut state = self.state.lock().unwrap();
                // The app is whoever else is connected.
                if state.clients.len() < 2 {
                    return Err("Ruche's window is not open".to_string());
                }
                let wanted = ServerMessage::EditWanted {
                    id,
                    path: path.clone(),
                };
                for (other, peer) in &state.clients {
                    if *other != client {
                        let _ = peer.sender.send(wanted.clone());
                    }
                }
                state.edits.insert(path, (client, sender.clone()));
            }
            ClientMessage::EditDone { path } => {
                let waiter = self.state.lock().unwrap().edits.remove(&path);
                if let Some((_, waiter)) = waiter {
                    let _ = waiter.send(ServerMessage::EditDone { path });
                }
            }
            ClientMessage::GetVersion => {
                let _ = sender.send(ServerMessage::Version(protocol::VERSION));
            }
            ClientMessage::WatchActivity => {
                let mut state = self.state.lock().unwrap();
                if let Some(client) = state.clients.get_mut(&client) {
                    client.watches_activity = true;
                }
                let _ = sender.send(ServerMessage::Activities(state.activities()));
            }
            ClientMessage::WatchProcesses => {
                let mut state = self.state.lock().unwrap();
                if let Some(client) = state.clients.get_mut(&client) {
                    client.watches_processes = true;
                }
                // As of the last look; the next one tells what changed since.
                let _ = sender.send(ServerMessage::Processes(state.processes.clone()));
            }
            ClientMessage::Shutdown => {
                log("a client asked to stop everything");
                self.stop();
            }
            ClientMessage::Reorder { ids } => {
                let mut state = self.state.lock().unwrap();
                let rank = |session: &Arc<Session>| {
                    ids.iter()
                        .position(|id| *id == session.id())
                        .unwrap_or(usize::MAX)
                };
                // Stable: sessions not listed stay in order, after the others.
                state.sessions.sort_by_key(rank);
                self.announce(&mut state);
            }
            ClientMessage::Clear { id } => session(id)?
                .clear()
                .map_err(|error| format!("clear failed: {error}"))?,
            ClientMessage::AddDir { id, path } => {
                let session = session(id)?;
                if session.kind() != SessionKind::Claude || session.foreground_process().is_none() {
                    return Err(format!("Claude is not running in session {id}"));
                }
                // A line break would submit early, an escape would be a key.
                if path.chars().any(char::is_control) {
                    return Err(format!("unusable directory: {path:?}"));
                }
                session
                    .input(format!("/add-dir {path}\r").as_bytes())
                    .map_err(|error| format!("input failed: {error}"))?;
            }
            ClientMessage::Close { id, force } => {
                let session = session(id)?;
                if !force && let Some(process) = session.foreground_process() {
                    let _ = sender.send(ServerMessage::Busy { id, process });
                    return Ok(());
                }
                let mut state = self.state.lock().unwrap();
                state.sessions.retain(|session| session.id() != id);
                self.announce(&mut state);
                drop(state);
                session.close();
                log(format!("session {id} closed"));
            }
        }
        Ok(())
    }

    fn create(
        self: &Arc<Self>,
        kind: SessionKind,
        cwd: Option<String>,
        account: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<SessionId, String> {
        if cols < 2 || rows < 1 {
            return Err(format!("invalid size: {cols}x{rows}"));
        }
        let cwd = cwd.map(|cwd| PathBuf::from(expand_tilde(&cwd, &paths::home_dir())));
        // The lock is held across the spawn so that ids and tab order agree.
        let mut state = self.state.lock().unwrap();
        state.next_session_id += 1;
        let id = state.next_session_id;
        let session = self.spawn_session(
            id,
            kind,
            cwd,
            (cols, rows),
            Conversation {
                account,
                ..Conversation::default()
            },
        )?;
        state.sessions.push(Arc::new(session));
        self.announce(&mut state);
        Ok(id)
    }

    /// Recreates the tabs saved in `sessions.json`. Runs once, on a daemon
    /// that has no session yet: after a reboot, or after the previous daemon
    /// was stopped. The processes are new; ids, order, names and directories
    /// are the saved ones, and Claude tabs resume their conversation: those on
    /// screen at once, the others one second apart, as a dozen starting
    /// together would bog the machine down.
    fn restore(self: &Arc<Self>) {
        let path = self.config.sessions_path();
        let saved = match SavedState::load(&path) {
            Ok(saved) => saved,
            Err(error) => {
                // Kept aside for inspection: the next change would overwrite it.
                let aside = path.with_extension("json.unreadable");
                log(format!(
                    "cannot read {}: {error}; moved to {}",
                    path.display(),
                    aside.display()
                ));
                let _ = std::fs::rename(&path, &aside);
                return;
            }
        };
        let mut state = self.state.lock().unwrap();
        state.layout = saved.layout;
        state.groups = saved.groups;
        let mut next_delay = 0;
        for saved in saved.sessions {
            state.next_session_id = state.next_session_id.max(saved.id);
            // A directory that is gone falls back to the default one.
            let cwd = Some(PathBuf::from(&saved.cwd)).filter(|cwd| cwd.is_dir());
            let on_screen = state
                .layout
                .as_ref()
                .is_some_and(|layout| layout.root.contains(saved.id));
            let mut delay = 0;
            if saved.kind == SessionKind::Claude && !on_screen {
                delay = next_delay;
                next_delay += 1;
            }
            let conversation = Conversation {
                account: saved.account,
                resume: saved.claude_session_id,
                delay,
            };
            let spawned = self.spawn_session(saved.id, saved.kind, cwd, (80, 24), conversation);
            match spawned {
                Ok(session) => {
                    session.state().name = saved.name;
                    state.sessions.push(Arc::new(session));
                }
                Err(error) => log(format!("session {} not restored: {error}", saved.id)),
            }
        }
        if !state.sessions.is_empty() {
            log(format!("restored {} session(s)", state.sessions.len()));
        }
        self.persist(&mut state);
    }

    /// Runs the session's command again in the same tab: same id, kind,
    /// directory, name, size and place in the list.
    fn restart(self: &Arc<Self>, id: SessionId) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let index = state
            .sessions
            .iter()
            .position(|session| session.id() == id)
            .ok_or_else(|| format!("no such session: {id}"))?;
        let old = state.sessions[index].clone();
        let (name, size, cwd, conversation) = {
            let old_state = old.state();
            if old_state.exited.is_none() {
                return Err(format!("session {id} is still running"));
            }
            (
                old_state.name.clone(),
                old_state.size,
                old_state.cwd.clone(),
                Conversation {
                    account: old_state.account.clone(),
                    resume: old_state.claude_session_id.clone(),
                    delay: 0,
                },
            )
        };
        let session = self.spawn_session(
            id,
            old.kind(),
            Some(cwd),
            (size.num_cols, size.num_lines),
            conversation,
        )?;
        session.state().name = name;
        state.sessions[index] = Arc::new(session);
        self.announce(&mut state);
        Ok(())
    }

    /// Starts a session's process from the current settings. `cwd` defaults
    /// to `new_tab.cwd`.
    fn spawn_session(
        self: &Arc<Self>,
        id: SessionId,
        kind: SessionKind,
        cwd: Option<PathBuf>,
        (cols, rows): (u16, u16),
        conversation: Conversation,
    ) -> Result<Session, String> {
        let settings = Settings::load_from(&self.config.settings_path);
        let cwd = cwd.unwrap_or_else(|| PathBuf::from(&settings.new_tab.cwd));
        let hooks = self
            .claude_settings
            .as_deref()
            .filter(|_| settings.new_tab.status_hooks);
        let editor = self.editor.as_deref();
        let (program, args) = command_line(&settings, kind, &conversation, hooks, editor);
        let options = SessionOptions {
            program,
            args,
            cwd: cwd.clone(),
            env: HashMap::from([
                ("RUCHE_SESSION_ID".to_string(), id.to_string()),
                // So that `ruche hook` finds this daemon and no other.
                (
                    "RUCHE_STATE_DIR".to_string(),
                    self.config.state_dir.display().to_string(),
                ),
                ("TERM".to_string(), "xterm-256color".to_string()),
                ("COLORTERM".to_string(), "truecolor".to_string()),
            ]),
            cols,
            rows,
            scrollback_lines: settings.terminal.scrollback_lines,
        };
        // The session outlives this call; it must not keep the daemon alive.
        let weak = Arc::downgrade(self);
        let session = Session::spawn(id, kind, options, move |event| {
            if let Some(inner) = weak.upgrade() {
                inner.on_session_event(id, event);
            }
        })
        .map_err(|error| format!("cannot start the session: {error}"))?;
        {
            let mut state = session.state();
            state.claude_session_id = conversation.resume;
            state.account = conversation.account;
        }
        log(format!(
            "session {id} started ({kind:?}, pid {}, {})",
            session.pid(),
            cwd.display()
        ));
        Ok(session)
    }

    /// Called from the session's reader thread.
    fn on_session_event(&self, id: SessionId, event: SessionEvent) {
        let mut state = self.state.lock().unwrap();
        let Some(session) = state.session(id) else {
            return;
        };
        if let SessionEvent::Exited(status) = event {
            // A restart may already have put a new process under this id.
            if session.state().exited.is_none() {
                return;
            }
            log(format!("session {id} exited ({status:?})"));
            state.broadcast(&ServerMessage::Exited { id, status });
            // A session that ends by itself (`exit`, ctrl-d, whatever the
            // code) takes its tab with it. One killed by a signal stays,
            // shown as exited, to be read, restarted or closed.
            if status.is_some() {
                state.sessions.retain(|session| session.id() != id);
            }
        }
        self.announce(&mut state);
    }
}

/// Why a tab's last prompts are out of reach: no Claude with Ruche's hooks runs
/// there.
const NO_HOOKS: &str = "Ruche does not know this conversation: Claude was started \
     here without Ruche's hooks, by hand for instance.";

/// What a Claude tab talks to.
#[derive(Debug, Clone, Default)]
struct Conversation {
    /// One of the `new_tab.accounts`, or the usual command.
    account: Option<String>,
    /// The conversation to pick up again.
    resume: Option<String>,
    /// Seconds to wait before starting the command.
    delay: u32,
}

/// The program and arguments of a new session: a login interactive shell,
/// which for a Claude session runs its account's command and ends with it, so
/// that the tab closes. The shell stays when the command fails, or when the
/// account is gone, for what it printed to stay readable. The command resumes
/// the conversation when there is one, and is given Ruche's `hooks` settings
/// file when there is one, and `editor` as its `$VISUAL`. When the account is
/// no longer in the settings, the tab says so rather than start another one:
/// it keeps its conversation for when the account is back.
fn command_line(
    settings: &Settings,
    kind: SessionKind,
    conversation: &Conversation,
    hooks: Option<&Path>,
    editor: Option<&str>,
) -> (String, Vec<String>) {
    let shell = &settings.terminal.shell.program;
    let mut args = vec!["-l".to_string(), "-i".to_string()];
    if kind == SessionKind::Claude {
        let command = match settings.new_tab.command_of(conversation.account.as_deref()) {
            Some(command) => {
                let mut command = command.to_string();
                if let Some(resume) = &conversation.resume {
                    command.push_str(" --resume ");
                    command.push_str(&shell_quote(resume));
                }
                if let Some(hooks) = hooks {
                    command.push_str(" --settings ");
                    command.push_str(&shell_quote(&hooks.display().to_string()));
                }
                // For ctrl-g, which opens the prompt in it. Set for this
                // command alone, after the shell's own startup files.
                let command = match editor {
                    Some(editor) => format!("VISUAL={} {command}", shell_quote(editor)),
                    None => command,
                };
                format!("{command} || exec {} -l -i", shell_quote(shell))
            }
            None => {
                let account = conversation.account.as_deref().unwrap_or_default();
                let message =
                    format!("Ruche: the settings have no account “{account}” (new_tab.accounts)");
                format!(
                    "echo {}; exec {} -l -i",
                    shell_quote(&message),
                    shell_quote(shell)
                )
            }
        };
        // In a shell of its own, deaf to ctrl-c: one pressed while waiting
        // would end the tab's shell, and the tab with it.
        let wait = match conversation.delay {
            0 => String::new(),
            delay => format!("/bin/sh -c 'trap \"\" INT; sleep {delay}'; "),
        };
        args.push("-c".to_string());
        args.push(format!("{wait}{command}"));
    }
    (shell.clone(), args)
}

/// `ruche daemon`: runs until killed. Returns the process exit code.
pub fn run() -> u8 {
    let config = DaemonConfig::from_env();
    if let Err(error) = std::fs::create_dir_all(&config.state_dir)
        .and_then(|()| super::log::redirect_stdio(&config.log_path()))
    {
        eprintln!(
            "ruche: cannot open {}: {error}",
            config.log_path().display()
        );
    }
    match Daemon::start(config) {
        Ok(daemon) => {
            daemon.wait();
            0
        }
        // Losing the race to another daemon is not a failure: the caller
        // only wants one to be there.
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            log("another daemon is already running, leaving");
            0
        }
        Err(error) => {
            log(format!("cannot start: {error}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        let mut settings = Settings::default();
        settings.terminal.shell.program = "/bin/zsh".to_string();
        settings.new_tab.command = "claude".to_string();
        settings.new_tab.accounts = vec![crate::settings::Account {
            name: "work".to_string(),
            command: "claude-work".to_string(),
            folders: Vec::new(),
        }];
        let line = |kind, account: Option<&str>, resume: Option<&str>, hooks| {
            let conversation = Conversation {
                account: account.map(str::to_string),
                resume: resume.map(str::to_string),
                delay: 0,
            };
            command_line(&settings, kind, &conversation, hooks, None)
        };
        assert_eq!(
            line(SessionKind::Shell, None, Some("ignored"), None),
            (
                "/bin/zsh".to_string(),
                vec!["-l".to_string(), "-i".to_string()]
            )
        );
        let (program, args) = line(SessionKind::Claude, None, None, None);
        assert_eq!(program, "/bin/zsh");
        assert_eq!(args, ["-l", "-i", "-c", "claude || exec '/bin/zsh' -l -i"]);
        let (_, args) = line(SessionKind::Claude, None, Some("abc-123"), None);
        assert_eq!(
            args[3],
            "claude --resume 'abc-123' || exec '/bin/zsh' -l -i"
        );
        let hooks = Path::new("/state dir/claude-settings.json");
        let (_, args) = line(
            SessionKind::Claude,
            Some("work"),
            Some("abc-123"),
            Some(hooks),
        );
        assert_eq!(
            args[3],
            "claude-work --resume 'abc-123' --settings '/state dir/claude-settings.json' || exec '/bin/zsh' -l -i"
        );
        // An account that is gone is not replaced by another.
        let (_, args) = line(
            SessionKind::Claude,
            Some("gone"),
            Some("abc-123"),
            Some(hooks),
        );
        assert!(args[3].starts_with("echo 'Ruche: "), "{}", args[3]);
        assert!(args[3].ends_with("; exec '/bin/zsh' -l -i"));
        assert!(!args[3].contains("claude"), "{}", args[3]);
        let delayed = Conversation {
            delay: 3,
            ..Conversation::default()
        };
        let (_, args) = command_line(&settings, SessionKind::Claude, &delayed, None, None);
        assert_eq!(
            args[3],
            "/bin/sh -c 'trap \"\" INT; sleep 3'; claude || exec '/bin/zsh' -l -i"
        );
        // Claude gets Ruche as its editor; a plain shell gets none of this.
        let plain = Conversation::default();
        let editor = Some("/Ruche.app/ruche edit");
        let (_, args) = command_line(&settings, SessionKind::Claude, &plain, None, editor);
        assert_eq!(
            args[3],
            "VISUAL='/Ruche.app/ruche edit' claude || exec '/bin/zsh' -l -i"
        );
        let (_, args) = command_line(&settings, SessionKind::Shell, &plain, Some(hooks), editor);
        assert_eq!(args, ["-l", "-i"]);
        let (_, args) = line(SessionKind::Shell, None, None, Some(hooks));
        assert_eq!(args, ["-l", "-i"]);
    }
}
