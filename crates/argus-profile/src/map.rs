//! Ties the frames of a profile to the symbols of the graph, and adds up where
//! the time of the repository's own code goes.

use crate::code::{definitions, has_word, is_callable, Code, Sources};
use crate::library;
use crate::names::{self, language, Language, Name, RustName};
use crate::outline::{Block, Outline};
use crate::profile::{heaviest_first, Format, Frame, Profile, Unit, OTHER};
use argus_core::SymbolRec;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// More functions than this around one line: the file is packed into one line,
/// and a line says nothing there.
const CROWDED: usize = 32;
/// `argus_index::BODY_CAP`: a text of this length may be cut. The indexer drops
/// up to three bytes more so that no character is split.
const BODY_CAP: usize = 4000 - 3;
/// Symbols with less than this share of the weight get no source text.
const SHOWN_SHARE: f64 = 0.03;

/// Whose code a frame is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// Code of the repository, with a symbol or without.
    Own,
    /// Code of a library, of the language or of the system.
    Library,
    /// The profile does not say enough to tell.
    Unknown,
}

/// How a frame was tied to its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The function around the line has the name of the frame.
    Line,
    /// A function without a name or a symbol of its own, written inside the symbol.
    Around,
    /// The qualified name, where the profile has no line.
    Name,
    /// The name is the only one of its kind in the file, but the line lies
    /// elsewhere: the file has changed since the recording.
    Moved,
    /// Code the compiler derived for a type (`#[derive(Clone)]`); the symbol is the type.
    Derived,
}

/// What is known about the text of a symbol since the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Neither the time of the recording nor a hash is known.
    Unknown,
    Same,
    /// The file was written after the recording.
    Maybe,
    Changed,
    /// The graph has no symbol with this id any more.
    Gone,
}

/// One frame of the profile, with the same index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameMap {
    /// The name to show. A library function carries its module.
    pub shown: String,
    pub place: Place,
    /// Index in [`Mapped::symbols`].
    pub symbol: Option<u32>,
    pub how: Option<How>,
    /// Path inside the repository, for own code.
    pub path: Option<String>,
}

/// A name with a weight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub name: String,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineShare {
    pub line: i64,
    pub weight: f64,
    /// The text of the line, for symbols that hold a share worth showing.
    pub text: String,
}

/// A function V8 compiled into its caller. It is worked out from line numbers and
/// the caller's text, so it is probable and never certain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inlined {
    pub id: String,
    /// Hash of its text when it was mapped.
    pub text_hash: Option<String>,
    pub name: String,
    pub path: String,
    pub start_line: i64,
    pub end_line: i64,
    pub weight: f64,
    pub hottest: LineShare,
}

/// A symbol and the weight it has in the profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolShare {
    pub id: String,
    /// Short name that differs from those of the other symbols in this list.
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub path: String,
    pub start_line: i64,
    pub end_line: i64,
    /// Hash of the symbol's text when it was mapped. See [`crate::text_hash`].
    pub text_hash: Option<String>,
    pub change: Change,
    /// Weight of its own lines.
    pub own: f64,
    /// `own` and the library code it calls itself.
    pub here: f64,
    /// Everything that ran while it was on the stack, each sample once.
    pub total: f64,
    /// The library functions it calls, with all below them, heaviest first.
    pub library: Vec<Share>,
    /// The own functions it was reached from, heaviest first. Inlined functions
    /// between the two may be missing.
    pub callers: Vec<Share>,
    /// Weight of `here` by line, heaviest first.
    pub lines: Vec<LineShare>,
    /// Weight of lines the profile gives to it that are outside of its text.
    pub outside: f64,
    pub inlined: Option<Inlined>,
}

/// A profile tied to the graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mapped {
    /// Name of the recording, for the text. A caller may set a better one.
    pub title: String,
    pub unit: Unit,
    pub measure: String,
    pub samples: u64,
    pub sampled: bool,
    pub recorded_at: Option<i64>,
    /// `recorded_at` is when the file of the profile was last written, because
    /// the profile does not say when it was recorded. For the caller to set.
    #[serde(default)]
    pub time_of_file: bool,
    pub total: f64,
    /// Weight of the samples that ended in own code or in library code it called.
    pub own: f64,
    /// The part of `own` whose innermost own function has a symbol.
    pub mapped: f64,
    /// Weight of the samples that ended in own code itself, and the part of it with a symbol.
    pub own_lines: f64,
    pub mapped_lines: f64,
    /// Weight of the samples that ended in code without a name.
    pub unnamed: f64,
    /// The folder the repository had where it was recorded, when it was another
    /// one and the files under it tell.
    pub recorded_root: Option<String>,
    pub frames: Vec<FrameMap>,
    /// By `here`, heaviest first.
    pub symbols: Vec<SymbolShare>,
    /// The most common way to the first symbol: own functions, outermost first, itself last.
    pub way: Vec<String>,
    /// The source of the first symbol.
    pub source: Vec<String>,
}

impl Mapped {
    /// The share of the own time that is tied to a symbol, from 0 to 1. `None`
    /// when no own code was seen.
    pub fn mapped_share(&self) -> Option<f64> {
        (self.own > 0.0).then(|| self.mapped / self.own)
    }

    /// Tells what the texts of the symbols were when the profile was recorded:
    /// hashes by symbol id, made with [`crate::text_hash`] before the program ran.
    /// Symbols without an entry are marked as [`Change::Maybe`].
    pub fn recorded_texts(&mut self, hashes: &BTreeMap<String, String>) {
        for symbol in &mut self.symbols {
            symbol.change = match (hashes.get(&symbol.id), &symbol.text_hash) {
                (Some(then), Some(now)) if then == now => Change::Same,
                (Some(_), Some(_)) => Change::Changed,
                _ => Change::Maybe,
            };
        }
    }

    /// Compares with the code of today. `symbols` are those of the graph now, and
    /// `hash` gives the hash of the text a symbol has now. A symbol whose text is
    /// the same but stands elsewhere keeps its lines, moved with it.
    ///
    /// Keep the mapping as [`map`] gave it and compare a copy each time: the
    /// result is for this moment, and a symbol that is gone stays so in it.
    pub fn compare(&mut self, symbols: &[SymbolRec], hash: impl Fn(&SymbolRec) -> Option<String>) {
        let now: HashMap<&str, &SymbolRec> = symbols.iter().map(|s| (s.id.as_str(), s)).collect();
        for share in &mut self.symbols {
            let Some(symbol) = now.get(share.id.as_str()) else {
                share.change = Change::Gone;
                continue;
            };
            match (&share.text_hash, hash(symbol)) {
                (Some(then), Some(now)) if *then == now => {}
                (Some(_), Some(_)) => share.change = Change::Changed,
                _ => {
                    share.change = if share.change == Change::Changed {
                        Change::Changed
                    } else {
                        Change::Maybe
                    }
                }
            }
            let moved = symbol.start_line - share.start_line;
            (share.start_line, share.end_line) = (symbol.start_line, symbol.end_line);
            for line in &mut share.lines {
                line.line += moved;
            }
            // What is said of an inlined function holds only for the text that was measured.
            share.inlined = share.inlined.take().and_then(|mut inlined| {
                let symbol = now.get(inlined.id.as_str())?;
                if inlined.text_hash.is_none() || hash(symbol) != inlined.text_hash {
                    return None;
                }
                inlined.hottest.line += symbol.start_line - inlined.start_line;
                (inlined.start_line, inlined.end_line) = (symbol.start_line, symbol.end_line);
                Some(inlined)
            });
        }
    }

    /// The profile without what does not belong into a store: a file of own code
    /// is its path in the repository, a library function has only its name.
    /// Frames keep their numbers.
    pub fn without_paths(&self, profile: &Profile) -> Profile {
        let mut out = profile.clone();
        for (frame, map) in out.frames.iter_mut().zip(&self.frames) {
            if map.place == Place::Own {
                frame.file = map.path.clone();
            } else {
                frame.name = map.shown.clone();
                (frame.file, frame.line, frame.start, frame.column) = (None, None, None, None);
            }
            frame.library = None;
        }
        out
    }
}

/// Ties a profile to the symbols of a repository whose files are under `root`.
///
/// Do this soon after the recording: the lines of a profile are those of the
/// files as they were then. Keep the result, and ask [`Mapped::compare`] later.
pub fn map(profile: &Profile, symbols: &[SymbolRec], root: &Path) -> Mapped {
    let code = Code::new(symbols, root);
    let mut finder = Finder {
        recorded_at: profile.recorded_at,
        sources: Sources::new(root),
        given_root: folder_text(root),
        root: String::new(),
        recorded_root: None,
        counted: HashMap::new(),
        outlines: HashMap::new(),
        code,
    };
    finder.root = folder_text(finder.sources.root());
    finder.recorded_root = finder.find_recorded_root(profile);
    let found: Vec<Found> = profile.frames.iter().map(|f| finder.find(f)).collect();
    add_up(profile, &found, finder)
}

/// True when a function of JavaScript begins at the column of the frame and its
/// name cannot stand there: V8 calls a constructor by the name of its class, and
/// a function without a name by what it is given to (`retry.retries`).
fn begins_without_name(text: &str, frame: &Frame) -> bool {
    let Some(column) = frame.column.map(|c| c as usize) else {
        return false;
    };
    let mut units = 0;
    let at = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > column
    });
    let Some((at, _)) = at else { return false };
    let (before, after) = text.split_at(at);
    if before.trim_end().ends_with("constructor") {
        return after.starts_with('(');
    }
    let word = after.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$');
    let arrow = word.len() < after.len() && word.trim_start().starts_with("=>");
    frame.name.contains('.') && (arrow || after.starts_with('(') || after.starts_with("async"))
}

/// What was found out about one frame.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    place: Place,
    symbol: Option<u32>,
    how: Option<How>,
    path: Option<String>,
    /// The lines of the frame are lines of the file as it is in the repository.
    lines: bool,
}

impl Found {
    fn nothing(place: Place) -> Found {
        Found {
            place,
            symbol: None,
            how: None,
            path: None,
            lines: false,
        }
    }

    fn own(path: Option<&str>, hit: Option<(u32, How)>) -> Found {
        Found {
            place: Place::Own,
            symbol: hit.map(|(s, _)| s),
            how: hit.map(|(_, h)| h),
            path: path.map(str::to_string),
            lines: hit.is_some_and(|(_, how)| matches!(how, How::Line | How::Around)),
        }
    }
}

/// Where the file of a frame is.
enum Located {
    /// In the repository; false when only the end of the path fits, which needs the name to agree.
    Own(String, bool),
    Library,
    Unknown,
}

struct Finder<'a> {
    code: Code<'a>,
    sources: Sources,
    /// The folder as given and without links, both without a slash at the end.
    given_root: String,
    root: String,
    recorded_root: Option<String>,
    recorded_at: Option<i64>,
    /// How many definitions of each name a file holds, by file.
    counted: HashMap<String, HashMap<String, usize>>,
    /// The blocks of the Rust files that were looked at.
    outlines: HashMap<String, Outline>,
}

impl<'a> Finder<'a> {
    fn find(&mut self, frame: &Frame) -> Found {
        let file = frame.file.as_deref().and_then(clean_path);
        let is_rust = file.as_ref().is_none_or(|f| language(&f.path) == Language::Rust);
        if let Some(name) = names::rust(&frame.name).filter(|_| is_rust) {
            if let Some(found) = self.find_rust(&name, frame, file.as_ref()) {
                return found;
            }
            let of_library = is_rust_library(&name) || !name.of_trait.is_empty();
            if file.is_none() && of_library && self.code.files().any(|f| language(f) == Language::Rust) {
                return Found::nothing(Place::Library);
            }
        }
        match (&file, &frame.file) {
            (Some(file), _) => match self.locate(file) {
                Located::Own(path, sure) => {
                    let hit = self.in_file(&path, frame, file.web);
                    if hit.is_none() && !sure {
                        return Found::nothing(Place::Unknown);
                    }
                    let mut found = Found::own(Some(&path), hit);
                    found.lines &= !file.web;
                    found
                }
                Located::Library => Found::nothing(Place::Library),
                Located::Unknown => Found::nothing(Place::Unknown),
            },
            // `node:fs`, `<frozen importlib._bootstrap>`, `<autogenerated>`
            (None, Some(_)) => self.by_package(frame).unwrap_or(Found::nothing(Place::Library)),
            (None, None) => {
                if let Some(found) = self.by_package(frame).or_else(|| self.by_qualified_name(frame)) {
                    return found;
                }
                let runtime = frame.name.starts_with('(') && frame.name.ends_with(')') && frame.name != OTHER;
                let known = frame.library.is_some() || runtime;
                Found::nothing(if known { Place::Library } else { Place::Unknown })
            }
        }
    }

    // -- Files --------------------------------------------------------------

    fn locate(&self, file: &CleanPath) -> Located {
        let path = file.path.as_str();
        if is_absolute(path) {
            let canonical = || Path::new(path).canonicalize().ok().map(|p| folder_text(&p));
            let inside = self.inside(path).or_else(|| self.inside(&canonical()?));
            return match inside {
                Some(rest) if self.code.has_file(&rest) => Located::Own(rest, true),
                Some(rest) if library::in_library_folder(&rest) => Located::Library,
                Some(rest) => Located::Own(rest, true),
                None => Located::Library,
            };
        }
        if library::in_library_folder(path) {
            return Located::Library;
        }
        if language(path) == Language::Go {
            // Go writes `example.com/shop/cart/cart.go` when it is told to leave paths out.
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            return match self.code.go_folder(folder) {
                Some(folder) => Located::Own(format!("{folder}{name}"), true),
                None if folder.is_empty() && self.code.has_file(name) => Located::Own(name.to_string(), false),
                None => Located::Library,
            };
        }
        if self.code.has_file(path) {
            // `http://localhost/src/cart.js`: a server that gives out the repository.
            return Located::Own(path.to_string(), file.web && path.contains('/'));
        }
        match self.code.files_ending(path).as_slice() {
            [] if file.web => Located::Unknown,
            [] => Located::Library,
            [one] => Located::Own(one.to_string(), false),
            _ => Located::Unknown,
        }
    }

    /// The path below the repository, for an absolute one.
    fn inside(&self, path: &str) -> Option<String> {
        let roots = [Some(&self.given_root), Some(&self.root), self.recorded_root.as_ref()];
        roots.into_iter().flatten().find_map(|root| {
            let rest = path.strip_prefix(root.as_str())?.strip_prefix('/')?;
            (!rest.is_empty()).then(|| rest.to_string())
        })
    }

    /// The folder the repository had on the machine of the recording, when no
    /// file of the profile is in this one: the folder under which most of them
    /// have a path of the graph. At least two files must say so, or one that is
    /// two folders deep, and no other folder may have as many.
    fn find_recorded_root(&self, profile: &Profile) -> Option<String> {
        let mut files: BTreeSet<String> = BTreeSet::new();
        for frame in &profile.frames {
            let Some(file) = frame
                .file
                .as_deref()
                .and_then(clean_path)
                .filter(|f| !f.web && is_absolute(&f.path))
            else {
                continue;
            };
            if matches!(self.locate(&file), Located::Own(path, _) if self.code.has_file(&path)) {
                return None;
            }
            if !library::in_library_folder(&file.path) {
                files.insert(file.path);
            }
        }
        let mut support: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for file in &files {
            let name = file.rsplit('/').next()?;
            for known in self.code.files_ending(name) {
                if let Some(root) = file
                    .strip_suffix(known)
                    .and_then(|r| r.strip_suffix('/'))
                    .filter(|r| !r.is_empty())
                {
                    let entry = support.entry(root.to_string()).or_default();
                    *entry = (entry.0 + 1, entry.1.max(known.matches('/').count()));
                }
            }
        }
        let most = support.values().map(|(n, _)| *n).max()?;
        let mut best = support.iter().filter(|(_, (n, _))| *n == most);
        let (root, (files, deep)) = best.next()?;
        (best.next().is_none() && (*files > 1 || *deep > 1)).then(|| root.clone())
    }

    /// True when the file was certainly not written since the recording.
    fn is_untouched(&self, path: &str) -> bool {
        match (self.recorded_at, self.sources.written_at(path)) {
            (Some(recorded), Some(written)) => written <= recorded,
            _ => false,
        }
    }

    /// True when the file holds more definitions of this name than the graph has
    /// symbols, so the one that is meant may be missing there.
    fn has_unknown_twin(&mut self, path: &str, name: &str) -> bool {
        let known = self.code.named_in(path, name).len();
        if !self.counted.contains_key(path) {
            let counts = self
                .sources
                .lines(path)
                .map(|lines| definitions(lines, language(path)))
                .unwrap_or_default();
            self.counted.insert(path.to_string(), counts);
        }
        let count = self.counted[path].get(name).copied().unwrap_or(0);
        count > known
    }

    // -- By file and line ---------------------------------------------------

    /// The symbol of a frame in a file of the repository. `web`: the browser got
    /// the file from a server that may have rewritten it, so its lines mean nothing.
    fn in_file(&mut self, path: &str, frame: &Frame, web: bool) -> Option<(u32, How)> {
        let language = language(path);
        let name = names::parse(language, &frame.name);
        let module = self.code.module(path);
        if name.top_level {
            return module.map(|m| (m, How::Line));
        }
        let line = frame.start.or(frame.line).filter(|_| !web).map(i64::from);
        let around = line.map(|l| self.code.around(path, l)).unwrap_or_default();
        if around.len() > CROWDED {
            return None;
        }
        if name.inside {
            let line = line?;
            if language == Language::JavaScript {
                // V8 and Firefox see a file of CommonJS as a function without a name that starts with it.
                if line == 1 && frame.start == Some(1) && frame.column == Some(0) {
                    return module.map(|m| (m, How::Line));
                }
                return self
                    .around_position(path, &around, line, frame)
                    .map(|s| (s, How::Around));
            }
            let outer: &[String] = if language == Language::Go {
                name.parts.get(1..)?
            } else {
                &name.parts
            };
            if outer.is_empty()
                || (language == Language::Go && outer.len() == 1 && outer[0] == "init" && around.is_empty())
            {
                return around
                    .first()
                    .copied()
                    .or_else(|| self.code.holder(path, line))
                    .map(|s| (s, How::Around));
            }
            // Go names a closure of an inlined function after both functions.
            let named = |s: &u32| match language {
                Language::Go => outer.contains(&self.code.symbol(*s).name),
                _ => self.code.symbol(*s).name == name.last(),
            };
            return around.into_iter().find(named).map(|s| (s, How::Around));
        }
        let wanted = name.last().to_string();
        if let Some(hit) = around.iter().copied().find(|s| self.agrees(*s, language, &name)) {
            return Some((hit, How::Line));
        }
        if let Some(line) = line {
            if let Some(first) = around.first().copied() {
                // V8 calls a constructor by the name of its class.
                let symbol = self.code.symbol(first);
                let class = symbol.qualified_name.rsplit('.').nth(1);
                if symbol.name == "constructor" && class == Some(wanted.as_str()) {
                    return Some((first, How::Line));
                }
            }
            // A class without a constructor, or the body of a Python class while it is read.
            if let Some(class) = self.code.type_around(path, line, &wanted) {
                return Some((class, How::Line));
            }
            // A function the graph has no symbol for, which the text shows to begin there.
            let written = language == Language::JavaScript
                && frame.start.is_some()
                && self
                    .sources
                    .line(path, line)
                    .is_some_and(|text| has_word(text, &wanted) || begins_without_name(text, frame));
            if written {
                return self
                    .around_position(path, &around, line, frame)
                    .map(|s| (s, How::Around));
            }
        }
        let same: Vec<u32> = self
            .code
            .named_in(path, &wanted)
            .into_iter()
            .filter(|s| self.agrees(*s, language, &name))
            .collect();
        let [one] = same.as_slice() else { return None };
        if self.has_unknown_twin(path, &wanted) {
            return None;
        }
        match line {
            None => Some((*one, How::Name)),
            Some(_) if self.is_untouched(path) => None,
            Some(_) => Some((*one, How::Moved)),
        }
    }

    /// True when the name of the symbol, and its class where the profiler says it, are those of the frame.
    fn agrees(&self, symbol: u32, language: Language, name: &Name) -> bool {
        let symbol = self.code.symbol(symbol);
        if symbol.name.trim_start_matches('#') != name.last() {
            return false;
        }
        let parts = match language {
            Language::Python => name.parts.as_slice(),
            // Without the package. A function literal inside a method has no class in front.
            Language::Go if name.parts.len() > 2 => &name.parts[1..],
            _ => return true,
        };
        let tail = parts.join(".");
        symbol.qualified_name == tail || symbol.qualified_name.ends_with(&format!(".{tail}"))
    }

    /// The symbol whose text holds a function of JavaScript that begins at a line
    /// and column. `None` when the line holds more than the columns can tell apart.
    fn around_position(&mut self, path: &str, around: &[u32], line: i64, frame: &Frame) -> Option<u32> {
        for symbol in around {
            let s = self.code.symbol(*symbol);
            if s.start_line < line && line < s.end_line {
                return Some(*symbol);
            }
            if self.holds_column(path, s, line, frame.column?)? {
                return Some(*symbol);
            }
        }
        // `export const list = withUser(async () => {`: the constant begins on this line too.
        for constant in self.code.constants_at(path, line) {
            let s = self.code.symbol(constant);
            if frame.column.and_then(|at| self.holds_column(path, s, line, at)) == Some(true) {
                return Some(constant);
            }
        }
        self.code.holder(path, line)
    }

    /// Whether a column of the first or last line of a symbol is inside its text.
    fn holds_column(&mut self, path: &str, symbol: &SymbolRec, line: i64, column: u32) -> Option<bool> {
        let column = column as usize;
        let units = |text: &str| text.encode_utf16().count();
        let first = symbol.body.lines().next().filter(|l| !l.trim().is_empty())?;
        let mut from = 0;
        if symbol.start_line == line {
            let text = self.sources.line(path, line)?;
            let mut places = text.match_indices(first);
            let (at, _) = places.next()?;
            if places.next().is_some() {
                return None;
            }
            from = units(&text[..at]);
            if column < from {
                return Some(false);
            }
        }
        if symbol.end_line == line {
            if symbol.body.len() >= BODY_CAP {
                return None;
            }
            return Some(column < from + units(symbol.body.lines().last()?));
        }
        Some(true)
    }

    // -- By name ------------------------------------------------------------

    /// A Go function whose file is not in the profile, by its package.
    fn by_package(&mut self, frame: &Frame) -> Option<Found> {
        let name = names::parse(Language::Go, &frame.name);
        let (package, rest) = name.parts.split_first()?;
        let folder = self.code.go_folder(package).filter(|_| !rest.is_empty())?;
        let tail = rest.join(".");
        let here = |s: &u32| {
            let symbol = self.code.symbol(*s);
            let file = symbol.file_path.strip_prefix(folder.as_str());
            let same_kind = (symbol.kind == argus_core::kind::METHOD) == (rest.len() > 1);
            same_kind
                && file.is_some_and(|f| f.ends_with(".go") && !f.contains('/'))
                && symbol.qualified_name.ends_with(&format!(".{tail}"))
        };
        let same: Vec<u32> = self.code.named(name.last()).filter(here).collect();
        Some(self.only(&same, name.inside))
    }

    /// `com.acme.shop.Cart.total`: at least three parts must be those of one symbol.
    fn by_qualified_name(&mut self, frame: &Frame) -> Option<Found> {
        let name = names::parse(Language::Other, &frame.name);
        if name.parts.len() < 3 {
            return None;
        }
        let ends = |qualified: &str, wanted: &[String]| {
            let mut parts: Vec<&str> = qualified.split('.').collect();
            // The file and the class in it often have one name.
            parts.dedup();
            let mut wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
            wanted.dedup();
            parts.ends_with(&wanted)
        };
        let here = |s: &u32| {
            let symbol = self.code.symbol(*s);
            !matches!(language(&symbol.file_path), Language::Rust | Language::Go)
                && ends(&symbol.qualified_name, &name.parts)
        };
        let same: Vec<u32> = self.code.named(name.last()).filter(here).collect();
        if !same.is_empty() {
            return Some(self.only(&same, name.inside));
        }
        // The class is known, the function in it is not.
        let class = &name.parts[..name.parts.len() - 1];
        let known = class.len() > 2
            && self
                .code
                .types_named(&class[class.len() - 1])
                .iter()
                .any(|t| ends(&self.code.symbol(*t).qualified_name, class));
        known.then(|| Found::own(None, None))
    }

    /// The one symbol that fits, or own code without a symbol.
    fn only(&mut self, same: &[u32], inside: bool) -> Found {
        let [one] = same else { return Found::own(None, None) };
        let symbol = self.code.symbol(*one);
        if self.has_unknown_twin(&symbol.file_path, &symbol.name) {
            return Found::own(Some(&symbol.file_path), None);
        }
        let how = if inside { How::Around } else { How::Name };
        let mut found = Found::own(Some(&symbol.file_path), Some((*one, how)));
        found.lines = false;
        found
    }

    // -- Rust ---------------------------------------------------------------

    /// A Rust function. `None` when it is not of a crate of this repository.
    fn find_rust(&mut self, name: &RustName, frame: &Frame, file: Option<&CleanPath>) -> Option<Found> {
        let path = match file.map(|f| self.locate(f)) {
            Some(Located::Own(path, true)) if self.code.has_file(&path) => Some(path),
            // A crate of this name from the registry. The sources of the standard
            // library say nothing: the file is that of code inlined into the function.
            Some(_) if file.is_some_and(|f| library::in_library_folder(&f.path) && !library::of_rust(&f.path)) => {
                return None
            }
            _ => None,
        };
        let is_own = |p: &[String]| p.first().is_some_and(|c| self.code.is_crate(c));
        let front = [&name.module, &name.owner, &name.path]
            .into_iter()
            .find(|p| !p.is_empty())?;
        let own_front = is_own(front) && !(name.by_reference && has_blanket(&name.of_trait));
        let own_trait = is_own(&name.of_trait);
        if !own_front && !own_trait && !(name.unclear && path.is_some()) {
            return None;
        }
        let wanted = name.path.last()?.clone();
        if let (Some(path), Some(line)) = (&path, frame.line.or(frame.start)) {
            let around = self.code.around(path, i64::from(line));
            let hit = around.into_iter().find(|s| self.code.symbol(*s).name == wanted);
            let how = if name.inside { How::Around } else { How::Line };
            if let Some(hit) = hit {
                return Some(Found::own(Some(path), Some((hit, how))));
            }
            // The graph and the line disagree; a name alone must not overrule that.
            return Some(Found::own(Some(path), None));
        }
        let hit = self.rust_by_path(name, own_front);
        if hit.is_none() && !name.of_trait.is_empty() && !own_trait && path.is_none() {
            // `<shop::Row as core::slice::sort::SmallSort>::sort`: the library has the
            // trait for every type, unless a block here says otherwise.
            let here = |s: u32| {
                self.code.symbol(s).kind == argus_core::kind::METHOD
                    && self.code.in_crate(&front[0], &self.code.symbol(s).file_path)
            };
            if !self.code.named(&wanted).any(here) {
                return None;
            }
        }
        let found = hit.map(|(s, how)| {
            (
                s,
                if name.inside && how == How::Name {
                    How::Around
                } else {
                    how
                },
            )
        });
        let file = found.map(|(s, _)| self.code.symbol(s).file_path.clone()).or(path);
        let mut found = Found::own(file.as_deref(), found);
        found.lines = false;
        Some(found)
    }

    /// The method of a Rust name, or the type when the compiler derived it.
    fn rust_by_path(&mut self, name: &RustName, own_front: bool) -> Option<(u32, How)> {
        if name.unclear {
            return if own_front { self.in_numbered_block(name) } else { None };
        }
        if !own_front {
            return self.method_of_foreign_type(name);
        }
        if name.owner.is_empty() {
            let (last, modules) = name.path[1..].split_last()?;
            let files = self.code.module_files(&name.path[0], modules);
            let hits: Vec<(String, i64)> = files
                .iter()
                .flat_map(|(file, deep)| self.written(file, last, |w| is_path(w, &modules[*deep..])))
                .collect();
            return self.symbol_written_at(&hits, name);
        }
        let (krate, modules) = match name.module.split_first() {
            Some((krate, modules)) => (krate, modules),
            None => (&name.owner[0], name.owner.get(1..name.owner.len() - 1)?),
        };
        let files = self.code.module_files(krate, modules);
        let mut near = Vec::new();
        let mut far = Vec::new();
        for (path, line, inner) in self.methods(krate, name) {
            match files.iter().find(|(f, _)| *f == path) {
                Some((_, deep)) => near.push((path, line, inner == modules[*deep..])),
                None => far.push((path, line)),
            }
        }
        // Two types of one name in two modules of one file.
        if near.len() > 1 && !name.arguments {
            near.retain(|(_, _, same_module)| *same_module);
        }
        let near: Vec<(String, i64)> = near.into_iter().map(|(path, line, _)| (path, line)).collect();
        // Another type with the same name: then only the blocks beside the type count.
        let owner = name.owner.last()?;
        let types: BTreeSet<&str> = self
            .code
            .types_named(owner)
            .iter()
            .map(|t| self.code.symbol(*t).file_path.as_str())
            .collect();
        let types: Vec<&str> = types.into_iter().filter(|f| self.code.in_crate(krate, f)).collect();
        // A type the graph does not know was written by a macro.
        let only_type = types.is_empty() || types.len() == 1 && files.iter().any(|(f, _)| f == types[0]);
        match (near.len(), far.len()) {
            (1, 0) => self.symbol_written_at(&near, name),
            (1, _) if !only_type && !name.arguments => self.symbol_written_at(&near, name),
            (0, 1) if only_type => self.symbol_written_at(&far, name),
            (0, n) if !name.of_trait.is_empty() && (n == 0 || !only_type) => {
                self.default_method(name).or_else(|| self.derived(name, &files))
            }
            _ => None,
        }
    }

    /// File, line and modules inside the file of the methods with this name in
    /// blocks for this type and trait, in all files of a crate that have a method
    /// of that name.
    fn methods(&mut self, krate: &str, name: &RustName) -> Vec<(String, i64, Vec<String>)> {
        let (Some((last, functions)), Some(owner)) = (name.path.split_last(), name.owner.last()) else {
            return Vec::new();
        };
        let wanted = name.of_trait.last().map_or("", String::as_str);
        let files: BTreeSet<&str> = self
            .code
            .named(last)
            .map(|s| self.code.symbol(s).file_path.as_str())
            .collect();
        let files: Vec<&str> = files.into_iter().filter(|f| self.code.in_crate(krate, f)).collect();
        let fits = |within: &[Block]| {
            let rest = within.iter().position(|b| {
                matches!(
                    b,
                    Block::Impl { .. } | Block::Trait(_) | Block::Macro | Block::Function(_)
                )
            });
            let Some((
                Block::Impl {
                    kind,
                    of_trait,
                    by_reference,
                },
                rest,
            )) = rest.and_then(|at| within[at..].split_first())
            else {
                return false;
            };
            kind == owner && of_trait == wanted && *by_reference == name.by_reference && is_path(rest, functions)
        };
        let mut out = Vec::new();
        for file in files {
            for definition in self.outline(file).named(last).iter().filter(|d| fits(&d.within)) {
                let modules = definition.within.iter().map_while(|b| match b {
                    Block::Module(name) => Some(name.clone()),
                    _ => None,
                });
                out.push((file.to_string(), definition.line, modules.collect()));
            }
        }
        out
    }

    fn outline(&mut self, path: &str) -> &Outline {
        if !self.outlines.contains_key(path) {
            let outline = self.sources.lines(path).map(Outline::of).unwrap_or_default();
            self.outlines.insert(path.to_string(), outline);
        }
        &self.outlines[path]
    }

    /// Where a file defines functions with this name in blocks that fit.
    fn written(&mut self, path: &str, name: &str, fits: impl Fn(&[Block]) -> bool) -> Vec<(String, i64)> {
        let found = self.outline(path).named(name).iter().filter(|d| fits(&d.within));
        found.map(|d| (path.to_string(), d.line)).collect()
    }

    /// The symbol of the one function that fits. The graph may hold none for it:
    /// of two methods with one qualified name it keeps the first.
    fn symbol_written_at(&self, hits: &[(String, i64)], name: &RustName) -> Option<(u32, How)> {
        let [(path, line)] = hits else { return None };
        let hit = self.code.around(path, *line).first().copied()?;
        (Some(&self.code.symbol(hit).name) == name.path.last()).then_some((hit, How::Name))
    }

    /// `shop::matrix::{impl#2}::mul`: the only function of that name in the blocks of the module.
    fn in_numbered_block(&mut self, name: &RustName) -> Option<(u32, How)> {
        let (last, modules) = name.path.get(1..)?.split_last()?;
        let files = self.code.module_files(&name.path[0], modules);
        let in_block = |within: &[Block]| {
            let names: Vec<Block> = within
                .iter()
                .take_while(|b| matches!(b, Block::Module(_)))
                .cloned()
                .collect();
            matches!(within.get(names.len()), Some(Block::Impl { .. })) && within.len() == names.len() + 1
        };
        let mut hits = Vec::new();
        for (file, deep) in &files {
            let wanted = &modules[*deep..];
            hits.extend(self.written(file, last, |w| in_block(w) && is_path(&w[..w.len() - 1], wanted)));
        }
        self.symbol_written_at(&hits, name)
    }

    /// `<f64 as shop::matrix::Scalar>::zero`: a trait of this repository on a type of others.
    fn method_of_foreign_type(&mut self, name: &RustName) -> Option<(u32, How)> {
        let hits = self.methods(name.of_trait.first()?, name);
        if hits.is_empty() {
            return self.default_method(name);
        }
        let hits: Vec<(String, i64)> = hits.into_iter().map(|(path, line, _)| (path, line)).collect();
        self.symbol_written_at(&hits, name)
    }

    /// The method a trait of this repository gives to every type that has none of its own.
    fn default_method(&mut self, name: &RustName) -> Option<(u32, How)> {
        if !name.of_trait.first().is_some_and(|c| self.code.is_crate(c)) {
            return None;
        }
        let (of_trait, modules) = name.of_trait[1..].split_last()?;
        let (last, functions) = name.path.split_last()?;
        let mut hits = Vec::new();
        for (file, deep) in self.code.module_files(&name.of_trait[0], modules) {
            let before = modules[deep..].len();
            hits.extend(self.written(&file, last, |w| {
                let of_this = matches!(w.get(before), Some(Block::Trait(t)) if t == of_trait);
                // A macro that writes blocks for this trait may have written this one.
                let by_macro = w.contains(&Block::Macro)
                    && w.iter()
                        .any(|b| matches!(b, Block::Impl { of_trait: t, .. } if t == of_trait));
                by_macro || (of_this && is_path(&w[..before], &modules[deep..]) && is_path(&w[before + 1..], functions))
            }));
        }
        self.symbol_written_at(&hits, name)
    }

    /// The type itself, for code the compiler wrote for it. Its `#[derive(...)]` must name the trait.
    fn derived(&mut self, name: &RustName, files: &[(String, usize)]) -> Option<(u32, How)> {
        let (owner, of_trait) = (name.owner.last()?, name.of_trait.last()?);
        let in_files = |t: &u32| files.iter().any(|(f, _)| *f == self.code.symbol(*t).file_path);
        let same: Vec<u32> = self.code.types_named(owner).iter().copied().filter(in_files).collect();
        let [one] = same.as_slice() else { return None };
        let symbol = self.code.symbol(*one);
        // The attribute stands above the type or at the begin of its text.
        let first = symbol.start_line.saturating_sub(12).max(1);
        let lines = self.sources.part(&symbol.file_path, first, symbol.start_line.max(1))?;
        let above = lines
            .iter()
            .rev()
            .skip(1)
            .take_while(|l| !l.trim().is_empty() && !l.trim_end().ends_with(['}', ';']));
        let inside = symbol
            .body
            .lines()
            .take_while(|l| !l.contains("struct ") && !l.contains("enum "));
        let text: String = above.map(String::as_str).chain(inside).collect::<Vec<_>>().join("\n");
        (text.contains("derive") && has_word(&text, of_trait)).then_some((*one, How::Derived))
    }
}

/// True when the blocks are the modules, types without a trait, and functions of a path.
fn is_path(within: &[Block], path: &[String]) -> bool {
    within.len() == path.len()
        && within.iter().zip(path).all(|(block, part)| match block {
            Block::Module(name) | Block::Function(name) | Block::Trait(name) => name == part,
            Block::Impl { kind, of_trait, .. } => of_trait.is_empty() && kind == part,
            Block::Macro => false,
        })
}

/// Traits the standard library implements for references to any type that has
/// them: `<&Cart as Debug>::fmt` is its code, not the repository's.
fn has_blanket(of_trait: &[String]) -> bool {
    let standard = matches!(of_trait.first().map(String::as_str), Some("core" | "std" | "alloc"));
    let by_hand = of_trait.iter().any(|p| p == "arith" || p == "bit")
        || of_trait.last().is_some_and(|t| t == "IntoIterator" || t == "From");
    standard && !by_hand
}

/// A name of Rust that starts in the standard library or in a type that is no path.
fn is_rust_library(name: &RustName) -> bool {
    let front = [&name.module, &name.owner, &name.path]
        .into_iter()
        .find(|p| !p.is_empty());
    name.unclear
        || front
            .and_then(|p| p.first())
            .is_some_and(|c| matches!(c.as_str(), "core" | "std" | "alloc" | "str" | "hashbrown"))
}

/// A path as the profile gives it, made comparable.
struct CleanPath {
    path: String,
    /// It was loaded over the network: the server may have changed its lines.
    web: bool,
}

/// `None` for what is no file: `node:fs`, `<string>`, `<autogenerated>`.
fn clean_path(file: &str) -> Option<CleanPath> {
    let (mut path, mut web) = (file.to_string(), false);
    if let Some(rest) = file.strip_prefix("file://") {
        path = percent_decoded(rest);
    } else if let Some((scheme, rest)) = file.split_once("://") {
        if !matches!(
            scheme,
            "http" | "https" | "webpack" | "webpack-internal" | "vite" | "app" | "turbopack"
        ) {
            return None;
        }
        web = true;
        let after_host = rest.split_once('/').map_or("", |(_, path)| path);
        path = percent_decoded(after_host.split(['?', '#']).next().unwrap_or_default());
        path = path.trim_start_matches('/').to_string();
    } else if file.starts_with('<') || file.starts_with("node:") || file.is_empty() {
        return None;
    }
    if path.contains('\\') && !path.contains('/') || path.get(1..3) == Some(":\\") {
        path = path.replace('\\', "/");
    }
    // `/C:/work/app.js` of a file URL on Windows
    if path.starts_with('/') && path.get(2..4) == Some(":/") {
        path.remove(0);
    }
    if path.split('/').any(|p| p == "." || p == "..") {
        let absolute = path.starts_with('/');
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
            if part == ".." {
                parts.pop();
            } else {
                parts.push(part);
            }
        }
        path = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
    }
    (!path.is_empty()).then_some(CleanPath { path, web })
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten();
        match code.and_then(|c| u8::from_str_radix(c, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.get(1..3) == Some(":/")
}

/// A folder with forward slashes and none at the end.
fn folder_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    text.trim_end_matches('/').to_string()
}

// ---------------------------------------------------------------------------
// Adding up
// ---------------------------------------------------------------------------

/// What is known of the calls above a node.
#[derive(Clone, Copy, Default)]
struct Above {
    /// The innermost call of own code.
    own: Option<u32>,
    /// The library call that this one made and that led here.
    library: Option<u32>,
    /// The innermost own function with a symbol, and the one before it with another symbol.
    symbol: Option<u32>,
    caller: Option<u32>,
}

#[derive(Default)]
struct Sums {
    own: f64,
    here: f64,
    total: f64,
    library: BTreeMap<String, f64>,
    callers: BTreeMap<u32, f64>,
    lines: BTreeMap<i64, f64>,
    moved: bool,
    derived: bool,
}

fn add_up(profile: &Profile, found: &[Found], mut finder: Finder) -> Mapped {
    let names: Vec<String> = profile.frames.iter().map(library::name).collect();
    let code = &finder.code;
    let is_constant = |s: u32| code.symbol(s).kind == argus_core::kind::CONSTANT;
    let is_module = |s: u32| !is_callable(code.symbol(s)) && !is_constant(s);
    let mut sums: BTreeMap<u32, Sums> = BTreeMap::new();
    let mut above: Vec<Above> = Vec::with_capacity(profile.nodes.len());
    // The calls that lead to the current node, and how often each symbol is among them.
    let mut open: Vec<u32> = Vec::new();
    let mut active: HashMap<u32, u32> = HashMap::new();
    let (mut own, mut mapped, mut own_lines, mut mapped_lines, mut unnamed) = (0.0, 0.0, 0.0, 0.0, 0.0);
    // Weight that ended under each own call, to find the most common way.
    let mut ended: HashMap<u32, f64> = HashMap::new();
    for (i, node) in profile.nodes.iter().enumerate() {
        let i = i as u32;
        while open.last().is_some_and(|o| *o != node.parent || i == 0) {
            if let Some(symbol) = open
                .pop()
                .and_then(|o| found[profile.nodes[o as usize].frame as usize].symbol)
            {
                if let Some(n) = active.get_mut(&symbol) {
                    *n -= 1;
                }
            }
        }
        let this = &found[node.frame as usize];
        let mut now = if i == 0 {
            Above::default()
        } else {
            above[node.parent as usize]
        };
        if this.place == Place::Own {
            if let Some(symbol) = this.symbol {
                let seen = active.entry(symbol).or_default();
                if *seen == 0 {
                    sums.entry(symbol).or_default().total += node.total;
                }
                *seen += 1;
                let entry = sums.entry(symbol).or_default();
                entry.moved |= this.how == Some(How::Moved);
                entry.derived |= this.how == Some(How::Derived);
                if now.symbol != Some(symbol) {
                    now.caller = now.symbol.filter(|s| !is_module(*s));
                }
                now.symbol = Some(symbol);
            }
            (now.own, now.library) = (Some(i), None);
        } else if now.own.is_some() && now.library.is_none() && i != 0 {
            now.library = Some(i);
        }
        above.push(now);
        open.push(i);

        if node.own <= 0.0 {
            continue;
        }
        if has_no_name(&profile.frames[node.frame as usize]) {
            unnamed += node.own;
        }
        let Some(owner) = now.own else { continue };
        own += node.own;
        let at = &found[profile.nodes[owner as usize].frame as usize];
        let in_own = owner == i;
        if in_own {
            own_lines += node.own;
        }
        let Some(symbol) = at.symbol else { continue };
        mapped += node.own;
        let entry = sums.entry(symbol).or_default();
        entry.here += node.own;
        *ended.entry(owner).or_default() += node.own;
        if in_own {
            mapped_lines += node.own;
            entry.own += node.own;
        }
        if let Some(call) = now.library {
            let name = &names[profile.nodes[call as usize].frame as usize];
            *entry.library.entry(name.clone()).or_default() += node.own;
        }
        if let Some(caller) = now.caller {
            *entry.callers.entry(caller).or_default() += node.own;
        }
        if !at.lines {
            continue;
        }
        if profile.format == Format::CpuProfile {
            for (line, weight) in node.lines.iter().filter(|_| in_own) {
                *entry.lines.entry(i64::from(*line)).or_default() += weight;
            }
        } else if let Some(line) = profile.frames[profile.nodes[owner as usize].frame as usize].line {
            *entry.lines.entry(i64::from(line)).or_default() += node.own;
        }
    }

    let total = profile.total();
    let mut order: Vec<u32> = sums.keys().copied().collect();
    let place = |s: u32| {
        (
            &code.symbol(s).file_path,
            code.symbol(s).start_line,
            &code.symbol(s).qualified_name,
        )
    };
    order.sort_by(|a, b| {
        sums[b]
            .here
            .total_cmp(&sums[a].here)
            .then_with(|| place(*a).cmp(&place(*b)))
    });
    let shown = short_names(code, &order, |s| sums[&s].derived);
    let way = order
        .first()
        .map(|first| common_way(profile, found, &ended, *first, is_module))
        .unwrap_or_default();
    let way = way.iter().map(|s| shown[s].clone()).collect();

    let recorded_at = finder.recorded_at;
    let mut symbols = Vec::with_capacity(order.len());
    for s in &order {
        let symbol = finder.code.symbol(*s);
        let sum = sums.remove(s).unwrap_or_default();
        let worth_showing = sum.here >= SHOWN_SHARE * total && sum.here > 0.0;
        let inside = |line: i64| symbol.start_line <= line && line <= symbol.end_line;
        let outside: BTreeMap<i64, f64> = sum
            .lines
            .iter()
            .filter(|(l, _)| !inside(**l))
            .map(|(l, w)| (*l, *w))
            .collect();
        let inlined = worth_showing
            .then(|| find_inlined(&mut finder, *s, &outside, &shown))
            .flatten();
        let mut lines: Vec<LineShare> = sum
            .lines
            .iter()
            .filter(|(l, _)| inside(**l))
            .map(|(l, w)| LineShare {
                line: *l,
                weight: *w,
                text: String::new(),
            })
            .collect();
        heaviest_first(&mut lines, |l| l.weight);
        if worth_showing {
            for line in lines.iter_mut().take(1) {
                line.text = finder
                    .sources
                    .line(&symbol.file_path, line.line)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
            }
        }
        let mut library: Vec<Share> = sum
            .library
            .into_iter()
            .map(|(name, weight)| Share { name, weight })
            .collect();
        heaviest_first(&mut library, |l| l.weight);
        let name_of = |s: &u32| {
            shown
                .get(s)
                .cloned()
                .unwrap_or_else(|| finder.code.symbol(*s).name.clone())
        };
        let mut callers: Vec<Share> = sum
            .callers
            .iter()
            .map(|(s, w)| Share {
                name: name_of(s),
                weight: *w,
            })
            .collect();
        heaviest_first(&mut callers, |c| c.weight);
        let change = match (recorded_at, finder.sources.written_at(&symbol.file_path)) {
            _ if sum.moved => Change::Maybe,
            (Some(recorded), Some(written)) if written <= recorded => Change::Same,
            (Some(_), _) => Change::Maybe,
            (None, _) => Change::Unknown,
        };
        symbols.push(SymbolShare {
            id: symbol.id.clone(),
            name: shown[s].clone(),
            qualified_name: symbol.qualified_name.clone(),
            kind: symbol.kind.clone(),
            path: symbol.file_path.clone(),
            start_line: symbol.start_line,
            end_line: symbol.end_line,
            text_hash: finder.sources.hash(symbol),
            change,
            own: sum.own,
            here: sum.here,
            total: sum.total,
            library,
            callers,
            lines,
            outside: outside.values().sum(),
            inlined,
        });
    }
    let source = match symbols.first() {
        Some(first) if first.end_line - first.start_line < 60 => finder
            .sources
            .part(&first.path, first.start_line, first.end_line)
            .unwrap_or_default()
            .to_vec(),
        _ => Vec::new(),
    };

    let at: HashMap<u32, u32> = order.iter().enumerate().map(|(i, s)| (*s, i as u32)).collect();
    let frames = profile
        .frames
        .iter()
        .zip(found)
        .zip(names)
        .map(|((frame, found), library)| FrameMap {
            shown: match (found.place, found.symbol) {
                (_, Some(symbol)) => shown.get(&symbol).cloned().unwrap_or_default(),
                (Place::Library, None) => library,
                (_, None) => frame.name.clone(),
            },
            place: found.place,
            symbol: found.symbol.and_then(|s| at.get(&s).copied()),
            how: found.how,
            path: found.path.clone(),
        });
    let frames = frames.collect();
    Mapped {
        title: profile.title.clone(),
        unit: profile.unit,
        measure: profile.measure.clone(),
        samples: profile.samples,
        sampled: profile.sampled,
        recorded_at: profile.recorded_at,
        time_of_file: false,
        total,
        own,
        mapped,
        own_lines,
        mapped_lines,
        unnamed,
        recorded_root: finder.recorded_root,
        frames,
        symbols,
        way,
        source,
    }
}

/// A short name for each symbol: `total`, `Cart.total`, and the file in front
/// where two would be the same.
fn short_names(code: &Code, symbols: &[u32], derived: impl Fn(u32) -> bool) -> HashMap<u32, String> {
    let file_name = |s: &SymbolRec| s.file_path.rsplit('/').next().unwrap_or_default().to_string();
    let short = |i: u32| {
        let s = code.symbol(i);
        match s.kind.as_str() {
            argus_core::kind::METHOD => {
                let parts: Vec<&str> = s.qualified_name.rsplitn(3, '.').collect();
                match parts.as_slice() {
                    [name, class, _] => format!("{class}.{name}"),
                    _ => s.name.clone(),
                }
            }
            argus_core::kind::MODULE => format!("top level of {}", file_name(s)),
            _ if derived(i) => format!("{} (derived code)", s.name),
            _ => s.name.clone(),
        }
    };
    let mut count: HashMap<String, u32> = HashMap::new();
    for s in symbols {
        *count.entry(short(*s)).or_default() += 1;
    }
    let name = |s: &u32| {
        let name = short(*s);
        if count[&name] < 2 {
            return name;
        }
        let symbol = code.symbol(*s);
        if symbol.kind == argus_core::kind::MODULE {
            return format!("top level of {}", symbol.file_path);
        }
        let file = file_name(symbol);
        format!("{}.{name}", file.split('.').next().unwrap_or(&file))
    };
    symbols.iter().map(|s| (*s, name(s))).collect()
}

/// The way that most of the weight of a symbol came: own functions from the outside in.
fn common_way(
    profile: &Profile,
    found: &[Found],
    ended: &HashMap<u32, f64>,
    symbol: u32,
    skip: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let symbol_of = |node: u32| found[profile.nodes[node as usize].frame as usize].symbol;
    let mut ways: BTreeMap<Vec<u32>, f64> = BTreeMap::new();
    let mut nodes: Vec<(&u32, &f64)> = ended.iter().filter(|(n, _)| symbol_of(**n) == Some(symbol)).collect();
    // A way is as long as the stack is deep; the heaviest calls decide.
    nodes.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
    for (node, weight) in nodes.into_iter().take(1000) {
        let mut way = Vec::new();
        let mut at = *node;
        while at != 0 {
            if let Some(s) = symbol_of(at).filter(|s| way.last() != Some(s) && (*s == symbol || !skip(*s))) {
                way.push(s);
            }
            at = profile.nodes[at as usize].parent;
        }
        way.reverse();
        *ways.entry(way).or_default() += weight;
    }
    let best = ways
        .into_iter()
        .reduce(|best, next| if next.1 > best.1 { next } else { best });
    best.map(|(way, _)| way).unwrap_or_default()
}

/// V8 counts the lines of a function it compiled into its caller under the
/// caller's name. When one function that the caller's text calls covers all of
/// those lines, it is probably that one.
fn find_inlined(
    finder: &mut Finder,
    symbol: u32,
    outside: &BTreeMap<i64, f64>,
    shown: &HashMap<u32, String>,
) -> Option<Inlined> {
    let weight: f64 = outside.values().sum();
    let caller = finder.code.symbol(symbol);
    if weight <= 0.0 || language(&caller.file_path) != Language::JavaScript {
        return None;
    }
    let text = finder
        .sources
        .part(&caller.file_path, caller.start_line, caller.end_line)?
        .join("\n");
    let heavy: Vec<i64> = outside
        .iter()
        .filter(|(_, w)| **w >= 0.02 * weight)
        .map(|(l, _)| *l)
        .collect();
    let mut fits: BTreeSet<u32> = BTreeSet::new();
    for name in called_names(&text) {
        fits.extend(finder.code.named(name).filter(|s| {
            let f = finder.code.symbol(*s);
            *s != symbol
                && language(&f.file_path) == Language::JavaScript
                && heavy.iter().all(|l| f.start_line <= *l && *l <= f.end_line)
        }));
    }
    let (first, None) = (fits.first()?, fits.iter().nth(1)) else {
        return None;
    };
    let f = finder.code.symbol(*first);
    let (line, line_weight) = outside.iter().reduce(|a, b| if b.1 > a.1 { b } else { a })?;
    Some(Inlined {
        id: f.id.clone(),
        text_hash: finder.sources.hash(f),
        name: shown.get(first).cloned().unwrap_or_else(|| {
            short_names(&finder.code, &[*first], |_| false)
                .remove(first)
                .unwrap_or_default()
        }),
        path: f.file_path.clone(),
        start_line: f.start_line,
        end_line: f.end_line,
        weight,
        hottest: LineShare {
            line: *line,
            weight: *line_weight,
            text: finder
                .sources
                .line(&f.file_path, *line)
                .unwrap_or_default()
                .trim()
                .to_string(),
        },
    })
}

/// The words of a text that stand before an opening bracket.
fn called_names(text: &str) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    for (at, _) in text.match_indices('(') {
        let before = text[..at].trim_end_matches([' ', '?', '.', '!']);
        let start = before
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        if start < before.len() {
            out.insert(&before[start..]);
        }
    }
    out
}

/// True for a sample the profiler has no function for: the address alone, or the
/// word it writes instead. `unknown` in a file is a function of that name.
fn has_no_name(frame: &Frame) -> bool {
    let bare = frame.name.trim_matches(|c: char| "[](){}<>".contains(c));
    frame.name.starts_with("0x")
        || bare.chars().all(|c| c == '?')
        || bare.eq_ignore_ascii_case("unknown") && (bare != frame.name || frame.file.is_none())
}
