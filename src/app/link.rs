//! The app's link to the daemon: a thread that connects (starting the daemon
//! when needed) and then forwards everything the daemon says.

use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};

use crate::client::{Connection, ConnectionWriter};
use crate::daemon::DaemonConfig;
use crate::protocol::ServerMessage;

/// How long the daemon gets to come up before the app shows an error.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub enum LinkEvent {
    /// The daemon answers; requests go through the writer.
    Connected(ConnectionWriter),
    Message(ServerMessage),
    /// Never connected, or the connection dropped. Always the last event.
    Lost(String),
}

/// Connects in the background; the events arrive on the returned channel.
pub fn start(config: DaemonConfig) -> UnboundedReceiver<LinkEvent> {
    let (sender, receiver) = unbounded();
    let run = move || {
        let lost = |reason: String| {
            let _ = sender.unbounded_send(LinkEvent::Lost(reason));
        };
        let connection = std::env::current_exe()
            .and_then(|program| Connection::connect_or_start(&program, &config, CONNECT_TIMEOUT));
        let Connection { mut reader, writer } = match connection {
            Ok(connection) => connection,
            Err(error) => return lost(error.to_string()),
        };
        if sender.unbounded_send(LinkEvent::Connected(writer)).is_err() {
            return;
        }
        loop {
            match reader.recv() {
                Ok(Some(message)) => {
                    // The receiver is gone when the app reconnects or quits.
                    if sender.unbounded_send(LinkEvent::Message(message)).is_err() {
                        return;
                    }
                }
                Ok(None) => return lost("the daemon stopped".to_string()),
                Err(error) => return lost(format!("connection lost: {error}")),
            }
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("daemon-link".to_string())
        .spawn(run)
    {
        eprintln!("ruche: cannot start the link thread: {error}");
    }
    receiver
}
