//! The packages of Go. An import names a folder: the `go.mod` nearest to the file
//! says with which path the folders of its module start, and its `replace` lines
//! which paths are taken from which folders. With that a name behind a package is
//! looked up in exactly one folder, or it is none of the repository.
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
use argus_core::{go, lang, ResolveInput, SymbolRec};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What the path of an import stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Package<'a> {
    /// A folder of the repository. `sure`: of the module of the file itself, or of a
    /// folder that its `go.mod` names. Another module of the repository can also be
    /// taken from where it is published, in another version. Without a `go.mod`,
    /// `sure` when the guess has more than the last part of the path to go by.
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
}

/// What one `go.mod` says.
#[derive(Default)]
struct Module<'a> {
    path: &'a str,
    /// A path taken from elsewhere, and the folder; `None` outside of the repository.
    replaced: Vec<(&'a str, Option<String>)>,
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

impl<'a> Packages<'a> {
    pub fn new(ix: &Index<'a>, input: &'a ResolveInput) -> Packages<'a> {
        let mut packages = Packages::default();
        let said = input.imports.iter().filter(|site| site.name == go::PACKAGE);
        let own: HashMap<&str, &str> = said
            .map(|site| (site.file_path.as_str(), site.module.as_str()))
            .collect();
        for file in ix.files().filter(|f| f.lang == lang::GO) {
            let folder = folder_of(&file.path);
            let files = packages.files.entry(folder).or_default();
            // Neither a test nor a program can be imported.
            let name = own.get(file.path.as_str()).copied();
            if file.path.ends_with("_test.go") || name == Some("main") {
                continue;
            }
            files.push(&file.path);
            packages.own_names.extend(name.map(|name| (folder, name)));
        }
        // By folder, in an order that does not depend on the one of the input.
        let mut modules: BTreeMap<&str, Module> = BTreeMap::new();
        for site in &input.imports {
            let folder = folder_of(&site.file_path);
            match site.name.as_str() {
                go::MODULE if is_go_mod(&site.file_path) => modules.entry(folder).or_default().path = &site.module,
                go::REPLACE if is_go_mod(&site.file_path) => {
                    let target = (!site.alias.is_empty()).then(|| join(folder, &site.alias)).flatten();
                    let replaced = &mut modules.entry(folder).or_default().replaced;
                    replaced.push((&site.module, target));
                }
                _ => {}
            }
        }
        // What the guess goes by: the folders and the imports of the files that no
        // `go.mod` covers.
        let uncovered = |path: &str| covering(&modules, path).is_none();
        let go_files = ix.files().filter(|f| f.lang == lang::GO && uncovered(&f.path));
        let folders: BTreeSet<&'a str> = go_files.map(|f| folder_of(&f.path)).collect();
        let imported = input.imports.iter().filter(|site| {
            let is_go = ix.file(&site.file_path).is_some_and(|f| f.lang == lang::GO);
            is_go && is_import(site) && site.alias != "_" && uncovered(&site.file_path)
        });
        packages.guess = Modules::new(&folders, &imported.map(|site| site.module.as_str()).collect());
        for site in input.imports.iter().filter(|site| site.alias != "_") {
            let Some(file) = ix.file(&site.file_path).filter(|f| f.lang == lang::GO) else {
                continue;
            };
            let package = packages.find(&modules, &file.path, &site.module);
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

    /// The package that `path` is in `file`. As Go has it, the module with the
    /// longest path in front of it holds it. Without a `go.mod` it is guessed.
    fn find(&self, modules: &BTreeMap<&str, Module<'a>>, file: &str, path: &'a str) -> Package<'a> {
        let Some((folder, own)) = covering(modules, file) else {
            return self.guess.folder(path);
        };
        // The path of each module that can hold it, its folder, and whether the own
        // `go.mod` says so.
        let mut holders: Vec<(&str, Option<&str>, bool)> = vec![(own.path, Some(folder), true)];
        holders.extend(own.replaced.iter().map(|(old, new)| (*old, new.as_deref(), true)));
        let others = modules
            .iter()
            .filter(|(other, m)| **other != folder && !m.path.is_empty());
        holders.extend(others.map(|(other, m)| (m.path, Some(*other), false)));
        holders.retain(|(start, ..)| below(path, start).is_some());
        let Some(longest) = holders.iter().map(|(start, ..)| start.len()).max() else {
            return Package::Outside;
        };
        holders.retain(|(start, ..)| start.len() == longest);
        // What the own `go.mod` says goes before another module with that path.
        if holders.iter().any(|(.., sure)| *sure) {
            holders.retain(|(.., sure)| *sure);
        }
        let [(start, folder, sure)] = holders.as_slice() else {
            // Two modules with one path: an example and a copy of it, or two
            // versions that are replaced by two folders.
            return Package::Unknown(path);
        };
        let rest = below(path, start).unwrap_or("");
        let folder = folder.and_then(|folder| join(folder, rest));
        match folder.and_then(|folder| self.files.get_key_value(folder.as_str())) {
            Some((&folder, _)) => Package::Folder {
                path: folder,
                sure: *sure,
            },
            // Nothing of it is in the graph: it was generated, or is not there.
            None => Package::Outside,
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

fn is_go_mod(path: &str) -> bool {
    path.rsplit('/').next() == Some("go.mod")
}

/// True for the site of an import, and false for one that says what a file calls
/// its own package or what a `go.mod` says.
fn is_import(site: &argus_core::ImportSite) -> bool {
    !matches!(site.name.as_str(), go::PACKAGE | go::MODULE | go::REPLACE)
}

/// The nearest `go.mod` above `file` that gives a path: its folder, and what it says.
fn covering<'m, 'k, 'a>(modules: &'m BTreeMap<&'k str, Module<'a>>, file: &str) -> Option<(&'k str, &'m Module<'a>)> {
    let mut folder = folder_of(file);
    loop {
        if let Some((at, module)) = modules.get_key_value(folder).filter(|(_, m)| !m.path.is_empty()) {
            return Some((at, module));
        }
        if folder.is_empty() {
            return None;
        }
        folder = folder_of(folder);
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
