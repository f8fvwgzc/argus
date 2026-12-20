//! What the types of the version declare: whether `Basket` has a `total`.
//!
//! The files that name a type are read for its definition and for everything
//! that adds to it: `impl` blocks, receivers, extensions, base classes. "It has
//! it" is said of a name declared there, and "it has it not" only when all of
//! the type is in the files: one unknown base, an attribute or a macro that
//! could write methods, and the answer is that the files cannot tell.

use super::scan::at_the_top;
use super::source::{language, Lang, Source};
use super::words::{squash, words};
use super::Version;
use anyhow::{bail, Result};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

/// Steps from a type to its bases, and on to theirs.
const STEPS: usize = 8;
/// Types looked for at once, and files read at once.
const TYPES: usize = 400;
const FILES: usize = 100;
/// Files of one module that are read for a name.
const MODULE_FILES: usize = 40;

/// What well-known derives, traits and base classes bring along without it being
/// written down. A name with `*` is the beginning of some that are there in one
/// language or version and not in another.
const BRINGS: [(&str, &str); 26] = [
    (
        "Send Sync Unpin Sized Copy Eq Drop From Into TryFrom FromStr AsRef AsMut Borrow BorrowMut Index IndexMut Add Sub Mul \
         Div Rem Neg Not AddAssign SubAssign object ABC Protocol Generic ABCMeta EnumMeta",
        "",
    ),
    ("Debug", "fmt"),
    ("Display", "fmt to_string"),
    ("Default", "default"),
    ("Clone", "clone clone_from"),
    ("PartialEq", "eq ne"),
    ("PartialOrd", "partial_cmp lt le gt ge"),
    ("Ord", "cmp max min clamp"),
    ("Hash", "hash hash_slice"),
    ("Serialize", "serialize"),
    ("Deserialize", "deserialize"),
    ("JsonSchema", "schema_name json_schema schema_id* inline_schema* is_referenceable*"),
    (
        "Parser",
        "parse try_parse parse_from try_parse_from update_from try_update_from command command_for_update augment_* from_* \
         update_* group_id*",
    ),
    ("Args Subcommand", "augment_* from_* update_* group_id* has_subcommand*"),
    ("ValueEnum", "value_variants to_possible_value from_str"),
    // Of Rust, of scripts and of Java.
    ("Error TypeError RangeError", "from* source* description* cause* name* message* stack* capture* get* print*"),
    (
        "Exception BaseException RuntimeException ValueError KeyError RuntimeError OSError LookupError",
        "args* with_traceback* add_note* get* print*",
    ),
    ("Enum IntEnum StrEnum Flag IntFlag", "name* value* ordinal* compareTo*"),
    ("NamedTuple", "count index"),
    ("TypedDict", "get* keys* values* items* update* pop* setdefault* copy* clear*"),
    (
        "BaseModel",
        "model_* dict json copy parse_obj parse_raw parse_file construct schema schema_json validate from_orm \
         update_forward_refs",
    ),
    ("Comparable Serializable Cloneable Runnable", "compareTo* run*"),
    ("Closeable AutoCloseable", "close"),
    ("Mutex RWMutex", "Lock Unlock TryLock RLock* RUnlock* TryRLock* RLocker*"),
    // What every class of Java has, and every class of a script as a function.
    ("Object", "equals hashCode toString getClass notify notifyAll wait clone finalize"),
    ("Function", "name length prototype constructor call apply bind toString hasOwnProperty valueOf"),
];

/// What the standard library of Rust gives to every type, or to nearly every one.
const OF_ALL_IN_RUST: &str = "from into try_from try_into borrow borrow_mut to_owned to_string clone_into type_id";

/// Attributes and decorators that add no name somebody could call.
pub(super) const HARMLESS: &str =
    "serde schemars cfg cfg_attr allow warn deny expect forbid doc must_use non_exhaustive repr inline deprecated \
    command arg clap group value error from source default test ignore automatically_derived rustfmt clippy cold path \
    async_trait track_caller no_mangle strum final runtime_checkable total_ordering unique dataclass define frozen \
    Override Deprecated SuppressWarnings FunctionalInterface";
/// Words between an attribute and the type it belongs to.
pub(super) const MODIFIERS: &str =
    "pub unsafe export default abstract final public private protected internal static sealed partial open \
    data inner const declare async strictfp";
/// The words that define a type with a name and braces.
pub(super) const KINDS: &str =
    "struct enum union trait class interface protocol record object extension namespace actor";
/// Words in the head of a type that are none of its bases.
pub(super) const IN_HEADS: &str =
    "extends implements with permits public private protected virtual final sealed const typename";
/// Words before a name at the top of a file that define it there.
pub(super) const DEFINES: &str =
    "fn def func function fun class struct enum union trait interface type const static let var val mod record";
/// Files that make types for code in other languages, where nobody sees them.
const MAKES_TYPES: [&str; 6] = [".proto", ".graphql", ".gql", ".prisma", ".thrift", ".ipynb"];

pub(super) fn listed(list: &str, word: &str) -> bool {
    !word.is_empty() && list.split_ascii_whitespace().any(|w| w == word)
}

/// `self` and the like inside a type: what follows is a name of the type.
pub(super) const OWN: &str = "self cls this Self super";

/// What is known about the member of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Member {
    Has,
    /// All of the type is in the files, and it is not there.
    HasNot,
    /// The type is defined here, but that is not all there is to it.
    Unknown,
    /// No file defines such a type.
    NoType,
}

/// All definitions of one name, taken together: the text does not say which
/// of them it means.
#[derive(Debug, Default)]
pub(super) struct Type {
    pub defined: bool,
    /// Something of it cannot be seen in the files.
    pub open: bool,
    /// It was read without knowing the language well. That is enough for a name
    /// that stands nowhere at all.
    pub rough: bool,
    pub rust: bool,
    pub declares: HashSet<String>,
    /// Wanted names that stand in it as something else, or in another
    /// spelling, as [`squash`] writes them.
    pub near: HashSet<String>,
    /// Bases to look for in the files, and those that come from elsewhere.
    pub bases: BTreeSet<String>,
    pub foreign: BTreeSet<String>,
}

/// What the version calls its own, to tell it from what comes from elsewhere.
#[derive(Debug, Default)]
pub(super) struct Own {
    /// Folders, files without their endings, and packages, as code writes them.
    pub modules: HashSet<String>,
    /// Packages as their manifests write them.
    pub packages: HashSet<String>,
}

impl Own {
    fn new(paths: &[String], packages: HashSet<String>) -> Own {
        let mut modules: HashSet<String> = packages.iter().map(|p| p.replace('-', "_")).collect();
        for path in paths {
            let mut parts = path.rsplit('/');
            let stem = parts.next().map(|file| file.split('.').next().unwrap_or(file));
            modules.extend(stem.into_iter().chain(parts).map(|m| m.replace('-', "_")));
        }
        Own { modules, packages }
    }

    /// Whether `path` is imported from a module of this version, as Go writes
    /// it. Nothing when no manifest says what they are called.
    pub(super) fn in_go(&self, path: &str) -> Option<bool> {
        let mut go = self
            .packages
            .iter()
            .filter(|p| p.contains('/') && !p.starts_with('@'))
            .peekable();
        go.peek()?;
        Some(go.any(|p| {
            path.strip_prefix(p.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }))
    }
}

#[derive(Default)]
pub(super) struct Types {
    /// What is looked for: names of members.
    pub names: HashSet<String>,
    pub squashed: HashSet<String>,
    pub types: BTreeMap<String, Type>,
    asked: HashSet<String>,
    /// Traits that every type of a kind has (`impl<T> Shout for T`).
    blanket: BTreeSet<String>,
    pub own: Own,
    /// Names that the files of a module declare.
    in_modules: HashSet<(String, String)>,
    /// Everything was read. Without that, no type is known to lack something.
    whole: bool,
}

impl Types {
    /// Look for `wanted`, each a thing and the name on it. Of a type that was
    /// not read to the end before `until`, nothing more is known than its name.
    pub(super) fn read<'a>(
        version: Version,
        paths: &[String],
        wanted: impl Iterator<Item = (&'a str, &'a str)>,
        until: Instant,
    ) -> Types {
        let wanted: BTreeSet<(&str, &str)> = wanted.collect();
        let mut types = Types::default();
        types.names = wanted.iter().map(|(_, name)| name.to_string()).collect();
        types.squashed = types.names.iter().map(|n| squash(n.as_bytes())).collect();
        // Without the names of the packages more is taken for foreign.
        let packages = if wanted.is_empty() {
            None
        } else {
            packages(version, until).ok()
        };
        types.own = Own::new(paths, packages.unwrap_or_default());
        if !wanted.is_empty() {
            types.whole = types.look(version, paths, &wanted, until).is_ok();
        }
        types
    }

    fn look(
        &mut self,
        version: Version,
        paths: &[String],
        wanted: &BTreeSet<(&str, &str)>,
        until: Instant,
    ) -> Result<()> {
        let of = wanted.iter().map(|(of, _)| of.to_string()).filter(|of| can_be_type(of));
        self.follow(version, of.collect(), until)?;
        // A trait for every type is looked for only when something is missing.
        self.whole = true;
        let missing = |(of, name): &(&str, &str)| self.member(of, name, true) == Member::HasNot && self.types[*of].rust;
        if wanted.iter().any(missing) {
            self.blanket = blanket_traits(version, until)?;
            self.follow(version, self.blanket.clone(), until)?;
        }
        self.look_in_modules(version, paths, wanted, until)
    }

    /// True when a file or a folder of the version is called `name`.
    pub(super) fn knows_module(&self, name: &str) -> bool {
        self.own.modules.contains(name) || ["crate", "self", "super"].contains(&name)
    }

    /// Note which of the wanted names stand at the top of a module that is
    /// called like the thing before them: `pay::total` in `pay.rs`.
    fn look_in_modules(
        &mut self,
        version: Version,
        paths: &[String],
        wanted: &BTreeSet<(&str, &str)>,
        until: Instant,
    ) -> Result<()> {
        let mut files: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let of: HashSet<&str> = wanted.iter().map(|(of, _)| *of).filter(|of| !can_be_type(of)).collect();
        for path in paths.iter().filter(|p| language(p).is_some()) {
            let Some(module) = module_of(path).and_then(|m| of.get(m.as_str()).copied()) else {
                continue;
            };
            files.entry(module).or_default().push(path);
        }
        for (module, files) in files {
            // A name that so many files share says nothing.
            if files.len() > MODULE_FILES {
                continue;
            }
            let names: HashSet<&str> = wanted
                .iter()
                .filter(|(of, _)| *of == module)
                .map(|(_, name)| *name)
                .collect();
            read_files(version, version.head, &files, until, &mut |path, text| {
                if let Some(lang) = language(path) {
                    let there = at_the_top(&Source::new(text, lang), &names);
                    self.in_modules
                        .extend(there.into_iter().map(|name| (module.to_string(), name.to_string())));
                }
            })?;
        }
        Ok(())
    }

    /// Read what the files say about these types, and about their bases.
    fn follow(&mut self, version: Version, mut ask: BTreeSet<String>, until: Instant) -> Result<()> {
        for _ in 0..STEPS {
            ask.retain(|name| !self.asked.contains(name));
            if ask.is_empty() {
                break;
            }
            if ask.len() > TYPES {
                bail!("too many types");
            }
            let ask_for: HashSet<&str> = ask.iter().map(String::as_str).collect();
            each_file(version, &ask, until, &mut |path, text| {
                if let Some(lang) = language(path) {
                    self.scan(&Source::new(text, lang), &ask_for);
                } else {
                    for name in words(text).filter(|w| ask_for.contains(w)) {
                        self.types.entry(name.to_string()).or_default().open = true;
                    }
                }
            })?;
            let next = ask
                .iter()
                .filter_map(|name| self.types.get(name))
                .flat_map(|t| t.bases.clone())
                .collect();
            self.asked.extend(ask);
            ask = next;
        }
        Ok(())
    }

    /// Whether the type `of`, or one it is made from, has `name`. When no file
    /// has the word at all (`somewhere` is false), it does not matter how well
    /// a file was understood, only whether the type goes on outside of it.
    pub(super) fn member(&self, of: &str, name: &str, somewhere: bool) -> Member {
        match self.types.get(of) {
            Some(t) if t.defined || t.declares.contains(name) => {}
            _ if self.whole || !can_be_type(of) => return Member::NoType,
            _ => return Member::Unknown,
        }
        let squashed = squash(name.as_bytes());
        let (mut sure, mut rust) = (self.whole, false);
        let (mut todo, mut seen) = (vec![of], HashSet::new());
        while let Some(of) = todo.pop() {
            if !seen.insert(of) {
                continue;
            }
            let Some(t) = self.types.get(of).filter(|t| t.defined) else {
                match brings(of, name) {
                    Some(true) => return Member::Has,
                    Some(false) => {}
                    None => sure = false,
                }
                continue;
            };
            if t.declares.contains(name) {
                return Member::Has;
            }
            sure &= !t.open && !(somewhere && (t.rough || t.near.contains(&squashed)));
            rust |= t.rust;
            todo.extend(t.bases.iter().map(String::as_str));
            for base in &t.foreign {
                match brings(base, name) {
                    Some(true) => return Member::Has,
                    Some(false) => {}
                    None => sure = false,
                }
            }
        }
        let by_all = |t: &String| self.types.get(t).is_some_and(|t| t.declares.contains(name));
        let for_all = rust && (listed(OF_ALL_IN_RUST, name) || self.blanket.iter().any(by_all));
        match sure && !for_all {
            true => Member::HasNot,
            false => Member::Unknown,
        }
    }

    /// True when the files of the module `of` declare `name`.
    pub(super) fn module_has(&self, of: &str, name: &str) -> bool {
        self.in_modules.contains(&(of.to_string(), name.to_string()))
    }
}

/// `Some(true)` when a well-known `base` brings `name` along, `Some(false)` when
/// it does not, `None` when nobody can say.
fn brings(base: &str, name: &str) -> Option<bool> {
    let (_, names) = BRINGS.iter().find(|(bases, _)| listed(bases, base))?;
    if listed(names, name) {
        return Some(true);
    }
    let may = |start: &str| start.strip_suffix('*').is_some_and(|start| name.starts_with(start));
    (!names.split_ascii_whitespace().any(may)).then_some(false)
}

/// The module a file is, or is the front door of: `pay` for `src/pay.rs`,
/// `pay/mod.rs`, `pay/__init__.py`, `crates/pay/src/lib.rs`, and for every file
/// of the folder `pay` in Go.
fn module_of(path: &str) -> Option<String> {
    let mut parts = path.rsplit('/');
    let file = parts.next()?;
    let stem = file.split('.').next()?;
    let name = match stem {
        "mod" | "index" | "__init__" | "lib" | "main" => parts.find(|folder| *folder != "src")?,
        _ if file.ends_with(".go") => parts.next()?,
        _ => stem,
    };
    Some(name.replace('-', "_"))
}

/// True for a name that a type can have in the languages that are read:
/// `Basket`, and in Go also `tokenBucket`. A plain `basket` is a variable.
pub(super) fn can_be_type(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        || name
            .as_bytes()
            .windows(2)
            .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
}

fn git(version: Version, args: &[&str], until: Instant) -> Result<String> {
    let left = until.saturating_duration_since(Instant::now());
    if left == Duration::ZERO {
        bail!("there is no time left");
    }
    let mut all = vec![
        "grep",
        "--no-color",
        "--no-textconv",
        "--no-recurse-submodules",
        "--no-line-number",
        "-a",
    ];
    all.extend(args);
    let out = version.repo.output(&all, left)?;
    // Exit code 1 says that nothing matched.
    if out.cut || (!out.ok && out.code != Some(1)) {
        bail!("git grep gave no whole answer");
    }
    Ok(out.text())
}

/// Hand over the files in which one of `names` stands: those of the version,
/// and the changed ones as they were before.
fn each_file(
    version: Version,
    names: &BTreeSet<String>,
    until: Instant,
    each: &mut dyn FnMut(&str, &str),
) -> Result<()> {
    let Version {
        base, head, changes, ..
    } = version;
    let before: HashSet<&str> = changes
        .iter()
        .map(|c| c.old_path.as_deref().unwrap_or(&c.path))
        .collect();
    for (tree, only) in [(head, None), (base, Some(before))] {
        if only.as_ref().is_some_and(HashSet::is_empty) {
            continue;
        }
        let mut args = vec!["-l", "-z", "-w", "-F"];
        args.extend(names.iter().flat_map(|name| ["-e", name.as_str()]));
        args.extend([tree, "--"]);
        let found = git(version, &args, until)?;
        let start = format!("{tree}:");
        let paths: Vec<&str> = found
            .split('\0')
            .filter_map(|p| p.strip_prefix(&start))
            .filter(|p| only.as_ref().is_none_or(|only| only.contains(p)))
            .filter(|p| language(p).is_some() || MAKES_TYPES.iter().any(|end| p.ends_with(end)))
            .collect();
        read_files(version, tree, &paths, until, each)?;
    }
    Ok(())
}

/// Hand over these files of a version, with a few calls of git for all of them.
fn read_files(
    version: Version,
    tree: &str,
    paths: &[&str],
    until: Instant,
    each: &mut dyn FnMut(&str, &str),
) -> Result<()> {
    for paths in paths.chunks(FILES) {
        let mut args = vec!["--heading", "-e", "", tree, "--"];
        args.extend(paths);
        let text = git(version, &args, until)?;
        // Each file begins with a line `<version>:<path>`.
        let heads: HashSet<String> = paths.iter().map(|p| format!("{tree}:{p}")).collect();
        let (mut at, mut file) = (0, None);
        for line in text.split_inclusive('\n') {
            if heads.contains(line.trim_end_matches('\n')) {
                if let Some((path, from)) = file {
                    each(path, &text[from..at]);
                }
                file = Some((&line[tree.len() + 1..line.len() - 1], at + line.len()));
                if Instant::now() >= until {
                    bail!("there is no time left");
                }
            }
            at += line.len();
        }
        if let Some((path, from)) = file {
            each(path, &text[from..at]);
        }
    }
    Ok(())
}

/// The names of the packages this version is made of.
fn packages(version: Version, until: Instant) -> Result<HashSet<String>> {
    let names = ["-h", "-F", "-e", "name", "-e", "module ", version.head, "--"];
    let manifests = ["*Cargo.toml", "*package.json", "*pyproject.toml", "*go.mod"];
    let lines = git(version, &[names.as_slice(), &manifests].concat(), until)?;
    Ok(lines.lines().filter_map(package_in).map(str::to_string).collect())
}

/// The name in a line of a manifest: `name = "pay"`, `"name": "@shop/pay",`,
/// `module shop.org/pay`.
fn package_in(line: &str) -> Option<&str> {
    let line = line.trim();
    let after = |key: &str, mark: char| line.strip_prefix(key)?.trim_start().strip_prefix(mark);
    let name = line
        .strip_prefix("module ")
        .or_else(|| after("\"name\"", ':'))
        .or_else(|| after("name", '='))?;
    let name = name.trim().trim_end_matches(',').trim_matches(['"', '\'']);
    (!name.is_empty() && !name.contains(' ')).then_some(name)
}

/// The traits that the version gives to every type: `impl<T: Show> Shout for T`.
fn blanket_traits(version: Version, until: Instant) -> Result<BTreeSet<String>> {
    Ok(blanket_in(&git(
        version,
        &["-h", "-F", "-e", "impl<", version.head, "--"],
        until,
    )?))
}

fn blanket_in(lines: &str) -> BTreeSet<String> {
    let mut traits = BTreeSet::new();
    for line in lines.lines() {
        let source = Source::new(line, Lang::Rust);
        let at = source.tokens.iter().position(|t| t.text == "impl");
        let Some(head) = at.and_then(|at| rust_impl(&source, at)) else {
            continue;
        };
        if head.generics.contains(&head.of) {
            traits.extend(head.base.last().map(|t| t.to_string()));
        }
    }
    traits
}

/// The head of an `impl` block.
pub(super) struct Impl<'t> {
    generics: Vec<&'t str>,
    /// The trait, when there is one.
    pub base: Vec<&'t str>,
    /// The type it is for.
    pub of: &'t str,
    /// Where the head ends: at its `{`.
    pub end: usize,
}

pub(super) fn rust_impl<'t>(source: &Source<'t>, at: usize) -> Option<Impl<'t>> {
    let (mut i, mut generics) = (at + 1, Vec::new());
    if source.is(i, "<") {
        let end = source.after_angles(i)?;
        let names = (i + 1..end).filter(|i| matches!(source.before(*i), "<" | ","));
        generics = names.filter_map(|i| source.word(i)).collect();
        i = end;
    }
    let (mut base, mut path) = (Vec::new(), Vec::new());
    loop {
        match source.text(i) {
            "{" | "where" | ";" | "" => break,
            "for" if source.is(i + 1, "<") => i = source.after_angles(i + 1)?,
            "for" => (base, i) = (std::mem::take(&mut path), i + 1),
            "<" => i = source.after_angles(i)?,
            "(" | "[" => i = source.after(i),
            // `'a`, and what stands before a type.
            "'" => i += 2,
            "dyn" | "mut" | "const" => i += 1,
            _ => match source.path(i) {
                (names, _) if names.is_empty() => i += 1,
                (names, end) => (path, i) = (names, end),
            },
        }
    }
    while !matches!(source.text(i), "{" | ";" | "") {
        i += 1;
    }
    Some(Impl {
        generics,
        base,
        of: path.last()?,
        end: i,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Basket.total` and the like, in files that are all read.
    fn members(files: &[(&str, &str)], packages: &[&str], asked: &[&str]) -> Vec<Member> {
        let pairs: Vec<(&str, &str)> = asked.iter().map(|a| a.split_once('.').unwrap()).collect();
        let mut types = Types {
            names: pairs.iter().map(|(_, name)| name.to_string()).collect(),
            squashed: pairs.iter().map(|(_, name)| squash(name.as_bytes())).collect(),
            own: Own::new(
                &files.iter().map(|(path, _)| path.to_string()).collect::<Vec<_>>(),
                packages.iter().map(|p| p.to_string()).collect(),
            ),
            whole: true,
            ..Types::default()
        };
        for (path, text) in files {
            let ask = words(text).filter(|w| can_be_type(w)).collect();
            types.scan(&Source::new(text, language(path).unwrap()), &ask);
            types.blanket.extend(blanket_in(text));
        }
        pairs.iter().map(|(of, name)| types.member(of, name, true)).collect()
    }

    fn check(files: &[(&str, &str)], has: &str, has_not: &str, unknown: &str) {
        check_in(files, &[], has, has_not, unknown);
    }

    fn check_in(files: &[(&str, &str)], packages: &[&str], has: &str, has_not: &str, unknown: &str) {
        for (asked, member) in [
            (has, Member::Has),
            (has_not, Member::HasNot),
            (unknown, Member::Unknown),
        ] {
            let asked: Vec<&str> = asked.split_whitespace().collect();
            let seen = members(files, packages, &asked);
            for (asked, seen) in asked.iter().zip(seen) {
                assert_eq!(seen, member, "{asked} in {files:?}");
            }
        }
    }

    #[test]
    fn rust() {
        let code = r##"
use serde::Serialize;
use clap::Parser;
use tokio::sync::Semaphore;

/// Not a `Basket::in_words`.
#[derive(Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Basket<T: Into<Vec<u8>>> { pub(crate) items: HashMap<K, Wallet>, #[serde(default)] total_sum: u64 }

impl<T> Basket<T> where T: Copy {
    pub const MAX_ITEMS: usize = { 3 };
    pub(super) async fn count_all<F: Fn(u8) -> u8>(&self, f: F) -> Result<Wallet, Error> where F: X, T: Y {
        self.inner.flush_it(); wallet.pay_it(); self.by_macro();
        fn nested_one() {}
        let text = "fn in_a_text() {}"; // fn in_a_comment
        '{'
    }
    fn last_one(&self) {}
}
impl fmt::Display for Basket<u8> { fn fmt(&self) {} }
impl<'a> From<&'a str> for Basket<u8> { fn from(s: &'a str) -> Self { make(impl_thing()) } }
impl Show for Basket<u8> { fn show_it(&self) {} }
pub trait Show: Named { fn show_it(&self); fn show_twice(&self) { } }
trait Named { fn name_of(&self) -> String; }

enum Event { Paid(Basket<u8>), Sent { to_whom: String }, #[default] Lost, }
struct Wallet(u64);
impl Wallet { fn pay_it(self) {} }
fn make() -> impl Show { }
struct Queue;
impl Iterator for Queue { fn next(&mut self) {} }
#[derive(Parser)] struct Cli { verbose_one: bool }
#[derive(Mystery)] struct Odd;
#[pyclass] struct Py;
struct Counted;
count_it!(Counted, 3);
struct Own;
impl Own { make_methods!(); }
impl Shown for Basket<u8> {}
"##;
        check(
            &[("src/pay.rs", code)],
            "Basket.items Basket.total_sum Basket.MAX_ITEMS Basket.count_all Basket.last_one Basket.from Basket.show_it \
             Event.Paid Event.Lost Event.Sent Wallet.pay_it Show.show_twice Cli.verbose_one Cli.parse Cli.try_parse",
            "Wallet.count_all Wallet.last_one Event.pay_it Event.to_where Wallet.nested_one Cli.count_all Wallet.Paid",
            // Of a trait that nobody knows, of a base that goes on outside, of a macro.
            "Basket.flush_it Queue.count_all Odd.count_all Py.count_all Counted.count_all Own.count_all",
        );
        let code = code.replace("impl Shown for Basket<u8> {}", "");
        check(
            &[("src/pay.rs", &code)],
            // What a trait writes out is there for each of its types.
            "Basket.show_twice Basket.clone Basket.default",
            // `flush_it` and `pay_it` are called in it, on something else.
            "Basket.flush_it Basket.pay_it Basket.nowhere_at_all",
            // Defined in a function, named in a text, called on itself, in another spelling.
            "Basket.nested_one Basket.in_a_text Basket.by_macro Basket.countAll Basket.in_a_comment",
        );
        // A trait for every type: `shout_it` can be called on all.
        let all = "pub trait Shout { fn shout_it(&self) {} }\nimpl<T: Show> Shout for T {}\n";
        check(
            &[("src/pay.rs", &code), ("src/shout.rs", all)],
            "Shout.shout_it",
            "Wallet.count_all",
            "Basket.shout_it Wallet.shout_it",
        );
        // A library has a type of this name too.
        let other = "use mystery::Wallet;\n";
        check(
            &[("src/pay.rs", &code), ("src/b.rs", other)],
            "Wallet.pay_it",
            "",
            "Wallet.count_all",
        );
        check(
            &[
                ("src/pay.rs", &code),
                ("src/b.rs", "use crate::pay::Wallet;\nfn a(w: std::io::Error) {}"),
            ],
            "",
            "Wallet.count_all",
            "",
        );
    }

    #[test]
    fn python() {
        let code = r#"
from pydantic import BaseModel
from typing import (
    Generic,
)
import unknown_lib as lib
from .shapes import Shape

@dataclass(
    frozen=True,
)
class Basket(Shape, Generic[T], metaclass=ABCMeta):
    """Has no in_the_doc = 1"""
    limit: int = 3
    LAST, FIRST = 1, 2
    if TYPE_CHECKING:
        under_if = 1

    @property
    async def total_sum(
        self, a: int,
) -> int:
        local_one = 1
        self.set_here = self.read_here + wallet.of_wallet
        self.with_type: int = 0
        if self.asked_here:
            pass
        return f(keyword_one=2)
    class Inner:
        pass

class Wallet: pass
Wallet.put_on = 1
class Model(BaseModel): x_one: int
class Lib(lib.Thing): pass
class Made(make(Wallet)): pass
class Any(Wallet):
    def __getattr__(self, name): ...
@register
class Registered: pass
def after(): limit_after = 1
class Patched: pass
setattr(Patched, name, 1)
"#;
        let shape = "class Shape(Exception):\n    def area_of(self): pass\n";
        check(
            &[("shop/pay.py", code), ("shop/shapes.py", shape)],
            "Basket.limit Basket.under_if Basket.total_sum Basket.set_here Basket.with_type Basket.Inner Basket.area_of \
             Wallet.put_on Model.parse_obj",
            "Basket.local_one_x Basket.of_wallet Basket.limit_after Wallet.limit Basket.put_on Model.total_sum Shape.limit",
            "Basket.read_here Basket.asked_here Basket.local_one Basket.LAST Basket.in_the_doc Lib.limit Made.limit \
             Any.limit Registered.limit Patched.limit Model.model_dump Shape.args",
        );
    }

    #[test]
    fn scripts() {
        let code = r#"
import { Thing } from "mystery";
import { Shape } from "./shape";

export default class Basket<T> extends Shape<T> implements Named {
  #secret_one = `}${"{"}`;
  static readonly max_items = 3
  lines: Array<{ of_a_line: string }> = []
  handler = async (a: number) => { const in_handler = 1 }
  constructor(private store: Store, plain_one: number) { super(); this.set_here = 1 }
  get totalSum(): Map<string, Wallet> { return other.of_other() }
  @decorated({ a_key: 1 }) marked_one?: string;
  async *each_one() { yield /[{]/ }
}
interface Named { name_of(a: string): void; readonly age_of?: number, other_one: { deep_one: 1 } }
interface Open { [key: string]: number }
type Plain = { plain_key: string
  second_key: number }
type Both = Named & { both_key: string };
enum Color { RedOne = "a", BlueOne }
export const Config = { parse_it() {}, level_one: 1 };
const Button = () => { const in_button = 1 }
class Lib extends Thing {}
class Mixed extends With(Shape) {}
Basket.put_on = 1;
"#;
        let shape = "export class Shape { area_of() {} }";
        check(
            &[("src/basket.ts", code), ("src/shape.ts", shape)],
            "Basket.max_items Basket.lines Basket.handler Basket.store Basket.set_here Basket.totalSum Basket.marked_one \
             Basket.each_one Basket.area_of Basket.put_on Basket.prototype Named.name_of Named.age_of Named.other_one \
             Plain.plain_key Plain.second_key Both.both_key Color.RedOne Color.BlueOne Config.parse_it Config.level_one",
            "Shape.totalSum Basket.of_other Named.lines Plain.lines Color.lines",
            "Basket.of_a_line Basket.in_handler Basket.plain_one Basket.a_key Named.deep_one Open.lines Both.lines \
             Config.lines Button.in_button Button.lines Lib.lines Mixed.lines",
        );
        // Braces that do not close: nothing is sure.
        check(&[("a.ts", "class Basket { a_one() {")], "", "", "Basket.lines");
        // More of a type that is defined elsewhere.
        let code = "export {}\ndeclare global {\n  interface Basket { a_one: 1 }\n}\n\
                    declare module \"shop\" {\n  interface Wallet { a_one: 1 }\n}\nnamespace Own { interface Shape { a_one: 1 } }";
        check(
            &[("a.d.ts", code)],
            "Basket.a_one Wallet.a_one",
            "Shape.lines",
            "Basket.lines Wallet.lines",
        );
        // A name that something gets later may be one of this type.
        let code = "class Basket { }\nfunction a(b: Basket) { b.lines = 1; b.total == 1; this.a_one = 1 }";
        check(&[("a.ts", code)], "", "Basket.total Basket.a_one", "Basket.lines");
    }

    #[test]
    fn go_and_java() {
        let code = r#"
package pay

import (
	"sync"
	other "example.com/x/mystery"
	"example.com/shop/shapes/v2"
)

type (
	Basket struct {
		sync.Mutex
		*shapes.Shape `json:"-"`
		Items, More []Wallet `json:"items"`
		Handler func(a int) (InHandler, error)
	}
	Wallet int
)
type Far struct { other.Thing }
type Same = Wallet
type Derived Wallet
type Payer interface {
	Pay(amount int) error
	Namer
}
type Namer interface { NameOf() string }

func (b *Basket) Total() int { b.Inner.OfInner(); return Free() }
func (Wallet) Count() {}
func Free(b *Basket) {}
"#;
        let shape = "package shapes\n\ntype Shape struct{ Area, Width int; Name string }\n";
        check(
            &[("pay/pay.go", code), ("shapes/shape.go", shape)],
            "Basket.Items Basket.More Basket.Handler Basket.Total Basket.Shape Basket.Mutex Basket.Width Basket.Name \
             Wallet.Count Payer.Pay Payer.NameOf Basket.Lock",
            "Basket.Count Basket.OfInner Basket.Free Wallet.Total Payer.Total Shape.Total",
            "Basket.InHandler Far.Total Same.Total Derived.Total",
        );
        let code = r#"
package shop;
import org.mystery.Thing;
public final class Basket extends Shape implements Named {
    private final Map<String, Wallet> items = make(1, 2), more;
    @Override public int totalSum(int a) throws A, B { return other.ofOther(); }
    Basket() { super(); }
}
interface Named { default String nameOf() { return ""; } }
abstract class Shape { abstract int areaOf(); }
enum Color { RED_ONE(1), BLUE_ONE; int codeOf() { return 1; } }
record Pair(int leftOne, String rightOne) {}
@Data class Wallet { }
class Lib extends Thing { }
"#;
        check(
            &[("shop/Basket.java", code)],
            "Basket.items Basket.more Basket.totalSum Basket.nameOf Basket.areaOf Basket.hashCode Color.RED_ONE \
             Color.BLUE_ONE Color.codeOf Pair.leftOne Pair.rightOne",
            "Basket.codeOf Basket.ofOther Shape.items Color.items Pair.items",
            "Wallet.codeOf Lib.codeOf Color.valueOf",
        );
    }

    #[test]
    fn other_languages_confirm_and_are_never_sure() {
        for (path, code) in [
            (
                "a.kt",
                "data class Basket(val items: Int, plain: Int) : Shape() {\n  fun totalSum(): Int = make(1)\n  val last = 1\n}\n\
                 fun Basket.putOn() {}\nclass Wallet(val x: Int)\nfun free() { val items = 1 }",
            ),
            (
                "a.swift",
                "struct Basket: Codable { let items: [Int]\n func totalSum() -> Int { 1 }\n var last: Int { 2 } }\n\
                 extension Basket { func putOn() {} }\nclass Wallet {}",
            ),
            (
                "a.cpp",
                "class Basket : public Shape {\npublic:\n  std::vector<int> items;\n  int totalSum() const;\n  int last = 1;\n};\n\
                 int Basket::putOn(int a) const { return Basket::called(a); }\nclass Wallet {};",
            ),
            (
                "a.cs",
                "[Serializable]\npublic partial class Basket : Shape {\n  public int items { get; set; }\n  int totalSum() => 1;\n}\n\
                 partial class Basket { int last, putOn; }\nclass Wallet {}",
            ),
            (
                "a.php",
                "class Basket extends Shape { public $items = [1]; function totalSum() {} const last = 1; private ?int $putOn; }\n\
                 class Wallet {}",
            ),
            (
                "a.rb",
                "class Basket < Shape\n  attr_reader :items, :last\n  def totalSum(a)\n    called(1)\n  end\n  def self.putOn\n  end\nend\n\
                 class Wallet\nend",
            ),
        ] {
            check(
                &[(path, code)],
                "Basket.items Basket.totalSum Basket.last Basket.putOn",
                "",
                "Wallet.items Basket.called Basket.nowhere_at_all",
            );
        }
        assert_eq!(
            members(&[("a.rs", "fn a(b: Basket) {}")], &[], &["Basket.total"]),
            [Member::NoType]
        );
    }

    #[test]
    fn its_own_packages_are_no_libraries() {
        // `use shop_pay::Basket` in a test of the crate `shop-pay`, whose folder
        // has another name; and a module of the crate that is called `core`.
        let files = |uses: &'static str| [("src/core/pay.rs", "pub struct Basket;"), ("tests/all.rs", uses)];
        let uses = files("use shop_pay::Basket;");
        check(&uses, "", "", "Basket.total");
        check_in(&uses, &["shop-pay"], "", "Basket.total", "");
        check(
            &files("mod core;\nfn a() { core::pay::Basket::new() }"),
            "",
            "Basket.total",
            "",
        );
        check(&files("fn a() { core::pay::Basket::new() }"), "", "", "Basket.total");
        // Another name for the module, not for the type in it.
        check(
            &files("use crate::all as them;\nfn a(b: them::Basket) {}"),
            "",
            "Basket.total",
            "",
        );
        check(&files("use crate::all::Wallet as Basket;"), "", "", "Basket.total");

        let uses = [
            ("src/index.ts", "export class Basket {}"),
            ("docs/a.ts", "import { Basket } from '@shop/pay/all'"),
        ];
        check(&uses, "", "", "Basket.total");
        check_in(&uses, &["@shop/pay"], "", "Basket.total", "");

        // A folder of the version can be called like a library.
        let uses = [
            ("errors/a.go", "package errors\ntype Basket struct{}"),
            ("b.go", "package shop\nimport \"far.org/errors\"\nvar a errors.Basket"),
        ];
        check_in(&uses, &["shop.org/pay"], "", "", "Basket.total");
        check_in(&uses, &["far.org"], "", "Basket.total", "");
    }

    #[test]
    fn manifests_name_packages() {
        for (line, name) in [
            ("name = \"shop-pay\"", Some("shop-pay")),
            ("  \"name\": \"@shop/pay\",", Some("@shop/pay")),
            ("module shop.org/pay", Some("shop.org/pay")),
            ("\"names\": [\"a\"]", None),
            ("rename = \"a\"", None),
            ("\"name\": \"Some Body\",", None),
        ] {
            assert_eq!(package_in(line), name, "{line}");
        }
    }

    #[test]
    fn modules_are_files_and_folders() {
        for (path, module) in [
            ("src/pay.rs", "pay"),
            ("src/pay/mod.rs", "pay"),
            ("crates/pay-it/src/lib.rs", "pay_it"),
            ("shop/pay/__init__.py", "pay"),
            ("shop/pay/any.go", "pay"),
        ] {
            assert_eq!(module_of(path).as_deref(), Some(module));
        }
    }
}
