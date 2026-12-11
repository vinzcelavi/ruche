//! The sidebar's list as cached views, a block each: the pinned tabs, each
//! project with its tabs, then the other tabs and the drafts. A frame that
//! changes none of a block's rows reuses what it laid out and painted
//! before: the terminal on screen redraws itself, and the animations draw
//! again only the blocks where something moves.
//!
//! GPUI draws a cached view again when it, or a view inside it, is notified.
//! Whatever changes in the workspace notifies it, and then every block: as
//! many frames as before draw the whole sidebar, but not those of the
//! terminals or of the animations.

use gpui::{
    AnyElement, AnyView, App, Context, IntoElement, Render, StyleRefinement, WeakEntity, Window,
    div, prelude::*, px,
};

use super::workspace::Workspace;
use crate::groups::Section;
use crate::protocol::{ClaudeState, SessionInfo};

/// A block of the list: a section's rows, drawn by the workspace.
pub(super) struct SidebarBlock {
    workspace: WeakEntity<Workspace>,
    section: Section,
    /// How many times it was drawn anew.
    #[cfg(test)]
    pub(super) renders: usize,
}

impl Render for SidebarBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let section = &self.section;
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.render_block(section, window, cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Workspace {
    /// Has a block for each section that shows a row, and none for the
    /// others.
    pub(super) fn sync_sidebar_blocks(&mut self, cx: &mut Context<Self>) {
        let sections: Vec<Section> = self
            .blocks()
            .into_iter()
            .map(|(section, _)| section)
            .collect();
        self.sidebar_blocks
            .retain(|section, _| sections.contains(section));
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
    }

    /// The list's blocks, each placed at its height without being drawn,
    /// and drawn again only when notified.
    pub(super) fn render_blocks(&self, cx: &App) -> Vec<AnyElement> {
        self.blocks()
            .into_iter()
            .filter_map(|(section, height)| {
                let block = self.sidebar_blocks.get(&section)?;
                // GPUI tells a window of a notify only for the entities it
                // read while drawing, and a cached view drawn from its cache
                // reads only what its last render did, which leaves out a
                // block created in the same frame: read here, at each frame.
                block.read(cx);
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

    /// Has every block drawn again: whatever changed in the workspace may
    /// show in any of them.
    pub(super) fn notify_blocks(&self, cx: &mut Context<Self>) {
        for block in self.sidebar_blocks.values() {
            block.update(cx, |_, cx| cx.notify());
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

    /// Has the blocks where something moves drawn again, for the next step
    /// of their animations; a collapsed project shows what its tabs do.
    pub(super) fn notify_moving_blocks(&self, cx: &mut Context<Self>) {
        for (section, ids) in self.arranged_tabs() {
            let moves = self
                .sessions
                .iter()
                .any(|session| ids.contains(&session.id) && self.moves(session));
            if let Some(block) = self.sidebar_blocks.get(&section).filter(|_| moves) {
                block.update(cx, |_, cx| cx.notify());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::app::link::LinkEvent;
    use crate::app::sidebar::turned_alike;
    use crate::app::tab_git::TabGit;
    use crate::app::workspace::test_support::*;
    use crate::protocol::{Frame, ServerMessage, SessionId, SessionKind};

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
    fn each_block_is_as_high_as_its_rows(cx: &mut TestAppContext) {
        let (daemon, config, workspace, cx, ids) = tabs("block-heights", 4, cx);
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
        let names = ["block-pinned", project_block, "block-loose"];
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
                let drawn = names.map(|name| cx.debug_bounds(name).unwrap().size.height);
                let blocks = workspace.read_with(cx, |workspace, _| workspace.blocks());
                let sections: Vec<&Section> = blocks.iter().map(|(section, _)| section).collect();
                assert_eq!(sections, [&Section::Pinned, &project, &Section::Loose]);
                for ((section, height), drawn) in blocks.iter().zip(drawn) {
                    let case = format!("{section:?}, compact: {compact}, folded: {folded}");
                    assert_eq!(drawn, px(*height), "{case}");
                }
            }
        }
        daemon.shutdown();
    }

    #[gpui::test]
    fn a_still_block_is_not_drawn_again_for_an_animation_or_a_terminal(cx: &mut TestAppContext) {
        let (daemon, _config, workspace, cx, ids) = tabs("still-blocks", 2, cx);
        // A pinned tab at rest, and a loose one whose Claude works.
        workspace.update(cx, |workspace, cx| {
            workspace.edit_groups(|groups| groups.place(ids[0], &Section::Pinned), cx);
            workspace.sessions[1].claude_state = Some(ClaudeState::Working);
            cx.notify();
        });
        draw_anew(cx);
        let renders = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                [Section::Pinned, Section::Loose]
                    .map(|section| workspace.sidebar_blocks[&section].read(cx).renders)
            })
        };
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear());
        };
        let [pinned, loose] = renders(cx);

        // A step of the animations draws only the block that moves.
        workspace.update(cx, |workspace, cx| workspace.notify_moving_blocks(cx));
        draw(cx);
        assert_eq!(renders(cx), [pinned, loose + 1]);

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
        assert_eq!(renders(cx), [pinned, loose + 1]);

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
        // The first list changed the title: every block was drawn again.
        assert_eq!(renders(cx), [pinned + 1, loose + 2]);

        // Whatever else changes in the workspace draws every block.
        workspace.update(cx, |_, cx| cx.notify());
        draw(cx);
        assert_eq!(renders(cx), [pinned + 2, loose + 3]);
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
