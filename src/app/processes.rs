//! What the shells of the terminal tabs run, as the daemon tells it: the
//! `>_` icon of a tab shimmers while its shell runs something, then calls
//! for attention once that is over.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::protocol::SessionId;

/// A band sweeps across the icon, then the icon rests, over and over: how
/// long both last, and the sweep.
pub(super) const SHIMMER_CYCLE: Duration = Duration::from_millis(2000);
const SHIMMER_SWEEP: Duration = Duration::from_millis(900);

/// Width of the band, for an icon of width 1: wide enough for its light to
/// fade in and out across the icon.
const SHIMMER_BAND: f32 = 0.8;

/// Where the band is at `progress` of a cycle, for an icon of width 1: its
/// left edge and its width. It comes in from the left, leaves at the right
/// and stays out until the next cycle.
pub(super) fn shimmer_band(progress: f32) -> (f32, f32) {
    let swept = (progress * SHIMMER_CYCLE.div_duration_f32(SHIMMER_SWEEP)).clamp(0.0, 1.0);
    (swept * (1.0 + SHIMMER_BAND) - SHIMMER_BAND, SHIMMER_BAND)
}

/// How much light the band gives at `x`, across an icon of width 1, at
/// `progress` of a cycle: 1 at its middle down to 0 at its edges, and out of
/// it.
pub(super) fn band_light(progress: f32, x: f32) -> f32 {
    let (left, width) = shimmer_band(progress);
    let along = (x - left) / width;
    (1.0 - (2.0 * along - 1.0).abs()).max(0.0)
}

/// Whether a process is Claude Code: `claude`, or a binary of its native
/// installer, named after its version, such as `2.1.337`.
pub(super) fn is_claude(process: &str) -> bool {
    let mut parts = process.split('.');
    process == "claude"
        || process.contains('.')
            && parts.all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// What runs in the tabs, and which tabs finished something the user has not
/// looked at since.
#[derive(Default)]
pub(super) struct Processes {
    running: HashMap<SessionId, String>,
    finished: HashSet<SessionId>,
}

impl Processes {
    /// The daemon's word on what runs now. A tab whose process is gone has
    /// finished, unless the user was at it (`focused`).
    pub(super) fn update(&mut self, running: Vec<(SessionId, String)>, focused: Option<SessionId>) {
        let before = std::mem::replace(&mut self.running, running.into_iter().collect());
        for id in before.into_keys() {
            if !self.running.contains_key(&id) && focused != Some(id) {
                self.finished.insert(id);
            }
        }
        // Something new started there.
        let running = &self.running;
        self.finished.retain(|id| !running.contains_key(id));
    }

    /// The user is at the tab.
    pub(super) fn seen(&mut self, id: SessionId) {
        self.finished.remove(&id);
    }

    /// Forgets the tabs that are gone.
    pub(super) fn retain(&mut self, exists: impl Fn(SessionId) -> bool) {
        self.running.retain(|id, _| exists(*id));
        self.finished.retain(|id| exists(*id));
    }

    pub(super) fn clear(&mut self) {
        *self = Processes::default();
    }

    /// The shell of the tab runs something.
    pub(super) fn runs(&self, id: SessionId) -> bool {
        self.running.contains_key(&id)
    }

    /// The name of what the shell of the tab runs.
    pub(super) fn running(&self, id: SessionId) -> Option<&str> {
        self.running.get(&id).map(String::as_str)
    }

    /// What the shell of the tab ran is over, and the user has not been
    /// there since.
    pub(super) fn finished(&self, id: SessionId) -> bool {
        self.finished.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::app::workspace::test_support::*;

    #[gpui::test]
    fn the_workspace_follows_what_its_tabs_run(cx: &mut TestAppContext) {
        let (daemon, config) = start_daemon("processes");
        let (workspace, cx) = open_workspace(&config, cx);
        wait_for_first_session(&workspace, cx);
        let id = workspace.read_with(cx, |workspace, _| workspace.sessions[0].id);
        assert!(!workspace.read_with(cx, |workspace, _| workspace.processes.runs(id)));

        // The daemon tells within a second or so; the icon is drawn with its
        // band meanwhile.
        cx.simulate_input("sleep 30");
        cx.simulate_keystrokes("enter");
        wait_until(&workspace, cx, |workspace, _| workspace.processes.runs(id));
        cx.simulate_keystrokes("ctrl-c");
        wait_until(&workspace, cx, |workspace, _| !workspace.processes.runs(id));
        // The user was there: nothing to call them for.
        assert!(!workspace.read_with(cx, |workspace, _| workspace.processes.finished(id)));

        // Over while they were elsewhere: the icon wiggles until they come.
        workspace.update(cx, |workspace, cx| {
            workspace
                .processes
                .update(vec![(id, "make".to_string())], None);
            workspace.processes.update(vec![], None);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(workspace.read_with(cx, |workspace, _| workspace.processes.finished(id)));
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.activate(id, window, cx)
        });
        assert!(!workspace.read_with(cx, |workspace, _| workspace.processes.finished(id)));
        daemon.shutdown();
    }

    #[test]
    fn the_band_crosses_the_icon_then_stays_out() {
        let at = |time: f32| shimmer_band(time / SHIMMER_CYCLE.as_secs_f32()).0;
        let sweep = SHIMMER_SWEEP.as_secs_f32();
        // Out at the left, across, out at the right.
        assert_eq!(at(0.0), -SHIMMER_BAND);
        assert!(at(sweep / 2.0) > 0.0 && at(sweep / 2.0) < 1.0 - SHIMMER_BAND);
        assert!((at(sweep) - 1.0).abs() < 0.001);
        assert!((at(sweep + 0.5) - 1.0).abs() < 0.001);
        assert!((at(SHIMMER_CYCLE.as_secs_f32()) - 1.0).abs() < 0.001);
        let lefts: Vec<f32> = (0..=20)
            .map(|step| at(sweep * step as f32 / 20.0))
            .collect();
        assert!(lefts.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn the_band_is_brightest_in_its_middle() {
        let lights = |progress: f32| -> Vec<f32> {
            (0..13)
                .map(|step| band_light(progress, (step as f32 + 0.5) / 13.0))
                .collect()
        };
        // Out of the icon: no light anywhere.
        assert!(lights(0.0).iter().all(|light| *light == 0.0));
        assert!(lights(1.0).iter().all(|light| *light == 0.0));

        // Across: the light rises to near full, then falls, and only in the
        // band.
        let middle = SHIMMER_SWEEP.div_duration_f32(SHIMMER_CYCLE) / 2.0;
        let (left, width) = shimmer_band(middle);
        assert_eq!(band_light(middle, left - 0.01), 0.0);
        assert_eq!(band_light(middle, left + width + 0.01), 0.0);
        let across: Vec<f32> = lights(middle)
            .into_iter()
            .filter(|light| *light > 0.0)
            .collect();
        let peak = across.iter().copied().fold(0.0, f32::max);
        assert!(peak > 0.9 && peak <= 1.0);
        let top = across.iter().position(|light| *light == peak).unwrap();
        assert!(across[..=top].windows(2).all(|pair| pair[0] < pair[1]));
        assert!(across[top..].windows(2).all(|pair| pair[0] > pair[1]));
    }

    #[test]
    fn a_tab_has_finished_until_it_is_seen_or_runs_again() {
        let run = |id: SessionId, name: &str| (id, name.to_string());
        let mut processes = Processes::default();
        processes.update(vec![run(1, "cargo"), run(2, "sleep")], Some(2));
        assert!(processes.runs(1) && processes.runs(2) && !processes.runs(3));
        assert!(!processes.finished(1));

        // Over in both: only the tab the user was not at calls for them.
        processes.update(vec![], Some(2));
        assert!(!processes.runs(1));
        assert!(processes.finished(1));
        assert!(!processes.finished(2));
        // Until the user goes there.
        processes.seen(1);
        assert!(!processes.finished(1));

        // Or until something else starts there.
        processes.update(vec![run(1, "cargo")], None);
        processes.update(vec![], None);
        assert!(processes.finished(1));
        processes.update(vec![run(1, "make")], None);
        assert!(processes.runs(1) && !processes.finished(1));
        // One process right after another: nothing ended for the user.
        processes.update(vec![run(1, "sleep")], None);
        assert!(processes.runs(1) && !processes.finished(1));

        // A closed tab is forgotten.
        processes.update(vec![], None);
        processes.update(vec![run(4, "top")], None);
        processes.retain(|id| id != 1 && id != 4);
        assert!(!processes.finished(1) && !processes.runs(4));
        processes.update(vec![run(4, "top")], None);
        processes.clear();
        assert!(!processes.runs(4));
    }
}
