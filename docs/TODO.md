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

## M9 — Sidebar, transparency, prompt history

Settled with the user on 2026-12-02: do not reopen these choices. New settings
go in `assets/settings/default.jsonc`, the README table and the settings panel
when the item says so, and are written in place like the theme
(`settings::save_theme_setting`, to generalize to any section and JSON value).

- [x] Section labels of the sidebar (`section_label`): `PINNED`, `PROJECTS`, `TABS` in capitals, smaller than the tabs (about 11 px at the default UI size) and in a gray more discreet than `text_muted`, derived from the theme so that it works in light themes too. GPUI 0.2 has no letter spacing: do without. The `+` of Projects keeps its size and color (done in AFK — `Theme::text_faint`, 11 px)
- [x] Sidebar width by dragging its right edge: resize cursor, thin accent line on hover and during the drag, about 160 to 480 px, double click back to 220. Live during the drag, written to `sidebar.width` once, on release. The terminal must not start a selection during the drag, nor the daemon be flooded with resizes (done in AFK — `src/app/sidebar_edge.rs`, one resize on release)
- [x] `cmd-s` hides and shows the sidebar; dragging the edge far to the left hides it too. Not saved: a relaunch shows it. While hidden, the traffic lights stay clear of the terminal text, `cmd-,` still opens the settings panel (placed from the window's edge) and every tab shortcut works. Add it to a View menu and to the README (done in AFK — `ToggleSidebar`, View menu)
- [x] Floating sidebar: `sidebar.floating`, **on by default**, with a switch in the settings panel that applies at once. On: a card detached from the window's edges (about 8 px), all corners rounded (about 16 px), slightly lighter than the window background, which is the terminal's; traffic lights inside the card. Off: today's sidebar. GPUI fixes the traffic lights' position when the window opens: find one that suits both. Mind what assumes a sidebar glued to the edges: `is_over_gear`, the panel's position, `available` widths of the fading texts, tests' positions, resizing from the edge (done in AFK — `src/surfaces.rs`, traffic lights at (18, 18))
- [x] Transparency: `window.opacity` (0.3 to 1) and `window.blur` (bool), both absent by default, which leaves the theme in charge as today. In the settings panel, a slider (percentage next to it, live while dragging, saved on release) and a Blur switch. They apply to the whole window, terminal included, with any theme: make the theme's colors opaque first, then apply the opacity once per region (a translucent panel painted over a translucent background would come out darker). Text, colored cells, menus, the settings panel and the popups stay opaque. Blur off is `WindowBackgroundAppearance::Transparent`, so that what is behind stays sharp; 100% is opaque (done in AFK — `Surfaces`, slider and switch; blur not visible on this Mac, see the log)
- [x] Prompt history: in a Claude tab, hovering the word `history` in Claude Code's status line opens a popup above it with the last 8 prompts of the conversation, the latest at the bottom, each cut to two lines. A click on one copies its full text and says so; the pointer can go from the word to the popup without closing it; nothing reaches Claude from clicks in the popup. Only the word on its own, on the rows below the prompt box (after the last full-width `─` rule), counts: elsewhere it is ordinary text. Source: `history.jsonl` (`display`, `sessionId`) in Claude's configuration directory, read from its end by the daemon, which knows the tab's `claude_session_id`. That directory is not always `~/.claude` (`CLAUDE_CONFIG_DIR`): take it from the hook. New protocol messages and fields go last, see the comments in `src/protocol.rs` (done in AFK — `src/app/prompt_history.rs`, `src/daemon/prompt_history.rs`; needs the new daemon)
- [x] `docs/STATUS-LINE-HISTORY.md`: the change the user will make by hand to `~/.claude/hooks/statusline.sh` (never edit that file, nor anything in `~/.claude`). In Ruche (`RUCHE_SESSION_ID` is set): no first line with the last prompt, and `history` in gray right after the caveman badge. In other terminals: exactly as today. Give it as a patch, tried on a copy in the scratchpad with a sample JSON input, with and without `RUCHE_SESSION_ID` (done — tried on a copy, then applied at the user's request)
- [x] Look at all of it: screenshots of an isolated instance (see "Checking on screen" below), floating on and off, sidebar hidden, narrow and wide, opacity at 100% and 70% with and without blur, one dark and one light theme, the history popup. Fix what is off, keep the screenshots under `target/` and list them in the log (done in AFK — 17 captures in `target/m9-screens/`; blur, real hovers and drags not seen, see the log)

### Checking on screen

- Run `target/debug/ruche` with its own `RUCHE_STATE_DIR` and `RUCHE_CONFIG_DIR` under `target/tmp/`, a `sessions.json` with a few tabs and groups, and a fake command (`sh -c '…; cat'`) that prints what is needed, a fake status line included. `ruche hook <event>` with `RUCHE_SESSION_ID` sets the tabs' states
- `screencapture -x -o -l<window id>` works when Ruche has the screen recording permission, the screen is unlocked and the display awake. If it fails, log "not checked visually" and go on
- Never post mouse or keyboard events: they land in the user's real windows. To show a hover or an open panel, add a temporary line of code, then check with `git diff` that it is gone
- Never stop or restart the user's own Ruche or its daemon (the session runs in it), and do not run `scripts/bundle.sh`. Stop the isolated instance and its daemon by their pid

## M10 — Status icons that call for attention

Asked by the user on 2026-12-05. The user is AFK: no question can be asked. Read
`src/app/waiting.rs` (the wiggle and the Dock badge), `status_icon` and
`terminal_icon` in `src/app/sidebar.rs`, and `question` in `src/hook.rs` first.
Nothing here can be checked on screen: log "not checked visually".

- [x] Claude's mark turns yellow (`ClaudeState::Waiting`, theme's warning color) and wiggles in a loop whenever Claude waits for an answer or an action. Permissions and dialogs already do (any `Notification` hook but the idle reminder). A turn that ends on a question must too, and today only counts when the *last* line asks: widen `question()` in `src/hook.rs` to any of the last three lines of text, separator lines (`---`, `***`, `___`) left out; the notification shows that line. Keep the idle reminder ignored. Test with this real end of a turn, which must count: `"…qu'il finira par oublier.\n\n**Et chez vous : ce genre de garde-fou, vous le mettez dans le code, ou vous comptez plutôt sur le prompt et les evals ?**\n\n---\n\nSi vous voulez une question moins directe : « Je serais curieux de savoir où vous placez la frontière entre ce que l'agent décide et ce que le code garantit. »"`, and with a turn whose question is four lines or more from the end, which must not. The hook runs from the app bundle, so this needs no daemon restart. (Checked on screen by the user on 2026-12-05: the yellow wiggle works. Still to do: widening `question()`, which reads only the last line.) (done in AFK — `question()` reads the last three lines of text, rules left out, and shows the last one that asks; checked on screen by the user on 2026-12-05: works)
- [x] A terminal tab (no Claude in it, see `has_claude`) shows when its shell runs something: a lighter band sweeps across its `>_` icon every two seconds, like the shimmer of Claude Code's loader. The daemon knows (`Session::foreground_process`); the app does not. Have the daemon look every second and tell the clients that asked, on change only: a new `ClientMessage` to ask and a new `ServerMessage` with the running process per session, both added last in their enums (postcard numbers variants by position). Bump `protocol::VERSION` and have the app ask only a daemon whose version says it can (see `ACCOUNTS_VERSION` and `link::version`); an older daemon then simply shows nothing, and an older app never gets the new message. If `src/protocol.rs` has uncommitted changes that are not yours, mark this item and the next blocked: another session is changing the protocol. (Checked on screen by the user on 2026-12-05: the `>_` icon does not shimmer while its shell runs something. Nothing implements it yet: no `ClientMessage` / `ServerMessage` for it, `protocol::VERSION` still 1.) (done in AFK — `WatchProcesses` / `Processes`, `protocol::VERSION` 2, band drawn in `terminal_icon`. Checked on screen by the user on 2026-12-05: the band did not show, `text.muted` and `text` being almost the same gray in Catppuccin. Chosen from a mockup: Phosphor's bold `>_`, faded to 35 % of the text color while the shell runs something, crossed by a gradient of light, drawn strip by strip; not checked on screen yet)
- [x] When that process ends, the `>_` icon wiggles in a loop (reuse `waiting::wiggling`) until the tab gets the keyboard or another process starts in it. No wiggle when the tab had the keyboard as the process ended. Note in the README that these two take effect once the daemon restarts ("Quit and Stop All Sessions"); never restart the user's daemon yourself. (done in AFK — `src/app/processes.rs`, README section "Terminal status". Checked on screen by the user on 2026-12-05: works, but too faint on the thin stroke; now on the bold one, and in the warning color as asked by the user on 2026-12-05)

- [x] Claude Code's title glyphs (`◐` `◑` `✳`) never show in the sidebar, in any tab, a terminal tab where Claude was started by hand included (asked with `/afk` on 2026-12-05; done in AFK — `display_title` drops them whatever the tab's kind; checked on screen by the user on 2026-12-05: looks right)

## M11 — Search, links, ligatures

Asked by the user on 2026-12-07 (was under "Later"). What is marked *default*
was chosen by Claude, not by the user: ask before building on it, or, in AFK,
take it and log it under "To validate". New protocol messages and fields go
last in their enums (postcard numbers variants by position): bump
`protocol::VERSION`, add a `*_VERSION` constant as `PROCESSES_VERSION` does,
and have the app ask only a daemon that can, with a message like
`link::OLD_DAEMON` otherwise. Never restart the user's daemon; say in the
README that the change needs "Quit and Stop All Sessions".

- [ ] Search in the scrollback with `cmd-f`, in the focused terminal, Claude tabs included. The daemon owns the terminal and its history (`state.term` in `src/daemon/session.rs`, `terminal.scrollback_lines`, 10 000 by default); the app only gets the visible frame (`Snapshot` / `Update`) and sends `Scroll`. So the daemon searches, with `alacritty_terminal`'s own `RegexSearch` (`alacritty_terminal::term::search`), and scrolls to the match; the app draws the bar and the highlights. A bar at the top of the pane, in Zed's buffer search look: the query field, "3 of 12", previous / next buttons; `enter` next, `shift-enter` previous, `escape` closes and scrolls back to the bottom. *Default*: plain text (the query is escaped, not a regex), case-insensitive, matches redrawn as new output comes in. Highlight every visible match with the theme's `search.match_background` (add it to `src/theme.rs`, with a fallback) and the current one more strongly. Programs on the alternate screen (vim, less) have no scrollback: search covers their screen only. Test in `tests/daemon.rs`: print 200 numbered lines, find one that scrolled out of the screen
- [ ] Clickable URLs and paths: holding `cmd` underlines the link under the pointer (theme's `link_text.hover`) and shows a pointing hand; `cmd-click` opens it, even when the program asks for mouse reports (`mouse::reports_mouse`), which a plain click keeps going to. URLs: `http(s)://…` written in the text, and OSC 8 links, which `alacritty_terminal` keeps on the cell (`Cell::hyperlink`) and the frame would have to carry. Paths: absolute, `~/…`, or relative to the tab's `cwd`, only when the file exists. *Default*: everything opens with `open` (the default app); a `:line:col` suffix is accepted and dropped. A link wrapped over two rows is one link
- [ ] Ligatures: a `terminal.font_ligatures` setting (bool) that sets the buffer font's features (GPUI `FontFeatures`, `calt` and `liga`) where `src/app/terminal_view.rs` builds its `Font`. Check first whether Lilex already forms them today (`->`, `!=`, `=>`): the *default* is whatever the terminal shows now, so that nothing changes for the user. In `assets/settings/default.jsonc`, the README table and the settings panel (a switch)

## M12 — Command palette

Asked by the user on 2026-12-07 (was under "Later"). Zed's `command_palette`
crate is GPL-3.0: reference only, no verbatim copy. Settled with the user on
2026-12-13: the palette opens with `cmd-k`, not `cmd-shift-p`, and clearing
the terminal, on `cmd-k` until then, moves to `cmd-shift-k`.

- [ ] `cmd-k` opens, from anywhere, a terminal or a draft included, a palette in Zed's look: a field over a list, centered near the top of the window, about 500 px wide. It lists every action the user can run from where the focus is (`Window::available_actions`), named as in the menus ("New Claude Tab", not `workspace::NewClaudeTab`: one table of labels shared with `cx.set_menus`, rather than names made up from the identifiers), each with its shortcut. Typing filters with a fuzzy match, best first; arrows move, `enter` runs the action on the element that had the focus before the palette opened, `escape` closes. *Default*: the actions run most recently come first while the field is empty, kept in memory only. Add it to the View menu and to the README
  - `terminal_view::Clear` goes from `cmd-k` to `cmd-shift-k` in `bind_keys` (`src/app/mod.rs`), in the terminal's test that presses `cmd-k`, and in the README's shortcuts; the palette lists it with its new shortcut. In a draft, `cmd-shift-k` still deletes the line

## M13 — Daemon at login

Asked by the user on 2026-12-07 (was under "Later"): after the Mac restarts,
the daemon and the tabs' processes come back on their own, without waiting
for Ruche to be opened. Never write to the user's real `~/Library/LaunchAgents`
nor run `launchctl` for real in tests or in AFK: take the folder from an
environment variable, as `RUCHE_STATE_DIR` does, and test against a folder
under `target/tmp`.

- [ ] A `daemon.start_at_login` setting, off by default, with a switch in the settings panel. On: the app writes `~/Library/LaunchAgents/dev.ruche.Ruche.daemon.plist` (`ProgramArguments`: the bundle's binary and `daemon`, `RunAtLoad` true) and loads it with `launchctl bootstrap gui/<uid>`; off: `launchctl bootout`, and the file is removed. The app keeps starting a daemon itself when none answers, as today (`client::spawn_daemon`). `KeepAlive` must not bring back a daemon stopped on purpose by "Quit and Stop All Sessions": *default*, no `KeepAlive` at all. A daemon started by launchd gets launchd's bare environment (no `LANG`, a short `PATH`), unlike one started from the app: the tabs must come out the same either way (compare `env` in a tab of each). The plist points at the bundle where it was built: say in the README that moving or rebuilding `Ruche.app` elsewhere needs the switch turned off and on again. *Default*: `SMAppService` (macOS 13, needs the plist inside the bundle) is left aside for this simpler file

## M14 — Worktrees

Asked by the user on 2026-12-08, in these words: "gérer les worktrees
automatiquement". What "automatically" covers is still to settle with the user
before building: do not start it in AFK.

- [ ] Handle git worktrees on their own. Today Ruche only reads a worktree's branch for the tab card (`src/git_branch.rs`), and tabs are filed under a project by hand. Claude Code makes its own worktrees under `<repo>/.claude/worktrees/<name>`; one of the user's tabs runs in one. Three leads, to go through with the user, none chosen yet:
  - File on its own: a tab whose directory is a worktree of a project's repository goes under that project by itself, named after its worktree
  - Create: a new Claude tab in a project can start in a fresh worktree, so that several Claudes work side by side without touching the same files
  - Clean up: closing such a tab offers to remove its worktree when nothing in it is uncommitted

## M15 — The tab card follows Claude into its worktrees

Asked by the user on 2026-12-10, settled: fine in AFK (unlike M14). Their
words: "dans la popover le worktree ne se met pas à jour lorsqu'on switch via
l'instance de Claude […] il faudrait mettre : le chemin du projet (sans le
.claude/worktrees/{nom}), le nom du worktree avec une icon devant (comme pour la
branche) et le tout en orange foncé".

- [x] The worktree line never shows: `fetch_details` (`src/app/tab_card.rs`) computes `worktree` but only stores `branch` and `status`. Store it, and test that the card shows it for a tab in a worktree (a fake one, as in `git_branch`'s tests) (done in AFK — `fetch_details` stores it; test `the_card_tells_the_worktree_claude_is_in`)
- [x] The card shows the repository, not the worktree Claude is in. Seen on 2026-12-10: tab 82 (account `pictarine`) ran all day in `~/pictarine/mobile-mockups/.claude/worktrees/creative-print-product-page` after `EnterWorktree` (its `claude` process's cwd, per `lsof`, and its transcript's `cwd` both say so), yet its card showed `~/pictarine/mobile-mockups` and that folder's branch. So the `cwd` in Claude's hooks does not follow `EnterWorktree`, while Claude's process does. Lead: in the daemon's poll (`refresh_cwd`, `process_cwd` in `src/daemon/session.rs`), also read the cwd of the tab's foreground process (Claude), and let it win over the hooks' when it changed since their last report; `docs/BRIEF.md` says the hooks' `cwd` follows Claude's `cd`s, unverified. Test with a fake command that changes its own directory (`sh -c 'cd /usr/share && exec sleep 60'`), never the real `claude`. Do not restart the user's daemon: tell them it takes a restart (done in AFK — the daemon's tick reads the cwd of the terminal's foreground process while a Claude with hooks runs; whichever of hooks and process moved last wins; tests `claude_is_followed_into_a_worktree_its_hooks_do_not_tell` and `a_claude_tab_follows_claude_into_a_worktree`; takes a restart of the daemon)
- [x] In a worktree, the card reads: the project's path (the repository's, without `.claude/worktrees/<name>`), then the worktree's name with an icon before it, as the branch line has one; both lines in Claude's darker orange (`WORKTREE_COLOR`). The branch line stays as it is. Which path the folder's copy button copies, and the icon (the folder already there, or a Phosphor one such as `tree-structure`): choose, and log the choice under "À valider" (done in AFK — `project_path` and `worktree_line` in `src/app/tab_card.rs`; the folder icon kept, the copy button copies the real folder; not checked visually)

## M16 — A prompt of the history, a click away in the scrollback

Asked by the user on 2026-12-11, settled: "ce serait dingue si au clic sur
l'item de l'historique ça scrollTo() sur la question concernée". Fine in AFK.
Their choices: built in AFK that evening; copying moves to a button that shows
on the hovered row.

- [ ] A click on a prompt of the history popup (`src/app/prompt_history.rs`, today `PromptPopup::copy`) scrolls the terminal to where Claude Code shows that prompt in the scrollback. The daemon owns the scrollback (`state.term` in `src/daemon/session.rs`); the app only gets the visible frame and sends `Scroll { id, delta }`. So the daemon searches the grid, history included, and sets the display offset: a new `ClientMessage` (for instance `ScrollToPrompt { id, text, from_end }`), and an answer the popup can tell the user with when the prompt is not found. Protocol rules as in M11: new variants last, bump `protocol::VERSION`, a `*_VERSION` constant as `PROCESSES_VERSION`, the app asks only a daemon that can; with an older one the click copies, as today. Never restart the user's daemon: the README says the change needs "Quit and Stop All Sessions"
  - Matching: the history comes from the transcript, with the whole text; the screen shows a prompt as Claude Code draws it (`> ` or `❯ ` at the start of the row, on a background), wrapped at the terminal's width, with `[Pasted text #1 +20 lines]` and `[Image #1]` in place of what was pasted. Match on the start of the prompt's first line (some 40 characters, spaces made single), across wrapped rows (`src/reflow.rs` knows Claude's cut rows). The same prompt sent twice: the n-th from the bottom, n being how many prompts after it in the history have the same text
  - Not found (past `terminal.scrollback_lines`, a resumed conversation, `/clear`): the popup says so on the row for a moment, nothing scrolls. *Default*, to log under "À valider": the prompt's row lands two rows below the top of the screen; the popup closes once it scrolled
  - Tests in `tests/daemon.rs` with a fake Claude printing 200 lines among a few `> ` prompts: one that scrolled out of the screen comes to the top, a missing one is told, a repeated one is found by its rank from the bottom. In the app, update `the_word_history_opens_the_last_prompts_and_a_click_copies_one`
- [ ] The copy moves to a button on the hovered row, at its right, as the tab card's `copy_button` (`src/app/tab_card.rs`: the copy icon, then a check for a moment); clicking it does not scroll
