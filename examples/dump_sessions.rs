//! Prints what the daemon shows for each session: size, title and the visible
//! screen as text. A way to check a running Ruche without looking at it.
//!
//! `cargo run --example dump_sessions` (honors `RUCHE_STATE_DIR`).

use std::time::Duration;

use ruche::client::Connection;
use ruche::daemon::DaemonConfig;
use ruche::protocol::{ClientMessage, ServerMessage};
use ruche::screen::Screen;

fn main() -> std::io::Result<()> {
    let config = DaemonConfig::from_env();
    let mut connection = Connection::connect(&config.socket_path())?;
    connection
        .stream()
        .set_read_timeout(Some(Duration::from_secs(2)))?;
    connection.send(&ClientMessage::List)?;
    let sessions = loop {
        match connection.recv()? {
            Some(ServerMessage::Sessions(sessions)) => break sessions,
            Some(_) => {}
            None => return Ok(()),
        }
    };
    println!("{} session(s)", sessions.len());
    for session in sessions {
        connection.send(&ClientMessage::Attach { id: session.id })?;
        let frame = loop {
            match connection.recv()? {
                Some(ServerMessage::Snapshot { id, frame }) if id == session.id => break frame,
                Some(_) => {}
                None => return Ok(()),
            }
        };
        connection.send(&ClientMessage::Detach { id: session.id })?;
        let mut screen = Screen::default();
        screen.apply(frame);
        println!(
            "--- session {} ({:?}) \"{}\" {}x{} cursor {:?} exited {:?}",
            session.id,
            session.kind,
            session.title,
            screen.cols,
            screen.rows,
            screen.cursor.map(|cursor| (cursor.row, cursor.column)),
            session.exited,
        );
        print!("{}", screen.text().trim_end_matches('\n'));
        println!();
    }
    Ok(())
}
