//! Import resolution: which file an import names, and what each local name it
//! binds stands for. Python and TypeScript/JavaScript have their own rules; the
//! language of the importing file decides which apply.

use crate::edges::{edge, Evidence, Output, Prov};
use crate::known_names::KnownNames;
use crate::python_modules::{is_near, is_of_python, PythonModules};
use crate::python_names::{submodule, TopNames};
use crate::script_modules::ScriptModules;
use crate::symbols::{one, Index, Lang, Want};
use crate::written::folder_of;
use argus_core::{bound, fact, EdgeType, FactSite, FileRec, ImportSite, ResolveInput, SymbolRec};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::sync::RwLock;

/// What a local name is bound to.
///
/// When two imports in one file bind the same name to different things (a
/// `try`/`except ImportError` pair, a conditional import), nothing says which is
/// in effect at a given call. That is several candidates, so the name is
/// `Ambiguous` and no static rule resolves through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot<T> {
    One(T),
    Ambiguous,
}

fn bind<K: Hash + Eq, V: PartialEq>(map: &mut HashMap<K, Slot<V>>, key: K, value: V) {
    match map.entry(key) {
        Entry::Vacant(e) => {
            e.insert(Slot::One(value));
        }
        Entry::Occupied(mut e) => {
            if *e.get() != Slot::One(value) {
                e.insert(Slot::Ambiguous);
            }
        }
    }
}

/// The file of a module, and how sure it is that it is this one.
#[derive(Clone, Copy)]
pub(crate) struct Module<'a> {
    pub file: &'a FileRec,
    pub prov: Prov,
}

impl<'a> Module<'a> {
    /// The source says it.
    pub fn sure(file: &'a FileRec) -> Module<'a> {
        Module {
            file,
            prov: Prov::IMPORTED,
        }
    }

    /// The same where it rests on something else too.
    pub fn on(self, prov: Prov) -> Module<'a> {
        Module {
            prov: self.prov.weaker(prov),
            ..self
        }
    }
}

/// The file and the name that is asked for, the local name, and what it can be.
type Asked = (String, String, String, Want);

pub(crate) struct Imports<'a> {
    /// (file, local name) -> (target file, name in the target file).
    names: HashMap<(&'a str, &'a str), Slot<(&'a str, &'a str)>>,
    /// (file, local name) -> target file, for a name that stands for a whole module.
    modules: HashMap<(&'a str, &'a str), Slot<&'a str>>,
    /// file -> the files it re-exports wholesale (`export * from "./x"`), and how sure
    /// it is that they are the ones.
    stars: HashMap<&'a str, BTreeMap<&'a str, Prov>>,
    /// The symbol that was found for a name of such a file: an index file can hand on
    /// thousands of others, and thousands of files take the same names from it.
    behind_stars: RwLock<HashMap<Asked, Option<(String, Prov)>>>,
    /// file -> the symbol ids the indexer marked as its default export. An id
    /// that is no symbol of the input (an anonymous function, an object) stays
    /// in the set: the file has a default export, and it is not some other symbol.
    defaults: HashMap<&'a str, BTreeSet<&'a str>>,
    /// The files that hand out that one thing alone: `module.exports = open`.
    wholes: HashSet<&'a str>,
    /// (file, local name) of every import, whether or not it was resolved.
    bound: HashMap<(&'a str, &'a str), Origin>,
    /// (file, local name) of every import whose file is only the likely one, and how
    /// likely it is.
    guessed: HashMap<(&'a str, &'a str), Prov>,
    /// (symbol, name) -> the import that binds the name wherever the symbol uses it, where
    /// its file of Python has several ([`bound::IMPORT`]). In the maps above such an import
    /// is a name of its own: `from shop.things import load`.
    of_user: HashMap<(&'a str, &'a str), Slot<&'a str>>,
    /// (file, module as written) -> the file that is meant, where something of it is used
    /// that has no name in the first one ([`fact::AS_EXPORT`]).
    unnamed: HashMap<(&'a str, &'a str), Module<'a>>,
    /// Each module of TypeScript and JavaScript -> the globals that it uses
    /// ([`bound::GLOBALS`]).
    globals: HashMap<&'a str, HashSet<&'a str>>,
    /// The same for the files of a project whose tools add names to them.
    added: HashMap<&'a str, HashSet<&'a str>>,
    /// (file, local name) -> the name that Nuxt adds, where an import asks for it.
    asked: HashMap<(&'a str, &'a str), &'a str>,
    known: KnownNames<'a>,
    /// The names modules of the repository can have.
    here: PathNames,
    python: PythonModules<'a>,
    /// What names at the top of Python files are for other files.
    top: TopNames<'a>,
}

/// Where the module of an import lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Not in the repository, and the local name stands for the module itself.
    OutsideModule,
    /// Not in the repository, and the local name is a name of the module.
    OutsideName,
    /// A package of TypeScript that nothing in the repository is called like.
    Package,
    /// The local name stands for a whole module of Python, and nothing says that it is not in
    /// the repository.
    Module,
    /// In the repository, or nothing says that it is not.
    Other,
}

impl<'a> Imports<'a> {
    /// Resolve every import site: record what it binds, add the `IMPORTS` edge,
    /// and count the imports that leave the repository.
    pub fn resolve(ix: &Index<'a>, input: &'a ResolveInput, out: &mut Output) -> Imports<'a> {
        let mut imports = Imports {
            names: HashMap::new(),
            modules: HashMap::new(),
            stars: HashMap::new(),
            behind_stars: RwLock::default(),
            defaults: HashMap::new(),
            wholes: HashSet::new(),
            bound: HashMap::new(),
            guessed: HashMap::new(),
            of_user: HashMap::new(),
            unnamed: HashMap::new(),
            globals: HashMap::new(),
            added: HashMap::new(),
            asked: HashMap::new(),
            known: KnownNames::default(),
            here: PathNames::new(ix),
            python: PythonModules::default(),
            top: TopNames::default(),
        };
        for f in input.facts.iter().filter(|f| f.kind == fact::DEFAULT_EXPORT) {
            let file = match ix.sym(&f.symbol_id) {
                Some(s) => s.file_path.as_str(),
                None => f.file_path.as_str(),
            };
            imports.defaults.entry(file).or_default().insert(&f.symbol_id);
            if f.detail == fact::WHOLE {
                imports.wholes.insert(file);
            }
        }
        let python = PythonModules::new(ix);
        imports.top = TopNames::new(ix, input, &python);
        let scripts = ScriptModules::new(ix, &input.facts);
        // The files of a folder often import the same: what a specifier leads to, and
        // whether it is surely one of another place.
        let mut known: HashMap<(&str, &str), (Option<Module<'a>>, bool)> = HashMap::new();
        for site in &input.imports {
            let Some(file) = ix.file(&site.file_path) else { continue };
            let target = match Lang::of(file) {
                Lang::Python => {
                    let import = (site.module.as_str(), site.name.as_str());
                    imports.of_python(ix, &python, file, import, &site.alias)
                }
                Lang::Script => {
                    let folder = folder_of(&file.path);
                    let look = || match scripts.find(ix, folder, &site.module) {
                        Some(found) => (Some(found), false),
                        None => (None, scripts.is_installed(folder, &site.module)),
                    };
                    let (found, is_outside) = *known.entry((folder, &site.module)).or_insert_with(look);
                    let is_package =
                        found.is_none() && !scripts.is_here(&site.module) && imports.here.lacks_package(&site.module);
                    // `import "./setup"` has no name to know the origin of.
                    if !(site.name.is_empty() && site.alias.is_empty()) {
                        imports.note_origin(file, site, is_outside, is_package);
                    }
                    if let Some(target) = found {
                        imports.bind_script(file, site, target);
                    } else if ADDED_BY_NUXT.contains(&site.module.as_str()) {
                        imports.asked.insert((&file.path, &site.alias), &site.name);
                    }
                    found
                }
                // Those of Go name a folder ([`crate::go`]), the others are for the
                // names of types ([`crate::types`]).
                Lang::Other => continue,
            };
            match target {
                // The import site carries no line, so the evidence is the file alone.
                Some(t) if t.file.path != file.path => out.add_edge(edge(
                    &file.id,
                    &t.file.id,
                    EdgeType::Imports,
                    t.prov,
                    Evidence::line(&file.path, 0),
                )),
                Some(_) => {}
                None => out.stats.imports_external += 1,
            }
        }
        for f in input
            .facts
            .iter()
            .filter(|f| f.kind == fact::BOUND && is_written_import(&f.target))
        {
            let Some(file) = ix.file(&f.file_path).filter(|file| Lang::of(file) == Lang::Python) else {
                continue;
            };
            bind(
                &mut imports.of_user,
                (f.symbol_id.as_str(), f.key.as_str()),
                f.target.as_str(),
            );
            if !imports.binds(&file.path, &f.target) {
                for import in f.target.lines().filter_map(python_import) {
                    imports.of_python(ix, &python, file, import, &f.target);
                }
            }
        }
        for f in input.facts.iter().filter(|f| f.detail == fact::AS_EXPORT) {
            if let Some(found) = scripts.find(ix, folder_of(&f.file_path), &f.target) {
                imports.unnamed.insert((&f.file_path, &f.target), found);
            }
        }
        for f in input
            .facts
            .iter()
            .filter(|f| f.kind == fact::BOUND && f.key == bound::GLOBALS)
        {
            let files = match scripts.adds_names(folder_of(&f.file_path)) {
                true => &mut imports.added,
                false => &mut imports.globals,
            };
            files.insert(&f.file_path, f.target.lines().collect());
        }
        imports.known = KnownNames::new(ix, &scripts, &imports, &input.facts);
        imports.python = python;
        imports.bind_other_names(ix);
        imports
    }

    /// What an import of Python (a module, and the name that is taken from it or "") binds
    /// `alias` to. Of two imports of one name where only one leads to a file, nothing says
    /// that this one is in effect.
    fn of_python(
        &mut self,
        ix: &Index<'a>,
        python: &PythonModules<'a>,
        file: &'a FileRec,
        import: (&'a str, &'a str),
        alias: &'a str,
    ) -> Option<Module<'a>> {
        let key = (file.path.as_str(), alias);
        let is_first = !self.bound.contains_key(&key);
        let was_found = self.names.contains_key(&key) || self.modules.contains_key(&key);
        let is_outside = python.lacks(ix, &file.path, import);
        self.note(key, origin_of_import(import.1, is_outside, false));
        let found = self.bind_python(ix, python, file, import, alias);
        if !is_first && found.is_some() != was_found {
            self.note_guess(key, Prov::INFERRED_BARE);
        }
        found
    }

    /// `import m` binds the module. `from m import name` binds what the `__init__.py` of
    /// the package `m` calls so, else the module `m.name`, else a name defined in `m`.
    fn bind_python(
        &mut self,
        ix: &Index<'a>,
        python: &PythonModules<'a>,
        file: &'a FileRec,
        (module, name): (&'a str, &'a str),
        alias: &'a str,
    ) -> Option<Module<'a>> {
        let key = (file.path.as_str(), alias);
        let find = |module: &str| python.find(ix, &file.path, module);
        let named = find(module).filter(|_| !name.is_empty());
        // `from . import orders` in the `__init__.py` itself is about the module.
        let is_hidden = |m: &Module<'a>| m.file.path != file.path && self.top.hides_module(ix, &m.file.path, name);
        // A file in a folder around this one that has the name too is the one that is meant.
        let has_it = |path: &str| !ix.at_top(path, name, Want::Nameable).is_empty();
        let is_meant = |path: &str| !is_of_python(module) && is_near(&file.path, path, module) && has_it(path);
        let of_name = |m: Module<'a>| match is_meant(&m.file.path) {
            true => (Module::sure(m.file), Some((m.file.path.as_str(), name))),
            false => (m, Some((m.file.path.as_str(), name))),
        };
        let (target, name) = match named.filter(is_hidden) {
            Some(package) => of_name(package),
            None => match find(&submodule(module, name)) {
                Some(module) => (module, None),
                None => of_name(named?),
            },
        };
        match name {
            Some(name) => bind(&mut self.names, key, name),
            None => bind(&mut self.modules, key, target.file.path.as_str()),
        }
        self.note_guess(key, target.prov);
        Some(target)
    }

    fn note_guess(&mut self, key: (&'a str, &'a str), prov: Prov) {
        if prov != Prov::IMPORTED {
            let known = self.guessed.entry(key).or_insert(prov);
            *known = known.weaker(prov);
        }
    }

    /// `run = tasks.run` at the top of a Python file binds `run` as `from tasks import run`
    /// does. All of them are looked up before one is bound, so their order changes nothing.
    fn bind_other_names(&mut self, ix: &Index<'a>) {
        let look = |[file, name, written]: [&'a str; 3]| ((file, name), self.other_name(ix, file, written));
        let found: Vec<_> = self.top.other_names().map(look).collect();
        for (key, other) in found {
            match other.stands_for {
                Some((path, Some(name), prov)) => {
                    bind(&mut self.names, key, (path, name));
                    self.note_guess(key, prov);
                }
                Some((path, None, prov)) => {
                    bind(&mut self.modules, key, path);
                    self.note_guess(key, prov);
                }
                None => {}
            }
            self.note(key, other.origin);
        }
    }

    /// What `written` is in a file that gives it a second name.
    fn other_name(&self, ix: &Index<'a>, file: &'a str, written: &'a str) -> OtherName<'a> {
        let origin = match self.bound.get(&(file, written)) {
            Some(origin) => *origin,
            None if self.is_outside(file, written) => Origin::OutsideName,
            None => Origin::Other,
        };
        let of = |stands_for| OtherName { stands_for, origin };
        let Some((module, name)) = written.rsplit_once('.') else {
            return of(Some((file, Some(written), Prov::IMPORTED)));
        };
        if let Some(found) = self.module_path(ix, file, written) {
            return match found {
                Slot::One((path, prov)) => of(Some((path, None, prov))),
                Slot::Ambiguous => of(None),
            };
        }
        match self.module_path(ix, file, module) {
            Some(Slot::One((path, prov))) => return of(Some((path, Some(name), prov))),
            Some(Slot::Ambiguous) => return of(None),
            None => {}
        }
        // A part of an object (`logger = app.logger`) is nothing that a name leads to.
        let root = written.split('.').next().unwrap_or(written);
        let is_known = self.names.contains_key(&(file, root)) || self.modules.contains_key(&(file, root));
        OtherName {
            stands_for: None,
            origin: if is_known { Origin::OutsideName } else { origin },
        }
    }

    /// `name` is the exported name, `default`, or `*` for a namespace import or
    /// `require`. A `*` that binds no local name is `export * from`.
    fn bind_script(&mut self, file: &'a FileRec, site: &'a ImportSite, target: Module<'a>) {
        let key = (file.path.as_str(), site.alias.as_str());
        let path = target.file.path.as_str();
        match site.name.as_str() {
            // `import "./setup"`: a dependency that binds nothing.
            "" => return,
            "*" if site.alias.is_empty() || site.alias == "*" => {
                self.stars.entry(&file.path).or_default().insert(path, target.prov);
                return;
            }
            "*" => bind(&mut self.modules, key, path),
            name => bind(&mut self.names, key, (path, name)),
        }
        if target.prov != Prov::IMPORTED {
            self.guessed.insert(key, target.prov);
        }
    }

    /// Remember that the file imports a name, and whether the module it comes
    /// from is outside the repository. Two imports of one name in one file (a
    /// `try`/`except ImportError` pair) are outside only when both are.
    fn note_origin(&mut self, file: &'a FileRec, site: &'a ImportSite, is_outside: bool, is_package: bool) {
        let origin = origin_of_import(&site.name, is_outside, is_package);
        self.note((&file.path, &site.alias), origin);
    }

    fn note(&mut self, key: (&'a str, &'a str), origin: Origin) {
        self.bound
            .entry(key)
            .and_modify(|o| {
                if *o != origin {
                    *o = Origin::Other;
                }
            })
            .or_insert(origin);
    }

    /// The name under which the import is found here that binds `name` in the types that are
    /// written for `user`. It is `name` itself unless all of them have the same one of the
    /// several imports in a file of Python.
    pub fn of_types<'n>(&self, user: &str, name: &'n str) -> &'n str
    where
        'a: 'n,
    {
        match self.of_user.get(&(user, name)) {
            Some(Slot::One(import)) => import,
            _ => name,
        }
    }

    /// True when an import of `file` binds `name`.
    pub fn binds(&self, file: &str, name: &str) -> bool {
        self.bound.contains_key(&(file, name))
    }

    /// Whether an import of Python binds the name to a module, and to nothing else. `from
    /// shop import scan` does only when `can_be_name` is false: the package can have got
    /// something of this name in a way that is not read.
    pub fn is_python_module(&self, file: &str, name: &str, can_be_name: bool) -> bool {
        let key = (file, name);
        let is_found = || self.modules.contains_key(&key) && !self.names.contains_key(&key);
        self.bound.get(&key) == Some(&Origin::Module) || (!can_be_name && is_found())
    }

    /// True for a module of TypeScript or JavaScript: another file knows what stands in
    /// it only through an import.
    pub fn is_module(&self, file: &str) -> bool {
        self.globals.contains_key(file)
    }

    /// The same in a project whose tools add names to its files: a file outside of the
    /// project still needs an import.
    pub fn is_module_of_project(&self, file: &str) -> bool {
        self.added.contains_key(file)
    }

    /// True for a name that `file` uses, and that is a global there.
    pub fn is_global(&self, file: &str, name: &str) -> bool {
        self.globals.get(file).is_some_and(|globals| globals.contains(name))
    }

    /// True for a name that `file` uses, neither declares nor imports, and that a tool of
    /// its project can add.
    pub fn is_added(&self, file: &str, name: &str) -> bool {
        self.added.get(file).is_some_and(|added| added.contains(name))
    }

    /// What `file` means with a name that it neither declares nor imports from a file.
    pub fn known(&self, ix: &Index<'a>, file: &str, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        let asked = self.asked.get(&(file, name)).copied();
        let is_open = || self.is_global(file, name) || self.is_added(file, name);
        self.known.find(ix, file, asked.or_else(|| is_open().then_some(name))?)
    }

    /// Whether a symbol is what its file exports as its default.
    pub fn is_default(&self, s: &SymbolRec) -> bool {
        let marked = self.defaults.get(s.file_path.as_str());
        marked.is_some_and(|ids| ids.contains(s.id.as_str()))
    }

    /// What a file is that hands out one thing alone, so that `require` of it gives that:
    /// `module.exports = open`, also through `module.exports = require("./open")`.
    pub fn whole(&self, ix: &Index<'a>, file: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let (mut file, mut prov) = (file, Prov::IMPORTED);
        for _ in 0..HANDED_ON {
            if let Some(marked) = self.defaults.get(file) {
                let id = one(marked.iter().copied().collect()).filter(|_| self.wholes.contains(file))?;
                return Some((ix.sym(id).filter(|s| want.admits(&s.kind))?, prov));
            }
            let (next, of_next) = one(self.stars.get(file)?.iter().collect())?;
            (file, prov) = (next, prov.weaker(*of_next));
        }
        None
    }

    /// The component that a file makes known everywhere ([`fact::COMPONENT`]).
    pub fn registered(&self, ix: &Index<'a>, said: &FactSite) -> Option<&'a SymbolRec> {
        let (file, name) = (said.file_path.as_str(), said.target.as_str());
        let (from, name) = match said.detail.as_str() {
            fact::AS_EXPORT => (self.unnamed(file, name)?.file.path.as_str(), DEFAULT),
            _ => match self.name(file, name)? {
                Slot::One(found) => found,
                Slot::Ambiguous => return None,
            },
        };
        self.exported(ix, from, name, "", Want::Function).map(|(s, _)| s)
    }

    /// True when a file or a directory of the repository is called `name`, so a
    /// module of it can be.
    pub fn may_be_module(&self, name: &str) -> bool {
        self.here.names.contains(name)
    }

    /// True when `written` is what an import of `file` takes from outside the
    /// repository (`which` after `from shutil import which`), such a module, or
    /// something directly in one (`os` and `os.path` after `import os`). Not for
    /// longer paths and for the result of a call: an object of a library can
    /// hold one of the repository (`flask.g.store`).
    pub fn is_outside(&self, file: &str, written: &str) -> bool {
        let origin = |name: &str| self.bound.get(&(file, name)).copied();
        match origin(written) {
            Some(o) => !matches!(o, Origin::Other | Origin::Package | Origin::Module),
            None => written.rsplit_once('.').is_some_and(|(module, part)| {
                origin(module) == Some(Origin::OutsideModule) && part.chars().all(|c| c.is_alphanumeric() || c == '_')
            }),
        }
    }

    /// The file that `file` uses something of without a name for it.
    pub fn unnamed(&self, file: &str, module: &str) -> Option<Module<'a>> {
        self.unnamed.get(&(file, module)).copied()
    }

    /// How sure it is which file an import of `file` means that binds `alias`.
    pub fn prov(&self, file: &str, alias: &str) -> Prov {
        let guess = self.guessed.get(&(file, alias)).copied();
        guess.unwrap_or(Prov::IMPORTED)
    }

    /// The same for a type, which is of a library too when it comes from a package
    /// that nothing of the repository is called like. Such a package can still be one
    /// of the workspace, so that is not enough to take a function for another one.
    pub fn is_of_library(&self, file: &str, written: &str) -> bool {
        self.bound.get(&(file, written)) == Some(&Origin::Package) || self.is_outside(file, written)
    }

    /// What the local `alias` in `file` stands for when an import bound it to a name.
    pub fn name(&self, file: &str, alias: &str) -> Option<Slot<(&'a str, &'a str)>> {
        self.names.get(&(file, alias)).copied()
    }

    /// Every name an import binds to one name of one file: the file it is bound
    /// in and its name there, the file it is from and its name in that one. In no
    /// particular order.
    pub fn bound_names(&self) -> impl Iterator<Item = [&'a str; 4]> + '_ {
        self.names.iter().filter_map(|((file, alias), slot)| match slot {
            Slot::One((from, name)) => Some([*file, *alias, *from, *name]),
            Slot::Ambiguous => None,
        })
    }

    /// The file the local `alias` in `file` stands for when an import bound it to a
    /// module, also one that another file hands on (`export * as cards from "./cards"`).
    pub fn module(&self, file: &str, alias: &str) -> Option<Slot<(&'a str, Prov)>> {
        let own = self.prov(file, alias);
        let slot = |found: &Slot<&'a str>, prov: Prov| match found {
            Slot::One(file) => Slot::One((*file, prov)),
            Slot::Ambiguous => Slot::Ambiguous,
        };
        if let Some(found) = self.modules.get(&(file, alias)) {
            return Some(slot(found, own));
        }
        let (from, name) = match self.name(file, alias) {
            Some(Slot::One(found)) => found,
            // Another file asks for what `export * from "./all"` hands on here.
            None => self.stars.get_key_value(file).map(|(file, _)| (*file, alias))?,
            Some(Slot::Ambiguous) => return None,
        };
        let is_module = |file: &str, name: &str| self.modules.contains_key(&(file, name));
        let (from, name, prov) = self.origin_of(from, name, &is_module)?;
        let found = self.modules.get(&(from, name))?;
        Some(slot(found, own.weaker(prov).weaker(self.handed_on(from, name))))
    }

    /// Whether a file of Python binds the name at its top in more than one way.
    pub fn is_several(&self, file: &str, name: &str) -> bool {
        self.top.is_several(file, name)
    }

    /// How sure it is that another file gets from `file` what an import there binds to
    /// the name.
    fn handed_on(&self, file: &str, name: &str) -> Prov {
        self.prov(file, name).weaker(self.top.handed_on(file, name))
    }

    /// The file of a Python module that a string names (`include("orders.urls")`).
    pub fn python_module(&self, ix: &Index<'a>, importer: &str, module: &str) -> Option<Module<'a>> {
        self.python.find(ix, importer, module)
    }

    /// The file a module of `file` is in when `written` is a path of names the
    /// imports bind: `orders` of `from api import orders`, and `api.orders` when
    /// `api` hands `orders` on.
    pub fn module_path(&self, ix: &Index<'a>, file: &str, written: &str) -> Option<Slot<(&'a str, Prov)>> {
        if let Some(found) = self.module(file, written) {
            return Some(found);
        }
        let mut parts = written.split('.');
        let Slot::One((mut found, mut prov)) = self.module(file, parts.next()?)? else {
            return Some(Slot::Ambiguous);
        };
        for part in parts {
            let part = self.top.local_name(found, part);
            found = match self.module(found, part) {
                Some(Slot::One((next, of_next))) => {
                    prov = prov.weaker(of_next);
                    next
                }
                Some(Slot::Ambiguous) => return Some(Slot::Ambiguous),
                None if self.top.hides_module(ix, found, part) => return None,
                // `import api` and then `api.orders`, a module of the package.
                None => {
                    let package = found.strip_suffix("/__init__.py")?;
                    let next = [format!("{package}/{part}/__init__.py"), format!("{package}/{part}.py")];
                    ix.file(&next[0]).or_else(|| ix.file(&next[1]))?.path.as_str()
                }
            };
        }
        Some(Slot::One((found, prov)))
    }

    /// Where `name`, taken from `file`, is defined when it is no symbol (a
    /// router, a table of Drizzle): the file that it is followed to through the
    /// files that hand it on, its name there, and how sure the way is. `is_here`
    /// tells whether a file has it; without an answer it is in the last file that
    /// hands nothing on.
    pub fn origin_of<'n>(
        &self,
        file: &'n str,
        name: &'n str,
        is_here: &impl Fn(&str, &str) -> bool,
    ) -> Option<(&'n str, &'n str, Prov)>
    where
        'a: 'n,
    {
        let (mut file, mut name, mut prov) = (file, name, Prov::IMPORTED);
        // Enough for real code, and an end for files that import each other.
        for _ in 0..HANDED_ON {
            // What the file calls it itself comes first: it can use the other name for
            // something of a library.
            let local = self.top.local_name(file, name);
            if local != name && !is_here(file, local) && is_here(file, name) {
                break;
            }
            let is_renamed = local != name;
            name = local;
            if is_here(file, name) {
                break;
            }
            match self.name(file, name) {
                Some(Slot::One(next)) => {
                    prov = prov.weaker(self.handed_on(file, name));
                    (file, name) = next;
                }
                Some(Slot::Ambiguous) => return None,
                None if is_renamed => break,
                None => {
                    // `export *` hands on every name but the default.
                    let stars = self.stars.get(file).filter(|_| name != DEFAULT);
                    let Some(stars) = stars else { break };
                    let mut with: Vec<_> = stars.iter().filter(|(s, _)| is_here(s, name)).collect();
                    if with.is_empty() {
                        with.extend(stars);
                    }
                    let (next, of_next) = one(with)?;
                    prov = prov.weaker(*of_next);
                    file = next;
                }
            }
        }
        Some((file, name, prov))
    }

    /// The symbol that `name`, taken from `file` and bound locally as `alias`, stands
    /// for, and how sure the way to it is from that file on.
    pub fn exported(
        &self,
        ix: &Index<'a>,
        file: &str,
        name: &str,
        alias: &str,
        want: Want,
    ) -> Option<(&'a SymbolRec, Prov)> {
        match ix.lang(file) {
            Lang::Script if self.stars.contains_key(file) => {
                let asked = (file.to_string(), name.to_string(), alias.to_string(), want);
                if let Some(known) = self.behind_stars.read().ok().and_then(|all| all.get(&asked).cloned()) {
                    return known.and_then(|(id, prov)| Some((ix.sym(&id)?, prov)));
                }
                let found = self.script_export(ix, (file, name), alias, want, &mut HashSet::new());
                if let Ok(mut all) = self.behind_stars.write() {
                    all.insert(asked, found.map(|(s, prov)| (s.id.clone(), prov)));
                }
                found
            }
            Lang::Script => self.script_export(ix, (file, name), alias, want, &mut HashSet::new()),
            Lang::Python => self.python_export(ix, (file, name), want, &mut HashSet::new()),
            Lang::Other => one(ix.at_top(file, name, want)).map(|s| (s, Prov::IMPORTED)),
        }
    }

    /// What a file of Python calls so at its top: what it defines, else what it imports
    /// or gives a second name, followed from file to file. It is as sure as the least sure
    /// step. Of a name that is bound in two ways the only one that is here is a guess.
    /// `seen` ends a circle of files that import each other.
    fn python_export<'n>(
        &'n self,
        ix: &Index<'a>,
        (file, name): (&'n str, &'n str),
        want: Want,
        seen: &mut HashSet<(&'n str, &'n str)>,
    ) -> Option<(&'a SymbolRec, Prov)> {
        if !seen.insert((file, name)) {
            return None;
        }
        let is_several = self.top.is_several(file, name);
        let here = ix.at_top(file, name, want);
        if !is_several && !ix.at_top(file, name, Want::Nameable).is_empty() {
            return one(here).map(|s| (s, Prov::IMPORTED));
        }
        let imported = match self.name(file, name) {
            Some(Slot::One(next)) => self.python_export(ix, next, want, seen),
            _ => None,
        };
        let imported = imported.map(|(s, prov)| (s, prov.weaker(self.handed_on(file, name))));
        if here.is_empty() {
            return imported;
        }
        let mut either = here;
        either.extend(imported.map(|(s, _)| s));
        one(either).map(|s| (s, Prov::INFERRED_BARE))
    }

    /// TypeScript and JavaScript exports. `default` is the symbol the indexer
    /// marked; only when it marked none is the symbol with the alias's name
    /// taken. What is exported under another name is looked for under its own. A
    /// name the file does not define but imports under that same name is
    /// a re-export and is followed, from file to file. `seen` holds the names that
    /// were asked for on the way: files can import each other, and two of them can
    /// hand on the same third one.
    fn script_export<'n>(
        &'n self,
        ix: &Index<'a>,
        (file, name): (&'n str, &'n str),
        alias: &str,
        want: Want,
        seen: &mut HashSet<(&'n str, &'n str)>,
    ) -> Option<(&'a SymbolRec, Prov)> {
        if !seen.insert((file, name)) {
            return None;
        }
        let sure = |s: &'a SymbolRec| (s, Prov::IMPORTED);
        if let Some(marked) = self.defaults.get(file).filter(|_| name == DEFAULT) {
            let id = one(marked.iter().copied().collect())?;
            return ix.sym(id).filter(|s| want.admits(&s.kind)).map(sure);
        }
        let local = self.top.local_name(file, name);
        if local != DEFAULT {
            // A name the file defines is that definition, whatever its kind: a
            // re-export of the same name from elsewhere would be shadowed by it.
            let here = ix.at_top(file, local, Want::Nameable);
            if !here.is_empty() {
                return one(here.into_iter().filter(|s| want.admits(&s.kind)).collect()).map(sure);
            }
        }
        match self.name(file, local) {
            Some(Slot::One(next)) => {
                let (found, prov) = self.script_export(ix, next, alias, want, seen)?;
                return Some((found, prov.weaker(self.prov(file, local))));
            }
            Some(Slot::Ambiguous) => return None,
            None if local != name => return None,
            None => {}
        }
        if name == DEFAULT {
            return one(ix.at_top(file, alias, want)).map(sure);
        }
        let mut found: BTreeMap<&str, (&'a SymbolRec, Prov)> = BTreeMap::new();
        for (next, of_next) in self.stars.get(file).into_iter().flatten() {
            if let Some((s, prov)) = self.script_export(ix, (next, name), alias, want, seen) {
                found.insert(&s.id, (s, prov.weaker(*of_next)));
            }
        }
        one(found.into_values().collect())
    }
}

fn origin_of_import(name: &str, is_outside: bool, is_package: bool) -> Origin {
    match is_outside {
        true if matches!(name, "" | "*" | DEFAULT) => Origin::OutsideModule,
        true => Origin::OutsideName,
        false if is_package => Origin::Package,
        false if name.is_empty() => Origin::Module,
        false => Origin::Other,
    }
}

/// Whether what a fact tells is an import of Python as it is written, and no path of Rust.
/// No name that a file binds itself has a space.
pub(crate) fn is_written_import(target: &str) -> bool {
    target.starts_with("from ") || target.starts_with("import ")
}

/// The module and the name of an import that a fact tells as it is written: `from
/// shop.things import load`, `import shop.things`.
fn python_import(written: &str) -> Option<(&str, &str)> {
    match written.strip_prefix("from ") {
        Some(rest) => rest.split_once(" import "),
        None => Some((written.strip_prefix("import ")?, "")),
    }
}

/// What a second name in a Python file is of.
struct OtherName<'a> {
    /// A name of a file or, without one, the file as a module; and how sure that is.
    stands_for: Option<(&'a str, Option<&'a str>, Prov)>,
    origin: Origin,
}

/// Every directory and file name of the repository, without an extension.
struct PathNames {
    names: HashSet<String>,
}

impl PathNames {
    fn new(ix: &Index) -> Self {
        let mut names = HashSet::new();
        for file in ix.files() {
            for part in file.path.split('/') {
                let stem = part.split('.').next().unwrap_or(part);
                if !names.contains(stem) {
                    names.insert(stem.to_string());
                    names.insert(stem.replace('-', "_"));
                }
            }
        }
        PathNames { names }
    }

    /// True for a package when no file or directory has the name of one of its parts.
    fn lacks_package(&self, specifier: &str) -> bool {
        !specifier.starts_with(['.', '/']) && !specifier.split('/').any(|part| self.names.contains(part))
    }
}

/// The name of what a file exports without one.
pub(crate) const DEFAULT: &str = "default";

/// How many files that only hand a name on are followed, where nothing says that one
/// of them has it.
const HANDED_ON: usize = 8;

/// The modules of Nuxt that have what it adds by itself: `import { MediaCard } from
/// "#components"`.
const ADDED_BY_NUXT: [&str; 2] = ["#components", "#imports"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_bound_twice_to_different_things_is_ambiguous() {
        let mut map: HashMap<&str, Slot<&str>> = HashMap::new();
        bind(&mut map, "parse", "fast.py");
        bind(&mut map, "parse", "fast.py");
        assert_eq!(map["parse"], Slot::One("fast.py"));
        bind(&mut map, "parse", "slow.py");
        assert_eq!(map["parse"], Slot::Ambiguous);
        bind(&mut map, "parse", "fast.py");
        assert_eq!(map["parse"], Slot::Ambiguous);
    }
}
