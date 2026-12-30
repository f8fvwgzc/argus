//! What two functions that are alike do not have in common.

use super::{parallel, Same};
use argus_core::inside::read_inside;
use argus_core::SymbolRec;
use argus_index::wording::{Word, Wording};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;

/// Places that are given in full.
const SHOWN: usize = 3;
/// Characters of one side of a place.
const PLACE_CHARS: usize = 60;
/// Words of the two functions that are compared one by one, as a product. Above
/// it only the first and the last difference are known.
const MOST_STEPS: usize = 4_000_000;

/// One place: what stands there in the new function, and what in the old one.
/// "" where one of them has nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    pub new: String,
    pub old: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Differences {
    /// Number of places in the body.
    pub places: usize,
    /// The first of them.
    pub differ_in: Vec<Difference>,
    /// The types that only one of the two signatures has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub types: Option<Difference>,
}

/// What the two functions do not have in common, read from disk. `None` when one
/// of them is no longer there.
pub fn what_differs(root: &Path, same: &Same) -> Option<Differences> {
    all(root, std::slice::from_ref(same)).pop()?
}

/// [`what_differs`] for many pairs. Each file is read once.
pub(super) fn all(root: &Path, pairs: &[Same]) -> Vec<Option<Differences>> {
    let mut by_file: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for node in pairs.iter().flat_map(|p| [&p.new, &p.old]) {
        by_file.entry(&node.file_path).or_default().insert(&node.id);
    }
    let by_file: Vec<_> = by_file.into_iter().collect();
    let read: Mutex<HashMap<String, Wording>> = Mutex::default();
    parallel::each(&by_file, |(path, ids)| {
        let found = read_functions(root, path, ids);
        read.lock().unwrap_or_else(|e| e.into_inner()).extend(found);
    });
    let read = read.into_inner().unwrap_or_else(|e| e.into_inner());
    let differences = |p: &Same| Some(between(read.get(&p.new.id)?, read.get(&p.old.id)?));
    pairs.iter().map(differences).collect()
}

fn read_functions(root: &Path, path: &str, ids: &BTreeSet<&str>) -> Vec<(String, Wording)> {
    let src = read_inside(root, path).unwrap_or_default();
    let src = argus_index::withhold_source(path, &src);
    let parsed = argus_index::parse_file(path, "", &src, "").ok().flatten();
    let Some(parsed) = parsed else { return Vec::new() };
    let wanted: Vec<&SymbolRec> = parsed.symbols.iter().filter(|s| ids.contains(s.id.as_str())).collect();
    let read = argus_index::wording::wording(path, &src, &wanted);
    let found = wanted.iter().zip(read);
    found.filter_map(|(s, w)| Some((s.id.clone(), w?))).collect()
}

fn between(new: &Wording, old: &Wording) -> Differences {
    let mut places: Vec<Difference> = Vec::new();
    let of_list = |names: &[String]| names.join(", ");
    if new.parameters.len() != old.parameters.len() || new.defaults != old.defaults {
        let side = |w: &Wording| match new.parameters.len() != old.parameters.len() {
            true => format!("({})", of_list(&w.parameters)),
            false => of_list(&w.defaults),
        };
        places.push(Difference {
            new: side(new),
            old: side(old),
        });
    }
    let same_places = new.parameters.iter().zip(&old.parameters);
    let mut called: HashMap<&str, &str> = same_places.clone().map(|(n, o)| (n.as_str(), o.as_str())).collect();
    let mut called_back: HashMap<&str, &str> = same_places.map(|(n, o)| (o.as_str(), n.as_str())).collect();
    let (a, b) = (&new.words, &old.words);
    let mut open: Option<(usize, usize)> = None;
    let mut close = |open: &mut Option<(usize, usize)>, i: usize, j: usize| {
        if let Some((from_i, from_j)) = open.take() {
            places.push(Difference {
                new: written(&a[from_i..i]),
                old: written(&b[from_j..j]),
            });
        }
    };
    let (mut i, mut j) = (0, 0);
    for (x, y) in alike(a, b) {
        if (x, y) != (i, j) && open.is_none() {
            open = Some((i, j));
        }
        // The same place, but another variable: `a - b` and `b - a`.
        let is_other = match (&a[x], &b[y]) {
            (Word::Local(n), Word::Local(o)) => {
                *called.entry(n).or_insert(o) != o.as_str() || *called_back.entry(o).or_insert(n) != n.as_str()
            }
            _ => false,
        };
        if is_other {
            open = open.or(Some((x, y)));
        } else {
            close(&mut open, x, y);
        }
        (i, j) = (x + 1, y + 1);
    }
    if (i, j) != (a.len(), b.len()) && open.is_none() {
        open = Some((i, j));
    }
    close(&mut open, a.len(), b.len());
    let only = |a: &Wording, b: &Wording| of_list(&a.types.difference(&b.types).cloned().collect::<Vec<_>>());
    let types = (new.types != old.types).then(|| Difference {
        new: short(&only(new, old)),
        old: short(&only(old, new)),
    });
    Differences {
        places: places.len(),
        differ_in: places.into_iter().take(SHOWN).collect(),
        types,
    }
}

fn is_like(a: &Word, b: &Word) -> bool {
    matches!((a, b), (Word::Local(_), Word::Local(_))) || a == b
}

/// The words both have, in order, as many as there can be: places in `a` and `b`.
fn alike(a: &[Word], b: &[Word]) -> Vec<(usize, usize)> {
    let start = a.iter().zip(b).take_while(|(x, y)| is_like(x, y)).count();
    let (a_rest, b_rest) = (&a[start..], &b[start..]);
    let end = a_rest
        .iter()
        .rev()
        .zip(b_rest.iter().rev())
        .take_while(|(x, y)| is_like(x, y))
        .count();
    let (a_mid, b_mid) = (&a_rest[..a_rest.len() - end], &b_rest[..b_rest.len() - end]);
    let mut pairs: Vec<(usize, usize)> = (0..start).map(|i| (i, i)).collect();
    let (n, m) = (a_mid.len(), b_mid.len());
    if n * m <= MOST_STEPS {
        // most[i][j]: how many words the rests behind i and j have in common.
        let width = m + 1;
        let mut most = vec![0u32; (n + 1) * width];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                most[i * width + j] = match is_like(&a_mid[i], &b_mid[j]) {
                    true => most[(i + 1) * width + j + 1] + 1,
                    false => most[(i + 1) * width + j].max(most[i * width + j + 1]),
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if is_like(&a_mid[i], &b_mid[j]) {
                pairs.push((start + i, start + j));
                i += 1;
                j += 1;
            } else if most[(i + 1) * width + j] >= most[i * width + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.extend((0..end).rev().map(|k| (a.len() - 1 - k, b.len() - 1 - k)));
    pairs
}

/// Words as they could stand in the source, on one line.
fn written(words: &[Word]) -> String {
    let word = |w: &Word| match w {
        Word::Local(s) | Word::Name(s) | Word::Number(s) | Word::Sign(s) => s.clone(),
        Word::Own => "(itself)".to_string(),
        Word::Text(s) => format!("\"{}\"", s.replace('\n', "\\n").replace('\t', "\\t")),
        Word::Quiet(s) => s.to_string(),
    };
    let is_tight = |s: &str| matches!(s, "." | "::" | "?." | "?" | ":" | "!");
    let mut line = String::new();
    for w in words.iter().map(word) {
        let is_open = line.ends_with('.') || line.ends_with("::") || line.ends_with('&') || line.ends_with('(');
        if !line.is_empty() && !is_tight(&w) && !is_open {
            line.push(' ');
        }
        line.push_str(&w);
    }
    short(&line)
}

fn short(line: &str) -> String {
    match line.char_indices().nth(PLACE_CHARS) {
        Some((at, _)) => format!("{}...", line[..at].trim_end()),
        None => line.to_string(),
    }
}

/// The wording of two functions says the same.
#[cfg(test)]
pub(super) fn is_exact(d: &Differences) -> bool {
    d.places == 0 && d.types.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(body: &str) -> Wording {
        let src = format!("def f(a, b):\n    {}\n", body.replace('\n', "\n    "));
        let parsed = argus_index::parse_file("a.py", "", src.as_bytes(), "")
            .unwrap()
            .unwrap();
        let f = parsed
            .symbols
            .iter()
            .find(|s| super::super::function::is_function(s))
            .unwrap();
        argus_index::wording::wording("a.py", src.as_bytes(), &[f])
            .pop()
            .unwrap()
            .unwrap()
    }

    fn places(new: &str, old: &str) -> Vec<(String, String)> {
        let found = between(&read(new), &read(old));
        found.differ_in.into_iter().map(|d| (d.new, d.old)).collect()
    }

    fn one(new: &str, old: &str) -> Vec<(String, String)> {
        vec![(new.to_string(), old.to_string())]
    }

    #[test]
    fn a_difference_is_given_as_it_is_written() {
        let body = "rows = run(\"gh\", a)\nreturn rows.first(b)";
        assert!(is_exact(&between(&read(body), &read(&body.replace("rows", "found")))));
        assert_eq!(places(&body.replace("gh", "glab"), body), one("\"glab\"", "\"gh\""));
        assert_eq!(places(body, &body.replace("run(", "api.run(")), one("", "api."));
        assert_eq!(places(body, "return run(\"gh\", a).first(b)").len(), 2);
    }

    #[test]
    fn two_variables_that_change_places_are_a_difference() {
        assert_eq!(
            places("return a - b", "return b - a"),
            one("a", "b").into_iter().chain(one("b", "a")).collect::<Vec<_>>()
        );
        assert_eq!(places("return a - b", "return a - b"), []);
    }

    #[test]
    fn only_the_first_places_are_shown() {
        let found = between(&read("g(1, a, 2, b, 3, a, 4)"), &read("g(5, a, 6, b, 7, a, 8)"));
        assert_eq!((found.places, found.differ_in.len()), (4, 3));
    }
}
