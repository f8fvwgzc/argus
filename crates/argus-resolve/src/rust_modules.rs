//! What a path of Rust names, followed from module to module as the compiler does:
//! through the files of `mod store;`, and through what a `use` brings into a module or
//! hands on to others (`pub use files::open`).
//!
//! `#[cfg]` is not decided and what a macro makes is not seen here. So of two things that
//! a name can stand for none is chosen, and a name that a module does not have is not said
//! to be nowhere.

use crate::crates::{Crate, Crates};
use crate::lookup::Resolver;
use crate::reach::takes_self;
use crate::script_modules::way;
use crate::symbols::{one, Index, Want};
use crate::types::{is_for_any, is_impl, Meant};
use crate::written::folder_of;
use argus_core::{kind, lang, ImportSite, SymbolRec};
use std::collections::{HashMap, HashSet};

/// How many names are looked up for one question: modules that bring in everything of
/// each other can lead to one place on very many ways.
const MOST_NAMES: usize = 2_000;

/// The longest way from `use` to `use`.
const LONGEST_WAY: usize = 32;

/// The types that every module knows without a `use`.
const PRELUDE: [&str; 5] = ["Box", "Option", "Result", "String", "Vec"];

/// The place of a module in [`Modules::all`].
type Number = usize;

/// A file, or a `mod` with braces in one.
struct Module<'a> {
    symbol: &'a SymbolRec,
    /// The modules that declare it: two for a file that two crates have.
    outer: Vec<Number>,
    /// The modules it declares: two of one name where `#[cfg]` chooses the file.
    inner: HashMap<&'a str, Vec<Number>>,
    /// The names that `use`s bring in.
    uses: HashMap<&'a str, Vec<Use<'a>>>,
    /// `use store::*`
    globs: Vec<Use<'a>>,
    /// Not all of it is known: its file is not found, or it stands in a function, where
    /// what a `use` brings in is told with each call.
    is_lost: bool,
}

/// What a `use` brings into a module.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Use<'a> {
    /// Who else can take it from there: `pub`, `pub(crate)`, "" for nobody.
    given: &'a str,
    /// The path in front, "" for a crate: `use shop_core as core`.
    module: &'a str,
    name: &'a str,
}

/// The modules of every crate, and how they are connected.
#[derive(Default)]
pub(crate) struct Modules<'a> {
    all: Vec<Module<'a>>,
    /// File and qualified name of a module.
    by_name: HashMap<(&'a str, &'a str), Number>,
    /// The module that a file is.
    files: HashMap<&'a str, Number>,
    /// Module by module.
    homes: Vec<Home<'a>>,
}

/// Which crates have a module.
struct Home<'a> {
    /// The folders of their settings.
    folders: Vec<&'a str>,
    /// Every way up from it ends at a file that a crate begins with.
    is_known: bool,
}

impl<'a> Modules<'a> {
    /// `sites` are the import sites of Rust, in a fixed order.
    pub fn new(ix: &Index<'a>, crates: &Crates<'a>, sites: &[&'a ImportSite]) -> Modules<'a> {
        let is_module = |s: &&SymbolRec| s.kind == kind::MODULE && ix.lang_name(&s.file_path) == lang::RUST;
        let mut symbols: Vec<&'a SymbolRec> = ix.symbols().filter(is_module).collect();
        symbols.sort_by_key(|s| (&s.file_path, &s.qualified_name, &s.id));
        symbols.dedup_by_key(|s| (&s.file_path, &s.qualified_name));
        let mut modules = Modules::default();
        for symbol in symbols {
            let number = modules.all.len();
            modules
                .by_name
                .insert((&symbol.file_path, &symbol.qualified_name), number);
            if ix.module_of(&symbol.file_path).is_some_and(|m| m.id == symbol.id) {
                modules.files.insert(&symbol.file_path, number);
            }
            modules.all.push(Module {
                symbol,
                outer: Vec::new(),
                inner: HashMap::new(),
                uses: HashMap::new(),
                globs: Vec::new(),
                is_lost: false,
            });
        }
        modules.connect(sites);
        modules.bring_in(sites);
        modules.homes = (0..modules.all.len()).map(|n| modules.home(crates, n)).collect();
        modules
    }

    fn home(&self, crates: &Crates<'a>, number: Number) -> Home<'a> {
        let file = |n: &Number| self.all[*n].symbol.file_path.as_str();
        let roots = self.roots(number);
        let mut folders: Vec<&'a str> = roots.iter().chain([&number]).map(|n| crates.folder(file(n))).collect();
        folders.sort_unstable();
        folders.dedup();
        Home {
            folders,
            is_known: roots.iter().all(|n| is_crate_root(file(n))),
        }
    }

    /// The module that stands at `place` (`tests::inner`) in a file.
    fn at_place(&self, file: &str, place: &str) -> Option<Number> {
        let own = *self.files.get(file)?;
        if place.is_empty() {
            return Some(own);
        }
        let name = format!("{}.{}", self.all[own].symbol.qualified_name, place.replace("::", "."));
        self.by_name.get(&(file, name.as_str())).copied()
    }

    /// Finds the file or the braces of every `mod`.
    fn connect(&mut self, sites: &[&'a ImportSite]) {
        let given = GivenFiles::new(sites);
        for number in 0..self.all.len() {
            let symbol = self.all[number].symbol;
            let file = symbol.file_path.as_str();
            if self.files.get(file) == Some(&number) {
                continue;
            }
            let (scope, name) = symbol.qualified_name.rsplit_once('.').unwrap_or_default();
            let (Some(&own), Some(&outer)) = (self.files.get(file), self.by_name.get(&(file, scope))) else {
                // Behind `super::` is the module around the function.
                let mut around = std::iter::successors(Some(scope), |scope| Some(scope.rsplit_once('.')?.0));
                let outer = around.find_map(|scope| self.by_name.get(&(file, scope)));
                self.all[number].outer = outer.copied().into_iter().collect();
                self.all[number].is_lost = true;
                continue;
            };
            let own = self.all[own].symbol.qualified_name.as_str();
            let place = scope.strip_prefix(own).unwrap_or("").trim_start_matches('.');
            // The resolver is not given the text of a symbol, and `mod name;` is one line.
            let is_line = symbol.start_line == symbol.end_line;
            let mut found: Vec<Number> = match is_line {
                true => given.of(file, place, name, &|path| self.files.get(path).copied()),
                false => Vec::new(),
            };
            if found.is_empty() {
                self.all[number].is_lost = is_line;
                found.push(number);
            }
            for inner in &found {
                self.all[*inner].outer.push(outer);
            }
            let name = symbol.name.as_str();
            self.all[outer].inner.entry(name).or_default().extend(found);
        }
    }

    fn bring_in(&mut self, sites: &[&'a ImportSite]) {
        for site in sites.iter().filter(|s| !s.name.is_empty()) {
            let (given, alias) = site.alias.rsplit_once(' ').unwrap_or(("", &site.alias));
            let (place, alias) = alias.rsplit_once("::").unwrap_or(("", alias));
            let Some(number) = self.at_place(&site.file_path, place) else {
                continue;
            };
            let used = Use {
                given,
                module: &site.module,
                name: &site.name,
            };
            let module = &mut self.all[number];
            match alias {
                "*" => module.globs.push(used),
                _ => module.uses.entry(alias).or_default().push(used),
            }
        }
    }

    /// The innermost module around a symbol, or the symbol itself when it is one.
    fn around(&self, user: &SymbolRec) -> Option<Number> {
        let mut scope = user.qualified_name.as_str();
        loop {
            if let Some(found) = self.around_at(user, scope) {
                return Some(found);
            }
            scope = scope.rsplit_once('.')?.0;
        }
    }

    /// The module with the qualified name `scope`, when a symbol is in it. The function
    /// `read` and what stands in it are not in the file that `mod read;` names beside it.
    fn around_at(&self, symbol: &SymbolRec, scope: &str) -> Option<Number> {
        let number = *self.by_name.get(&(symbol.file_path.as_str(), scope))?;
        let module = self.all[number].symbol;
        let is_file = || self.files.get(symbol.file_path.as_str()) == Some(&number);
        let has_lines = module.start_line < module.end_line || module.start_line == symbol.start_line;
        let is_in = module.id == symbol.id || (scope != symbol.qualified_name && (has_lines || is_file()));
        is_in.then_some(number)
    }

    /// The name of a symbol as its module can write it: `Store` and `other::Rows` for the
    /// blocks `impl Store` and `impl Shows for other::Rows`.
    pub fn path_in_module(&self, symbol: &SymbolRec) -> Option<String> {
        let module = self.all[self.around(symbol)?].symbol;
        let inner = symbol.qualified_name.strip_prefix(module.qualified_name.as_str())?;
        Some(inner.strip_prefix('.')?.replace('.', "::"))
    }

    /// Whether a symbol stands in a module, and in no function or type there.
    pub fn is_in_module(&self, symbol: &SymbolRec) -> bool {
        let scope = symbol.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
        self.around_at(symbol, scope).is_some()
    }

    /// Whether two symbols of a file are in one module, which is as far as the code of
    /// one sees the other without a `use`.
    pub fn are_together(&self, a: &SymbolRec, b: &SymbolRec) -> bool {
        self.around(a) == self.around(b)
    }

    /// The path that the one `use` of the name around `user` gives it.
    pub fn used(&self, user: &SymbolRec, name: &str) -> Option<String> {
        match self.all[self.around(user)?].uses.get(name)?.as_slice() {
            [used] => Some(used.path()),
            _ => None,
        }
    }

    /// What `path` names in the code of `user`: a function, a type, whatever `want` is.
    /// [`Meant::Unclear`] when it leads to a module that has no such name, as far as that
    /// is known here, and `None` when it cannot be followed to its end.
    pub fn follow(
        &self,
        ix: &Index<'a>,
        crates: &Crates<'a>,
        user: &SymbolRec,
        path: &str,
        want: Want,
    ) -> Option<Meant<'a>> {
        let from = self.around(user)?;
        let mut walk = Walk {
            modules: self,
            ix,
            crates,
            open: Vec::new(),
            left: MOST_NAMES,
        };
        let found = walk.path(from, path, Some(want));
        match found.symbols.as_slice() {
            [only] => Some(Meant::One(only, !found.is_outside && !found.is_unknown)),
            [] if found.is_unknown => None,
            [] if found.is_outside => Some(Meant::Outside),
            [] => Some(Meant::Unclear),
            _ => Some(Meant::Several(found.symbols)),
        }
    }

    /// The modules around one, itself first.
    fn all_around(&self, number: Number) -> Vec<Number> {
        let mut found = vec![number];
        let mut at = 0;
        while let Some(next) = found.get(at) {
            for outer in &self.all[*next].outer {
                if !found.contains(outer) {
                    found.push(*outer);
                }
            }
            at += 1;
        }
        found
    }

    /// The modules that `crate` stands for: two for a file that two crates have.
    fn roots(&self, number: Number) -> Vec<Number> {
        let mut around = self.all_around(number);
        around.retain(|n| self.all[*n].outer.is_empty());
        around
    }

    /// Whether the modules `by`, which take everything of the module `from`, get what is
    /// `written` there: `pub fn open()`, `pub(crate) struct Store`.
    fn is_given(&self, from: Number, by: &[Number], written: &str) -> bool {
        let is_in = |by: &Number, module: Number| self.all_around(*by).contains(&module);
        let whom = written.strip_prefix("pub").filter(|rest| !rest.starts_with(is_word));
        let whom = whom.map(|rest| rest.strip_prefix('(').unwrap_or("").trim_start());
        by.iter().all(|by| match whom {
            Some("") => true,
            Some(whom) if whom.starts_with("super") => self.all[from].outer.iter().any(|outer| is_in(by, *outer)),
            Some(whom) if whom.starts_with("crate") || whom.starts_with("in") => {
                let roots = self.roots(from);
                self.roots(*by).iter().any(|root| roots.contains(root))
            }
            _ => is_in(by, from),
        })
    }
}

impl<'a> Modules<'a> {
    /// Whether the code of `user` sees what is `written` in the module of `symbol`:
    /// `fn open()`, `pub(super) struct Tree`. Where a step of that is not known, it can.
    pub fn sees(&self, user: &SymbolRec, symbol: &SymbolRec, written: &str) -> bool {
        let (Some(by), Some(from)) = (self.around(user), self.around(symbol)) else {
            return true;
        };
        // What has no `pub` is for the modules in it, and those are known from there.
        let is_known = self.homes[by].is_known && (self.homes[from].is_known || !written.starts_with("pub"));
        !is_known || self.is_given(from, &[by], written)
    }

    /// Whether a crate that has the code of `user` can know what one with `symbol` has.
    pub fn are_connected(&self, crates: &Crates<'a>, user: &SymbolRec, symbol: &SymbolRec) -> bool {
        let (Some(by), Some(from)) = (self.around(user), self.around(symbol)) else {
            return true;
        };
        let to = &self.homes[from].folders;
        let mut folders = self.homes[by].folders.iter();
        folders.any(|from| to.iter().any(|to| crates.reaches(from, to)))
    }

    /// Whether a module has a `use` of `name` that gives it no name: `use anyhow::Context as _`
    fn takes_silently(&self, number: Number, name: &str) -> impl Iterator<Item = Use<'a>> + '_ {
        let silent = self.all[number].uses.get("_").into_iter().flatten();
        let name = name.to_string();
        silent.filter(move |used| used.name == name).copied()
    }

    /// Whether the module around the code brings in a trait of a library by its name.
    pub fn brings_in_from_library(&self, ix: &Index<'a>, crates: &Crates<'a>, user: &SymbolRec, name: &str) -> bool {
        let Some(number) = self.around(user) else {
            return false;
        };
        let is_outside = |path: &str| matches!(self.follow(ix, crates, user, path, Want::Type), Some(Meant::Outside));
        is_outside(name) || self.takes_silently(number, name).any(|used| is_outside(&used.path()))
    }
}

impl<'a> Resolver<'_, 'a> {
    /// Whether a receiver is a path of Rust to a module or a crate: `store::` of
    /// `store::open()` and `crate::store` of `crate::store::open()`, but no `shop::Store`.
    pub fn is_module(&self, file: &str, receiver: &str) -> bool {
        let last = receiver.trim_end_matches("::").rsplit("::").next().unwrap_or("");
        receiver.contains("::")
            && last.starts_with(|c: char| c.is_lowercase() || c == '_')
            && receiver.chars().all(|c| is_word(c) || c == ':')
            && self.ix.lang_name(file) == lang::RUST
    }

    /// The functions called `name` that the functions around the code of `user` have in
    /// them. A call there means them before those of the module.
    pub fn in_rust_function(&self, user: &SymbolRec, file: &str, name: &str) -> Vec<&'a SymbolRec> {
        let mut found = self.ix.in_file(file, name, Want::Callable);
        found.retain(|s| is_below(user, s) && !self.types.is_in_rust_module(s));
        found
    }

    /// What a bare `name` calls when that is in the same file: a function in the function
    /// around the code, else what the module around that has, or brings in from another
    /// one of the file (`use super::*`), else a macro.
    pub fn in_rust_file(&self, user: &SymbolRec, file: &str, name: &str) -> Option<&'a SymbolRec> {
        match self.in_rust_function(user, file, name).as_slice() {
            [] => match self.types.in_rust(user, file, name, Want::Callable) {
                Meant::One(found, true) if found.file_path == file => Some(found),
                Meant::Unclear => self.macro_above(user, file, name),
                _ => None,
            },
            [only] => Some(only),
            _ => None,
        }
    }

    /// The macro of that name in the modules around the code. It needs no `use` there.
    fn macro_above(&self, user: &SymbolRec, file: &str, name: &str) -> Option<&'a SymbolRec> {
        let mut found = self.ix.in_file(file, name, Want::Callable);
        found.retain(|s| s.signature.starts_with("macro_rules!") && is_below(user, s));
        one(found)
    }

    /// The function that code of Rust hands over as `prefix::name`, or as `name` with the
    /// prefix "": one of a module, or behind a type one of that (`Store::list`).
    pub fn at_rust_path(&self, user: &SymbolRec, file: &str, prefix: &str, name: &str) -> Option<&'a SymbolRec> {
        if self.ix.lang_name(file) != lang::RUST {
            return None;
        }
        let path = match prefix {
            "" => name.to_string(),
            _ => format!("{prefix}::{name}"),
        };
        if let Meant::One(found, true) = self.types.in_rust(user, file, &path, Want::Callable) {
            return Some(found);
        }
        let Meant::One(ty, true) = self.types.in_rust(user, file, prefix, Want::Type) else {
            return None;
        };
        let member = format!("{}.{name}", ty.qualified_name);
        self.ix.member(&ty.file_path, &member, Want::CallTarget)
    }
}

/// Whether the code of `user` is in the module, the function or the type that has `symbol`.
fn is_below(user: &SymbolRec, symbol: &SymbolRec) -> bool {
    let scope = symbol.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
    let inside = user.qualified_name.strip_prefix(scope);
    inside.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Use<'_> {
    fn path(&self) -> String {
        match self.module {
            "" => self.name.to_string(),
            module => format!("{module}::{}", self.name),
        }
    }
}

/// The files that `#[path = "store_tests.rs"]` gives to modules.
#[derive(Default)]
struct GivenFiles<'a> {
    /// (file, the module in it) -> the paths of its files.
    by_module: HashMap<(&'a str, &'a str), Vec<String>>,
    /// All of them. What such a file declares stands beside it, as with a `mod.rs`.
    all: HashSet<String>,
}

impl<'a> GivenFiles<'a> {
    fn new(sites: &[&'a ImportSite]) -> GivenFiles<'a> {
        let mut given = GivenFiles::default();
        let mut named: Vec<&ImportSite> = sites.iter().copied().filter(|s| s.name.is_empty()).collect();
        // Where a file is that a module with braces names depends on what the file around it
        // is, and that is told by the others.
        named.sort_by_key(|s| s.alias.contains("::"));
        for site in named {
            let folder = match site.alias.rsplit_once("::") {
                Some((place, _)) => given.folder_in(&site.file_path, place),
                None => folder_of(&site.file_path).to_string(),
            };
            if let Some(path) = way(&folder, &site.module) {
                let of_module = given.by_module.entry((&site.file_path, &site.alias));
                of_module.or_default().push(path.clone());
                given.all.insert(path);
            }
        }
        given
    }

    /// The folder of the files that the module at `place` in a file declares.
    fn folder_in(&self, file: &str, place: &str) -> String {
        let (folder, stem) = cut_path(file);
        let mut within = match is_crate_root(file) || stem == "mod" || self.all.contains(file) {
            true => folder.to_string(),
            false => joined(folder, stem),
        };
        for module in place.split(['.', ':']).filter(|m| !m.is_empty()) {
            within = joined(&within, module);
        }
        within
    }

    /// The files of `mod name;` that are there. `place` is where it stands in its file.
    fn of(&self, file: &str, place: &str, name: &str, find: &dyn Fn(&str) -> Option<Number>) -> Vec<Number> {
        let alias = match place {
            "" => name.to_string(),
            _ => format!("{}::{name}", place.replace('.', "::")),
        };
        let given = self.by_module.get(&(file, alias.as_str())).into_iter().flatten();
        let mut found: Vec<Number> = given.filter_map(|path| find(path)).collect();
        let folder = joined(&self.folder_in(file, place), name.trim_start_matches("r#"));
        let usual = [format!("{folder}.rs"), format!("{folder}/mod.rs")];
        found.extend(usual.iter().find_map(|path| find(path)));
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// Whether a crate begins with the file: `src/main.rs`, `src/bin/import.rs`,
/// `tests/orders.rs`, `build.rs`.
fn is_crate_root(file: &str) -> bool {
    let (folder, stem) = cut_path(file);
    let within = folder.rsplit('/').next().unwrap_or(folder);
    let is_alone = match within {
        "bin" => true,
        // `src/tests/orders.rs` is a module of the crate.
        _ if folder.split('/').any(|f| f == "src") => false,
        "tests" | "examples" | "benches" => true,
        _ => stem == "build",
    };
    matches!(stem, "main" | "lib") || (is_alone && stem != "mod")
}

/// The folder of a file, and its name without `.rs`.
fn cut_path(file: &str) -> (&str, &str) {
    let folder = folder_of(file);
    let name = file[folder.len()..].trim_start_matches('/');
    (folder, name.strip_suffix(".rs").unwrap_or(name))
}

fn joined(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_string(),
        _ => format!("{folder}/{name}"),
    }
}

/// What a name or a path stands for: more than one thing where `#[cfg]` chooses, or where
/// two crates have the file.
#[derive(Default)]
struct Named<'a> {
    modules: Vec<Number>,
    symbols: Vec<&'a SymbolRec>,
    /// It is something of a library.
    is_outside: bool,
    /// A step on the way there is not known.
    is_unknown: bool,
}

impl<'a> Named<'a> {
    fn module(number: Number) -> Named<'a> {
        Named {
            modules: vec![number],
            ..Named::default()
        }
    }

    fn unknown() -> Named<'a> {
        Named {
            is_unknown: true,
            ..Named::default()
        }
    }

    fn is_nothing(&self) -> bool {
        self.modules.is_empty() && self.symbols.is_empty() && !self.is_outside && !self.is_unknown
    }

    fn add(&mut self, more: Named<'a>) {
        for number in more.modules {
            if !self.modules.contains(&number) {
                self.modules.push(number);
            }
        }
        for symbol in more.symbols {
            if !self.symbols.iter().any(|s| s.id == symbol.id) {
                self.symbols.push(symbol);
            }
        }
        self.is_outside |= more.is_outside;
        self.is_unknown |= more.is_unknown;
    }
}

/// One question, on its way through the modules. What is wanted is `None` for a step on
/// the way, which is a module, a crate or a type.
struct Walk<'m, 'a> {
    modules: &'m Modules<'a>,
    ix: &'m Index<'a>,
    crates: &'m Crates<'a>,
    /// The `use`s that are being followed, so that those that lead to each other end.
    open: Vec<(Number, Use<'a>)>,
    /// How many more names are looked up.
    left: usize,
}

impl<'a> Walk<'_, 'a> {
    /// What a path means in the module `from`.
    fn path(&mut self, from: Number, path: &str, want: Option<Want>) -> Named<'a> {
        let mut at = Named::module(from);
        let mut names = path.split("::").enumerate().peekable();
        while let Some((n, name)) = names.next() {
            let want = want.filter(|_| names.peek().is_none());
            at = match name {
                "self" => at,
                "super" => self.outer(&at),
                "crate" => self.root(from),
                // `::shop_core::total`
                "" => names
                    .next()
                    .map_or_else(Named::unknown, |(_, name)| self.other_crate(from, name)),
                name if n == 0 => {
                    let found = self.name_in(from, name, want, &[]);
                    let is_found = !found.modules.is_empty() || !found.symbols.is_empty() || found.is_outside;
                    match name.starts_with(char::is_uppercase) {
                        _ if want.is_some() || is_found => found,
                        // Not every `use` of a type is written down.
                        true => Named::unknown(),
                        // Every module sees the names of the other crates.
                        false => self.other_crate(from, name),
                    }
                }
                name => self.name_behind(at, name, want),
            };
        }
        at
    }

    fn outer(&self, of: &Named<'a>) -> Named<'a> {
        let mut found = Named::default();
        for number in &of.modules {
            match self.modules.all[*number].outer.as_slice() {
                [] => found.is_unknown = true,
                outer => found.modules.extend(outer),
            }
        }
        found.is_unknown |= of.is_unknown;
        found
    }

    fn root(&self, from: Number) -> Named<'a> {
        let roots = self.modules.roots(from);
        // A file that no `mod` declares can belong to a crate all the same.
        let is_known = |n: &Number| is_crate_root(&self.modules.all[*n].symbol.file_path);
        Named {
            is_unknown: roots.is_empty() || !roots.iter().all(is_known),
            modules: roots,
            ..Named::default()
        }
    }

    /// The crate that code in the module `from` calls `name`.
    fn other_crate(&self, from: Number, name: &str) -> Named<'a> {
        match self.crates.named(name, &[]) {
            Crate::In(folder) => {
                let mut roots = self.crates.library(folder);
                let found = roots.find_map(|path| self.modules.files.get(path.as_str()));
                found.map_or_else(Named::unknown, |number| Named::module(*number))
            }
            Crate::Several => Named::unknown(),
            Crate::Unknown => {
                let file = &self.modules.all[from].symbol.file_path;
                // Before the edition of 2018 a `use` started at the root of its own crate.
                let is_here = |root: &Number| self.modules.all[*root].inner.contains_key(name);
                let is_outside = self.crates.is_of_library(file, name) && !self.modules.roots(from).iter().any(is_here);
                Named {
                    is_outside,
                    is_unknown: !is_outside,
                    ..Named::default()
                }
            }
        }
    }

    /// The name behind a part of a path.
    fn name_behind(&mut self, before: Named<'a>, name: &str, want: Option<Want>) -> Named<'a> {
        let mut found = Named {
            is_outside: before.is_outside,
            // A member of a type is not looked up here.
            is_unknown: before.is_unknown || (before.modules.is_empty() && !before.symbols.is_empty()),
            ..Named::default()
        };
        for number in before.modules {
            found.add(self.name_in(number, name, want, &[]));
        }
        found
    }

    /// What a name is in a module: what the module defines or a `use` of it brings in, and
    /// else what it has from the modules it takes everything of. `by` are the modules that
    /// take everything of this one.
    fn name_in(&mut self, number: Number, name: &str, want: Option<Want>, by: &[Number]) -> Named<'a> {
        if self.left == 0 || self.open.len() > LONGEST_WAY {
            return Named::unknown();
        }
        self.left -= 1;
        let modules = self.modules;
        let module = &modules.all[number];
        let mut found = Named::default();
        let qualified_name = format!("{}.{name}", module.symbol.qualified_name);
        for s in self.ix.in_scope(&module.symbol.file_path, &qualified_name) {
            if !modules.is_given(number, by, &s.signature) {
                continue;
            }
            if s.kind == kind::MODULE && want.is_none() {
                found.modules.extend(module.inner.get(name).into_iter().flatten());
            } else if want.unwrap_or(Want::Type).admits(&s.kind) && !is_impl(s) && !takes_self(s) {
                found.symbols.push(s);
            }
        }
        for used in module.uses.get(name).into_iter().flatten() {
            if modules.is_given(number, by, used.given) {
                found.add(self.through(number, *used, |walk| walk.path(number, &used.path(), want)));
            }
        }
        if !found.is_nothing() {
            return found;
        }
        let by: Vec<Number> = by.iter().copied().chain([number]).collect();
        let mut is_unknown = module.is_lost;
        for used in &module.globs {
            if self.left == 0 {
                is_unknown = true;
                break;
            }
            if !modules.is_given(number, &by[..by.len() - 1], used.given) {
                continue;
            }
            let more = self.through(number, *used, |walk| {
                let from = walk.path(number, used.module, None);
                let mut more = Named {
                    is_unknown: from.is_unknown,
                    ..Named::default()
                };
                for from in from.modules {
                    more.add(walk.name_in(from, name, want, &by));
                }
                more
            });
            is_unknown |= more.is_unknown;
            found.add(more);
        }
        // Two of these cannot have one name, so that one is enough.
        let is_found = !found.modules.is_empty() || !found.symbols.is_empty();
        found.is_unknown = is_unknown && !is_found;
        let can_be_type = want.is_none_or(|want| matches!(want, Want::Type | Want::Callable));
        let is_type = can_be_type && name.starts_with(char::is_uppercase) && !PRELUDE.contains(&name);
        if !is_found && is_type && modules.is_given(number, &by[..by.len() - 1], "") {
            // `settings! { struct Theme { .. } }`: what the macro makes has its `impl` here.
            let all = self.ix.in_scope(&module.symbol.file_path, &qualified_name);
            found
                .symbols
                .extend(all.into_iter().filter(|s| is_impl(s) && !is_for_any(s)));
            found.is_unknown &= found.symbols.is_empty();
        }
        found
    }

    /// Follows a `use`, unless the way is already behind it.
    fn through(&mut self, number: Number, used: Use<'a>, follow: impl FnOnce(&mut Self) -> Named<'a>) -> Named<'a> {
        if self.open.contains(&(number, used)) {
            return Named::default();
        }
        self.open.push((number, used));
        let found = follow(self);
        self.open.pop();
        found
    }
}
