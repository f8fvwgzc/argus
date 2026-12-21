//! The packages of Go. An import names a folder: the `go.mod` nearest to the file
//! says with which path the folders of its module start, and its `replace` lines
//! which paths are taken from which folders. With that a name behind a package is
//! looked up in exactly one folder, or it is none of the repository.
//!
//! The modules that are built together are found as `go` finds them when it runs
//! in the folder of the module: the nearest `go.work` at or above it joins the
//! modules that its `use` lines name, in their order, when it names this one. Each
//! module of the build whose path is in front of the import is looked at, as `go`
//! does, and a package that two of them hold is none for sure. The `replace` lines
//! of the `go.work` go before those of the `go.mod` files, those of the modules
//! follow the order of the `use` lines, and of each, a line for the version that
//! `go` selects goes before one for every version. A path that no main module
//! requires is none of the build. The modules that the build takes from folders of
//! the repository are read too: what they require can raise a version, as `go`'s
//! selection does. A package with `internal` in its path is only for the code
//! below the folder in front of it.
//!
//! Nothing is sure where `go` builds nothing: the nearest `go.work` does not name
//! the module, names a folder twice, one that is no module of the repository or
//! two with one path, takes one of its modules from elsewhere, is older than one
//! of them, or its modules take one path from two places; a `go.mod` or a
//! `go.work` has something that `go` refuses; a module requires one path in two
//! versions, excludes what it requires, or needs another version than it requires
//! because a module it takes from the repository asks for a newer one or for a
//! newer Go.
//!
//! Where no `go.mod` covers a file, the start of the path of its module is guessed
//! from the imports ([`crate::go_modules`]). A `go.mod` always goes first: the
//! guess is made from the files that none covers, and only for them.
//!
//! This is the one place that says which folder an import is: the calls through a
//! package, the names of types (`store.Store`, [`crate::types`]) and the calls on
//! a value of such a type ([`crate::typed`]) all ask here.

use crate::edges::Prov;
use crate::go_modules::Modules;
use crate::lookup::{At, Resolver};
use crate::symbols::{one, Index, Want};
use argus_core::go::{Built, CONFIGS};
use argus_core::{go, lang, ImportSite, ResolveInput, SymbolRec};
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What the path of an import stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Package<'a> {
    /// A folder of the repository. `sure`: `go` builds the file's module with this
    /// folder for the path, and no other module of the build may hold it: a main
    /// module (its own, or one of its workspace), or a folder that a `replace` line
    /// of the build names. Another module of the repository can also be taken from
    /// where it is published, in another version. Without a `go.mod`, `sure` when the
    /// guess has more than the last part of the path to go by.
    Folder { path: &'a str, sure: bool },
    /// No `go.mod` covers the file, and only the last part of the path fits this
    /// folder. A name that it lacks can still be of the repository.
    Guessed(&'a str),
    /// Of the standard library or of another repository.
    Outside,
    /// Two folders fit, two imports have one name, or nothing says with which path
    /// the folders start.
    Unknown(&'a str),
}

impl<'a> Package<'a> {
    /// The folder, and whether the source leads to it without a guess.
    pub fn folder(self) -> Option<(&'a str, bool)> {
        match self {
            Package::Folder { path, sure } => Some((path, sure)),
            Package::Guessed(path) => Some((path, false)),
            Package::Outside | Package::Unknown(_) => None,
        }
    }

    /// The same, with nothing sure.
    fn unsure(self) -> Package<'a> {
        match self {
            Package::Folder { path, .. } => Package::Folder { path, sure: false },
            other => other,
        }
    }
}

/// One `replace` line.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Replace<'a> {
    /// The path it replaces.
    old: &'a str,
    /// The one version it replaces, or `None` for every one.
    version: Option<&'a str>,
    /// What stands on the right, as it is written: a folder, or `path@version`.
    written: &'a str,
    /// The folder of the repository it names. `None` for one outside of it.
    new: Option<String>,
    /// What `go` compares of it with a line of another `go.mod` of a workspace: a
    /// folder from the root of the repository, `..` in front of one outside of it,
    /// and else what is written.
    place: String,
}

/// True for a folder written as an absolute path, which is none of the repository.
fn is_absolute(folder: &str) -> bool {
    let drive = folder.as_bytes();
    folder.starts_with(['/', '\\']) || (drive.len() >= 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':')
}

/// True for what `go` takes as a folder on the right of a `replace` line.
fn is_folder(written: &str) -> bool {
    let relative = ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|start| written.starts_with(start));
    relative || written == "." || written == ".." || is_absolute(written)
}

/// The folder that `written` names from `folder`, from the root of the repository,
/// with a `..` for each step out of it.
fn place_from(folder: &str, written: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in written.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// The folder that `written` names from `folder`. `None` when it is none of the
/// repository.
fn folder_from(folder: &str, written: &str) -> Option<String> {
    (!written.is_empty() && !is_absolute(written))
        .then(|| join(folder, written))
        .flatten()
}

impl<'a> Replace<'a> {
    fn of(site: &'a ImportSite, folder: &str) -> Replace<'a> {
        let (old, version) = match site.module.split_once('@') {
            Some((old, version)) => (old, Some(version)),
            None => (site.module.as_str(), None),
        };
        let written = site.alias.as_str();
        let relative = is_folder(written) && !is_absolute(written);
        Replace {
            old,
            version,
            written,
            new: is_folder(written).then(|| folder_from(folder, written)).flatten(),
            place: match relative {
                true => place_from(folder, written),
                false => written.to_string(),
            },
        }
    }

    /// What `go` compares of lines of two `go.mod` files of a workspace: the folder
    /// they name, joined to the folder of their module, or what they name
    /// elsewhere as it is written.
    fn target(&self) -> (bool, &str) {
        (self.new.is_some(), &self.place)
    }

    /// True for two lines for one version, or both for every one, that name
    /// different things: `go` refuses that within one file.
    fn clashes(&self, other: &Replace) -> bool {
        (self.old, self.version) == (other.old, other.version) && self.written != other.written
    }
}

/// What one `go.mod` says. One without a path still ends the module above it.
#[derive(Default)]
struct Module<'a> {
    path: &'a str,
    /// The version of Go it is written for.
    go: Option<&'a str>,
    /// What it requires, and in which version.
    required: Vec<(&'a str, &'a str)>,
    /// What it excludes: a path and a version.
    excluded: Vec<(&'a str, &'a str)>,
    replaced: Vec<Replace<'a>>,
    /// `go` refuses it as every module, only as one it runs in, or only as the one
    /// it runs in without a `go.work`.
    refused: bool,
    refused_as_main: bool,
    refused_alone: bool,
}

impl Module<'_> {
    /// Its version of Go: 1.16 when it names none, as `go` reads it.
    fn go(&self) -> &str {
        self.go.unwrap_or("1.16")
    }

    /// True when `go` builds with it as a main module: the one it runs in, or one of
    /// a workspace. Alone, a module requires each path in one version.
    fn is_main(&self, in_workspace: bool) -> bool {
        let clash = self.replaced.windows(2).any(|two| two[0].clashes(&two[1]));
        // In a workspace `go` drops such a requirement without a word.
        let excluded = !in_workspace && self.required.iter().any(|r| self.excluded.contains(r));
        let mut once: HashMap<&str, &str> = HashMap::new();
        let twice = self
            .required
            .iter()
            .any(|(path, v)| once.insert(path, v).is_some_and(|w| w != *v));
        let refused = self.refused || self.refused_as_main || (self.refused_alone && !in_workspace);
        !self.path.is_empty() && !refused && !clash && !excluded && (in_workspace || !twice)
    }
}

/// What the `replace` lines of some files take a path in a version from.
type Targets<'s> = BTreeMap<(&'s str, Option<&'s str>), BTreeSet<(bool, &'s str)>>;

/// What one `go.work` says.
#[derive(Default)]
struct Workspace<'a> {
    /// The folders of its modules in the order of its lines, as often as it names
    /// them. `None` for one that is none of the repository.
    used: Vec<(u32, Option<String>)>,
    replaced: Vec<Replace<'a>>,
    go: Option<&'a str>,
    /// It has a line that `go` refuses, or that is not read here.
    unread: bool,
}

impl<'a> Workspace<'a> {
    /// Its version of Go: 1.18 when it names none, as `go` reads it.
    fn go(&self) -> &str {
        self.go.unwrap_or("1.18")
    }

    fn names(&self, folder: &str) -> bool {
        self.used.iter().any(|(_, used)| used.as_deref() == Some(folder))
    }

    /// True when `go` builds with it: it has no line that `go` refuses, it names
    /// each folder once and each is a module of the repository that `go` reads,
    /// with a path of its own; it does not take one of them from elsewhere; from
    /// Go 1.21 on its version of Go is as new as theirs; and neither it nor their
    /// `go.mod` files take one path from two places.
    fn builds(&self, modules: &BTreeMap<&str, Module<'a>>) -> bool {
        if self.unread {
            return false;
        }
        let mut used: Vec<&Module> = Vec::new();
        for (_, folder) in &self.used {
            match folder.as_deref().and_then(|folder| modules.get(folder)) {
                Some(module) if module.is_main(true) => used.push(module),
                _ => return false,
            }
        }
        let folders: BTreeSet<_> = self.used.iter().map(|(_, folder)| folder).collect();
        let paths: BTreeSet<&str> = used.iter().map(|m| m.path).collect();
        let replaces_own = self
            .replaced
            .iter()
            .any(|r| r.version.is_none() && paths.contains(r.old));
        let too_new = used
            .iter()
            .any(|m| go::compare_go(m.go(), self.go()).is_gt() && go::compare_go(m.go(), "1.21").is_ge());
        let clash = self.replaced.windows(2).any(|two| two[0].clashes(&two[1]));
        // What the `go.mod` files take from where, for a path that the `go.work`
        // does not take from anywhere: that would decide it.
        let decided: BTreeSet<&str> = self.replaced.iter().map(|r| r.old).collect();
        let mut taken: Targets = BTreeMap::new();
        for r in used
            .iter()
            .flat_map(|m| &m.replaced)
            .filter(|r| !decided.contains(r.old))
        {
            taken.entry((r.old, r.version)).or_default().insert(r.target());
        }
        folders.len() == self.used.len()
            && paths.len() == used.len()
            && !replaces_own
            && !too_new
            && !clash
            && taken.values().all(|targets| targets.len() == 1)
    }
}

/// Where `go` takes the main modules from when it runs in the folder of a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Source<'a> {
    /// The module in this folder alone: no `go.work` is at or above it.
    Alone(&'a str),
    /// The modules of the `go.work` in this folder, which `go` builds with.
    Work(&'a str),
    /// The module in this folder, for which `go` builds nothing: the nearest
    /// `go.work` does not name it, or is refused.
    Refused(&'a str),
}

/// Where `go` takes the main modules from when it runs in the folder `own`.
/// `checked` keeps whether each `go.work` builds.
fn source_of<'a>(
    modules: &BTreeMap<&'a str, Module<'a>>,
    workspaces: &BTreeMap<&'a str, Workspace<'a>>,
    checked: &mut HashMap<&'a str, bool>,
    own: &'a str,
) -> Source<'a> {
    // `go` takes the nearest `go.work` at or above where it runs.
    let mut at = own;
    let work = loop {
        if let Some((found, _)) = workspaces.get_key_value(at) {
            break Some(*found);
        }
        if at.is_empty() {
            break None;
        }
        at = folder_of(at);
    };
    let Some(work) = work else {
        return Source::Alone(own);
    };
    let builds = *checked.entry(work).or_insert_with(|| workspaces[work].builds(modules));
    match builds && workspaces[work].names(own) {
        true => Source::Work(work),
        false => Source::Refused(own),
    }
}

/// The version of a path that `go` selects for a build.
#[derive(Clone, Copy)]
enum Version<'a> {
    /// No main module requires the path: `go` takes no package of it.
    Unrequired,
    Known(&'a str),
    /// A module that the build may have asks for a newer one than is sure.
    Unknown,
}

/// What `go` builds together with the files of one module, as it does when it runs
/// in the folder of that module.
struct Build<'m, 'a> {
    /// The path of each main module, and its folder: the module alone, or each one of
    /// the nearest `go.work` when that names it and `go` builds with it.
    mains: HashMap<&'a str, &'a str>,
    /// The `replace` lines of the `go.work` by the path they replace, and those of
    /// the main modules, each with the place of its module among the `use` lines.
    worked: HashMap<&'a str, Vec<&'m Replace<'a>>>,
    replaced: HashMap<&'a str, Vec<(usize, &'m Replace<'a>)>>,
    /// The versions that the main modules require of a path.
    required: HashMap<&'a str, Vec<&'a str>>,
    /// The versions that the main modules exclude: `go` drops a requirement of one
    /// from every `go.mod` of the build.
    excluded: HashSet<(&'a str, &'a str)>,
    /// The versions that the modules of the build in folders of the repository
    /// require of a path, and whether that is sure to count.
    raised: HashMap<&'a str, Vec<(&'a str, bool)>>,
    /// True when the `go.mod` files of the main modules name every module of the
    /// build: from Go 1.17 on, or when they require nothing.
    complete: bool,
    /// True when `go` reads every requirement of every module of the build, and not
    /// only those of the main modules and of what they require: a module alone
    /// before Go 1.17. A path that only those require is in the build too then.
    unpruned: bool,
    /// False when `go` builds nothing here. Nothing is sure then.
    trusted: bool,
    /// True when a `go.work` joins the main modules.
    workspace: bool,
    /// The folder of that `go.work`.
    work_at: &'a str,
    /// What main modules before Go 1.17 require: `go` reads every requirement
    /// behind those.
    deep_roots: HashSet<(&'a str, &'a str)>,
}

/// Where a path is taken from by `replace` lines: the folders, `None` for one
/// outside of the repository, and whether that is sure.
type Taken<'m> = Option<(Vec<Option<&'m str>>, bool)>;

impl<'m, 'a> Build<'m, 'a> {
    fn new(
        modules: &'m BTreeMap<&'a str, Module<'a>>,
        workspaces: &'m BTreeMap<&'a str, Workspace<'a>>,
        source: Source<'a>,
    ) -> Self {
        let (folders, work, work_at): (Vec<&'a str>, _, _) = match source {
            Source::Work(at) => {
                let work = &workspaces[at];
                let used = work.used.iter().filter_map(|(_, folder)| folder.as_deref());
                let found = used.filter_map(|folder| modules.get_key_value(folder).map(|(key, _)| *key));
                (found.collect(), Some(work), at)
            }
            Source::Alone(own) | Source::Refused(own) => (vec![own], None, ""),
        };
        let main_modules: Vec<&'m Module<'a>> = folders.iter().map(|folder| &modules[folder]).collect();
        let mut worked: HashMap<&'a str, Vec<&'m Replace<'a>>> = HashMap::new();
        for r in work.into_iter().flat_map(|w| &w.replaced) {
            worked.entry(r.old).or_default().push(r);
        }
        let mut replaced: HashMap<&'a str, Vec<(usize, &'m Replace<'a>)>> = HashMap::new();
        let mut required: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        let excluded: HashSet<(&'a str, &'a str)> =
            main_modules.iter().flat_map(|m| m.excluded.iter().copied()).collect();
        for (at, module) in main_modules.iter().enumerate() {
            for r in &module.replaced {
                replaced.entry(r.old).or_default().push((at, r));
            }
            for (path, version) in module.required.iter().filter(|r| !excluded.contains(r)) {
                required.entry(path).or_default().push(version);
            }
        }
        let complete = main_modules
            .iter()
            .all(|m| go::compare_go(m.go(), "1.17").is_ge() || m.required.is_empty());
        let deep_roots = main_modules
            .iter()
            .filter(|m| go::compare_go(m.go(), "1.17").is_lt())
            .flat_map(|m| m.required.iter().copied())
            .collect();
        let unpruned = match source {
            Source::Alone(own) | Source::Refused(own) => go::compare_go(modules[own].go(), "1.17").is_lt(),
            Source::Work(_) => false,
        };
        let trusted = match source {
            Source::Alone(own) => modules[own].is_main(false),
            Source::Work(_) => true,
            Source::Refused(_) => false,
        };
        let mut build = Build {
            mains: folders.iter().zip(&main_modules).map(|(f, m)| (m.path, *f)).collect(),
            worked,
            replaced,
            required,
            excluded,
            raised: HashMap::new(),
            complete,
            unpruned,
            trusted,
            workspace: work.is_some(),
            work_at,
            deep_roots,
        };
        build.follow(modules);
        build
    }

    /// Reads the `go.mod` files of the modules that the build takes from folders of
    /// the repository, also of a version of a main module that a line takes from a
    /// folder. What those that the main modules require ask for counts for sure;
    /// what the modules behind them ask for may, and does for sure where `go` reads
    /// every requirement (behind a module before Go 1.17, alone or in a workspace).
    /// `go` builds nothing when lines of two main modules take a version from two
    /// places, or one place serves two paths; where it reads the graph, also when a
    /// module of it is in a folder outside of the repository, whose `go.mod` is not
    /// read here; alone, also when such a module is missing, is refused, asks for a
    /// newer Go from 1.21 on, or raises a version that the main module requires.
    /// A folder is read again where `go` reaches it in a way that reads more behind
    /// it. A workspace loads the selected version of a path again where one of its
    /// modules, or one that it loads again, requires an older one, and reads the
    /// `go.mod` of each version that the selected one requires.
    fn follow(&mut self, modules: &'m BTreeMap<&'a str, Module<'a>>) {
        let own_go = match self.workspace {
            true => None,
            false => self.mains.values().next().map(|own| modules[own].go()),
        };
        // A path and a version, whether its `go.mod` is surely in the graph, whether
        // `go` reads every requirement behind it, and whether it reads the `go.mod`
        // of each version that it requires (what a workspace loads again).
        let mut wanted: Vec<(&'a str, &'a str, bool, bool, bool)> = self
            .required
            .iter()
            .flat_map(|(path, versions)| versions.iter().map(|v| (*path, *v)))
            .map(|(path, v)| {
                (
                    path,
                    v,
                    true,
                    self.unpruned || self.deep_roots.contains(&(path, v)),
                    false,
                )
            })
            .collect();
        wanted.sort();
        self.raised.clear();
        // How each folder was read: `go` reads a module again where it reaches it
        // in a way that reads more of what is behind it.
        let mut read: HashMap<&'a str, Vec<(bool, bool, bool)>> = HashMap::new();
        // What a workspace loads again, and the paths of those.
        let mut again: HashSet<(&'a str, &'a str)> = HashSet::new();
        let mut in_all: BTreeSet<&'a str> = BTreeSet::new();
        let mut next = 0;
        loop {
            while let Some(&(path, version, in_graph, deep, whole)) = wanted.get(next) {
                next += 1;
                let Some((lines, line_sure)) = self.pick_lines(path, Some(version)) else {
                    continue;
                };
                // `go` asks where each version that the graph has comes from.
                if in_graph && !line_sure {
                    self.trusted = false;
                }
                let sure = in_graph && line_sure;
                for line in lines {
                    let Some(folder) = line.new.as_deref() else {
                        // A folder outside of the repository: what its `go.mod` says is
                        // not known here, nor whether it has one.
                        if sure && is_folder(line.written) && (self.workspace || deep || whole) {
                            self.trusted = false;
                        }
                        continue;
                    };
                    let Some((&folder, module)) = modules.get_key_value(folder) else {
                        // No `go.mod` there.
                        self.trusted &= !sure;
                        continue;
                    };
                    let newer_go = own_go.is_some_and(|own| {
                        go::compare_go(module.go(), own).is_gt() && go::compare_go(module.go(), "1.21").is_ge()
                    });
                    if module.refused || (sure && newer_go) {
                        self.trusted = false;
                    }
                    let seen = read.entry(folder).or_default();
                    if seen.iter().any(|&(s, d, w)| s >= sure && d >= deep && w >= whole) {
                        continue;
                    }
                    seen.push((sure, deep, whole));
                    // In a workspace, `go` reads requirements behind a module before Go
                    // 1.17 as well.
                    let deeper = deep || (self.workspace && go::compare_go(module.go(), "1.17").is_lt());
                    for &(wants, v) in module.required.iter().filter(|r| !self.excluded.contains(r)) {
                        self.raised.entry(wants).or_default().push((v, sure));
                        wanted.push((wants, v, sure && (deeper || whole), deeper, false));
                    }
                }
            }
            if !self.workspace {
                break;
            }
            // Where a module of the workspace, or one that it loads again, requires a
            // path in a version older than the selected one, `go` loads the selected
            // one again, and the `go.mod` of each version that it requires
            // (`readModGraph`).
            let mut loads: BTreeSet<(&'a str, &'a str)> = BTreeSet::new();
            // Nothing changes the versions in this pass: each is worked out once.
            let paths = self.required.keys().chain(self.raised.keys()).copied();
            let built: HashMap<&'a str, &'a str> = paths
                .filter_map(|path| Some((path, self.built_version(path)?)))
                .collect();
            let older = |path: &'a str, version: &str| {
                let selected = *built.get(path)?;
                (go::compare_versions(version, selected) == Some(Ordering::Less)).then_some((path, selected))
            };
            for (&path, versions) in &self.required {
                loads.extend(versions.iter().filter_map(|v| older(path, v)));
            }
            for &path in &in_all {
                let Some(&selected) = built.get(path) else {
                    continue;
                };
                if !again.contains(&(path, selected)) {
                    loads.insert((path, selected));
                    continue;
                }
                let lines = self
                    .pick_lines(path, Some(selected))
                    .into_iter()
                    .flat_map(|(lines, _)| lines);
                let folders = lines.filter_map(|r| r.new.as_deref());
                for module in folders.filter_map(|folder| modules.get(folder)) {
                    let required = module.required.iter().filter(|r| !self.excluded.contains(r));
                    loads.extend(required.filter_map(|&(wants, v)| older(wants, v)));
                }
            }
            loads.retain(|load| !self.mains.contains_key(load.0) && !again.contains(load));
            if loads.is_empty() {
                break;
            }
            for (path, version) in loads {
                again.insert((path, version));
                in_all.insert(path);
                wanted.push((path, version, true, false, true));
            }
        }
        // `go` refuses a place that serves two paths of the build. Where it does not
        // read the graph (alone, from Go 1.17 on), it compares only what the module
        // requires.
        let mut serves: HashMap<String, &'a str> = HashMap::new();
        let graph = self.workspace || self.unpruned;
        let raised_paths = self.raised.keys().filter(|_| graph);
        let in_build: BTreeSet<&'a str> = self.required.keys().chain(raised_paths).copied().collect();
        for path in in_build.into_iter().filter(|path| !self.mains.contains_key(path)) {
            let Some(place) = self.built_version(path).and_then(|v| self.place(path, v)) else {
                continue;
            };
            if *serves.entry(place).or_insert(path) != path {
                self.trusted = false;
            }
        }
        // A workspace asks where the selected version of each path of the build comes
        // from: lines of two of its modules that take it from two places make it
        // refuse.
        if self.workspace {
            let paths: Vec<&'a str> = self.raised.keys().copied().collect();
            for path in paths.into_iter().filter(|path| !self.mains.contains_key(path)) {
                let version = self.built_version(path);
                if version.is_some_and(|v| matches!(self.pick_lines(path, Some(v)), Some((_, false)))) {
                    self.trusted = false;
                }
            }
        }
        let paths: Vec<&'a str> = self.required.keys().copied().collect();
        for path in paths.into_iter().filter(|path| !self.mains.contains_key(path)) {
            let main = self.required[path].iter().copied().reduce(newest);
            let raised = self.raised.get(path).into_iter().flatten();
            let raises = raised
                .filter(|(_, sure)| *sure)
                .any(|(v, _)| main.is_some_and(|m| !is_older(v, m)));
            if !self.workspace && raises {
                self.trusted = false;
            }
            // Two modules of a workspace with lines for one path that `go` refuses.
            if let Version::Known(v) = self.selected(path) {
                if matches!(self.pick(path, Some(v)), Some((_, false))) {
                    self.trusted = false;
                }
            }
        }
    }

    /// True when a main module requires the path: only then `go` takes a package of
    /// it into the build. Where it reads every requirement, also when a module of the
    /// build surely does.
    fn has(&self, path: &str) -> bool {
        let raised = || self.raised.get(path).into_iter().flatten().any(|(_, sure)| *sure);
        self.required.contains_key(path) || (self.unpruned && raised())
    }

    /// The version of `path` that `go` selects: the newest that the main modules and
    /// the modules surely in the build require. Unknown when one that may be in the
    /// build asks for a newer one.
    fn selected(&self, path: &str) -> Version<'a> {
        if !self.has(path) {
            return Version::Unrequired;
        }
        let versions = self.required.get(path).map(Vec::as_slice).unwrap_or_default();
        let raised = self.raised.get(path).map(Vec::as_slice).unwrap_or_default();
        let sure = raised.iter().filter(|(_, sure)| *sure).map(|(v, _)| *v);
        let counted: Vec<&str> = versions.iter().copied().chain(sure).collect();
        let Some(best) = counted.iter().copied().reduce(newest) else {
            return Version::Unknown;
        };
        let comparable = counted.iter().all(|v| go::compare_versions(v, best).is_some());
        let newer = raised.iter().any(|(v, sure)| !sure && !is_older(v, best));
        match comparable && !newer {
            true => Version::Known(best),
            false => Version::Unknown,
        }
    }

    /// The version of `path` in the graph that `go` builds: the newest that the main
    /// modules and the modules surely in the build require.
    fn built_version(&self, path: &str) -> Option<&'a str> {
        let required = self.required.get(path).into_iter().flatten().copied();
        let raised = self.raised.get(path).into_iter().flatten();
        let sure = raised.filter(|(_, sure)| *sure).map(|(v, _)| *v);
        required.chain(sure).reduce(newest)
    }

    /// What the line that takes `path` in `version` from elsewhere names, as `go`
    /// compares it with the others: as written, but joined to the folder of its
    /// module for a line of a module of a workspace.
    fn place(&self, path: &str, version: &str) -> Option<String> {
        let fits = |r: &Replace| r.version == Some(version);
        if let Some(lines) = self.worked.get(path) {
            let line = lines
                .iter()
                .find(|r| fits(r))
                .or_else(|| lines.iter().find(|r| r.version.is_none()));
            if let Some(r) = line {
                return Some(r.written.to_string());
            }
        }
        // The last module with a line wins. The lines are in the order of their
        // modules, so those of one module are next to each other.
        let lines = self.replaced.get(path)?;
        let r = lines.chunk_by(|a, b| a.0 == b.0).rev().find_map(|of_one| {
            let of = || of_one.iter().map(|(_, r)| *r);
            of().find(|r| fits(r)).or_else(|| of().find(|r| r.version.is_none()))
        })?;
        Some(
            match (self.workspace, is_folder(r.written) && !is_absolute(r.written)) {
                // `go` joins it to the folder of its module, and writes that from the
                // folder of the `go.work` (`canonicalizeReplacePath`).
                (true, true) => directory_path(&relative(self.work_at, &r.place)),
                _ => r.written.to_string(),
            },
        )
    }

    /// Where `replace` lines take `path` in `version` from, as `go` finds it: a line
    /// of the `go.work` first, then those of the main modules in their order, of
    /// each a line for the version before one for every version, and the last
    /// module with a line wins. The flag is false when `go` refuses that: a later
    /// module has a line for the version that names something else.
    fn pick(&self, path: &str, version: Option<&str>) -> Taken<'m> {
        let (lines, sure) = self.pick_lines(path, version)?;
        Some((lines.into_iter().map(|r| r.new.as_deref()).collect(), sure))
    }

    /// The lines that [`Build::pick`] finds.
    fn pick_lines(&self, path: &str, version: Option<&str>) -> Option<(Vec<&'m Replace<'a>>, bool)> {
        let fits = |r: &Replace| r.version.is_some() && r.version == version;
        if let Some(lines) = self.worked.get(path) {
            let line = lines
                .iter()
                .find(|r| fits(r))
                .or_else(|| lines.iter().find(|r| r.version.is_none()));
            if let Some(r) = line {
                return Some((vec![*r], true));
            }
        }
        let lines = self.replaced.get(path)?;
        let mut found: Option<&'m Replace<'a>> = None;
        // The lines are in the order of their modules.
        for of_one in lines.chunk_by(|a, b| a.0 == b.0) {
            let of = || of_one.iter().map(|(_, r)| *r);
            let Some(r) = of().find(|r| fits(r)).or_else(|| of().find(|r| r.version.is_none())) else {
                continue;
            };
            if let Some(before) = found.filter(|before| r.version.is_some() && before.written != r.written) {
                return Some((vec![before, r], false));
            }
            found = Some(r);
        }
        found.map(|r| (vec![r], true))
    }

    /// Where `replace` lines take a path from in this build. Of a path that no main
    /// module requires, or in a version that is not known, every folder that a line
    /// may name, and none for sure.
    fn taken(&self, path: &str) -> Taken<'m> {
        let version = self.selected(path);
        if let Version::Known(v) = version {
            return self.pick(path, Some(v));
        }
        let mut versions: BTreeSet<Option<&str>> = BTreeSet::from([None]);
        if let Version::Unknown = version {
            let required = self.required.get(path).into_iter().flatten().copied();
            let raised = self.raised.get(path).into_iter().flatten().map(|(v, _)| *v);
            versions.extend(required.chain(raised).map(Some));
        }
        let lines = self.worked.get(path).into_iter().flatten().copied();
        let lines = lines.chain(self.replaced.get(path).into_iter().flatten().map(|(_, r)| *r));
        let mut maybe: Vec<Option<&'m str>> = match version {
            Version::Unrequired => lines.map(|r| r.new.as_deref()).collect(),
            _ => {
                versions.extend(lines.map(|r| r.version));
                let picked = versions.into_iter().filter_map(|v| self.pick(path, v));
                picked.flat_map(|(folders, _)| folders).collect()
            }
        };
        maybe.sort();
        maybe.dedup();
        (!maybe.is_empty()).then_some((maybe, false))
    }
}

/// The newer of two versions of a module.
fn newest<'v>(a: &'v str, b: &'v str) -> &'v str {
    match go::compare_versions(a, b) {
        Some(Ordering::Less) => b,
        _ => a,
    }
}

/// True when `a` is surely no newer than `b`.
fn is_older(a: &str, b: &str) -> bool {
    matches!(go::compare_versions(a, b), Some(Ordering::Less | Ordering::Equal))
}

#[derive(Default)]
pub(crate) struct Packages<'a> {
    /// file -> the name of a package in it -> the package.
    named: HashMap<&'a str, HashMap<&'a str, Package<'a>>>,
    /// file -> the packages whose names it has without a package in front.
    dotted: HashMap<&'a str, Vec<Package<'a>>>,
    /// folder -> its files of Go that other folders can import.
    files: HashMap<&'a str, Vec<&'a str>>,
    /// folder -> what these files call their package.
    own_names: HashMap<&'a str, &'a str>,
    /// folder -> in which of the [`CONFIGS`] `go` can import it: it builds a file
    /// there that is no test, the files name one package and not `main`, and it
    /// refuses none of them.
    importable: HashMap<&'a str, [bool; CONFIGS]>,
    /// file -> in which of the [`CONFIGS`] `go` builds it: an import there has to
    /// be importable in each. All of them for a file that it builds in none.
    needs: HashMap<&'a str, [bool; CONFIGS]>,
    /// Where the modules start, for the files that no `go.mod` covers.
    guess: Modules<'a>,
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// What is left of `path` below `start`: `tax/rates` of `example.com/shop/tax/rates`.
fn below<'p>(path: &'p str, start: &str) -> Option<&'p str> {
    let rest = path.strip_prefix(start)?;
    (rest.is_empty() || start.is_empty() || rest.starts_with('/')).then(|| rest.trim_start_matches('/'))
}

/// `folder` and what is written behind it, with `..` taken back. `None` when it
/// leads out of the repository.
fn join(folder: &str, written: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in written.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The ends of the names of the files of C, C++ and Objective-C that `go` reads in
/// a package.
const GO_READS: [&str; 9] = ["c", "cc", "cpp", "cxx", "m", "h", "hh", "hpp", "hxx"];

/// `to` as `filepath.Rel` writes it from `from`: both from the root of the
/// repository, `to` with a `..` in front for each step out of it.
fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|p| !p.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|p| !p.is_empty()).collect();
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let parts: Vec<&str> = from[same..]
        .iter()
        .map(|_| "..")
        .chain(to[same..].iter().copied())
        .collect();
    match parts.is_empty() {
        true => ".".to_string(),
        false => parts.join("/"),
    }
}

/// A folder written so that `go` takes it as one (`ToDirectoryPath`): `./lib` of
/// `lib`.
fn directory_path(path: &str) -> String {
    match path == "." || path == ".." || path.starts_with("./") || path.starts_with("../") {
        true => path.to_string(),
        false => format!("./{path}"),
    }
}

impl<'a> Packages<'a> {
    pub fn new(ix: &Index<'a>, input: &'a ResolveInput) -> Packages<'a> {
        let mut packages = Packages::default();
        let said = input.imports.iter().filter(|site| site.name == go::PACKAGE);
        let own: HashMap<&str, (&str, &str)> = said
            .map(|site| (site.file_path.as_str(), (site.module.as_str(), site.alias.as_str())))
            .collect();
        // folder -> in each of the CONFIGS, whether `go` refuses or may not know a
        // file there, how many of its files it builds that are no test, and the
        // names of their packages.
        #[derive(Clone, Default)]
        struct Seen<'n> {
            refused: bool,
            count: usize,
            names: BTreeSet<&'n str>,
            /// It builds a file there that uses cgo.
            cgo: bool,
        }
        let mut built: HashMap<&str, Vec<Seen>> = HashMap::new();
        // folder -> the names of its files that `go` reads, as it folds case: two
        // that differ only there it refuses (`FoldDup`). Beyond ASCII this folds more
        // than `go` does.
        let mut folded: HashMap<&str, HashMap<String, usize>> = HashMap::new();
        let fold = |name: &str| name.to_uppercase().to_lowercase();
        for file in ix.files().filter(|f| f.lang == lang::GO) {
            let folder = folder_of(&file.path);
            let files = packages.files.entry(folder).or_default();
            let on_each = built.entry(folder).or_insert_with(|| vec![Seen::default(); CONFIGS]);
            // `go` reads no file whose name starts with `_` or `.`, and refuses a
            // package with a file whose name starts with another sign (`SafeArg`).
            let name_of_file = file_name(&file.path);
            if name_of_file.starts_with(['_', '.']) {
                continue;
            }
            *folded.entry(folder).or_default().entry(fold(name_of_file)).or_default() += 1;
            if !go::is_safe_arg(name_of_file) {
                on_each.iter_mut().for_each(|seen| seen.refused = true);
            }
            let (name, alias) = match own.get(file.path.as_str()) {
                Some(&(name, alias)) => (Some(name).filter(|n| !n.is_empty()), alias),
                None => (None, "_"),
            };
            let is_test = file.path.ends_with("_test.go");
            let states = go::built_states(alias);
            let needs: [bool; CONFIGS] = states.map(|s| matches!(s, Built::Yes | Built::Cgo | Built::Unknown));
            packages.needs.insert(
                &file.path,
                match needs.contains(&true) {
                    true => needs,
                    false => [true; CONFIGS],
                },
            );
            // `go` leaves out a file of the package `documentation`, and takes a
            // test's package `x_test` as `x`.
            let counted = name != Some("documentation");
            let name = name.map(|n| {
                if is_test {
                    n.strip_suffix("_test").unwrap_or(n)
                } else {
                    n
                }
            });
            for (seen, state) in on_each.iter_mut().zip(states) {
                match state {
                    Built::No => {}
                    // Not known whether `go` builds it: nothing is sure there.
                    Built::Broken | Built::Unknown => seen.refused = true,
                    Built::NameOnly if counted => seen.names.extend(name),
                    Built::Yes | Built::Cgo if counted => {
                        seen.names.extend(name);
                        seen.count += usize::from(!is_test);
                        seen.cgo |= state == Built::Cgo;
                    }
                    Built::NameOnly | Built::Yes | Built::Cgo => {}
                }
            }
            // Neither a test nor a program can be imported.
            if is_test || name == Some("main") {
                continue;
            }
            files.push(&file.path);
            packages.own_names.extend(name.map(|name| (folder, name)));
        }
        // Of C, C++ and Objective-C, `go` reads the files of a package too: it refuses
        // one whose name starts with a sign, and, where cgo is on, their code where no
        // file uses cgo (with cgo off it drops them). Taken as built everywhere, as
        // their names and constraints are not read here.
        let c_like = [lang::C, lang::CPP, lang::OBJC];
        for file in ix.files().filter(|f| c_like.contains(&f.lang.as_str())) {
            let name_of_file = file_name(&file.path);
            let Some(on_each) = built.get_mut(folder_of(&file.path)) else {
                continue;
            };
            let extension = name_of_file.rsplit_once('.').map_or("", |(_, e)| e);
            if name_of_file.starts_with(['_', '.']) || !GO_READS.contains(&extension) {
                continue;
            }
            let source = !extension.starts_with('h');
            *folded
                .entry(folder_of(&file.path))
                .or_default()
                .entry(fold(name_of_file))
                .or_default() += 1;
            for (at, seen) in on_each.iter_mut().enumerate() {
                let (_, cgo) = go::config(at);
                seen.refused |= !go::is_safe_arg(name_of_file) || (source && cgo && !seen.cgo);
            }
        }
        for (folder, names) in folded {
            if names.values().any(|&count| count > 1) {
                for seen in built.get_mut(folder).into_iter().flatten() {
                    seen.refused = true;
                }
            }
        }
        for (folder, on_each) in built {
            let importable =
                |seen: &Seen| !seen.refused && seen.count > 0 && seen.names.len() <= 1 && !seen.names.contains("main");
            let mut each = [false; CONFIGS];
            for (at, seen) in on_each.iter().enumerate() {
                each[at] = importable(seen) && !folder.contains(['\r', '\n']);
            }
            packages.importable.insert(folder, each);
        }
        // By folder, in an order that does not depend on the one of the input. Every
        // `go.mod` ends the module above it, and every `go.work` is where `go` stops
        // looking for one, even when nothing is read from them.
        let mut modules: BTreeMap<&str, Module> = BTreeMap::new();
        let mut workspaces: BTreeMap<&str, Workspace> = BTreeMap::new();
        for file in ix.files() {
            let folder = folder_of(&file.path);
            let name = file_name(&file.path);
            // `Go.mod` is a `go.mod` where the disk ignores case, and none where it
            // does not: nothing is sure of it.
            if name.eq_ignore_ascii_case("go.mod") {
                modules.entry(folder).or_default().refused |= name != "go.mod";
            } else if name.eq_ignore_ascii_case("go.work") {
                workspaces.entry(folder).or_default().unread |= name != "go.work";
            }
        }
        // A `go.mod` with two paths gives none: `go` refuses it. Of two versions of Go
        // the newer counts, whatever the order of the input.
        let mut paths: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let newer = |old: Option<&'a str>, said: &'a str| {
            old.into_iter()
                .chain([said])
                .max_by(|a, b| go::compare_go(a, b).then(a.cmp(b)))
        };
        for site in &input.imports {
            let folder = folder_of(&site.file_path);
            let said = site.module.as_str();
            match (site.name.as_str(), file_name(&site.file_path)) {
                (go::MODULE, "go.mod") => drop(paths.entry(folder).or_default().insert(said)),
                (go::GO, "go.mod") => {
                    let module = modules.entry(folder).or_default();
                    module.go = newer(module.go, said);
                }
                (go::REQUIRE, "go.mod") => modules.entry(folder).or_default().required.push((said, &site.alias)),
                (go::EXCLUDE, "go.mod") => {
                    if let Some(excluded) = said.split_once('@') {
                        modules.entry(folder).or_default().excluded.push(excluded);
                    }
                }
                (go::REPLACE, "go.mod") => modules
                    .entry(folder)
                    .or_default()
                    .replaced
                    .push(Replace::of(site, folder)),
                (go::UNREAD, "go.mod") => {
                    let module = modules.entry(folder).or_default();
                    match site.alias.as_str() {
                        go::AS_MAIN => module.refused_as_main = true,
                        go::ALONE => module.refused_alone = true,
                        _ => module.refused = true,
                    }
                }
                (go::REPLACE, "go.work") => workspaces
                    .entry(folder)
                    .or_default()
                    .replaced
                    .push(Replace::of(site, folder)),
                (go::USE, "go.work") => {
                    let used = folder_from(folder, &site.alias);
                    let place = said.parse().unwrap_or(u32::MAX);
                    workspaces.entry(folder).or_default().used.push((place, used));
                }
                (go::GO, "go.work") => {
                    let work = workspaces.entry(folder).or_default();
                    work.go = newer(work.go, said);
                }
                (go::UNREAD, "go.work") => workspaces.entry(folder).or_default().unread = true,
                _ => {}
            }
        }
        for (folder, paths) in paths {
            let mut paths = paths.into_iter();
            let module = modules.entry(folder).or_default();
            match (paths.next(), paths.next()) {
                (Some(path), None) => module.path = path,
                _ => module.refused = true,
            }
        }
        // Each replacement once, in one order: two lines that say the same are no
        // two answers. The modules of a workspace in the order of its lines.
        let lines = modules.values_mut().map(|m| &mut m.replaced);
        for replaced in lines.chain(workspaces.values_mut().map(|w| &mut w.replaced)) {
            replaced.sort();
            replaced.dedup();
        }
        for work in workspaces.values_mut() {
            work.used.sort();
        }
        // The folders of the modules of the repository by their path.
        let mut by_path: HashMap<&str, Vec<&str>> = HashMap::new();
        for (folder, module) in modules.iter().filter(|(_, m)| !m.path.is_empty()) {
            by_path.entry(module.path).or_default().push(folder);
        }
        // What the guess goes by: the folders and the imports of the files that no
        // `go.mod` with a path covers.
        let uncovered = |path: &str| covering(&modules, path).is_none();
        let go_files = ix.files().filter(|f| f.lang == lang::GO && uncovered(&f.path));
        let folders: BTreeSet<&'a str> = go_files.map(|f| folder_of(&f.path)).collect();
        let imported = input.imports.iter().filter(|site| {
            let is_go = ix.file(&site.file_path).is_some_and(|f| f.lang == lang::GO);
            is_go && is_import(site) && site.alias != "_" && uncovered(&site.file_path)
        });
        packages.guess = Modules::new(&folders, &imported.map(|site| site.module.as_str()).collect());
        // `go` refuses two imports that differ only in case.
        let mut spellings: HashMap<String, BTreeSet<&str>> = HashMap::new();
        for site in input.imports.iter().filter(|site| is_import(site)) {
            if ix.file(&site.file_path).is_some_and(|f| f.lang == lang::GO) {
                spellings
                    .entry(site.module.to_lowercase())
                    .or_default()
                    .insert(&site.module);
            }
        }
        let collides = |path: &str| spellings.get(&path.to_lowercase()).is_some_and(|all| all.len() > 1);
        // What `go` builds for each module, and what a path is there.
        let mut checked: HashMap<&str, bool> = HashMap::new();
        let mut sources: HashMap<&str, Source> = HashMap::new();
        let mut builds: HashMap<Source, Build> = HashMap::new();
        let mut found: HashMap<(Source, &str), Package> = HashMap::new();
        for site in input.imports.iter().filter(|site| site.alias != "_" && is_import(site)) {
            let Some(file) = ix.file(&site.file_path).filter(|f| f.lang == lang::GO) else {
                continue;
            };
            let path = site.module.as_str();
            let package = match module_at(&modules, folder_of(&file.path)) {
                // cgo, no folder.
                _ if path == "C" => Package::Outside,
                None => packages.guess.folder(path),
                // `go` builds nothing in a module without a path.
                Some(own) if modules[own].path.is_empty() => packages.guess.folder(path).unsure(),
                Some(own) => {
                    let source = *sources
                        .entry(own)
                        .or_insert_with(|| source_of(&modules, &workspaces, &mut checked, own));
                    let build = builds
                        .entry(source)
                        .or_insert_with(|| Build::new(&modules, &workspaces, source));
                    let package = *found
                        .entry((source, path))
                        .or_insert_with(|| packages.find(&modules, &by_path, build, path));
                    allowed(package, modules[own].path, own, &file.path, path)
                }
            };
            // `go` refuses two imports that differ only in case, and a folder that it
            // cannot import wherever it builds the file.
            let package = match package {
                Package::Folder {
                    path: folder,
                    sure: true,
                } if collides(path) || !packages.covers(folder, &file.path) => Package::Folder {
                    path: folder,
                    sure: false,
                },
                other => other,
            };
            let mut name = site.alias.as_str();
            if name == "." {
                packages.dotted.entry(&file.path).or_default().push(package);
                continue;
            }
            if let (true, Some((path, _))) = (site.name.is_empty(), package.folder()) {
                name = packages.own_names.get(path).copied().unwrap_or(name);
            }
            match packages.named.entry(&file.path).or_default().entry(name) {
                Entry::Vacant(free) => {
                    free.insert(package);
                }
                // The name of a package of elsewhere is only taken from its path, and
                // that is not always the right one.
                Entry::Occupied(mut taken) if *taken.get() != package => {
                    taken.insert(Package::Unknown(&site.module));
                }
                Entry::Occupied(_) => {}
            }
        }
        packages
    }

    /// The folder of `rest` within the module in `module`, when it holds a package
    /// there: the folder has files of Go, and no `go.mod` between makes it one of
    /// another module. The flag is false when no `go.mod` is in `module`, which `go`
    /// refuses for the folder of a `replace` line.
    fn package_in(&self, modules: &BTreeMap<&'a str, Module<'a>>, module: &str, rest: &str) -> Option<(&'a str, bool)> {
        let folder = join(module, rest)?;
        let (&found, _) = self.files.get_key_value(folder.as_str())?;
        match module_at(modules, found) {
            Some(owner) if owner == module => Some((found, true)),
            // Not a module, and no other one below it holds the folder.
            owner if !modules.contains_key(module) && owner.is_none_or(|o| below(module, o).is_some()) => {
                Some((found, false))
            }
            _ => None,
        }
    }

    /// True when `go` can import `folder` in each of the [`CONFIGS`] where it builds
    /// `file`.
    fn covers(&self, folder: &str, file: &str) -> bool {
        let Some(importable) = self.importable.get(folder) else {
            return false;
        };
        let needs = self.needs.get(file).copied().unwrap_or([true; CONFIGS]);
        needs.iter().zip(importable).all(|(needed, can)| !needed || *can)
    }

    /// The package that `path` is for the files of the main modules of `build`. As
    /// `go` does it, each module of the build whose path is in front of it is looked
    /// at, and when two hold the package it is none of them.
    fn find(
        &self,
        modules: &BTreeMap<&'a str, Module<'a>>,
        by_path: &HashMap<&'a str, Vec<&'a str>>,
        build: &Build<'_, 'a>,
        path: &'a str,
    ) -> Package<'a> {
        if !go::is_import_path(path) {
            return Package::Unknown(path);
        }
        // The folders that hold it for sure, by the length of the path of their module.
        let mut sure: BTreeMap<&'a str, usize> = BTreeMap::new();
        // Those that hold it by a version that is not known, by a `go.mod` that is not
        // there, or as another module, by the same length.
        let mut unsure: BTreeMap<&'a str, usize> = BTreeMap::new();
        let mut other: BTreeMap<&'a str, usize> = BTreeMap::new();
        // Those of a `replace` line for a path that the build does not require, which
        // `go` does not use; they count when no module of the build holds it.
        let mut unused: BTreeSet<&'a str> = BTreeSet::new();
        // The length of the longest path in front of it that is taken from elsewhere.
        let mut elsewhere = 0;
        let hold = |map: &mut BTreeMap<&'a str, usize>, folder: &'a str, start: &str| {
            let length = map.entry(folder).or_default();
            *length = start.len().max(*length);
        };
        // Each path in front of it, and the path itself. `go` and `toolchain` stand
        // for Go itself, and are no module that holds a package.
        let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
        let starts: Vec<&'a str> = ends.map(|end| &path[..end]).collect();
        // The folders of the main modules that hold it. With a `go.work`, `go` takes
        // the package from the one module of the workspace that holds it, whatever
        // other modules of the build hold.
        let mut in_main: BTreeSet<&'a str> = BTreeSet::new();
        for start in &starts {
            let Some(folder) = build.mains.get(start) else {
                continue;
            };
            let found = below(path, start).and_then(|rest| self.package_in(modules, folder, rest));
            if let Some((found, _)) = found {
                hold(&mut sure, found, start);
                in_main.insert(found);
            }
        }
        // A folder that comes with Go: `go` may find it there too.
        let standard = go::may_be_standard(path);
        if build.workspace {
            let mut held = in_main.iter();
            match (held.next(), held.next()) {
                (Some(_), Some(_)) => return Package::Unknown(path),
                (Some(&folder), None) => {
                    return Package::Folder {
                        path: folder,
                        sure: build.trusted && !standard,
                    }
                }
                _ => {}
            }
        }
        for start in starts {
            if build.mains.contains_key(start) || matches!(start, "go" | "toolchain") {
                continue;
            }
            let rest = below(path, start).unwrap_or("");
            let used = build.has(start);
            let taken = build.taken(start);
            match &taken {
                None if used => elsewhere = start.len().max(elsewhere),
                None => {}
                Some((folders, is_sure)) => {
                    for folder in folders {
                        let Some(folder) = folder else {
                            if used {
                                elsewhere = start.len().max(elsewhere);
                            }
                            continue;
                        };
                        match self.package_in(modules, folder, rest) {
                            Some((found, true)) if used && *is_sure => hold(&mut sure, found, start),
                            Some((found, _)) if used => hold(&mut unsure, found, start),
                            Some((found, _)) => {
                                unused.insert(found);
                            }
                            None => {}
                        }
                    }
                }
            }
            // Another module of the repository with this path, which the build has
            // from elsewhere when it requires it, and perhaps when its `go.mod` files
            // need not name all it has. Not one that a `replace` line takes from
            // somewhere for sure.
            if used && taken.as_ref().is_some_and(|(_, sure)| *sure) {
                continue;
            }
            for folder in by_path.get(start).into_iter().flatten() {
                if let Some((found, _)) = self.package_in(modules, folder, rest) {
                    if !build.complete {
                        hold(&mut other, found, start);
                    }
                    unused.insert(found);
                }
            }
        }
        let mut sure = sure.into_iter();
        match (sure.next(), sure.next()) {
            // Two modules of the build hold it: `go` refuses to choose.
            (Some(_), Some(_)) => Package::Unknown(path),
            (Some((folder, length)), None) => {
                // A module with a longer path may hold it as well, and a line for a
                // version that is not known may take it from another folder.
                let longer = |(o, l): (&&str, &usize)| *o != folder && *l > length;
                let alone = elsewhere < length && !unsure.iter().chain(&other).any(longer);
                let differs = unsure.keys().any(|o| *o != folder);
                Package::Folder {
                    path: folder,
                    sure: build.trusted && alone && !differs && !standard,
                }
            }
            (None, _) => {
                let mut maybe: BTreeSet<&'a str> = unsure.into_keys().chain(other.into_keys()).collect();
                if maybe.is_empty() {
                    maybe = unused;
                }
                let mut maybe = maybe.into_iter();
                match (maybe.next(), maybe.next()) {
                    (Some(path), None) => Package::Folder { path, sure: false },
                    (Some(_), Some(_)) => Package::Unknown(path),
                    (None, _) => Package::Outside,
                }
            }
        }
    }

    /// The package that `name` is in `file`. None when the file imports nothing
    /// under that name.
    pub fn named(&self, file: &str, name: &str) -> Option<Package<'a>> {
        self.named.get(file)?.get(name).copied()
    }

    /// The packages whose names `file` has without a package in front.
    pub fn dotted(&self, file: &str) -> impl Iterator<Item = Package<'a>> + '_ {
        self.dotted.get(file).into_iter().flatten().copied()
    }

    /// True when a bare name in the file `from` can be one that the file `to`
    /// defines: both are in one package, which is a folder, or `from` imports the
    /// package of `to` with a dot.
    pub fn reaches(&self, from: &str, to: &str) -> bool {
        let folder = folder_of(to);
        let last = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let mut dotted = self.dotted.get(from).into_iter().flatten();
        folder_of(from) == folder
            || dotted.any(|package| match package {
                Package::Folder { path, .. } | Package::Guessed(path) => *path == folder,
                Package::Outside => false,
                Package::Unknown(path) => last(path) == last(folder),
            })
    }

    /// What the files of `folder` define as `name` for other folders.
    pub fn defined<'s>(
        &'s self,
        ix: &'s Index<'a>,
        folder: &str,
        name: &'s str,
        want: Want,
    ) -> impl Iterator<Item = &'a SymbolRec> + 's {
        let files = self.files.get(folder).into_iter().flatten();
        files.flat_map(move |file| ix.at_top(file, name, want))
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// True for the site of an import, and false for one that says what a file calls
/// its own package or what a `go.mod` or a `go.work` says.
fn is_import(site: &ImportSite) -> bool {
    !matches!(
        site.name.as_str(),
        go::PACKAGE | go::MODULE | go::REPLACE | go::USE | go::REQUIRE | go::GO | go::UNREAD | go::EXCLUDE
    )
}

/// The folder of the nearest `go.mod` at or above `folder`.
fn module_at<'k>(modules: &BTreeMap<&'k str, Module<'_>>, mut folder: &str) -> Option<&'k str> {
    loop {
        if let Some((at, _)) = modules.get_key_value(folder) {
            return Some(at);
        }
        if folder.is_empty() {
            return None;
        }
        folder = folder_of(folder);
    }
}

/// The nearest `go.mod` above `file`, when it gives a path: its folder. `go` builds
/// nothing with one that gives none.
fn covering<'k>(modules: &BTreeMap<&'k str, Module<'_>>, file: &str) -> Option<&'k str> {
    module_at(modules, folder_of(file)).filter(|at| !modules[at].path.is_empty())
}

/// `package` as the file `file` of the module in `own`, whose path is `module`, may
/// import it: Go lets only the code below the folder in front of the last
/// `internal` of a path import it.
fn allowed<'a>(package: Package<'a>, module: &str, own: &str, file: &str, path: &'a str) -> Package<'a> {
    let parts: Vec<&str> = path.split('/').collect();
    let Some(at) = parts.iter().rposition(|part| *part == "internal") else {
        return package;
    };
    let parent = parts[..at].join("/");
    let inner = below(folder_of(file), own).unwrap_or("");
    let importer: Vec<&str> = [module, inner].into_iter().filter(|p| !p.is_empty()).collect();
    match (package, below(&importer.join("/"), &parent).is_some()) {
        (Package::Folder { .. }, false) => Package::Unknown(path),
        _ => package,
    }
}

impl<'a> Resolver<'_, 'a> {
    /// The package that stands in front of a name written at `at`: `tax` in
    /// `tax.Rate()`, and `http` in `http.DefaultClient.Do()`. Nothing when a
    /// variable hides it there. The flag is true for the package itself.
    pub fn go_package(&self, at: At, receiver: &str) -> Option<(Package<'a>, bool)> {
        let (package, rest) = receiver.split_once('.').unwrap_or((receiver, ""));
        let found = self.packages.named(at.file, package)?;
        // What is called on a result or on an element is of a type nobody wrote.
        let plain = rest.chars().all(|c| c.is_alphanumeric() || c == '_');
        (plain && self.meanings.of(at, package).is_empty()).then_some((found, rest.is_empty()))
    }

    /// `tax.Rate` where `tax` is a package of the repository: what that folder
    /// defines.
    pub fn in_go_package(&self, at: At, receiver: &str, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let (package, true) = self.go_package(at, receiver)? else {
            return None;
        };
        let (path, sure) = package.folder()?;
        let found = one(self.packages.defined(self.ix, path, name, want).collect())?;
        Some((found, if sure { Prov::IMPORTED } else { Prov::INFERRED_RECEIVER }))
    }

    /// True when `receiver.name` is nothing of the repository: the package in front
    /// is none of it, or the folder of the package has no such name. A guessed
    /// folder says neither.
    pub fn leaves_by_go_package(&self, at: At, receiver: &str, name: &str) -> bool {
        match self.go_package(at, receiver) {
            Some((Package::Outside, _)) => true,
            Some((Package::Folder { path, .. }, true)) => {
                self.packages.defined(self.ix, path, name, Want::Any).next().is_none()
            }
            _ => false,
        }
    }

    /// True when `receiver.name` in a Go file can be what `file` defines. A name
    /// behind a package is one of its folder; behind a guessed one it can be of
    /// any.
    pub fn go_package_reaches(&self, at: At, receiver: &str, file: &str) -> bool {
        match self.go_package(at, receiver) {
            Some((Package::Folder { path, .. }, true)) => folder_of(file) == path,
            _ => true,
        }
    }

    /// A bare name that a dot import brings in. The own package has none of that name
    /// then: the compiler refuses it.
    pub fn in_go_dot_import(&self, at: At, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let dotted = self.packages.dotted.get(at.file)?.iter();
        let folders = dotted.filter_map(|package| match package {
            Package::Folder { path, sure: true } => Some(*path),
            _ => None,
        });
        let found = folders.flat_map(|folder| self.packages.defined(self.ix, folder, name, want));
        Some((one(found.collect())?, Prov::IMPORTED))
    }
}
