//! The daemon, driven through its socket like the app does. Nothing here
//! starts the real `claude`.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ruche::client::Connection;
use ruche::daemon::{Daemon, DaemonConfig};
use ruche::protocol::{ClientMessage, ServerMessage};

/// A fresh state directory under `target/tmp`, short enough for a socket path.
fn config(name: &str) -> DaemonConfig {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("d-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    DaemonConfig { settings_path: dir.join("settings.json"), state_dir: dir }
}

fn connect(config: &DaemonConfig) -> Connection {
    let connection = Connection::connect(&config.socket_path()).unwrap();
    connection.stream().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    connection
}

#[test]
fn clients_connect_and_list() {
    let config = config("list");
    let daemon = Daemon::start(config.clone()).unwrap();
    let mut first = connect(&config);
    let mut second = connect(&config);
    for connection in [&mut first, &mut second] {
        connection.send(&ClientMessage::List).unwrap();
        assert_eq!(connection.recv().unwrap(), Some(ServerMessage::Sessions(Vec::new())));
    }
    daemon.shutdown();
    assert_eq!(first.recv().unwrap(), None);
    assert!(!config.socket_path().exists());
}

#[test]
fn only_one_daemon_per_state_dir() {
    let config = config("single");
    let daemon = Daemon::start(config.clone()).unwrap();
    let error = Daemon::start(config.clone()).err().expect("second start must fail");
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
    assert_eq!(connection.recv().unwrap(), Some(ServerMessage::Sessions(Vec::new())));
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
    assert_eq!(connection.recv().unwrap(), Some(ServerMessage::Sessions(Vec::new())));

    // A second daemon notices the first one and leaves quietly.
    assert!(spawn().wait().unwrap().success());

    child.kill().unwrap();
    child.wait().unwrap();
    let log = std::fs::read_to_string(config.log_path()).unwrap();
    assert!(log.contains("listening on"), "{log}");
    assert!(log.contains("already running"), "{log}");
}
