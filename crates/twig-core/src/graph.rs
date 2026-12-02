//! Lanes for the commit graph beside the commit list.
//!
//! Commits arrive one row at a time, children before parents. Each lane waits
//! for one commit. A commit takes the lane that waits for it, then that lane
//! waits for the commit's first parent. Other parents get a lane of their own,
//! or join the lane that already waits for them. Lanes keep their column, so a
//! line that passes a row is straight; a freed column is reused by the next
//! new lane.

use gix::ObjectId;

/// The part of a row a line is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// From the top edge of the row to its middle, where the dot is.
    Top,
    /// From the middle of the row to its bottom edge.
    Bottom,
}

/// One line in a row, from lane `from` to lane `to` across one half of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub from: u16,
    pub to: u16,
    pub half: Half,
    /// A colour number. The UI picks a colour from its palette with it.
    pub color: u16,
}

/// What to draw in the graph column of one row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphRow {
    /// The lane of this row's commit dot.
    pub node: u16,
    pub color: u16,
    /// The commit has more than one parent.
    pub merge: bool,
    pub lines: Vec<Line>,
    /// One more than the highest lane used in this row.
    pub width: u16,
}

#[derive(Debug, Clone, Copy)]
struct Lane {
    /// The commit this lane leads to.
    waits_for: ObjectId,
    color: u16,
}

/// Lays out rows one at a time. Keep one per walk.
#[derive(Debug, Default)]
pub struct Graph {
    lanes: Vec<Option<Lane>>,
    next_color: u16,
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    /// The row for commit `id`. Call it for each commit in walk order, with
    /// the parents in the commit's own order.
    pub fn row(&mut self, id: ObjectId, parents: &[ObjectId]) -> GraphRow {
        let mut lines = Vec::new();

        // Top half: every lane that waits for this commit bends into the dot,
        // and the others pass straight down.
        let mut node = None;
        for (ix, lane) in self.lanes.iter().enumerate() {
            let Some(lane) = lane else { continue };
            let ix = ix as u16;
            if lane.waits_for == id {
                let to = *node.get_or_insert(ix);
                lines.push(Line {
                    from: ix,
                    to,
                    half: Half::Top,
                    color: lane.color,
                });
            } else {
                lines.push(Line {
                    from: ix,
                    to: ix,
                    half: Half::Top,
                    color: lane.color,
                });
            }
        }
        let node = match node {
            Some(node) => node,
            // A branch tip: nothing above leads here.
            None => {
                let color = self.new_color();
                self.take_free_lane(Lane {
                    waits_for: id,
                    color,
                })
            }
        };
        let color = self.lanes[node as usize].map_or(0, |l| l.color);
        for lane in &mut self.lanes {
            if lane.is_some_and(|l| l.waits_for == id) {
                *lane = None;
            }
        }

        // Bottom half: the dot's lane goes on to the first parent, and each
        // other parent gets a line to the lane that waits for it.
        if let Some(&first) = parents.first() {
            self.lanes[node as usize] = Some(Lane {
                waits_for: first,
                color,
            });
        }
        let mut merge_lines = Vec::new();
        for &parent in parents.iter().skip(1) {
            let existing = self
                .lanes
                .iter()
                .position(|l| l.is_some_and(|l| l.waits_for == parent));
            let ix = match existing {
                Some(ix) => ix as u16,
                None => {
                    let color = self.new_color();
                    self.take_free_lane(Lane {
                        waits_for: parent,
                        color,
                    })
                }
            };
            let lane_color = self.lanes[ix as usize].map_or(color, |l| l.color);
            merge_lines.push((ix, lane_color, existing.is_some()));
        }
        let new_lanes: Vec<u16> = merge_lines.iter().filter(|m| !m.2).map(|m| m.0).collect();
        for (ix, lane) in self.lanes.iter().enumerate() {
            let Some(lane) = lane else { continue };
            let ix = ix as u16;
            // A lane opened for a parent starts at the dot, not above it.
            if !new_lanes.contains(&ix) {
                lines.push(Line {
                    from: ix,
                    to: ix,
                    half: Half::Bottom,
                    color: lane.color,
                });
            }
        }
        for (ix, lane_color, _) in merge_lines {
            if ix != node {
                lines.push(Line {
                    from: node,
                    to: ix,
                    half: Half::Bottom,
                    color: lane_color,
                });
            }
        }

        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        let width = lines
            .iter()
            .map(|l| l.from.max(l.to))
            .chain([node])
            .max()
            .unwrap_or(0)
            + 1;
        GraphRow {
            node,
            color,
            merge: parents.len() > 1,
            lines,
            width,
        }
    }

    fn new_color(&mut self) -> u16 {
        let color = self.next_color;
        self.next_color = self.next_color.wrapping_add(1);
        color
    }

    fn take_free_lane(&mut self, lane: Lane) -> u16 {
        match self.lanes.iter().position(Option::is_none) {
            Some(ix) => {
                self.lanes[ix] = Some(lane);
                ix as u16
            }
            None => {
                self.lanes.push(Some(lane));
                (self.lanes.len() - 1) as u16
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> ObjectId {
        ObjectId::from_bytes_or_panic(&[n; 20])
    }

    fn straight(row: &GraphRow, lane: u16, half: Half) -> bool {
        row.lines
            .iter()
            .any(|l| l.from == lane && l.to == lane && l.half == half)
    }

    #[test]
    fn a_straight_line_stays_in_lane_zero() {
        let mut graph = Graph::new();
        let a = graph.row(id(3), &[id(2)]);
        let b = graph.row(id(2), &[id(1)]);
        let c = graph.row(id(1), &[]);
        assert_eq!((a.node, b.node, c.node), (0, 0, 0));
        // The tip has no line above its dot; the root has none below.
        assert!(!straight(&a, 0, Half::Top) && straight(&a, 0, Half::Bottom));
        assert!(straight(&b, 0, Half::Top) && straight(&b, 0, Half::Bottom));
        assert!(straight(&c, 0, Half::Top) && !straight(&c, 0, Half::Bottom));
        assert_eq!(c.width, 1);
    }

    #[test]
    fn a_merge_opens_a_lane_that_closes_at_the_fork() {
        // 5 merges 4 (main) and 3 (feature); 4 and 3 both come from 2.
        let mut graph = Graph::new();
        let merge = graph.row(id(5), &[id(4), id(3)]);
        assert!(merge.merge);
        assert_eq!(merge.node, 0);
        assert!(merge.lines.contains(&Line {
            from: 0,
            to: 1,
            half: Half::Bottom,
            color: 1
        }));
        // The new lane starts at the dot, so it has no straight bottom line.
        assert!(!straight(&merge, 1, Half::Bottom));

        let main = graph.row(id(4), &[id(2)]);
        assert_eq!(main.node, 0);
        assert!(straight(&main, 1, Half::Top) && straight(&main, 1, Half::Bottom));

        let feature = graph.row(id(3), &[id(2)]);
        assert_eq!(feature.node, 1);
        assert_eq!(feature.color, 1);

        // Both lanes wait for 2, so both bend into its dot and lane 1 closes.
        let fork = graph.row(id(2), &[id(1)]);
        assert_eq!(fork.node, 0);
        assert!(fork.lines.contains(&Line {
            from: 1,
            to: 0,
            half: Half::Top,
            color: 1
        }));
        assert!(!straight(&fork, 1, Half::Bottom));
        let root = graph.row(id(1), &[]);
        assert_eq!(root.width, 1);
    }

    #[test]
    fn two_tips_get_two_lanes_and_a_freed_lane_is_reused() {
        let mut graph = Graph::new();
        let main = graph.row(id(9), &[id(1)]);
        let other = graph.row(id(8), &[id(1)]);
        assert_eq!((main.node, other.node), (0, 1));
        assert_ne!(main.color, other.color);
        let base = graph.row(id(1), &[]);
        assert_eq!(base.node, 0);
        // Both lanes ended at 1, so a new tip takes lane 0 again.
        let next = graph.row(id(7), &[]);
        assert_eq!(next.node, 0);
    }

    #[test]
    fn a_merge_into_a_waiting_lane_joins_it() {
        // 9 and 8 are tips; 9 merges 8's parent 7 as its second parent.
        let mut graph = Graph::new();
        graph.row(id(8), &[id(7)]);
        let merge = graph.row(id(9), &[id(6), id(7)]);
        assert_eq!(merge.node, 1);
        // Joins lane 0, which already waits for 7, instead of opening a lane.
        assert!(
            merge
                .lines
                .iter()
                .any(|l| l.from == 1 && l.to == 0 && l.half == Half::Bottom)
        );
        assert_eq!(merge.width, 2);
    }
}
