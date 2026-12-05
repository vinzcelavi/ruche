//! `ruche edit <file>`: the editor Claude Code runs on ctrl-g in Ruche's tabs,
//! as their `$VISUAL`. Ruche's window opens the file in a draft; this waits
//! until the draft is sent back or closed, then Claude Code reads the file.

use crate::client::Connection;
use crate::daemon::DaemonConfig;
use crate::protocol::{ClientMessage, ServerMessage, SessionId};

/// Returns the exit code: Claude Code takes the file back only after a 0.
pub fn run(file: &str) -> u8 {
    match edit(file) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("ruche edit: {error}");
            1
        }
    }
}

fn edit(file: &str) -> Result<(), String> {
    let session: SessionId = std::env::var("RUCHE_SESSION_ID")
        .ok()
        .and_then(|id| id.parse().ok())
        .ok_or("not in a Ruche tab")?;
    let path = std::path::absolute(file)
        .map_err(|error| format!("{file}: {error}"))?
        .display()
        .to_string();
    let config = DaemonConfig::from_env();
    let mut connection = Connection::connect(&config.socket_path())
        .map_err(|error| format!("cannot reach Ruche's daemon: {error}"))?;
    connection
        .send(&ClientMessage::Edit {
            id: session,
            path: path.clone(),
        })
        .map_err(|error| format!("cannot reach Ruche's daemon: {error}"))?;
    // Claude Code has its terminal raw: a line feed alone would not go back
    // to the left.
    print!(
        "Editing in a Ruche draft: cmd-enter sends it back, closing it keeps the prompt as it \
         was.\r\n"
    );
    loop {
        match connection.recv() {
            Ok(Some(ServerMessage::EditDone { path: done })) if done == path => return Ok(()),
            Ok(Some(ServerMessage::Error { message })) => return Err(message),
            Ok(Some(_)) => {}
            Ok(None) => return Err("Ruche's daemon hung up".to_string()),
            Err(error) => return Err(format!("cannot hear from Ruche's daemon: {error}")),
        }
    }
}
