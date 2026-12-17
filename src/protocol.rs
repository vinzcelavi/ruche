//! What the app and the daemon say to each other over the Unix socket.
//!
//! Frames are a little-endian `u32` length followed by that many bytes of
//! `postcard`. The client never parses terminal output: it receives rendered
//! lines of cells.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::groups::Groups;
use crate::layout::SavedLayout;

pub type SessionId = u64;

/// What this build's daemon can do, for `ServerMessage::Version`. Bumped when
/// the app comes to need something an older daemon does not know.
pub const VERSION: u32 = 5;

/// The first version that opens tabs with an account.
pub const ACCOUNTS_VERSION: u32 = 1;

/// The first version that tells what the shells run (`WatchProcesses`).
pub const PROCESSES_VERSION: u32 = 2;

/// The first version that finds a prompt in the scrollback (`ScrollToPrompt`).
pub const PROMPTS_VERSION: u32 = 3;

/// The first version that searches the scrollback (`Search`).
pub const SEARCH_VERSION: u32 = 4;

/// The first version that tells what Claude does and the checklist it works
/// through (`WatchActivity`).
pub const ACTIVITY_VERSION: u32 = 5;

/// Upper bound on a frame's payload, to reject garbage lengths early.
const MAX_FRAME_LEN: u32 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionKind {
    /// Login shell that runs the `new_tab.command`, then stays.
    Claude,
    /// Plain login shell.
    Shell,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMessage {
    /// Asks for `ServerMessage::Sessions`.
    List,
    /// Starts a session; answered with `Created`. `cwd` defaults to the
    /// `new_tab.cwd` setting.
    Create {
        kind: SessionKind,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        /// For a Claude session, which of the `new_tab.accounts` setting to
        /// start it with. Last, and ignored by an older daemon: ask for its
        /// `Version` first.
        account: Option<String>,
    },
    /// Answered with a `Snapshot`, then `Update`s until `Detach`.
    Attach {
        id: SessionId,
    },
    Detach {
        id: SessionId,
    },
    Input {
        id: SessionId,
        bytes: Vec<u8>,
    },
    /// Cell sizes are in pixels.
    Resize {
        id: SessionId,
        cols: u16,
        rows: u16,
        cell_width: u16,
        cell_height: u16,
    },
    /// Moves the viewport by `delta` lines, positive towards the history.
    Scroll {
        id: SessionId,
        delta: i32,
    },
    /// Names the tab; the name then wins over the program's title. `None`
    /// goes back to the automatic title.
    Rename {
        id: SessionId,
        name: Option<String>,
    },
    /// Asks for `ServerMessage::Groups`, then `ServerMessage::Layout`.
    GetLayout,
    /// Has the daemon keep how the app divides its window, to find it again
    /// at the next launch.
    SetLayout {
        layout: Option<SavedLayout>,
    },
    /// Starts the session's command again in the same tab, once its process
    /// has exited. The client attaches again afterwards.
    Restart {
        id: SessionId,
    },
    /// Sets the tab order. Sessions left out keep their relative order after
    /// the listed ones; unknown ids are ignored.
    Reorder {
        ids: Vec<SessionId>,
    },
    /// Empties the screen and the scrollback, then has the program redraw.
    Clear {
        id: SessionId,
    },
    /// A Claude Code hook fired in a session (sent by `ruche hook`).
    Hook {
        id: SessionId,
        event: HookEvent,
        /// Claude Code's id for the conversation, when the payload had one.
        claude_session_id: Option<String>,
        /// What a notification says.
        message: Option<String>,
        /// Claude's working directory, which follows its `cd`s.
        cwd: Option<String>,
        /// Claude Code's configuration directory, where it keeps the history
        /// of the prompts. New fields go last, so that an older daemon, which
        /// stops reading before them, still understands the message.
        config_dir: Option<String>,
        /// What Claude is about to do, from a `PreToolUse`: "Run the tests".
        doing: Option<String>,
        /// The Markdown checklist a tool just edited, from a `PostToolUse`.
        checklist: Option<String>,
    },
    /// Stops every session and the daemon itself. The saved tabs stay: the
    /// next daemon recreates them.
    Shutdown,
    /// Hangs up the session's process group and forgets the session. Without
    /// `force`, a session whose shell is running something is left alone and
    /// the answer is `Busy`.
    Close {
        id: SessionId,
        force: bool,
    },
    // New variants go last: postcard numbers them by position, and a
    // `ruche hook` from a newer build may talk to an older daemon.
    /// Types `/add-dir <path>` at Claude Code's prompt in the tab, which then
    /// asks the user to confirm. Refused when only the shell runs there.
    AddDir {
        id: SessionId,
        path: String,
    },
    /// Has the daemon keep how the sidebar arranges the tabs.
    SetGroups {
        groups: Groups,
    },
    /// Asks for `ServerMessage::PromptHistory`.
    GetPromptHistory {
        id: SessionId,
    },
    /// Asks for `ServerMessage::Version`.
    GetVersion,
    /// Claude Code wants its prompt edited (sent by `ruche edit`, its
    /// `$VISUAL`): the file at `path` holds it. Answered with `EditDone` once
    /// the app is through with it, or with `Error` when no app is there.
    Edit {
        id: SessionId,
        path: String,
    },
    /// The app is through with the file of an `EditWanted`, which holds what
    /// Claude Code is to read back.
    EditDone {
        path: String,
    },
    /// Asks for `ServerMessage::Processes`, now and whenever it changes, for
    /// as long as the connection lasts.
    WatchProcesses,
    /// Scrolls to where Claude Code shows a prompt of its history, whose text
    /// is `prompt`: the last such prompt, `later` of them left out. Answered
    /// with `ScrolledToPrompt`.
    ScrollToPrompt {
        id: SessionId,
        prompt: String,
        later: u32,
    },
    /// Looks for a text, whatever its case, in the history and on the screen.
    /// Answered with `Matches`.
    Search {
        id: SessionId,
        query: String,
    },
    /// Asks for `ServerMessage::Activities`, now and whenever it changes, for
    /// as long as the connection lasts.
    WatchActivity,
}

/// What Claude is doing in a tab, as told by its hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaudeState {
    /// Working on a prompt.
    Working,
    /// Waiting for the user, to grant a permission for instance.
    Waiting,
    /// Finished its turn.
    Done,
}

impl ClaudeState {
    /// The state after a hook event, given the state before. `None` is "no
    /// Claude here, or nothing to say yet".
    pub fn after(previous: Option<ClaudeState>, event: HookEvent) -> Option<ClaudeState> {
        match event {
            HookEvent::SessionStart => previous,
            HookEvent::UserPromptSubmit => Some(ClaudeState::Working),
            // A tool ran: if Claude was waiting for a permission, it got it.
            HookEvent::PostToolUse if previous == Some(ClaudeState::Waiting) => {
                Some(ClaudeState::Working)
            }
            HookEvent::PostToolUse | HookEvent::PreToolUse => previous,
            HookEvent::Notification => Some(ClaudeState::Waiting),
            HookEvent::Stop => Some(ClaudeState::Done),
            HookEvent::SessionEnd => None,
        }
    }
}

/// The Claude Code hook events Ruche registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PostToolUse,
    Notification,
    Stop,
    SessionEnd,
    /// Last: `ruche hook` from a newer build may talk to an older daemon.
    PreToolUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMessage {
    /// Every session, in tab order. Sent on `List` and whenever the list or
    /// one of its entries changes.
    Sessions(Vec<SessionInfo>),
    Created {
        id: SessionId,
    },
    /// The whole visible screen: `frame.lines` has every row.
    Snapshot {
        id: SessionId,
        frame: Frame,
    },
    /// Only the rows that changed since the previous frame.
    Update {
        id: SessionId,
        frame: Frame,
    },
    /// The session's process ended; `status` is its exit code, `None` when a
    /// signal killed it.
    Exited {
        id: SessionId,
        status: Option<i32>,
    },
    /// The layout last given with `SetLayout`. It may name sessions that no
    /// longer exist.
    Layout(Option<SavedLayout>),
    /// Claude's state changed in a session. `message` is what Claude says
    /// when it starts waiting.
    Status {
        id: SessionId,
        state: Option<ClaudeState>,
        message: Option<String>,
    },
    /// `Close` without `force` was refused: `process` runs in the session.
    Busy {
        id: SessionId,
        process: String,
    },
    /// A request could not be honored.
    Error {
        message: String,
    },
    /// How the sidebar arranges the tabs, as last given with `SetGroups`.
    /// Sent unasked along with `Layout`: an app that does not get it talks
    /// to an older daemon, which cannot keep groups.
    Groups(Groups),
    /// The last prompts of the Claude conversation in the tab, oldest first.
    PromptHistory {
        id: SessionId,
        prompts: Vec<String>,
    },
    /// The daemon's `VERSION`. One too old to have any hangs up instead.
    Version(u32),
    /// The prompt of Claude Code in the tab is to be edited: the file at
    /// `path` holds it. Answered with `ClientMessage::EditDone`.
    EditWanted {
        id: SessionId,
        path: String,
    },
    /// The edit of the file at `path` is over, for the `ruche edit` that
    /// waits.
    EditDone {
        path: String,
    },
    /// The process each session's shell runs in the foreground, for the
    /// clients that sent `WatchProcesses`. A session left out runs nothing.
    Processes(Vec<(SessionId, String)>),
    /// Whether the prompt was found, and the viewport moved to it.
    ScrolledToPrompt {
        id: SessionId,
        found: bool,
    },
    /// Where the text of a `Search` is, from the top.
    Matches {
        id: SessionId,
        matches: Vec<Match>,
    },
    /// What Claude does in each session, for the clients that sent
    /// `WatchActivity`. A session left out tells nothing.
    Activities(Vec<Activity>),
}

/// What Claude does in a session, as its hooks tell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub id: SessionId,
    /// What Claude is about to do, while it works: "Run the tests".
    pub doing: Option<String>,
    /// The Markdown checklist Claude last edited in this conversation.
    pub checklist: Option<String>,
    /// How many times it was edited: each edit may tick a point.
    pub checklist_edits: u32,
}

/// A cell of the history or of the screen, rows counted from the top of the
/// history: a row keeps its number as the output goes on, until the history is
/// full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub row: u32,
    pub column: u16,
}

/// The first and the last cell of a text that was searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Match {
    pub start: HistoryPoint,
    pub end: HistoryPoint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub kind: SessionKind,
    /// What the tab shows.
    pub title: String,
    pub cwd: String,
    /// `None` while running, then the exit code (`None` if killed by a signal).
    pub exited: Option<Option<i32>>,
    pub claude_state: Option<ClaudeState>,
}

/// Screen content and the state the client needs to draw it and encode input.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    /// `(row, content)`, rows counted from the top of the viewport.
    pub lines: Vec<(u16, Line)>,
    /// `None` when hidden or scrolled out of view.
    pub cursor: Option<Cursor>,
    pub mode: Mode,
    /// How many lines the viewport is scrolled back.
    pub display_offset: u32,
    pub history_size: u32,
}

/// One row; trailing blank cells are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// The row continues on the next one (soft wrap), so copying both must
    /// not insert a line break.
    pub wrapped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    pub c: char,
    /// Combining characters stacked on `c`.
    pub zerowidth: Vec<char>,
    pub fg: Color,
    pub bg: Color,
    /// Bit set of the `flags` constants.
    pub flags: u16,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            c: ' ',
            zerowidth: Vec::new(),
            fg: Color::Foreground,
            bg: Color::Background,
            flags: 0,
        }
    }
}

/// Cell attributes.
pub mod flags {
    pub const BOLD: u16 = 1 << 0;
    pub const ITALIC: u16 = 1 << 1;
    pub const UNDERLINE: u16 = 1 << 2;
    pub const INVERSE: u16 = 1 << 3;
    pub const DIM: u16 = 1 << 4;
    pub const HIDDEN: u16 = 1 << 5;
    pub const STRIKEOUT: u16 = 1 << 6;
    /// First half of a double-width character.
    pub const WIDE: u16 = 1 << 7;
    /// Second half of a double-width character; draws nothing.
    pub const WIDE_SPACER: u16 = 1 << 8;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Color {
    /// The theme's terminal foreground.
    Foreground,
    /// The theme's terminal background.
    Background,
    /// 0-15 are the theme's ANSI colors, the rest the xterm 256-color palette.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub row: u16,
    pub column: u16,
    pub shape: CursorShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
}

/// Terminal modes that change how the client encodes keys and mouse events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub focus_in_out: bool,
    pub alt_screen: bool,
    /// On the alternate screen, the wheel sends arrow keys.
    pub alternate_scroll: bool,
    pub mouse_report_click: bool,
    pub mouse_drag: bool,
    pub mouse_motion: bool,
    pub sgr_mouse: bool,
    pub utf8_mouse: bool,
}

/// Writes one frame.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, message: &T) -> io::Result<()> {
    let payload = postcard::to_stdvec(message).map_err(io::Error::other)?;
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|len| *len <= MAX_FRAME_LEN)
        .ok_or_else(|| io::Error::other("frame too large"))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

/// Reads one frame; `Ok(None)` when the peer closed the stream between frames.
pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> io::Result<Option<T>> {
    let mut len = [0u8; 4];
    let mut filled = 0;
    while filled < len.len() {
        match reader.read(&mut len[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let len = u32::from_le_bytes(len);
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    postcard::from_bytes(&payload)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame() -> Frame {
        Frame {
            cols: 80,
            rows: 24,
            lines: vec![(
                3,
                Line {
                    wrapped: false,
                    cells: vec![
                        Cell {
                            c: 'é',
                            fg: Color::Indexed(1),
                            ..Cell::default()
                        },
                        Cell {
                            c: '漢',
                            zerowidth: vec!['\u{301}'],
                            fg: Color::Rgb(1, 2, 3),
                            bg: Color::Indexed(200),
                            flags: flags::WIDE | flags::BOLD,
                        },
                    ],
                },
            )],
            cursor: Some(Cursor {
                row: 3,
                column: 2,
                shape: CursorShape::Beam,
            }),
            mode: Mode {
                bracketed_paste: true,
                sgr_mouse: true,
                ..Mode::default()
            },
            display_offset: 12,
            history_size: 400,
        }
    }

    fn groups() -> Groups {
        let mut groups = Groups::default();
        groups.add_project("/Users/someone/code/ruche".to_string());
        groups.place(7, &crate::groups::Section::Pinned);
        groups
    }

    #[test]
    fn messages_round_trip_through_frames() {
        let client = vec![
            ClientMessage::List,
            ClientMessage::Create {
                kind: SessionKind::Claude,
                cwd: Some("/tmp".to_string()),
                cols: 80,
                rows: 24,
                account: Some("work".to_string()),
            },
            ClientMessage::Attach { id: 7 },
            ClientMessage::Detach { id: 7 },
            ClientMessage::Input {
                id: 7,
                bytes: vec![0, 27, 255],
            },
            ClientMessage::Resize {
                id: 7,
                cols: 120,
                rows: 40,
                cell_width: 8,
                cell_height: 17,
            },
            ClientMessage::Scroll { id: 7, delta: -3 },
            ClientMessage::Clear { id: 7 },
            ClientMessage::GetLayout,
            ClientMessage::SetLayout {
                layout: Some(SavedLayout {
                    root: crate::layout::Layout::Pane(7),
                    focused: 7,
                }),
            },
            ClientMessage::Hook {
                id: 7,
                event: HookEvent::Notification,
                claude_session_id: Some("3f2c9d1e".to_string()),
                message: Some("Claude needs your permission".to_string()),
                cwd: Some("/Users/someone/code/ruche".to_string()),
                config_dir: Some("/Users/someone/.claude".to_string()),
                doing: None,
                checklist: None,
            },
            ClientMessage::Shutdown,
            ClientMessage::Restart { id: 7 },
            ClientMessage::Reorder { ids: vec![3, 1, 2] },
            ClientMessage::Rename {
                id: 7,
                name: Some("notes".to_string()),
            },
            ClientMessage::Close {
                id: u64::MAX,
                force: true,
            },
            ClientMessage::AddDir {
                id: 3,
                path: "/Users/someone/code/other repo".to_string(),
            },
            ClientMessage::SetGroups { groups: groups() },
            ClientMessage::GetPromptHistory { id: 7 },
            ClientMessage::GetVersion,
            ClientMessage::Edit {
                id: 7,
                path: "/tmp/claude-prompt.md".to_string(),
            },
            ClientMessage::EditDone {
                path: "/tmp/claude-prompt.md".to_string(),
            },
            ClientMessage::WatchProcesses,
            ClientMessage::ScrollToPrompt {
                id: 1,
                prompt: "fix it".to_string(),
                later: 2,
            },
            ClientMessage::Search {
                id: 1,
                query: "é".to_string(),
            },
            ClientMessage::WatchActivity,
        ];
        let server = vec![
            ServerMessage::Sessions(vec![SessionInfo {
                id: 1,
                kind: SessionKind::Shell,
                title: "zsh".to_string(),
                cwd: "/Users/someone/code".to_string(),
                exited: Some(None),
                claude_state: Some(ClaudeState::Waiting),
            }]),
            ServerMessage::Created { id: 2 },
            ServerMessage::Snapshot {
                id: 2,
                frame: sample_frame(),
            },
            ServerMessage::Update {
                id: 2,
                frame: Frame::default(),
            },
            ServerMessage::Exited {
                id: 2,
                status: Some(-1),
            },
            ServerMessage::Status {
                id: 2,
                state: Some(ClaudeState::Done),
                message: None,
            },
            ServerMessage::Layout(None),
            ServerMessage::Busy {
                id: 2,
                process: "vim".to_string(),
            },
            ServerMessage::Error {
                message: "no such session".to_string(),
            },
            ServerMessage::Groups(groups()),
            ServerMessage::PromptHistory {
                id: 2,
                prompts: vec!["fix the \"flaky\" test\nplease".to_string()],
            },
            ServerMessage::Version(VERSION),
            ServerMessage::EditWanted {
                id: 2,
                path: "/tmp/claude-prompt.md".to_string(),
            },
            ServerMessage::EditDone {
                path: "/tmp/claude-prompt.md".to_string(),
            },
            ServerMessage::Processes(vec![(2, "cargo".to_string())]),
            ServerMessage::ScrolledToPrompt { id: 1, found: true },
            ServerMessage::Matches {
                id: 1,
                matches: vec![Match {
                    start: HistoryPoint { row: 3, column: 79 },
                    end: HistoryPoint { row: 4, column: 2 },
                }],
            },
            ServerMessage::Activities(vec![Activity {
                id: 1,
                doing: Some("Run the tests".to_string()),
                checklist: Some("/Users/someone/code/docs/TODO.md".to_string()),
                checklist_edits: 3,
            }]),
        ];

        let mut wire = Vec::new();
        for message in &client {
            write_frame(&mut wire, message).unwrap();
        }
        for message in &server {
            write_frame(&mut wire, message).unwrap();
        }
        let mut reader = wire.as_slice();
        for message in &client {
            assert_eq!(
                read_frame::<_, ClientMessage>(&mut reader)
                    .unwrap()
                    .as_ref(),
                Some(message)
            );
        }
        for message in &server {
            assert_eq!(
                read_frame::<_, ServerMessage>(&mut reader)
                    .unwrap()
                    .as_ref(),
                Some(message)
            );
        }
        assert_eq!(read_frame::<_, ServerMessage>(&mut reader).unwrap(), None);
    }

    #[test]
    fn claude_state_follows_the_hooks() {
        use ClaudeState::{Done, Waiting, Working};
        use HookEvent::*;
        let run = |events: &[HookEvent]| {
            events
                .iter()
                .fold(None, |state, event| ClaudeState::after(state, *event))
        };
        assert_eq!(run(&[SessionStart]), None);
        assert_eq!(run(&[SessionStart, UserPromptSubmit]), Some(Working));
        assert_eq!(run(&[UserPromptSubmit, PostToolUse]), Some(Working));
        assert_eq!(run(&[UserPromptSubmit, Notification]), Some(Waiting));
        // The permission is granted, the tool runs, work goes on.
        assert_eq!(
            run(&[UserPromptSubmit, Notification, PostToolUse]),
            Some(Working)
        );
        assert_eq!(run(&[UserPromptSubmit, PostToolUse, Stop]), Some(Done));
        // A tool finishing late does not undo "done".
        assert_eq!(run(&[UserPromptSubmit, Stop, PostToolUse]), Some(Done));
        // Left alone, Claude reminds the user: waiting again.
        assert_eq!(run(&[UserPromptSubmit, Stop, Notification]), Some(Waiting));
        assert_eq!(run(&[UserPromptSubmit, Stop, SessionEnd]), None);
    }

    #[test]
    fn truncated_and_oversized_frames_are_errors() {
        let mut wire = Vec::new();
        write_frame(&mut wire, &ClientMessage::Attach { id: 300 }).unwrap();

        let cut_in_payload = &wire[..wire.len() - 1];
        assert!(read_frame::<_, ClientMessage>(&mut &cut_in_payload[..]).is_err());
        let cut_in_length = &wire[..2];
        assert!(read_frame::<_, ClientMessage>(&mut &cut_in_length[..]).is_err());

        let oversized = u32::MAX.to_le_bytes();
        assert!(read_frame::<_, ClientMessage>(&mut &oversized[..]).is_err());

        let garbage = [1u8, 0, 0, 0, 0xff];
        assert!(read_frame::<_, ClientMessage>(&mut &garbage[..]).is_err());
    }
}
