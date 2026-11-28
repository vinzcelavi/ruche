//! The client side of the daemon's socket.

use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::daemon::DaemonConfig;
use crate::protocol::{ClientMessage, ServerMessage, read_frame, write_frame};

/// First pause between two connection attempts; doubles up to `MAX_BACKOFF`.
const INITIAL_BACKOFF: Duration = Duration::from_millis(10);
const MAX_BACKOFF: Duration = Duration::from_millis(200);

pub struct Connection {
    pub reader: ConnectionReader,
    pub writer: ConnectionWriter,
}

pub struct ConnectionReader(BufReader<UnixStream>);

pub struct ConnectionWriter(UnixStream);

impl ConnectionReader {
    /// Blocks for the next message; `Ok(None)` when the daemon hung up.
    pub fn recv(&mut self) -> io::Result<Option<ServerMessage>> {
        read_frame(&mut self.0)
    }
}

/// Dropping the writer hangs up: the reader side then sees the end of the
/// stream, and so does the daemon.
impl Drop for ConnectionWriter {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

impl ConnectionWriter {
    pub fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        write_frame(&mut self.0, message)
    }
}

impl Connection {
    pub fn connect(socket_path: &Path) -> io::Result<Connection> {
        let stream = UnixStream::connect(socket_path)?;
        Ok(Connection {
            reader: ConnectionReader(BufReader::new(stream.try_clone()?)),
            writer: ConnectionWriter(stream),
        })
    }

    /// Connects to the daemon of `config`'s state directory, starting
    /// `program daemon` first when nothing answers on the socket. Retries with
    /// a growing pause until `timeout`.
    pub fn connect_or_start(
        program: &Path,
        config: &DaemonConfig,
        timeout: Duration,
    ) -> io::Result<Connection> {
        let socket_path = config.socket_path();
        if let Ok(connection) = Connection::connect(&socket_path) {
            return Ok(connection);
        }
        spawn_daemon(program, config)?;
        let deadline = Instant::now() + timeout;
        let mut backoff = INITIAL_BACKOFF;
        loop {
            match Connection::connect(&socket_path) {
                Ok(connection) => return Ok(connection),
                Err(error) if Instant::now() >= deadline => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("the daemon did not come up: {error}"),
                    ));
                }
                Err(_) => {}
            }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }

    pub fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        self.writer.send(message)
    }

    /// Blocks for the next message; `Ok(None)` when the daemon hung up.
    pub fn recv(&mut self) -> io::Result<Option<ServerMessage>> {
        self.reader.recv()
    }

    /// The underlying stream, to set timeouts or shut it down.
    pub fn stream(&self) -> &UnixStream {
        &self.writer.0
    }
}

/// Starts `program daemon` detached from this process: own session, no
/// stdio (the daemon opens its log itself), so it survives the app.
pub fn spawn_daemon(program: &Path, config: &DaemonConfig) -> io::Result<()> {
    let mut command = Command::new(program);
    command
        .arg("daemon")
        .env("RUCHE_STATE_DIR", &config.state_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(config_dir) = config.settings_path.parent() {
        command.env("RUCHE_CONFIG_DIR", config_dir);
    }
    // SAFETY: setsid is async-signal-safe and touches nothing shared.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot start {}: {error}", program.display()),
        )
    })?;
    // The daemon usually outlives us; if it ends first, this collects it so
    // that no zombie is left under our name.
    let _ = std::thread::Builder::new()
        .name("daemon-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}
