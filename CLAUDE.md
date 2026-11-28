# Ruche

macOS terminal in Rust (GPUI + alacritty_terminal) that looks like Zed and only
shows terminals: tabs in a left sidebar, `cmd-t` opens Claude Code in `~/code`,
sessions survive quitting the app thanks to a daemon. Start with
`docs/BRIEF.md` (settled decisions, architecture) and `docs/TODO.md`
(milestones, read by `/next` and `/afk`).

## Rules

- Everything is English: code, comments, commits, README, `docs/`.
- New docs go in `docs/`, named UPPERCASE-WITH-HYPHENS.md.
- Never read Zed's files at runtime: theme and fonts are vendored in `assets/`.
- Tests never start the real `claude` (it costs requests); use a fake command
  through the `new_tab` setting.
- Never edit `~/.claude/settings.json`: Claude hooks go through
  `claude --settings <ruche file>`.
- Zed's crates other than `gpui` are GPL-3.0: reference only, no verbatim copy.

## Checks

`cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
