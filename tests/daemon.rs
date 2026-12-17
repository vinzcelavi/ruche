//! The daemon, driven through its socket like the app does. Nothing here
//! starts the real `claude`.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ruche::client::Connection;
use ruche::daemon::{Daemon, DaemonConfig};
use ruche::protocol::{
    ClaudeState, ClientMessage, Frame, HookEvent, ServerMessage, SessionId, SessionKind,
};
use ruche::screen::Screen;

/// A fresh state directory under `target/tmp`, short enough for a socket path.
fn config(name: &str) -> DaemonConfig {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("d-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    DaemonConfig {
        settings_path: dir.join("settings.json"),
        state_dir: dir,
    }
}

/// Connects and waits for the daemon to answer once: from then on the client
/// is registered and misses no broadcast.
fn connect(config: &DaemonConfig) -> Connection {
    let mut connection = Connection::connect(&config.socket_path()).unwrap();
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    connection.send(&ClientMessage::List).unwrap();
    assert!(matches!(
        connection.recv().unwrap(),
        Some(ServerMessage::Sessions(_))
    ));
    connection
}

/// Starts a daemon whose sessions use `/bin/sh` and, for the Claude kind, run
/// `command` in place of the real `claude`.
fn start(name: &str, command: &str) -> (Daemon, DaemonConfig) {
    let config = config(name);
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": command, "status_hooks": false },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    (Daemon::start(config.clone()).unwrap(), config)
}

/// A command standing in for Claude that prints `words` then its arguments,
/// and keeps running as Claude does until it is quit.
fn printing(words: &str) -> String {
    format!("sh -c 'echo {words} \"$@\"; cat' sh")
}

/// Receives until `pick` returns something; panics on timeout or hang-up.
fn recv_until<T>(
    connection: &mut Connection,
    mut pick: impl FnMut(ServerMessage) -> Option<T>,
) -> T {
    loop {
        let message = connection
            .recv()
            .expect("timed out")
            .expect("the daemon hung up");
        if let Some(picked) = pick(message) {
            return picked;
        }
    }
}

fn create(connection: &mut Connection, kind: SessionKind) -> SessionId {
    connection
        .send(&ClientMessage::Create {
            kind,
            cwd: None,
            cols: 80,
            rows: 24,
            account: None,
        })
        .unwrap();
    recv_until(connection, |message| match message {
        ServerMessage::Created { id } => Some(id),
        ServerMessage::Error { message } => panic!("{message}"),
        _ => None,
    })
}

fn frame_text(frame: &Frame) -> String {
    let mut text = String::new();
    for (_, line) in &frame.lines {
        text.extend(line.cells.iter().map(|cell| cell.c));
        text.push('\n');
    }
    text
}

/// Attaches again and again until the snapshot contains `needle`.
fn snapshot_containing(connection: &mut Connection, id: SessionId, needle: &str) -> Frame {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        connection.send(&ClientMessage::Attach { id }).unwrap();
        let frame = recv_until(connection, |message| match message {
            ServerMessage::Snapshot { id: from, frame } if from == id => Some(frame),
            _ => None,
        });
        if frame_text(&frame).contains(needle) {
            return frame;
        }
        assert!(
            Instant::now() < deadline,
            "never saw {needle:?} in:\n{}",
            frame_text(&frame)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A client attached to one session, mirroring its screen from the frames.
struct Viewer {
    connection: Connection,
    id: SessionId,
    screen: Screen,
    snapshots: usize,
    updates: usize,
}

impl Viewer {
    fn attach(config: &DaemonConfig, id: SessionId) -> Viewer {
        let mut connection = connect(config);
        connection.send(&ClientMessage::Attach { id }).unwrap();
        let mut viewer = Viewer {
            connection,
            id,
            screen: Screen::default(),
            snapshots: 0,
            updates: 0,
        };
        viewer.wait_for(|viewer| viewer.snapshots == 1);
        viewer
    }

    fn send(&mut self, message: ClientMessage) {
        self.connection.send(&message).unwrap();
    }

    fn type_text(&mut self, text: &str) {
        self.send(ClientMessage::Input {
            id: self.id,
            bytes: text.as_bytes().to_vec(),
        });
    }

    /// Applies incoming frames until `done` holds.
    fn wait_for(&mut self, done: impl Fn(&Viewer) -> bool) {
        while !done(self) {
            match self.connection.recv() {
                Ok(Some(ServerMessage::Snapshot { id, frame })) if id == self.id => {
                    self.snapshots += 1;
                    self.screen.apply(frame);
                }
                Ok(Some(ServerMessage::Update { id, frame })) if id == self.id => {
                    self.updates += 1;
                    self.screen.apply(frame);
                }
                Ok(Some(ServerMessage::Error { message })) => panic!("{message}"),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the daemon hung up"),
                Err(error) => panic!("timed out ({error}); screen:\n{}", self.screen.text()),
            }
        }
    }

    fn wait_for_text(&mut self, needle: &str) {
        self.wait_for(|viewer| viewer.screen.text().contains(needle));
    }

    /// Asserts that nothing arrives for a little while.
    fn expect_silence(&mut self) {
        self.connection
            .stream()
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        match self.connection.recv() {
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            other => panic!("expected silence, got {other:?}"),
        }
        self.connection
            .stream()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
}

fn process_exists(pid: i32) -> bool {
    // SAFETY: signal 0 only probes.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn input_is_echoed_then_the_shell_stays_and_sees_resizes() {
    let (daemon, config) = start("input", "echo fake claude started; cat; false");
    let id = create(&mut connect(&config), SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    viewer.wait_for_text("fake claude started");

    // Input reaches the command: the tty echoes it and cat repeats it.
    viewer.type_text("ping pong\n");
    viewer.wait_for(|viewer| viewer.screen.text().matches("ping pong").count() == 2);

    // ctrl-d ends the command, which fails: the shell takes over in the same
    // session, for what it printed to stay readable.
    viewer.type_text("\u{4}");
    viewer.type_text("echo shell-$((6*7))\n");
    viewer.wait_for_text("shell-42");

    viewer.send(ClientMessage::Resize {
        id,
        cols: 100,
        rows: 30,
        cell_width: 8,
        cell_height: 17,
    });
    viewer.wait_for(|viewer| (viewer.screen.cols, viewer.screen.rows) == (100, 30));
    viewer.type_text("stty size\n");
    viewer.wait_for_text("30 100");
    daemon.shutdown();
}

#[test]
fn close_ends_the_process() {
    let (daemon, config) = start("close", "echo pid=$$.; cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let frame = snapshot_containing(&mut connection, id, "pid=");
    let text = frame_text(&frame);
    let pid: i32 = text
        .split("pid=")
        .nth(1)
        .unwrap()
        .split('.')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(process_exists(pid));

    connection
        .send(&ClientMessage::Close { id, force: true })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_exists(pid) {
        assert!(
            Instant::now() < deadline,
            "process {pid} survived the close"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    daemon.shutdown();
}

#[test]
fn detach_then_reattach_shows_the_same_screen() {
    let (daemon, config) = start("reattach", "echo first; cat");
    let id = create(&mut connect(&config), SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    viewer.wait_for_text("first");
    viewer.type_text("second\n");
    viewer.wait_for(|viewer| viewer.screen.text().matches("second").count() == 2);

    // A second client attaching now gets the very same screen in one frame.
    let other = Viewer::attach(&config, id);
    assert_eq!(other.screen, viewer.screen);
    drop(other);

    // Detached, the viewer hears nothing while the session moves on.
    viewer.send(ClientMessage::Detach { id });
    let mut typist = connect(&config);
    typist
        .send(&ClientMessage::Input {
            id,
            bytes: b"while detached\n".to_vec(),
        })
        .unwrap();
    viewer.expect_silence();

    // Reattaching catches up with a snapshot.
    viewer.send(ClientMessage::Attach { id });
    viewer.wait_for(|viewer| viewer.snapshots == 2);
    assert_eq!(viewer.screen.text().matches("while detached").count(), 2);
    assert!(viewer.screen.text().contains("first"));

    // A client that disconnects is forgotten; the session keeps running.
    drop(viewer);
    let mut later = Viewer::attach(&config, id);
    later.type_text("still here\n");
    later.wait_for(|viewer| viewer.screen.text().matches("still here").count() == 2);
    daemon.shutdown();
}

#[test]
fn exit_is_reported_to_every_client_and_closes_the_tab() {
    let (daemon, config) = start("exit", "echo started; cat");
    let mut observer = connect(&config);
    let id = create(&mut connect(&config), SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    viewer.wait_for_text("started");
    // ctrl-d ends the command as /exit ends Claude: no shell is left behind.
    viewer.type_text("\u{4}");
    let status = recv_until(&mut observer, |message| match message {
        ServerMessage::Exited { id: exited, status } if exited == id => Some(status),
        _ => None,
    });
    assert_eq!(status, Some(0));
    // The tab goes with its process.
    recv_until(&mut observer, |message| match message {
        ServerMessage::Sessions(sessions) if sessions.is_empty() => Some(()),
        _ => None,
    });
    daemon.shutdown();
}

#[test]
fn create_snapshot_and_close() {
    let (daemon, config) = start("create", "printf 'hello from the fake command\\n'; cat");
    let mut connection = connect(&config);
    let mut observer = connect(&config);

    let id = create(&mut connection, SessionKind::Claude);
    // Every client hears about the new session.
    let sessions = recv_until(&mut observer, |message| match message {
        ServerMessage::Sessions(sessions) if !sessions.is_empty() => Some(sessions),
        _ => None,
    });
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        (sessions[0].id, sessions[0].kind),
        (id, SessionKind::Claude)
    );
    assert_eq!(sessions[0].cwd, config.state_dir.display().to_string());
    assert_eq!(sessions[0].exited, None);

    let frame = snapshot_containing(&mut connection, id, "hello from the fake command");
    assert_eq!((frame.cols, frame.rows), (80, 24));

    connection
        .send(&ClientMessage::Close { id, force: true })
        .unwrap();
    recv_until(&mut observer, |message| match message {
        ServerMessage::Sessions(sessions) if sessions.is_empty() => Some(()),
        _ => None,
    });
    connection.send(&ClientMessage::Attach { id }).unwrap();
    let error = recv_until(&mut connection, |message| match message {
        ServerMessage::Error { message } => Some(message),
        _ => None,
    });
    assert!(error.contains("no such session"), "{error}");
    daemon.shutdown();
}

#[test]
fn clients_connect_and_list() {
    let config = config("list");
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut first = connect(&config);
    let mut second = connect(&config);
    for connection in [&mut first, &mut second] {
        connection.send(&ClientMessage::List).unwrap();
        assert_eq!(
            connection.recv().unwrap(),
            Some(ServerMessage::Sessions(Vec::new()))
        );
    }
    daemon.shutdown();
    assert_eq!(first.recv().unwrap(), None);
    assert!(!config.socket_path().exists());
}

#[test]
fn only_one_daemon_per_state_dir() {
    let config = config("single");
    let daemon = Daemon::start(config.clone()).unwrap();
    let error = Daemon::start(config.clone())
        .err()
        .expect("second start must fail");
    assert_eq!(error.kind(), ErrorKind::AddrInUse);
    // The loser left the winner's socket alone.
    connect(&config).send(&ClientMessage::List).unwrap();
    daemon.shutdown();
    // The lock is free again. Another test forking a child at this very
    // moment can hold a copy of the lock's descriptor until its exec, hence
    // the short retry.
    let deadline = Instant::now() + Duration::from_secs(2);
    let restarted = loop {
        match Daemon::start(config.clone()) {
            Ok(daemon) => break daemon,
            Err(error) if Instant::now() < deadline => {
                assert_eq!(error.kind(), ErrorKind::AddrInUse);
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("the lock was never released: {error}"),
        }
    };
    restarted.shutdown();
}

#[test]
fn stale_socket_is_replaced() {
    let config = config("stale");
    // A socket file nobody listens on, as left by a killed daemon.
    drop(std::os::unix::net::UnixListener::bind(config.socket_path()).unwrap());
    assert!(config.socket_path().exists());

    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    connection.send(&ClientMessage::List).unwrap();
    assert_eq!(
        connection.recv().unwrap(),
        Some(ServerMessage::Sessions(Vec::new()))
    );
    daemon.shutdown();
}

#[test]
fn daemon_binary_listens_and_logs() {
    let config = config("binary");
    let spawn = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_ruche"))
            .arg("daemon")
            .env("RUCHE_STATE_DIR", &config.state_dir)
            .env("RUCHE_CONFIG_DIR", &config.state_dir)
            .spawn()
            .unwrap()
    };
    let mut child = spawn();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Connection::connect(&config.socket_path()).is_err() {
        assert!(Instant::now() < deadline, "the daemon never listened");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut connection = connect(&config);
    connection.send(&ClientMessage::List).unwrap();
    assert_eq!(
        connection.recv().unwrap(),
        Some(ServerMessage::Sessions(Vec::new()))
    );

    // A second daemon notices the first one and leaves quietly.
    assert!(spawn().wait().unwrap().success());

    child.kill().unwrap();
    child.wait().unwrap();
    let log = std::fs::read_to_string(config.log_path()).unwrap();
    assert!(log.contains("listening on"), "{log}");
    assert!(log.contains("already running"), "{log}");
}

fn daemon_pid(config: &DaemonConfig) -> i32 {
    std::fs::read_to_string(config.lock_path())
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn the_app_starts_the_daemon_when_nothing_answers() {
    let config = config("autostart");
    let program = std::path::Path::new(env!("CARGO_BIN_EXE_ruche"));
    let timeout = Duration::from_secs(5);

    let mut first = Connection::connect_or_start(program, &config, timeout).unwrap();
    first.send(&ClientMessage::List).unwrap();
    assert_eq!(
        first.recv().unwrap(),
        Some(ServerMessage::Sessions(Vec::new()))
    );
    let pid = daemon_pid(&config);
    assert_ne!(pid, std::process::id() as i32);

    // The daemon is there now: a second client just connects to it.
    let mut second = Connection::connect_or_start(program, &config, timeout).unwrap();
    second.send(&ClientMessage::List).unwrap();
    assert!(second.recv().unwrap().is_some());
    assert_eq!(daemon_pid(&config), pid);

    // It runs in its own session, detached from us.
    assert_eq!(unsafe { libc::getsid(pid) }, pid);

    unsafe { libc::kill(pid, libc::SIGTERM) };
    assert_eq!(first.recv().unwrap(), None);
}

#[test]
fn a_daemon_that_never_comes_up_is_an_error() {
    let config = config("no-daemon");
    let timeout = Duration::from_millis(300);
    let missing = std::path::Path::new("/nonexistent/ruche");
    assert!(Connection::connect_or_start(missing, &config, timeout).is_err());

    // A program that starts but never listens: we give up after the timeout.
    let started = Instant::now();
    let silent = std::path::Path::new("/usr/bin/true");
    let Err(error) = Connection::connect_or_start(silent, &config, timeout) else {
        panic!("connected to nothing");
    };
    assert!(error.to_string().contains("did not come up"), "{error}");
    assert!(started.elapsed() >= timeout);
}

#[test]
fn close_without_force_spares_a_busy_session() {
    let (daemon, config) = start("busy", "cat; false");
    let id = create(&mut connect(&config), SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    // The fake command holds the terminal.
    viewer.type_text("marker\n");
    viewer.wait_for(|viewer| viewer.screen.text().matches("marker").count() == 2);
    viewer.send(ClientMessage::Close { id, force: false });
    let process = recv_until(&mut viewer.connection, |message| match message {
        ServerMessage::Busy { id: busy, process } if busy == id => Some(process),
        _ => None,
    });
    assert_eq!(process, "cat");

    // Once the command has failed only the shell is left: nothing to confirm.
    viewer.type_text("\u{4}");
    viewer.type_text("echo idle-$((1+1))\n");
    viewer.wait_for_text("idle-2");
    viewer.send(ClientMessage::Close { id, force: false });
    recv_until(&mut viewer.connection, |message| match message {
        ServerMessage::Sessions(sessions) if sessions.is_empty() => Some(()),
        ServerMessage::Busy { process, .. } => panic!("still busy with {process}"),
        _ => None,
    });
    daemon.shutdown();
}

#[test]
fn clients_that_ask_are_told_what_the_shells_run() {
    let (daemon, config) = start("processes", "true");
    let mut watcher = connect(&config);
    let id = create(&mut watcher, SessionKind::Shell);
    let mut other = connect(&config);
    let mut viewer = Viewer::attach(&config, id);
    let processes = |watcher: &mut Connection| {
        recv_until(watcher, |message| match message {
            ServerMessage::Processes(processes) => Some(processes),
            _ => None,
        })
    };
    // The answer comes at once, then only when something changes.
    watcher.send(&ClientMessage::WatchProcesses).unwrap();
    assert_eq!(processes(&mut watcher), vec![]);
    viewer.type_text("sleep 30\n");
    assert_eq!(processes(&mut watcher), vec![(id, "sleep".to_string())]);
    viewer.type_text("\u{3}");
    assert_eq!(processes(&mut watcher), vec![]);

    // Nothing for a client that did not ask.
    other.send(&ClientMessage::List).unwrap();
    other
        .stream()
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    loop {
        match other.recv() {
            Ok(Some(ServerMessage::Processes(_))) => panic!("told without asking"),
            Ok(Some(_)) => {}
            Ok(None) => panic!("the daemon hung up"),
            Err(_) => break,
        }
    }
    daemon.shutdown();
}

#[test]
fn titles_follow_the_program_until_the_user_names_the_tab() {
    let (daemon, config) = start(
        "titles",
        "printf '\\033]2;from the program\\007'; cat; false",
    );
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let mut title_is = |expected: &str| {
        recv_until(&mut connection, |message| match message {
            ServerMessage::Sessions(sessions) if sessions[0].title == expected => Some(()),
            _ => None,
        })
    };
    // The OSC title replaces the directory's name.
    title_is("from the program");

    let rename = |connection: &mut Connection, name: Option<&str>| {
        connection
            .send(&ClientMessage::Rename {
                id,
                name: name.map(str::to_string),
            })
            .unwrap();
    };
    let mut typist = connect(&config);
    rename(&mut typist, Some("  mine  "));
    title_is("mine");
    // A later OSC title does not win over the manual name: only the blank
    // rename brings the automatic title back, by then the new one.
    typist
        .send(&ClientMessage::Input {
            id,
            bytes: b"\x04".to_vec(),
        })
        .unwrap();
    typist
        .send(&ClientMessage::Input {
            id,
            bytes: b"printf '\\033]0;second title\\007'\n".to_vec(),
        })
        .unwrap();
    rename(&mut typist, Some("still mine"));
    title_is("still mine");
    std::thread::sleep(Duration::from_millis(200));
    rename(&mut typist, Some(" "));
    title_is("second title");
    daemon.shutdown();
}

#[test]
fn the_daemon_keeps_the_tab_order() {
    let (daemon, config) = start("reorder", "cat");
    let mut connection = connect(&config);
    let ids: Vec<SessionId> = (0..4)
        .map(|_| create(&mut connection, SessionKind::Shell))
        .collect();
    let order_is = |connection: &mut Connection, expected: Vec<SessionId>| {
        recv_until(connection, |message| match message {
            ServerMessage::Sessions(sessions) => {
                let order: Vec<SessionId> = sessions.iter().map(|session| session.id).collect();
                (order == expected).then_some(())
            }
            _ => None,
        })
    };
    connection.send(&ClientMessage::List).unwrap();
    order_is(&mut connection, ids.clone());

    // A full permutation; every client hears about it.
    let mut observer = connect(&config);
    let reorder = |connection: &mut Connection, ids: Vec<SessionId>| {
        connection.send(&ClientMessage::Reorder { ids }).unwrap();
    };
    reorder(&mut connection, vec![ids[2], ids[0], ids[3], ids[1]]);
    order_is(&mut observer, vec![ids[2], ids[0], ids[3], ids[1]]);
    // A partial list goes first, the rest keeps its order; unknown ids are
    // ignored.
    reorder(&mut connection, vec![ids[1], 999, ids[3]]);
    order_is(&mut observer, vec![ids[1], ids[3], ids[2], ids[0]]);
    // A client connecting later sees the same order.
    let mut late = Connection::connect(&config.socket_path()).unwrap();
    late.send(&ClientMessage::List).unwrap();
    order_is(&mut late, vec![ids[1], ids[3], ids[2], ids[0]]);
    daemon.shutdown();
}

#[test]
fn a_killed_session_stays_and_can_be_restarted() {
    // The fake command kills its own shell: a crash, not an exit.
    let (daemon, config) = start("restart", "echo run-$$.; kill -9 $$");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let exited = |connection: &mut Connection, expected: Option<Option<i32>>| {
        recv_until(connection, |message| match message {
            ServerMessage::Sessions(sessions) if sessions[0].exited == expected => Some(sessions),
            _ => None,
        })
    };
    // The tab is still there, marked as exited without a code, and readable.
    let sessions = exited(&mut connection, Some(None));
    assert_eq!(sessions.len(), 1);
    let first_run = frame_text(&snapshot_containing(&mut connection, id, "run-"));
    connection
        .send(&ClientMessage::Rename {
            id,
            name: Some("kept".to_string()),
        })
        .unwrap();

    connection.send(&ClientMessage::Restart { id }).unwrap();
    let sessions = exited(&mut connection, None);
    // Same tab: id and name survive, and the command ran again.
    assert_eq!((sessions[0].id, sessions[0].title.as_str()), (id, "kept"));
    exited(&mut connection, Some(None));
    let second_run = frame_text(&snapshot_containing(&mut connection, id, "run-"));
    assert_ne!(first_run, second_run);
    daemon.shutdown();
}

#[test]
fn add_dir_is_typed_only_where_claude_runs() {
    let (daemon, config) = start("add-dir", "cat; false");
    let id = create(&mut connect(&config), SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    let error_for = |viewer: &mut Viewer, id: SessionId, path: &str| {
        viewer.send(ClientMessage::AddDir {
            id,
            path: path.to_string(),
        });
        recv_until(&mut viewer.connection, |message| match message {
            ServerMessage::Error { message } => Some(message),
            _ => None,
        })
    };
    // The fake command, standing for Claude, holds the terminal.
    viewer.type_text("marker\n");
    viewer.wait_for(|viewer| viewer.screen.text().matches("marker").count() == 2);
    viewer.send(ClientMessage::AddDir {
        id,
        path: "/some dir".to_string(),
    });
    // `cat` echoes the typed line, then prints it back once submitted.
    viewer.wait_for(|viewer| viewer.screen.text().matches("/add-dir /some dir").count() == 2);
    let error = error_for(&mut viewer, id, "/a\n/b");
    assert!(error.contains("unusable"), "{error}");

    // Back to the bare shell, the command having failed: nothing is typed
    // into it.
    viewer.type_text("\u{4}");
    viewer.type_text("echo idle-$((1+1))\n");
    viewer.wait_for_text("idle-2");
    let error = error_for(&mut viewer, id, "/tmp");
    assert!(error.contains("not running"), "{error}");
    let shell = create(&mut connect(&config), SessionKind::Shell);
    let error = error_for(&mut viewer, shell, "/tmp");
    assert!(error.contains("not running"), "{error}");
    daemon.shutdown();
}

#[test]
fn a_running_session_cannot_be_restarted() {
    let (daemon, config) = start("restart-running", "cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    connection.send(&ClientMessage::Restart { id }).unwrap();
    let error = recv_until(&mut connection, |message| match message {
        ServerMessage::Error { message } => Some(message),
        _ => None,
    });
    assert!(error.contains("still running"), "{error}");
    daemon.shutdown();
}

#[test]
fn exit_takes_the_tab_away_whatever_the_status() {
    let (daemon, config) = start("shell-exit", "cat");
    let mut connection = connect(&config);
    let clean = create(&mut connection, SessionKind::Shell);
    let failing = create(&mut connection, SessionKind::Shell);
    let kept = create(&mut connection, SessionKind::Shell);
    let mut viewer = Viewer::attach(&config, clean);
    viewer.wait_for_text("$");
    viewer.type_text("exit\n");
    let mut failing_viewer = Viewer::attach(&config, failing);
    failing_viewer.wait_for_text("$");
    failing_viewer.type_text("exit 5\n");
    // Both are gone; the tab nobody touched is the only one left.
    recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) if sessions.len() == 1 => {
            (sessions[0].id == kept && sessions[0].exited.is_none()).then_some(())
        }
        _ => None,
    });
    daemon.shutdown();
}

#[test]
fn sessions_survive_the_client_that_made_them() {
    let (daemon, config) = start("survive", "echo pid=$$.; cat");
    // A first client, standing for the app: three tabs, one renamed, one
    // moved, something typed in each.
    let (ids, screens) = {
        let mut app = connect(&config);
        let ids: Vec<SessionId> = (0..3)
            .map(|_| create(&mut app, SessionKind::Claude))
            .collect();
        app.send(&ClientMessage::Rename {
            id: ids[1],
            name: Some("notes".to_string()),
        })
        .unwrap();
        app.send(&ClientMessage::Reorder {
            ids: vec![ids[2], ids[0], ids[1]],
        })
        .unwrap();
        let screens: Vec<Screen> = ids
            .iter()
            .map(|id| {
                let mut viewer = Viewer::attach(&config, *id);
                viewer.wait_for_text("pid=");
                viewer.type_text(&format!("typed in {id}\n"));
                viewer.wait_for(|viewer| viewer.screen.text().matches("typed in").count() == 2);
                viewer.screen.clone()
            })
            .collect();
        (ids, screens)
        // The app quits here: every connection it had is closed.
    };

    // The app again, later.
    let mut app = Connection::connect(&config.socket_path()).unwrap();
    app.stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    app.send(&ClientMessage::List).unwrap();
    let sessions = recv_until(&mut app, |message| match message {
        ServerMessage::Sessions(sessions) => Some(sessions),
        _ => None,
    });
    // Same tabs, same order, same titles, all alive.
    let order: Vec<SessionId> = sessions.iter().map(|session| session.id).collect();
    assert_eq!(order, [ids[2], ids[0], ids[1]]);
    assert_eq!(sessions[2].title, "notes");
    assert!(sessions.iter().all(|session| session.exited.is_none()));

    for (id, before) in ids.iter().zip(&screens) {
        // Same screen as when the app left.
        let mut viewer = Viewer::attach(&config, *id);
        assert_eq!(&viewer.screen, before);
        // Same process, still reading its terminal.
        let pid = before
            .text()
            .split("pid=")
            .nth(1)
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .to_string();
        assert!(process_exists(pid.parse().unwrap()));
        viewer.type_text("after relaunch\n");
        viewer.wait_for(|viewer| viewer.screen.text().matches("after relaunch").count() == 2);
    }
    daemon.shutdown();
}

/// Polls `sessions.json` until `accept` likes what it holds.
fn saved_sessions(
    config: &DaemonConfig,
    accept: impl Fn(&[serde_json::Value]) -> bool,
) -> Vec<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let saved: serde_json::Value = std::fs::read_to_string(config.sessions_path())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        let sessions = saved["sessions"].as_array().cloned().unwrap_or_default();
        if accept(&sessions) {
            return sessions;
        }
        assert!(
            Instant::now() < deadline,
            "sessions.json never matched: {saved}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn sessions_json_follows_every_change() {
    let (daemon, config) = start("saved", "cat");
    let mut connection = connect(&config);
    let claude = create(&mut connection, SessionKind::Claude);
    let shell = create(&mut connection, SessionKind::Shell);
    let dir = config.state_dir.display().to_string();
    let ids = |sessions: &[serde_json::Value]| -> Vec<u64> {
        sessions
            .iter()
            .map(|session| session["id"].as_u64().unwrap())
            .collect()
    };

    let sessions = saved_sessions(&config, |sessions| sessions.len() == 2);
    assert_eq!(ids(&sessions), [claude, shell]);
    assert_eq!(sessions[0]["kind"], "Claude");
    assert_eq!(sessions[1]["kind"], "Shell");
    assert_eq!(sessions[0]["cwd"], dir.as_str());
    assert_eq!(sessions[0]["name"], serde_json::Value::Null);

    connection
        .send(&ClientMessage::Rename {
            id: shell,
            name: Some("scratch".to_string()),
        })
        .unwrap();
    connection
        .send(&ClientMessage::Reorder {
            ids: vec![shell, claude],
        })
        .unwrap();
    let sessions = saved_sessions(&config, |sessions| {
        ids(sessions) == [shell, claude] && sessions[0]["name"] == "scratch"
    });
    assert_eq!(sessions[1]["name"], serde_json::Value::Null);

    // The shell moves: the file and the tab title follow within a tick.
    std::fs::create_dir(config.state_dir.join("inner")).unwrap();
    connection
        .send(&ClientMessage::Rename {
            id: shell,
            name: None,
        })
        .unwrap();
    let mut viewer = Viewer::attach(&config, shell);
    viewer.wait_for_text("$");
    viewer.type_text("cd inner\n");
    let inner = format!("{dir}/inner");
    saved_sessions(&config, |sessions| sessions[0]["cwd"] == inner.as_str());
    recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) if sessions[0].title == "inner" => Some(()),
        _ => None,
    });

    connection
        .send(&ClientMessage::Close {
            id: claude,
            force: true,
        })
        .unwrap();
    saved_sessions(&config, |sessions| ids(sessions) == [shell]);
    // No temporary file is left behind.
    assert!(!config.state_dir.join("sessions.json.tmp").exists());

    // Stopping the daemon is not closing the tabs: the file keeps them.
    daemon.shutdown();
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(ids(&saved_sessions(&config, |_| true)), [shell]);
}

/// Writes a `sessions.json` as a previous daemon would have left it.
fn write_saved_sessions(config: &DaemonConfig, sessions: serde_json::Value) {
    let saved = serde_json::json!({ "version": 1, "sessions": sessions });
    std::fs::write(config.sessions_path(), saved.to_string()).unwrap();
}

#[test]
fn a_fresh_daemon_recreates_the_saved_tabs() {
    // The settings are written by hand: the daemon must not be running yet.
    let config = config("restore");
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": printing("fake claude"), "status_hooks": false },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    let dir = config.state_dir.display().to_string();
    std::fs::create_dir(config.state_dir.join("project")).unwrap();
    write_saved_sessions(
        &config,
        serde_json::json!([
            { "id": 7, "kind": "Claude", "cwd": dir, "name": "notes", "claude_session_id": "abc-123" },
            { "id": 3, "kind": "Shell", "cwd": format!("{dir}/project"), "name": null },
            { "id": 5, "kind": "Claude", "cwd": format!("{dir}/gone"), "name": null },
        ]),
    );

    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = Connection::connect(&config.socket_path()).unwrap();
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    connection.send(&ClientMessage::List).unwrap();
    let sessions = recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) => Some(sessions),
        _ => None,
    });
    // Same ids, order, kinds and names; all running again.
    let summary: Vec<(SessionId, SessionKind, &str)> = sessions
        .iter()
        .map(|session| (session.id, session.kind, session.title.as_str()))
        .collect();
    assert_eq!(
        summary,
        [
            (7, SessionKind::Claude, "notes"),
            (3, SessionKind::Shell, "project"),
            // Its directory is gone: back to the default one.
            (5, SessionKind::Claude, "d-restore"),
        ]
    );
    assert!(sessions.iter().all(|session| session.exited.is_none()));

    // The Claude tab resumes its conversation; one without a known
    // conversation just runs the command.
    snapshot_containing(&mut connection, 7, "fake claude --resume abc-123");
    let fresh = frame_text(&snapshot_containing(&mut connection, 5, "fake claude"));
    assert!(!fresh.contains("--resume"), "{fresh}");
    // The shell is back where it was.
    let mut shell = Viewer::attach(&config, 3);
    shell.wait_for_text("$");
    shell.type_text("pwd\n");
    shell.wait_for_text(&format!("{dir}/project\n"));

    // New tabs get ids past the restored ones.
    assert_eq!(create(&mut connection, SessionKind::Shell), 8);
    daemon.shutdown();
}

#[test]
fn restored_claude_tabs_start_one_after_the_other_behind_the_one_on_screen() {
    let config = config("stagger");
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": "echo is up; cat", "status_hooks": false },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    let tab = |id| serde_json::json!({ "id": id, "kind": "Claude", "cwd": config.state_dir });
    let saved = serde_json::json!({
        "version": 1,
        "sessions": [tab(1), tab(2), tab(3), tab(4), tab(5)],
        "layout": { "root": { "Pane": 5 }, "focused": 5 },
    });
    std::fs::write(config.sessions_path(), saved.to_string()).unwrap();

    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    // Last in the list, but on screen: it does not wait, unlike the fourth.
    snapshot_containing(&mut connection, 5, "is up");
    let waiting = frame_text(&snapshot_containing(&mut connection, 4, ""));
    assert!(!waiting.contains("is up"), "{waiting}");
    snapshot_containing(&mut connection, 4, "is up");
    daemon.shutdown();
}

#[test]
fn tabs_come_back_after_the_daemon_was_stopped() {
    let (daemon, config) = start("stop-start", "echo pid=$$.; cat");
    let mut connection = connect(&config);
    let first = create(&mut connection, SessionKind::Claude);
    let second = create(&mut connection, SessionKind::Shell);
    connection
        .send(&ClientMessage::Rename {
            id: second,
            name: Some("scratch".to_string()),
        })
        .unwrap();
    connection
        .send(&ClientMessage::Reorder {
            ids: vec![second, first],
        })
        .unwrap();
    let pid_of = |connection: &mut Connection| {
        let text = frame_text(&snapshot_containing(connection, first, "pid="));
        text.split("pid=")
            .nth(1)
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .to_string()
    };
    let old_pid = pid_of(&mut connection);
    saved_sessions(&config, |sessions| {
        sessions.len() == 2 && sessions[0]["name"] == "scratch"
    });
    daemon.shutdown();

    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = Connection::connect(&config.socket_path()).unwrap();
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    connection.send(&ClientMessage::List).unwrap();
    let sessions = recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) => Some(sessions),
        _ => None,
    });
    let summary: Vec<(SessionId, &str)> = sessions
        .iter()
        .map(|session| (session.id, session.title.as_str()))
        .collect();
    assert_eq!(summary, [(second, "scratch"), (first, "d-stop-start")]);
    // The tab is the same, the process is a new one.
    assert_ne!(pid_of(&mut connection), old_pid);
    daemon.shutdown();
}

#[test]
fn an_unreadable_sessions_json_is_set_aside() {
    let config = config("unreadable");
    std::fs::write(config.sessions_path(), "{ not json").unwrap();
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    connection.send(&ClientMessage::List).unwrap();
    assert_eq!(
        connection.recv().unwrap(),
        Some(ServerMessage::Sessions(Vec::new()))
    );
    let aside = config.state_dir.join("sessions.json.unreadable");
    assert_eq!(std::fs::read_to_string(aside).unwrap(), "{ not json");
    daemon.shutdown();
}

#[test]
fn shutdown_stops_the_sessions_and_the_daemon_but_keeps_the_tabs() {
    let config = config("shutdown");
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": "echo pid=$$.; cat", "status_hooks": false },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    let program = std::path::Path::new(env!("CARGO_BIN_EXE_ruche"));
    let mut connection =
        Connection::connect_or_start(program, &config, Duration::from_secs(5)).unwrap();
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let daemon = daemon_pid(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let text = frame_text(&snapshot_containing(&mut connection, id, "pid="));
    let session: i32 = text
        .split("pid=")
        .nth(1)
        .unwrap()
        .split('.')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(process_exists(daemon) && process_exists(session));

    connection.send(&ClientMessage::Shutdown).unwrap();
    // The daemon hangs up on us, then everything goes away.
    while connection.recv().unwrap().is_some() {}
    let deadline = Instant::now() + Duration::from_secs(8);
    while process_exists(daemon) || process_exists(session) {
        assert!(Instant::now() < deadline, "daemon or session still alive");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!config.socket_path().exists());
    // The tab is still on file, for the next daemon.
    let saved = saved_sessions(&config, |_| true);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["id"], id);
}

/// Writes an executable script standing in for Claude Code: it prints its
/// arguments, fires the given hooks through the real `ruche hook`, then
/// waits like a running Claude. Returns its path.
fn fake_claude(config: &DaemonConfig, hooks: &[(&str, &str)]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let ruche = env!("CARGO_BIN_EXE_ruche");
    let mut script = String::from("#!/bin/sh\necho \"fake claude args: $*\"\n");
    for (event, payload) in hooks {
        script.push_str(&format!(
            "printf '%s' '{payload}' | '{ruche}' hook {event}\n"
        ));
    }
    script.push_str("echo hooks fired\ncat\n");
    let path = config.state_dir.join("fake-claude.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Starts a daemon whose Claude tabs run `script` with Ruche's hooks.
fn start_with_fake_claude(config: &DaemonConfig, script: &std::path::Path) -> Daemon {
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": script },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    Daemon::start(config.clone()).unwrap()
}

#[test]
fn claude_is_launched_with_the_hooks_file_and_its_hooks_reach_the_daemon() {
    let config = config("hooks");
    let script = fake_claude(
        &config,
        &[(
            "SessionStart",
            r#"{"session_id":"conv-1","cwd":"/x","hook_event_name":"SessionStart","source":"startup"}"#,
        )],
    );
    let daemon = start_with_fake_claude(&config, &script);
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);

    // The command got `--settings <Ruche's file>`, and that file declares
    // hooks that call `ruche hook`.
    let hooks_file = config.state_dir.join("claude-settings.json");
    let text = frame_text(&snapshot_containing(&mut connection, id, "hooks fired"));
    let expected = format!("fake claude args: --settings {}", hooks_file.display());
    // The path is long: the terminal wraps it.
    assert!(text.replace('\n', "").contains(&expected), "{text}");
    let declared: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_file).unwrap()).unwrap();
    let command = declared["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(command.ends_with(" hook SessionStart"), "{command}");

    // The hook told the daemon which conversation the tab holds.
    let saved = saved_sessions(&config, |sessions| {
        sessions.len() == 1 && sessions[0]["claude_session_id"] == "conv-1"
    });
    assert_eq!(saved[0]["id"], id);
    daemon.shutdown();

    // The next daemon resumes that conversation.
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = Connection::connect(&config.socket_path()).unwrap();
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let text = frame_text(&snapshot_containing(&mut connection, id, "hooks fired"));
    assert!(
        text.replace('\n', "")
            .contains("fake claude args: --resume conv-1 --settings"),
        "{text}"
    );
    daemon.shutdown();
}

#[test]
fn the_hook_command_is_silent_and_quick_whatever_happens() {
    let config = config("hook-cli");
    let run = |event: &str, session: Option<&str>, stdin: &str| {
        use std::io::Write;
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ruche"));
        command
            .args(["hook", event])
            .env("RUCHE_STATE_DIR", &config.state_dir)
            .env_remove("RUCHE_SESSION_ID")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if let Some(session) = session {
            command.env("RUCHE_SESSION_ID", session);
        }
        let started = Instant::now();
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{event}: {:?}", output.status);
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{event}: {output:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{event} took too long"
        );
    };
    let payload = r#"{"session_id":"conv-9","hook_event_name":"Stop"}"#;
    // No daemon at all.
    run("Stop", Some("1"), payload);
    // Outside a Ruche session, an event Ruche does not know, garbage on stdin.
    run("Stop", None, payload);
    run("PreCompact", Some("1"), payload);
    run("Stop", Some("1"), "not json");

    // A daemon that does not know the session.
    let daemon = Daemon::start(config.clone()).unwrap();
    run("Stop", Some("42"), payload);
    daemon.shutdown();
}

#[test]
fn the_last_prompts_come_from_the_claude_that_runs_in_the_tab() {
    let (daemon, config) = start("prompts", "cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let ask = |connection: &mut Connection| {
        connection
            .send(&ClientMessage::GetPromptHistory { id })
            .unwrap();
        recv_until(connection, |message| match message {
            ServerMessage::PromptHistory {
                id: answered,
                prompts,
            } => Some(Ok((answered, prompts))),
            ServerMessage::Error { message } => Some(Err(message)),
            _ => None,
        })
    };
    let unknown = |answer: Result<(SessionId, Vec<String>), String>| {
        answer.is_err_and(|message| message.contains("without Ruche's hooks"))
    };
    // No hook has fired: nothing is known of this Claude.
    assert!(unknown(ask(&mut connection)));

    let claude_dir = config.state_dir.join("claude config");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let mut history = String::new();
    for index in 0..12 {
        for conversation in ["conv-1", "conv-2"] {
            let entry = serde_json::json!({
                "display": format!("{conversation} prompt {index}"),
                "pastedContents": {},
                "timestamp": index,
                "project": "/x",
                "sessionId": conversation,
            });
            history += &format!("{entry}\n");
        }
    }
    std::fs::write(claude_dir.join("history.jsonl"), history).unwrap();
    let expected = |conversation: &str| -> Vec<String> {
        (0..12)
            .map(|index| format!("{conversation} prompt {index}"))
            .collect()
    };
    // `/clear` starts another conversation in the same tab.
    for conversation in ["conv-1", "conv-2"] {
        let payload = format!(r#"{{"session_id":"{conversation}"}}"#);
        fire_hook_from(&config, id, "SessionStart", &payload, &claude_dir);
        // The hook is gone before the daemon has read what it sent.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut answer = ask(&mut connection);
        while answer != Ok((id, expected(conversation))) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            answer = ask(&mut connection);
        }
        assert_eq!(answer, Ok((id, expected(conversation))));
    }
    // Claude ends; the one started by hand afterwards has a conversation of
    // its own, which no hook tells.
    fire_hook_from(
        &config,
        id,
        "SessionEnd",
        r#"{"session_id":"conv-2"}"#,
        &claude_dir,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !unknown(ask(&mut connection)) {
        assert!(Instant::now() < deadline, "the old prompts stay");
        std::thread::sleep(Duration::from_millis(10));
    }
    daemon.shutdown();
}

#[test]
fn a_prompt_is_scrolled_to_wherever_it_is_in_the_history() {
    use std::os::unix::fs::PermissionsExt;
    let config = config("scroll-to-prompt");
    // Prompts on their background, 50 rows after each, one that Claude quotes
    // and the prompt box at the end.
    let script = r#"#!/bin/sh
prompt() { printf '\033[48;5;8m❯ %s \033[0m\n' "$1"; }
answer() { for row in $(seq 50); do echo "answer $1 row $row"; done; }
prompt first; answer 1
prompt merge; answer 2
prompt 'merge into main'; echo '> first'; answer 3
prompt merge; answer 4
printf '❯ merge'
cat
"#;
    let path = config.state_dir.join("fake-claude.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = start_with_fake_claude(&config, &path);
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let mut viewer = Viewer::attach(&config, id);
    viewer.wait_for_text("answer 4 row 50\n❯ merge");

    let mut go_to = |prompt: &str, later: u32| {
        connection
            .send(&ClientMessage::ScrollToPrompt {
                id,
                prompt: prompt.to_string(),
                later,
            })
            .unwrap();
        recv_until(&mut connection, |message| match message {
            ServerMessage::ScrolledToPrompt { found, .. } => Some(found),
            _ => None,
        })
    };
    // Each comes two rows below the top, from wherever the last one was.
    for (prompt, later, above, below) in [
        ("merge", 0, "answer 3 row 50", "answer 4 row 1"),
        ("merge", 1, "answer 1 row 50", "answer 2 row 1"),
        ("merge\ninto main", 0, "answer 2 row 50", "> first"),
    ] {
        assert!(go_to(prompt, later), "{prompt:?} is not found");
        viewer.wait_for(|viewer| {
            let text = viewer.screen.text();
            let rows: Vec<&str> = text.lines().collect();
            rows[1] == above && rows[2].starts_with("❯ merge") && rows[3] == below
        });
    }
    // Those that are not there leave the screen alone.
    let offset = viewer.screen.display_offset;
    assert!(!go_to("merge", 2));
    assert!(!go_to("lost", 0));
    viewer.expect_silence();
    assert_eq!(viewer.screen.display_offset, offset);
    // The first one is at the top of the history: nothing is left above it.
    assert!(go_to("first", 0));
    viewer.wait_for(|viewer| viewer.screen.text().starts_with("❯ first"));
    daemon.shutdown();
}

#[test]
fn a_search_finds_what_scrolled_out_of_the_screen() {
    let (daemon, config) = start("search", "cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Shell);
    let mut viewer = Viewer::attach(&config, id);
    viewer.type_text("PS1=; clear; for i in $(seq 200); do echo \"line $i (a+b)\"; done\n");
    viewer.wait_for_text("line 200 (a+b)");
    // 80 columns: a word across two rows, then another past a wide character.
    viewer.type_text("printf '%79sWrapped\\n漢Wide\\n' ''\n");
    viewer.wait_for_text("\n漢 Wide\n");
    let mut search = |query: &str| {
        connection
            .send(&ClientMessage::Search {
                id,
                query: query.to_string(),
            })
            .unwrap();
        recv_until(&mut connection, |message| match message {
            ServerMessage::Matches { matches, .. } => Some(matches),
            _ => None,
        })
    };

    let found = search("LINE 42 (A+B)");
    assert_eq!(found.len(), 1, "{found:?}");
    let (start, end) = (found[0].start, found[0].end);
    assert_eq!((start.column, end.column, end.row), (0, 12, start.row));
    // Where it says: scrolled so that this row is the first one.
    let top = viewer.screen.history_size - viewer.screen.display_offset;
    viewer.send(ClientMessage::Scroll {
        id,
        delta: (top - start.row) as i32,
    });
    viewer.wait_for(|viewer| viewer.screen.text().starts_with("line 42 (a+b)\n"));

    // From the top, the rows as they follow.
    let found = search("(a+b)");
    let rows: Vec<u32> = found.iter().map(|found| found.start.row).collect();
    let first = start.row - 41;
    // One more for the command, which may be cleared before it is echoed.
    assert!(rows.ends_with(&(first..first + 200).collect::<Vec<u32>>()));
    // Nothing is a regular expression.
    assert_eq!(search("line 4."), []);
    assert_eq!(search("\\d<>_-/~%"), []);
    assert_eq!(search(""), []);

    let wrapped = search("wrapped").pop().unwrap();
    assert_eq!((wrapped.start.column, wrapped.end.column), (79, 5));
    assert_eq!(wrapped.end.row, wrapped.start.row + 1);
    let wide = search("漢wide").pop().unwrap();
    assert_eq!((wide.start.column, wide.end.column), (0, 5));
    daemon.shutdown();
}

/// Runs the real `ruche hook <event>` as Claude would inside session `id`.
fn fire_hook(config: &DaemonConfig, id: SessionId, event: &str, payload: &str) {
    fire_hook_from(config, id, event, payload, &config.state_dir);
}

/// The same for a Claude whose configuration is in `claude_dir`.
fn fire_hook_from(
    config: &DaemonConfig,
    id: SessionId,
    event: &str,
    payload: &str,
    claude_dir: &std::path::Path,
) {
    use std::io::Write;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ruche"))
        .args(["hook", event])
        .env("RUCHE_STATE_DIR", &config.state_dir)
        .env("RUCHE_SESSION_ID", id.to_string())
        .env("CLAUDE_CONFIG_DIR", claude_dir)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn hooks_drive_the_status_broadcast_to_every_client() {
    let (daemon, config) = start("status", "cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let other = create(&mut connection, SessionKind::Claude);
    let mut observer = connect(&config);
    let payload = r#"{"session_id":"conv-7","hook_event_name":"x"}"#;
    let mut expect =
        |event: &str, payload: &str, state: Option<ClaudeState>, message: Option<&str>| {
            fire_hook(&config, id, event, payload);
            let status = recv_until(&mut observer, |received| match received {
                ServerMessage::Status {
                    id: about,
                    state,
                    message,
                } if about == id => Some((state, message)),
                _ => None,
            });
            assert_eq!(status, (state, message.map(str::to_string)), "{event}");
            // The list says the same, and only for that tab.
            let sessions = recv_until(&mut observer, |received| match received {
                ServerMessage::Sessions(sessions) => Some(sessions),
                _ => None,
            });
            assert_eq!(sessions[0].claude_state, state, "{event}");
            assert_eq!((sessions[1].id, sessions[1].claude_state), (other, None));
        };

    expect(
        "UserPromptSubmit",
        payload,
        Some(ClaudeState::Working),
        None,
    );
    let asking = r#"{"session_id":"conv-7","hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#;
    expect(
        "Notification",
        asking,
        Some(ClaudeState::Waiting),
        Some("Claude needs your permission to use Bash"),
    );
    expect("PostToolUse", payload, Some(ClaudeState::Working), None);
    expect("Stop", payload, Some(ClaudeState::Done), None);
    // The reminder that comes a minute later changes nothing: the next thing
    // the observer hears is the following prompt.
    let reminder = "Claude is waiting for your input";
    let idle = format!(
        r#"{{"session_id":"conv-7","hook_event_name":"Notification","message":"{reminder}","notification_type":"idle_prompt"}}"#
    );
    fire_hook(&config, id, "Notification", &idle);
    expect(
        "UserPromptSubmit",
        payload,
        Some(ClaudeState::Working),
        None,
    );
    // Interrupted, Claude runs no `Stop`, and the reminder changes nothing
    // either: the app reads the title. A turn that ends on a question waits.
    fire_hook(&config, id, "Notification", &idle);
    let question = r#"{"session_id":"conv-7","hook_event_name":"Stop","last_assistant_message":"Je rédige lequel ?"}"#;
    expect(
        "Stop",
        question,
        Some(ClaudeState::Waiting),
        Some("Je rédige lequel ?"),
    );
    expect("SessionEnd", payload, None, None);

    // Events that change nothing are not announced: the next thing the
    // observer hears is the following real change.
    fire_hook(&config, id, "SessionStart", payload);
    fire_hook(&config, id, "PostToolUse", payload);
    expect(
        "UserPromptSubmit",
        payload,
        Some(ClaudeState::Working),
        None,
    );

    // The conversation id came along with the hooks.
    saved_sessions(&config, |sessions| {
        sessions[0]["claude_session_id"] == "conv-7"
    });
    daemon.shutdown();
}

#[test]
fn the_layout_is_kept_across_clients_and_daemons() {
    use ruche::layout::{Axis, Layout, SavedLayout};
    let (daemon, config) = start("layout", "cat");
    let mut connection = connect(&config);
    let left = create(&mut connection, SessionKind::Shell);
    let right = create(&mut connection, SessionKind::Shell);
    let get = |connection: &mut Connection| {
        connection.send(&ClientMessage::GetLayout).unwrap();
        recv_until(connection, |message| match message {
            ServerMessage::Layout(layout) => Some(layout),
            _ => None,
        })
    };
    assert_eq!(get(&mut connection), None);

    let layout = SavedLayout {
        root: Layout::Split {
            axis: Axis::Horizontal,
            ratio: 320,
            first: Box::new(Layout::Pane(left)),
            second: Box::new(Layout::Pane(right)),
        },
        focused: right,
    };
    connection
        .send(&ClientMessage::SetLayout {
            layout: Some(layout.clone()),
        })
        .unwrap();
    // Another client, as the app relaunched, gets it back.
    assert_eq!(get(&mut connect(&config)), Some(layout.clone()));
    // It is on file with the tabs.
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(config.sessions_path()).unwrap()).unwrap();
    assert_eq!(saved["layout"]["focused"], right);
    assert_eq!(saved["layout"]["root"]["Split"]["ratio"], 320);

    // And the next daemon, which recreates the tabs under the same ids,
    // still has it.
    daemon.shutdown();
    let daemon = Daemon::start(config.clone()).unwrap();
    assert_eq!(get(&mut connect(&config)), Some(layout));
    daemon.shutdown();
}

#[test]
fn a_claude_tab_shows_the_directory_its_hooks_report() {
    // In place of the shell: nothing in the foreground for the daemon to
    // follow, only the hooks.
    let (daemon, config) = start("claude-cwd", "exec cat");
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let launch = config.state_dir.display().to_string();
    let hook = |connection: &mut Connection, event: HookEvent, cwd: Option<&str>| {
        connection
            .send(&ClientMessage::Hook {
                id,
                event,
                claude_session_id: Some("abc".to_string()),
                message: None,
                cwd: cwd.map(str::to_string),
                config_dir: None,
                doing: None,
                checklist: None,
            })
            .unwrap();
    };
    let shown_cwd_is = |connection: &mut Connection, expected: &str| {
        recv_until(connection, |message| match message {
            ServerMessage::Sessions(sessions) if sessions[0].cwd == expected => Some(()),
            _ => None,
        })
    };

    // Claude did `cd`: the tab follows, the saved directory stays where the
    // conversation can be resumed from.
    hook(
        &mut connection,
        HookEvent::PostToolUse,
        Some("/tmp/elsewhere"),
    );
    shown_cwd_is(&mut connection, "/tmp/elsewhere");
    saved_sessions(&config, |sessions| {
        sessions[0]["claude_session_id"] == "abc"
    });
    let saved = saved_sessions(&config, |_| true);
    assert_eq!(saved[0]["cwd"], launch.as_str());
    // A hook without a directory keeps the last one.
    hook(&mut connection, HookEvent::Stop, None);
    recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) => {
            assert_eq!(sessions[0].cwd, "/tmp/elsewhere");
            Some(())
        }
        _ => None,
    });
    // Claude is gone: back to the shell's directory.
    hook(
        &mut connection,
        HookEvent::SessionEnd,
        Some("/tmp/elsewhere"),
    );
    shown_cwd_is(&mut connection, &launch);
    daemon.shutdown();
}

#[test]
fn a_claude_tab_follows_claude_into_a_worktree() {
    // The stand-in for Claude moves on its own once told, as Claude does into
    // a worktree; its hooks keep telling where it started.
    let (daemon, config) = start(
        "claude-worktree",
        "sh -c 'read line; cd /usr/share && exec cat'",
    );
    let mut connection = connect(&config);
    let id = create(&mut connection, SessionKind::Claude);
    let launch = config.state_dir.display().to_string();
    let hook = |connection: &mut Connection, event: HookEvent| {
        connection
            .send(&ClientMessage::Hook {
                id,
                event,
                claude_session_id: Some("abc".to_string()),
                message: None,
                cwd: Some(launch.clone()),
                config_dir: None,
                doing: None,
                checklist: None,
            })
            .unwrap();
    };
    let shown_cwd_is = |connection: &mut Connection, expected: &str| {
        recv_until(connection, |message| match message {
            ServerMessage::Sessions(sessions) if sessions[0].cwd == expected => Some(()),
            _ => None,
        })
    };

    hook(&mut connection, HookEvent::SessionStart);
    shown_cwd_is(&mut connection, &launch);
    connection
        .send(&ClientMessage::Input {
            id,
            bytes: b"go\n".to_vec(),
        })
        .unwrap();
    shown_cwd_is(&mut connection, "/usr/share");
    // The hooks telling the start again do not take the tab back.
    hook(&mut connection, HookEvent::Stop);
    recv_until(&mut connection, |message| match message {
        ServerMessage::Sessions(sessions) => {
            assert_eq!(sessions[0].cwd, "/usr/share");
            Some(())
        }
        _ => None,
    });
    // Claude is gone: back to the shell's directory.
    hook(&mut connection, HookEvent::SessionEnd);
    shown_cwd_is(&mut connection, &launch);
    daemon.shutdown();
}

#[test]
fn the_groups_are_kept_across_clients_and_daemons() {
    use ruche::groups::{Groups, Section};
    let (daemon, config) = start("groups", "cat");
    let mut connection = connect(&config);
    let filed = create(&mut connection, SessionKind::Shell);
    let pinned = create(&mut connection, SessionKind::Shell);
    let get = |connection: &mut Connection| {
        connection.send(&ClientMessage::GetLayout).unwrap();
        recv_until(connection, |message| match message {
            ServerMessage::Groups(groups) => Some(groups),
            _ => None,
        })
    };
    assert_eq!(get(&mut connection), Groups::default());

    let mut groups = Groups::default();
    groups.add_project("/tmp".to_string());
    groups.place(filed, &Section::Project("/tmp".to_string()));
    groups.place(pinned, &Section::Pinned);
    connection
        .send(&ClientMessage::SetGroups {
            groups: groups.clone(),
        })
        .unwrap();
    assert_eq!(get(&mut connect(&config)), groups);

    // The next daemon still has them, for the same tabs.
    daemon.shutdown();
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    assert_eq!(get(&mut connection), groups);

    // A closed tab leaves the file: its id may be given to another one.
    connection
        .send(&ClientMessage::Close {
            id: pinned,
            force: true,
        })
        .unwrap();
    saved_sessions(&config, |sessions| sessions.len() == 1);
    daemon.shutdown();
    let daemon = Daemon::start(config.clone()).unwrap();
    let left = get(&mut connect(&config));
    assert!(left.pinned.is_empty());
    assert_eq!(left.projects[0].sessions, [filed]);
    daemon.shutdown();
}

#[test]
fn a_tab_keeps_its_account_after_the_daemon_is_gone() {
    let config = config("accounts");
    let settings = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": {
            "cwd": config.state_dir,
            "command": "echo usual:",
            "status_hooks": false,
            "accounts": [{ "name": "work", "command": printing("work:") }],
        },
    });
    std::fs::write(&config.settings_path, settings.to_string()).unwrap();
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    connection.send(&ClientMessage::GetVersion).unwrap();
    let version = recv_until(&mut connection, |message| match message {
        ServerMessage::Version(version) => Some(version),
        _ => None,
    });
    assert!(version >= ruche::protocol::ACCOUNTS_VERSION);

    connection
        .send(&ClientMessage::Create {
            kind: SessionKind::Claude,
            cwd: None,
            cols: 80,
            rows: 24,
            account: Some("work".to_string()),
        })
        .unwrap();
    let id = recv_until(&mut connection, |message| match message {
        ServerMessage::Created { id } => Some(id),
        _ => None,
    });
    snapshot_containing(&mut connection, id, "work:");
    fire_hook(&config, id, "SessionStart", r#"{"session_id":"conv-w"}"#);
    let saved = || std::fs::read_to_string(config.sessions_path()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !saved().contains("conv-w") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(saved().contains(r#""account": "work""#), "{}", saved());
    daemon.shutdown();

    // The next daemon picks the conversation up with the same account.
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    snapshot_containing(&mut connection, id, "work: --resume conv-w");
    daemon.shutdown();

    // Without the account, the tab says so and loses nothing.
    let without = serde_json::json!({
        "terminal": { "shell": { "program": "/bin/sh" } },
        "new_tab": { "cwd": config.state_dir, "command": "echo usual:", "status_hooks": false },
    });
    std::fs::write(&config.settings_path, without.to_string()).unwrap();
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut connection = connect(&config);
    let frame = snapshot_containing(&mut connection, id, "no account");
    assert!(!frame_text(&frame).contains("usual:"));
    assert!(saved().contains("conv-w") && saved().contains(r#""account": "work""#));
    daemon.shutdown();
}

/// Starts `ruche edit <file>` as Claude Code would in tab `id`.
fn ruche_edit(config: &DaemonConfig, id: SessionId, file: &std::path::Path) -> std::process::Child {
    std::process::Command::new(env!("CARGO_BIN_EXE_ruche"))
        .arg("edit")
        .arg(file)
        .env("RUCHE_SESSION_ID", id.to_string())
        .env("RUCHE_STATE_DIR", &config.state_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn ruche_edit_hands_the_file_to_the_app_and_waits_for_it() {
    // As Claude Code reads it: from its environment. Its last word only, as
    // the path before it may not fit on a line.
    let (daemon, config) = start("edit", "sh -c 'echo visual=${VISUAL##* }.'; cat");
    let file = config.state_dir.join("prompt.md");
    std::fs::write(&file, "fix the bug").unwrap();

    // Without the app, it says so at once.
    let lonely = ruche_edit(&config, 4, &file).wait_with_output().unwrap();
    assert_eq!(lonely.status.code(), Some(1));
    let said = String::from_utf8_lossy(&lonely.stderr);
    assert!(said.contains("window is not open"), "{said}");

    // Claude tabs have it as their editor.
    let mut app = connect(&config);
    let id = create(&mut app, SessionKind::Claude);
    snapshot_containing(&mut app, id, "visual=edit.");

    let mut edit = ruche_edit(&config, 4, &file);
    let path = recv_until(&mut app, |message| match message {
        ServerMessage::EditWanted { id: 4, path } => Some(path),
        _ => None,
    });
    assert_eq!(std::path::Path::new(&path), file);
    // It waits while the app has the file.
    std::thread::sleep(Duration::from_millis(200));
    assert!(edit.try_wait().unwrap().is_none());

    std::fs::write(&file, "fix the bug, then test it").unwrap();
    app.send(&ClientMessage::EditDone { path }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = edit.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "ruche edit never ended");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    let shown = std::io::read_to_string(edit.stdout.take().unwrap()).unwrap();
    assert!(shown.contains("Ruche draft"), "{shown}");
    daemon.shutdown();
}
