//! The daemon's socket server: one instance per state directory, any number
//! of clients.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::log::log;
use crate::paths;
use crate::protocol::{ClientMessage, ServerMessage, read_frame, write_frame};
use crate::settings::Settings;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Holds the socket, the lock, the log and the saved sessions.
    pub state_dir: PathBuf,
    pub settings_path: PathBuf,
}

impl DaemonConfig {
    pub fn from_env() -> DaemonConfig {
        DaemonConfig { state_dir: paths::state_dir(), settings_path: Settings::default_path() }
    }

    pub fn socket_path(&self) -> PathBuf {
        self.state_dir.join("daemon.sock")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.state_dir.join("daemon.lock")
    }

    pub fn log_path(&self) -> PathBuf {
        self.state_dir.join("daemon.log")
    }
}

type ClientId = u64;

#[derive(Default)]
struct State {
    /// Each client's stream, kept to hang up on it when the daemon stops.
    clients: HashMap<ClientId, UnixStream>,
    next_client_id: ClientId,
}

struct Inner {
    config: DaemonConfig,
    state: Mutex<State>,
    stopping: AtomicBool,
}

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

        let inner = Arc::new(Inner {
            config,
            state: Mutex::new(State::default()),
            stopping: AtomicBool::new(false),
        });
        let accept_inner = inner.clone();
        let accept_thread = std::thread::Builder::new()
            .name("accept".to_string())
            .spawn(move || accept_loop(&accept_inner, &listener))?;
        Ok(Daemon { inner, accept_thread, _lock: lock })
    }

    pub fn config(&self) -> &DaemonConfig {
        &self.inner.config
    }

    /// Blocks until the daemon stops.
    pub fn wait(self) {
        let _ = self.accept_thread.join();
    }

    /// Stops accepting, hangs up on every client and removes the socket.
    pub fn shutdown(self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        // Wakes the accept loop so that it sees the flag.
        let _ = UnixStream::connect(self.inner.config.socket_path());
        let _ = self.accept_thread.join();
        for stream in self.inner.state.lock().unwrap().clients.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let _ = std::fs::remove_file(self.inner.config.socket_path());
        log("stopped");
    }
}

fn acquire_lock(config: &DaemonConfig) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(config.lock_path())?;
    // SAFETY: flock on a descriptor we own.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return Err(if error.kind() == io::ErrorKind::WouldBlock {
            io::Error::new(io::ErrorKind::AddrInUse, "a daemon is already running")
        } else {
            error
        });
    }
    Ok(lock)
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
        state.clients.insert(id, stream.try_clone()?);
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
    inner.state.lock().unwrap().clients.remove(&id);
    result
}

impl Inner {
    fn handle(&self, _client: ClientId, sender: &Sender<ServerMessage>, message: ClientMessage) {
        let reply = match message {
            ClientMessage::List => ServerMessage::Sessions(Vec::new()),
            other => ServerMessage::Error { message: format!("not implemented: {other:?}") },
        };
        let _ = sender.send(reply);
    }
}

/// `ruche daemon`: runs until killed. Returns the process exit code.
pub fn run() -> u8 {
    let config = DaemonConfig::from_env();
    if let Err(error) = std::fs::create_dir_all(&config.state_dir)
        .and_then(|()| super::log::redirect_stdio(&config.log_path()))
    {
        eprintln!("ruche: cannot open {}: {error}", config.log_path().display());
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
