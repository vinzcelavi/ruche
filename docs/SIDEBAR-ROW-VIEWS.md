# Sidebar rows as cached views

Asked by the user on 2026-12-10, to run in a session of its own. A big change
across several files: work on a branch of its own.

## Why

While a Claude works or waits, or a shell runs something, the sidebar animates
(`src/app/animation.rs`): ten times a second, the `Workspace` is notified and
GPUI lays the whole window out again. Measured on the user's Ruche, with one
Claude at work and about twenty tabs (`top -l 11 -s 2`, then `sample <pid> 5`):

| Step | Ruche's CPU | Main thread idle | Paint (samples) | Layout + prepaint (samples) |
|---|---|---|---|---|
| Animations at each frame of the screen, Dock icon redrawn from its file | ~74 % | ~1 % | 462 | ~530 |
| Dock icon from a kept bitmap (`22a3cfd`), animations at 20 fps (`944d788`) | ~28 % | 24 % | 462 | 530 |
| Terminals as cached views (`9d30370`) | ~26 % | 47 % | 168 | 518 |
| Animations at 10 fps (`0e88c6f`) | ~26 % (18 to 38) | 48 % | 302 | 436 |

Halving the animations' rate changed nothing measurable: the window was still
being drawn 45 % of the time. Most frames come from elsewhere: the terminal on
screen (here a Claude at work, redrawing its spinner several times a second)
notifies its view, GPUI marks every ancestor dirty, and the `Workspace`
renders again and lays the whole sidebar out, at each update of that
terminal. The terminal itself is drawn from the cache unless it changed.

What is left is the layout and prepaint of the whole sidebar at every frame,
whatever asked for the frame: a tick of the animations or an update of the
terminal on screen. The goal: such a frame lays out and paints only the rows
that changed, and reuses every other row as it was.

## Where things are

- `src/app/animation.rs`: the animations' clock (`now`, `progress`), `FRAME`,
  and `Workspace::animate`, the ticker that notifies the `Workspace` while
  `animates()` holds.
- `src/app/sidebar.rs`: `render_sidebar` → `render_rows` →
  `render_project_block`, `render_project`, `render_tab`, `render_draft`;
  `tab_row`. The parts that move: `status_icon` (the sphere), `terminal_icon`
  (the `>_`), `shimmering_title`. `shaken` says why only a row's content
  shakes, never the row.
- `src/app/waiting.rs`: `glowing`, `shaking`, `tint`, read from the clock.
- `src/app/workspace.rs`, `render_layout`: the terminals as
  `AnyView::cached(StyleRefinement::default().size_full())`, the pattern to
  follow.
- GPUI 0.2.2, `src/view.rs`: a cached view is reused when its bounds, content
  mask and text style are the same, it is not dirty, and the window is not
  refreshing. `src/window.rs`, `mark_view_dirty`: a notify marks the view and
  all its ancestors dirty.

## Design

- One entity per row: a tab, and a project's header, kept by id in the
  `Workspace`, created and dropped as tabs and projects come and go.
- A row draws only what it holds: a snapshot of what it shows (title, branch,
  author, state, colors, hovered, selected, renaming, unread, drag state, the
  settings it uses…), compared with `PartialEq`. The workspace hands each row
  its snapshot, and the row notifies only when it changed. A row's `render`
  must not read the `Workspace`: everything it shows comes in its snapshot,
  or its cache goes stale or never holds.
- Its listeners (click, right click, double click to rename, hover, drag and
  drop) go back to the workspace through a `WeakEntity<Workspace>`.
- Each row is placed as `AnyView::cached` with its size: a row's height is
  `tab_height` or `tall_tab_height`, its width the list's.
- The ticker notifies only the rows that move (at work, waiting, running,
  finished), not the `Workspace`. A notify still marks the ancestors dirty, so
  the `Workspace` renders again, but its tree is then a list of cached views:
  cheap. Check it in a sample.
- Why not only the moving parts as views: a notify marks the ancestors dirty,
  so the whole sidebar would be laid out again anyway. The still rows must be
  cached views themselves.

## Pitfalls

- Hover styles, the tab's card, menus (`anchored`, `deferred`), the rename
  editor inside a row, drop lines and the drag ghost, the unread dot, compact
  mode, folded projects that show the tab needing the user: each must still
  update. GPUI refreshes the window on focus changes and, for hover styles, on
  hover changes; anything else must reach the row through its snapshot.
- The theme and the settings reload live: a row must be told, as the
  terminals are by `apply_settings`.
- A waiting row's content shakes, never the row: a click pressed before a move
  and released after must not be lost
  (`a_waiting_tab_can_be_clicked_whatever_its_animation`).
- The sidebar's width changes the rows' bounds: their cache must not survive
  it, which GPUI handles by the bounds.

## Checks

- `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test`;
  every test of `sidebar.rs` and `sidebar_edge.rs` stays green. Add one that
  shows a still row is not rendered again on a tick of the animations.
- CPU, before (on `main` at the start) and after, on an isolated release
  instance (see "Checking on screen" in `docs/TODO.md`): `cargo build
  --release`, `target/release/ruche` with its own `RUCHE_STATE_DIR` and
  `RUCHE_CONFIG_DIR` under `target/tmp/`, about twenty tabs, one fake Claude
  kept at work (`ruche hook UserPromptSubmit` with its `RUCHE_SESSION_ID`, or
  a fake command that sets a title starting with `◐ `). Then `top -l 11 -s 2
  -pid <pid> -stats pid,cpu` and `sample <pid> 5`; give the numbers in the
  commit message and complete the table above.
- Never stop or restart the user's own Ruche or its daemon, and never run
  `scripts/bundle.sh`: the user does it, then measures on their own Ruche.
