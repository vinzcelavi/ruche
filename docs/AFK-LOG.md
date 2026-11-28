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

### To validate

- Theme keys are all required: a theme file missing one of the keys Ruche reads
  is rejected. Alternative: per-key fallbacks so that sparse third-party themes
  still load (matters for M7, extra themes).
