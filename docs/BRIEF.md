# Ruche — brief

A standalone macOS terminal in Rust that looks and feels like Zed, but shows
nothing but terminals: a sidebar of tabs on the left, the active terminal (or a
split of several) on the right. Its reason to exist: `cmd-t` opens a new Claude
Code instance in `~/code`, and those instances keep running when the app quits.

The user currently runs Zed with Catppuccin Mocha (Blue Blur+), the terminal
docked left, buffer font size 12, UI font size 16. Zed will be uninstalled
eventually: **Ruche must not read anything from Zed at runtime.** Everything it
needs (theme, fonts) is vendored in `assets/`.

These decisions come from a design quiz with the user (2026-11-28). They are
settled; do not re-open them. Anything not covered here is yours to decide —
take the simplest reversible option and log it.

## Settled decisions

| Topic | Decision |
|---|---|
| UI | GPUI (`gpui` 0.2.x from crates.io), Zed's own framework |
| Terminal emulation | `alacritty_terminal` 0.26.x (what Zed uses) |
| Layout | Left sidebar listing terminals (Zed panel look), pinned ones first, then by project (a folder; tabs are filed by hand, not by where they run), active terminal fills the rest; the right area can be split |
| `cmd-t` | Login zsh in `~/code` that runs `claude`; when Claude exits, the tab closes; when it fails, the zsh stays to show why (settled on 2026-12-07) |
| `cmd-alt-t` | Plain login zsh in `~/code` |
| `cmd-n` | A draft (settled on 2026-12-03): the one kind of tab that is not a terminal. Plain text kept until its tab is closed, tied to no file (`cmd-shift-s` saves a copy to one); `cmd-enter` pastes it in the last terminal without sending it. The app's alone: the daemon only sees its id in the layout |
| Persistence | A home-made Rust daemon owns every PTY. Quitting the app leaves the sessions running; relaunching reattaches to them |
| Config | `~/.config/ruche/settings.json`, JSONC, key names mirror Zed's where an equivalent exists |
| Theme | Zed theme JSON format; Catppuccin Blue Blur+ and popular Zed themes built in (`assets/themes/`), picked in a panel that edits `settings.json`; default `Catppuccin Mocha (Blue Blur+)`, blurred window background |
| Fonts | Lilex (terminal) and IBM Plex Sans (UI), Zed's defaults, vendored in `assets/fonts/` and embedded in the binary |
| v1 extras | Claude status per tab + notifications, auto tab titles, tab shortcuts, splits |
| Language | Everything in English: code, comments, commits, README, `docs/` |
| Name | `ruche` (binary, crate, app name `Ruche`) |
| Brand | The bee of the app icon, in its colors, and `Ruche`, centered in the sidebar's bottom bar between `+` and the gear, in the section labels' color; its wings outlined in a light theme; a click opens the About panel, which says what Ruche is built on and who made it (settled on 2026-12-07) |

## Architecture

One crate, one binary, two roles:

- `ruche` — the GPUI app (thin client).
- `ruche daemon` — the session server. The app starts it detached (`setsid`,
  stdio to a log file) when its socket does not answer, then connects.
- `ruche hook <event>` — called by Claude Code hooks, forwards the event to the
  daemon (see "Claude status").

State lives in `~/Library/Application Support/Ruche/`: `daemon.sock`,
`daemon.log`, `sessions.json`.

### Daemon: single source of truth

The daemon owns, per session: the PTY, the child process, and the
`alacritty_terminal::Term` (grid, scrollback, modes, title). It reads the PTY
itself and feeds bytes into `Term` with the `vte` processor (do not use
alacritty's `EventLoop`, the daemon needs the bytes and the lock to itself).

The app is a **thin client**: it never parses terminal output. Reason: a mirror
`Term` in the client would drift from the daemon's (modes, charsets, cursor
state are not in the grid), and reattaching would need the full byte history.

Protocol over the Unix socket: length-prefixed frames, `serde` + `postcard` (or
`bincode`; pick one and keep it). Roughly:

- client → daemon: `List`, `Create { kind, cwd }`, `Attach { id }`,
  `Detach`, `Input { id, bytes }`, `Resize { id, cols, rows, cell_px }`,
  `Scroll { id, delta }`, `Close { id }`, `Rename`, `Reorder`, `SetLayout`.
- daemon → client: `Sessions(list)`, `Snapshot { id, lines, cursor, mode,
  display_offset, title }` on attach, then `Update` frames carrying only the
  damaged lines (use `Term::damage()`), coalesced to at most one per ~8 ms;
  `Exited { id, status }`; `Status { id, claude_state }`.
- `mode` carries what the client needs to encode input: app cursor keys,
  bracketed paste, mouse reporting modes, focus events.

Several clients may attach (useful for tests); size follows the last resize.

Selection and copy can live in the client, working on the lines it received.
Scrollback is scrolled by the daemon (`Scroll`), which then sends the visible
lines.

### Sessions

- `cmd-t`: `zsh -l -i -c '<claude command>; exec zsh -l -i'`, cwd `~/code`,
  env `RUCHE_SESSION_ID=<id>`, `TERM=xterm-256color`, `COLORTERM=truecolor`.
- The command is configurable (`new_tab` in settings) so tests can use a fake
  script instead of the real `claude`. **Tests must never start the real
  `claude`.**
- `cmd-w` closes the tab and kills its process group (SIGHUP). If a process
  other than the shell is running in it, ask for confirmation first.
- `cmd-q` quits the app only. A menu item "Quit and Stop All Sessions", just
  above "Quit Ruche", also stops the daemon, once the user confirms it (settled
  on 2026-12-07).
- After a reboot the daemon is gone, but `sessions.json` (order, titles, cwd,
  kind, layout, Claude `session_id`) survives: the new daemon recreates the
  tabs, and Claude tabs relaunch with `claude --resume <session_id>`.

### Claude status

Ruche launches Claude as `claude --settings <path>` where `<path>` is a
Ruche-owned JSON file (written to `~/Library/Application Support/Ruche/`) that
declares hooks calling `ruche hook <event>`. This adds hooks for Ruche's
sessions only; **never edit the user's `~/.claude/settings.json`**.

| Hook | Status |
|---|---|
| `SessionStart` | record `session_id` in `sessions.json` |
| `UserPromptSubmit` | working |
| `Notification` | waiting for you (a permission for instance); nothing for the idle reminder |
| `Stop` | done, or waiting for you when the turn ends on a question |
| `PreToolUse` | what Claude is about to do: the description it gives a command, else the tool and its file |
| `PostToolUse` | working again after a permission; the Markdown checklist a tool just wrote, if it has two boxes or more |

The hook reads its JSON on stdin and `RUCHE_SESSION_ID` from the environment.
It must return fast and never block Claude, even when the daemon is down.

The sidebar shows a dot per tab (working: animated or accent; waiting: warning
color; done: muted). When a tab goes to "waiting" or "done" and the window is not
focused or the tab is not visible, post a macOS notification (needs the `.app` bundle
for `UNUserNotificationCenter`; until then, `osascript -e 'display
notification ...'` is an acceptable fallback). Clicking it focuses the tab when
feasible.

Claude Code's own title glyphs (`◐` / `◑` turning while it works, `✳` at rest)
never show in the sidebar, in any tab, a terminal tab where Claude was started
by hand included (settled on 2026-12-05). The sidebar's icon is the only status
a tab shows: the sphere of pixels of the Dock's dots, in the tab's colors, in
place of Claude's mark and Claude Code's star (settled on 2026-12-10). In such
a terminal tab, that title is what tells Claude is there: while its shell runs
something, it shows the sphere, sparkling while Claude works, as a Claude tab
does, not the `>_` icon (settled on 2026-12-07). A name the user gave the tab
hides that title: then the program the shell runs tells, `claude` or a
binary named after Claude Code's version, and only a still sphere shows
(settled on 2026-12-09).

Within a project, or among the tabs in none, a tab where Claude starts working
moves to the top of its section, and stays there once Claude is done (settled
on 2026-12-10: a sort by what happens in the tabs put them back in place when
Claude was done, which made them hard to find; the tabs in no project too on
2026-12-11). Pinned tabs keep the order given by hand. The title of a tab where Claude works shimmers.

### Settings

`~/.config/ruche/settings.json`, JSONC, created on first launch with commented
defaults. Defaults are embedded in the binary (single source of truth, like
`tuning.toml` in `~/code/bloby`). Reloaded live when the file changes.

```jsonc
{
  "theme": { "mode": "dark", "light": "Catppuccin Latte (Blue Blur+)", "dark": "Catppuccin Mocha (Blue Blur+)" },
  "ui_font_family": "IBM Plex Sans",
  "ui_font_size": 16,
  "buffer_font_family": "Lilex",
  "buffer_font_size": 12,
  "terminal": { "shell": { "program": "/bin/zsh" }, "scrollback_lines": 10000 },
  "new_tab": { "cwd": "~/code", "command": "claude" },
  "sidebar": { "width": 220 }
}
```

`theme.mode` accepts `dark`, `light`, `system`. Extra themes are read from
`~/.config/ruche/themes/*.json` (Zed theme format, so Zed themes drop in).

### Look

Match Zed's terminal panel and its side panels: use the theme's `background`,
`panel.background`, `border`, `element.*`, `text`, `text.muted`, `text.accent`
keys for the chrome and `terminal.*` keys for the grid. The Blur+ theme sets
`background.appearance: "blurred"`: use GPUI's blurred window background, as
Zed does. No title bar text clutter: a transparent title bar with the traffic
lights over the sidebar, as in Zed.

## References

- Zed's source (`zed-industries/zed`): `crates/terminal`, `crates/terminal_view`
  (rendering a `Term` with GPUI, input encoding, mouse, selection),
  `crates/theme` (theme JSON schema), `crates/gpui/examples`. **Zed's crates
  outside `gpui` are GPL-3.0**: read them for reference, do not copy code
  verbatim. If you have to, log it in `docs/AFK-LOG.md`.
- `~/code/bloby`: another Rust project by the same user (winit + Metal), same
  conventions (`CLAUDE.md`, `docs/TODO.md`, hot-reloaded config).
- Assets: Lilex and IBM Plex Sans come from Zed's `assets/fonts/` (OFL, license
  files included). The theme comes from the `catppuccin-blur-plus` Zed
  extension (taciturnaxolotl/catppuccin-blur-zed, no license file upstream;
  Catppuccin itself is MIT). Fine for personal use; check before publishing.
