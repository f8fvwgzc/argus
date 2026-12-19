//! Lane graph for the Branches view.
//!
//! Ported from github.com/mikelgarciaurbina/adar src/renderer/src/components/graph/layout.ts, MIT, (c) 2026 Mikel Garcia
//! (`computeGraph`; the geometry constants come from the same project's `graph/geometry.ts`).
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//! and associated documentation files, to deal in the Software without restriction, subject to
//! the MIT licence conditions: the copyright notice above and this permission notice are kept.
//!
//! The algorithm, O(rows x lanes):
//! - `lanes[l]` holds the sha lane `l` is waiting for.
//! - A commit takes the first lane expecting it, else the first free slot (a branch tip).
//! - Other lanes expecting the same commit converge into it ("in" edges, top half of the row).
//! - The first parent continues in the commit's lane ("out" edge straight down).
//! - Each extra parent (a merge) reuses a lane already expecting it, or takes a free slot
//!   ("out" edges curving into that lane, bottom half of the row).
//! - Lanes never move sideways, so a line keeps its column and its colour (colour = lane index).
//!
//! WIP rows (dirty worktrees) are virtual: they are inserted above the commit they sit on and
//! never re-flow the commit layout. A WIP row takes its head commit's lane when that lane is free
//! between the two rows, else the first free lane, and joins the commit with a dashed edge.

use std::collections::{BTreeMap, HashMap};

use gpui::{Pixels, px};

use crate::api::projects::{Commit, Wip};

/// Width of one lane.
pub const LANE_WIDTH: Pixels = px(18.);
/// Height of one row.
pub const ROW_HEIGHT: Pixels = px(32.);
/// A commit is a ring of this radius.
pub const COMMIT_RADIUS: Pixels = px(5.5);
/// A merge is a filled dot of this radius.
pub const MERGE_RADIUS: Pixels = px(3.5);
/// HEAD and the selected commit get a halo of this radius.
pub const HALO_RADIUS: Pixels = px(11.);
/// Dash and gap of dashed (WIP) connectors.
pub const DASH: Pixels = px(4.);
/// Number of lane colours (`Palette::lanes`); lane `l` uses colour `l % LANE_COLORS`.
pub const LANE_COLORS: usize = 6;

/// How an edge crosses a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeKind {
    /// Straight through the row, top to bottom, in lane `from` (== `to`).
    Pass,
    /// From lane `from` at the top of the row into the commit (lane `to`) at the middle.
    In,
    /// From the commit (lane `from`) at the middle to lane `to` at the bottom of the row.
    Out,
}

/// One line segment inside a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub from: usize,
    pub to: usize,
    /// Index into `Palette::lanes`.
    pub color: usize,
    /// WIP connectors are dashed.
    pub dashed: bool,
}

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Index into the commits.
    Commit(usize),
    /// Index into the WIP list.
    Wip(usize),
}

/// Layout of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRow {
    pub kind: RowKind,
    /// Lane of the row's node.
    pub lane: usize,
    /// Index into `Palette::lanes`.
    pub color: usize,
    /// More than one parent (drawn as a filled dot).
    pub merge: bool,
    pub edges: Vec<Edge>,
    /// Lanes in use at this row (for the row's width).
    pub width: usize,
}

/// Colour index of a lane.
pub fn color_of(lane: usize) -> usize {
    lane % LANE_COLORS
}

/// The first free slot, growing the lane list when every slot is taken.
fn first_free(lanes: &mut Vec<Option<String>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(free) => free,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

fn width_of(lane: usize, edges: &[Edge]) -> usize {
    edges.iter().map(|e| e.from.max(e.to)).fold(lane, usize::max) + 1
}

/// Lays out `commits` (topological order, newest first).
pub fn compute_graph(commits: &[Commit]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for (ix, commit) in commits.iter().enumerate() {
        let sha = commit.sha.as_str();
        let expecting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, waiting)| waiting.as_deref() == Some(sha))
            .map(|(lane, _)| lane)
            .collect();
        let lane = match expecting.first() {
            Some(lane) => *lane,
            None => first_free(&mut lanes),
        };
        let mut edges = Vec::new();
        for &from in &expecting {
            edges.push(Edge {
                kind: EdgeKind::In,
                from,
                to: lane,
                color: color_of(from),
                dashed: false,
            });
            lanes[from] = None;
        }
        for (other, waiting) in lanes.iter().enumerate() {
            if waiting.is_some() && other != lane {
                edges.push(Edge {
                    kind: EdgeKind::Pass,
                    from: other,
                    to: other,
                    color: color_of(other),
                    dashed: false,
                });
            }
        }

        let mut parents: Vec<&str> = Vec::with_capacity(commit.parents.len());
        for parent in &commit.parents {
            if !parent.is_empty() && !parents.contains(&parent.as_str()) {
                parents.push(parent);
            }
        }
        if let Some(first) = parents.first() {
            lanes[lane] = Some((*first).to_string());
            edges.push(Edge {
                kind: EdgeKind::Out,
                from: lane,
                to: lane,
                color: color_of(lane),
                dashed: false,
            });
        }
        for parent in parents.iter().skip(1) {
            let target = match lanes.iter().position(|w| w.as_deref() == Some(*parent)) {
                Some(target) => target,
                None => {
                    let free = first_free(&mut lanes);
                    lanes[free] = Some((*parent).to_string());
                    free
                }
            };
            edges.push(Edge {
                kind: EdgeKind::Out,
                from: lane,
                to: target,
                color: color_of(target),
                dashed: false,
            });
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        rows.push(GraphRow {
            kind: RowKind::Commit(ix),
            lane,
            color: color_of(lane),
            merge: parents.len() > 1,
            width: width_of(lane, &edges),
            edges,
        });
    }
    rows
}

/// Lanes that continue below `row` (bottom ends of its pass and out edges), with colour and
/// dash, in lane order, each lane once.
fn bottom_lanes(row: &GraphRow) -> Vec<(usize, usize, bool)> {
    let mut out: Vec<(usize, usize, bool)> = Vec::new();
    for edge in &row.edges {
        if matches!(edge.kind, EdgeKind::Pass | EdgeKind::Out) && !out.iter().any(|(l, _, _)| *l == edge.to) {
            out.push((edge.to, edge.color, edge.dashed));
        }
    }
    out.sort_by_key(|(lane, _, _)| *lane);
    out
}

/// Lays out `commits` plus one virtual WIP row per dirty worktree, placed right above the
/// commit its worktree's HEAD points at (WIP rows whose head is not in `commits` go on top,
/// unconnected).
pub fn compute_graph_with_wip(commits: &[Commit], wip: &[Wip]) -> Vec<GraphRow> {
    let mut rows = compute_graph(commits);
    if wip.is_empty() {
        return rows;
    }
    let index: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(ix, commit)| (commit.sha.as_str(), ix))
        .collect();
    // Boundary (the commit row a WIP row sits above) -> (target commit row, WIP index).
    let mut groups: BTreeMap<usize, Vec<(Option<usize>, usize)>> = BTreeMap::new();
    for (wip_ix, item) in wip.iter().enumerate() {
        let target = index.get(item.head.as_str()).copied();
        groups.entry(target.unwrap_or(0)).or_default().push((target, wip_ix));
    }
    for group in groups.values_mut() {
        // Unconnected rows first, then by worktree path, so the order is stable.
        group.sort_by(|a, b| {
            a.0.is_some()
                .cmp(&b.0.is_some())
                .then_with(|| wip[a.1].worktree.cmp(&wip[b.1].worktree))
        });
    }

    let mut out = Vec::with_capacity(rows.len() + wip.len());
    let mut inserted: BTreeMap<usize, Vec<GraphRow>> = BTreeMap::new();
    for (&boundary, group) in &groups {
        let mut through = if boundary == 0 {
            Vec::new()
        } else {
            bottom_lanes(&rows[boundary - 1])
        };
        let mut joins: Vec<(usize, usize)> = Vec::new();
        let mut virtual_rows = Vec::new();
        for &(target, wip_ix) in group {
            let head_lane = target.map(|t| rows[t].lane);
            let taken = |lane: usize, through: &[(usize, usize, bool)]| through.iter().any(|(l, _, _)| *l == lane);
            let lane = match head_lane {
                Some(lane) if !taken(lane, &through) => lane,
                _ => (0..).find(|l| !taken(*l, &through)).unwrap_or(0),
            };
            let mut edges: Vec<Edge> = through
                .iter()
                .map(|&(l, color, dashed)| Edge {
                    kind: EdgeKind::Pass,
                    from: l,
                    to: l,
                    color,
                    dashed,
                })
                .collect();
            if let Some(head_lane) = head_lane {
                edges.push(Edge {
                    kind: EdgeKind::Out,
                    from: lane,
                    to: lane,
                    color: color_of(lane),
                    dashed: true,
                });
                through.push((lane, color_of(lane), true));
                through.sort_by_key(|(l, _, _)| *l);
                joins.push((lane, head_lane));
            }
            virtual_rows.push(GraphRow {
                kind: RowKind::Wip(wip_ix),
                lane,
                color: color_of(lane),
                merge: false,
                width: width_of(lane, &edges),
                edges,
            });
        }
        if let Some(row) = rows.get_mut(boundary) {
            for (from, to) in joins {
                row.edges.push(Edge {
                    kind: EdgeKind::In,
                    from,
                    to,
                    color: color_of(from),
                    dashed: true,
                });
            }
            row.width = width_of(row.lane, &row.edges);
        }
        inserted.insert(boundary, virtual_rows);
    }
    for (ix, row) in rows.into_iter().enumerate() {
        if let Some(virtual_rows) = inserted.remove(&ix) {
            out.extend(virtual_rows);
        }
        out.push(row);
    }
    // WIP rows when there are no commits at all.
    for (_, virtual_rows) in inserted {
        out.extend(virtual_rows);
    }
    out
}

/// Widest row, in lanes (at least 1).
pub fn max_width(rows: &[GraphRow]) -> usize {
    rows.iter().map(|r| r.width).max().unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str, parents: &[&str]) -> Commit {
        Commit {
            sha: sha.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        }
    }

    fn edge(kind: EdgeKind, from: usize, to: usize) -> Edge {
        Edge {
            kind,
            from,
            to,
            color: color_of(if kind == EdgeKind::Out { to } else { from }),
            dashed: false,
        }
    }

    fn dashed(kind: EdgeKind, from: usize, to: usize) -> Edge {
        Edge {
            dashed: true,
            color: color_of(from),
            ..edge(kind, from, to)
        }
    }

    fn wip(worktree: &str, head: &str) -> Wip {
        Wip {
            worktree: worktree.into(),
            head: head.into(),
            dirty: 2,
            ..Default::default()
        }
    }

    #[test]
    fn linear_history_stays_in_lane_zero() {
        let rows = compute_graph(&[commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])]);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.lane == 0 && r.width == 1 && !r.merge));
        assert_eq!(rows[0].edges, vec![edge(EdgeKind::Out, 0, 0)]);
        assert_eq!(rows[1].edges, vec![edge(EdgeKind::In, 0, 0), edge(EdgeKind::Out, 0, 0)]);
        assert_eq!(rows[2].edges, vec![edge(EdgeKind::In, 0, 0)]);
        assert_eq!(rows[2].kind, RowKind::Commit(2));
    }

    #[test]
    fn a_merge_opens_a_lane_that_converges_at_the_base() {
        // m merges b into a line that continues at a; b branched off a.
        let rows = compute_graph(&[commit("m", &["a", "b"]), commit("b", &["a"]), commit("a", &[])]);
        assert!(rows[0].merge);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(
            rows[0].edges,
            vec![edge(EdgeKind::Out, 0, 0), edge(EdgeKind::Out, 0, 1)]
        );
        assert_eq!(rows[0].width, 2);
        // b sits in the lane the merge opened, a's lane passes by.
        assert_eq!(rows[1].lane, 1);
        assert_eq!(
            rows[1].edges,
            vec![
                edge(EdgeKind::In, 1, 1),
                edge(EdgeKind::Pass, 0, 0),
                edge(EdgeKind::Out, 1, 1)
            ]
        );
        // a: both lanes converge into lane 0.
        assert_eq!(rows[2].lane, 0);
        assert_eq!(rows[2].edges, vec![edge(EdgeKind::In, 0, 0), edge(EdgeKind::In, 1, 0)]);
        assert_eq!(rows[2].width, 2);
    }

    #[test]
    fn two_branch_tips_take_their_own_lanes() {
        let rows = compute_graph(&[commit("t1", &["x"]), commit("t2", &["x"]), commit("x", &[])]);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[0].edges, vec![edge(EdgeKind::Out, 0, 0)]);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(
            rows[1].edges,
            vec![edge(EdgeKind::Pass, 0, 0), edge(EdgeKind::Out, 1, 1)]
        );
        assert_eq!(rows[2].lane, 0);
        assert_eq!(rows[2].edges, vec![edge(EdgeKind::In, 0, 0), edge(EdgeKind::In, 1, 0)]);
        assert_eq!(rows[1].color, 1);
    }

    #[test]
    fn lanes_never_move_sideways_and_free_slots_are_reused() {
        let rows = compute_graph(&[
            commit("t1", &["x"]),
            commit("t2", &["y"]),
            commit("x", &[]),
            commit("y", &["z"]),
            commit("t3", &["z"]),
            commit("z", &[]),
        ]);
        let lanes: Vec<usize> = rows.iter().map(|r| r.lane).collect();
        // y keeps lane 1 although lane 0 is free after x; t3 reuses the freed lane 0.
        assert_eq!(lanes, vec![0, 1, 0, 1, 0, 0]);
        assert_eq!(rows[5].edges, vec![edge(EdgeKind::In, 0, 0), edge(EdgeKind::In, 1, 0)]);
    }

    #[test]
    fn a_merge_parent_already_expected_reuses_that_lane() {
        // t2 waits for b in lane 1; the merge m (lane 0) joins lane 1 instead of opening lane 2.
        let rows = compute_graph(&[
            commit("t2", &["b"]),
            commit("m", &["a", "b"]),
            commit("b", &["a"]),
            commit("a", &[]),
        ]);
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(
            rows[1].edges[1..],
            [edge(EdgeKind::Out, 1, 1), edge(EdgeKind::Out, 1, 0)]
        );
        assert_eq!(rows[1].width, 2);
        assert_eq!(rows[2].lane, 0);
    }

    #[test]
    fn wip_rows_sit_above_their_head_without_reflowing_commits() {
        let commits = [commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        let plain = compute_graph(&commits);
        let rows = compute_graph_with_wip(&commits, &[wip("/wt/head", "c"), wip("/wt/old", "b")]);
        assert_eq!(rows.len(), 5);
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                RowKind::Wip(0),
                RowKind::Commit(0),
                RowKind::Wip(1),
                RowKind::Commit(1),
                RowKind::Commit(2)
            ]
        );
        // On HEAD: lane 0 is free above c, so the WIP row takes it.
        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[0].edges, vec![dashed(EdgeKind::Out, 0, 0)]);
        assert_eq!(
            rows[1].edges,
            vec![edge(EdgeKind::Out, 0, 0), dashed(EdgeKind::In, 0, 0)]
        );
        // Above b lane 0 is busy (c -> b), so the WIP row opens lane 1 and joins b with a curve.
        assert_eq!(rows[2].lane, 1);
        assert_eq!(
            rows[2].edges,
            vec![edge(EdgeKind::Pass, 0, 0), dashed(EdgeKind::Out, 1, 1)]
        );
        assert_eq!(rows[3].edges.last(), Some(&dashed(EdgeKind::In, 1, 0)));
        assert_eq!(rows[3].width, 2);
        // Commit nodes keep their lanes.
        let commit_lanes: Vec<usize> = rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::Commit(_)))
            .map(|r| r.lane)
            .collect();
        assert_eq!(commit_lanes, plain.iter().map(|r| r.lane).collect::<Vec<_>>());
    }

    #[test]
    fn two_wip_rows_on_one_commit_stack_and_unknown_heads_go_on_top() {
        let commits = [commit("b", &["a"]), commit("a", &[])];
        let rows = compute_graph_with_wip(&commits, &[wip("/wt/x", "b"), wip("/wt/y", "b"), wip("/wt/z", "gone")]);
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                RowKind::Wip(2),
                RowKind::Wip(0),
                RowKind::Wip(1),
                RowKind::Commit(0),
                RowKind::Commit(1)
            ]
        );
        // Unknown head: no connector.
        assert!(rows[0].edges.is_empty());
        assert_eq!(rows[1].lane, 0);
        // The second WIP row passes the first one's dashed lane and takes lane 1.
        assert_eq!(rows[2].lane, 1);
        assert_eq!(
            rows[2].edges,
            vec![dashed(EdgeKind::Pass, 0, 0), dashed(EdgeKind::Out, 1, 1)]
        );
        let joins: Vec<&Edge> = rows[3].edges.iter().filter(|e| e.dashed).collect();
        assert_eq!(joins, vec![&dashed(EdgeKind::In, 0, 0), &dashed(EdgeKind::In, 1, 0)]);
        assert_eq!(max_width(&rows), 2);
    }

    #[test]
    fn an_empty_history_gives_no_rows() {
        assert!(compute_graph(&[]).is_empty());
        assert_eq!(max_width(&[]), 1);
        let rows = compute_graph_with_wip(&[], &[wip("/wt", "x")]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, RowKind::Wip(0));
    }
}
