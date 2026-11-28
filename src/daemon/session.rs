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
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, Options, Pty, Shell};
use alacritty_terminal::vte::ansi::Processor;

pub use crate::protocol::SessionId;

/// How long the reader waits for the child's exit status after the PTY
/// reached end of file.
const REAP_TIMEOUT: Duration = Duration::from_secs(2);

/// Collects the events `Term` emits while it parses; the reader thread drains
/// them right after each `advance`.
#[derive(Clone, Default)]
pub struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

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
    pub size: WindowSize,
    /// `None` while the child runs; then its exit code, itself `None` when it
    /// was killed by a signal or could not be reaped.
    pub exited: Option<Option<i32>>,
    /// Bumped on every change, so that waiters can tell something happened.
    pub generation: u64,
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
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    pty: Mutex<Pty>,
}

pub struct Session {
    id: SessionId,
    pid: u32,
    shared: Arc<Shared>,
    writer: File,
}

impl Session {
    /// Starts the child on a new PTY and the thread that reads it.
    pub fn spawn(id: SessionId, options: SessionOptions) -> io::Result<Session> {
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
            Config { scrolling_history: options.scrollback_lines, ..Config::default() },
            &TermSize { cols: options.cols as usize, rows: options.rows as usize },
            listener.clone(),
        );
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                term,
                processor: Processor::new(),
                title: None,
                size,
                exited: None,
                generation: 0,
            }),
            changed: Condvar::new(),
            pty: Mutex::new(pty),
        });

        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name(format!("session-{id}-reader"))
            .spawn(move || read_loop(&thread_shared, &listener, reader, reply_writer))?;

        Ok(Session { id, pid, shared, writer })
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Process id of the child, which is also its process group id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap()
    }

    /// Sends bytes to the child, as if typed.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.writer).write_all(bytes)
    }

    /// Resizes the PTY and the grid. Cell sizes are in pixels.
    pub fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let size = WindowSize { num_cols: cols, num_lines: rows, cell_width, cell_height };
        let mut state = self.state();
        state.term.resize(TermSize { cols: cols as usize, rows: rows as usize });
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
            state = self.shared.changed.wait_timeout(state, remaining).unwrap().0;
        }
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
        state.generation += 1;
        drop(guard);
        shared.changed.notify_all();
        if !replies.is_empty() {
            let _ = writer.write_all(&replies);
        }
    }

    let status = reap(shared);
    let mut state = shared.state.lock().unwrap();
    state.exited = Some(status);
    state.generation += 1;
    drop(state);
    shared.changed.notify_all();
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
        Session::spawn(1, options).unwrap()
    }

    #[test]
    fn output_lands_in_the_grid_and_exit_code_is_tracked() {
        let session = sh("printf 'hello\\r\\nworld'; exit 3");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let state = session.state();
        assert_eq!(state.exited, Some(Some(3)));
        assert!(state.text().starts_with("hello\nworld\n"), "{:?}", state.text());
    }

    #[test]
    fn cwd_env_and_size_reach_the_child() {
        let session = sh("pwd -P; echo $RUCHE_TEST; stty size");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let text = session.state().text();
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        assert!(text.contains(cwd.to_str().unwrap().trim_end_matches('/')), "{text:?}");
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
    fn terminal_queries_are_answered() {
        // The cursor position report comes back on the child's stdin.
        let session = sh("stty raw -echo; printf 'ab\\033[6n'; dd bs=1 count=6 2>/dev/null | od -c");
        assert!(session.wait_until(TIMEOUT, |state| state.exited.is_some()));
        let text = session.state().text();
        assert!(text.contains("033   [   1   ;   3   R"), "{text:?}");
    }
}
