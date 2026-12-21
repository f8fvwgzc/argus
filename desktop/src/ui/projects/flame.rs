//! The layout of a flame graph: what stands where, as numbers. Painting and clicking are in `profiles.rs`.
//!
//! - [`Tree`] is made once from the calls of a profile, off the main thread.
//! - [`layout`] places what is wide enough to see, for one width and one call that fills it. Its work
//!   follows the width of the page and not the size of the profile, so 50,000 calls cost what 2,000 do.
//! - The root is on top. Callees stand in the order of their names, so the same code gives the same
//!   picture; what is left of a caller's width, at its right, is its own time.

use std::ops::Range;

use gpui::SharedString;

use crate::api::profiles::{Calls, Function};

/// Narrower calls are put together, in pixels: two can still be told from each other and pointed at.
pub const NARROWEST: f32 = 2.;

/// Whose code a function is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// The project's.
    Own,
    Library,
    /// The profile does not say enough to tell.
    Unknown,
}

impl Whose {
    /// A word of a newer daemon is not taken for the project's own code.
    fn parse(word: &str) -> Self {
        match word {
            "own" => Self::Own,
            "library" => Self::Library,
            _ => Self::Unknown,
        }
    }

    /// In the legend and for the pointer, so that the colour is not the only sign.
    pub fn words(self) -> &'static str {
        match self {
            Self::Own => "Code of this project",
            Self::Library => "Library or system",
            Self::Unknown => "The profile does not say whose code it is",
        }
    }
}

/// A function as it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    pub name: SharedString,
    pub whose: Whose,
    /// In the project's folder; empty when the profile does not say.
    pub path: SharedString,
    pub line: i64,
}

impl From<&Function> for Drawn {
    fn from(function: &Function) -> Self {
        Self {
            // A text that is painted has one line.
            name: function.name.replace(['\n', '\r'], " ").into(),
            whose: Whose::parse(&function.place),
            path: function.path.clone().unwrap_or_default().into(),
            line: function.line.unwrap_or_default(),
        }
    }
}

/// A call: a function under the calls that led to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub function: u32,
    /// The root is its own caller.
    pub caller: u32,
    pub depth: u32,
    /// Its own weight, and that with all it calls.
    pub own: f64,
    pub total: f64,
    /// Calls below it, itself counted.
    size: u32,
    /// Where its callees stand in [`Tree::callees`].
    callees: (u32, u32),
}

/// The calls of a profile, ready to be placed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tree {
    pub functions: Vec<Drawn>,
    /// Callers first; the first one is the root.
    pub calls: Vec<Call>,
    callees: Vec<u32>,
}

impl Tree {
    /// Nothing, when the calls do not fit together: a caller that comes later, a function that is not
    /// listed, a weight below zero.
    pub fn new(answer: &Calls) -> Option<Self> {
        let functions: Vec<Drawn> = answer.functions.iter().map(Drawn::from).collect();
        let mut calls: Vec<Call> = Vec::with_capacity(answer.calls.len());
        for (ix, &(function, caller, own)) in answer.calls.iter().enumerate() {
            let known = (caller as usize) < ix || ix == 0 && caller == 0;
            if !known || function as usize >= functions.len() || !(own >= 0. && own.is_finite()) {
                return None;
            }
            calls.push(Call {
                function,
                caller,
                depth: calls.get(caller as usize).map_or(0, |c| c.depth + 1),
                own,
                total: own,
                size: 1,
                callees: (0, 0),
            });
        }
        for ix in (1..calls.len()).rev() {
            let (total, size) = (calls[ix].total, calls[ix].size);
            let caller = &mut calls[answer.calls[ix].1 as usize];
            caller.total += total;
            caller.size += size;
        }
        let mut callees: Vec<u32> = (1..calls.len() as u32).collect();
        callees.sort_by(|a, b| {
            let (one, other) = (&calls[*a as usize], &calls[*b as usize]);
            let name = |call: &Call| &functions[call.function as usize].name;
            let by_name = || name(one).cmp(name(other)).then(a.cmp(b));
            one.caller.cmp(&other.caller).then_with(by_name)
        });
        for (at, ix) in callees.iter().enumerate() {
            let caller = &mut calls[answer.calls[*ix as usize].1 as usize];
            if caller.callees.0 == caller.callees.1 {
                caller.callees = (at as u32, at as u32);
            }
            caller.callees.1 += 1;
        }
        (!calls.is_empty() && calls[0].total > 0.).then_some(Self {
            functions,
            calls,
            callees,
        })
    }

    pub fn call(&self, ix: u32) -> &Call {
        &self.calls[ix as usize]
    }

    pub fn function(&self, ix: u32) -> &Drawn {
        &self.functions[self.call(ix).function as usize]
    }

    /// The weight of the whole profile.
    pub fn total(&self) -> f64 {
        self.calls.first().map_or(0., |root| root.total)
    }

    fn below(&self, ix: u32) -> &[u32] {
        let (from, to) = self.call(ix).callees;
        &self.callees[from as usize..to as usize]
    }

    /// The way from the root to a call, both with it.
    pub fn way(&self, ix: u32) -> Vec<u32> {
        let mut way = vec![ix];
        let mut at = ix;
        while at != 0 {
            at = self.call(at).caller;
            way.push(at);
        }
        way.reverse();
        way
    }
}

/// What a box stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    Call(u32),
    /// Callees of `caller` that are too narrow on their own.
    Small {
        caller: u32,
        callees: u32,
        total: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub what: What,
    pub x: f32,
    pub width: f32,
}

/// What is drawn for one width and one call that fills it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    /// The boxes of each depth, from left to right.
    pub rows: Vec<Vec<Frame>>,
    /// The call that fills the width. Its callers stand over it, as wide.
    pub zoom: u32,
    /// Calls below it that have no box of their own.
    pub small: u32,
}

impl Picture {
    /// The box at `x` in a row.
    pub fn at(&self, row: usize, x: f32) -> Option<&Frame> {
        let row = self.rows.get(row)?;
        let after = row.partition_point(|b| b.x <= x);
        row[..after].last().filter(|b| x < b.x + b.width)
    }

    /// The boxes of a row between two places, for painting only what is seen.
    pub fn between(&self, row: usize, x: Range<f32>) -> &[Frame] {
        let row = &self.rows[row];
        let from = row.partition_point(|b| b.x + b.width <= x.start);
        let to = row.partition_point(|b| b.x < x.end);
        &row[from..to.max(from)]
    }
}

/// Places the calls around `zoom` on a picture `width` wide.
pub fn layout(tree: &Tree, zoom: u32, width: f32) -> Picture {
    let total = tree.calls.get(zoom as usize).map_or(0., |c| c.total);
    if total <= 0. || !(width.is_finite() && width > 0.) {
        return Picture::default();
    }
    let whole = |ix: u32| Frame {
        what: What::Call(ix),
        x: 0.,
        width,
    };
    let mut rows: Vec<Vec<Frame>> = tree.way(zoom).into_iter().map(|ix| vec![whole(ix)]).collect();
    let mut small = 0;
    let scale = f64::from(width) / total;
    loop {
        let mut row: Vec<Frame> = Vec::new();
        for over in rows.last().expect("there is the call itself") {
            let What::Call(caller) = over.what else { continue };
            let mut x = over.x;
            let (mut callees, mut rest) = (0, 0.);
            for &callee in tree.below(caller) {
                let call = tree.call(callee);
                let wide = (call.total * scale) as f32;
                if wide < NARROWEST {
                    callees += 1;
                    rest += call.total;
                    small += call.size;
                    continue;
                }
                row.push(Frame {
                    what: What::Call(callee),
                    x,
                    width: wide,
                });
                x += wide;
            }
            let wide = (rest * scale) as f32;
            if wide >= NARROWEST {
                row.push(Frame {
                    what: What::Small {
                        caller,
                        callees,
                        total: rest,
                    },
                    x,
                    width: wide,
                });
            }
        }
        if row.is_empty() {
            return Picture { rows, zoom, small };
        }
        rows.push(row);
    }
}

/// The functions with a text in their name, and how much of the time ran in or below them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// By the index of the function.
    pub is: Vec<bool>,
    pub functions: usize,
    /// Each sample once, also when one of them calls another: 0 to 1.
    pub share: f64,
}

/// Nothing for an empty text.
pub fn find(tree: &Tree, text: &str) -> Option<Found> {
    let wanted = text.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    // The root is the whole and no function.
    let root = tree.calls.first().map(|c| c.function as usize);
    let is: Vec<bool> = tree
        .functions
        .iter()
        .enumerate()
        .map(|(ix, f)| Some(ix) != root && f.name.to_lowercase().contains(&wanted))
        .collect();
    let mut inside = vec![false; tree.calls.len()];
    let mut weight = 0.;
    for (ix, call) in tree.calls.iter().enumerate() {
        let above = ix > 0 && inside[call.caller as usize];
        let hit = is[call.function as usize];
        if hit && !above {
            weight += call.total;
        }
        inside[ix] = above || hit;
    }
    Some(Found {
        functions: is.iter().filter(|hit| **hit).count(),
        is,
        share: weight / tree.total(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Functions by name (`lib:` for a library), calls as in the contract.
    fn tree(functions: &[&str], calls: &[(u32, u32, f64)]) -> Tree {
        let functions = functions.iter().map(|name| Function {
            name: name.trim_start_matches("lib:").into(),
            place: if name.starts_with("lib:") { "library" } else { "own" }.into(),
            ..Function::default()
        });
        Tree::new(&Calls {
            functions: functions.collect(),
            calls: calls.to_vec(),
            ..Calls::default()
        })
        .expect("calls that fit together")
    }

    /// `main` 10 of its own, `parse` 30 with `lib:read` 50 below, `save` 10.
    fn shop() -> Tree {
        tree(
            &["(all)", "main", "save", "parse", "lib:read"],
            &[(0, 0, 0.), (1, 0, 10.), (2, 1, 10.), (3, 1, 30.), (4, 3, 50.)],
        )
    }

    /// Name, left side and width of every box, row by row.
    fn boxes(tree: &Tree, picture: &Picture) -> Vec<Vec<(String, f32, f32)>> {
        let name = |what: &What| match what {
            What::Call(ix) => tree.function(*ix).name.to_string(),
            What::Small { callees, .. } => format!("{callees} small"),
        };
        let row = |row: &Vec<Frame>| row.iter().map(|b| (name(&b.what), b.x, b.width)).collect();
        picture.rows.iter().map(row).collect()
    }

    fn named(name: &str, x: f32, width: f32) -> (String, f32, f32) {
        (name.into(), x, width)
    }

    #[test]
    fn a_callee_stands_under_its_caller_and_is_as_wide_as_its_time() {
        let tree = shop();
        let picture = layout(&tree, 0, 200.);
        assert_eq!(
            boxes(&tree, &picture),
            [
                vec![named("(all)", 0., 200.)],
                vec![named("main", 0., 200.)],
                // By name; the 20 px at the right are the time of `main` itself.
                vec![named("parse", 0., 160.), named("save", 160., 20.)],
                vec![named("read", 0., 100.)],
            ]
        );
        assert_eq!((picture.small, tree.total()), (0, 100.));
        assert_eq!(tree.function(4).whose, Whose::Library);
    }

    #[test]
    fn a_call_that_is_zoomed_fills_the_width_and_its_callers_stand_over_it() {
        let tree = shop();
        let picture = layout(&tree, 3, 200.);
        assert_eq!(
            boxes(&tree, &picture),
            [
                vec![named("(all)", 0., 200.)],
                vec![named("main", 0., 200.)],
                vec![named("parse", 0., 200.)],
                vec![named("read", 0., 125.)],
            ]
        );
        assert_eq!(tree.way(4), [0, 1, 3, 4]);
        assert_eq!(tree.way(0), [0]);
    }

    #[test]
    fn calls_too_narrow_to_see_are_put_together_and_counted() {
        // Two callees of 1 px each; below one of them another call.
        let tree = tree(
            &["(all)", "wide", "a", "b", "c"],
            &[(0, 0, 0.), (1, 0, 98.), (2, 0, 1.), (3, 0, 0.5), (4, 3, 0.5)],
        );
        let picture = layout(&tree, 0, 100.);
        assert_eq!(
            boxes(&tree, &picture)[1],
            [named("wide", 0., 98.), named("2 small", 98., 2.)]
        );
        assert_eq!((picture.small, picture.rows.len()), (3, 2));
        let What::Small { caller, total, .. } = picture.rows[1][1].what else {
            panic!("a box for the small ones")
        };
        assert_eq!((caller, total), (0, 2.));
        // Too narrow even together: no box, and still counted.
        let half = layout(&tree, 0, 50.);
        assert_eq!((half.rows[1].len(), half.small), (1, 3));
        // With more room each has its own.
        assert_eq!(layout(&tree, 0, 400.).small, 0);
    }

    #[test]
    fn the_box_under_the_pointer_is_found() {
        let tree = shop();
        let picture = layout(&tree, 0, 200.);
        let at = |row, x| picture.at(row, x).map(|b| b.what);
        assert_eq!(at(2, 0.), Some(What::Call(3)));
        assert_eq!(at(2, 159.9), Some(What::Call(3)));
        assert_eq!(at(2, 160.), Some(What::Call(2)));
        assert_eq!(at(2, 181.), None, "the time of main itself");
        assert_eq!((at(9, 0.), at(1, -1.)), (None, None));
        assert_eq!(picture.between(2, 170.0..400.).len(), 1);
        assert_eq!(picture.between(2, 0.0..400.).len(), 2);
        assert!(picture.between(2, 185.0..400.).is_empty());
    }

    #[test]
    fn a_search_counts_time_once_also_under_itself() {
        // walk calls itself: 60 of 100 ran in it.
        let tree = tree(
            &["(all)", "walk", "Other"],
            &[(0, 0, 0.), (1, 0, 10.), (1, 1, 50.), (2, 0, 40.)],
        );
        let found = find(&tree, " WALK ").unwrap();
        assert_eq!((found.functions, found.share), (1, 0.6));
        assert_eq!(found.is, [false, true, false]);
        assert_eq!(find(&tree, "  "), None);
        assert_eq!(find(&tree, "nowhere").unwrap().functions, 0);
        // "(all)" is the whole, not a function.
        assert_eq!(find(&tree, "all").unwrap().functions, 0);
    }

    #[test]
    fn calls_that_do_not_fit_together_are_not_drawn() {
        let answer = |calls: &[(u32, u32, f64)]| Calls {
            functions: vec![Function::default(); 2],
            calls: calls.to_vec(),
            ..Calls::default()
        };
        assert!(Tree::new(&answer(&[(0, 0, 0.), (1, 0, 5.)])).is_some());
        for broken in [
            &[][..],
            &[(0, 0, 0.)],
            &[(0, 0, 0.), (1, 1, 5.)],
            &[(0, 0, 0.), (1, 2, 5.), (1, 0, 5.)],
            &[(0, 0, 0.), (7, 0, 5.)],
            &[(0, 0, 9.), (1, 0, -5.)],
        ] {
            assert!(Tree::new(&answer(broken)).is_none(), "{broken:?}");
        }
        assert_eq!(layout(&shop(), 99, 200.), Picture::default());
        assert_eq!(layout(&shop(), 0, 0.), Picture::default());
    }

    /// A recursion as deep as the reader keeps one: no call of a function for each of its steps.
    #[test]
    fn a_recursion_of_two_thousand_steps_is_laid_out() {
        let mut calls = vec![(0, 0, 0.)];
        calls.extend((0..2_000).map(|ix| (1, ix, 1.)));
        let tree = tree(&["(all)", "walk"], &calls);
        let picture = layout(&tree, 0, 1_000.);
        assert_eq!(tree.way(2_000).len(), 2_001);
        // The last ones are narrower than 2 px, together too.
        assert_eq!((picture.rows.len(), picture.small), (1_998, 3));
    }
}
