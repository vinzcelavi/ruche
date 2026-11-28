//! How the terminal area is divided: a binary tree of splits whose leaves
//! are sessions. Pure data and geometry, shared by the app (which draws it)
//! and the daemon (which keeps it).

use serde::{Deserialize, Serialize};

use crate::protocol::SessionId;

/// Bounds a divider can be dragged to, in thousandths of the split.
const MIN_RATIO: u16 = 100;
const MAX_RATIO: u16 = 900;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// The two parts sit side by side.
    Horizontal,
    /// The two parts are stacked.
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    Pane(SessionId),
    Split {
        axis: Axis,
        /// Share of the first part, in thousandths.
        ratio: u16,
        first: Box<Layout>,
        second: Box<Layout>,
    },
}

/// A layout as it is saved and restored: the tree, and the pane that had
/// the keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub root: Layout,
    pub focused: SessionId,
}

impl SavedLayout {
    /// What is left of the layout when only the sessions passing `exists`
    /// are still there. The keyboard goes to the first pane if its own is
    /// gone.
    pub fn retain(self, exists: &impl Fn(SessionId) -> bool) -> Option<SavedLayout> {
        let root = self.root.retain(exists)?;
        let focused = if root.contains(self.focused) {
            self.focused
        } else {
            root.sessions()[0]
        };
        Some(SavedLayout { root, focused })
    }
}

/// A rectangle, in whatever unit the caller's area is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// The two parts of this rectangle cut along `axis` at `ratio`.
    fn cut(self, axis: Axis, ratio: u16) -> (Rect, Rect) {
        let share = f32::from(ratio) / 1000.0;
        match axis {
            Axis::Horizontal => {
                let width = self.width * share;
                (
                    Rect { width, ..self },
                    Rect {
                        x: self.x + width,
                        width: self.width - width,
                        ..self
                    },
                )
            }
            Axis::Vertical => {
                let height = self.height * share;
                (
                    Rect { height, ..self },
                    Rect {
                        y: self.y + height,
                        height: self.height - height,
                        ..self
                    },
                )
            }
        }
    }
}

/// The line between the two parts of a split.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    /// Which split: `false` for "first", `true` for "second", from the root.
    pub path: Vec<bool>,
    pub axis: Axis,
    /// The whole area of the split the divider moves in.
    pub area: Rect,
}

impl Layout {
    /// The sessions on screen, first parts before second ones.
    pub fn sessions(&self) -> Vec<SessionId> {
        match self {
            Layout::Pane(id) => vec![*id],
            Layout::Split { first, second, .. } => {
                let mut sessions = first.sessions();
                sessions.extend(second.sessions());
                sessions
            }
        }
    }

    pub fn contains(&self, id: SessionId) -> bool {
        match self {
            Layout::Pane(pane) => *pane == id,
            Layout::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Cuts the pane showing `target` in two halves along `axis`; `new` takes
    /// the second half. Returns whether `target` was found.
    pub fn split(&mut self, target: SessionId, axis: Axis, new: SessionId) -> bool {
        match self {
            Layout::Pane(pane) if *pane == target => {
                *self = Layout::Split {
                    axis,
                    ratio: 500,
                    first: Box::new(Layout::Pane(target)),
                    second: Box::new(Layout::Pane(new)),
                };
                true
            }
            Layout::Pane(_) => false,
            Layout::Split { first, second, .. } => {
                first.split(target, axis, new) || second.split(target, axis, new)
            }
        }
    }

    /// Shows `new` where `old` was. Returns whether `old` was found.
    pub fn replace(&mut self, old: SessionId, new: SessionId) -> bool {
        match self {
            Layout::Pane(pane) if *pane == old => {
                *pane = new;
                true
            }
            Layout::Pane(_) => false,
            Layout::Split { first, second, .. } => {
                first.replace(old, new) || second.replace(old, new)
            }
        }
    }

    /// Keeps only the panes whose session passes `keep`; a split that loses
    /// one part becomes its other part. `None` when nothing is left.
    pub fn retain(self, keep: &impl Fn(SessionId) -> bool) -> Option<Layout> {
        match self {
            Layout::Pane(id) => keep(id).then_some(Layout::Pane(id)),
            Layout::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.retain(keep), second.retain(keep)) {
                (Some(first), Some(second)) => Some(Layout::Split {
                    axis,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    /// Removes the pane showing `id`.
    pub fn remove(self, id: SessionId) -> Option<Layout> {
        self.retain(&|session| session != id)
    }

    /// Where each pane sits when the layout fills `area`.
    pub fn panes(&self, area: Rect) -> Vec<(SessionId, Rect)> {
        match self {
            Layout::Pane(id) => vec![(*id, area)],
            Layout::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (first_area, second_area) = area.cut(*axis, *ratio);
                let mut panes = first.panes(first_area);
                panes.extend(second.panes(second_area));
                panes
            }
        }
    }

    /// Every divider, with the area of its split.
    pub fn dividers(&self, area: Rect) -> Vec<Divider> {
        let mut dividers = Vec::new();
        self.collect_dividers(area, &mut Vec::new(), &mut dividers);
        dividers
    }

    fn collect_dividers(&self, area: Rect, path: &mut Vec<bool>, dividers: &mut Vec<Divider>) {
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return;
        };
        dividers.push(Divider {
            path: path.clone(),
            axis: *axis,
            area,
        });
        let (first_area, second_area) = area.cut(*axis, *ratio);
        path.push(false);
        first.collect_dividers(first_area, path, dividers);
        path.pop();
        path.push(true);
        second.collect_dividers(second_area, path, dividers);
        path.pop();
    }

    /// Moves the divider of the split at `path`; the ratio is kept within
    /// bounds so that no pane can be squeezed out of reach.
    pub fn set_ratio(&mut self, path: &[bool], new_ratio: u16) {
        let Layout::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return;
        };
        match path.split_first() {
            None => *ratio = new_ratio.clamp(MIN_RATIO, MAX_RATIO),
            Some((false, rest)) => first.set_ratio(rest, new_ratio),
            Some((true, rest)) => second.set_ratio(rest, new_ratio),
        }
    }

    /// The pane to go to from `from` in `direction`: the nearest one on that
    /// side that faces it, preferring the one aligned with its middle.
    pub fn neighbor(&self, from: SessionId, direction: Direction) -> Option<SessionId> {
        const EPSILON: f32 = 1e-4;
        let panes = self.panes(Rect::UNIT);
        let origin = panes.iter().find(|(id, _)| *id == from)?.1;
        let (center_x, center_y) = (
            origin.x + origin.width / 2.0,
            origin.y + origin.height / 2.0,
        );
        // For each candidate: how far it is on the travel axis, and how far
        // its span is from the origin's middle on the other axis.
        let score = |rect: &Rect| -> Option<(f32, f32)> {
            let overlaps = |start: f32, len: f32, other_start: f32, other_len: f32| {
                start < other_start + other_len - EPSILON && other_start < start + len - EPSILON
            };
            let off_middle = |start: f32, len: f32, middle: f32| {
                if middle < start {
                    start - middle
                } else if middle > start + len {
                    middle - (start + len)
                } else {
                    0.0
                }
            };
            let horizontal = matches!(direction, Direction::Left | Direction::Right);
            let faces = if horizontal {
                overlaps(rect.y, rect.height, origin.y, origin.height)
            } else {
                overlaps(rect.x, rect.width, origin.x, origin.width)
            };
            let distance = match direction {
                Direction::Left => origin.x - (rect.x + rect.width),
                Direction::Right => rect.x - (origin.x + origin.width),
                Direction::Up => origin.y - (rect.y + rect.height),
                Direction::Down => rect.y - (origin.y + origin.height),
            };
            let sideways = if horizontal {
                off_middle(rect.y, rect.height, center_y)
            } else {
                off_middle(rect.x, rect.width, center_x)
            };
            (faces && distance > -EPSILON).then_some((distance, sideways))
        };
        panes
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|(id, rect)| score(rect).map(|score| (score, *id)))
            .min_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: SessionId) -> Box<Layout> {
        Box::new(Layout::Pane(id))
    }

    /// 1 on the left; on the right, 2 above a row of 3 and 4.
    ///
    /// ```text
    /// +-----+-----------+
    /// |     |     2     |
    /// |  1  +-----+-----+
    /// |     |  3  |  4  |
    /// +-----+-----+-----+
    /// ```
    fn sample() -> Layout {
        let mut layout = Layout::Pane(1);
        assert!(layout.split(1, Axis::Horizontal, 2));
        assert!(layout.split(2, Axis::Vertical, 3));
        assert!(layout.split(3, Axis::Horizontal, 4));
        layout
    }

    #[test]
    fn splitting_builds_the_tree() {
        let layout = sample();
        assert_eq!(layout.sessions(), [1, 2, 3, 4]);
        assert!(layout.contains(4) && !layout.contains(5));
        let expected = Layout::Split {
            axis: Axis::Horizontal,
            ratio: 500,
            first: pane(1),
            second: Box::new(Layout::Split {
                axis: Axis::Vertical,
                ratio: 500,
                first: pane(2),
                second: Box::new(Layout::Split {
                    axis: Axis::Horizontal,
                    ratio: 500,
                    first: pane(3),
                    second: pane(4),
                }),
            }),
        };
        assert_eq!(layout, expected);
        // A session that is not on screen cannot be split.
        let mut unchanged = layout.clone();
        assert!(!unchanged.split(9, Axis::Vertical, 10));
        assert_eq!(unchanged, layout);
    }

    #[test]
    fn removing_collapses_and_replacing_swaps() {
        let layout = sample();
        // 3 goes: 4 takes the whole bottom right.
        let without_3 = layout.clone().remove(3).unwrap();
        assert_eq!(without_3.sessions(), [1, 2, 4]);
        // 1 goes: the right part takes everything.
        let without_1 = layout.clone().remove(1).unwrap();
        assert_eq!(without_1.sessions(), [2, 3, 4]);
        assert!(matches!(
            without_1,
            Layout::Split {
                axis: Axis::Vertical,
                ..
            }
        ));
        // Removing what is not there changes nothing; removing all leaves
        // nothing.
        assert_eq!(layout.clone().remove(9), Some(layout.clone()));
        assert_eq!(Layout::Pane(1).remove(1), None);
        assert_eq!(layout.clone().retain(&|id| id == 4), Some(Layout::Pane(4)));
        assert_eq!(layout.clone().retain(&|_| false), None);

        let mut replaced = layout;
        assert!(replaced.replace(2, 7));
        assert!(!replaced.replace(2, 8));
        assert_eq!(replaced.sessions(), [1, 7, 3, 4]);
    }

    #[test]
    fn geometry_follows_the_ratios() {
        let mut layout = sample();
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        let rect = |layout: &Layout, id: SessionId| {
            layout
                .panes(area)
                .into_iter()
                .find(|(pane, _)| *pane == id)
                .unwrap()
                .1
        };
        assert_eq!(
            rect(&layout, 1),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 600.0
            }
        );
        assert_eq!(
            rect(&layout, 2),
            Rect {
                x: 400.0,
                y: 0.0,
                width: 400.0,
                height: 300.0
            }
        );
        assert_eq!(
            rect(&layout, 4),
            Rect {
                x: 600.0,
                y: 300.0,
                width: 200.0,
                height: 300.0
            }
        );

        let dividers = layout.dividers(area);
        let summary: Vec<(&[bool], Axis)> = dividers
            .iter()
            .map(|divider| (divider.path.as_slice(), divider.axis))
            .collect();
        assert_eq!(
            summary,
            [
                (&[][..], Axis::Horizontal),
                (&[true][..], Axis::Vertical),
                (&[true, true][..], Axis::Horizontal),
            ]
        );
        assert_eq!(
            dividers[1].area,
            Rect {
                x: 400.0,
                y: 0.0,
                width: 400.0,
                height: 600.0
            }
        );

        // Dragging the root divider to a quarter, the inner one out of bounds.
        layout.set_ratio(&[], 250);
        layout.set_ratio(&[true, true], 990);
        layout.set_ratio(&[false, true], 300);
        assert_eq!(rect(&layout, 1).width, 200.0);
        assert_eq!(rect(&layout, 3).width, 540.0);
        assert_eq!(rect(&layout, 4).width, 60.0);
    }

    #[test]
    fn neighbors_by_direction() {
        use Direction::*;
        let layout = sample();
        let go = |from, direction| layout.neighbor(from, direction);
        assert_eq!(go(1, Right), Some(2));
        assert_eq!(go(1, Left), None);
        assert_eq!(go(1, Up), None);
        assert_eq!(go(2, Left), Some(1));
        assert_eq!(go(2, Down), Some(3));
        assert_eq!(go(3, Right), Some(4));
        assert_eq!(go(3, Left), Some(1));
        assert_eq!(go(3, Up), Some(2));
        assert_eq!(go(4, Up), Some(2));
        assert_eq!(go(4, Left), Some(3));
        assert_eq!(go(4, Right), None);
        assert_eq!(go(4, Down), None);
        assert_eq!(go(9, Left), None);
        assert_eq!(Layout::Pane(1).neighbor(1, Right), None);
    }

    #[test]
    fn saved_layouts_drop_the_sessions_that_are_gone() {
        let saved = SavedLayout {
            root: sample(),
            focused: 3,
        };
        let all = saved.clone().retain(&|_| true).unwrap();
        assert_eq!(all, saved);
        // The focused pane is gone: the first one left gets the keyboard.
        let without_3 = saved.clone().retain(&|id| id != 3).unwrap();
        assert_eq!(
            (without_3.root.sessions(), without_3.focused),
            (vec![1, 2, 4], 1)
        );
        let only_4 = saved.clone().retain(&|id| id == 4).unwrap();
        assert_eq!(
            only_4,
            SavedLayout {
                root: Layout::Pane(4),
                focused: 4
            }
        );
        assert_eq!(saved.retain(&|_| false), None);
    }

    #[test]
    fn layouts_serialize() {
        let layout = sample();
        let json = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), layout);
        let bytes = postcard::to_stdvec(&layout).unwrap();
        assert_eq!(postcard::from_bytes::<Layout>(&bytes).unwrap(), layout);
    }
}
