//! The check of what the model says is there. A finding, the summary of a
//! verdict and an answer in the chat name files, lines and things in the code.
//! Those are looked up in the version under review, without the graph and
//! without a model.
//!
//! The result is for the person who reads the review. The model never hears of
//! it, and no finding is dropped for it. "Not found" is therefore said only of
//! what is nowhere: a name in no file of the version and not in the diff, in
//! any spelling; a path in neither; a line past the end of its file; a name on
//! a type of this version that surely has none like it. What has another good
//! reason to be missing (a library, a thing the text proposes, a name on an
//! object of unknown type, one the code puts together when it runs), and what
//! there was no time for, is "cannot tell". And "confirmed" is said of
//! `Basket::total` only when the two belong together: not because both words
//! are somewhere.

mod library;
mod scan;
mod source;
mod text;
mod types;
mod words;

pub(crate) use text::Text;

use crate::git::{generated_name, Change, Repo};
use crate::text::cut;
use crate::tools::Bench;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};
use text::{claims, code_blocks, Claim, What};
use types::{can_be_type, Member, Types};
use words::{words, Loose, Words};

/// Claims looked up of one text.
const MAX_CLAIMS: usize = 40;
/// How long one check may take, for all its texts together.
const LIMIT: Duration = Duration::from_secs(6);
/// A shorter name says too little: it is in every code.
const MIN_NAME: usize = 4;
/// Characters of a claim that are kept to show it.
const SHOWN: usize = 120;

/// A claim that is wrong as far as the files say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NotFound {
    /// The name or the place, as the text has it.
    pub text: String,
    pub why: String,
    /// Which text it stands in; see [`Text::part`].
    #[serde(rename = "where")]
    pub part: String,
}

/// What became of the claims of a finding, a summary or an answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Claims {
    /// Claims with a result: confirmed or not found.
    pub checked: usize,
    pub confirmed: usize,
    pub not_found: Vec<NotFound>,
    /// Claims about which the files cannot tell. They are not in `checked`.
    pub unknown: usize,
    /// Claims beyond the first [`MAX_CLAIMS`] of a text: nobody looked them up.
    /// None in a result from before they were counted.
    pub not_looked_at: usize,
}

/// The same as numbers, over many texts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Tally {
    pub checked: usize,
    pub confirmed: usize,
    pub not_found: usize,
    pub unknown: usize,
    pub not_looked_at: usize,
}

impl Tally {
    pub(crate) fn add(&mut self, claims: &Claims) {
        self.join(Tally {
            checked: claims.checked,
            confirmed: claims.confirmed,
            not_found: claims.not_found.len(),
            unknown: claims.unknown,
            not_looked_at: claims.not_looked_at,
        });
    }

    pub(crate) fn join(&mut self, other: Tally) {
        self.checked += other.checked;
        self.confirmed += other.confirmed;
        self.not_found += other.not_found;
        self.unknown += other.unknown;
        self.not_looked_at += other.not_looked_at;
    }
}

/// The version the claims are about.
#[derive(Clone, Copy)]
pub(crate) struct Version<'a> {
    pub repo: &'a Repo,
    pub base: &'a str,
    pub head: &'a str,
    pub changes: &'a [Change],
}

/// What the files say about the claims.
struct Facts<'a> {
    version: Version<'a>,
    /// Every path of the version, also as a set, and by the name of the file.
    paths: Vec<String>,
    known: HashSet<String>,
    by_name: HashMap<String, Vec<usize>>,
    words: Words,
    /// What the types have that a text names a part of.
    types: Types,
    /// Lines of the files named with a line: in the version, and before the change.
    lines: HashMap<String, usize>,
    old_lines: HashMap<String, usize>,
    /// Everything was read. Without that, nothing is "not found".
    whole: bool,
}

/// A first look at one claim.
#[derive(Debug, PartialEq, Eq)]
enum Look {
    Confirmed,
    Unknown,
    /// The files say it is wrong, for certain.
    Wrong(String),
    /// This word or path is nowhere as it is written.
    Missing(String, String),
}

/// [`check`] for a run of the agent. It must never end a review: when it fails
/// unexpectedly, there is no result.
pub(crate) fn check_safely(bench: &Bench, groups: &[Vec<Text>], proposed: &[&str]) -> Vec<Claims> {
    let version = Version {
        repo: &bench.repo,
        base: &bench.scope.base,
        head: &bench.scope.head,
        changes: &bench.changes,
    };
    catch_unwind(AssertUnwindSafe(|| check(version, groups, proposed))).unwrap_or_default()
}

/// Check each group of texts, for instance the four of a finding. `proposed`
/// are texts whose names may be new or unknown without being a mistake of the
/// model: what the fixes propose, and what the user asked about.
fn check(version: Version, groups: &[Vec<Text>], proposed: &[&str]) -> Vec<Claims> {
    check_for(version, groups, proposed, LIMIT)
}

/// The claims of some texts that belong together, with what they propose.
struct Group {
    claims: Vec<Claim>,
    /// How many more there are, each once.
    not_looked_at: usize,
    proposes: Proposal,
}

/// Texts that name what need not be there.
#[derive(Default)]
struct Proposal {
    text: String,
    words: HashSet<String>,
}

impl Proposal {
    fn new(text: String) -> Proposal {
        let words = words(&text).map(str::to_string).collect();
        Proposal { text, words }
    }
}

fn check_for(version: Version, groups: &[Vec<Text>], proposed: &[&str], limit: Duration) -> Vec<Claims> {
    let until = Instant::now() + limit;
    let proposed = Proposal::new(proposed.join("\n"));
    let groups: Vec<Group> = groups.iter().map(|texts| read(texts, until)).collect();
    if groups.iter().all(|group| group.claims.is_empty()) {
        return vec![Claims::default(); groups.len()];
    }
    let all = || groups.iter().flat_map(|group| &group.claims);
    let mut facts = Facts::new(version, all());
    // What was read before the time was over still confirms.
    facts.whole = facts.read(all(), until).is_ok();
    facts.read_types(all(), until);

    let looks: Vec<Vec<Look>> = groups
        .iter()
        .map(|Group { claims, proposes, .. }| claims.iter().map(|c| facts.look(c, &[&proposed, proposes])).collect())
        .collect();
    let missing = looks.iter().flatten().filter_map(|look| match look {
        Look::Missing(what, _) => Some(what.as_str()),
        _ => None,
    });
    let mut loose = Loose::new(missing);
    // The second reading is rare: most texts name only what is there.
    let sure = facts.whole && (loose.all_found() || facts.read_loosely(&mut loose, until).is_ok());
    let groups = groups.into_iter().zip(looks);
    groups
        .map(|(group, looks)| Claims {
            not_looked_at: group.not_looked_at,
            ..sum_up(group.claims, looks, sure, &loose)
        })
        .collect()
}

/// The claims of some texts that belong together, each once; and everything in
/// them that only proposes.
fn read(texts: &[Text], until: Instant) -> Group {
    let mut found: Vec<Claim> = Vec::new();
    let mut beyond: HashSet<What> = HashSet::new();
    let mut proposes = String::new();
    for text in texts {
        match text.part {
            "fix" => proposes.push_str(text.text),
            _ => proposes.push_str(&code_blocks(text.text)),
        }
        proposes.push('\n');
        let (first, more) = claims(text, MAX_CLAIMS, until);
        beyond.extend(more);
        for claim in first {
            match found.iter_mut().find(|c| c.what == claim.what) {
                Some(same) => same.open |= claim.open,
                None => found.push(claim),
            }
        }
    }
    // What is beyond the bound of one text can be among the first of another.
    beyond.retain(|what| !found.iter().any(|c| c.what == *what));
    Group {
        claims: found,
        not_looked_at: beyond.len(),
        proposes: Proposal::new(proposes),
    }
}

fn sum_up(claims: Vec<Claim>, looks: Vec<Look>, sure: bool, loose: &Loose) -> Claims {
    let mut out = Claims::default();
    for (claim, look) in claims.into_iter().zip(looks) {
        let why = match look {
            Look::Confirmed => {
                out.confirmed += 1;
                continue;
            }
            Look::Wrong(why) => why,
            Look::Missing(what, why) if sure && !loose.found(&what) => why,
            Look::Missing(..) | Look::Unknown => {
                out.unknown += 1;
                continue;
            }
        };
        out.not_found.push(NotFound {
            text: cut(&claim.text, SHOWN),
            why,
            part: claim.part.to_string(),
        });
    }
    out.checked = out.confirmed + out.not_found.len();
    out
}

/// `self`, `this` and the like: what follows is a name of this very code.
fn is_own(receiver: &str) -> bool {
    ["self", "Self", "this", "cls", "super", "crate"].contains(&receiver)
}

/// True for the name of a type: `Basket`, not `basket` and not `MAX`.
fn is_type(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase()) && name.contains(|c: char| c.is_ascii_lowercase())
}

/// A name and what it stands on: `Basket` and `total` of `pay::Basket::total`.
/// Nothing for a name alone, on `self`, or on something the text leaves out.
fn owner(parts: &[String]) -> Option<(&str, &str)> {
    let [.., of, name] = parts else { return None };
    (!of.is_empty() && !is_own(of)).then_some((of, name))
}

/// The parts of a name that say something: not `self`, and not `new`.
fn telling(parts: &[String]) -> impl Iterator<Item = &String> + Clone {
    parts.iter().filter(|p| p.len() >= MIN_NAME && !is_own(p))
}

/// True when `path` ends with `end`, by whole folder names.
fn ends_with(path: &str, end: &str) -> bool {
    path.strip_suffix(end)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
}

fn starts_small(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
}

/// The project a path begins with, when it is written like that of a file in
/// another one: `tokio` of `tokio/src/time/interval.rs`.
fn project_of(path: &str) -> Option<&str> {
    let mut folders = path.split('/');
    let (project, source) = (folders.next()?, folders.next()?);
    let sources = ["src", "lib", "pkg", "internal", "cmd", "packages", "crates"];
    (folders.next().is_some() && sources.contains(&source)).then_some(project)
}

/// True for a path that leaves out folders of `path`: `agent/pay.rs` for
/// `crates/agent/src/pay.rs`.
fn is_short_for(short: &str, path: &str) -> bool {
    let mut folders = path.split('/');
    short.split('/').all(|part| folders.any(|f| f == part)) && folders.next().is_none()
}

fn names<'c>(claims: impl Iterator<Item = &'c Claim>) -> impl Iterator<Item = &'c [String]> {
    claims.filter_map(|c| match &c.what {
        What::Name(parts) => Some(parts.as_slice()),
        What::Place { .. } => None,
    })
}

impl<'a> Facts<'a> {
    fn new<'c>(version: Version<'a>, claims: impl Iterator<Item = &'c Claim> + Clone) -> Facts<'a> {
        // The first folder of a path may be the name of another project.
        let folders = claims.clone().filter_map(|c| match &c.what {
            What::Place { path, .. } => project_of(path),
            What::Name(_) => None,
        });
        let alone = names(claims.clone()).flat_map(|parts| telling(parts).map(String::as_str));
        let joined = names(claims).filter_map(owner);
        Facts {
            version,
            paths: Vec::new(),
            known: HashSet::new(),
            by_name: HashMap::new(),
            words: Words::new(alone.chain(folders), joined),
            types: Types::default(),
            lines: HashMap::new(),
            old_lines: HashMap::new(),
            whole: false,
        }
    }

    /// The first reading: paths, the diff, and the files only as far as words
    /// are still missing.
    fn read<'c>(&mut self, claims: impl Iterator<Item = &'c Claim>, until: Instant) -> Result<()> {
        let Version { repo, base, head, .. } = self.version;
        self.paths = repo.every_path(head, until)?;
        self.known = self.paths.iter().cloned().collect();
        for (i, path) in self.paths.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(path);
            self.by_name.entry(name.to_string()).or_default().push(i);
        }
        let with_line = claims.filter_map(|c| match &c.what {
            What::Place { path, line: Some(_) } => Some(path.as_str()),
            _ => None,
        });
        let (mut new, mut old) = (Vec::new(), Vec::new());
        for path in with_line {
            new.extend(self.files(path));
            old.extend(self.old_files(path));
        }
        self.lines = repo.line_counts(head, &new, until)?;
        self.old_lines = repo.line_counts(base, &old, until)?;
        if self.words.all_found() {
            return Ok(());
        }
        // Module names are names too.
        self.words.read(self.paths.join("\n").as_bytes());
        self.words.end();
        self.words.read(repo.whole_diff(base, head, until)?.as_bytes());
        self.words.end();
        if !self.words.all_found() {
            repo.every_line(head, until, &mut |piece| {
                self.words.read(piece);
                !self.words.all_found()
            })?;
            self.words.end();
        }
        Ok(())
    }

    /// Whether the types and modules of this version have what the text says
    /// they have. Without time for it, nobody knows.
    fn read_types<'c>(&mut self, claims: impl Iterator<Item = &'c Claim>, until: Instant) {
        // A name that stands on a variable or a library as the text has it is there.
        let wanted = names(claims)
            .filter_map(owner)
            .filter(|(of, name)| can_be_type(of) || (self.words.found(name) && !self.words.found_pair(of, name)));
        self.types = Types::read(self.version, &self.paths, wanted, until);
    }

    /// The second reading, for what is missing: in other spellings, as a part
    /// of a longer name, and paths that only a text names.
    fn read_loosely(&self, loose: &mut Loose, until: Instant) -> Result<()> {
        let Version { repo, base, head, .. } = self.version;
        for text in [self.paths.join("\n"), repo.whole_diff(base, head, until)?] {
            loose.read(text.as_bytes());
            loose.end();
        }
        if loose.all_found() {
            return Ok(());
        }
        repo.every_line(head, until, &mut |piece| {
            loose.read(piece);
            !loose.all_found()
        })?;
        loose.end();
        Ok(())
    }

    /// The files of the version with the file name of `path`.
    fn called_like(&self, path: &str) -> impl Iterator<Item = &str> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let fit = self.by_name.get(name).into_iter().flatten();
        fit.map(|i| self.paths[*i].as_str())
    }

    /// The files of the version that `path` can mean.
    fn files(&self, path: &str) -> Vec<&str> {
        // As a diff writes it: `b/src/pay.rs`.
        let in_diff = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/"));
        for path in [Some(path), in_diff].into_iter().flatten() {
            if let Some(exact) = self.known.get(path) {
                return vec![exact];
            }
            let fit: Vec<&str> = self.called_like(path).filter(|p| ends_with(p, path)).collect();
            if !fit.is_empty() {
                return fit;
            }
        }
        Vec::new()
    }

    /// The changed files that `path` can mean, as they were called before.
    fn old_files(&self, path: &str) -> Vec<&'a str> {
        let changes = self.version.changes.iter();
        changes
            .filter(|c| ends_with(&c.path, path) || c.old_path.as_deref().is_some_and(|old| ends_with(old, path)))
            .map(|c| c.old_path.as_deref().unwrap_or(&c.path))
            .collect()
    }

    fn look(&self, claim: &Claim, proposed: &[&Proposal]) -> Look {
        match &claim.what {
            What::Place { path, line } => self.look_at_place(path, *line, || {
                claim.open || proposed.iter().any(|p| p.text.contains(path.as_str()))
            }),
            What::Name(parts) => self.look_at_name(parts, |name| {
                claim.open || proposed.iter().any(|p| p.words.contains(name))
            }),
        }
    }

    fn look_at_place(&self, path: &str, line: Option<usize>, proposed: impl Fn() -> bool) -> Look {
        let (files, old_files) = (self.files(path), self.old_files(path));
        if files.is_empty() && old_files.is_empty() {
            // In a submodule or behind a link, or made by a tool and not in git.
            let hidden = path.match_indices('/').any(|(i, _)| self.known.contains(&path[..i])) || generated_name(path);
            let short = self.called_like(path).any(|p| is_short_for(path, p));
            return match proposed() || hidden || short || self.is_of_another(path) || self.is_two_files(path) {
                true => Look::Unknown,
                false => Look::Missing(
                    path.to_string(),
                    "no file of this version or of the diff has this path".to_string(),
                ),
            };
        }
        let Some(line) = line else {
            return Look::Confirmed;
        };
        if line == 0 {
            return Look::Wrong("the lines of a file are counted from 1".to_string());
        }
        let new = files.iter().map(|f| self.lines.get(*f));
        let counts: Vec<Option<&usize>> = new.chain(old_files.iter().map(|f| self.old_lines.get(*f))).collect();
        // A file without a count is empty, a link, or was not read. A file that
        // the change adds has no old lines, which says nothing.
        let longest = counts.iter().flatten().max();
        match longest {
            Some(longest) if **longest >= line => Look::Confirmed,
            Some(longest) if self.whole && self.lines_are_known(&files) => {
                let plural = crate::text::plural(**longest, "line");
                Look::Wrong(match files.len() > 1 {
                    true => format!("no file of this name has more than {plural}"),
                    false => format!("the file has {plural}"),
                })
            }
            _ => Look::Unknown,
        }
    }

    fn lines_are_known(&self, files: &[&str]) -> bool {
        files.iter().all(|f| self.lines.contains_key(*f))
    }

    /// True for a file of a project this version names and does not hold:
    /// `tokio/src/time/interval.rs`.
    fn is_of_another(&self, path: &str) -> bool {
        let folder = |f: &str| {
            self.paths
                .iter()
                .any(|p| p.starts_with(f) && p[f.len()..].starts_with('/'))
        };
        project_of(path).is_some_and(|project| self.words.found(project) && !folder(project))
    }

    /// True for `lookup/calls.rs`, when that means `lookup.rs` and `calls.rs`.
    fn is_two_files(&self, path: &str) -> bool {
        let Some((files, ending)) = path.rsplit_once('.') else {
            return false;
        };
        let mut files = files.split('/').map(|stem| format!("{stem}.{ending}"));
        path.contains('/') && files.all(|file| self.by_name.contains_key(&file))
    }

    fn look_at_name(&self, parts: &[String], proposed: impl Fn(&str) -> bool) -> Look {
        let Some((of, name)) = owner(parts) else {
            // A name alone, or on `self`.
            return match telling(parts).last() {
                Some(name) if self.words.found(name) => Look::Confirmed,
                // `.total()`: on what, the text does not say. It may be a thing of a library.
                Some(_) if parts[0].is_empty() => Look::Unknown,
                Some(name) if Some(name) == parts.last() && !proposed(name) && !library::has(name) => {
                    self.nowhere(parts, name)
                }
                _ => Look::Unknown,
            };
        };
        // `tokio::sync::Semaphore`: the way leads out of this version.
        let outside = parts.len() > 2 && starts_small(&parts[0]) && !self.types.knows_module(&parts[0]);
        // The type a thing belongs to has to be there too.
        let types = telling(&parts[..parts.len() - 1]);
        if let Some(missing) = types.clone().find(|p| is_type(p) && !self.words.found(p)) {
            return match outside || proposed(missing) || library::has(missing) {
                true => Look::Unknown,
                false => self.nowhere(parts, missing),
            };
        }
        let somewhere = name.len() < MIN_NAME || self.words.found(name);
        match self.types.member(of, name, somewhere) {
            Member::Has => Look::Confirmed,
            // A library has a type of this name too, or the text speaks of one.
            Member::HasNot if outside || proposed(name) || library::has(of) => Look::Unknown,
            // Where else the name may stand makes no difference.
            Member::HasNot if self.types.member(of, name, true) == Member::HasNot => {
                Look::Wrong(format!("`{of}` is defined in this version and has no `{name}`"))
            }
            Member::HasNot if library::has(name) => Look::Unknown,
            Member::HasNot => self.nowhere(parts, name),
            Member::Unknown => Look::Unknown,
            // A variable, a module, a type of a library. That the name is
            // somewhere says nothing; that it stands on this very word does.
            Member::NoType if self.words.found_pair(of, name) || self.types.module_has(of, name) => Look::Confirmed,
            Member::NoType => Look::Unknown,
        }
    }

    fn nowhere(&self, parts: &[String], name: &str) -> Look {
        let named = if parts.len() > 1 {
            format!("`{name}`")
        } else {
            "the name".to_string()
        };
        Look::Missing(
            name.to_string(),
            format!("{named} is in no file of this version and not in the diff"),
        )
    }
}

#[cfg(test)]
mod corpus;
#[cfg(test)]
mod tests;
