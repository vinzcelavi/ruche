//! How the sidebar arranges the tabs: the pinned ones, then those filed
//! under each project, then the rest. The order inside a section is the
//! daemon's tab order.

use serde::{Deserialize, Serialize};

use crate::protocol::SessionId;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Groups {
    #[serde(default)]
    pub pinned: Vec<SessionId>,
    /// In sidebar order.
    #[serde(default)]
    pub projects: Vec<Project>,
}

/// A folder the user files tabs under. The tabs are put there by hand: where
/// they run does not matter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// The folder, which also identifies the project.
    pub path: String,
    #[serde(default)]
    pub sessions: Vec<SessionId>,
    /// Whether the sidebar hides its tabs.
    #[serde(default)]
    pub collapsed: bool,
}

impl Project {
    /// What the sidebar calls it: the folder's name.
    pub fn name(&self) -> &str {
        self.path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    /// By path.
    Project(String),
    /// Neither pinned nor in a project.
    Loose,
}

impl Groups {
    pub fn project(&self, path: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.path == path)
    }

    /// The project a tab is filed in, pinned or not.
    pub fn project_of(&self, id: SessionId) -> Option<&Project> {
        self.projects
            .iter()
            .find(|project| project.sessions.contains(&id))
    }

    /// Where the sidebar shows a tab. A pinned one is shown on top only, and
    /// keeps its project for when it is unpinned.
    pub fn section(&self, id: SessionId) -> Section {
        if self.pinned.contains(&id) {
            return Section::Pinned;
        }
        match self.project_of(id) {
            Some(project) => Section::Project(project.path.clone()),
            None => Section::Loose,
        }
    }

    /// The tabs of `order` by section, in sidebar order: pinned first, then
    /// every project, then the loose ones. Empty sections are there too.
    pub fn arrange(&self, order: &[SessionId]) -> Vec<(Section, Vec<SessionId>)> {
        let projects = self
            .projects
            .iter()
            .map(|project| Section::Project(project.path.clone()));
        std::iter::once(Section::Pinned)
            .chain(projects)
            .chain(std::iter::once(Section::Loose))
            .map(|section| {
                let tabs = order
                    .iter()
                    .copied()
                    .filter(|id| self.section(*id) == section)
                    .collect();
                (section, tabs)
            })
            .collect()
    }

    /// Whether a section's tabs are hidden.
    pub fn is_collapsed(&self, section: &Section) -> bool {
        match section {
            Section::Project(path) => self.project(path).is_some_and(|project| project.collapsed),
            Section::Pinned | Section::Loose => false,
        }
    }

    /// Adds a project at the end, unless the folder already is one.
    pub fn add_project(&mut self, path: String) {
        if self.project(&path).is_none() {
            self.projects.push(Project {
                path,
                sessions: Vec::new(),
                collapsed: false,
            });
        }
    }

    /// Removes a project; its tabs become loose.
    pub fn remove_project(&mut self, path: &str) {
        self.projects.retain(|project| project.path != path);
    }

    /// Gives a project the place of another one, which makes room on the side
    /// the first comes from.
    pub fn move_project(&mut self, path: &str, target: &str) {
        let position = |path: &str| {
            self.projects
                .iter()
                .position(|project| project.path == path)
        };
        if let (Some(from), Some(to)) = (position(path), position(target)) {
            let project = self.projects.remove(from);
            self.projects.insert(to, project);
        }
    }

    pub fn toggle_collapsed(&mut self, path: &str) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.path == path)
        {
            project.collapsed = !project.collapsed;
        }
    }

    /// Opens the project that hides a tab, if one does.
    pub fn reveal(&mut self, id: SessionId) {
        if let Section::Project(path) = self.section(id)
            && self.is_collapsed(&Section::Project(path.clone()))
        {
            self.toggle_collapsed(&path);
        }
    }

    /// Puts a tab in a section. Pinning leaves it in its project.
    pub fn place(&mut self, id: SessionId, section: &Section) {
        self.unpin(id);
        if *section == Section::Pinned {
            self.pinned.push(id);
            return;
        }
        for project in &mut self.projects {
            project.sessions.retain(|other| *other != id);
            if *section == Section::Project(project.path.clone()) {
                project.sessions.push(id);
            }
        }
    }

    pub fn unpin(&mut self, id: SessionId) {
        self.pinned.retain(|other| *other != id);
    }

    /// Forgets the tabs that are gone: their ids may be given again.
    pub fn retain(mut self, exists: impl Fn(SessionId) -> bool) -> Groups {
        self.pinned.retain(|id| exists(*id));
        for project in &mut self.projects {
            project.sessions.retain(|id| exists(*id));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(path: &str) -> Section {
        Section::Project(path.to_string())
    }

    /// Tab 1 pinned, 2 and 4 in `/a`, `/b` empty, 3 loose.
    fn groups() -> Groups {
        let mut groups = Groups::default();
        groups.add_project("/a".to_string());
        groups.add_project("/b".to_string());
        groups.place(1, &Section::Pinned);
        groups.place(4, &project("/a"));
        groups.place(2, &project("/a"));
        groups
    }

    #[test]
    fn tabs_are_arranged_by_section_in_tab_order() {
        assert_eq!(
            groups().arrange(&[1, 2, 3, 4]),
            [
                (Section::Pinned, vec![1]),
                (project("/a"), vec![2, 4]),
                (project("/b"), vec![]),
                (Section::Loose, vec![3]),
            ]
        );
        // Without any group, the list is the tab order.
        assert_eq!(
            Groups::default().arrange(&[3, 1]),
            [(Section::Pinned, vec![]), (Section::Loose, vec![3, 1])]
        );
    }

    #[test]
    fn a_tab_is_in_one_project_and_comes_back_to_it_once_unpinned() {
        let mut groups = groups();
        groups.place(2, &project("/b"));
        assert_eq!(groups.section(2), project("/b"));
        assert_eq!(groups.project("/a").unwrap().sessions, [4]);

        groups.place(2, &Section::Pinned);
        assert_eq!(groups.section(2), Section::Pinned);
        groups.unpin(2);
        assert_eq!(groups.section(2), project("/b"));

        // Moving a pinned tab elsewhere unpins it.
        groups.place(1, &project("/b"));
        assert_eq!(groups.section(1), project("/b"));
        groups.place(1, &Section::Loose);
        assert_eq!(groups.section(1), Section::Loose);
    }

    #[test]
    fn projects_are_added_once_and_leave_their_tabs_behind() {
        let mut groups = groups();
        groups.add_project("/a".to_string());
        assert_eq!(groups.projects.len(), 2);
        groups.remove_project("/a");
        assert_eq!(groups.section(2), Section::Loose);
        assert_eq!(groups.projects.len(), 1);
    }

    #[test]
    fn a_project_takes_the_place_of_another() {
        let moved = |path: &str, target: &str| {
            let mut groups = groups();
            groups.add_project("/c".to_string());
            groups.move_project(path, target);
            // Its tabs follow.
            assert_eq!(groups.section(2), project("/a"));
            groups
                .projects
                .into_iter()
                .map(|project| project.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(moved("/a", "/c"), ["/b", "/c", "/a"]);
        assert_eq!(moved("/c", "/a"), ["/c", "/a", "/b"]);
        assert_eq!(moved("/a", "/b"), ["/b", "/a", "/c"]);
        assert_eq!(moved("/b", "/b"), ["/a", "/b", "/c"]);
        assert_eq!(moved("/nope", "/b"), ["/a", "/b", "/c"]);
        assert_eq!(moved("/a", "/nope"), ["/a", "/b", "/c"]);
    }

    #[test]
    fn revealing_a_tab_opens_its_project_only() {
        let mut groups = groups();
        groups.toggle_collapsed("/a");
        groups.toggle_collapsed("/b");
        groups.reveal(3);
        assert!(groups.is_collapsed(&project("/a")));
        groups.reveal(2);
        assert!(!groups.is_collapsed(&project("/a")));
        assert!(groups.is_collapsed(&project("/b")));
    }

    #[test]
    fn tabs_that_are_gone_are_forgotten() {
        let groups = groups().retain(|id| id == 2);
        assert!(groups.pinned.is_empty());
        assert_eq!(groups.project("/a").unwrap().sessions, [2]);
        assert_eq!(groups.projects.len(), 2);
    }

    #[test]
    fn a_project_is_called_after_its_folder() {
        let name = |path: &str| {
            let mut groups = Groups::default();
            groups.add_project(path.to_string());
            groups.projects[0].name().to_string()
        };
        assert_eq!(name("/Users/me/code/ruche"), "ruche");
        assert_eq!(name("/Users/me/code/ruche/"), "ruche");
        assert_eq!(name("/"), "/");
    }
}
