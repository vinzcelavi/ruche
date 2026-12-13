//! Finds a prompt of the history where Claude Code shows it in the
//! conversation: after a sign at the left edge, on a background of its own,
//! which the prompt box does not have, and cut to the width of the window.

use std::borrow::Borrow;

use crate::protocol::{Cell, Color, Line};

/// What Claude Code puts before a prompt, and before that a space.
const SIGNS: [char; 2] = ['❯', '>'];

/// How many characters of a prompt are compared, blanks left out.
const COMPARED: usize = 40;

/// What the history has in place of a long paste. Claude Code numbers them and
/// may show the text itself: only what comes before is compared.
const PASTED: &str = "[Pasted text #";

/// The start of a prompt, to tell it from the others. Blanks are left out:
/// Claude Code breaks its rows and indents them as it likes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle {
    start: String,
    /// Whether the prompt ends there.
    whole: bool,
}

impl Needle {
    pub fn new(prompt: &str) -> Needle {
        let typed = match prompt.find(PASTED) {
            Some(pasted) if !prompt[..pasted].trim().is_empty() => &prompt[..pasted],
            _ => prompt,
        };
        let mut characters = typed.chars().filter(|c| !c.is_whitespace());
        let start = characters.by_ref().take(COMPARED).collect();
        Needle {
            start,
            whole: typed.len() == prompt.len() && characters.next().is_none(),
        }
    }

    /// Whether `prompt`, from the history or from the screen, looks the same.
    pub fn matches(&self, prompt: &str) -> bool {
        let mut characters = prompt.chars().filter(|c| !c.is_whitespace());
        self.start.chars().all(|c| characters.next() == Some(c))
            && (!self.whole || characters.next().is_none())
    }
}

/// The rows, among `lines`, where a prompt like `needle` starts, from the top.
pub fn find<L: Borrow<Line>>(needle: &Needle, lines: impl IntoIterator<Item = L>) -> Vec<usize> {
    let mut found = Vec::new();
    // The prompt being read: its first row, its background and its text.
    let mut prompt: Option<(usize, Color, String)> = None;
    let mut close = |prompt: Option<(usize, Color, String)>| {
        if let Some((row, _, text)) = prompt
            && needle.matches(&text)
        {
            found.push(row);
        }
    };
    for (row, line) in lines.into_iter().enumerate() {
        let cells = &line.borrow().cells;
        if starts_prompt(cells) {
            close(prompt.replace((row, cells[0].bg, text(&cells[1..]))));
        } else if let Some((_, background, start)) = &mut prompt
            && cells.first().is_some_and(|cell| cell.bg == *background)
        {
            start.push_str(&text(cells));
        } else {
            close(prompt.take());
        }
    }
    close(prompt);
    found
}

fn starts_prompt(cells: &[Cell]) -> bool {
    matches!(cells, [sign, blank, ..]
        if SIGNS.contains(&sign.c) && sign.bg != Color::Background && blank.c.is_whitespace())
}

fn text(cells: &[Cell]) -> String {
    cells
        .iter()
        .flat_map(|cell| std::iter::once(cell.c).chain(cell.zerowidth.iter().copied()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows that start with `|` are on the background of a prompt, without it.
    fn lines(rows: &[&str]) -> Vec<Line> {
        rows.iter()
            .map(|row| {
                let (text, bg) = match row.strip_prefix('|') {
                    Some(text) => (text, Color::Indexed(8)),
                    None => (*row, Color::Background),
                };
                Line {
                    cells: text
                        .chars()
                        .map(|c| Cell {
                            c,
                            bg,
                            ..Cell::default()
                        })
                        .collect(),
                    wrapped: false,
                }
            })
            .collect()
    }

    fn rows(prompt: &str, rows: &[&str]) -> Vec<usize> {
        find(&Needle::new(prompt), lines(rows))
    }

    #[test]
    fn prompts_are_told_by_their_sign_their_background_and_their_text() {
        let screen = [
            "|❯ merge  ",
            "",
            "⏺ merge",
            "> merge",
            "|> merge into main, then ",
            "|push  ",
            "|❯\u{a0}merge  ",
            "────────",
            "❯ merge",
        ];
        // Neither quoted by Claude, nor typed in the prompt box, nor the start
        // of a longer one.
        assert_eq!(rows("merge", &screen), [0, 6]);
        assert_eq!(rows("merge into main,\nthen push", &screen), [4]);
        assert_eq!(rows("merge into", &screen), [] as [usize; 0]);
        assert_eq!(rows("push", &screen), [] as [usize; 0]);
    }

    #[test]
    fn long_prompts_match_on_their_start() {
        let screen = [
            "|❯ the first words of a long prompt, cut to fit t",
            "|he window, then ended in another way   ",
            "",
            "|❯ the first words   ",
        ];
        let prompt = "the first words of a long prompt, cut to fit the window, and so on";
        assert_eq!(rows(prompt, &screen), [0]);
        assert_eq!(rows("the first words", &screen), [3]);
    }

    #[test]
    fn a_paste_is_left_out_unless_it_comes_first() {
        let screen = [
            "|❯ explain this: fn main() {}  ",
            "",
            "|❯ [Pasted text #2 +20 lines] explain  ",
        ];
        assert_eq!(
            rows("explain this: [Pasted text #1 +20 lines]", &screen),
            [0]
        );
        assert_eq!(rows("[Pasted text #2 +20 lines] explain", &screen), [2]);
    }

    #[test]
    fn paragraphs_wide_characters_and_accents() {
        let mut screen = lines(&["|❯ a漢  ", "|   ", "|  e  "]);
        screen[2].cells[2].zerowidth = vec!['\u{301}'];
        let needle = Needle::new("a漢\n\ne\u{301}");
        assert_eq!(find(&needle, &screen), [0]);
    }
}
