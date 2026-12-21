//! How alike two functions are, and which of all functions come close to one.
//!
//! What many functions have counts little: an element weighs
//! `ln((N + 1) / (n + 1)) + 0.05`, where `N` is the number of functions of the
//! language and `n` how many of them have it.

use super::function::{FileKept, Function, FEWEST_WORDS};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::time::Instant;

/// The smaller of two functions has at least this share of the words of the other.
const LEAST_SIZE: f64 = 0.6;
/// A run of words in more functions than this leads to no candidate.
const COMMON: u32 = 64;
/// Functions with the most in common that are looked at closely.
const CANDIDATES: usize = 12;

const ALIKE: f64 = 0.60;
/// Summed weight of the names and literals both have.
const SHARED: f64 = 20.0;
/// From this size on, each may call something that the other does not.
const LARGE: u32 = 60;
/// So alike that the words alone are enough, from this size on.
const VERY_ALIKE: f64 = 0.90;
const MEDIUM: u32 = 30;

/// A function and the file it is in.
#[derive(Clone, Copy)]
pub(super) struct Placed<'a> {
    pub file: &'a FileKept,
    pub function: &'a Function,
}

impl Placed<'_> {
    /// The order in which functions are listed, whatever the search found first.
    pub fn place(&self) -> (&str, i64, &str) {
        (&self.file.path, self.function.node.start_line, &self.function.node.id)
    }
}

/// Elements are hashes already: they only have to be spread.
#[derive(Default)]
struct Spread(u64);

impl Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unreachable!("only numbers are hashed")
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = u64::from(n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type ByElement<T> = HashMap<u32, T, BuildHasherDefault<Spread>>;

/// Counters for some elements, with a quick answer for all others: of the
/// elements of a repository nearly none is asked for.
struct Counts {
    of: ByElement<u32>,
    maybe: Vec<u64>,
}

const MAYBE_BITS: u32 = 18;

impl Counts {
    fn of(elements: impl Iterator<Item = u32>) -> Counts {
        let mut counts = Counts {
            of: ByElement::default(),
            maybe: vec![0; 1 << (MAYBE_BITS - 6)],
        };
        for e in elements {
            let bit = e >> (32 - MAYBE_BITS);
            counts.maybe[(bit >> 6) as usize] |= 1 << (bit & 63);
            counts.of.entry(e).or_insert(0);
        }
        counts
    }

    fn is_asked(&self, e: u32) -> bool {
        let bit = e >> (32 - MAYBE_BITS);
        self.maybe[(bit >> 6) as usize] & (1 << (bit & 63)) != 0
    }

    fn see(&mut self, elements: &[u32]) {
        for e in elements {
            if self.is_asked(*e) {
                if let Some(n) = self.of.get_mut(e) {
                    *n += 1;
                }
            }
        }
    }
}

/// How alike two functions are.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Likeness {
    /// By runs of three words, 0 to 1.
    pub shape: f64,
    /// By names and literals, 0 to 1.
    pub content: f64,
    /// Summed weight of the names and literals both have.
    pub shared: f64,
}

/// The weights of the elements of one language.
struct Weights {
    counts: Counts,
    functions: f64,
}

impl Weights {
    fn weigh(&self, e: u32) -> f64 {
        let n = self.counts.of.get(&e).copied().unwrap_or(0);
        ((self.functions + 1.0) / (f64::from(n) + 1.0)).ln() + 0.05
    }

    /// The weight of what both have, and of what either has.
    fn overlap(&self, a: &[u32], b: &[u32]) -> (f64, f64) {
        let (mut both, mut either) = (0.0, 0.0);
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            match (a.get(i), b.get(j)) {
                (Some(x), Some(y)) if x == y => {
                    let w = self.weigh(*x);
                    both += w;
                    either += w;
                    i += 1;
                    j += 1;
                }
                (Some(x), y) if y.is_none_or(|y| x < y) => {
                    either += self.weigh(*x);
                    i += 1;
                }
                (_, Some(y)) => {
                    either += self.weigh(*y);
                    j += 1;
                }
                _ => break,
            }
        }
        (both, either)
    }

    fn compare(&self, a: &Function, b: &Function) -> Likeness {
        let share = |(both, either): (f64, f64)| if either > 0.0 { both / either } else { 0.0 };
        let content = self.overlap(&a.content, &b.content);
        Likeness {
            shape: share(self.overlap(&a.shape, &b.shape)),
            content: share(content),
            shared: content.0,
        }
    }
}

/// The bars that a pair has to reach before anything is said of it.
fn is_alike(a: &Function, b: &Function, l: Likeness) -> bool {
    // Each calls something that the other does not: they do different things.
    let own_calls = !a.calls.is_subset(&b.calls) && !b.calls.is_subset(&a.calls);
    let by_content = l.shape >= ALIKE && l.content >= ALIKE && l.shared >= SHARED && (!own_calls || a.words >= LARGE);
    by_content || l.shape >= VERY_ALIKE && a.words.min(b.words) >= MEDIUM
}

fn is_of_like_size(a: &Function, b: &Function) -> bool {
    let (small, large) = (a.words.min(b.words), a.words.max(b.words));
    small >= FEWEST_WORDS && f64::from(small) >= LEAST_SIZE * f64::from(large)
}

/// Places of functions with how alike they are to one, the closest first.
pub(super) type Close = Vec<(usize, Likeness)>;

/// What a search has to look at: `new` are places in `all`, which has functions
/// of one language.
pub(super) struct Search<'a, 'b> {
    pub all: &'b [Placed<'a>],
    pub new: &'b [usize],
    pub until: Instant,
}

impl Search<'_, '_> {
    fn is_late(&self) -> bool {
        Instant::now() >= self.until
    }

    /// For each new function those that reach the bars, as (new, old, likeness).
    /// `None` when the time was not enough.
    pub fn pairs(&self) -> Option<Vec<(usize, usize, Likeness)>> {
        let candidates = self.candidates()?;
        let weights = self.weights(candidates.iter().flat_map(|(a, b)| [*a, *b]))?;
        let mut pairs = Vec::new();
        for (a, b) in candidates {
            let (x, y) = (self.all[a].function, self.all[b].function);
            let likeness = weights.compare(x, y);
            if is_alike(x, y, likeness) {
                pairs.push((a, b, likeness));
            }
        }
        (!self.is_late()).then_some(pairs)
    }

    /// For each new function the `most` functions of other files that come
    /// closest, however far that is.
    pub fn nearest(&self, most: usize) -> Option<Vec<(usize, Close)>> {
        let weights = self.weights(0..self.all.len())?;
        let mut found = Vec::new();
        for &a in self.new {
            let x = &self.all[a];
            let mut near: Close = (0..self.all.len())
                .filter(|b| self.all[*b].file.path != x.file.path)
                .map(|b| (b, weights.compare(x.function, self.all[b].function)))
                .filter(|(_, l)| l.shared > 0.0)
                .collect();
            let score = |l: &Likeness| l.shape + l.content;
            near.sort_by(|(i, l), (j, m)| {
                let by_place = || self.all[*i].place().cmp(&self.all[*j].place());
                score(m).total_cmp(&score(l)).then_with(by_place)
            });
            near.truncate(most);
            found.push((a, near));
            if self.is_late() {
                return None;
            }
        }
        Some(found)
    }

    fn weights(&self, asked: impl Iterator<Item = usize>) -> Option<Weights> {
        let mut seen = vec![false; self.all.len()];
        let asked = asked.filter(|i| !std::mem::replace(&mut seen[*i], true));
        let elements = asked.flat_map(|i| {
            let f = self.all[i].function;
            f.shape.iter().chain(f.content.iter()).copied()
        });
        let mut counts = Counts::of(elements);
        for f in self.all {
            counts.see(&f.function.shape);
            counts.see(&f.function.content);
        }
        (!self.is_late()).then_some(Weights {
            counts,
            functions: self.all.len() as f64,
        })
    }

    /// Pairs of a new function and one of another file that share runs of words
    /// which few others have, or say the same word for word.
    fn candidates(&self) -> Option<Vec<(usize, usize)>> {
        let shapes = self
            .new
            .iter()
            .flat_map(|i| self.all[*i].function.shape.iter().copied());
        let mut counts = Counts::of(shapes);
        for f in self.all {
            counts.see(&f.function.shape);
        }
        if self.is_late() {
            return None;
        }
        let mut having: ByElement<Vec<u32>> = ByElement::default();
        let mut copies: HashMap<u64, Vec<u32>> = HashMap::new();
        for (n, &i) in self.new.iter().enumerate() {
            let f = self.all[i].function;
            copies.entry(f.exact).or_default().push(n as u32);
            for e in f.shape.iter().filter(|e| counts.of[e] <= COMMON) {
                having.entry(*e).or_default().push(n as u32);
            }
        }
        // The best of each new function, as (how much they share, the other one).
        let mut best: Vec<Vec<(u32, usize)>> = vec![Vec::new(); self.new.len()];
        let mut shared = vec![0u32; self.new.len()];
        let mut touched: Vec<u32> = Vec::new();
        for (b, other) in self.all.iter().enumerate() {
            for e in other.function.shape.iter().filter(|e| counts.is_asked(**e)) {
                for n in having.get(e).into_iter().flatten() {
                    if shared[*n as usize] == 0 {
                        touched.push(*n);
                    }
                    shared[*n as usize] += 1;
                }
            }
            for n in copies.get(&other.function.exact).into_iter().flatten() {
                if shared[*n as usize] == 0 {
                    touched.push(*n);
                }
                // Before all that only share something, however common its words are.
                shared[*n as usize] += 1 << 24;
            }
            for n in touched.drain(..) {
                let a = &self.all[self.new[n as usize]];
                let much = std::mem::take(&mut shared[n as usize]);
                if a.file.path != other.file.path && is_of_like_size(a.function, other.function) {
                    let best = &mut best[n as usize];
                    best.push((much, b));
                    if best.len() > 4 * CANDIDATES {
                        keep_best(best);
                    }
                }
            }
            if b % 4096 == 0 && self.is_late() {
                return None;
            }
        }
        let mut pairs = Vec::new();
        for (n, mut best) in best.into_iter().enumerate() {
            keep_best(&mut best);
            pairs.extend(best.into_iter().map(|(_, b)| (self.new[n], b)));
        }
        Some(pairs)
    }
}

/// Keeps those that share the most; of equal ones those that come first.
fn keep_best(best: &mut Vec<(u32, usize)>) {
    best.sort_unstable_by_key(|(much, b)| (std::cmp::Reverse(*much), *b));
    best.truncate(CANDIDATES);
}
