//! The runs Claude works through, as `/next` and `/afk` do: the Markdown
//! checklist it last edited in a tab, read again whenever it changes, and
//! when the app saw each point ticked. What Claude is about to do comes with
//! it.

use std::collections::HashMap;
use std::time::{Instant, SystemTime};

use crate::checklist::{self, Point, PointState};
use crate::protocol::{Activity, SessionId, SessionInfo};

use super::sidebar::has_claude;
use super::workspace::Workspace;

/// A checklist as last read, with what the app saw happen to it.
#[derive(Debug, Clone)]
pub(super) struct Run {
    pub path: String,
    pub points: Vec<Point>,
    /// When each point was seen ticked, by label: unknown for the points
    /// ticked before the app first read the file.
    pub ticked_at: HashMap<String, Instant>,
    /// The point being worked on, and since when, if the app saw it start.
    since: Option<(String, Instant)>,
    /// When the file changed last, as of this read.
    modified: Option<SystemTime>,
}

/// When the file at `path` changed last.
fn modified(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

impl Run {
    /// Reads the checklist at `path`, after `previous`, a read of the same
    /// file. `None` when it is not a checklist (any more); an unreadable file
    /// keeps the last read.
    fn read(path: &str, previous: Option<Run>, now: Instant) -> Option<Run> {
        let modified = modified(path);
        let Ok(text) = std::fs::read_to_string(path) else {
            return previous;
        };
        let points = checklist::parse(&text);
        if points.len() < checklist::MIN_POINTS {
            return None;
        }
        let mut run = Run {
            path: path.to_string(),
            points,
            ticked_at: HashMap::new(),
            since: None,
            modified,
        };
        // A first read: whatever is done was done before, at an unknown time.
        let Some(previous) = previous else {
            return Some(run);
        };
        let was_done = |label: &str| {
            previous
                .points
                .iter()
                .any(|point| point.label == label && point.state == PointState::Done)
        };
        let ticked: Vec<String> = run
            .points
            .iter()
            .filter(|point| point.state == PointState::Done && !was_done(&point.label))
            .map(|point| point.label.clone())
            .collect();
        // The same point as before keeps its start, unknown or not; another
        // one starts now.
        let current = run.current().map(|point| point.label.clone());
        let before = previous.current().map(|point| point.label.clone());
        run.since = if current == before {
            previous.since
        } else {
            current.map(|label| (label, now))
        };
        run.ticked_at = previous.ticked_at;
        for label in ticked {
            run.ticked_at.insert(label, now);
        }
        Some(run)
    }

    /// The point being worked on: the first one still open.
    pub fn current(&self) -> Option<&Point> {
        self.points
            .iter()
            .find(|point| point.state == PointState::Open)
    }

    /// Since when the point worked on is, if the app saw it start.
    pub fn current_since(&self) -> Option<Instant> {
        let (label, since) = self.since.as_ref()?;
        (Some(label) == self.current().map(|point| &point.label)).then_some(*since)
    }

    pub fn count(&self, state: PointState) -> usize {
        self.points
            .iter()
            .filter(|point| point.state == state)
            .count()
    }

    /// No point is left to work on; some may be blocked.
    pub fn finished(&self) -> bool {
        self.current().is_none()
    }
}

impl Workspace {
    /// Takes what Claude does in each session, and reads again the
    /// checklists that changed since the last time: an edit of Claude's in
    /// the tab, or anyone's (another tab, a script, the user), which the file
    /// tells.
    pub(super) fn on_activities(&mut self, activities: Vec<Activity>) {
        let now = Instant::now();
        let mut runs = HashMap::new();
        for activity in &activities {
            let Some(path) = &activity.checklist else {
                continue;
            };
            let previous = self
                .runs
                .remove(&activity.id)
                .filter(|run| &run.path == path);
            let edited = self.activities.get(&activity.id).is_none_or(|before| {
                before.checklist != activity.checklist
                    || before.checklist_edits != activity.checklist_edits
            });
            let changed = previous
                .as_ref()
                .is_some_and(|run| run.modified != modified(path));
            let run = match previous {
                Some(run) if !edited && !changed => Some(run),
                previous => Run::read(path, previous, now),
            };
            if let Some(run) = run {
                runs.insert(activity.id, run);
            }
        }
        self.runs = runs;
        self.activities = activities
            .into_iter()
            .map(|activity| (activity.id, activity))
            .collect();
    }

    /// Forgets the sessions that are gone.
    pub(super) fn retain_activities(&mut self) {
        let sessions = &self.sessions;
        let alive = |id: &SessionId| sessions.iter().any(|session| session.id == *id);
        self.runs.retain(|id, _| alive(id));
        self.activities.retain(|id, _| alive(id));
    }

    /// The run of the checklist Claude works through in a tab.
    pub(super) fn run(&self, id: SessionId) -> Option<&Run> {
        self.runs.get(&id)
    }

    /// The run a tab shows: while Claude is there.
    pub(super) fn tab_run(&self, session: &SessionInfo) -> Option<&Run> {
        let claude = has_claude(session, self.processes.running(session.id));
        claude.then(|| self.run(session.id)).flatten()
    }

    /// What Claude is about to do in a tab, while it works.
    pub(super) fn doing(&self, id: SessionId) -> Option<&str> {
        self.activities.get(&id)?.doing.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use gpui::TestAppContext;

    use super::*;
    use crate::app::workspace::test_support::*;
    use crate::protocol::{ClientMessage, HookEvent};

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/tmp"))
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ticks_are_timed_from_the_second_read_on() {
        let dir = scratch("runs-read");
        let path = dir.join("TODO.md");
        let path = path.to_str().unwrap();
        let write = |text: &str| std::fs::write(path, text).unwrap();
        let start = Instant::now();
        let later = start + Duration::from_secs(60);

        write("- [x] one\n- [ ] two\n- [ ] ⛔ three\n- [ ] four\n");
        let first = Run::read(path, None, start).unwrap();
        assert_eq!(first.current().unwrap().label, "two");
        assert_eq!(
            (
                first.count(PointState::Done),
                first.count(PointState::Blocked)
            ),
            (1, 1)
        );
        // Done before the app looked: when is unknown.
        assert!(first.ticked_at.is_empty());
        assert_eq!(first.current_since(), None);

        // Read again unchanged: still unknown.
        let same = Run::read(path, Some(first), later).unwrap();
        assert_eq!(same.current_since(), None);

        write("- [x] one\n- [x] two (fait en AFK — ok)\n- [ ] ⛔ three\n- [ ] four\n");
        let ticked = Run::read(path, Some(same), later).unwrap();
        assert_eq!(ticked.ticked_at.get("two"), Some(&later));
        assert_eq!(ticked.ticked_at.get("one"), None);
        assert_eq!(ticked.current().unwrap().label, "four");
        assert_eq!(ticked.current_since(), Some(later));

        // The last open point done: the run is over, with one point blocked.
        write("- [x] one\n- [x] two\n- [ ] ⛔ three\n- [x] four\n");
        let over = Run::read(path, Some(ticked), later + Duration::from_secs(5)).unwrap();
        assert!(over.finished());
        assert_eq!(over.ticked_at.len(), 2);

        // Gone: the last read stays. No longer a checklist: no run.
        std::fs::remove_file(path).unwrap();
        let kept = Run::read(path, Some(over), later).unwrap();
        assert_eq!(kept.points.len(), 4);
        write("- [ ] alone\n");
        assert!(Run::read(path, Some(kept), later).is_none());
    }

    #[gpui::test]
    fn the_hooks_tell_the_app_what_claude_does_and_its_run(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("runs");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        let dir = scratch("runs-hooks");
        let todo = dir.join("TODO.md");
        std::fs::write(&todo, "- [x] one\n- [ ] two\n- [ ] three\n").unwrap();
        let hook = |event, doing: Option<&str>, checklist: bool| ClientMessage::Hook {
            id,
            event,
            claude_session_id: None,
            message: None,
            cwd: None,
            config_dir: None,
            doing: doing.map(str::to_string),
            checklist: checklist.then(|| todo.display().to_string()),
        };
        let send = |message: ClientMessage, cx: &mut gpui::VisualTestContext| {
            workspace.update(cx, |workspace, cx| workspace.send(message, cx));
        };

        send(hook(HookEvent::PreToolUse, Some("Edit TODO.md"), false), cx);
        wait_until(&workspace, cx, |workspace, _| {
            workspace.doing(id) == Some("Edit TODO.md")
        });
        send(hook(HookEvent::PostToolUse, None, true), cx);
        wait_until(&workspace, cx, |workspace, _| workspace.run(id).is_some());
        workspace.read_with(cx, |workspace, _| {
            let run = workspace.run(id).unwrap();
            assert_eq!(run.current().unwrap().label, "two");
            assert!(run.ticked_at.is_empty());
        });

        // The same file, edited again: read again, the tick timed.
        std::fs::write(&todo, "- [x] one\n- [x] two\n- [ ] three\n").unwrap();
        send(hook(HookEvent::PostToolUse, None, true), cx);
        wait_until(&workspace, cx, |workspace, _| {
            workspace
                .run(id)
                .is_some_and(|run| run.ticked_at.contains_key("two"))
        });

        // Ticked by someone else: read again at the next word of the
        // daemon, which knows nothing of it.
        std::fs::write(&todo, "- [x] one\n- [x] two\n- [x] three\n").unwrap();
        send(
            hook(HookEvent::PreToolUse, Some("Run the tests"), false),
            cx,
        );
        wait_until(&workspace, cx, |workspace, _| {
            workspace.run(id).is_some_and(|run| run.finished())
        });

        // Done for now: nothing to do, the run stays.
        send(hook(HookEvent::Stop, None, false), cx);
        wait_until(&workspace, cx, |workspace, _| workspace.doing(id).is_none());
        workspace.read_with(cx, |workspace, _| assert!(workspace.run(id).is_some()));
        daemon.shutdown();
    }
}
