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

### To validate

