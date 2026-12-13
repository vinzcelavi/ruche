//! Scrolls Claude Code's fullscreen mode back to a prompt. It draws on the
//! alternate screen, which has no scrollback for the daemon to look into: only
//! Claude Code can scroll, so it is sent its own keys, one at a time, until the
//! prompt is on screen.

use std::cmp::Reverse;
use std::time::Duration;

use gpui::Task;

use crate::prompt_search::{self, Needle};
use crate::protocol::Line;
use crate::status_line::last_rule;

/// Claude Code's keys: ctrl-end goes to the latest message, page up goes up
/// half a screen.
pub(super) const TO_BOTTOM: &str = "\x1b[1;5F";
pub(super) const PAGE_UP: &str = "\x1b[5~";

/// How long Claude Code gets to go to the bottom, where the search starts. It
/// may well be there already: nothing on screen tells.
pub(super) const BOTTOM_DELAY: Duration = Duration::from_millis(150);

/// How long it gets to go up. Past it, it is at the top.
pub(super) const PAGE_TIMEOUT: Duration = Duration::from_millis(500);

/// Between the first sign that it went up and the next look, for the rest of
/// the screen to come.
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(15);

/// What to do after a look at the screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    PageUp,
    Found,
    NotFound,
}

pub(super) struct PromptJump {
    /// The prompt's row in the popup.
    pub(super) index: usize,
    needle: Needle,
    /// How many prompts that read the same are still to pass on the way up.
    later: usize,
    /// The screen when the last page up was sent.
    before: Option<Vec<Line>>,
    /// Claude Code went up: the next look is about to happen.
    settling: bool,
    /// The next look at the screen.
    pub(super) next: Task<()>,
}

impl PromptJump {
    pub(super) fn new(index: usize, prompt: &str, later: usize) -> PromptJump {
        PromptJump {
            index,
            needle: Needle::new(prompt),
            later,
            before: None,
            settling: false,
            next: Task::ready(()),
        }
    }

    /// Whether the new screen answers the last page up, for the first time.
    pub(super) fn just_moved(&mut self, lines: &[Line], cols: usize) -> bool {
        let moved = !self.settling
            && self
                .before
                .as_ref()
                .is_some_and(|before| scrolled_by(before, lines, cols).is_some());
        self.settling |= moved;
        moved
    }

    /// Looks for the prompt on the screen, on what the last page up brought.
    pub(super) fn look(&mut self, lines: &[Line], cols: usize) -> Step {
        let shift = match &self.before {
            Some(before) => match scrolled_by(before, lines, cols) {
                Some(shift) => Some(shift),
                None => return Step::NotFound,
            },
            None => None,
        };
        // Already on the screen before, further up.
        let seen = |row: usize| {
            self.before.as_ref().zip(shift).is_some_and(|(before, by)| {
                row > by && before.get(row - by).is_some_and(|line| *line == lines[row])
            })
        };
        // Claude Code repeats on the first row the prompt that is further up.
        let count = prompt_search::find(&self.needle, lines)
            .into_iter()
            .filter(|row| *row > 0 && !seen(*row))
            .count();
        if count > self.later {
            return Step::Found;
        }
        self.later -= count;
        self.before = Some(lines.to_vec());
        self.settling = false;
        Step::PageUp
    }
}

/// How many rows down the conversation went between two screens. `None` when
/// it did not, whatever else changed.
fn scrolled_by(before: &[Line], after: &[Line], cols: usize) -> Option<usize> {
    // What is the same at the bottom does not scroll, nor does the prompt box,
    // between the last two rules.
    let changed = before.iter().zip(after).rposition(|(a, b)| a != b)? + 1;
    let rows: Vec<String> = before
        .iter()
        .map(|line| line.cells.iter().map(|cell| cell.c).collect())
        .collect();
    let prompt_box = last_rule(&rows, cols).and_then(|bottom| last_rule(&rows[..bottom], cols));
    let end = changed.min(prompt_box.unwrap_or(changed));
    let is_blank = |line: &Line| line.cells.iter().all(|cell| cell.c.is_whitespace());
    // Of the rows still on screen `shift` rows further down, how many are
    // there, and how many should be. The first row may be Claude Code's own.
    let kept = |shift: usize| {
        (1..end.saturating_sub(shift))
            .filter(|row| !is_blank(&before[*row]))
            .fold((0, 0), |(kept, all), row| {
                (
                    kept + usize::from(before[row] == after[row + shift]),
                    all + 1,
                )
            })
    };
    let (still, _) = kept(0);
    (1..end)
        .map(|shift| (kept(shift), shift))
        .filter(|((kept, all), _)| *kept >= 2 && *kept > still && kept * 2 > *all)
        .max_by_key(|((kept, _), shift)| (*kept, Reverse(*shift)))
        .map(|(_, shift)| shift)
}
