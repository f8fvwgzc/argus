//! What an agent looks at: the names of the files, their text, and where a text is.

use super::paths::{is_same_text, lines_with, path, shown, Names};
use super::repository::{Kind, LIMIT};
use super::text::{below, count, lines_of, number, room, Known, MARK, MAX_READ};
use super::tools::Args;
use super::{Hands, Mask};
use crate::commit::{holds_key, looks_secret};
use crate::util::par_map;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Files of a list, when the agent names no number, and at most.
pub(super) const LISTED: usize = 200;
pub(super) const LISTED_MOST: usize = 1_000;
/// Lines of a file in one answer.
pub(super) const LINES: usize = 400;
pub(super) const LINES_MOST: usize = 2_000;
/// Lines that a search finds.
pub(super) const HITS: usize = 100;
pub(super) const HITS_MOST: usize = 500;
/// Characters of a line of a file, and of one that was found.
const LINE: usize = 2_000;
const HIT: usize = 300;
/// So many files are searched before it is looked whether that is enough.
const AT_ONCE: usize = 512;
const THREADS: usize = 4;
/// Bytes that are searched before it is looked how late it is. A pattern can be slow.
const BLOCK: usize = 64 * 1024;
/// So many bytes at the end of a part of a very long line are in the next part too.
const OVERLAP: usize = 4 * 1024;

/// What the name of a file says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    File,
    /// Its name says that it holds a key.
    Secret,
    Link,
    Repository,
}

impl What {
    fn note(self) -> &'static str {
        match self {
            What::File => "",
            What::Secret => " (not shown: it often holds keys)",
            What::Link => " (a link, not followed)",
            What::Repository => " (a repository of its own, not reachable)",
        }
    }
}

/// Where a list or a search looks.
struct Place {
    /// `""` for everywhere.
    folder: String,
    files: BTreeMap<String, What>,
}

/// `text` from the character `from` on, at most `most` of them, with `…` where something is left
/// out.
fn part(text: &str, from: usize, most: usize) -> String {
    let mut signs = text.chars().skip(from);
    let mut out: String = if from > 0 { "…".into() } else { String::new() };
    out.extend(signs.by_ref().take(most));
    if signs.next().is_some() {
        out.push('…');
    }
    out
}

/// The last place in `text`, not behind the byte `at`, where a character begins.
fn edge(text: &str, at: usize) -> usize {
    (0..=at.min(text.len()))
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0)
}

/// `text` in parts that can be searched one by one, each with the place where it begins. They end
/// with a line; only one that is longer than a part is cut, and its parts share some of it.
fn blocks(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut from = Some(0);
    std::iter::from_fn(move || {
        let at = from?;
        let rest = &text[at..];
        if rest.len() <= BLOCK {
            from = None;
            return Some((at, rest));
        }
        let end = edge(rest, BLOCK);
        let (end, next) = match rest[..end].rfind('\n') {
            Some(line) => (line + 1, line + 1),
            None => (end, edge(rest, end - OVERLAP)),
        };
        from = Some(at + next);
        Some((at, &rest[..end]))
    })
}

/// Whether a text is what git keeps of a file that git-lfs has.
fn is_lfs_note(text: &str) -> bool {
    text.len() < 1_024 && text.starts_with("version https://git-lfs.github.com/spec/")
}

/// What is said of `limit` where an answer is cut: nothing, when a larger one would not help.
fn larger(by_limit: bool, limit: usize, most: usize) -> String {
    match by_limit && limit < most {
        true => format!(", or a larger `limit` ({} at most)", number(most)),
        false => String::new(),
    }
}

impl Hands {
    /// The files that this agent may know of, below the `folder` that it named, and like `match`.
    fn place(&self, args: &Args) -> Result<Place, String> {
        let folder = path(args.text("folder")?.unwrap_or_default())?;
        let like = args.text("match")?.filter(|like| !like.is_empty());
        let like = like.map(Names::like).transpose()?;
        let tracked = self.or_failed(self.tracked())?;
        let what = |path: &String, kind: Kind| match kind {
            Kind::Link => What::Link,
            Kind::Repository => What::Repository,
            Kind::File if looks_secret(path) => What::Secret,
            Kind::File => What::File,
        };
        let turn = self.turn();
        let made: BTreeMap<String, Kind> = turn.made.iter().map(|path| (path.clone(), Kind::File)).collect();
        drop(turn);
        let all = |folder: &str| -> BTreeMap<String, What> {
            let both = below(&tracked.files, folder).chain(below(&made, folder));
            both.map(|(path, kind)| (path.clone(), what(path, *kind))).collect()
        };
        let mut files = all(&folder);
        let mut folder = folder;
        if files.is_empty() && !folder.is_empty() {
            // One file is asked for in this way too, and a folder with other capitals.
            match self.find(&folder) {
                Ok(file) => _ = files.insert(file, What::File),
                Err(why) => {
                    let written = self.written(&tracked, &folder);
                    let same = written.filter(|one| is_same_text(one, &folder));
                    folder = same.ok_or(why)?;
                    files = all(&folder);
                }
            }
        }
        if let Some(like) = like {
            files.retain(|path, _| like.has(path, &folder));
        }
        Ok(Place { folder, files })
    }

    pub(super) fn list_files(&self, args: &Args) -> Result<String, String> {
        let limit = args.number("limit", LISTED, LISTED_MOST)?;
        let Place { folder, mut files } = self.place(args)?;
        let gone = self.or_failed(self.gone())?;
        files.retain(|path, _| !gone.contains(path));
        let within = match folder.as_str() {
            "" => String::new(),
            folder => format!(" in {}", shown(folder)),
        };
        let is_like = args.text("match")?.is_some_and(|like| !like.is_empty());
        let mut out = match (files.len(), is_like) {
            (0, true) => {
                return Ok(format!(
                    "No file{within} is like that. A pattern without / is for the name of a file, one with / for its \
                     path."
                ))
            }
            (0, false) => return Ok(format!("There is no file{within}.")),
            (all, _) => format!("{}{within}", count(all, "file")),
        };
        let lines: Vec<String> = match files.len() > limit && !is_like {
            false => {
                let named = files
                    .iter()
                    .map(|(path, what)| format!("{}{}", shown(path), what.note()));
                named.collect()
            }
            true => {
                out += ", too many for one list. These are the folders, with how many files are in each. Call \
                        list_files with `folder` to look into one, or with `match` to look for a name";
                let skip = if folder.is_empty() { 0 } else { folder.len() + 1 };
                let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
                let mut here = Vec::new();
                for (path, what) in &files {
                    match path[skip..].split_once('/') {
                        Some((name, _)) => *folders.entry(&path[..skip + name.len()]).or_default() += 1,
                        None => here.push(format!("{}{}", shown(path), what.note())),
                    }
                }
                let folders = folders.into_iter();
                let folders = folders.map(|(name, n)| format!("{}/ ({})", shown(name), count(n, "file")));
                folders.chain(here).collect()
            }
        };
        out += ":\n";
        let (mut told, mut used) = (0, room(&out));
        for line in lines.iter().take(limit) {
            used += room(line) + 2;
            if used > self.answer() {
                break;
            }
            out += line;
            out.push('\n');
            told += 1;
        }
        if told < lines.len() {
            out += &format!(
                "The list is cut: {} more are not in it. Use a `folder` or a narrower `match`{}.\n",
                number(lines.len() - told),
                larger(told == limit, limit, LISTED_MOST)
            );
        }
        Ok(out)
    }

    pub(super) fn read_file(&self, args: &Args, mask: Mask) -> Result<String, String> {
        let from = args.number("from", 1, usize::MAX)?;
        let most = args.number("lines", LINES, LINES_MOST)?;
        let path = self.find(args.must("path")?)?;
        let changes = self.turn().changes;
        let seen = self.see(&path, mask)?;
        let lines = lines_of(&seen.shown);
        let (all, name) = (lines.len(), shown(&path));
        if from > all.max(1) {
            return Err(format!(
                "{name} has only {}. Read it from an earlier line.",
                count(all, "line")
            ));
        }
        let (mut out, mut to, mut cut, mut used) = (String::new(), from - 1, false, 0);
        for line in lines[from - 1..].iter().take(most) {
            let shown = part(line, 0, LINE);
            let row = format!("{}\t{shown}\n", to + 1);
            used += room(&row);
            if used > self.answer() {
                break;
            }
            to += 1;
            cut |= shown.len() != line.len();
            out += &row;
        }
        let mut head = match all {
            0 => format!("{name} is empty."),
            _ => format!("{name}, lines {} to {} of {}:\n", number(from), number(to), number(all)),
        };
        let hides = seen.hides();
        if hides {
            head = format!("Some values in this file are not shown, so change it only with edit_file.\n{head}");
        }
        if is_lfs_note(&seen.text) {
            head = format!(
                "This file is kept with git-lfs. What lies here is only the short note that git has of it, not what is \
                 in the file, and that cannot be read here. Do not change it.\n{head}"
            );
        }
        if !seen.is_text {
            head = format!(
                "This file is not UTF-8. Signs that cannot be shown are �, and it cannot be changed here.\n{head}"
            );
        }
        let mut end = String::new();
        if cut {
            end += &format!(
                "Lines with more than {} characters are cut, at the sign ….\n",
                number(LINE)
            );
        }
        if to < all {
            end += &format!("There is more: go on with `from` {}.\n", to + 1);
        } else if all > 0 && !seen.shown.ends_with('\n') {
            end += "The last line has no line break behind it.\n";
        }

        let id = seen.id();
        let mut turn = self.turn();
        // A change meanwhile knows better what the agent has seen.
        if turn.changes == changes {
            let known = turn.known.entry(path).or_default();
            if known.id != id {
                *known = Known { id, ..Known::default() };
            }
            if !cut {
                known.add(from, to);
            }
            known.whole |= known.missing(all).is_none() && !hides && seen.is_text;
        }
        Ok(format!("{head}{out}{end}"))
    }

    /// Whether the file has a line for which `is_hit` holds, before anything is hidden. One that
    /// is too large to be read is counted in `large`.
    fn has_hit(&self, path: &str, is_hit: &(dyn Fn(&str) -> bool + Sync), large: &AtomicUsize) -> bool {
        let raw = match self.root.read(path, MAX_READ) {
            Ok((Some(raw), _)) => raw,
            Ok((None, _)) => {
                large.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            Err(_) => return false,
        };
        if raw.contains(&0) || holds_key(path, &raw) {
            return false;
        }
        let text = String::from_utf8_lossy(&raw);
        is_hit(text.strip_prefix(MARK).unwrap_or(&text))
    }

    pub(super) fn search_text(&self, args: &Args, mask: Mask) -> Result<String, String> {
        let limit = args.number("limit", HITS, HITS_MOST)?;
        let text = args.must("text")?;
        let regex = args.flag("regex")?;
        let pattern = lines_with(text, regex, args.flag("ignore_case")?)?;
        let Place { folder, mut files } = self.place(args)?;
        files.retain(|_, what| *what == What::File);
        let files: Vec<String> = files.into_keys().collect();
        let until = Instant::now() + LIMIT;
        // A pattern that speaks of the beginning or the end of the text means those of a line.
        let by_line = regex && ["\\A", "\\z", "(?"].iter().any(|sign| text.contains(sign));
        let is_late = || Instant::now() >= until;
        let find = |text: &str| {
            let mut parts = blocks(text).take_while(|_| !is_late());
            parts.find_map(|(at, part)| Some(at + pattern.find(part)?.start()))
        };
        let is_hit = |text: &str| match by_line {
            true => lines_of(text).into_iter().any(|line| find(line).is_some()),
            false => find(text).is_some(),
        };
        let (mut out, mut hits, mut in_files) = (String::new(), 0, 0);
        let (mut late, mut more, mut used) = (false, false, 0);
        let large = AtomicUsize::new(0);
        'all: for some in files.chunks(AT_ONCE) {
            let found = par_map(some, THREADS, |path| {
                Instant::now() < until && self.has_hit(path, &is_hit, &large)
            });
            for (path, _) in some.iter().zip(found).filter(|(_, is)| *is) {
                // What counts is the text without the hidden values.
                let Ok(seen) = self.see(path, mask) else { continue };
                let mut is_first = true;
                for (at, line) in lines_of(&seen.shown).iter().enumerate() {
                    let Some(hit) = find(line) else { continue };
                    let before = line[..hit].chars().count();
                    let long = line.chars().count() > HIT;
                    let from = if long { before.saturating_sub(HIT / 3) } else { 0 };
                    let row = format!("  {}: {}\n", at + 1, part(line, from, HIT));
                    let title = if is_first {
                        format!("{}\n", shown(path))
                    } else {
                        String::new()
                    };
                    used += room(&title) + room(&row);
                    if hits == limit || used > self.answer() {
                        more = true;
                        break 'all;
                    }
                    in_files += usize::from(is_first);
                    is_first = false;
                    hits += 1;
                    out += &title;
                    out += &row;
                }
            }
            if is_late() {
                late = true;
                break;
            }
        }
        let within = match folder.as_str() {
            "" => String::new(),
            folder => format!(" in {}", shown(folder)),
        };
        if late {
            out += &format!(
                "The search was ended after {} seconds, and not all files were searched. Search below a `folder` or \
                 with a `match`.\n",
                LIMIT.as_secs()
            );
        }
        let large = large.into_inner();
        if large > 0 {
            out += &format!(
                "Not searched: {} with more than {} MB.\n",
                count(large, "file"),
                MAX_READ >> 20
            );
        }
        if hits == 0 {
            let hint = match regex {
                false if text.contains(['|', '*', '\\']) => " For a pattern set `regex` to true.",
                _ => "",
            };
            return Ok(format!(
                "Nothing found{within}, in {}.{hint}\n{out}",
                count(files.len() - large, "file")
            ));
        }
        if more {
            out += &format!(
                "There are more. Search below a `folder`, with a `match` or for a longer text{}.\n",
                larger(hits == limit, limit, HITS_MOST)
            );
        }
        Ok(format!(
            "{}{} in {}{within}:\n{out}",
            if more || late { "The first " } else { "" },
            count(hits, "line"),
            count(in_files, "file")
        ))
    }
}
