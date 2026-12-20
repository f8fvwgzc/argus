//! Where the rectangles of a flame graph go. The root is on top.

use crate::profile::Profile;
use serde::Serialize;

/// Narrowest rectangle that is placed, in the unit of the width (pixels).
const NARROWEST: f64 = 0.5;

/// One rectangle: a function under the calls that led to it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rect {
    /// Index in [`Profile::frames`]. The lines of one function share a rectangle; this is its first frame.
    pub frame: u32,
    /// Index of the caller in the list. The root is its own parent.
    pub parent: u32,
    /// Row, from 0 at the top.
    pub depth: u32,
    pub x: f64,
    pub width: f64,
    pub own: f64,
    pub total: f64,
    /// Callees that are too narrow to place. They and all below them are left out.
    pub left_out: u32,
}

/// The rectangles of a picture `width` wide, callers first. Callees stand in the
/// order of their names, so the same code gives the same picture. The rest of a
/// caller's width, on the right, is its own weight and what was left out.
pub fn layout(profile: &Profile, width: f64) -> Vec<Rect> {
    let total = profile.total();
    if !width.is_finite() || width <= 0.0 || total <= 0.0 {
        return Vec::new();
    }
    // Frames that are one function get one rank; ranks order as the names do.
    let mut order: Vec<u32> = (0..profile.frames.len() as u32).collect();
    let function = |i: &u32| profile.frames[*i as usize].function();
    order.sort_by(|a, b| function(a).cmp(&function(b)).then(a.cmp(b)));
    let mut rank = vec![0u32; order.len()];
    for pair in order.windows(2) {
        let same = function(&pair[0]) == function(&pair[1]);
        rank[pair[1] as usize] = rank[pair[0] as usize] + u32::from(!same);
    }

    let mut callees: Vec<Vec<u32>> = vec![Vec::new(); profile.nodes.len()];
    for (i, node) in profile.nodes.iter().enumerate().skip(1) {
        callees[node.parent as usize].push(i as u32);
    }
    let node = |i: u32| &profile.nodes[i as usize];
    let scale = width / total;
    let mut out = vec![Rect {
        frame: node(0).frame,
        parent: 0,
        depth: 0,
        x: 0.0,
        width,
        own: node(0).own,
        total,
        left_out: 0,
    }];
    // A rectangle that still needs its callees, and the calls it stands for.
    let mut waiting: Vec<(u32, Vec<u32>)> = vec![(0, vec![0])];
    while let Some((at, calls)) = waiting.pop() {
        let mut below: Vec<u32> = calls
            .iter()
            .flat_map(|c| std::mem::take(&mut callees[*c as usize]))
            .collect();
        below.sort_by_key(|c| (rank[node(*c).frame as usize], *c));
        let (mut x, depth) = (out[at as usize].x, out[at as usize].depth + 1);
        for same in below.chunk_by(|a, b| rank[node(*a).frame as usize] == rank[node(*b).frame as usize]) {
            let total: f64 = same.iter().map(|c| node(*c).total).sum();
            let wide = total * scale;
            if wide < NARROWEST {
                out[at as usize].left_out += 1;
                continue;
            }
            waiting.push((out.len() as u32, same.to_vec()));
            out.push(Rect {
                frame: node(same[0]).frame,
                parent: at,
                depth,
                x,
                width: wide,
                own: same.iter().map(|c| node(*c).own).sum(),
                total,
                left_out: 0,
            });
            x += wide;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read;

    fn rows(text: &str, width: f64) -> Vec<(String, u32, f64, f64, u32)> {
        let p = read(text.as_bytes()).unwrap();
        let mut rows: Vec<_> = layout(&p, width)
            .iter()
            .map(|r| {
                (
                    p.frames[r.frame as usize].name.clone(),
                    r.depth,
                    r.x,
                    r.width,
                    r.left_out,
                )
            })
            .collect();
        rows.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        rows
    }

    #[test]
    fn callees_stand_in_the_order_of_their_names() {
        let expected = [
            ("(all)", 0, 0.0, 100.0, 0),
            ("main", 1, 0.0, 100.0, 0),
            ("load", 2, 0.0, 30.0, 0),
            ("save", 2, 30.0, 50.0, 0),
        ]
        .map(|(n, d, x, w, l)| (n.to_string(), d, x, w, l));
        assert_eq!(rows("main;save 5\nmain;load 3\nmain 2\n", 100.0), expected);
        assert_eq!(rows("main 2\nmain;load 3\nmain;save 5\n", 100.0), expected);
    }

    #[test]
    fn the_lines_of_one_function_share_a_rectangle() {
        let text = "main (a.py:1);f (a.py:7);g (a.py:20) 1\nmain (a.py:2);f (a.py:8);g (a.py:20) 2\nmain (a.py:2);f (b.py:8) 1\n";
        let found = rows(text, 4.0);
        let names: Vec<(&str, u32, f64)> = found.iter().map(|r| (r.0.as_str(), r.1, r.3)).collect();
        assert_eq!(
            names,
            [
                ("(all)", 0, 4.0),
                ("main", 1, 4.0),
                ("f", 2, 3.0),
                ("f", 2, 1.0),
                ("g", 3, 3.0)
            ]
        );
    }

    #[test]
    fn narrow_rectangles_are_counted_and_not_placed() {
        let found = rows("main;a 996\nmain;b;deep 2\nmain;c 1\nmain;d 1\n", 250.0);
        assert_eq!(
            found.iter().map(|r| (r.0.as_str(), r.4)).collect::<Vec<_>>(),
            [("(all)", 0), ("main", 2), ("a", 0), ("b", 0), ("deep", 0)]
        );
    }

    #[test]
    fn a_callee_never_reaches_out_of_its_caller() {
        let text: String = (0..400u32)
            .map(|i| format!("r;f{};g{};h{} {}\n", i % 7, i % 31, i, 1 + i * i % 97))
            .collect();
        let p = read(text.as_bytes()).unwrap();
        let rects = layout(&p, 1100.0);
        assert!(rects.len() > 100);
        for r in &rects[1..] {
            let caller = &rects[r.parent as usize];
            assert_eq!(caller.depth + 1, r.depth);
            assert!(r.width >= NARROWEST && r.x >= caller.x - 1e-6);
            assert!(r.x + r.width <= caller.x + caller.width + 1e-6);
        }
    }

    #[test]
    fn a_width_that_is_none_gives_nothing() {
        let p = read(b"main 1").unwrap();
        for width in [0.0, -4.0, f64::NAN, f64::INFINITY] {
            assert!(layout(&p, width).is_empty());
        }
    }
}
