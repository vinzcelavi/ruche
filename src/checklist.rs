//! A Markdown checklist, as `/next` and `/afk` work through one: its boxes,
//! ticked or not, outside the sections they skip. The rules are those of the
//! `run-progress` mod of Claude Code that this replaces.

/// Where a point of the checklist stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointState {
    Done,
    Open,
    /// Not ticked, and marked ⛔.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    /// The point's text, without its Markdown marks, the note `/next` and
    /// `/afk` add once it is done, or ⛔.
    pub label: String,
    pub state: PointState,
}

/// The sections `/next` and `/afk` skip, by the start of their heading.
const SKIPPED_SECTIONS: [&str; 6] = [
    "plus tard",
    "à discuter",
    "idées",
    "later",
    "ideas",
    "to discuss",
];

/// What `/next` and `/afk` append to a point they ticked: ` (fait en AFK — …)`.
const DONE_NOTES: [&str; 2] = [" (fait", " (done"];

const BLOCKED: char = '⛔';

/// A file of fewer points is not a checklist that a run goes through.
pub const MIN_POINTS: usize = 2;

/// The points of a Markdown text, in order.
pub fn parse(markdown: &str) -> Vec<Point> {
    let mut points = Vec::new();
    // The level of the heading of the section being skipped, if one is: its
    // subsections are skipped too.
    let mut skipped: Option<usize> = None;
    for line in markdown.lines() {
        if let Some((level, title)) = heading(line) {
            if skipped.is_none_or(|skipped| level <= skipped) {
                let title = title.to_lowercase();
                skipped = SKIPPED_SECTIONS
                    .iter()
                    .any(|section| title.starts_with(section))
                    .then_some(level);
            }
            continue;
        }
        if skipped.is_some() {
            continue;
        }
        if let Some((ticked, text)) = checkbox(line) {
            let label = without_done_note(&text.replace(['*', '`'], ""));
            let state = match (ticked, label.contains(BLOCKED)) {
                (true, _) => PointState::Done,
                (false, true) => PointState::Blocked,
                (false, false) => PointState::Open,
            };
            points.push(Point {
                label: label.replace(BLOCKED, "").trim().to_string(),
                state,
            });
        }
    }
    points
}

/// `## Title`: its level and its text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    let rest = &line[level..];
    (level > 0 && rest.starts_with(char::is_whitespace)).then(|| (level, rest.trim()))
}

/// `- [ ] text` or `- [x] text`, indented or not, with `-`, `*` or `+`.
fn checkbox(line: &str) -> Option<(bool, &str)> {
    let rest = line
        .trim_start()
        .strip_prefix(['-', '*', '+'])?
        .strip_prefix(" [")?;
    let mut chars = rest.chars();
    let ticked = match chars.next()? {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let text = chars
        .as_str()
        .strip_prefix(']')?
        .strip_prefix(char::is_whitespace)?;
    Some((ticked, text.trim()))
}

/// The text before the first done note, whatever its case.
fn without_done_note(text: &str) -> String {
    // ASCII lowercase keeps every byte where it is.
    let lower = text.to_ascii_lowercase();
    let cut = DONE_NOTES
        .iter()
        .filter_map(|note| {
            lower.match_indices(note).map(|(at, _)| at).find(|at| {
                lower[at + note.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric())
            })
        })
        .min();
    text[..cut.unwrap_or(text.len())].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(markdown: &str) -> Vec<(String, PointState)> {
        parse(markdown)
            .into_iter()
            .map(|point| (point.label, point.state))
            .collect()
    }

    #[test]
    fn boxes_ticked_open_and_blocked() {
        let markdown = "\
# M14
- [x] Explorer godly.website (fait en AFK — la galerie redirige vers recent.design)
- [ ] **Explorer** `inspora.design`
  * [X] Nested, done (Done in AFK)
+ [ ] ⛔ Explorer layers.to (429)
- [ ] Explorer donezo.app (doneness kept)
- not a box
- [] not a box either
- [y] nor this
";
        use PointState::*;
        assert_eq!(
            states(markdown),
            [
                ("Explorer godly.website".to_string(), Done),
                ("Explorer inspora.design".to_string(), Open),
                ("Nested, done".to_string(), Done),
                ("Explorer layers.to (429)".to_string(), Blocked),
                ("Explorer donezo.app (doneness kept)".to_string(), Open),
            ]
        );
    }

    #[test]
    fn skipped_sections_and_their_subsections_do_not_count() {
        let markdown = "\
## Now
- [ ] one
## Plus tard
- [ ] later
### Sub of later
- [ ] still later
## Ideas for v2
- [ ] an idea
# Next milestone
- [x] two
#not a heading
- [ ] three
";
        let labels: Vec<String> = parse(markdown)
            .into_iter()
            .map(|point| point.label)
            .collect();
        assert_eq!(labels, ["one", "two", "three"]);
    }
}
