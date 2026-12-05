//! Ruche: a macOS terminal that only shows terminals.
//!
//! One binary, four roles: the GPUI app (`ruche`), the session server
//! (`ruche daemon`), the Claude Code hook forwarder (`ruche hook <event>`) and
//! Claude Code's editor in Ruche's tabs (`ruche edit <file>`).

use std::process::ExitCode;

/// What the process was asked to be.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    App,
    Daemon,
    Hook { event: String },
    Edit { file: String },
}

const USAGE: &str = "usage: ruche [daemon | hook <event> | edit <file>]";

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Command, String> {
    let mut args = args.into_iter();
    let command = match args.next().as_deref() {
        None => Command::App,
        Some("daemon") => Command::Daemon,
        Some("hook") => match args.next() {
            Some(event) => Command::Hook { event },
            None => return Err("hook: missing <event>".to_string()),
        },
        Some("edit") => match args.next() {
            Some(file) => Command::Edit { file },
            None => return Err("edit: missing <file>".to_string()),
        },
        Some(other) => return Err(format!("unknown command: {other}")),
    };
    match args.next() {
        Some(extra) => Err(format!("unexpected argument: {extra}")),
        None => Ok(command),
    }
}

fn main() -> ExitCode {
    let command = match parse_args(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("ruche: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match command {
        Command::App => ruche::app::run(),
        Command::Daemon => return ExitCode::from(ruche::daemon::run()),
        Command::Hook { event } => ruche::hook::run(&event),
        Command::Edit { file } => return ExitCode::from(ruche::edit::run(&file)),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn no_argument_is_the_app() {
        assert_eq!(parse(&[]), Ok(Command::App));
    }

    #[test]
    fn daemon_hook_and_edit_are_recognized() {
        assert_eq!(parse(&["daemon"]), Ok(Command::Daemon));
        assert_eq!(
            parse(&["hook", "Stop"]),
            Ok(Command::Hook {
                event: "Stop".to_string()
            })
        );
        assert_eq!(
            parse(&["edit", "/tmp/prompt.md"]),
            Ok(Command::Edit {
                file: "/tmp/prompt.md".to_string()
            })
        );
    }

    #[test]
    fn bad_invocations_are_rejected() {
        assert!(parse(&["hook"]).is_err());
        assert!(parse(&["edit"]).is_err());
        assert!(parse(&["nope"]).is_err());
        assert!(parse(&["daemon", "extra"]).is_err());
    }
}
