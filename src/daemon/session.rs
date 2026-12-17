//! One session: a PTY, its child process and the `Term` its output feeds.
//!
//! The daemon reads the PTY itself (no alacritty `EventLoop`): a reader thread
//! pushes the bytes through the `vte` processor into the `Term`, under the
//! session's lock.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, Term, TermDamage};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, Options, Pty, Shell};
use alacritty_terminal::vte::ansi::{ClearMode, Handler, Processor};

use super::screen;
use crate::prompt_search::{self, Needle};
pub use crate::protocol::SessionId;
use crate::protocol::{ClaudeState, HistoryPoint, Match, ServerMessage, SessionKind};

/// Identifies a subscriber; the server uses its client ids.
pub type SubscriberId = u64;

/// How long a closed session gets to exit after SIGHUP before SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(2);

/// How long the reader waits for the child's exit status after the PTY
/// reached end of file.
const REAP_TIMEOUT: Duration = Duration::from_secs(2);

/// How many matches a search tells at most.
pub const MAX_MATCHES: usize = 10_000;

/// How many rows are left above a prompt that was scrolled to.
const ROWS_ABOVE_PROMPT: usize = 2;

/// Changes are gathered for this long before an `Update` goes out, which
/// caps the rate at one frame per interval.
const COALESCE_INTERVAL: Duration = Duration::from_millis(8);

/// Collects the events `Term` emits while it parses; the reader thread drains
/// them right after each `advance`.
#[derive(Clone, Default)]
pub struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

/// What the session reports to its owner, from the reader thread and with no
/// lock held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    TitleChanged,
    Exited(Option<i32>),
}

type EventSink = Box<dyn Fn(SessionEvent) + Send + Sync>;

/// What to run and where.
#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Added to the daemon's environment.
    pub env: HashMap<String, String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback_lines: usize,
}

/// Grid size handed to `Term`.
struct TermSize {
    cols: usize,
    rows: usize,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Everything guarded by the session's lock.
pub struct State {
    pub term: Term<Listener>,
    processor: Processor,
    /// Title set by the program (OSC 0/2), if any.
    pub title: Option<String>,
    /// Name given by the user; wins over `title`.
    pub name: Option<String>,
    /// The shell's working directory, as last observed.
    pub cwd: PathBuf,
    /// Claude Code's own session id, once its hooks reported it.
    pub claude_session_id: Option<String>,
    /// The Claude Code account the session was started with, if not the usual
    /// one.
    pub account: Option<String>,
    /// Claude Code's configuration directory, while a Claude with Ruche's
    /// hooks runs in the tab.
    pub claude_config_dir: Option<PathBuf>,
    /// Claude's working directory, as last known: from its hooks, which
    /// follow Claude's `cd`s, or from its process, which follows Claude into a
    /// worktree when its hooks do not tell; whichever moved last. Shown in the
    /// tab, while `cwd` stays the directory to resume the conversation from.
    pub claude_cwd: Option<PathBuf>,
    /// The directory Claude's hooks last reported: told again, it is no news.
    hook_cwd: Option<PathBuf>,
    /// The directory of the terminal's foreground process, Claude, at the last
    /// look.
    foreground_cwd: Option<PathBuf>,
    /// What Claude is doing here, as told by its hooks.
    pub claude_state: Option<ClaudeState>,
    /// What Claude is about to do, while it works: "Run the tests".
    pub doing: Option<String>,
    /// The Markdown checklist Claude last edited in this conversation, and
    /// how many times it did.
    pub checklist: Option<String>,
    pub checklist_edits: u32,
    pub size: WindowSize,
    /// `None` while the child runs; then its exit code, itself `None` when it
    /// was killed by a signal or could not be reaped.
    pub exited: Option<Option<i32>>,
    /// Bumped on every change, so that waiters can tell something happened.
    pub generation: u64,
    /// Clients attached to this session.
    subscribers: Vec<(SubscriberId, Sender<ServerMessage>)>,
}

impl State {
    /// The visible screen as text, one line per row, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        let mut text = String::new();
        for row in 0..self.term.screen_lines() as i32 {
            let line = &grid[Line(row - offset)];
            let mut content: String = (0..self.term.columns())
                .map(|column| line[Column(column)].c)
                .collect();
            content.truncate(content.trim_end().len());
            text.push_str(&content);
            text.push('\n');
        }
        text
    }

    /// A hook reported where Claude is. Returns whether the tab's directory
    /// moved.
    pub fn report_claude_cwd(&mut self, cwd: Option<PathBuf>) -> bool {
        // Once Claude went into a worktree, its hooks keep telling where it
        // started.
        if cwd.is_none() || cwd == self.hook_cwd {
            return false;
        }
        self.hook_cwd = cwd.clone();
        let moved = self.claude_cwd != cwd;
        self.claude_cwd = cwd;
        moved
    }

    /// Claude is gone: the tab shows the shell's directory again.
    pub fn forget_claude_cwd(&mut self) {
        self.claude_cwd = None;
        self.hook_cwd = None;
        self.foreground_cwd = None;
    }
}

struct Shared {
    id: SessionId,
    pid: u32,
    state: Mutex<State>,
    changed: Condvar,
    pty: Mutex<Pty>,
    on_event: EventSink,
}

pub struct Session {
    kind: SessionKind,
    shared: Arc<Shared>,
    writer: File,
}

impl Session {
    /// Starts the child on a new PTY and the thread that reads it.
    pub fn spawn(
        id: SessionId,
        kind: SessionKind,
        options: SessionOptions,
        on_event: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> io::Result<Session> {
        let cwd = options.cwd.clone();
        let size = WindowSize {
            num_cols: options.cols,
            num_lines: options.rows,
            cell_width: 0,
            cell_height: 0,
        };
        let pty = tty::new(
            &Options {
                shell: Some(Shell::new(options.program, options.args)),
                working_directory: Some(options.cwd),
                drain_on_exit: false,
                env: options.env,
            },
            size,
            id,
        )?;
        // `tty::new` leaves the master non-blocking for alacritty's event
        // loop; the reader thread wants plain blocking reads.
        set_blocking(pty.file())?;
        let reader = pty.file().try_clone()?;
        let writer = pty.file().try_clone()?;
        let reply_writer = pty.file().try_clone()?;
        let pid = pty.child().id();

        let listener = Listener::default();
        let term = Term::new(
            Config {
                scrolling_history: options.scrollback_lines,
                ..Config::default()
            },
            &TermSize {
                cols: options.cols as usize,
                rows: options.rows as usize,
            },
            listener.clone(),
        );
        let shared = Arc::new(Shared {
            id,
            pid,
            on_event: Box::new(on_event),
            state: Mutex::new(State {
                term,
                processor: Processor::new(),
                title: None,
                name: None,
                cwd,
                claude_session_id: None,
                account: None,
                claude_config_dir: None,
                claude_cwd: None,
                hook_cwd: None,
                foreground_cwd: None,
                claude_state: None,
                doing: None,
                checklist: None,
                checklist_edits: 0,
                size,
                exited: None,
                generation: 0,
                subscribers: Vec::new(),
            }),
            changed: Condvar::new(),
            pty: Mutex::new(pty),
        });

        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name(format!("session-{id}-reader"))
            .spawn(move || read_loop(&thread_shared, &listener, reader, reply_writer))?;
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name(format!("session-{id}-updates"))
            .spawn(move || update_loop(&thread_shared))?;

        Ok(Session {
            kind,
            shared,
            writer,
        })
    }

    pub fn id(&self) -> SessionId {
        self.shared.id
    }

    /// Process id of the child, which is also its process group id.
    pub fn pid(&self) -> u32 {
        self.shared.pid
    }

    pub fn kind(&self) -> SessionKind {
        self.kind
    }

    /// Asks the system for the shell's current working directory and, while
    /// a Claude with Ruche's hooks runs, for Claude's own: it goes into a
    /// worktree without its hooks telling. Returns whether either changed.
    pub fn refresh_cwd(&self) -> bool {
        let foreground = self.foreground_group();
        let mut state = self.state();
        if state.exited.is_some() {
            return false;
        }
        let mut changed = false;
        if let Some(cwd) = process_cwd(self.pid())
            && cwd != state.cwd
        {
            state.cwd = cwd;
            changed = true;
        }
        if state.claude_cwd.is_some() {
            let seen = foreground.and_then(|group| process_cwd(group as u32));
            if seen.is_some() && seen != state.foreground_cwd {
                state.foreground_cwd = seen.clone();
                changed |= state.claude_cwd != seen;
                state.claude_cwd = seen;
            }
        }
        changed
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap()
    }

    /// Sends bytes to the child, as if typed.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.writer).write_all(bytes)
    }

    /// Typed input: like `write`, and the viewport jumps back to the bottom.
    pub fn input(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        if state.term.grid().display_offset() != 0 {
            state.term.scroll_display(Scroll::Bottom);
            state.generation += 1;
            drop(state);
            self.shared.changed.notify_all();
        } else {
            drop(state);
        }
        self.write(bytes)
    }

    /// Moves the viewport by `delta` lines, positive towards the history.
    pub fn scroll(&self, delta: i32) {
        let mut state = self.state();
        state.term.scroll_display(Scroll::Delta(delta));
        state.generation += 1;
        drop(state);
        self.shared.changed.notify_all();
    }

    /// Moves the viewport to a prompt of Claude Code's history: the last one
    /// that reads like `prompt`, `later` of them left out. Returns whether it
    /// was there.
    pub fn scroll_to_prompt(&self, prompt: &str, later: usize) -> bool {
        let mut state = self.state();
        let term = &state.term;
        let history = term.grid().history_size();
        let lines = (0..history + term.screen_lines())
            .map(|row| screen::line(term, row as i32 - history as i32));
        let found = prompt_search::find(&Needle::new(prompt), lines);
        let Some(row) = found.iter().rev().nth(later) else {
            return false;
        };
        let offset = (history + ROWS_ABOVE_PROMPT)
            .saturating_sub(*row)
            .min(history);
        let delta = offset as i32 - term.grid().display_offset() as i32;
        state.term.scroll_display(Scroll::Delta(delta));
        state.generation += 1;
        drop(state);
        self.shared.changed.notify_all();
        true
    }

    /// Where `query` is, in the history and on the screen: as plain text,
    /// whatever its case. Only the last `MAX_MATCHES`, from the top.
    pub fn search(&self, query: &str) -> Vec<Match> {
        if query.is_empty() {
            return Vec::new();
        }
        // Only a text far too long is refused: it is nowhere.
        let Ok(mut regex) = RegexSearch::new(&literal(query)) else {
            return Vec::new();
        };
        let state = self.state();
        let term = &state.term;
        let top = Point::new(term.topmost_line(), Column(0));
        let bottom = Point::new(term.bottommost_line(), term.last_column());
        let point = |point: &Point| HistoryPoint {
            row: (point.line - top.line).0 as u32,
            column: point.column.0 as u16,
        };
        let mut matches: Vec<Match> =
            RegexIter::new(bottom, top, Direction::Left, term, &mut regex)
                .take(MAX_MATCHES)
                .map(|found| Match {
                    start: point(found.start()),
                    end: point(found.end()),
                })
                .collect();
        matches.reverse();
        matches
    }

    /// Empties the screen and the scrollback, then sends a form feed so that
    /// the shell redraws its prompt at the top.
    pub fn clear(&self) -> io::Result<()> {
        let mut state = self.state();
        state.term.clear_screen(ClearMode::All);
        state.term.clear_screen(ClearMode::Saved);
        state.generation += 1;
        drop(state);
        self.shared.changed.notify_all();
        self.write(b"\x0c")
    }

    /// Sends the whole screen to `sender`, then every later change until
    /// `detach`.
    pub fn attach(&self, subscriber: SubscriberId, sender: Sender<ServerMessage>) {
        let mut state = self.state();
        let frame = screen::frame(&state.term, None);
        let _ = sender.send(ServerMessage::Snapshot {
            id: self.id(),
            frame,
        });
        state.subscribers.retain(|(id, _)| *id != subscriber);
        state.subscribers.push((subscriber, sender));
    }

    pub fn detach(&self, subscriber: SubscriberId) {
        self.state().subscribers.retain(|(id, _)| *id != subscriber);
    }

    /// The name of the process in the foreground of the terminal, when it is
    /// not the session's own shell: what the user would lose by closing.
    pub fn foreground_process(&self) -> Option<String> {
        if self.state().exited.is_some() {
            return None;
        }
        let group = self.foreground_group()?;
        let mut name = [0u8; 256];
        // SAFETY: proc_name writes at most `name.len()` bytes.
        let len = unsafe { libc::proc_name(group, name.as_mut_ptr().cast(), name.len() as u32) };
        let name = String::from_utf8_lossy(&name[..len.max(0) as usize]).into_owned();
        Some(if name.is_empty() {
            format!("process {group}")
        } else {
            name
        })
    }

    /// The process group in the foreground of the terminal, when it is not
    /// the session's own shell.
    fn foreground_group(&self) -> Option<libc::pid_t> {
        // SAFETY: tcgetpgrp only reads from a descriptor we own.
        let group = unsafe { libc::tcgetpgrp(self.writer.as_raw_fd()) };
        (group > 0 && group as u32 != self.pid()).then_some(group)
    }

    /// Hangs up the session's process group; whatever survives the grace
    /// period is killed.
    pub fn close(&self) {
        if !self.shared.signal_group(libc::SIGHUP) {
            return;
        }
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("session-{}-killer", self.id()))
            .spawn(move || {
                let deadline = Instant::now() + KILL_GRACE;
                let mut state = shared.state.lock().unwrap();
                while state.exited.is_none() {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    state = shared.changed.wait_timeout(state, remaining).unwrap().0;
                }
                drop(state);
                shared.signal_group(libc::SIGKILL);
            });
        if spawned.is_err() {
            self.shared.signal_group(libc::SIGKILL);
        }
    }

    /// Resizes the PTY and the grid. Cell sizes are in pixels.
    pub fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let size = WindowSize {
            num_cols: cols,
            num_lines: rows,
            cell_width,
            cell_height,
        };
        let mut state = self.state();
        state.term.resize(TermSize {
            cols: cols as usize,
            rows: rows as usize,
        });
        state.size = size;
        state.generation += 1;
        self.shared.pty.lock().unwrap().on_resize(size);
        drop(state);
        self.shared.changed.notify_all();
    }

    /// Blocks until `condition` holds or `timeout` elapses; returns whether it
    /// held.
    pub fn wait_until(&self, timeout: Duration, condition: impl Fn(&State) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state();
        loop {
            if condition(&state) {
                return true;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .shared
                .changed
                .wait_timeout(state, remaining)
                .unwrap()
                .0;
        }
    }
}

impl Shared {
    /// Signals the child's process group, unless the child was already reaped
    /// (its pid could belong to someone else by now). Returns whether the
    /// signal was sent.
    fn signal_group(&self, signal: libc::c_int) -> bool {
        let state = self.state.lock().unwrap();
        if state.exited.is_some() {
            return false;
        }
        // SAFETY: plain kill(2); the child leads its own process group.
        unsafe { libc::kill(-(self.pid as libc::pid_t), signal) };
        true
    }
}

/// The regular expression of a text as it is, whatever its case.
fn literal(text: &str) -> String {
    let mut regex = String::from("(?i)");
    for c in text.chars() {
        // `\<` and `\>` are not the characters.
        if c.is_ascii_punctuation() && !matches!(c, '<' | '>') {
            regex.push('\\');
        }
        regex.push(c);
    }
    regex
}

/// The working directory of a process, from the kernel's process table.
fn process_cwd(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: proc_pidinfo fills at most `size` bytes of `info`, which is
    // plain data; the path it holds is NUL-terminated on success.
    unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        if written != size {
            return None;
        }
        let path = std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast());
        (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
    }
}

fn set_blocking(file: &File) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: plain fcntl calls on a descriptor we own.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL, 0);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn read_loop(shared: &Shared, listener: &Listener, mut reader: File, mut writer: File) {
    let mut buffer = vec![0u8; 0x10000];
    loop {
        let count = match reader.read(&mut buffer) {
            // End of file, or EIO once the child side is closed.
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };

        let mut guard = shared.state.lock().unwrap();
        let state = &mut *guard;
        state.processor.advance(&mut state.term, &buffer[..count]);
        // Answers the terminal owes the program (device attributes, cursor
        // position reports…).
        let mut replies = Vec::new();
        let old_title = state.title.clone();
        for event in std::mem::take(&mut *listener.0.lock().unwrap()) {
            match event {
                Event::Title(title) => state.title = Some(title),
                Event::ResetTitle => state.title = None,
                Event::PtyWrite(text) => replies.extend_from_slice(text.as_bytes()),
                Event::TextAreaSizeRequest(format) => {
                    replies.extend_from_slice(format(state.size).as_bytes())
                }
                _ => {}
            }
        }
        let title_changed = state.title != old_title;
        state.generation += 1;
        drop(guard);
        shared.changed.notify_all();
        if !replies.is_empty() {
            let _ = writer.write_all(&replies);
        }
        if title_changed {
            (shared.on_event)(SessionEvent::TitleChanged);
        }
    }

    let status = reap(shared);
    let mut state = shared.state.lock().unwrap();
    state.exited = Some(status);
    state.claude_state = None;
    state.doing = None;
    state.forget_claude_cwd();
    state.generation += 1;
    drop(state);
    shared.changed.notify_all();
    (shared.on_event)(SessionEvent::Exited(status));
}

/// Sends `Update` frames to the subscribers: wakes on a change, lets more
/// changes pile up for `COALESCE_INTERVAL`, then sends the damaged rows once.
fn update_loop(shared: &Shared) {
    let mut seen_generation = 0;
    let mut state = shared.state.lock().unwrap();
    loop {
        // A synchronized update (mode 2026) holds the program's output back
        // until it ends or times out; nobody but us notices the timeout.
        let sync_deadline = state.processor.sync_timeout().sync_timeout();
        if state.generation == seen_generation {
            if state.exited.is_some() {
                return;
            }
            state = match sync_deadline
                .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            {
                Some(remaining) if remaining.is_zero() => {
                    let state_ref = &mut *state;
                    state_ref.processor.stop_sync(&mut state_ref.term);
                    state_ref.generation += 1;
                    shared.changed.notify_all();
                    state
                }
                Some(remaining) => shared.changed.wait_timeout(state, remaining).unwrap().0,
                None => shared.changed.wait(state).unwrap(),
            };
            continue;
        }

        drop(state);
        std::thread::sleep(COALESCE_INTERVAL);
        state = shared.state.lock().unwrap();
        seen_generation = state.generation;
        if state.subscribers.is_empty() {
            // Damage keeps accumulating; whoever attaches gets a snapshot.
            continue;
        }
        let rows: Option<Vec<usize>> = match state.term.damage() {
            TermDamage::Full => None,
            TermDamage::Partial(damage) => Some(damage.map(|bounds| bounds.line).collect()),
        };
        state.term.reset_damage();
        let frame = screen::frame(&state.term, rows.as_deref());
        let message = ServerMessage::Update {
            id: shared.id,
            frame,
        };
        state
            .subscribers
            .retain(|(_, sender)| sender.send(message.clone()).is_ok());
    }
}

/// Waits for the child's exit status once its PTY is closed.
fn reap(shared: &Shared) -> Option<i32> {
    let deadline = Instant::now() + REAP_TIMEOUT;
    loop {
        if let Some(ChildEvent::Exited(status)) = shared.pty.lock().unwrap().next_child_event() {
            return status.and_then(|status| status.code());
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn sh(script: &str) -> Session {
        let options = SessionOptions {
            program: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script.to_string()],
            cwd: std::env::temp_dir(),
            env: HashMap::from([("RUCHE_TEST".to_string(), "from-env".to_string())]),
            cols: 80,
            rows: 24,
            scrollback_lines: 1000,
        };
        Session::spawn(1, SessionKind::Shell, options, |_| {}).unwrap()
    }

    #[test]
    fn output_lands_in_the_grid_and_exit_code_is_tracked() {
        let session = sh("printf 'hello\\r\\nworld'; exit 3");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let state = session.state();
        assert_eq!(state.exited, Some(Some(3)));
        assert!(
            state.text().starts_with("hello\nworld\n"),
            "{:?}",
            state.text()
        );
    }

    #[test]
    fn cwd_env_and_size_reach_the_child() {
        let session = sh("pwd -P; echo $RUCHE_TEST; stty size");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let text = session.state().text();
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        assert!(
            text.contains(cwd.to_str().unwrap().trim_end_matches('/')),
            "{text:?}"
        );
        assert!(text.contains("from-env"), "{text:?}");
        assert!(text.contains("24 80"), "{text:?}");
    }

    #[test]
    fn input_is_echoed_and_title_is_tracked() {
        let session = sh("printf '\\033]2;my title\\007'; cat");
        assert!(session.wait_until(TIMEOUT, |state| state.title.as_deref() == Some("my title")));
        session.write(b"ping\n").unwrap();
        // Once from the tty's echo, once from cat.
        assert!(session.wait_until(TIMEOUT, |state| state.text().matches("ping").count() == 2));
        assert_eq!(session.state().exited, None);
        // ctrl-d ends cat.
        session.write(&[4]).unwrap();
        assert!(session.wait_until(TIMEOUT, |state| state.exited == Some(Some(0))));
    }

    #[test]
    fn resize_reaches_the_child() {
        let session = sh("read line; stty size");
        session.resize(100, 30, 8, 16);
        session.write(b"\n").unwrap();
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("30 100")));
        assert_eq!(session.state().term.columns(), 100);
    }

    #[test]
    fn close_hangs_up_the_process_group() {
        let session = sh("sleep 600 & sleep 600");
        let pid = session.pid() as libc::pid_t;
        assert!(session.wait_until(Duration::from_millis(200), |state| state.exited.is_none()));
        session.close();
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        // Nobody is left in the group, background job included.
        let deadline = Instant::now() + TIMEOUT;
        while unsafe { libc::kill(-pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "the process group survived");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn attach_sends_a_snapshot_and_scroll_moves_the_viewport() {
        let session = sh("i=1; while [ $i -le 40 ]; do echo line$i; i=$((i+1)); done; cat");
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("line40")));
        session.scroll(5);
        assert_eq!(session.state().term.grid().display_offset(), 5);
        let (sender, receiver) = std::sync::mpsc::channel();
        session.attach(9, sender);
        let Ok(ServerMessage::Snapshot { id: 1, frame }) = receiver.try_recv() else {
            panic!("no snapshot");
        };
        assert_eq!((frame.rows, frame.display_offset), (24, 5));
        assert_eq!(frame.lines.len(), 24);
        // Typing snaps the viewport back.
        session.input(b"x").unwrap();
        assert_eq!(session.state().term.grid().display_offset(), 0);
    }

    /// Attaches and keeps a `Screen` in step with the frames received.
    struct Viewer {
        receiver: std::sync::mpsc::Receiver<ServerMessage>,
        screen: crate::screen::Screen,
        updates: usize,
        /// Largest number of rows carried by one update.
        widest_update: usize,
    }

    impl Viewer {
        fn attach(session: &Session) -> Viewer {
            let (sender, receiver) = std::sync::mpsc::channel();
            session.attach(1, sender);
            let mut viewer = Viewer {
                receiver,
                screen: Default::default(),
                updates: 0,
                widest_update: 0,
            };
            viewer.pump(Duration::ZERO);
            viewer
        }

        /// Applies everything received within `quiet` of the last frame.
        fn pump(&mut self, quiet: Duration) {
            while let Ok(message) = self.receiver.recv_timeout(quiet) {
                match message {
                    ServerMessage::Snapshot { frame, .. } => self.screen.apply(frame),
                    ServerMessage::Update { frame, .. } => {
                        self.updates += 1;
                        self.widest_update = self.widest_update.max(frame.lines.len());
                        self.screen.apply(frame);
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }

        fn pump_until(&mut self, condition: impl Fn(&crate::screen::Screen) -> bool) {
            let deadline = Instant::now() + TIMEOUT;
            while !condition(&self.screen) {
                assert!(
                    Instant::now() < deadline,
                    "screen never matched:\n{}",
                    self.screen.text()
                );
                self.pump(Duration::from_millis(20));
            }
        }
    }

    #[test]
    fn updates_carry_only_damaged_rows() {
        let session = sh("stty -echo; printf 'ready\\n'; cat");
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("ready")));
        let mut viewer = Viewer::attach(&session);
        assert!(viewer.screen.text().starts_with("ready\n"));
        viewer.pump(Duration::from_millis(50));
        viewer.updates = 0;
        viewer.widest_update = 0;

        session.write(b"typed\n").unwrap();
        viewer.pump_until(|screen| screen.text().starts_with("ready\ntyped\n"));
        assert!(viewer.updates >= 1);
        assert!(
            viewer.widest_update <= 3,
            "{} rows in one update",
            viewer.widest_update
        );
        assert_eq!(
            viewer
                .screen
                .cursor
                .map(|cursor| (cursor.row, cursor.column)),
            Some((2, 0))
        );
    }

    #[test]
    fn updates_are_coalesced_and_converge_on_the_real_screen() {
        let session = sh(
            "read go; i=1; while [ $i -le 3000 ]; do echo \"line $i of many\"; i=$((i+1)); done; echo done; cat",
        );
        let mut viewer = Viewer::attach(&session);
        session.write(b"\n").unwrap();
        viewer.pump_until(|screen| screen.text().contains("\ndone\n"));
        viewer.pump(Duration::from_millis(100));
        // 3000 lines scrolled by; far fewer frames were sent.
        assert!(viewer.updates < 600, "{} updates", viewer.updates);

        // Applying the updates gives the same screen as a fresh snapshot.
        let (sender, receiver) = std::sync::mpsc::channel();
        session.attach(2, sender);
        let Ok(ServerMessage::Snapshot { frame, .. }) = receiver.try_recv() else {
            panic!("no snapshot");
        };
        let mut fresh = crate::screen::Screen::default();
        fresh.apply(frame);
        assert_eq!(viewer.screen, fresh);

        // Scrolling and resizing reach the viewer too.
        session.scroll(10);
        viewer.pump_until(|screen| screen.display_offset == 10);
        assert!(
            viewer.screen.text().contains("line 2980 of many"),
            "{}",
            viewer.screen.text()
        );
        session.scroll(-10);
        session.resize(40, 10, 8, 16);
        viewer.pump_until(|screen| {
            (screen.cols, screen.rows) == (40, 10) && screen.lines.len() == 10
        });
    }

    #[test]
    fn unfinished_synchronized_update_is_released_on_timeout() {
        let session = sh("printf 'before\\n\\033[?2026hheld back'; cat");
        let mut viewer = Viewer::attach(&session);
        viewer.pump_until(|screen| screen.text().contains("before"));
        // Nothing else comes from the program; the timeout alone frees it.
        viewer.pump_until(|screen| screen.text().contains("held back"));
    }

    #[test]
    fn clear_empties_screen_and_scrollback() {
        let session = sh(
            "i=1; while [ $i -le 60 ]; do echo row$i; i=$((i+1)); done; stty raw -echo; dd bs=1 count=1 2>/dev/null | od -c",
        );
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("row60")));
        assert!(session.state().term.grid().history_size() > 0);
        session.clear().unwrap();
        let state = session.state();
        assert_eq!(state.term.grid().history_size(), 0);
        assert!(!state.text().contains("row"), "{:?}", state.text());
        drop(state);
        // The program got the form feed.
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("\\f")));
    }

    #[test]
    fn foreground_process_is_whatever_the_shell_runs() {
        let options = SessionOptions {
            program: "/bin/sh".to_string(),
            args: vec!["-i".to_string()],
            cwd: std::env::temp_dir(),
            env: HashMap::new(),
            cols: 80,
            rows: 24,
            scrollback_lines: 100,
        };
        let session = Session::spawn(1, SessionKind::Shell, options, |_| {}).unwrap();
        session.write(b"echo ready\n").unwrap();
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("\nready")));
        // At the prompt, only the shell is there.
        assert_eq!(session.foreground_process(), None);

        session.write(b"sleep 600\n").unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while session.foreground_process().as_deref() != Some("sleep") {
            assert!(
                Instant::now() < deadline,
                "{:?}",
                session.foreground_process()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // ctrl-c gives the terminal back to the shell.
        session.write(&[3]).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while session.foreground_process().is_some() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        session.close();
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        assert_eq!(session.foreground_process(), None);
    }

    #[test]
    fn the_shell_working_directory_is_followed() {
        let session = sh("cd /usr/share && echo moved && cat");
        let start = std::env::temp_dir();
        assert_eq!(session.state().cwd, start);
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("moved")));
        assert!(session.refresh_cwd());
        assert_eq!(session.state().cwd, PathBuf::from("/usr/share"));
        // Nothing moved since.
        assert!(!session.refresh_cwd());
    }

    #[test]
    fn claude_is_followed_into_a_worktree_its_hooks_do_not_tell() {
        // An interactive shell: what it runs gets the terminal's foreground,
        // as Claude does in its tab.
        let options = SessionOptions {
            program: "/bin/sh".to_string(),
            args: vec!["-i".to_string()],
            cwd: std::env::temp_dir(),
            env: HashMap::new(),
            cols: 80,
            rows: 24,
            scrollback_lines: 100,
        };
        let session = Session::spawn(1, SessionKind::Claude, options, |_| {}).unwrap();
        session.write(b"echo ready\n").unwrap();
        assert!(session.wait_until(TIMEOUT, |state| state.text().contains("\nready")));
        let start = Some(std::env::temp_dir());
        assert!(session.state().report_claude_cwd(start.clone()));

        // The stand-in for Claude moves on its own, as into a worktree.
        session
            .write(b"sh -c 'cd /usr/share && exec sleep 600'\n")
            .unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while session.foreground_process().as_deref() != Some("sleep") {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(session.refresh_cwd());
        let share = Some(PathBuf::from("/usr/share"));
        assert_eq!(session.state().claude_cwd, share);
        assert_ne!(Some(&session.state().cwd), share.as_ref());

        // Its hooks telling the start again is no news; another directory is.
        assert!(!session.state().report_claude_cwd(start));
        assert_eq!(session.state().claude_cwd, share);
        let elsewhere = Some(PathBuf::from("/tmp/elsewhere"));
        assert!(session.state().report_claude_cwd(elsewhere.clone()));
        session.refresh_cwd();
        assert_eq!(session.state().claude_cwd, elsewhere);

        // Without Claude's hooks, what the shell runs leaves the tab alone.
        session.state().forget_claude_cwd();
        session.refresh_cwd();
        assert_eq!(session.state().claude_cwd, None);
        session.close();
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
    }

    #[test]
    fn terminal_queries_are_answered() {
        // The cursor position report comes back on the child's stdin.
        let session =
            sh("stty raw -echo; printf 'ab\\033[6n'; dd bs=1 count=6 2>/dev/null | od -c");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let text = session.state().text();
        assert!(text.contains("033   [   1   ;   3   R"), "{text:?}");
    }
}
