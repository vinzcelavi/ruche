//! Scrolls Claude Code's fullscreen mode. It draws on the alternate screen,
//! which has no scrollback for the daemon to look into: only Claude Code can
//! scroll, so it is sent its own keys, one at a time, and what each brings on
//! screen is told from what was there.

use std::cmp::Reverse;
use std::ops::Range;
use std::time::Duration;

use gpui::Task;

use crate::protocol::Line;
use crate::status_line::last_rule;

/// Claude Code's keys: ctrl-home goes to the start of the conversation,
/// ctrl-end to the latest message, page up and page down half a screen away.
pub(super) const TO_TOP: &str = "\x1b[1;5H";
pub(super) const TO_BOTTOM: &str = "\x1b[1;5F";
pub(super) const PAGE_UP: &str = "\x1b[5~";
pub(super) const PAGE_DOWN: &str = "\x1b[6~";

/// How long Claude Code gets to go to an end. It may well be there already:
/// nothing on screen tells.
pub(super) const END_DELAY: Duration = Duration::from_millis(150);

/// How long it gets to go up or down. Past it, it is at the end.
pub(super) const PAGE_TIMEOUT: Duration = Duration::from_millis(500);

/// Between the first sign that it moved and the next look, for the rest of the
/// screen to come.
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(15);

pub(super) struct Pager {
    up: bool,
    /// The screen when the last page key was sent. `None` at an end, where
    /// everything on screen is new.
    before: Option<Vec<Line>>,
    /// Claude Code moved: the next look is about to happen.
    settling: bool,
    /// The next look at the screen.
    pub(super) next: Task<()>,
}

impl Pager {
    pub(super) fn new(up: bool) -> Pager {
        Pager {
            up,
            before: None,
            settling: false,
            next: Task::ready(()),
        }
    }

    pub(super) fn is_up(&self) -> bool {
        self.up
    }

    /// The key that goes where the pages start from: the bottom on the way up.
    pub(super) fn start_key(&mut self) -> &'static str {
        self.before = None;
        self.settling = false;
        if self.up { TO_BOTTOM } else { TO_TOP }
    }

    /// The key for the next page, past the screen `lines`.
    pub(super) fn page_key(&mut self, lines: &[Line]) -> &'static str {
        self.before = Some(lines.to_vec());
        self.settling = false;
        if self.up { PAGE_UP } else { PAGE_DOWN }
    }

    /// Whether the last page down met the bottom. There, what Claude Code
    /// writes goes on moving the screen, so that it never looks still: a page
    /// is half a screen, and it moved by far less.
    pub(super) fn is_at_bottom(&self, lines: &[Line], cols: usize) -> bool {
        let before = self.before.as_ref().filter(|_| !self.up);
        before
            .and_then(|before| self.scrolled_by(before, lines, cols))
            .is_some_and(|(by, end)| by * 4 < end)
    }

    /// Whether the new screen answers the last page key, for the first time.
    pub(super) fn just_moved(&mut self, lines: &[Line], cols: usize) -> bool {
        let moved = !self.settling
            && self
                .before
                .as_ref()
                .is_some_and(|before| self.scrolled_by(before, lines, cols).is_some());
        self.settling |= moved;
        moved
    }

    /// The rows of the screen that the last key brought. `None` when it moved
    /// nothing: there is no further to go.
    pub(super) fn new_rows(&self, lines: &[Line], cols: usize) -> Option<Vec<usize>> {
        let Some(before) = &self.before else {
            return Some(conversation(lines, cols).collect());
        };
        let (by, end) = self.scrolled_by(before, lines, cols)?;
        let new = match self.up {
            // At the top, as many as it went by, and one more if what Claude
            // Code repeats there hid it.
            true => (1..(by + 2).min(end))
                .filter(|row| *row <= by || before[row - by] != lines[*row])
                .collect(),
            // Below the conversation come rows that do not scroll, such as the
            // spinner: where it stops is not known, only that what is new was
            // not further down.
            false => (1..end)
                .filter(|row| row + by >= end || before[row + by] != lines[*row])
                .collect(),
        };
        Some(new)
    }

    /// How many rows the conversation went by between two screens, the right
    /// way, and where what scrolls ends. `None` when it did not, whatever else
    /// changed.
    fn scrolled_by(&self, before: &[Line], after: &[Line], cols: usize) -> Option<(usize, usize)> {
        // Going up, the rows go down.
        let (from, to) = match self.up {
            true => (before, after),
            false => (after, before),
        };
        // What is the same at the bottom does not scroll either.
        let changed = from.iter().zip(to).rposition(|(a, b)| a != b)? + 1;
        let end = changed.min(conversation(from, cols).end);
        let is_blank = |line: &Line| line.cells.iter().all(|cell| cell.c.is_whitespace());
        // Of the rows still on screen `shift` rows further down, how many are
        // there, and how many should be.
        let kept = |shift: usize| {
            (1..end.saturating_sub(shift))
                .filter(|row| !is_blank(&from[*row]))
                .fold((0, 0), |(kept, all), row| {
                    (kept + usize::from(from[row] == to[row + shift]), all + 1)
                })
        };
        let (still, _) = kept(0);
        (1..end)
            .map(|shift| (kept(shift), shift))
            .filter(|((kept, all), _)| *kept >= 2 && *kept > still && kept * 2 > *all)
            .max_by_key(|((kept, _), shift)| (*kept, Reverse(*shift)))
            .map(|(_, shift)| (shift, end))
    }
}

/// The rows of a screen that show the conversation: above the prompt box, which
/// is between the last two rules, and without the first one, where Claude Code
/// repeats the prompt that is further up.
pub(super) fn conversation(lines: &[Line], cols: usize) -> Range<usize> {
    let rows: Vec<String> = lines
        .iter()
        .map(|line| line.cells.iter().map(|cell| cell.c).collect())
        .collect();
    let prompt_box = last_rule(&rows, cols).and_then(|bottom| last_rule(&rows[..bottom], cols));
    1..prompt_box.unwrap_or(lines.len()).max(1)
}
