//! Which type of the repository a written name means, by the rules of the
//! language it is written in: what is around it, the imports of its file, its
//! package or namespace.
//!
//! What an import of Java, Kotlin, C#, Go or Rust says is told by its
//! [`ImportSite`](argus_core::ImportSite); without any, the name alone is left,
//! and one type of that name in the whole repository is a guess. Which folder an
//! import of Go stands for is asked of [`crate::go`].

use crate::crates::{Crate, Crates, Place};
use crate::go::{Package, Packages};
use crate::imports::{Imports, Slot};
use crate::symbols::{Index, Lang, Want};
use crate::written::folder_of;
use argus_core::{kind, lang, ImportSite, ResolveInput, SymbolRec};
use std::collections::{BTreeSet, HashMap};

/// What a name of a type stands for.
#[derive(Debug, Clone)]
pub(crate) enum Meant<'a> {
    /// A type of the repository, and whether the source leads to it without a guess.
    One(&'a SymbolRec, bool),
    Several(Vec<&'a SymbolRec>),
    /// No type of the repository.
    Outside,
    /// The source names something that is not read here.
    Unclear,
}

impl<'a> Meant<'a> {
    fn of(found: Vec<&'a SymbolRec>, sure: bool) -> Meant<'a> {
        match found.as_slice() {
            [] => Meant::Outside,
            [only] => Meant::One(only, sure),
            _ => Meant::Several(found),
        }
    }

    fn or_else(self, next: impl FnOnce() -> Meant<'a>) -> Meant<'a> {
        match self {
            Meant::Outside => next(),
            found => found,
        }
    }
}

pub(crate) struct Types<'r, 'a> {
    ix: &'r Index<'a>,
    imports: &'r Imports<'a>,
    /// The package a file says it is in.
    packages: HashMap<&'a str, &'a str>,
    /// (file, name there) -> the package or path it is imported from, and its name in it.
    named: HashMap<(&'a str, &'a str), Vec<(&'a str, &'a str)>>,
    /// File -> the packages it can name everything of.
    wild: HashMap<&'a str, Vec<&'a str>>,
    /// The same for every file in a folder (`global using Shop.Models;`).
    wild_below: Vec<(&'a str, &'a str)>,
    /// (family, whole name) -> the types, for the languages that have whole names.
    by_full_name: HashMap<(&'a str, String), Vec<&'a SymbolRec>>,
    /// The types, functions and methods of Go, whose files of one folder are one
    /// package: (folder, name of the type or "", name).
    by_folder: HashMap<(&'a str, &'a str, &'a str), Vec<&'a SymbolRec>>,
    /// The folder each import of Go stands for.
    go: &'r Packages<'a>,
    crates: Crates<'a>,
}

impl<'r, 'a> Types<'r, 'a> {
    pub fn new(
        ix: &'r Index<'a>,
        imports: &'r Imports<'a>,
        go: &'r Packages<'a>,
        input: &'a ResolveInput,
    ) -> Types<'r, 'a> {
        let mut types = Types {
            ix,
            imports,
            packages: HashMap::new(),
            named: HashMap::new(),
            wild: HashMap::new(),
            wild_below: Vec::new(),
            by_full_name: HashMap::new(),
            by_folder: HashMap::new(),
            go,
            crates: Crates::new(ix),
        };
        let mut sites: Vec<_> = input.imports.iter().collect();
        sites.sort_by_key(|s| (&s.file_path, &s.module, &s.name, &s.alias));
        sites.dedup_by_key(|s| (&s.file_path, &s.module, &s.name, &s.alias));
        // Those of Go, of `go.mod` and of `go.work` are read in [`crate::go`].
        let is_go = |path: &str| matches!(ix.lang_name(path), lang::GO | "go.mod" | "go.work");
        let of_types = |s: &&ImportSite| ix.lang(&s.file_path) == Lang::Other && !is_go(&s.file_path);
        for site in sites.into_iter().filter(of_types) {
            let file = site.file_path.as_str();
            match (site.name.as_str(), site.alias.as_str()) {
                ("", "") => {
                    types.packages.insert(file, &site.module);
                }
                ("*", "global") => types.wild_below.push((folder_of(file), &site.module)),
                ("*", _) => types.wild.entry(file).or_default().push(&site.module),
                (name, alias) => {
                    let of_name = types.named.entry((file, alias)).or_default();
                    of_name.push((&site.module, name));
                }
            }
        }
        let mut symbols: Vec<&'a SymbolRec> = ix.symbols().collect();
        symbols.sort_by(|a, b| a.id.cmp(&b.id));
        for s in symbols {
            types.note(s);
        }
        types
    }

    fn note(&mut self, s: &'a SymbolRec) {
        let file = s.file_path.as_str();
        let Some(inner) = self.inner_name(s) else { return };
        match self.ix.lang_name(file) {
            lang::GO => {
                let owner = inner.rsplit_once('.').map_or("", |(owner, _)| owner);
                self.by_folder
                    .entry((folder_of(file), owner, &s.name))
                    .or_default()
                    .push(s);
            }
            lang::CSHARP if Want::Type.admits(&s.kind) => {
                self.by_full_name
                    .entry(("csharp", inner.to_string()))
                    .or_default()
                    .push(s);
            }
            _ if Want::Type.admits(&s.kind) => {
                if let Some(package) = self.packages.get(file) {
                    let family = self.ix.family(file);
                    self.by_full_name
                        .entry((family, joined(package, inner)))
                        .or_default()
                        .push(s);
                }
            }
            _ => {}
        }
    }

    /// The name of a symbol inside its file: `Shop.Models.Order`, `Outer.Inner`.
    /// `None` for the module of the file.
    pub fn inner_name(&self, s: &'a SymbolRec) -> Option<&'a str> {
        let module = self.ix.module_of(&s.file_path)?;
        s.qualified_name.strip_prefix(&module.qualified_name)?.strip_prefix('.')
    }

    /// The name of a type with its namespace or package, when it is known.
    fn full_name(&self, s: &'a SymbolRec) -> Option<String> {
        let inner = self.inner_name(s)?;
        match self.ix.lang_name(&s.file_path) {
            lang::CSHARP => Some(inner.to_string()),
            _ => Some(joined(self.packages.get(s.file_path.as_str())?, inner)),
        }
    }

    /// The type that `written` means in the code of `user` in `file`. An alias is
    /// followed to what it stands for.
    pub fn named(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let (mut user, mut file, mut written) = (user, file, written.trim());
        let mut certain = true;
        // An alias of an alias is the most that real code has.
        for _ in 0..4 {
            let found = self.without_alias(user, file, written);
            let Meant::One(only, sure) = found else { return found };
            certain &= sure;
            let lang = self.ix.lang_name(&only.file_path);
            if only.kind != kind::TYPE || (lang == lang::GO && !is_go_alias(only)) {
                return Meant::One(only, certain);
            }
            let Some(next) = alias_of(only, lang).filter(|next| *next != written || only.file_path != file) else {
                return Meant::Unclear;
            };
            (user, file, written) = (only, &only.file_path, next);
        }
        Meant::Unclear
    }

    fn without_alias(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        if written.is_empty() {
            return Meant::Unclear;
        }
        match (self.ix.lang(file), self.ix.lang_name(file)) {
            (Lang::Other, lang::GO) => self.in_go(file, written),
            (Lang::Other, lang::RUST) => self.in_rust(user, file, written),
            (Lang::Other, lang::CSHARP) => self.in_csharp(user, file, written),
            (Lang::Other, _) if self.packages.contains_key(file) => self.in_jvm(user, file, written),
            (Lang::Other, _) => {
                let (first, rest) = split(written);
                let near = self.around(user, file, first).or_else(|| self.in_folder(file, first));
                self.nested(near, rest)
                    .or_else(|| self.anywhere(user, file, last_part(written)))
            }
            _ => self.in_script(user, file, written),
        }
    }

    /// A type named in the scopes around the code: in its class, in the class
    /// around that, and at last at the top of its file.
    fn around(&self, user: &SymbolRec, file: &str, name: &str) -> Meant<'a> {
        if user.file_path != file {
            return Meant::of(self.one_of_each(self.ix.at_top(file, name, Want::Type)), true);
        }
        let mut scope = user.qualified_name.as_str();
        loop {
            let found = self.types_at(file, &format!("{scope}.{name}"));
            if !found.is_empty() {
                return Meant::of(found, true);
            }
            match scope.rsplit_once('.') {
                Some((outer, _)) => scope = outer,
                None => return Meant::Outside,
            }
        }
    }

    fn types_at(&self, file: &str, qualified_name: &str) -> Vec<&'a SymbolRec> {
        let mut found = self.ix.in_scope(file, qualified_name);
        found.retain(|s| Want::Type.admits(&s.kind));
        self.one_of_each(found)
    }

    /// True when the package of the file is read, so that a type no import and no
    /// package of it has is none of the repository.
    pub fn knows_packages(&self, file: &str) -> bool {
        self.packages.contains_key(file)
    }

    /// True when an import of the file binds the first part of a name.
    pub fn imports_by_name(&self, file: &str, written: &str) -> bool {
        self.named.contains_key(&(file, split(written).0))
    }

    /// A type in another one: `Inner` of `Outer.Inner`.
    pub fn nested(&self, outer: Meant<'a>, rest: &str) -> Meant<'a> {
        let mut found = outer;
        for part in rest.split('.').filter(|p| !p.is_empty()) {
            let Meant::One(outer, sure) = found else { return found };
            let inner = self.types_at(&outer.file_path, &format!("{}.{part}", outer.qualified_name));
            found = Meant::of(inner, sure);
        }
        found
    }

    /// Where the package is not read, the folder is most often the package.
    fn in_folder(&self, file: &str, name: &str) -> Meant<'a> {
        if self.ix.family(file) != "jvm" {
            return Meant::Outside;
        }
        let near = |s: &&SymbolRec| {
            folder_of(&s.file_path) == folder_of(file) && !self.inner_name(s).unwrap_or(".").contains('.')
        };
        let found = self.ix.named_iter(name, Want::Type).filter(near).collect();
        Meant::of(self.one_of_each(found), false)
    }

    /// One type of that name in the whole repository is a guess.
    fn anywhere(&self, user: &SymbolRec, file: &str, name: &str) -> Meant<'a> {
        let family = self.ix.family(file);
        let mut found: Vec<&SymbolRec> = self
            .ix
            .named_iter(name, Want::Type)
            .filter(|s| self.ix.family(&s.file_path) == family && (user.is_test || !s.is_test))
            .collect();
        if found.iter().any(|s| !is_impl(s)) {
            found.retain(|s| !is_impl(s));
        }
        Meant::of(self.one_of_each(found), false)
    }

    /// The symbols that are one type are counted as one: the parts of a class that
    /// is written in several places, an interface that is merged with a class.
    fn one_of_each(&self, found: Vec<&'a SymbolRec>) -> Vec<&'a SymbolRec> {
        let order = |s: &SymbolRec| match s.kind.as_str() {
            kind::CLASS => 0,
            kind::ENUM => 1,
            kind::INTERFACE => 2,
            _ => 3,
        };
        let mut sorted = found;
        sorted.sort_by(|a, b| (order(a), &a.id).cmp(&(order(b), &b.id)));
        let mut each: Vec<&'a SymbolRec> = Vec::new();
        for s in sorted {
            if !each.iter().any(|e| self.are_one(e, s)) {
                each.push(s);
            }
        }
        each
    }

    fn are_one(&self, a: &'a SymbolRec, b: &'a SymbolRec) -> bool {
        if a.file_path == b.file_path && a.qualified_name == b.qualified_name {
            return true;
        }
        is_partial(a) && is_partial(b) && self.full_name(a).is_some() && self.full_name(a) == self.full_name(b)
    }

    /// Of types with one whole name, which two modules of a repository can have,
    /// the one of the module of `file`.
    fn pick(&self, found: Vec<&'a SymbolRec>, file: &str) -> Meant<'a> {
        let found = self.one_of_each(found);
        if found.len() < 2 {
            return Meant::of(found, true);
        }
        let module = |path: &str| match path.find("src/") {
            Some(at) if at == 0 || path[..at].ends_with('/') => path[..at].to_string(),
            _ => folder_of(path).to_string(),
        };
        let own: Vec<&SymbolRec> = found
            .iter()
            .copied()
            .filter(|s| module(&s.file_path) == module(file))
            .collect();
        match own.as_slice() {
            [only] => Meant::One(only, true),
            _ => Meant::Several(found),
        }
    }

    fn with_full_name(&self, family: &'a str, full: String, file: &str) -> Meant<'a> {
        match self.by_full_name.get(&(family, full)) {
            Some(found) => self.pick(found.clone(), file),
            None => Meant::Outside,
        }
    }

    /// Java and Kotlin: the classes around the code, an import of the name, the
    /// package of the file, the packages it imports everything of. A name none of
    /// them has is one of `java.lang` or of a library.
    fn in_jvm(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let family = self.ix.family(file);
        let (first, rest) = split(written);
        let around = self.around(user, file, first);
        if !matches!(around, Meant::Outside) {
            return self.nested(around, rest);
        }
        // Nothing else can have a name that is imported.
        match self.named.get(&(file, first)).map(Vec::as_slice) {
            Some([(package, name)]) => {
                return self.nested(self.with_full_name(family, joined(package, name), file), rest);
            }
            Some(_) => return Meant::Unclear,
            None => {}
        }
        let package = self.packages.get(file).copied().unwrap_or("");
        let near = self.with_full_name(family, joined(package, first), file).or_else(|| {
            let of = |package: &&str| self.by_full_name.get(&(family, joined(package, first)));
            let wild = self.wild.get(file).into_iter().flatten();
            let found = wild.filter_map(of).flatten().copied().collect();
            self.pick(found, file)
        });
        // `org.shop.Owner`, written with its package.
        self.nested(near, rest)
            .or_else(|| self.with_full_name(family, written.to_string(), file))
    }

    /// C#: the class and the namespaces around the code, then the `using` lines.
    /// A project file can name more namespaces, so that the one type of that name
    /// in the repository is still a guess when none of these has it.
    fn in_csharp(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let full = |name: String| self.with_full_name("csharp", name, file);
        let (first, rest) = split(written);
        let mut scope = self.inner_name(user).unwrap_or("");
        loop {
            let found = full(joined(scope, written));
            if !matches!(found, Meant::Outside) {
                return found;
            }
            match scope.rsplit_once('.') {
                Some((outer, _)) => scope = outer,
                None if scope.is_empty() => break,
                None => scope = "",
            }
        }
        if let Some([(namespace, name)]) = self.named.get(&(file, first)).map(Vec::as_slice) {
            let renamed = joined(&joined(namespace, name), rest);
            return full(renamed);
        }
        let below = self.wild_below.iter().filter(|(folder, _)| is_below(file, folder));
        let used = self.wild.get(file).into_iter().flatten().chain(below.map(|(_, n)| n));
        let used: BTreeSet<&str> = used.copied().collect();
        let of = |namespace: &&str| self.by_full_name.get(&("csharp", joined(namespace, written)));
        let found = used.iter().filter_map(of).flatten().copied().collect();
        self.pick(found, file).or_else(|| {
            let found = self.anywhere(user, file, last_part(written));
            match found {
                // `Other.Order` is no `Shop.Order`.
                Meant::One(only, _) if !rest.is_empty() => {
                    let whole = self.full_name(only).unwrap_or_default();
                    let fits = whole == written || whole.ends_with(&format!(".{written}"));
                    if fits {
                        found
                    } else {
                        Meant::Outside
                    }
                }
                found => found,
            }
        })
    }

    /// Go: the folder of the file is its package, and another package is named
    /// in front of the type. Which folder that is, [`crate::go`] says.
    fn in_go(&self, file: &str, written: &str) -> Meant<'a> {
        let in_package = |found, sure| Meant::of(self.one_of_each(found), sure);
        match written.rsplit_once('.') {
            // `net/http.Client`: the path of a package of the standard library.
            Some((package, _)) if package.contains('/') => Meant::Outside,
            Some((package, name)) => match self.go_package(file, package) {
                Some(Package::Outside) => Meant::Outside,
                Some(package) => match package.folder() {
                    Some((folder, sure)) => in_package(self.in_go_package(folder, name, Want::Type), sure),
                    None => Meant::Unclear,
                },
                None => Meant::Unclear,
            },
            None => in_package(self.of_go(folder_of(file), "", written, Want::Type), true).or_else(|| {
                // A dot import brings the names of another package in.
                for package in self.go.dotted(file) {
                    let Some((folder, _)) = package.folder() else { continue };
                    let found = in_package(self.in_go_package(folder, written, Want::Type), true);
                    if let Meant::One(..) | Meant::Several(_) = found {
                        return found;
                    }
                }
                Meant::Outside
            }),
        }
    }

    /// What a package of Go has: a type or a function for the owner "", else the
    /// methods of the type `owner`.
    pub fn of_go(&self, folder: &str, owner: &str, name: &str, want: Want) -> Vec<&'a SymbolRec> {
        let found = self.by_folder.get(&(folder, owner, name)).into_iter().flatten();
        found.copied().filter(|s| want.admits(&s.kind)).collect()
    }

    /// The package that a Go file calls `name` ([`crate::go`]). None when the file
    /// imports nothing under that name.
    pub fn go_package(&self, file: &str, name: &str) -> Option<Package<'a>> {
        self.go.named(file, name)
    }

    /// What the package of Go in `folder` has under `name` for other folders.
    pub fn in_go_package(&self, folder: &str, name: &str, want: Want) -> Vec<&'a SymbolRec> {
        self.go.defined(self.ix, folder, name, want).collect()
    }

    /// Rust: the modules around the code, what an import binds, and else the one
    /// type of that name.
    fn in_rust(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let (first, rest) = written.split_once("::").unwrap_or((written, ""));
        if let Some([(path, name)]) = self.named.get(&(file, first)).map(Vec::as_slice) {
            let whole: Vec<&str> = [path, name, rest].into_iter().filter(|p| !p.is_empty()).collect();
            return self.at_rust_path(user, file, &whole.join("::"), Want::Type);
        }
        if rest.is_empty() {
            return self
                .around(user, file, written)
                .or_else(|| self.anywhere(user, file, written));
        }
        self.at_rust_path(user, file, written, Want::Type)
    }

    /// The function that a path of Rust names, and whether it says so without a guess.
    pub fn rust_function(&self, user: &'a SymbolRec, file: &str, path: &str) -> Option<(&'a SymbolRec, bool)> {
        match self.at_rust_path(user, file, path, Want::Callable) {
            Meant::One(found, sure) => Some((found, sure)),
            _ => None,
        }
    }

    /// What a path of Rust names: in the module it says, or where that hands it on
    /// from (`pub use store::Store`), which is not read and so a guess.
    fn at_rust_path(&self, user: &'a SymbolRec, file: &str, path: &str, want: Want) -> Meant<'a> {
        let mut parts: Vec<&str> = path.split("::").collect();
        let name = parts.pop().unwrap_or("");
        let found = match want {
            Want::Type => match self.anywhere(user, file, name) {
                Meant::One(only, _) => vec![only],
                Meant::Several(found) => found,
                Meant::Outside => Vec::new(),
                Meant::Unclear => return Meant::Unclear,
            },
            _ => {
                let all = self.ix.named_iter(name, want).filter(|s| s.kind == kind::FUNCTION);
                all.filter(|s| self.ix.lang_name(&s.file_path) == lang::RUST && (user.is_test || !s.is_test))
                    .collect()
            }
        };
        if found.is_empty() {
            return self.not_found_at(&parts);
        }
        let mut own = self.rust_place(user);
        let mut parts = parts.into_iter().peekable();
        let (folder, modules) = match parts.next() {
            None => return Meant::of(found, false),
            Some("crate") => {
                own.modules.truncate(own.root);
                (own.folder, own.modules)
            }
            Some("self") => (own.folder, own.modules),
            Some("super") => {
                own.modules.pop();
                while parts.next_if_eq(&"super").is_some() {
                    own.modules.pop();
                }
                (own.folder, own.modules)
            }
            Some(name) => match self.crates.named(name, &found) {
                Crate::In(folder) => (folder, Vec::new()),
                Crate::Several => return Meant::of(found, false),
                Crate::Unknown => return self.behind_unknown(name, parts.collect(), found),
            },
        };
        let modules: Vec<&str> = modules.into_iter().chain(parts).collect();
        let places = found.iter().map(|s| (*s, self.rust_place(s)));
        let here: Vec<_> = places.filter(|(_, place)| place.folder == folder).collect();
        let at = |fits: &dyn Fn(&[&str]) -> bool| -> Vec<&'a SymbolRec> {
            let found = here.iter().filter(|(_, place)| fits(&place.modules));
            found.map(|(s, _)| *s).collect()
        };
        let mut exact = at(&|place| place == modules);
        if exact.iter().any(|s| s.file_path == file) {
            exact.retain(|s| s.file_path == file);
        }
        if !exact.is_empty() {
            return Meant::of(exact, true);
        }
        for near in [at(&|place| place.starts_with(&modules)), at(&|_| true)] {
            if !near.is_empty() {
                // The tests in a file can import its own type from where it is handed on.
                let is_here = near.iter().all(|s| s.file_path == file);
                return Meant::of(near, is_here);
            }
        }
        // The crate hands on what another one has.
        Meant::of(found, false)
    }

    /// A path to no type or function of its name. In a crate of the repository the
    /// name can be one that a module hands on under another (`pub use x::Real as
    /// Shown`), or that a macro makes, and the `use` lines of Rust are not read
    /// here: so it is not said to be a library's.
    fn not_found_at(&self, modules: &[&str]) -> Meant<'a> {
        match modules.first() {
            Some(&("crate" | "self" | "super")) => Meant::Unclear,
            Some(first) if self.crates.named(first, &[]) != Crate::Unknown => Meant::Unclear,
            _ => Meant::Outside,
        }
    }

    /// A path that starts with the name of no crate that is here: a library, or a
    /// module that something brings in without naming it (`use super::*`).
    fn behind_unknown(&self, first: &str, rest: Vec<&str>, found: Vec<&'a SymbolRec>) -> Meant<'a> {
        let modules: Vec<&str> = std::iter::once(first).chain(rest).collect();
        let is_there = |s: &&SymbolRec| self.rust_place(s).modules.ends_with(&modules);
        Meant::of(found.into_iter().filter(is_there).collect(), false)
    }

    /// The crate and the modules around a symbol of Rust.
    fn rust_place(&self, s: &'a SymbolRec) -> Place<'a> {
        let mut place = self.crates.place(&s.file_path);
        let Some(inner) = self.inner_name(s) else { return place };
        let file = &s.qualified_name[..s.qualified_name.len() - inner.len()];
        // Up to the first type or function that is around it.
        let mut scope = file.trim_end_matches('.').to_string();
        for part in inner.split('.') {
            scope = format!("{scope}.{part}");
            let is_module = |s: &&SymbolRec| s.kind == kind::MODULE;
            if !self.ix.in_scope(&s.file_path, &scope).iter().any(is_module) {
                break;
            }
            place.modules.push(part);
        }
        place
    }

    /// Python, TypeScript and JavaScript: the file, then its imports. Only a name that
    /// the file says nothing of is matched by the name.
    fn in_script(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let (ix, imports) = (self.ix, self.imports);
        let is_here = |file: &str, name: &str| !ix.at_top(file, name, Want::Type).is_empty();
        let from = |file: &'a str, name: &'a str, alias: &str| {
            if let Some(found) = imports.exported(ix, file, name, alias, Want::Type) {
                return Meant::One(found, true);
            }
            let handed_on = imports.origin_of(file, name, &is_here);
            let found = handed_on.map(|(file, name)| self.one_of_each(ix.at_top(file, name, Want::Type)));
            match found {
                Some(found) if !found.is_empty() => Meant::of(found, true),
                _ => Meant::Unclear,
            }
        };
        if let Some((module, name)) = written.rsplit_once('.') {
            return match imports.module_path(ix, file, module) {
                Some(Slot::One(target)) => {
                    let found = self.one_of_each(ix.at_top(target, name, Want::Type));
                    match found.as_slice() {
                        [] => imports
                            .exported(ix, target, name, name, Want::Type)
                            .map_or(Meant::Unclear, |s| Meant::One(s, true)),
                        _ => Meant::of(found, true),
                    }
                }
                Some(Slot::Ambiguous) => Meant::Unclear,
                None if imports.is_of_library(file, module) => Meant::Outside,
                None => match self.in_script(user, file, module) {
                    Meant::One(outer, sure) => self.nested(Meant::One(outer, sure), name),
                    _ => Meant::Unclear,
                },
            };
        }
        let here = self.one_of_each(ix.at_top(file, written, Want::Type));
        if !here.is_empty() {
            return Meant::of(here, true);
        }
        match imports.name(file, written) {
            Some(Slot::One((target, name))) => return from(target, name, written),
            Some(Slot::Ambiguous) => return Meant::Unclear,
            None => {}
        }
        if imports.is_of_library(file, written) {
            return Meant::Outside;
        }
        // A module, or an import that leads to no file that is here.
        if imports.binds(file, written) || imports.module(file, written).is_some() {
            return Meant::Unclear;
        }
        self.around(user, file, written)
            .or_else(|| self.anywhere(user, file, written))
    }

    /// Whether an `impl` gives its methods to a type that its own crate does not
    /// define: one of another crate that is called so.
    pub fn is_for_another(&self, s: &SymbolRec) -> bool {
        let in_crate = |t: &&SymbolRec| self.crates.folder(&t.file_path) == self.crates.folder(&s.file_path);
        let mut own = self.ix.named_iter(&s.name, Want::Type).filter(in_crate);
        is_impl(s) && own.all(is_impl)
    }

    /// Whether the repository only gives traits to a type of Rust that is called so,
    /// and has none of its own.
    pub fn is_never_declared(&self, file: &str, name: &str) -> bool {
        self.ix.lang_name(file) == lang::RUST && self.ix.named_iter(name, Want::Type).all(is_trait_impl)
    }

    /// The blocks that add members to a type of this name, when it is not said to
    /// which of several: two modules of a crate of Rust can each have a `Store`.
    pub fn unplaced(&self, of: &SymbolRec) -> Vec<&'a SymbolRec> {
        if self.ix.lang_name(&of.file_path) != lang::RUST {
            return Vec::new();
        }
        let placed = self.parts_of_rust(of);
        let all = self.ix.named_iter(&of.name, Want::Type);
        let others =
            all.filter(|s| is_impl(s) && self.crates.folder(&s.file_path) == self.crates.folder(&of.file_path));
        others.filter(|s| !placed.iter().any(|(p, _)| p.id == s.id)).collect()
    }

    fn parts_of_rust(&self, of: &SymbolRec) -> Vec<(&'a SymbolRec, bool)> {
        // An `impl Store` is in the crate that defines `Store`.
        let in_crate = |s: &&SymbolRec| self.crates.folder(&s.file_path) == self.crates.folder(&of.file_path);
        let all: Vec<&SymbolRec> = self.ix.named_iter(&of.name, Want::Type).filter(in_crate).collect();
        let defined = all.iter().filter(|s| !is_impl(s)).count();
        if defined > 1 {
            return Vec::new();
        }
        let is_sure = |s: &SymbolRec| defined == 1 && !is_trait_impl(s) && !is_trait_impl(of);
        let others = all.into_iter().filter(|s| s.id != of.id);
        others.map(|s| (s, is_sure(s))).collect()
    }

    /// The places a type is written in: the parts of a class of C#, the `impl`
    /// blocks of a type of Rust in other files. Each with whether the source says
    /// that it is of this type.
    pub fn parts(&self, of: &'a SymbolRec) -> Vec<(&'a SymbolRec, bool)> {
        let mut parts = vec![(of, true)];
        match self.ix.lang_name(&of.file_path) {
            lang::CSHARP if is_partial(of) => {
                let full = self.full_name(of).unwrap_or_default();
                let same = self.by_full_name.get(&("csharp", full)).into_iter().flatten();
                parts.extend(same.filter(|s| s.id != of.id && is_partial(s)).map(|s| (*s, true)));
            }
            lang::RUST => parts.extend(self.parts_of_rust(of)),
            // An interface and a class of one name and one file are merged.
            _ => {
                let same = self.ix.in_scope(&of.file_path, &of.qualified_name);
                let others = same.into_iter().filter(|s| s.id != of.id && Want::Type.admits(&s.kind));
                parts.extend(others.map(|s| (s, true)));
            }
        }
        parts
    }
}

fn joined(scope: &str, name: &str) -> String {
    match (scope, name) {
        ("", name) => name.to_string(),
        (scope, "") => scope.to_string(),
        _ => format!("{scope}.{name}"),
    }
}

/// The first part of a name, and the rest of it.
fn split(written: &str) -> (&str, &str) {
    written.split_once('.').unwrap_or((written, ""))
}

fn last_part(written: &str) -> &str {
    written.rsplit(['.', ':']).next().unwrap_or(written)
}

fn is_below(file: &str, folder: &str) -> bool {
    folder.is_empty() || file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// True for a block that adds members to a type that its file does not define.
fn is_impl(s: &SymbolRec) -> bool {
    s.signature.starts_with("impl") || s.signature.starts_with("unsafe impl")
}

pub(crate) fn is_trait_impl(s: &SymbolRec) -> bool {
    is_impl(s) && s.signature.contains(" for ")
}

fn is_partial(s: &SymbolRec) -> bool {
    s.signature.split_whitespace().any(|word| word == "partial")
}

/// `type Store = data.Store`, where `type Store data.Store` makes a type of its own
/// that has its own methods.
fn is_go_alias(s: &SymbolRec) -> bool {
    let declared = s.body.trim_start().trim_start_matches("type ").trim_start();
    let behind = declared.strip_prefix(s.name.as_str()).unwrap_or("");
    behind.trim_start().starts_with('=')
}

/// What TypeScript makes a new type with. Its members are those of the type in it,
/// or some of them, or others.
const MAKES_TYPES: [&str; 11] = [
    "Awaited",
    "Exclude",
    "Extract",
    "InstanceType",
    "NonNullable",
    "Omit",
    "Partial",
    "Pick",
    "Readonly",
    "Required",
    "ReturnType",
];

/// What an alias stands for: `GraphStore` of `type Store = GraphStore;`. `None`
/// when that is more than a name.
fn alias_of<'a>(s: &'a SymbolRec, lang: &str) -> Option<&'a str> {
    let (_, behind) = s.body.split_once('=')?;
    let written = behind.split([';', '\n']).next().unwrap_or(behind).trim();
    let written = match lang {
        lang::GO => written.trim_start_matches('*'),
        _ => written,
    };
    let (name, behind) = written.split_at(written.find('<').unwrap_or(written.len()));
    let name = name.trim_end_matches('?').trim();
    let is_name = name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'));
    let is_whole = behind.is_empty() || behind.ends_with('>');
    (is_name && is_whole && !name.is_empty() && !MAKES_TYPES.contains(&name)).then_some(name)
}
