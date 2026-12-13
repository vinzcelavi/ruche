//! The way back to a prompt in Claude Code's fullscreen mode, page by page.

use super::claude_pager::Pager;
use crate::prompt_search::{self, Needle};
use crate::protocol::Line;

/// What to do after a look at the screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Send this key, then look again.
    Press(&'static str),
    Found,
    NotFound,
}

pub(super) struct PromptJump {
    /// The prompt's row in the popup.
    pub(super) index: usize,
    needle: Needle,
    /// How many prompts that read the same are still to pass on the way up.
    later: usize,
    pub(super) pager: Pager,
}

impl PromptJump {
    pub(super) fn new(index: usize, prompt: &str, later: usize) -> PromptJump {
        PromptJump {
            index,
            needle: Needle::new(prompt),
            later,
            pager: Pager::new(true),
        }
    }

    /// Looks for the prompt on what the last key brought on the screen.
    pub(super) fn look(&mut self, lines: &[Line], cols: usize) -> Step {
        let Some(new) = self.pager.new_rows(lines, cols) else {
            return Step::NotFound;
        };
        let count = prompt_search::find(&self.needle, lines)
            .into_iter()
            .filter(|row| new.contains(row))
            .count();
        if count > self.later {
            return Step::Found;
        }
        self.later -= count;
        Step::Press(self.pager.page_key(lines))
    }
}
