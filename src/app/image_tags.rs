//! Which picture each `[Image #N]` of Claude Code stands for. Ruche knows the
//! images it hands over (pasted, dropped) but not the number Claude gives
//! them: it watches the screen for the tag that shows up next.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::ImageSource;

/// How long a handed-over image waits for its tag before Ruche gives up on
/// it (Claude refused it, or the prompt was not Claude's).
const PENDING_TIMEOUT: Duration = Duration::from_secs(10);

/// What Claude Code writes in place of an image.
const TAG_START: &str = "[Image #";

#[derive(Default)]
pub struct ImageTags {
    /// The picture behind each number seen so far.
    bound: HashMap<u32, ImageSource>,
    /// Images handed over and not yet seen as a tag, oldest first.
    pending: VecDeque<ImageSource>,
    /// How many times each number showed on screen at the last look.
    counts: HashMap<u32, usize>,
    /// When the oldest pending image was handed over.
    pending_since: Option<Instant>,
}

impl ImageTags {
    /// An image went to Claude; `rows` is the screen at that moment, so that
    /// tags already there do not count as its own.
    pub fn handed_over<'a>(
        &mut self,
        image: ImageSource,
        rows: impl Iterator<Item = &'a str>,
        now: Instant,
    ) {
        if self.pending.is_empty() {
            self.counts = count_tags(rows);
            self.pending_since = Some(now);
        }
        self.pending.push_back(image);
    }

    /// Looks at the screen after a change: a number that shows more often
    /// than before is the tag of the next pending image. Several at once go
    /// in order, as Claude numbers them in the order it received them.
    pub fn observe<'a>(&mut self, rows: impl Iterator<Item = &'a str>, now: Instant) {
        if self.pending.is_empty() {
            return;
        }
        if self
            .pending_since
            .is_some_and(|since| now.duration_since(since) > PENDING_TIMEOUT)
        {
            self.pending.clear();
            return;
        }
        let counts = count_tags(rows);
        let mut appeared: Vec<u32> = counts
            .iter()
            .filter(|(number, count)| **count > self.counts.get(number).copied().unwrap_or(0))
            .map(|(number, _)| *number)
            .collect();
        appeared.sort_unstable();
        for number in appeared {
            let Some(image) = self.pending.pop_front() else {
                break;
            };
            // A number Claude gives again (a new conversation) takes the new
            // picture.
            self.bound.insert(number, image);
        }
        self.counts = counts;
        self.pending_since = (!self.pending.is_empty()).then_some(now);
    }

    /// Whether images wait for their tag: until then, the screen is worth
    /// watching.
    pub fn is_waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The picture behind `[Image #number]`, if Ruche handed it over.
    pub fn image(&self, number: u32) -> Option<&ImageSource> {
        self.bound.get(&number)
    }
}

/// The `[Image #N]` tags of a row: the columns each covers (one character
/// per cell) and its number.
pub fn tags_in(row: &str) -> Vec<(Range<usize>, u32)> {
    let chars: Vec<char> = row.chars().collect();
    let start: Vec<char> = TAG_START.chars().collect();
    let mut tags = Vec::new();
    let mut column = 0;
    while column + start.len() <= chars.len() {
        if chars[column..column + start.len()] != start[..] {
            column += 1;
            continue;
        }
        let digits_start = column + start.len();
        let digits_end = (digits_start..chars.len())
            .find(|index| !chars[*index].is_ascii_digit())
            .unwrap_or(chars.len());
        let number: Option<u32> = chars[digits_start..digits_end]
            .iter()
            .collect::<String>()
            .parse()
            .ok();
        match (number, chars.get(digits_end)) {
            (Some(number), Some(']')) => {
                tags.push((column..digits_end + 1, number));
                column = digits_end + 1;
            }
            _ => column += 1,
        }
    }
    tags
}

fn count_tags<'a>(rows: impl Iterator<Item = &'a str>) -> HashMap<u32, usize> {
    let mut counts = HashMap::new();
    for row in rows {
        for (_, number) in tags_in(row) {
            *counts.entry(number).or_default() += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn file(name: &str) -> ImageSource {
        PathBuf::from(name).into()
    }

    fn name(source: Option<&ImageSource>) -> Option<String> {
        match source? {
            ImageSource::Resource(gpui::Resource::Path(path)) => {
                Some(path.to_string_lossy().into_owned())
            }
            _ => None,
        }
    }

    #[test]
    fn tags_are_found_with_their_columns() {
        assert_eq!(
            tags_in("> look [Image #1] and [Image #12] "),
            [(7..17, 1), (22..33, 12)]
        );
        assert_eq!(tags_in("[Image #] [Image #x] [Image #3"), []);
        assert_eq!(tags_in("é [Image #2]"), [(2..12, 2)]);
    }

    #[test]
    fn handed_over_images_take_the_numbers_that_show_up_next() {
        let now = Instant::now();
        let mut tags = ImageTags::default();
        // An older tag is already on screen; it is not the new image's.
        let before = ["❯ [Image #1] earlier"];
        tags.handed_over(file("a.png"), before.into_iter(), now);
        tags.observe(before.into_iter(), now);
        assert_eq!(name(tags.image(1)), None);
        tags.observe(["❯ [Image #1] earlier", "❯ [Image #2] "].into_iter(), now);
        assert_eq!(name(tags.image(2)).as_deref(), Some("a.png"));

        // Two at once (a drop) take two numbers, in order.
        let screen = ["❯ [Image #2] "];
        tags.handed_over(file("b.png"), screen.into_iter(), now);
        tags.handed_over(file("c.png"), screen.into_iter(), now);
        tags.observe(["❯ [Image #2] [Image #4] [Image #3] "].into_iter(), now);
        assert_eq!(name(tags.image(3)).as_deref(), Some("b.png"));
        assert_eq!(name(tags.image(4)).as_deref(), Some("c.png"));
        assert_eq!(name(tags.image(2)).as_deref(), Some("a.png"));

        // A new conversation numbers from 1 again: the new picture wins.
        tags.handed_over(file("d.png"), [""].into_iter(), now);
        tags.observe(["❯ [Image #1] "].into_iter(), now);
        assert_eq!(name(tags.image(1)).as_deref(), Some("d.png"));
    }

    #[test]
    fn an_image_that_never_shows_up_is_forgotten() {
        let now = Instant::now();
        let mut tags = ImageTags::default();
        tags.handed_over(file("lost.png"), [""].into_iter(), now);
        tags.observe(
            [""].into_iter(),
            now + PENDING_TIMEOUT + Duration::from_secs(1),
        );
        // A tag much later is not taken for it.
        tags.observe(["[Image #1]"].into_iter(), now + PENDING_TIMEOUT * 2);
        assert_eq!(name(tags.image(1)), None);
    }
}
