# The sidebar as cached views

Asked by the user on 2026-12-10, to run in a session of its own. On
2026-12-11 they chose to do both steps in one AFK session: the blocks (step 1
below), then the rows (step 2). Work on a branch of its own; finish, check and
commit step 1 before step 2, and measure after each.

Done in AFK on 2026-12-11, on `afk/2026-12-11-1613`: step 1 in `ac9c319`,
step 2 in `bed8dec`. Measured on screen once the user was back: each step
lowers the CPU and the time spent drawing, step 2 stays.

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

The two steps, measured on screen on 2026-12-11 on an isolated instance, not
the user's Ruche: twenty saved tabs, tab 1 kept at work by a fake Claude
that turns its title and redraws a spinner every 120 ms, release builds
(`target/tmp/perf/measure.sh`, summed up by `analyze.py` next to it). Fewer
tabs with real content than the table above, so lower numbers; compare the
rows with each other:

| Step | Ruche's CPU (`top`, 10 × 2 s) | Main thread idle | Drawing the window (samples over 5 s) |
|---|---|---|---|
| Start (`8016fac`) | 13.9 % (11 to 16) | 91 % | 189 |
| Blocks as cached views (step 1, `ac9c319`) | 11.8 % (11 to 12) | 93 % | 134 |
| Rows as cached views in the blocks that move (step 2, `bed8dec`) | 10.2 % (9 to 11) | 94 % | 92 |

With the rows cached, the animations went back to 20 fps, which costs what
10 fps did before the cache. Measured the same way, after step 2:

| Animations | Ruche's CPU | Main thread idle | Drawing the window (samples over 5 s) |
|---|---|---|---|
| 10 fps | 10.1 % (10 to 11) | 93 % | 110 |
| 20 fps (kept) | 14.3 % (13 to 16) | 92 % | 131 |
| 30 fps | 18.9 % (17 to 21) | 92 % | 169 |
| 60 fps | 28.4 % (26 to 31) | 87 % | 233 |

During the AFK session the screen was locked, and a window nobody sees draws
nothing (0.2 % of CPU): the steps were first compared by the time to draw one
frame on GPUI's test platform, with twenty tabs, one Claude at work and a
release build (`target/tmp/perf/bench_sidebar.rs`, as a module of
`src/app`). That platform shapes no text, and it made step 2 look worse for
the terminal's frames, which the screen does not confirm:

| Step | Tick of the animations | Update of the terminal on screen | Workspace notified |
|---|---|---|---|
| Start (`8016fac`) | 1830 µs | 1830 µs | 1825 µs |
| Blocks as cached views (step 1) | 640 µs | 410 µs | 1140 µs |
| Rows as cached views, blocks laid out at every frame (tried, not kept) | 615 µs | 570 µs | 1235 µs |
| Rows as cached views in the blocks that move (step 2) | 525 µs | 477 µs | 1198 µs |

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

## Step 1: the blocks as cached views

A block is what `render_rows` gathers for a section: the pinned tabs, a
project (its header and its tabs, `render_project_block`), the loose tabs and
the drafts. Each becomes a cached view; the rows inside stay as they are.

- One entity per block, kept by its section in the `Workspace`, created and
  dropped as sections come and go. Its `render` asks the workspace for the
  block's rows: `workspace.update(cx, |workspace, cx| …)` with the window
  passed along, so that the existing code (`render_project`, `render_tab`,
  `cx.listener` and all) is called as it is today.
- When to draw a block again: GPUI only knows that the block itself was
  notified. The workspace watches its own notifications (`cx.observe_self`)
  and, after any of them, notifies every block: whatever changed in the
  workspace draws the sidebar again, as today. A frame that comes only from
  a terminal on screen, or from a tick of the animations, then reuses every
  block but those the ticker notified.
- The ticker (`Workspace::animate`) notifies the blocks that hold something
  that moves (a Claude at work or waiting, a shell running or finished), not
  the `Workspace`: a notify of the workspace would draw every block again. A
  block's notify still marks the `Workspace` dirty, as its ancestor: it
  renders again, but its sidebar is then a list of cached views. Check it in
  a sample.
- A cached view is laid out from its style alone, before it renders: each
  block is placed as `AnyView::cached` with the list's width and a height the
  workspace computes from the constants its rows use (`tab_height`,
  `tall_tab_height`, the header and section labels, `ROW_GAP`, a folded
  project). A wrong height cuts a block or leaves a hole: add a test that
  compares, for each kind of block, compact and not, folded and not, the
  computed height with the block laid out without the cache.
- Why not only the moving parts as views: a notify marks the ancestors dirty,
  so the whole sidebar would be laid out again anyway. What does not move must
  be cached views itself.

Done in `src/app/sidebar_blocks.rs` (now `sidebar_views.rs`). What it took
besides the plan:

- `on_link_event` notified the workspace after every message of the daemon,
  a terminal's frames included: every block was drawn again at each update of
  the terminal on screen. Frames now notify only their view, and so does a
  list of the tabs where only Claude's turning glyph changed (`◐` / `◑`,
  `turned_alike`), which Claude Code sets while it works.
- GPUI tells a window of a notify only for the entities it read while drawing,
  and a cached view drawn from its cache reads only what its last render did.
  A block created in the frame where it is first drawn is not among them: its
  notifies were lost after one frame from the cache. `render_blocks` reads
  each block at every frame.
- `debug_bounds` in tests: GPUI records them only for what it draws, in one
  of two frames it takes turns with. A block drawn from its cache leaves them
  as they were a few frames ago: the tests of the sidebar and of the tab card
  read them through `drawn_bounds`, which draws the whole window anew first.

## Step 2: the rows

The same within a block, one entity per row: then a tick draws only the rows
that move, not their whole project. A row's height is fixed (`tab_height` or
`tall_tab_height`), which makes its cached style simple, but it needs every
piece of state it shows handed to it, compared with `PartialEq`, and its
listeners going back to the workspace through a `WeakEntity<Workspace>`.

Done in `src/app/sidebar_views.rs`, without the snapshots: every row is
notified after any notify of the workspace, as the blocks are, and the
ticker notifies only the rows that move. What it took:

- GPUI draws every cached view inside a cached view that is drawn again
  (`AnyView::prepaint` sets `window.refreshing` for its subtree). Rows held
  in cached blocks were all drawn again with their block, which a row that
  moves marks dirty as its ancestor: a tick still drew the whole project.
- With the blocks laid out by the workspace at every frame and only the rows
  cached, a tick drew one row, but every frame reused twenty rows one by one,
  which cost more than three blocks: a frame of the terminal went from
  410 µs to 570 µs (see the table).
- Kept: a block where nothing moves stays a cached view, as in step 1; a
  block where something moves (`any_moves`, the same test as the ticker's) is
  laid out by the workspace at every frame, around its rows, each a cached
  view: a tick draws only the rows that move. A block switches when a Claude
  starts or stops working in it, and is drawn anew then, once.
- A project's tabs are set in by the view that holds them (`ml` in its
  style), and each row fills its view (`w_full`).

## Pitfalls

- Hover styles, the tab's card, menus (`anchored`, `deferred`), the rename
  editor inside a row, drop lines and the drag ghost, the unread dot, compact
  mode, folded projects that show the tab needing the user: each must still
  update. GPUI refreshes the window on focus changes and, for hover styles, on
  hover changes. In step 1, whatever changes the workspace notifies it, so
  every block is drawn again; a view inside a block (the rename editor)
  dirties the block as its ancestor. In step 2, anything else must reach the
  row through its snapshot.
- The theme and the settings reload live: in step 2, a row must be told, as
  the terminals are by `apply_settings`.
- A waiting row's content shakes, never the row: a click pressed before a move
  and released after must not be lost
  (`a_waiting_tab_can_be_clicked_whatever_its_animation`).
- The sidebar's width changes the bounds of the blocks and the rows: their
  cache must not survive it, which GPUI handles by the bounds.

## Checks

- `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test`;
  every test of `sidebar.rs` and `sidebar_edge.rs` stays green. Add one that
  shows a still block (a row, in step 2) is not rendered again on a tick of
  the animations, nor on an update of the terminal on screen.
- CPU, before (on `main` at the start) and after, on an isolated release
  instance (see "Checking on screen" in `docs/TODO.md`): `cargo build
  --release`, `target/release/ruche` with its own `RUCHE_STATE_DIR` and
  `RUCHE_CONFIG_DIR` under `target/tmp/`, about twenty tabs, one fake Claude
  kept at work (`ruche hook UserPromptSubmit` with its `RUCHE_SESSION_ID`, or
  a fake command that sets a title starting with `◐ `). Then `top -l 11 -s 2
  -pid <pid> -stats pid,cpu` and `sample <pid> 5`; give the numbers in the
  commit message and complete the table above, after step 1 and after step 2.
- Never stop or restart the user's own Ruche or its daemon, and never run
  `scripts/bundle.sh`: the user does it, then measures on their own Ruche.
