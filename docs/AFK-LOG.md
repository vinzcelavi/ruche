# AFK log

## Session 2026-11-28 09:46

- Branch: `afk/2026-11-28-0946`
- Start: 2026-11-28 09:46
- Scope: no argument, work down `docs/TODO.md` until it is exhausted or a stop
  condition is hit.
- Language convention: the session hook asks to confirm it before the first
  source file; nobody can answer, and `CLAUDE.md` + `docs/BRIEF.md` already
  settle it (everything in English), so that is what is used.

### Items

- **M0 scaffold — done.** `Cargo.toml`, `Cargo.lock`, `src/main.rs`. Resolved
  versions: `gpui` 0.2.2, `alacritty_terminal` 0.26.0. Argument parsing with
  plain `std::env::args` (three commands do not justify `clap`); the three
  roles are stubs that print "not implemented yet". Checks green (3 tests).
- **M0 theme loading — done.** `src/lib.rs`, `src/theme.rs`. The crate is now
  a library plus a thin binary, so integration tests can reach the modules.
  Colors are stored as `gpui::Rgba`. Every key Ruche reads is required: a
  theme missing one is rejected with the key name (see "To validate").
- **M0 settings — done.** `src/settings.rs`, `assets/settings/default.jsonc`.
  Hand-written JSONC stripper (comments, trailing commas) instead of a
  dependency. A malformed user file, or one value of the wrong type, discards
  the whole user file and falls back to the defaults; the error goes to stderr.
  `~` is expanded in `new_tab.cwd` and `terminal.shell.program`. Unknown
  keys are ignored. 6 unit tests.
- **M0 fonts — done.** `src/fonts.rs`, `tests/fonts.rs`, `Cargo.toml`. The 8
  vendored faces are embedded with `include_bytes!`. GPUI's test platform has a
  no-op text system, so the check is an integration test without the harness
  (`harness = false`): it runs a headless `Application` on the main thread and
  asserts that both families are listed after registration.
- **M0 empty window — done, not checked visually.** `src/app.rs`,
  `src/main.rs`, `src/theme.rs`, `src/settings.rs`. Blurred window background
  from `background.appearance`, transparent title bar with the traffic lights
  at (9, 9) as in Zed, sidebar of `sidebar.width` in `panel.background` with a
  right `border`, main area in `terminal.background`. `cmd-q` and a minimal
  app menu are wired already. An unknown theme name falls back to Mocha;
  `theme.mode: "system"` is treated as dark until M7.
- **M1 session — done.** `src/daemon/mod.rs`, `src/daemon/session.rs`,
  `Cargo.toml` (+ `libc`). PTY from `alacritty_terminal::tty` (not
  `portable-pty`), master switched back to blocking for a plain reader thread.
  The thread feeds the `vte` processor under the session lock, writes back the
  terminal's answers (cursor position report, device attributes) and reaps the
  exit code at end of file. Title from OSC 0/2 is tracked. Tests run `/bin/sh`
  scripts: output, exit code, cwd, env, size, input echo, resize, CPR answer.
  Known gap, handled with the `Update` frames: a synchronized update (mode
  2026) that the program never closes stays buffered until more bytes come.
- **M1 protocol — done.** `src/protocol.rs`, `Cargo.toml` (+ `postcard`).
  `postcard` picked over `bincode`. Frames: u32 little-endian length, 64 MiB
  cap. Screen content travels as rows of cells with trailing blanks trimmed;
  colors are `Foreground` / `Background` / `Indexed` / `Rgb`, resolved against
  the theme by the client. Differences from the brief's sketch: `Detach`
  carries an id (several sessions can be attached at once, needed for splits);
  `Create` carries the initial size and is answered with `Created { id }`; the
  title travels in `Sessions` rather than in the frames. `Rename`, `Reorder`,
  `SetLayout` and `Status` come with the milestones that use them.
- **M1 socket server — done.** `src/daemon/server.rs`, `src/daemon/log.rs`,
  `src/client.rs`, `src/paths.rs`, `tests/daemon.rs`. Single instance through
  an exclusive `flock` on `daemon.lock`, held for the daemon's life; holding it
  proves any leftover `daemon.sock` is stale, so it is removed and rebound. A
  second `ruche daemon` exits 0 after logging that one already runs. The
  daemon points its own stdout/stderr at `daemon.log` (restarted past 1 MiB).
  Threads, no async runtime: one reader and one writer thread per client.
  `RUCHE_STATE_DIR` moves the state directory, like `RUCHE_CONFIG_DIR`. Tests
  use directories under `target/tmp`. Two test assertions were flaky because a
  parallel test forking a child briefly holds copies of descriptors; the tests
  now tolerate that window (not a daemon bug).
- **M1 requests — done.** `src/daemon/server.rs`, `src/daemon/session.rs`,
  `src/daemon/screen.rs`, `tests/daemon.rs`. `Create` builds the command line
  from the settings: `<shell> -l -i`, and for a Claude tab
  `<shell> -l -i -c '<command>; exec <shell> -l -i'`, with `RUCHE_SESSION_ID`,
  `TERM=xterm-256color`, `COLORTERM=truecolor`. `Attach` answers with a full
  `Snapshot` taken under the session lock and registers the client as a
  subscriber. `Input` snaps a scrolled-back viewport to the bottom. `Sessions`
  is broadcast to every client when a session is created, closed, exits or
  changes title; the title is the OSC one, else the cwd's basename. Unknown
  ids and impossible sizes are answered with `Error`.
- **M1 update frames — done.** `src/daemon/session.rs`, `src/screen.rs` (the
  client's `Screen`, which applies frames), plus a `cargo fmt` pass over the
  files written so far. One update thread per session: it wakes on a change,
  sleeps 8 ms so that more changes pile up, then sends the rows reported by
  `Term::damage()` (all rows on full damage: resize, scroll) with cursor,
  modes, display offset and history size, and resets the damage. The same
  thread ends a synchronized update (mode 2026) whose timeout expired. With no
  subscriber nothing is built; damage accumulates and attaching snapshots.
  Tests: an update for one typed line carries at most 3 rows; 3000 scrolled
  lines produce far fewer frames; a viewer that applied every update ends up
  equal to a fresh snapshot; scroll, resize and the sync timeout reach it.
- **M1 integration tests — done.** `tests/daemon.rs`. In-process daemon on a
  directory under `target/tmp`, settings pointing at `/bin/sh` and a fake
  `new_tab.command`; the real `claude` is never started. Covered through the
  socket: output in the snapshot, input echoed by `cat`, the shell staying
  after the command ends, resize seen by `stty size`, close ending the
  process, a second client and a reattach seeing the same screen, silence
  while detached, exit code broadcast. One run in 15 failed at first: a test
  client that had just connected could miss a broadcast sent before the daemon
  registered it. Test clients now do a `List` round trip right after
  connecting (the app should do the same); 60 runs in a row then passed.
- **M2 connect — done.** `src/client.rs`, `src/app/mod.rs` (was `src/app.rs`),
  `src/app/link.rs`, `src/app/workspace.rs`, `src/daemon/server.rs`,
  `tests/daemon.rs`, `Cargo.toml` (+ `futures`). `connect_or_start` tries the
  socket, otherwise spawns `<current exe> daemon` in its own session
  (`setsid`, stdio on /dev/null, the daemon opens its log itself) and retries
  with a 10 → 200 ms backoff for 5 s. A link thread forwards the daemon's
  messages to the workspace over a channel. The main area shows "Connecting to
  the daemon…", or the error with the log path and a Retry button; a dropped
  connection lands in the same error state. The daemon now writes its pid in
  `daemon.lock`. Tests: auto-start with the real binary, reuse by a second
  client, own session, missing or silent program. Trial run: the app started
  the daemon, which stayed alive after the app was killed.
- **M2 rendering — done, not checked visually.** `src/app/terminal_view.rs`,
  `src/spans.rs`, `src/theme.rs`, `src/app/workspace.rs`, `src/app/mod.rs`,
  `Cargo.toml` (dev-dependency on `gpui` with `test-support`). The workspace
  attaches the first session (creating one on an empty daemon) and feeds the
  frames to a `TerminalView`, which paints on a `canvas`: merged background
  rectangles, then text. ASCII cells of one style are shaped as one run; every
  other character (wide, symbols, combining marks) is shaped alone at its
  cell, so a fallback font cannot shift the rest of the row. Colors: theme
  ANSI 0-15, xterm cube and gray ramp, truecolor; inverse, dim (theme dim
  colors, else 70 % alpha), hidden, bold, italic, underline, strikeout. Cursor:
  block (character redrawn in the background color), beam, underline, hollow
  box when the view has no focus; color from `players[0].cursor`. Unit tests
  on colors and span layout, and a paint smoke test in GPUI's test window
  (which draws nothing). Trial run: session created, no error, no crash.
- **M2 keyboard — done.** `src/keys.rs`, `src/app/terminal_view.rs`,
  `src/app/workspace.rs`, `src/app/mod.rs`, `src/protocol.rs` (+ `Clear`),
  `src/daemon/session.rs`, `src/daemon/server.rs`, `src/settings.rs`,
  `assets/settings/default.jsonc`. Special keys are encoded by a pure function
  (xterm sequences, application cursor mode, modifier parameters, control
  characters). Printable keys are not handled on key down: their text arrives
  through GPUI's text input handler, which gives dead keys, option characters
  and input methods; text being composed is drawn underlined at the cursor.
  IME was cheap, so it is in. `cmd-v` pastes (bracketed when the program asked
  for it, escape characters stripped), `cmd-k` asks the daemon to clear screen
  and scrollback and to send a form feed. `cmd-c` is wired with the selection
  item. The view emits requests as GPUI events; the workspace owns the
  socket. Tests: 6 on the encoding, 2 GPUI tests simulating keystrokes, typed
  text, paste, clear and a dead-key composition.
- **M2 resize — done.** `src/app/terminal_view.rs`. At prepaint the view
  measures the cell (advance of `m` in the buffer font, rounded line height),
  counts the whole cells that fit in its bounds and emits `Resize` when the
  count differs from the last one sent, so the first paint after attaching
  always announces the size. Tests: the cell count, silence on a repaint at
  the same size, a new `Resize` after the window is resized.
- **M2 wheel, mouse, selection, copy — done.** `src/mouse.rs`,
  `src/selection.rs`, `src/app/terminal_view.rs`, `src/app/mod.rs`,
  `src/protocol.rs` (`Line.wrapped`), `src/daemon/screen.rs`, and the test
  fixtures of `src/spans.rs` / `src/screen.rs`. Wheel: whole lines
  (fractions accumulate) go to `Scroll`; on the alternate screen with
  alternate scroll they become arrow keys; a program tracking the mouse gets
  wheel reports. Mouse reports: SGR and legacy encodings, press / release /
  drag / motion according to the modes, one report per cell crossed. Selection
  by drag, double click (word, extends by words) and triple click (line),
  painted with `players[0].selection`; `cmd-c` copies, joining soft-wrapped
  rows without a line break (the daemon now flags them). Tests: 3 on
  selection text, 3 on mouse encoding, 5 GPUI tests simulating drags, clicks,
  wheel and `cmd-c`.
- **M2 visual check — not checked visually.** `examples/dump_sessions.rs`,
  `src/app/workspace.rs`, `src/app/terminal_view.rs`, `src/app/mod.rs`.
  `CGPreflightScreenCaptureAccess()` answers false for the terminal running
  Claude Code (screen unlocked, display awake), so no screenshot was taken and
  nothing was saved in `docs/`. Instead, `cargo run --example dump_sessions`
  prints what the daemon holds for each session (size, title, screen text).
  Run next to the real app it showed the session stuck at 80x24, which
  exposed a bug: `Created` arriving after `Sessions` made `activate` drop the
  view it had just shown, leaving the terminal area empty. Fixed, with a
  workspace test against an in-process daemon (session created, shown,
  resized from 80x24; error state when the daemon stops). After the fix the
  real app negotiates 119x37 for its 1100x720 window, which matches the cell
  metrics (7.2 x 19 px), and the dump shows the shell prompt. What nobody has
  looked at yet: colors, blur, font rendering, cursor, selection highlight.
- **M3 sidebar — done, not checked visually.** `src/app/sidebar.rs`,
  `src/app/workspace.rs`, `src/app/terminal_view.rs`, `src/app/mod.rs`. One
  row per session in the daemon's order; the active one uses
  `element.selected` and `text`, the others `text.muted` with
  `element.hover`; long titles are cut with an ellipsis; the list scrolls.
  Clicking a row attaches that session (and detaches the previous one). The
  `+` button at the bottom asks for a new session at the current grid size.
  GPUI test with an in-process daemon and a fake command: clicking `+` adds a
  Claude tab and shows it, clicking tabs switches the screen back and forth.
- **M3 new tabs — done.** `src/app/workspace.rs`, `src/app/mod.rs`. `cmd-t`
  and `cmd-shift-t` are GPUI actions handled by the workspace (also in a
  "File" menu); all shortcuts are now bound in one `bind_keys` function. The
  workspace has its own focus handle, which takes the keyboard whenever no
  terminal is on screen, so the shortcuts work in the connecting and error
  states too. Test with `new_tab.command = "echo fake claude"` and `/bin/sh`:
  `cmd-t` adds a Claude tab showing the fake output, typing in it reaches the
  shell that stays afterwards, `cmd-shift-t` adds a plain shell tab.
- **M3 close and switch — done.** `src/protocol.rs` (`Close.force`, `Busy`),
  `src/daemon/session.rs`, `src/daemon/server.rs`, `src/app/workspace.rs`,
  `src/app/mod.rs`, `tests/daemon.rs`. The daemon decides whether a tab is
  busy: the terminal's foreground process group (`tcgetpgrp` on the PTY) is
  not the session's shell; the process name comes from `proc_name`. `cmd-w`
  sends a non-forced `Close`; on `Busy` the app asks "Close ‹title›? ‹process›
  is still running in this tab and will be stopped." and forces the close
  on confirmation. `cmd-1`…`cmd-9`, `cmd-shift-[` / `cmd-shift-]` (bound
  both as written and as `cmd-{` / `cmd-}`). Tests: foreground detection on
  a real PTY, `Busy` through the socket, and two workspace tests (switching;
  cancel / confirm / idle close / last tab closed).
- **M3 titles and rename — done.** `src/protocol.rs` (`Rename`),
  `src/daemon/session.rs`, `src/daemon/server.rs`, `src/app/name_editor.rs`,
  `src/app/workspace.rs`, `src/app/sidebar.rs`, `src/app/mod.rs`,
  `tests/daemon.rs`. Title precedence in the daemon: the user's name, then
  the program's OSC 0/2 title, then the cwd's basename. Double-clicking a tab
  swaps its label for a small editor (GPUI has no text field; this one goes
  through the platform text input, so accents and dead keys work) holding the
  current title, selected. Tests: precedence through the socket (OSC title,
  manual name surviving a later OSC title, blank name restoring the
  automatic title) and a GPUI test double-clicking a tab, typing "résumé",
  cancelling with escape and clearing the name.
- **M3 reorder — done.** `src/protocol.rs` (`Reorder`),
  `src/daemon/server.rs`, `src/app/sidebar.rs`, `src/app/workspace.rs`,
  `tests/daemon.rs`. The daemon owns the order: `Reorder { ids }` sorts its
  session list (listed ids first, the rest in their previous order) and
  broadcasts `Sessions`; the app shows whatever order comes back, without an
  optimistic local move. Tests: permutation, partial list and unknown ids
  through the socket, order seen by a client connecting later; GPUI test
  dragging tabs down, up and into the empty space.
- **M3 exited tabs — done, not checked visually.** `src/protocol.rs`
  (`Restart`), `src/daemon/server.rs`, `src/app/workspace.rs`,
  `src/app/sidebar.rs`, `tests/daemon.rs`. `Restart` spawns the session's
  command again under the same id, keeping kind, directory, name, size and
  place in the list; the client attaches again to get the new screen. A late
  exit event of the previous process is ignored. Tests: exit code kept and
  shown, restart running the command again with id and name preserved,
  restart refused on a live session, plain shell closing on `exit` but
  staying on `exit 5`; GPUI test exiting a Claude tab's shell, clicking
  Restart, then Close.
- **M4 quit and relaunch — done; the manual check is yours.**
  `tests/daemon.rs`, `src/app/workspace.rs`, `src/client.rs`. Nothing new
  was needed in the daemon: sessions never depended on a client. Daemon-level
  test: a client makes three tabs, renames one, reorders, types, disconnects;
  a new client finds the same ids, order and titles, each snapshot equals the
  screen the first client had, the same pids are alive and still answer.
  App-level test: a workspace window is closed and a new one opened on the
  same daemon; same tabs, order, titles and screen, and the shell answers.
  Dropping the connection's writer now shuts the socket down, so a closed
  window really disconnects. With the real binaries (isolated directory): app
  started, killed, started again; the session dump is identical all three
  times and the daemon log shows the single process started once. Not done:
  looking at the window before and after ("manual check" in the TODO).
- **M4 sessions.json — done.** `src/daemon/store.rs`,
  `src/daemon/server.rs`, `src/daemon/session.rs`, `src/daemon/mod.rs`,
  `tests/daemon.rs`. Every change to the tabs (create, close, rename,
  reorder, restart, exit, title, directory) goes through one `announce`,
  which writes the file (temporary file + rename, skipped when the JSON is
  unchanged) and then broadcasts `Sessions`. A ticker thread refreshes each
  shell's working directory every second (`proc_pidinfo`). Tests: file round
  trip, damaged / foreign-version files, the directory being followed on a
  real PTY, and an integration test reading `sessions.json` after create,
  rename, reorder, `cd`, close and daemon shutdown.
- **M4 restore — done.** `src/daemon/server.rs`, `tests/daemon.rs`. At start
  the daemon reads `sessions.json` and spawns each saved tab again under its
  saved id, in order, with its name and directory; new ids continue after
  the highest restored one. For a Claude tab with a known conversation the
  command becomes `<new_tab.command> --resume '<id>'`; `Restart` of an
  exited Claude tab does the same. Tests (fake command only): a hand-written
  file restored with ids, order, kinds, names, `--resume abc-123` on screen,
  the shell back in its directory, the fallback for a missing directory;
  tabs coming back with new processes after a daemon stop and start; an
  unreadable file set aside. The conversation ids themselves only exist once
  M5's hooks report them.
- **M4 quit menu — done.** `src/protocol.rs` (`Shutdown`),
  `src/daemon/server.rs`, `src/client.rs`, `src/app/workspace.rs`,
  `src/app/mod.rs`, `tests/daemon.rs`. "Quit Ruche" (`cmd-q`) only quits the
  app. "Quit and Stop All Sessions" sends `Shutdown` first: the daemon hangs
  up on its clients, hangs up every session (SIGHUP, SIGKILL after the grace
  period), removes its socket, waits for the processes and exits. It has no
  shortcut. `sessions.json` is kept, so the tabs come back at the next
  launch (see the "stopped is not closed" decision above). The app now
  collects the daemon it started if that daemon ends first, so no zombie is
  left. Tests: with the real binary, daemon and session processes gone,
  socket removed, tab still on file; workspace test of the same through the
  app.
- **M5 hooks plumbing — done.** `src/hook.rs`, `src/daemon/claude.rs`,
  `src/daemon/server.rs`, `src/daemon/mod.rs`, `src/protocol.rs` (`Hook`,
  `HookEvent`), `src/settings.rs`, `assets/settings/default.jsonc`,
  `src/main.rs`, `src/lib.rs`, `tests/daemon.rs`, `src/app/workspace.rs`
  (test settings). At start the daemon writes `claude-settings.json` in its
  state directory, declaring one command hook per event:
  `'<ruche binary>' hook <Event>`. Claude tabs get `--settings <that file>`;
  `~/.claude/settings.json` is never read or written. Sessions also get
  `RUCHE_STATE_DIR`, so the hook talks to the daemon that owns the tab.
  `ruche hook` reads at most 1 MiB of stdin, ignores what it does not
  understand, prints nothing, and always exits 0; with no daemon the socket
  connection fails at once. The daemon already records the conversation id
  carried by any hook and saves it. Tests: payload parsing for the six
  events and for garbage; an integration test with a script standing in for
  Claude (it receives `--settings`, fires `SessionStart` through the real
  `ruche hook`, the id lands in `sessions.json`, and the next daemon starts
  it with `--resume conv-1`); the hook binary silent and quick with no
  daemon, no session, an unknown event, garbage, an unknown session.
- **M5 status — done.** `src/protocol.rs` (`ClaudeState`, `Status`,
  `SessionInfo.claude_state`), `src/daemon/server.rs`,
  `src/daemon/session.rs`, `src/app/workspace.rs`, `tests/daemon.rs`. One
  pure function maps (state, hook event) to the next state: prompt → working,
  notification → waiting, tool finished while waiting → working, stop → done,
  session end or process exit → none. On a change the daemon broadcasts
  `Status { id, state, message }` (the notification's text when waiting),
  then the usual `Sessions`; events that change nothing are silent. The
  status is not saved: after a restart a tab has none until Claude speaks.
  Tests: the state machine, and an integration test firing the real
  `ruche hook` for a whole turn and reading the broadcasts as a second
  client.
- **M5 sidebar dot — done, not checked visually.** `src/app/sidebar.rs`,
  `src/app/workspace.rs`. Tests: the color of each state, and a GPUI test
  sending the hook messages and drawing the sidebar in each state.
- **M5 notifications — done, never seen for real.**
  `src/app/notifications.rs`, `src/app/workspace.rs`, `src/app/mod.rs`. On
  `Status { state: Waiting }` the workspace posts a notification unless the
  tab is on screen in the active window. The AppleScript is built by a pure
  function (quotes and backslashes escaped, control characters flattened);
  `osascript` is spawned and collected in the background. Tests: the rule,
  the script, and a GPUI test with a recording poster (quiet for the visible
  tab, one notification for a hidden tab with the tab's title and Claude's
  message, one for the visible tab once the window is deactivated). Also
  fixed a test race found on the way (typing into a command before the shell
  handed it the terminal).
- **M6 splits — done, not checked visually.** `src/layout.rs`,
  `src/app/workspace.rs`, `src/app/terminal_view.rs`, `src/app/mod.rs`,
  `src/lib.rs`. The layout is a binary tree (pane or split with an axis and
  a ratio in thousandths), with pure operations: split, replace, retain,
  pane rectangles, dividers, neighbor in a direction. The workspace keeps one
  terminal view per pane, all attached at once, and a focused pane; clicking
  a pane focuses it (focus-in subscription), `cmd-alt-arrows` go to the
  nearest facing pane. A split waits for the daemon's `Created` before
  cutting the pane. Dragging a divider recomputes the split's ratio from the
  pointer and the recorded bounds of the terminal area; each terminal then
  resizes its session as usual. The exited bar is now per pane. Tests: 5 on
  the layout model; 3 GPUI tests (three panes with independent screens,
  keyboard moving, pane closed; new tab replacing the focused pane and tab
  shortcuts over shown/hidden tabs; divider dragged to a quarter with the
  terminals following).
- **M6 sidebar and panes — done, not checked visually.**
  `src/app/sidebar.rs`, `src/app/workspace.rs`. GPUI test with three tabs
  and a split: which tabs are on screen, a click on a shown tab only moving
  the keyboard, a click on a hidden tab replacing the focused pane's
  session.
- **M6 saved layout — done.** `src/layout.rs` (`SavedLayout`),
  `src/protocol.rs`, `src/daemon/store.rs`, `src/daemon/server.rs`,
  `src/app/workspace.rs`, `tests/daemon.rs`. `sessions.json` gains a
  `layout` field: the tree and the focused pane. Restored tabs keep their
  ids, so a layout survives a daemon restart (reboot) as well as an app
  relaunch; panes whose session is gone are dropped when the layout is
  applied. Tests: pruning of a saved layout; the layout through the socket,
  on file, and after a daemon stop and start; a GPUI test quitting and
  relaunching the app with three panes, a moved divider and a focused pane.
  That test failed 2 runs in 40 at first: it relaunched before the daemon
  had read the last `SetLayout` (two client threads); it now waits for the
  layout to be on file, and 60 runs in a row pass. A real quit and relaunch
  is far slower than that window.
- **M7 live settings — done, not checked visually.** `src/app/workspace.rs`,
  `src/app/terminal_view.rs`, `src/app/mod.rs`, `src/theme.rs`. A task
  re-reads the settings file every 500 ms; on a change the workspace reloads
  settings and theme, sets the window's background appearance, hands both to
  every terminal view (colors, font, size), and repaints; a different cell
  size makes each terminal resize its session at the next paint. GPUI test
  rewriting the file: sidebar width, UI and buffer font sizes and the light
  theme arrive, the terminal gets fewer columns, and a broken file falls back
  to the defaults without stopping the app.
- **M7 themes — done, not checked visually.** `src/theme.rs`,
  `src/app/mod.rs`, `src/app/workspace.rs`. `Theme::resolve(settings,
  system appearance, themes dir)` picks the light or dark name ("system"
  from the window's appearance, observed for changes) and looks it up in the
  user's theme files, then in the built-in family; an unknown name gives the
  default theme and a line on stderr. Loading a theme no longer fails on a
  missing key (see "To validate"). Tests: fallbacks on a five-key theme with
  a comment and trailing commas, mode resolution, user directory lookup with
  a broken file beside, override of a built-in name, missing directory; a
  GPUI test dropping a theme file while the app runs, then removing it. The
  switch of macOS between light and dark is wired but not exercised by a
  test.
- **M8 bundle — done; notifications from the bundle never posted.**
  `scripts/bundle.sh`, `assets/icon/placeholder.png`,
  `src/app/bundle_notifications.rs`, `src/app/notifications.rs`,
  `src/app/workspace.rs`, `src/app/mod.rs`, `Cargo.toml` (+ `objc2`,
  `objc2-foundation`, `objc2-user-notifications`, `block2`). The script was
  run: release build, `Ruche.app` assembled, `plutil -lint` OK, identifier
  `dev.ruche.Ruche`, `codesign --verify` valid (ad hoc). Nothing was copied
  outside the repository. When the process has a bundle identifier,
  notifications go through `UNUserNotificationCenter` and a delegate turns a
  click into "activate the app and show that tab"; otherwise `osascript`
  as before. The bundle's binary was launched once in an isolated directory:
  it started, installed the delegate, connected and created its session
  without a word on stderr. What has not run at all: the permission request,
  the posting, the click (they need a real notification, which the tests are
  forbidden to post and which would have shown on your screen).
- **M8 README — done.** `README.md`. Install through `scripts/bundle.sh`,
  shortcut table, settings reference with defaults, themes, Claude status,
  the three roles and what survives a quit or a reboot, state files,
  development commands.

### Summary

- End: 2026-11-28 11:47. Stop condition: `docs/TODO.md` exhausted.
- 38 items done (M0 to M8), 0 blocked, 41 commits on
  `afk/2026-11-28-0946`, nothing pushed. Final state: `cargo build`,
  `cargo clippy --all-targets -- -D warnings` and `cargo test` green
  (98 unit and GPUI tests, 27 daemon integration tests, 1 font test).
- **Nobody has looked at the app.** No screenshot could be taken (no Screen
  Recording permission), and from 11:45 the screen was locked. Everything
  visual is unverified: blur, colors, fonts, cursor, selection, sidebar,
  status dot, splits, dividers. Rendering was last confirmed indirectly (the
  session taking the window's size) before the splits were added.
- Never run for real, by rule or by lack of means: the real `claude` with
  Ruche's hooks (payload shapes come from the documentation), any macOS
  notification (`osascript` or bundle), the macOS light/dark switch.

### Suggested next steps

1. `scripts/bundle.sh && open target/release/Ruche.app`, and look: first
   paint, typing (accents, braces and brackets on your layout), `cmd-t`, a
   split, quit and relaunch.
2. In a Claude tab, check `daemon.log` for "Claude conversation known" and
   watch the dot go working, waiting, done; allow notifications when asked.
3. Go through "To validate" below; the ones most likely to matter day to
   day: `option_as_meta` off by default, a plain shell closing its tab on
   `exit`, `cmd-d` opening a shell rather than Claude, line height 1.618.
4. Grant Screen Recording to the terminal running Claude Code if AFK
   sessions should take screenshots.
5. Technical debt worth a ticket: protocol version handshake between app and
   daemon; selection kept by the daemon so that it survives scrolling.

### To validate

- Theme keys: only `background` and `text` are required (changed with M7;
  everything was required at first). Missing keys fall back to neighbors:
  panel and title bar to the background, borders and hovers to faded text,
  terminal colors to the editor ones, ANSI colors to xterm's, bright and dim
  variants to their base color, cursor to the text color. A sparse
  third-party Zed theme therefore loads, but may look plainer than in Zed,
  which has richer defaults.
- `RUCHE_CONFIG_DIR` overrides `~/.config/ruche` (not in the brief). Added so
  that AFK trial runs and tests never write in the real home. Alternative: no
  override, tests only go through `load_from(path)`.
- Closing the window quits the app (sessions stay in the daemon). Alternative:
  keep the app alive in the Dock with no window, the usual macOS behavior.
- Empty window not checked visually: `screencapture -l <window id>` answers
  "could not create image from window", which is what a missing Screen
  Recording permission for the terminal running Claude Code looks like. Grant
  it (System Settings → Privacy & Security → Screen Recording) if you want
  AFK sessions to take screenshots. What was checked: the process starts with
  nothing on stderr and owns an on-screen layer-0 window.
- The daemon reads `settings.json` itself at every `Create` (shell program,
  `new_tab.command`, `new_tab.cwd`, scrollback) instead of receiving the
  command from the client. It has to know them anyway to recreate tabs after a
  reboot. Alternative: the client sends the full command line.
- `cmd-w` semantics at daemon level: `Close` sends SIGHUP to the process
  group, then SIGKILL to whatever is still there after 2 s. Alternative: no
  escalation (a process ignoring SIGHUP would then linger without a tab).
- Trial runs of the app (no screenshot possible) use a state and config
  directory under `target/tmp/` through `RUCHE_STATE_DIR` / `RUCHE_CONFIG_DIR`;
  nothing was written in `~/.config/ruche` or `~/Library/Application Support`.
- At launch, an empty daemon gets one plain shell tab (not a Claude tab), so
  that opening the app never spends Claude requests by itself. Alternatives:
  open a Claude tab, or show an empty state with a hint.
- Terminal line height is 1.618 × the font size (Zed's "comfortable" default),
  rounded to whole pixels, with 8 px of padding around the grid. Box-drawing
  characters therefore do not touch between rows, as in Zed with its default.
  Alternative: a `terminal.line_height` setting (Zed has one).
- The cursor does not blink (the TODO marks blinking as optional).
- Ligatures of Lilex are left on for ASCII runs (toggle is in "Later").
- "alt as meta" is a setting, `terminal.option_as_meta`, **off by default** as
  in Zed: option then types the character of the keyboard layout (needed for
  `{ } [ ] | \ ~` on AZERTY). Whatever the setting, option-left/right send
  ESC b / ESC f (word motion), option-backspace ESC DEL, option-enter ESC CR.
  Alternative: meta on by default, which breaks those characters on layouts
  that need option.
- Extra key conventions not listed in the TODO: shift-enter sends a line feed
  (new line without submitting in Claude Code), cmd-left / cmd-right send
  ctrl-a / ctrl-e, cmd-backspace sends ctrl-u.
- Selection lives in the client, on the visible rows only (the brief allows
  it). Consequences: it is dropped as soon as the selected text scrolls or is
  rewritten, so selecting while a program is printing is hard, and a drag
  cannot extend past the viewport. Alternative for later: selection kept by
  the daemon in the `Term`, which follows the scrollback.
- Shift held forces a local selection when a program tracks the mouse; no
  copy-on-select; right and middle clicks do nothing outside mouse tracking.
- The sidebar's `+` button opens a Claude tab, like `cmd-t`. Tabs show the
  title only for now (no icon; the status dot comes with M5). Labels are
  0.875 × `ui_font_size`, rows 28 px high with 6 px radius, as Zed's panels.
- Closing the last tab leaves the window open with a hint ("No open tab",
  the two shortcuts) instead of quitting or opening a new tab.
- After a tab closes, the tab that takes its place in the list is shown
  (else the last one).
- Next / previous tab are also on `ctrl-tab` / `ctrl-shift-tab`, because
  `cmd-shift-[` and `cmd-shift-]` are awkward on non-US layouts. `cmd-9` is
  the ninth tab, not "the last tab" as in browsers.
- The close confirmation is the native macOS alert (GPUI `prompt`), with
  "Close" and "Cancel".
- The rename editor is minimal: text is typed at the end, backspace deletes,
  enter or clicking elsewhere commits, escape cancels; no caret movement
  inside the name. An emptied name brings the automatic title back.
- Known behavior, not fixed: keys typed in the first instants of a new tab,
  before the shell has set up its terminal, can be lost (the shell flushes
  pending input). Every terminal has it; a test tripped on it 6 times in 40
  runs until it waited for the prompt.
- Drag and drop: the dragged tab takes the place of the tab it is dropped on
  (after it when moving down, before it when moving up; an accent line shows
  the side); dropped under the last tab it goes to the end. Reordering never
  changes the tab on screen.
- Exit policy: a plain shell tab whose shell ends with status 0 (`exit`,
  ctrl-d) closes by itself. Every other end (a Claude tab's shell, a non-zero
  status, a signal) leaves the tab, marked "exited" in the sidebar, with its
  last screen and a bar "Process exited with code N — Restart / Close".
  Alternative: every exited tab stays until closed by hand.
- Restart runs the tab's original command again (for a Claude tab, the
  `new_tab.command`, not yet `claude --resume`; that comes with M4).
- `sessions.json` holds, per tab in order: id, kind, cwd, the user's name
  and Claude's session id (filled by M5). Not saved: the program's own OSC
  title (the program sets it again) and the layout (it does not exist before
  M6). Stopping the daemon leaves the file as it is: stopped is not closed.
- The cwd saved, and the one behind a tab's automatic title, is the shell's
  current directory, read from the kernel once a second (no shell
  integration needed). So `cd ruche` renames the tab "ruche" within a second.
  Alternative: keep the directory the tab was opened in.
- Restored tabs start their processes as soon as the daemon starts, at 80x24
  until the app attaches and resizes them. So after a reboot, the first
  launch of Ruche starts one `claude --resume <id>` per saved Claude tab at
  once. Alternative: start each restored tab only when it is first shown.
- A Claude tab whose conversation id is unknown (hooks never reported it)
  is restored with the plain `new_tab.command`, i.e. a new conversation, not
  `claude --continue`.
- A saved directory that no longer exists falls back to `new_tab.cwd`. An
  unreadable `sessions.json` is moved to `sessions.json.unreadable` and the
  daemon starts empty.
- Hooks are passed by appending `--settings '<state dir>/claude-settings.json'`
  to `new_tab.command`, governed by a new setting `new_tab.status_hooks`
  (default true). With a command that is not Claude Code, turn it off.
- Two hooks beyond the four of the brief: `PostToolUse` (so that a tab goes
  back to "working" once a permission was granted, instead of staying
  "waiting" until `Stop`) and `SessionEnd` (to clear the status when Claude
  exits and the shell stays). Cost: one `ruche hook` process per tool call.
- The hook payload shapes used in the unit tests are written from the
  documented format, not captured from a real run (tests never start
  `claude`). Only `session_id` and `message` are read, everything else is
  ignored, so a format drift degrades to "no status" rather than an error.
  Worth one real check: open a Claude tab and look at `daemon.log` for
  "Claude conversation known".
- A starting daemon now waits up to 300 ms for the lock before concluding
  that another daemon runs.
- Status dot: 8 px, at the right of the title. Working: `text.accent`,
  breathing (opacity 0.35 ↔ 1 over 1.6 s). Waiting: `warning`. Done:
  `icon.muted`. No dot when Claude has said nothing yet or has exited.
- Notifications go through `osascript` (`display notification`), as the
  brief allows before the bundle. Title "Ruche", subtitle the tab's title,
  body Claude's own message (or "Claude is waiting for you"). **Clicking one
  does not focus the tab**: `osascript` notifications belong to Script
  Editor, so it is not feasible before `UNUserNotificationCenter` (M8).
  No notification was posted during this session: tests replace the poster.
- Rule: notify when the tab is not the one on screen, or the window is not
  the active one. A tab that is on screen in the active window stays quiet.
- `cmd-d` / `cmd-shift-d` open a **new plain shell** in the new half (as
  iTerm does), not a Claude tab and not an existing hidden tab. To get
  Claude in a pane: focus the pane, `cmd-t`. Alternative: split with a new
  Claude tab, or with the next hidden tab.
- A new tab (`cmd-t`, `cmd-shift-t`, `+`) takes the place of the focused
  pane's session, which stays alive, hidden, in the sidebar.
- Dividers: a 5 px strip with a 1 px line, draggable between 10 % and 90 %.
  No keyboard resizing, no "equalize", no zoom of one pane.
- Closing a pane's session gives its room to the sibling; the keyboard goes
  to the first pane left.
- Sidebar and panes: every tab has a 2 px bar on its left: accent color for
  the pane holding the keyboard (which also keeps the selected background),
  muted for the other panes on screen, invisible for hidden tabs. Clicking a
  tab that is on screen moves the keyboard to its pane; clicking a hidden
  one swaps it into the focused pane.
- The layout is the app's, kept by the daemon: the app sends it whenever
  panes, ratios or the focused pane change (`SetLayout`), asks for it once at
  connection (`GetLayout`) and puts nothing on screen before the answer. With
  two app windows on one daemon, the last one to change its layout wins.
- Live reload polls `settings.json` twice a second and compares its content
  (no file-event dependency). A file that becomes unreadable or malformed
  puts the defaults back until it is fixed, as at startup.
- Reloaded live: theme, fonts and sizes, sidebar width, `option_as_meta`.
  Read at the next use, by the daemon: shell, `new_tab.*`, scrollback (new
  tabs only).
- Extra themes: `*.json` in `themes/` next to `settings.json` (so
  `~/.config/ruche/themes/`), read in file name order **before** the built-in
  family, so a file can replace a built-in theme of the same name. Comments
  and trailing commas are accepted. The directory is watched like the
  settings (name, size, date of each file).
- `theme.mode: "system"` follows the window's macOS appearance, live.
- Bundle: ad-hoc signed, version from `Cargo.toml`, minimum macOS 13,
  placeholder icon `assets/icon/placeholder.png` (a generated hexagon on a
  honey square, to be replaced). The script overwrites a previous bundle in
  place rather than deleting it first.
- From the bundle, the system asks for the notification permission at the
  first notification, not at launch. A notification's title is the tab's
  title; a newer one for the same tab replaces the older one; they are shown
  even when Ruche is the front app (the tab concerned is not the visible
  one).
- No protocol version between app and daemon: after a rebuild, an old daemon
  still running may not understand the new app ("connection lost"). The
  README says to use "Quit and Stop All Sessions" once after rebuilding.
  A version handshake would be the proper fix.
- **Real-window check missing since the splits.** The last trial runs where
  the app really painted (session resized to 119x37) were at 10:28 and 10:46,
  before M6. At 11:45 the screen was locked and the display asleep, so macOS
  drew no frame and the session stayed at 80x24, with the debug binary as
  with the bundle. The pane layout, dividers, sidebar bars, status dot, live
  theme change and bundle notifications have therefore only run in GPUI's
  test window, which lays out and dispatches events but draws nothing.

## Session 2026-12-02 19:35

- Branch: `afk/2026-12-02-1935`, from `first-version`
- Start: 2026-12-02 19:35
- Scope: M9 as a whole, in order, then stop. "Later" is out of scope.
- Reference pictures: two of the three could be read. The one for the section
  labels (`Screenshot 2026-12-02 à 19.04.44.png`) was listed at 19:35:18 and
  gone from the folder at 19:35:38; the `CREATE` / `LIBRARY` labels of the
  floating sidebar picture and the text of the TODO were used instead.

### Items (M9)

- **Section labels: done.** `src/app/sidebar.rs`, `src/theme.rs`. 11 px at the
  default UI size (`SECTION_SCALE`), in `Theme::text_faint`: `text_muted` at
  60 %, so it is more discreet than `text_muted` in every theme by
  construction, light ones included.
- **Sidebar width by dragging its edge: done.** `src/app/sidebar_edge.rs` (new),
  `src/settings.rs` (`save_setting` writes any JSON value in any section),
  `src/app/workspace.rs`, `src/app/terminal_view.rs`. The drag is heard at the
  window's level, before everything else, so nothing reaches the terminals.
  While it lasts the sessions keep their size (the text is cut or leaves a
  blank on the right) and get one resize on release. Besides 160 and 480, a
  drag leaves 200 px to the terminals in a narrow window. The grip starts
  under the title bar, where macOS moves the window.
- **`cmd-s` hides the sidebar: done.** `src/app/sidebar_edge.rs`,
  `src/app/workspace.rs`, `src/app/mod.rs`, `src/app/settings_panel.rs`. The
  action is `ToggleSidebar`, in a new View menu. Dragged under 80 px the
  sidebar disappears at once, and reappears if the drag comes back; released
  there, it stays hidden and keeps its former width for the next time. A tab
  name being typed is kept. The strip above the terminals was already there
  for the traffic lights.
- **Floating sidebar: done.** `src/surfaces.rs` (new), `src/app/sidebar.rs`,
  `src/app/settings_panel.rs`, `src/app/sidebar_edge.rs`, `src/settings.rs`.
  `sidebar.width` is the card's own width, so the fading texts did not change.
  The card is the terminal's color one notch lighter (`Surfaces`), or darker
  when the theme is already next to white (Vercel Light, One Light…). Hover
  and selection colors that would not show on it give way to a veil of the
  text's color (`RowColors`). The traffic lights are at (18, 18) in both
  modes, and the list starts at 40 px. What depends on where the sidebar is
  (gear, edge, panel, tests) asks `sidebar_bounds`. Looked at on screen.
- **Transparency: done; the blur could not be seen.** `src/surfaces.rs`,
  `src/app/opacity_slider.rs` and `src/app/drag.rs` (new; the latter is the
  edge's drag made common with the slider's), `src/settings.rs`,
  `src/theme.rs`, `src/spans.rs`, `src/app/mod.rs`.
  - Each region is painted once. Around a translucent card, the fill is a
    frame (the border of a larger rounded quad). Measured on a capture at
    70 %: alpha 178/255 in the frame, the card and the terminals alike.
  - `TerminalColors.background` is now always opaque (text under the block
    cursor, inverse cells, popups); `Theme.terminal_area` keeps the theme's
    own alpha for the region. Hidden text (SGR 8) is no longer drawn: in the
    background's color it would show on a translucent window. The "Process
    exited" bar is opaque.
  - An opacity without `blur` keeps the theme's choice (blurred for Blur+,
    sharp for the others). `blur` alone changes a theme that is already
    translucent and leaves an opaque one opaque.
  - **Blur not checked:** macOS's "Reduce transparency" is on on this Mac
    (`shouldReduceTransparency` is true). A bare `NSVisualEffectView`, without
    any of Ruche's code, comes out solid gray there. So Blur on and off look
    the same (sharp) as long as that system setting is on. It was not touched.
- **Prompt history: done.** `src/daemon/prompt_history.rs` (reads
  `history.jsonl` from its end by 64 KiB pieces), `src/app/prompt_history.rs`
  (the word, the popup), `src/hook.rs`, `src/protocol.rs`,
  `src/daemon/server.rs`, `src/app/link.rs`, `src/app/terminal_view.rs`.
  - New, all at the end: `Hook.config_dir`, `ClientMessage::GetPromptHistory`,
    `ServerMessage::PromptHistory`. The directory is `CLAUDE_CONFIG_DIR` as
    the hook sees it, else `~/.claude`.
  - **The app asks on a connection of its own.** The daemon running today does
    not know the request and hangs up on whoever sends it: on the main
    connection that would have cut the app from its sessions. The popup then
    says to use "Quit and Stop All Sessions" once.
  - The popup opens at once and closes 250 ms after the pointer left both the
    word and itself, or left the window.
  - A button released in the window was reported to a program tracking the
    mouse even when it had been pressed elsewhere (the sidebar, a popup). It
    now hears only of the releases whose press it heard.
  - The bottom rule of the real Claude Code was measured on this session: as
    wide as the terminal (195 of 195 columns).
- **`docs/STATUS-LINE-HISTORY.md`: blocked, half done.** The document holds the
  patch and the commands to try it on a copy, then to apply it. The command
  that copied the script to the scratchpad, patched it and ran it was refused
  by the permission mode, so **the patch has never been run**: it was written
  from a reading of the script, and only its line numbers were checked. Nothing
  in `~/.claude` was written.
- **Look at all of it: done, with gaps.** Isolated instances ran from a copy of
  the sources in the scratchpad; the temporary code (no focus taken, states
  opened without a mouse) never was in the repository. Fixed on the way:
  - the selected tab came out solid in a translucent sidebar: GPUI adds the
    opacities of what it paints over each other. Below 100 %, rows use a light
    veil of the text's color instead of the theme's;
  - the prompts' ellipsis (GPUI's is wrong on two lines), and the space between
    the slider and its percentage.
- **Mistake: the real `claude` was started once**, against the project's rule, at
  20:05. A typo broke the settings of a backdrop instance, which fell back to the
  defaults and opened a Claude tab. It stayed about 8 seconds on its first-run
  screen, with a throwaway `CLAUDE_CONFIG_DIR` under `target/tmp/m9/`, not signed
  in, and no prompt was sent. The bench now refuses to start without the fake
  command.

- The daemon test of the prompt history was racy (1 failure in the last full
  run): the hook command ends before the daemon has read its message. The test
  now asks again until the answer comes. 30 runs of the daemon tests and 15 of
  the others since, without a failure.

### Captures (`target/m9-screens/`, not tracked)

`-on-screen` ones show the real compositing over another window of the bench;
the others are the window alone, its transparency in the PNG's alpha.

| File | What |
|---|---|
| `floating-dark.png`, `floating-narrow.png`, `floating-wide.png` | Floating, 260, 160 and 480 px |
| `floating-light-edge.png` | Light theme, the edge being dragged |
| `floating-split.png` | Floating, three panes |
| `fixed-light.png`, `theme-in-charge-on-screen.png` | Floating off, light and dark, opacity left to the theme |
| `hidden-dark.png`, `hidden-settings-light.png` | Sidebar hidden, alone and with the settings panel |
| `opaque-100.png` | One Dark at 100 % |
| `settings-dark-70-sharp.png` | Settings panel at 70 %, no blur |
| `floating-dark-70-sharp-on-screen.png`, `floating-dark-70-over-dark-on-screen.png`, `floating-light-70-sharp-on-screen.png`, `fixed-dark-70-sharp-on-screen.png` | 70 %, no blur |
| `history-popup.png`, `history-popup-small-hidden-light.png` | Prompt history, in a large and in a tiny window |

### Summary

- End: 2026-12-02 20:07. M9: 7 items done, 1 blocked (the trial of the
  status line patch). Nothing pushed, `scripts/bundle.sh` not run, nothing
  written in `~/.claude`, the user's Ruche and daemon left running.
- Not seen on screen:
  - the blur, which macOS does not draw on this Mac (Reduce transparency is on);
  - real mouse moves: hovering the word, going to the popup, dragging the edge
    and the slider, the resize pointer. Tests cover them in GPUI's test window;
  - the real Claude Code's status line with the word, as the script is not
    patched yet; the View menu; the traffic lights in an active window.

### To validate

- With the default theme (Blur+) and no opacity set, a floating sidebar is
  opaque: it sits on the terminals' color, which that theme wants opaque. The
  sidebar's former translucency is there with floating off, or with the slider.
- During a drag of the edge the sessions keep their size and get one resize on
  release. Alternative: a resize every 100 ms or so.
- Below 100 %, the hover and selection colors of the rows are no longer the
  theme's. A dark theme over a light window leaves the selected tab faint.
- The settings panel cannot hand the opacity and the blur back to the theme:
  that takes removing the keys from `settings.json`.
- Once hidden, the sidebar only comes back with `cmd-s` or the View menu; there
  is no edge to pull.
- The popup copies what `history.jsonl` holds in `display`, as the TODO says. A
  large paste is there as `[Pasted text #1 +11 lines]`, and is copied so (46 of
  the last 3000 prompts). Alternative: put the pasted text back, from
  `pastedContents`, whose text is only in the file about half of the time.
- Slash commands count as prompts in the popup.

### After the session

- The status line patch was tried on a copy, then applied to
  `~/.claude/hooks/statusline.sh` at the user's request (2026-12-02). Same output
  as before outside Ruche, one line ending with `history` in Ruche. Backup:
  `statusline.sh.orig`, next to it.
- The floating sidebar is darker than the terminals, at the user's request, and no
  longer one notch lighter (the fixed one's color, tried in between, hardly showed
  with Macchiato). A theme whose panels are already dark enough keeps their color;
  one that is nearly black (Ayu Dark, Vercel Dark, Tokyo Night…) gets a card a
  little lighter than the terminals, as a darker one was too black.
- The window opens where it was when the app quit (`src/app/window_state.rs`,
  `window.json` in the state directory): size, place, display, fullscreen.

## Session 2026-12-05 11:35

- Branch: `afk/2026-12-05-1135`
- Start: 2026-12-05 11:35
- Scope: M10 of `docs/TODO.md`, plus one item given with `/afk`: Claude Code's
  title glyphs never show in the sidebar.
- `docs/BRIEF.md` and `docs/TODO.md` had uncommitted changes at the start, not
  from this session. They are left as they were and are in no commit. The boxes
  of M10 are ticked in `docs/TODO.md`, which therefore stays uncommitted too:
  commit both files once read.

### Items

- **M10 question in the last three lines — done, not checked visually.**
  `src/hook.rs`. `question()` reads the last three lines of text of the turn,
  empty lines and rules (`---`, `***`, `___`, with or without spaces, three
  marks or more) left out, and returns the last one that asks. The real end of
  a turn given in the TODO counts; a question four lines from the end does
  not. Commit `c397e8d`.
- **Title glyphs — done, not checked visually.** `src/app/sidebar.rs`,
  `src/app/workspace.rs`. `display_title` drops `◐ `, `◑ ` and `✳ ` whatever
  the tab's kind; `> ` and `* ` still only go in a Claude tab, as a shell may
  well put them there itself. The rename editor and the "Close …?" prompt used
  the raw title: they go through `display_title` too, like the sidebar, the
  tab's card and the notifications already did. Commit `6f877ea`.
- **M10 shimmer while a shell runs something — done, not checked visually.**
  `src/protocol.rs`, `src/daemon/server.rs`, `src/app/processes.rs` (new),
  `src/app/sidebar.rs`, `src/app/workspace.rs`, `tests/daemon.rs`.
  `ClientMessage::WatchProcesses` and `ServerMessage::Processes`, both last in
  their enums; `protocol::VERSION` is 2, `PROCESSES_VERSION` 2. The daemon's
  one-second tick compares what the shells run with what it last told and
  writes to the clients that asked, on change only. The app asks for the
  daemon's version at each connection, on a connection of its own, and sends
  `WatchProcesses` only to a version 2. The band is a second, lighter copy of
  the icon (the theme's text color) seen through a strip 40 % of the icon wide,
  which crosses in 0.9 s of a 2 s cycle. `src/protocol.rs` had no uncommitted
  change. Commit `22aca13`.
- **M10 wiggle when the process ends — done, not checked visually.** Same
  files and same commit `22aca13` as the item above: the two share
  `src/app/processes.rs` and `terminal_icon`, and could not be split cleanly.
  README: new section "Terminal status", with the daemon restart. The user's
  daemon was not restarted.

Checks after each item: `cargo build`, `cargo clippy --all-targets -- -D
warnings`, `cargo test` (215 + 3 + 35 + 1 tests, all green).

- End: 2026-12-05, 4 items done, 0 blocked.

### To validate

- When several of the last three lines ask, the notification shows the last
  one. Alternative: the first.
- A terminal tab where Claude was started by hand keeps its `>_` icon; only
  its title loses the glyph. As Claude is then what the shell runs, the icon
  shimmers for as long as Claude is there, working or not, and wiggles when it
  exits in a tab left alone. Alternative: read the title there too and show
  Claude's star and mark, as a Claude tab does. (The user chose the
  alternative on 2026-12-07.)
- `> ` and `* ` at the start of a title are still shown in a terminal tab.
- "Had the keyboard" is the pane that is focused in Ruche, whether or not
  Ruche's window is in front: a build that ends in the focused tab while you
  are in another app does not wiggle. Alternative: also wiggle when the window
  is not active, and stop at the next key or click in the tab.
- The wiggling `>_` keeps its gray. Alternative: the warning color, as
  Claude's mark.
- A Claude tab whose Claude exits while you are elsewhere wiggles too, once
  it shows `>_` again.
- The band has a hard edge and the theme's text color. Never seen on screen:
  its width, speed and contrast are guesses to tune.
- A command shorter than the daemon's one-second look may show nothing, at
  its start or at its end.

### Next steps

- Read and commit `docs/BRIEF.md` and `docs/TODO.md`.
- "Quit and Stop All Sessions", open Ruche again, then look at the three
  icons: `sleep 5` in a terminal tab (band), the same from another tab
  (wiggle at the end), a Claude turn that ends on a question followed by a
  line or two (yellow wiggle).
- `docs/BRIEF.md` still says "when the turn ends on a question" in the hooks
  table; the README says "in the last three lines".


## Session 2026-12-10 21:13

- Branch: `afk/2026-12-10-2113`
- Start: 2026-12-10 21:13
- Scope: the three items of M15 in `docs/TODO.md` only (the tab card follows
  Claude into its worktrees). The user's daemon is not restarted.
- The working tree was clean at the start.

### Items

#### 1. The worktree line never shows — done

- `fetch_details` in `src/app/tab_card.rs` now stores the worktree it reads,
  as it did the branch. The line gets a debug selector, `worktree`.
- Test `the_card_tells_the_worktree_claude_is_in`: a fake repository with a
  worktree under `.claude/worktrees/fix`, a hook that puts the tab there, the
  card open on it: worktree `fix`, branch `fix-it`, the line drawn.

#### 2. The card shows the repository, not Claude's worktree — done

- `src/daemon/session.rs`: while a Claude with Ruche's hooks runs
  (`claude_cwd` set), the daemon's one-second tick also reads the working
  directory of the terminal's foreground process group, which is Claude
  (checked on the user's tabs: `claude`'s pgid is the terminal's `tpgid`, and
  its cwd, per `lsof`, is the worktree). Whichever source moved last wins: a
  new directory from the process, or a directory the hooks did not report
  before. A hook repeating its last directory is no news, so the hooks' stale
  "where Claude started" no longer takes the tab back out of the worktree.
  Both are forgotten when Claude ends (`SessionEnd`, or the shell exits).
- `src/daemon/server.rs`: the hook handler goes through
  `State::report_claude_cwd` / `forget_claude_cwd`.
- The first look at Claude's process counts as news: a Claude resumed by a
  restarted daemon may already be back in its worktree when its first hook
  comes. If the hooks do follow Claude's `cd`s (as `docs/BRIEF.md` had it,
  never checked), a `cd` in the second before that first look would be lost:
  the first look comes right after Claude's start.
- Tests: `claude_is_followed_into_a_worktree_its_hooks_do_not_tell` (a real
  PTY, `sh -i`, a stand-in that `cd`s on its own) and, through the socket,
  `a_claude_tab_follows_claude_into_a_worktree`. The older
  `a_claude_tab_shows_the_directory_its_hooks_report` now runs its fake
  Claude with `exec cat`: nothing in the foreground, so only the hooks count
  there, without a race with the tick.
- README, "Branches": a Claude tab's folder follows Claude into its worktrees.
- **Not live yet**: the running daemon (started 2026-12-09 19:19) has the old
  code. It takes a restart of the daemon, which restarts every Claude tab;
  not done, as asked.

#### 3. The card's look in a worktree — done

- `src/app/tab_card.rs`: in a worktree Claude Code put in its repository, the
  folder line shows the project's path: the tab's folder with the worktree's
  root replaced by the repository (`~/pictarine/mobile-mockups`, or
  `~/pictarine/mobile-mockups/src/ui` when Claude is deeper). The worktree
  line is now the icon and the name only. Both lines in `WORKTREE_COLOR`
  (`#c15f3c`); the branch line is unchanged.
- Test `a_worktree_of_claude_code_shows_as_its_project` (`project_path`); the
  card test of item 1 still finds the line.
- README, "Branches": the card's two orange lines.
- Not checked visually: the user's Ruche runs, and a second app would share
  its daemon.

### End

- End: 2026-12-10 21:20. 3 items done, none blocked, on `afk/2026-12-10-2113`
  (`013f9d7`, `47bd609`, `5c479e1`). `cargo build`, `cargo clippy
  --all-targets -- -D warnings` and `cargo test` green.

### À valider

- The worktree's icon is the folder already there. Alternative: a Phosphor
  icon such as `tree-structure` or `git-fork`, to download into
  `assets/icons/`.
- The folder's copy button copies the tab's real folder (in the worktree),
  not the project's path shown. Alternative: copy what is shown.
- The worktree line lost "where it sits" (the faint `.claude/worktrees`).
  A worktree outside its repository keeps its own path on the folder line,
  orange too, and is told only by its name.
- Claude's process wins over its hooks when it moved last, its first look
  included (see item 2); if the hooks do follow `cd`s, nothing else changes.

### Next steps

- Merge `afk/2026-12-10-2113` into `main`, build, then restart the daemon
  (it restarts every Claude tab) for item 2 to take effect.
- Hover the tab "Worktree explo/creative-print-product-page": the card should
  read `~/pictarine/mobile-mockups` and `creative-print-product-page` in
  orange, and the worktree's branch.

## Session 2026-12-11 16:13

- Branch: `afk/2026-12-11-1613` (the plan asks for a branch of its own: a big
  change of how the sidebar is drawn).
- Start: 2026-12-11 16:13
- Scope: `docs/SIDEBAR-ROW-VIEWS.md`, step 1 (the blocks as cached views),
  then step 2 (the rows), each checked, measured and committed on its own.

### Items

#### 1. The sidebar's blocks as cached views — done

- `src/app/sidebar_blocks.rs` (new): `SidebarBlock`, one entity per section
  (pinned, each project, loose), kept in `Workspace::sidebar_blocks` and
  synced at each render; its `render` asks the workspace for the section's
  rows. The list places each as `AnyView::cached` with a height computed
  from `BlockRow`s (`blocks`, `row_height` in `src/app/sidebar.rs`), the same
  rows `render_block` draws: `render_rows` is gone.
- The workspace observes its own notifies and notifies every block; the
  ticker (`src/app/animation.rs`) notifies only the blocks that move
  (`moves`, `notify_moving_blocks`).
- Found on the way: `on_link_event` notified the workspace for every
  terminal frame, which would have drawn every block at each update of the
  terminal on screen; it no longer does for frames, nor for a session list
  where only Claude's turning glyph changed (`turned_alike`). And a block
  created in the frame where it is first drawn was lost to GPUI's tracking
  after one frame from the cache (two tests caught it): `render_blocks` reads
  each block at every frame.
- Tests: `each_block_is_as_high_as_its_rows` (pinned, project folded and
  not, loose with a draft, compact and not; checked that it fails when a
  height is off), `a_still_block_is_not_drawn_again_for_an_animation_or_a_terminal`,
  `only_the_turning_glyph_of_claudes_title_goes_unseen`. The tests of the
  sidebar and of the tab card read `debug_bounds` through `drawn_bounds`
  (stale otherwise, see the doc).
- **Not measured on screen**: the screen is locked (`IOConsoleLocked`, display
  off since 16:36), and the isolated instance drew nothing (0.2 % of CPU,
  `target/tmp/perf/run-before-1/`). Proxy on GPUI's test platform, twenty
  tabs, release: a tick 1830 → 640 µs, a terminal update 1830 → 410 µs, a
  notify of the workspace 1825 → 1140 µs. The bench and the measuring script
  are in `target/tmp/perf/` (`bench_sidebar.rs`, `measure.sh`).
- `cargo test`: `app::link::tests::a_daemon_that_hangs_up_is_an_older_one`
  failed once in four runs of the whole suite (it passed six runs out of six
  on its own, on the starting point): a race in its socket test, which
  touches nothing of the sidebar.

#### 2. The sidebar's rows as cached views — done

- `src/app/sidebar_views.rs` (was `sidebar_blocks.rs`): `SidebarRow`, one
  entity per tab, draft and project row (`RowKey`), kept in
  `Workspace::sidebar_rows`; its `render` asks the workspace for the row
  (`render_row`). A block places its rows as cached views of fixed height,
  set in by their style within a project; `tab_row` lost its margin, and
  `render_tab`, `render_draft`, `render_project` return their div, which
  fills the view.
- First try, rows inside the cached blocks of step 1: no gain. GPUI draws
  every cached view inside one that is drawn again, and a row's notify marks
  its block dirty. Second try, blocks laid out by the workspace at every
  frame: a tick drew one row, but a frame of the terminal cost more than in
  step 1 (570 µs against 410). Kept: a block where nothing moves stays a
  cached view; a block where something moves is laid out at every frame
  around its cached rows. The ticker notifies the rows that move
  (`notify_moving_rows`), and a collapsed project's row.
- No snapshots compared with `PartialEq`, as the plan had it: every row is
  notified after any notify of the workspace, as the blocks are. Frames from
  the terminal and the animations, the ones that come several times a
  second, already leave the still rows alone.
- Tests: `each_block_and_row_fills_the_view_it_is_given` (each tab as high
  as its view, as wide as its block, set in within a project; each block as
  high as `block_height` says; checked that it fails with a wrong row height
  or a wrong project row height), `only_the_rows_that_move_are_drawn_again_for_an_animation`.
- Proxy on GPUI's test platform (the screen is still locked): a tick 640 →
  525 µs, a terminal update 410 → 477 µs, a notify of the workspace
  1140 → 1198 µs, against step 1. Not measured on screen.

### End

- End: 2026-12-11 16:57. 2 items done (both steps of
  `docs/SIDEBAR-ROW-VIEWS.md`), none blocked, on `afk/2026-12-11-1613`
  (`ac9c319`, `bed8dec`). `cargo build`, `cargo clippy --all-targets -- -D
  warnings` and `cargo test` green.
- Not checked on screen, nor measured there: the screen stayed locked.

### À valider

- Step 2 as kept (cached blocks where nothing moves, cached rows in the
  blocks that move): on the test platform a tick is cheaper than with the
  blocks alone (640 → 525 µs) but a frame of the terminal costs more
  (410 → 477 µs). Measure on screen; if it is no better, revert `bed8dec`
  and keep step 1. Alternative left out: rows only, blocks laid out at every
  frame (worse on the terminal's frames, 570 µs).
- No snapshots compared with `PartialEq` for the rows: any notify of the
  workspace (a hover, the processes every second while one changes, a
  title) draws every row, as before.
- The workspace is no longer notified by a terminal's frames, nor by a list
  of the tabs where only Claude's turning glyph changed. Anything drawn by
  the workspace from a terminal's frame would now wait for another notify:
  none found (`render_exited_bar`, the link status and the card read other
  state).
- For the tests: `on_link_event`, `sections`, `SECTION_HEIGHT` and `ROW_GAP`
  are `pub(super)`, `Section` derives `Hash`, and the tests of the sidebar
  and of the tab card read `debug_bounds` through `drawn_bounds`, which
  draws the whole window anew first.

### Measured on screen, after the session

At the user's request, once the screen was unlocked: `measure.sh` on the
starting point, `ac9c319` and `bed8dec` (release builds), summed up by
`target/tmp/perf/analyze.py`. CPU 13.9 % → 11.8 % → 10.2 %, main thread
idle 91 % → 93 % → 94 %, samples drawing the window over 5 s 189 → 134 →
92. Step 2 stays: the first item of "À valider" is settled.

### Next steps

- Look at the sidebar once bundled: hovers, the tab card, renaming, dragging
  tabs and projects, compact mode, folded projects, the waiting animations,
  a theme change.
- Merge `afk/2026-12-11-1613` into `main` if it holds.

## Session 2026-12-13 01:20

- Branch: `main`, as asked (no AFK branch). Not pushed.
- Start: 2026-12-13 01:20
- Scope: M16, both points. `cmd-f` and M12 have sessions of their own later
  in the night.

### Items

- **A click on a prompt scrolls to it — done, not tried with the real Claude
  Code.** `src/prompt_search.rs`, `src/app/prompt_jump.rs`,
  `src/app/prompt_history.rs`, `src/app/terminal_view.rs`, `src/app/link.rs`,
  `src/app/workspace.rs`, `src/daemon/{screen,session,server}.rs`,
  `src/protocol.rs`, README.
  - Found on the way: the user's Claude Code runs in fullscreen mode (`tui` in
    their settings), on the alternate screen. The tab this session runs in has
    0 rows of history: the daemon's search, the plan of the TODO, would have
    answered "Not found" for nearly every click. Both are built: the daemon's
    search for the classic mode, and for fullscreen Claude Code's own keys.
  - How a prompt is told on screen, read from that tab: `❯` and a no-break
    space at the left edge, on a background across the row; the next rows on
    the same background, at the left edge too. The prompt box has the sign but
    no background, so it never counts. Blanks are left out of the comparison,
    which makes `reflow.rs` unneeded.
  - Fullscreen: `ctrl-end`, then one `page up` at a time (half a screen, per
    Claude Code's documentation). Each waits for the conversation to have moved
    down, told by aligning the two screens, so that a spinner or new output
    does not count and no prompt is counted twice. No move for 500 ms is the
    top: back to the bottom, "Not found". The first row never counts: Claude
    Code repeats there the prompt that is further up.
  - Tests: `a_prompt_is_scrolled_to_wherever_it_is_in_the_history` (daemon),
    `the_prompts_shown_over_history_are_a_click_away` (app and daemon),
    `in_fullscreen_mode_claude_is_scrolled_up_to_the_prompt` (a fake Claude
    that keeps writing), and `prompt_search`'s. Each checked to fail with the
    code broken on purpose.
- **The copy is a button on the hovered row — done, not checked visually.**
  `src/app/prompt_history.rs`, `src/app/tab_card.rs`, README. The tab card's
  button is now a function that both use, `copy_button`. It shows at the top
  right of the row under the pointer, then a check for a moment. The prompts'
  text is 22 px narrower, so that the button never covers it. The "Copied" label
  is gone, the check says it. Test:
  `the_word_history_opens_the_last_prompts_to_scroll_to_or_to_copy`.

### End

- End: 2026-12-13 01:32. 2 items done, none blocked, one commit each on
  `main`, not pushed. `cargo build`, `cargo clippy --all-targets -- -D
  warnings` and `cargo test` green.
- Not checked visually: the screen was locked. Not tried with the real Claude
  Code either.

### À valider

- Fullscreen mode: Ruche sends Claude Code `ctrl-end` then `page up`s, and the
  screen is seen going up, half a screen at a time. Left out: clicking Claude
  Code's first row, which jumps to the prompt above (faster, but it counts on a
  history that matches the screen exactly), and the transcript mode's `{`, which
  would leave the user in that mode.
- There, the prompt lands in the upper half of the screen, not two rows below the
  top as in the classic mode: Claude Code's keys are no finer.
- "Not found" in fullscreen goes back to the bottom, even when the view was
  further up before the click.
- Not found for a prompt that starts with a long paste if Claude Code shows the
  pasted text: the history only has `[Pasted text #1 +20 lines]`.
- An older daemon (classic mode only): the click still copies, as before, without
  saying that a newer daemon would scroll.

### Next steps

- Rebuild the app (`scripts/bundle.sh`) and open it again: enough for
  fullscreen mode. The classic mode also takes a "Quit and Stop All Sessions".
- Try a recent prompt, one far above, one sent several times ("oui"), and a key
  pressed on the way. If Claude Code redraws slower than 500 ms after a `page
  up`, raise `PAGE_TIMEOUT` in `src/app/prompt_jump.rs`.

## Session 2026-12-13 03:21

- Branch: `main`, as asked (no AFK branch). Not pushed.
- Start: 2026-12-13 03:21
- Scope: the first point of M11, the search with `cmd-f`. Neither the links nor
  the ligatures; M12 has its own session.

### Items

- **Search with `cmd-f` — done, not checked visually.** `src/app/search_bar.rs`,
  `src/app/terminal_view.rs`, `src/app/workspace.rs`, `src/app/link.rs`,
  `src/app/mod.rs`, `src/app/assets.rs` (two Phosphor carets),
  `src/daemon/{session,server}.rs`, `src/protocol.rs`, `src/theme.rs`, README.
  - The daemon only finds the text (`Session::search`, `alacritty_terminal`'s
    `RegexIter` on the escaped query, from the bottom up) and answers with every
    match, 10,000 at most. The app keeps which one is current, draws them and
    scrolls with the `Scroll` there already was. Rows are counted from the top of
    the history, so a match keeps its place as output comes in.
  - Nothing was added to the frames: an app and a daemon of different builds
    would no longer understand each other's screens.
  - From M16: the request on a connection of its own, which an older daemon
    refuses without harm, and its version constant. Its prompt matching is of no
    use here, as it compares whole prompts.
  - One search at a time; what is typed meanwhile is looked for next. Output
    starts a new one after 200 ms. A full history (10,000 rows of 152 columns)
    takes 14 ms in release, 150 ms in debug.
  - The bar takes its room from the terminal, which is resized, as in Zed: laid
    over it, it would hide matches that cannot be scrolled out from under it.
  - Tests: `a_search_finds_what_scrolled_out_of_the_screen` (daemon),
    `cmd_f_finds_what_scrolled_away_in_the_focused_pane` (app and daemon),
    `cmd_f_searches_as_one_types_and_scrolls_to_the_matches`, and
    `search_bar`'s. Checked to fail with the code broken on purpose: query not
    escaped, searches piling up, a refresh that scrolls, the pane not followed.

### End

- End: 2026-12-13 03:31. 1 item done, none blocked, one commit on `main`, not
  pushed. `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo
  test` green.
- Not checked visually: the screen was locked.
- Left behind: `target/tmp/search-release` (1.4 GB, git-ignored), the build the
  measure was made with. Deleting it is refused to Claude:
  `! rm -rf target/tmp/search-release`.

### À valider

- **Claude tabs.** In fullscreen mode, which the user runs, the search covers the
  screen only, as the TODO says of programs on the alternate screen; the bar then
  says "2 of 5 on screen". The README points to Claude Code's own search
  (`ctrl-o`, then `/`). Two leads, not built: have the previous match page Claude
  Code up until one shows, as M16 does for prompts; or have `cmd-f` open Claude
  Code's own search in such a tab. **Settled by the user on 2026-12-13**: the first
  one, both ways. Tried on a fake fullscreen Claude in a real terminal, 2,500 rows:
  50 ms a page in release, 20 of them the fake's own drawing.
- The search starts at the match nearest to the bottom of the screen, and `enter`
  goes down, as settled: from the latest match, the first `enter` goes around to
  the oldest one. `shift-enter` goes up. Left out: `enter` upwards, as in iTerm.
- Opening and closing the bar resizes the terminal by two rows: full-screen
  programs redraw. **Settled by the user on 2026-12-13**: that flickers, so the bar
  now floats over the bottom right corner and the terminal keeps its size. Seen on
  screen. What it covers there can only be read by closing it, or by scrolling when
  there is something to scroll.
- The defaults of the TODO as they were: plain text, whatever the case, followed
  as output comes.
- The current match has the theme's color twice as strong and an outline of it.
  Themes without `search.match_background` (all but the Catppuccin Blur ones) get
  their warning color at 30 %.
- A word that Claude Code itself cut over two rows is not found; one the terminal
  wrapped is.

### Next steps

- Rebuild (`scripts/bundle.sh`), then "Quit and Stop All Sessions" once: the
  search is the daemon's. Until then the bar says so.
- Look at the bar: in a narrow pane, with the sidebar hidden, in a light theme.

## Session 2026-12-13 05:20

- Branch: `main`, as asked (no AFK branch). Not pushed.
- Start: 2026-12-13 05:20
- Scope: M12, the command palette on `cmd-k`; clearing the terminal moves to
  `cmd-shift-k`.

### Items

- **Command palette — done, not checked visually.** `src/app/command_palette.rs`,
  `src/app/commands.rs`, `src/app/mod.rs`, `src/app/workspace.rs`,
  `src/app/terminal_view.rs` (the shortcut its test presses), README.
  - `commands.rs` is the one table of names: the menus take theirs from it too. A
    test fails when an action is added without a name there.
  - The list is what `Window::available_actions` says when the palette opens, so a
    draft's commands show in a draft only, the terminal's in a terminal only. The
    palette leaves itself out.
  - A command runs once the keyboard is back where it was: "Clear Terminal" clears
    the terminal one was in. Going elsewhere, to another tab for instance, closes
    the palette; the window losing the keyboard does not.
  - The fuzzy match is ours, some 40 lines: the letters in order, those at the
    starts of words first, then those in a row. Zed's is GPL, and a crate would be
    a lot for 40 names.
  - Tests: `commands_run_from_where_the_keyboard_was`,
    `the_palette_gives_the_keyboard_back_to_what_had_it`,
    `what_is_typed_matches_the_starts_of_words_and_runs_of_letters_first`,
    `shortcuts_read_as_in_the_menus`, `every_action_has_a_name_of_its_own`.
    Checked to fail with the code broken on purpose.

### End

- End: 2026-12-13 05:25. 1 item done, none blocked, one commit on `main`, not
  pushed. `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo
  test` green.
- Not checked visually: the screen was locked.

### À valider

- The commands run last come first while the field is empty, and break ties once
  something is typed; forgotten when Ruche quits (the TODO's default).
- The rest is in the order of the menus, not by name.
- Every command that can run is listed, even one with nothing to do at the moment:
  "Go to Tab 7" with three tabs, "Go to Left Pane" without a split.
- Names made up for what the menus did not have: "Clear Terminal", "Go to Tab 1",
  "Go to Left Pane", "Go to Pane Above", "Reset Zoom", "Select All" (the prompt, in
  a Claude tab).
- Shortcuts show as macOS's menus write them (⇧⌘K). A command with several shows
  one: `ctrl-tab` for Next Tab, `cmd-+` for Zoom In.

### Next steps

- Rebuild (`scripts/bundle.sh`) and open Ruche again: the palette is the app's, it
  needs no new daemon.
- Look at the palette: the hint in the empty field, the colors of the letters that
  match, a light theme, a small window.
