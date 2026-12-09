//! What git says of each tab's folder, shown under its title: the branch.
//! Read again every two seconds, as a checkout or a `cd` in a tab changes it
//! without a word to Ruche.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use gpui::Context;

use super::workspace::Workspace;
use crate::git_branch;
use crate::protocol::SessionId;

const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// What git says of a tab's folder, when it is in a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabGit {
    pub branch: String,
}

/// What git says of each folder, by tab; tabs outside a repository are left
/// out.
fn read(folders: Vec<(SessionId, String)>) -> HashMap<SessionId, TabGit> {
    folders
        .into_iter()
        .filter_map(|(id, cwd)| {
            let branch = git_branch::current(Path::new(&cwd))?;
            Some((id, TabGit { branch }))
        })
        .collect()
}

impl Workspace {
    /// Reads what git says of the tabs' folders, now and every two seconds,
    /// off the main thread. Tests start it themselves: their folders are in
    /// Ruche's own repository, which would give every tab a second line.
    pub(super) fn watch_git(&mut self, cx: &mut Context<Self>) {
        self.git_task = cx.spawn(async move |workspace, cx| {
            loop {
                let Ok(folders) = workspace.read_with(cx, |workspace, _| {
                    let sessions = workspace.sessions.iter();
                    sessions
                        .map(|session| (session.id, session.cwd.clone()))
                        .collect::<Vec<_>>()
                }) else {
                    return;
                };
                let git = cx
                    .background_executor()
                    .spawn(async move { read(folders) })
                    .await;
                let updated = workspace.update(cx, |workspace, cx| {
                    if workspace.git != git {
                        workspace.git = git;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        });
    }
}
