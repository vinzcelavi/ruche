//! The app's link to the daemon: a thread that connects (starting the daemon
//! when needed) and then forwards everything the daemon says.

use std::io;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};

use crate::client::{Connection, ConnectionWriter};
use crate::daemon::DaemonConfig;
use crate::protocol::{
    ClientMessage, Match, PROMPTS_VERSION, SEARCH_VERSION, ServerMessage, SessionId,
};
use crate::screen::Screen;

/// How long the daemon gets to come up before the app shows an error.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long it gets to answer a request the user is waiting on.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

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

/// Sends one request on a connection of its own and blocks until `pick` finds
/// the answer among what the daemon says. `None` when the daemon hangs up, as
/// one from an older build does at a request it does not know.
fn ask<T>(
    config: &DaemonConfig,
    request: &ClientMessage,
    pick: impl Fn(ServerMessage) -> Option<T>,
) -> io::Result<Option<Result<T, String>>> {
    let mut connection = Connection::connect(&config.socket_path())?;
    connection.stream().set_read_timeout(Some(ANSWER_TIMEOUT))?;
    connection.send(request)?;
    loop {
        match connection.recv()? {
            Some(ServerMessage::Error { message }) => return Ok(Some(Err(message))),
            Some(message) => {
                if let Some(answer) = pick(message) {
                    return Ok(Some(Ok(answer)));
                }
            }
            None => return Ok(None),
        }
    }
}

/// Asks for the last prompts of a Claude tab, oldest first; the error is for
/// the user to read. Blocks until the daemon answers.
pub fn prompt_history(config: &DaemonConfig, id: SessionId) -> Result<Vec<String>, String> {
    let answer = ask(
        config,
        &ClientMessage::GetPromptHistory { id },
        |message| match message {
            ServerMessage::PromptHistory { prompts, .. } => Some(prompts),
            _ => None,
        },
    );
    match answer {
        Ok(Some(answer)) => answer,
        Ok(None) => Err(OLD_DAEMON.to_string()),
        Err(error) if error.kind() == io::ErrorKind::ConnectionReset => Err(OLD_DAEMON.to_string()),
        Err(error) => Err(format!("The daemon does not answer: {error}")),
    }
}

/// What the daemon can do: its `protocol::VERSION`, 0 for one from before there
/// was any. Blocks until the daemon answers.
pub fn version(config: &DaemonConfig) -> u32 {
    let answer = ask(
        config,
        &ClientMessage::GetVersion,
        |message| match message {
            ServerMessage::Version(version) => Some(version),
            _ => None,
        },
    );
    match answer {
        Ok(Some(Ok(version))) => version,
        _ => 0,
    }
}

/// What became of a request to scroll to a prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum PromptScroll {
    Done,
    NotFound,
    /// The daemon is from before there was such a request.
    OldDaemon,
}

/// Scrolls a tab to the last prompt that reads like `prompt`, `later` of them
/// left out. Blocks until the daemon answers.
pub fn scroll_to_prompt(
    config: &DaemonConfig,
    id: SessionId,
    prompt: String,
    later: usize,
) -> PromptScroll {
    if version(config) < PROMPTS_VERSION {
        return PromptScroll::OldDaemon;
    }
    let request = ClientMessage::ScrollToPrompt {
        id,
        prompt,
        later: later as u32,
    };
    let answer = ask(config, &request, |message| match message {
        ServerMessage::ScrolledToPrompt { found, .. } => Some(found),
        _ => None,
    });
    match answer {
        Ok(Some(Ok(true))) => PromptScroll::Done,
        _ => PromptScroll::NotFound,
    }
}

/// Looks for a text in a tab, its history included; the error is for the user
/// to read. Blocks until the daemon answers.
pub fn search(config: &DaemonConfig, id: SessionId, query: String) -> Result<Vec<Match>, String> {
    if version(config) < SEARCH_VERSION {
        return Err(NO_SEARCH.to_string());
    }
    let request = ClientMessage::Search { id, query };
    let answer = ask(config, &request, |message| match message {
        ServerMessage::Matches { matches, .. } => Some(matches),
        _ => None,
    });
    match answer {
        Ok(Some(answer)) => answer,
        _ => Err("The daemon does not answer".to_string()),
    }
}

/// What a tab shows at the moment, on screen or not. Blocks until the daemon
/// answers.
pub fn screen(config: &DaemonConfig, id: SessionId) -> Option<Screen> {
    let frame = ask(
        config,
        &ClientMessage::Attach { id },
        |message| match message {
            ServerMessage::Snapshot { frame, .. } => Some(frame),
            _ => None,
        },
    );
    let mut screen = Screen::default();
    screen.apply(frame.ok()??.ok()?);
    Some(screen)
}

const OLD_DAEMON: &str = "The prompt history needs a newer daemon: use “Quit and Stop All \
     Sessions” in the Ruche menu once, then open Ruche again.";

const NO_SEARCH: &str = "Needs “Quit and Stop All Sessions” once, for a newer daemon";

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_daemon_that_hangs_up_is_an_older_one() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("old-daemon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = DaemonConfig {
            settings_path: dir.join("settings.json"),
            state_dir: dir.clone(),
        };
        // Reads the request, does not understand it, leaves.
        let listener = UnixListener::bind(config.socket_path()).unwrap();
        let daemon = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 64]);
            }
        });
        assert_eq!(prompt_history(&config, 1), Err(OLD_DAEMON.to_string()));
        assert_eq!(version(&config), 0);
        let scroll = scroll_to_prompt(&config, 1, "fix it".to_string(), 0);
        assert_eq!(scroll, PromptScroll::OldDaemon);
        let matches = search(&config, 1, "fix it".to_string());
        assert_eq!(matches, Err(NO_SEARCH.to_string()));
        daemon.join().unwrap();
        // Nobody there at all.
        let error = prompt_history(&config, 1).unwrap_err();
        assert!(error.starts_with("The daemon does not answer"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
