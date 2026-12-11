//! The sidebar's list as cached views: a block per section (the pinned tabs,
//! each project with its tabs, then the other tabs and the drafts), and in
//! them a view per row, a tab's, a draft's or a project's. A frame reuses
//! what such a view laid out and painted before, unless it was notified: the
//! terminal on screen redraws itself, and the animations draw again only the
//! rows that move.
//!
//! GPUI draws a cached view again when it is notified, or a view inside it,
//! and then every cached view inside it as well. So a block where something
//! moves is not a view of its own: the workspace lays it out at every frame,
//! around its rows, and a row that moves is drawn alone. The others are
//! drawn again only with their block.
//!
//! Whatever changes in the workspace notifies it, and then every block and
//! every row: as many frames as before draw the whole sidebar, but not those
//! of the terminals or of the animations.

use gpui::{
    AnyElement, AnyView, Context, IntoElement, Render, StyleRefinement, WeakEntity, Window, div,
    prelude::*, px,
};

use super::sidebar::RowKey;
use super::workspace::Workspace;
use crate::groups::Section;
use crate::protocol::{ClaudeState, SessionId, SessionInfo};

/// A block of the list where nothing moves, drawn by the workspace.
pub(super) struct SidebarBlock {
    workspace: WeakEntity<Workspace>,
    section: Section,
    /// How many times it was drawn anew.
    #[cfg(test)]
    pub(super) renders: usize,
}

impl Render for SidebarBlock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let section = &self.section;
        self.workspace
            .update(cx, |workspace, cx| {
                let (section, first, ids) = workspace
                    .sections()
                    .into_iter()
                    .find(|(other, ..)| other == section)?;
                workspace.render_block(&section, first, &ids, cx)
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| div().into_any_element())
    }
}

/// A row of a block, drawn by the workspace.
pub(super) struct SidebarRow {
    workspace: WeakEntity<Workspace>,
    key: RowKey,
    /// How many times it was drawn anew.
    #[cfg(test)]
    pub(super) renders: usize,
}

impl Render for SidebarRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let key = &self.key;
        self.workspace
            .update(cx, |workspace, cx| workspace.render_row(key, window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Workspace {
    /// Has a view for each block and row the sidebar shows, and none for the
    /// others.
    pub(super) fn sync_sidebar_views(&mut self, cx: &mut Context<Self>) {
        let sections: Vec<Section> = self
            .sections()
            .into_iter()
            .filter(|(section, first, ids)| self.block_height(section, *first, ids).is_some())
            .map(|(section, ..)| section)
            .collect();
        let keys = self.row_keys();
        self.sidebar_blocks
            .retain(|section, _| sections.contains(section));
        self.sidebar_rows.retain(|key, _| keys.contains(key));
        let workspace = cx.weak_entity();
        for section in sections {
            self.sidebar_blocks
                .entry(section.clone())
                .or_insert_with(|| {
                    cx.new(|_| SidebarBlock {
                        workspace: workspace.clone(),
                        section,
                        #[cfg(test)]
                        renders: 0,
                    })
                });
        }
        for key in keys {
            self.sidebar_rows.entry(key.clone()).or_insert_with(|| {
                cx.new(|_| SidebarRow {
                    workspace: workspace.clone(),
                    key,
                    #[cfg(test)]
                    renders: 0,
                })
            });
        }
    }

    /// The list's blocks: those where nothing moves as views placed at
    /// their height without being drawn, the others laid out around their
    /// rows.
    pub(super) fn render_blocks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // GPUI tells a window of a notify only for the entities it read while
        // drawing, and a cached view drawn from its cache reads only what its
        // last render did, which leaves out a view created in the same frame:
        // each is read here, at every frame.
        for block in self.sidebar_blocks.values() {
            block.read(cx);
        }
        for row in self.sidebar_rows.values() {
            row.read(cx);
        }
        self.sections()
            .into_iter()
            .filter_map(|(section, first, ids)| {
                let height = self.block_height(&section, first, &ids)?;
                if self.any_moves(&ids) {
                    return self.render_block(&section, first, &ids, cx);
                }
                let block = self.sidebar_blocks.get(&section)?;
                let style = StyleRefinement::default()
                    .w_full()
                    .flex_none()
                    .h(px(height));
                Some(
                    AnyView::from(block.clone())
                        .cached(style)
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// A row of a block, placed `height` high and `indent` in from the
    /// block's left without being drawn, and drawn again only when notified.
    pub(super) fn render_row_view(
        &self,
        key: &RowKey,
        height: f32,
        indent: f32,
    ) -> Option<AnyElement> {
        let row = self.sidebar_rows.get(key)?;
        let style = StyleRefinement::default()
            .flex_none()
            .h(px(height))
            .ml(px(indent));
        Some(AnyView::from(row.clone()).cached(style).into_any_element())
    }

    /// Has every block and row drawn again: whatever changed in the
    /// workspace may show in any of them.
    pub(super) fn notify_sidebar(&self, cx: &mut Context<Self>) {
        for block in self.sidebar_blocks.values() {
            block.update(cx, |_, cx| cx.notify());
        }
        for row in self.sidebar_rows.values() {
            row.update(cx, |_, cx| cx.notify());
        }
    }

    /// Whether something moves in a tab's row: a Claude at work or that
    /// waits, a shell that runs something or has finished it.
    pub(super) fn moves(&self, session: &SessionInfo) -> bool {
        let alive = session.exited.is_none();
        matches!(
            self.tab_claude_state(session),
            Some(ClaudeState::Working | ClaudeState::Waiting)
        ) || alive && (self.processes.runs(session.id) || self.processes.finished(session.id))
    }

    /// Whether something moves in one of the tabs `ids`.
    fn any_moves(&self, ids: &[SessionId]) -> bool {
        self.sessions
            .iter()
            .any(|session| ids.contains(&session.id) && self.moves(session))
    }

    /// Has the rows where something moves drawn again, for the next step of
    /// their animations, and the row of a collapsed project, which shows what
    /// its tabs do. Their blocks are laid out at every frame.
    pub(super) fn notify_moving_rows(&self, cx: &mut Context<Self>) {
        for (section, ids) in self.arranged_tabs() {
            let moving: Vec<RowKey> = self
                .sessions
                .iter()
                .filter(|session| ids.contains(&session.id) && self.moves(session))
                .map(|session| RowKey::Tab(session.id))
                .collect();
            let collapsed = self
                .groups
                .as_ref()
                .is_some_and(|groups| groups.is_collapsed(&section));
            let project = match &section {
                Section::Project(path) if collapsed && !moving.is_empty() => {
                    Some(RowKey::Project(path.clone()))
                }
                _ => None,
            };
            for key in moving.iter().chain(&project) {
                if let Some(row) = self.sidebar_rows.get(key) {
                    row.update(cx, |_, cx| cx.notify());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::app::link::LinkEvent;
    use crate::app::sidebar::{
        ROW_GAP, ROW_HEIGHT, SECTION_HEIGHT, tab_height, tall_tab_height, turned_alike,
    };
    use crate::app::tab_git::TabGit;
    use crate::app::workspace::test_support::*;
    use crate::protocol::{Frame, ServerMessage, SessionId, SessionKind};
    use crate::settings::Settings;

    /// Draws the whole window anew, cached views included.
    fn draw_anew(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
    }

    /// Opens a workspace with `count` tabs.
    fn tabs<'a>(
        name: &str,
        count: usize,
        cx: &'a mut TestAppContext,
    ) -> (
        crate::daemon::Daemon,
        crate::daemon::DaemonConfig,
        gpui::Entity<Workspace>,
        &'a mut VisualTestContext,
        Vec<SessionId>,
    ) {
        let (daemon, config) = start_daemon(name);
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        for _ in 1..count {
            cx.simulate_keystrokes("cmd-t");
        }
        wait_until(&workspace, cx, |workspace, _| {
            workspace.sessions.len() == count
        });
        let ids = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .iter()
                .map(|session| session.id)
                .collect()
        });
        (daemon, config, workspace, cx, ids)
    }

    #[gpui::test]
    fn each_block_and_row_fills_the_view_it_is_given(cx: &mut TestAppContext) {
        let (daemon, config, workspace, cx, ids) = tabs("row-heights", 4, cx);
        cx.simulate_keystrokes("cmd-n");
        let folder = config.state_dir.display().to_string();
        let project = Section::Project(folder.clone());
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(
                |groups| {
                    groups.add_project(folder.clone());
                    groups.place(ids[0], &Section::Pinned);
                    groups.place(ids[1], &project);
                    groups.place(ids[2], &project);
                },
                cx,
            );
            // A tab of the project and a loose one show their branch.
            for id in [ids[1], ids[3]] {
                let git = TabGit {
                    branch: "main".to_string(),
                    author: None,
                };
                workspace.git.insert(id, git);
            }
        });
        let project_block: &'static str = format!("block-{folder}").leak();
        let ui_font_size = Settings::default().ui_font_size;
        for compact in [false, true] {
            for folded in [false, true] {
                workspace.update(cx, |workspace, cx| {
                    workspace.settings.sidebar.compact = compact;
                    let groups = workspace.groups.as_ref().unwrap();
                    if groups.is_collapsed(&project) != folded {
                        workspace.edit_groups(|groups| groups.toggle_collapsed(&folder), cx);
                    }
                    cx.notify();
                });
                draw_anew(cx);
                let case = format!("compact: {compact}, folded: {folded}");
                let [pinned, in_project, loose] = ["block-pinned", project_block, "block-loose"]
                    .map(|name| cx.debug_bounds(name).unwrap());
                // Each tab is as high as its view, as wide as its block but
                // set in within a project; those of a folded project are not
                // drawn.
                let rows = [
                    ("tab-0", pinned, false, false),
                    ("tab-1", in_project, true, true),
                    ("tab-2", in_project, true, false),
                    ("tab-3", loose, false, true),
                ];
                for (name, block, indented, branch) in rows {
                    if indented && folded {
                        continue;
                    }
                    let row = cx.debug_bounds(name).unwrap();
                    let height = match branch && !compact {
                        true => tall_tab_height(ui_font_size),
                        false => tab_height(ui_font_size),
                    };
                    assert_eq!(row.size.height, px(height), "{name}, {case}");
                    assert_eq!(row.right(), block.right(), "{name}, {case}");
                    assert_eq!(row.left() > block.left(), indented, "{name}, {case}");
                    assert!(block.top() <= row.top() && row.bottom() <= block.bottom());
                }
                // Each block is as high as the views of its rows: none is
                // too short for its row.
                let tab = |branch: bool| match branch && !compact {
                    true => tall_tab_height(ui_font_size),
                    false => tab_height(ui_font_size),
                };
                let stack = |heights: &[f32]| {
                    let gaps = ROW_GAP * (heights.len() - 1) as f32;
                    px(heights.iter().sum::<f32>() + gaps)
                };
                let label = SECTION_HEIGHT;
                let heights = [
                    stack(&[label, tab(false), label]),
                    match folded {
                        true => stack(&[ROW_HEIGHT]),
                        false => stack(&[ROW_HEIGHT, tab(true), tab(false)]),
                    },
                    stack(&[label, tab(true), label, tab(false)]),
                ];
                for (block, height) in [pinned, in_project, loose].iter().zip(heights) {
                    assert_eq!(block.size.height, height, "{case}");
                }
                // Where nothing moves, a block is placed at the height it
                // will have once drawn.
                let placed = workspace.read_with(cx, |workspace, _| {
                    workspace
                        .sections()
                        .iter()
                        .map(|(section, first, ids)| workspace.block_height(section, *first, ids))
                        .collect::<Vec<_>>()
                });
                let drawn = heights.map(|height| Some(f32::from(height)));
                assert_eq!(placed, drawn, "{case}");
            }
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn only_the_rows_that_move_are_drawn_again_for_an_animation(cx: &mut TestAppContext) {
        let (daemon, _config, workspace, cx, ids) = tabs("still-rows", 3, cx);
        // A pinned tab at rest, then a loose one whose Claude works and a
        // loose one at rest.
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.place(ids[0], &Section::Pinned), cx);
            workspace.sessions[1].claude_state = Some(ClaudeState::Working);
            cx.notify();
        });
        draw_anew(cx);
        // The pinned block, then each tab's row.
        let renders = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                let block = workspace.sidebar_blocks[&Section::Pinned].read(cx).renders;
                let rows = [ids[0], ids[1], ids[2]]
                    .map(|id| workspace.sidebar_rows[&RowKey::Tab(id)].read(cx).renders);
                (block, rows)
            })
        };
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        let (pinned, [still, working, resting]) = renders(cx);

        // A step of the animations draws only the row that moves.
        workspace.update(cx, |workspace, cx| workspace.notify_moving_rows(cx));
        draw(cx);
        assert_eq!(renders(cx), (pinned, [still, working + 1, resting]));

        // A frame of the terminal on screen draws none.
        let on_screen = workspace.read_with(cx, |workspace, _| workspace.focused.unwrap());
        workspace.update_in(cx, |workspace, window, cx| {
            let frame = Frame::default();
            let update = ServerMessage::Update {
                id: on_screen,
                frame,
            };
            workspace.on_link_event(LinkEvent::Message(update), window, cx);
        });
        draw(cx);
        assert_eq!(renders(cx), (pinned, [still, working + 1, resting]));

        // Nor does Claude's title turning while it works.
        let turned = workspace.read_with(cx, |workspace, _| {
            let mut sessions = workspace.sessions.clone();
            sessions[1].title = "◐ Fixing the bug".to_string();
            sessions
        });
        let mut turning = turned.clone();
        turning[1].title = "◑ Fixing the bug".to_string();
        for sessions in [turned, turning] {
            workspace.update_in(cx, |workspace, window, cx| {
                let message = LinkEvent::Message(ServerMessage::Sessions(sessions));
                workspace.on_link_event(message, window, cx);
            });
            draw(cx);
        }
        // The first list changed the title: everything was drawn again.
        let titled = (pinned + 1, [still + 1, working + 2, resting + 1]);
        assert_eq!(renders(cx), titled);

        // Whatever else changes in the workspace draws everything.
        workspace.update(cx, |_, cx| cx.notify());
        draw(cx);
        let notified = (pinned + 2, [still + 2, working + 3, resting + 2]);
        assert_eq!(renders(cx), notified);
        daemon.shutdown();
    }

    #[test]
    fn only_the_turning_glyph_of_claudes_title_goes_unseen() {
        let session = |title: &str, state: Option<ClaudeState>| SessionInfo {
            id: 1,
            kind: SessionKind::Claude,
            title: title.to_string(),
            cwd: "/tmp".to_string(),
            exited: None,
            claude_state: state,
        };
        let working = Some(ClaudeState::Working);
        let fixing = session("◐ Fixing the bug", working);
        assert!(turned_alike(&fixing, &session("◑ Fixing the bug", working)));
        assert!(turned_alike(&fixing, &fixing.clone()));
        assert!(!turned_alike(&fixing, &session("◑ Fixing a bug", working)));
        assert!(!turned_alike(
            &fixing,
            &session("✳ Fixing the bug", working)
        ));
        let waiting = Some(ClaudeState::Waiting);
        assert!(!turned_alike(
            &fixing,
            &session("◑ Fixing the bug", waiting)
        ));
        let resting = session("✳ Fixing the bug", None);
        assert!(!turned_alike(&resting, &session("✳ Fixed the bug", None)));
    }
}
