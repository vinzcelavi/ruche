# TODO

Read `docs/BRIEF.md` first. Each milestone ends with `cargo build`,
`cargo clippy --all-targets -- -D warnings` and `cargo test` green.

## M0 — Scaffold

- [x] `cargo init` (edition 2024), deps `gpui` 0.2, `alacritty_terminal` 0.26, `serde`, `serde_json`; `.gitignore` has `target/`. Subcommands `ruche`, `ruche daemon`, `ruche hook <event>` (plain `std::env::args` or `clap`, your call) (done in AFK — crate builds, subcommands parsed with `std::env::args`, stubs for now)
- [x] Theme loading: parse the Zed theme JSON (`assets/themes/catppuccin-blur.json`, embedded with `include_str!`) into a `Theme` struct holding the keys we use (chrome + `terminal.*` + `background.appearance`). Unit test: Mocha's `terminal.background` is `#1e1e2e`, appearance is `blurred` (done in AFK — `src/theme.rs`, all four built-in themes load)
- [x] Settings: embedded JSONC defaults, `~/.config/ruche/settings.json` merged over them (created with the defaults on first launch), `~` expansion. Unit tests on merge and on a malformed file (falls back to defaults, logs the error) (done in AFK — `src/settings.rs`, defaults in `assets/settings/default.jsonc`)
- [x] Embed Lilex and IBM Plex Sans (`include_bytes!`) and register them with GPUI's text system (done in AFK — `src/fonts.rs`, checked against the real macOS text system in `tests/fonts.rs`)
- [x] Empty GPUI window: blurred background, transparent title bar, sidebar placeholder (220 px, `panel.background`, right `border`) and main area, all colors from the theme (done in AFK — `src/app.rs`; not checked visually, screen capture refused)

## M1 — Daemon (headless)

- [x] Session: spawn a PTY child (`alacritty_terminal::tty` or `portable-pty`) with cwd, env and size; reader thread feeds bytes into a `Term` through the `vte` processor; track exit status (done in AFK — `src/daemon/session.rs`, 5 tests on real PTYs)
- [x] Protocol types and framing (length-prefixed, `serde` + `postcard` or `bincode`), round-trip unit tests (done in AFK — `src/protocol.rs`, `postcard`, u32 LE length prefix)
- [x] Unix socket server in `~/Library/Application Support/Ruche/daemon.sock`; stale socket detection; one instance only; `daemon.log` (done in AFK — `src/daemon/server.rs`, `flock` for the single instance)
- [x] `Create` / `List` / `Attach` (full `Snapshot`) / `Input` / `Resize` / `Scroll` / `Close` (done in AFK — requests in `src/daemon/server.rs`, frames built in `src/daemon/screen.rs`)
- [x] Damage-based `Update` frames, coalesced (~8 ms), with cursor, mode flags, display offset, title (OSC 0/2) (done in AFK — update thread per session, 8 ms coalescing; title goes through `Sessions`)
- [x] Integration tests with real PTYs and no `claude`: run `printf` → snapshot contains the text; send input to `cat` → echoed; resize → `stty size` reports it; close → process gone; detach + reattach → same screen (done in AFK — `tests/daemon.rs`, `/bin/sh` and fake commands only)

## M2 — GPUI client, one terminal

- [x] Connect to the daemon, start it detached if the socket does not answer (retry with backoff, error state in the UI if it never comes up) (done in AFK — `Connection::connect_or_start`, link thread, connecting / error states with Retry)
- [x] Render the attached session's lines: cell grid in Lilex at `buffer_font_size`, 16 ANSI + 256 + truecolor, bold/italic/underline/inverse/dim, wide chars, cursor shapes, blinking optional (done in AFK — `src/app/terminal_view.rs`, `src/spans.rs`; not checked visually)
- [x] Keyboard input → bytes (honor app cursor mode, alt as meta, `cmd-c` / `cmd-v` with bracketed paste, `cmd-k` clears); IME composition if cheap, otherwise log it as later (done in AFK — `src/keys.rs`, input handler with dead keys / IME; `cmd-c` comes with selection)
- [x] Resize on window/layout change → `Resize` with the cell metrics (done in AFK — computed at prepaint, sent only when cols or rows change)
- [x] Scroll wheel → scrollback (or mouse reporting when the app asked for it); mouse selection, double-click word, triple-click line; copy (done in AFK — `src/mouse.rs`, `src/selection.rs`, handlers in the terminal view)
- [x] Visual check: screenshot the window if possible (`screencapture -l <window id>`), save it in `docs/`; otherwise write "not checked visually" in the log (done in AFK — not checked visually: no Screen Recording permission; checked through `examples/dump_sessions.rs`)

## M3 — Sidebar and tabs

- [x] Sidebar lists the daemon's sessions in order, active one highlighted (`element.selected`), Zed panel styling, `+` button at the bottom (done in AFK — `src/app/sidebar.rs`; not checked visually)
- [x] `cmd-t` → Claude session (`new_tab.command` in `new_tab.cwd`, then zsh stays); `cmd-shift-t` → plain zsh. Test with a fake command, never the real `claude` (done in AFK — actions `NewClaudeTab` / `NewShellTab`, tested with a fake command)
- [x] `cmd-w` with confirmation when a non-shell process runs; `cmd-1`…`cmd-9`; `cmd-shift-[` / `cmd-shift-]` (done in AFK — daemon answers `Busy` when the shell runs something; native confirmation)
- [x] Auto titles from OSC 0/2, falling back to the cwd basename; double-click to rename (manual name wins over OSC) (done in AFK — `Rename` request, inline editor in `src/app/name_editor.rs`)
- [x] Drag and drop to reorder; order kept by the daemon (done in AFK — `Reorder` request; GPUI drag and drop on the tab rows)
- [x] Session exit: Claude tab whose zsh also exited shows "exited" and can be closed or restarted (done in AFK — `Restart` request, "exited" marker and Restart / Close bar)

## M4 — Persistence

- [x] Quit the app, relaunch → same tabs, same order, same screens, processes still running (integration test at daemon level + manual check) (done in AFK — tests at daemon and app level; real binaries checked through the session dump, not by eye)
- [x] `sessions.json` (order, titles, kind, cwd, layout, Claude `session_id`) written atomically on every change (done in AFK — `src/daemon/store.rs`; layout joins with M6, Claude ids with M5)
- [x] Fresh daemon with a saved `sessions.json` and no live sessions (reboot) → recreate the tabs; Claude tabs run `claude --resume <session_id>`, shells open in their last cwd (done in AFK — restored at daemon start; `--resume` tested with a fake command)
- [x] Menu: "Quit" (app only, `cmd-q`) and "Quit and Stop All Sessions" (done in AFK — `Shutdown` request; both items in the app menu)

## M5 — Claude status

- [x] Write Ruche's hooks file and launch Claude with `--settings <path>`; `ruche hook <event>` reads stdin + `RUCHE_SESSION_ID`, sends to the daemon, exits fast and silently when the daemon is down. Unit test the stdin parsing with captured payload shapes (done in AFK — `src/hook.rs`, `src/daemon/claude.rs`; payload shapes from the docs, not captured)
- [x] `SessionStart` stores the `session_id`; `UserPromptSubmit` / `Notification` / `Stop` set working / waiting / done; daemon broadcasts `Status` (done in AFK — state machine in `ClaudeState::after`; `Status` + `Sessions` broadcasts)
- [x] Sidebar dot per state, theme colors (done in AFK — accent (breathing) / warning / muted; not checked visually)
- [x] Notification when a tab turns "waiting" and is not visible or the window is not focused; click focuses it if feasible (done in AFK — `osascript` fallback; click-to-focus not feasible before the bundle)

## M6 — Splits

- [x] Split the active area right (`cmd-d`) and down (`cmd-shift-d`); each pane shows one session; focus with click and `cmd-alt-arrows`; draggable dividers (done in AFK — `src/layout.rs` + pane tree in the workspace; not checked visually)
- [x] Sidebar shows which sessions are on screen; selecting a hidden one replaces the focused pane (done in AFK — left bar per tab: focused / on screen / hidden; not checked visually)
- [x] Layout saved with the sessions (survives quit and reboot) (done in AFK — `layout` in `sessions.json`, `GetLayout` / `SetLayout`)

## M7 — Settings and themes, live

- [x] Live reload of `settings.json` (fonts, sizes, theme, sidebar width) without restarting (done in AFK — file polled every 500 ms; applied to the window and every pane)
- [x] Extra themes from `~/.config/ruche/themes/*.json`; `theme.mode: "system"` follows macOS appearance (done in AFK — `Theme::resolve`: user themes first, fallbacks for sparse themes, system mode)

## M8 — App bundle

- [x] `scripts/bundle.sh` builds `target/release/Ruche.app` (Info.plist, bundle id `dev.ruche.Ruche`, placeholder icon); notifications use `UNUserNotificationCenter` from the bundle. Do not install it outside the repo (done in AFK — bundle built and verified under `target/release`; `UNUserNotificationCenter` code never posted for real)
- [x] README: install, settings reference, shortcuts, architecture in a few lines (done in AFK — rewritten: install, shortcuts, settings, status, architecture)

## Later

- Search in scrollback (`cmd-f`), clickable URLs and paths, font ligatures toggle
- Command palette
- Daemon as a launchd agent
- Sidebar groups per project folder
