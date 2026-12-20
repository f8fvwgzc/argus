//! Import resolution: which file an import names, and what each local name it
//! binds stands for. Python and TypeScript/JavaScript have their own rules; the
//! language of the importing file decides which apply.

use crate::edges::{edge, Evidence, Output, Prov};
use crate::python_modules::{Module, PythonModules};
use crate::symbols::{one, Index, Lang, Want, SCRIPT_EXTENSIONS};
use argus_core::{fact, EdgeType, FileRec, ImportSite, ResolveInput, SymbolRec};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;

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

pub(crate) struct Imports<'a> {
    /// (file, local name) -> (target file, name in the target file).
    names: HashMap<(&'a str, &'a str), Slot<(&'a str, &'a str)>>,
    /// (file, local name) -> target file, for a name that stands for a whole module.
    modules: HashMap<(&'a str, &'a str), Slot<&'a str>>,
    /// file -> the files it re-exports wholesale (`export * from "./x"`).
    stars: HashMap<&'a str, BTreeSet<&'a str>>,
    /// Go file -> the packages it imports without a name (`import . "shop/tax"`).
    dots: HashMap<&'a str, Vec<&'a str>>,
    /// file -> the symbol ids the indexer marked as its default export. An id
    /// that is no symbol of the input (an anonymous function, an object) stays
    /// in the set: the file has a default export, and it is not some other symbol.
    defaults: HashMap<&'a str, BTreeSet<&'a str>>,
    /// (file, local name) of every import, whether or not it was resolved.
    bound: HashMap<(&'a str, &'a str), Origin>,
    /// (file, local name) of every import whose file is only the likely one.
    guessed: HashSet<(&'a str, &'a str)>,
    /// The names modules of the repository can have.
    here: PathNames,
    python: PythonModules<'a>,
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
            dots: HashMap::new(),
            defaults: HashMap::new(),
            bound: HashMap::new(),
            guessed: HashSet::new(),
            here: PathNames::new(ix),
            python: PythonModules::default(),
        };
        for f in input.facts.iter().filter(|f| f.kind == fact::DEFAULT_EXPORT) {
            let file = match ix.sym(&f.symbol_id) {
                Some(s) => s.file_path.as_str(),
                None => f.file_path.as_str(),
            };
            imports.defaults.entry(file).or_default().insert(&f.symbol_id);
        }
        let python = PythonModules::new(ix);
        for site in &input.imports {
            let Some(file) = ix.file(&site.file_path) else { continue };
            imports.note_origin(ix, file, site, &python);
            let target = match Lang::of(file) {
                Lang::Python => imports.bind_python(ix, &python, file, site),
                Lang::Script => {
                    let file = imports.bind_script(ix, file, site);
                    file.map(|file| Module { file, is_sure: true })
                }
                // The others are for the names of types ([`crate::types`]).
                Lang::Other => {
                    if site.alias == "." {
                        imports.dots.entry(&file.path).or_default().push(&site.module);
                    }
                    continue;
                }
            };
            match target {
                // The import site carries no line, so the evidence is the file alone.
                Some(t) if t.file.path != file.path => out.add_edge(edge(
                    &file.id,
                    &t.file.id,
                    EdgeType::Imports,
                    t.prov(),
                    Evidence::line(&file.path, 0),
                )),
                Some(_) => {}
                None => out.stats.imports_external += 1,
            }
        }
        imports.python = python;
        imports
    }

    /// `from m import name` binds a submodule when `m.name` is a module, otherwise
    /// a name defined in `m`; `import m` binds the module.
    fn bind_python(
        &mut self,
        ix: &Index<'a>,
        python: &PythonModules<'a>,
        file: &'a FileRec,
        site: &'a ImportSite,
    ) -> Option<Module<'a>> {
        let key = (file.path.as_str(), site.alias.as_str());
        let mut found = |module: &str| {
            let target = python.find(ix, &file.path, module)?;
            if !target.is_sure {
                self.guessed.insert(key);
            }
            Some(target)
        };
        if site.name.is_empty() {
            let target = found(&site.module)?;
            bind(&mut self.modules, key, target.file.path.as_str());
            return Some(target);
        }
        let sub = if site.module.ends_with('.') {
            format!("{}{}", site.module, site.name)
        } else {
            format!("{}.{}", site.module, site.name)
        };
        if let Some(target) = found(&sub) {
            bind(&mut self.modules, key, target.file.path.as_str());
            return Some(target);
        }
        let target = found(&site.module)?;
        bind(&mut self.names, key, (target.file.path.as_str(), site.name.as_str()));
        Some(target)
    }

    /// `name` is the exported name, `default`, or `*` for a namespace import or
    /// `require`. A `*` that binds no local name is `export * from`.
    fn bind_script(&mut self, ix: &Index<'a>, file: &'a FileRec, site: &'a ImportSite) -> Option<&'a FileRec> {
        let target = script_module(ix, &file.path, &site.module)?;
        let key = (file.path.as_str(), site.alias.as_str());
        match site.name.as_str() {
            // `import "./setup"`: a dependency that binds nothing.
            "" => {}
            "*" if site.alias.is_empty() || site.alias == "*" => {
                self.stars.entry(&file.path).or_default().insert(&target.path);
            }
            "*" => bind(&mut self.modules, key, target.path.as_str()),
            name => bind(&mut self.names, key, (target.path.as_str(), name)),
        }
        Some(target)
    }

    /// Remember that the file imports a name, and whether the module it comes
    /// from is outside the repository. Two imports of one name in one file (a
    /// `try`/`except ImportError` pair) are outside only when both are.
    fn note_origin(&mut self, ix: &Index<'a>, file: &'a FileRec, site: &'a ImportSite, python: &PythonModules<'a>) {
        let outside = match Lang::of(file) {
            Lang::Python => python.lacks(ix, &file.path, &site.module),
            Lang::Script => self.here.lacks_script(&site.module),
            Lang::Other => return,
        };
        let origin = match outside {
            true if site.name.is_empty() || site.name == "*" || site.name == "default" => Origin::OutsideModule,
            true => Origin::OutsideName,
            false if Lang::of(file) == Lang::Script && self.here.lacks_package(&site.module) => Origin::Package,
            false => Origin::Other,
        };
        self.bound
            .entry((&file.path, &site.alias))
            .and_modify(|o| {
                if *o != origin {
                    *o = Origin::Other;
                }
            })
            .or_insert(origin);
    }

    /// True when an import of `file` binds `name`.
    pub fn binds(&self, file: &str, name: &str) -> bool {
        self.bound.contains_key(&(file, name))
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
            Some(o) => !matches!(o, Origin::Other | Origin::Package),
            None => written.rsplit_once('.').is_some_and(|(module, part)| {
                origin(module) == Some(Origin::OutsideModule) && part.chars().all(|c| c.is_alphanumeric() || c == '_')
            }),
        }
    }

    /// How sure it is which file an import of `file` means that binds `alias`.
    pub fn prov(&self, file: &str, alias: &str) -> Prov {
        match self.guessed.contains(&(file, alias)) {
            true => Prov::INFERRED_BARE,
            false => Prov::IMPORTED,
        }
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

    /// True when a bare name in the Go file `from` can be one that the Go file `to`
    /// defines: both are in one package, which is a folder, or `from` imports the
    /// package of `to` with a dot. Where a module starts is not read, so an import
    /// path is told by its last part.
    pub fn go_reaches(&self, from: &str, to: &str) -> bool {
        let folder = |path: &str| path.rsplit_once('/').map_or("", |(folder, _)| folder).to_string();
        let (from_folder, to_folder) = (folder(from), folder(to));
        let last = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let dotted = || {
            let packages = self.dots.get(from).into_iter().flatten();
            packages.into_iter().any(|p| last(p) == last(&to_folder))
        };
        from_folder == to_folder || dotted()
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

    /// The file the local `alias` in `file` stands for when an import bound it to a module.
    pub fn module(&self, file: &str, alias: &str) -> Option<Slot<&'a str>> {
        self.modules.get(&(file, alias)).copied()
    }

    /// The file of a Python module that a string names (`include("orders.urls")`).
    pub fn python_module(&self, ix: &Index<'a>, importer: &str, module: &str) -> Option<Module<'a>> {
        self.python.find(ix, importer, module)
    }

    /// The file a module of `file` is in when `written` is a path of names the
    /// imports bind: `orders` of `from api import orders`, and `api.orders` when
    /// `api` hands `orders` on.
    pub fn module_path(&self, ix: &Index<'a>, file: &str, written: &str) -> Option<Slot<&'a str>> {
        if let Some(found) = self.module(file, written) {
            return Some(found);
        }
        let mut parts = written.split('.');
        let Slot::One(mut found) = self.module(file, parts.next()?)? else {
            return Some(Slot::Ambiguous);
        };
        for part in parts {
            found = match self.module(found, part) {
                Some(Slot::One(next)) => next,
                Some(Slot::Ambiguous) => return Some(Slot::Ambiguous),
                // `import api` and then `api.orders`, a module of the package.
                None => {
                    let package = found.strip_suffix("/__init__.py")?;
                    let next = [format!("{package}/{part}/__init__.py"), format!("{package}/{part}.py")];
                    ix.file(&next[0]).or_else(|| ix.file(&next[1]))?.path.as_str()
                }
            };
        }
        Some(Slot::One(found))
    }

    /// Where `name`, taken from `file`, is defined when it is no symbol (a
    /// router, a table of Drizzle): the file that it is followed to through the
    /// files that hand it on, and its name there. `is_here` tells whether a file
    /// has it; without an answer it is in the last file that hands nothing on.
    pub fn origin_of(
        &self,
        file: &'a str,
        name: &'a str,
        is_here: &impl Fn(&str, &str) -> bool,
    ) -> Option<(&'a str, &'a str)> {
        let (mut file, mut name) = (file, name);
        // Enough for real code, and an end for files that import each other.
        for _ in 0..HANDED_ON {
            if is_here(file, name) {
                break;
            }
            match self.name(file, name) {
                Some(Slot::One(next)) => (file, name) = next,
                Some(Slot::Ambiguous) => return None,
                None => {
                    let Some(stars) = self.stars.get(file) else { break };
                    let mut with: Vec<&str> = stars.iter().copied().filter(|s| is_here(s, name)).collect();
                    if with.is_empty() {
                        with.extend(stars);
                    }
                    file = one(with)?;
                }
            }
        }
        Some((file, name))
    }

    /// The symbol that `name`, taken from `file` and bound locally as `alias`, stands for.
    pub fn exported(&self, ix: &Index<'a>, file: &str, name: &str, alias: &str, want: Want) -> Option<&'a SymbolRec> {
        match ix.lang(file) {
            Lang::Script => self.script_export(ix, file, name, alias, want, true),
            _ => one(ix.at_top(file, name, want)),
        }
    }

    /// TypeScript and JavaScript exports. `default` is the symbol the indexer
    /// marked; only when it marked none is the symbol with the alias's name
    /// taken. A name the file does not define but imports under that same name is
    /// a re-export and is followed, one step only.
    fn script_export(
        &self,
        ix: &Index<'a>,
        file: &str,
        name: &str,
        alias: &str,
        want: Want,
        follow: bool,
    ) -> Option<&'a SymbolRec> {
        if name == "default" {
            if let Some(marked) = self.defaults.get(file) {
                let id = one(marked.iter().copied().collect())?;
                return ix.sym(id).filter(|s| want.admits(&s.kind));
            }
        } else {
            // A name the file defines is that definition, whatever its kind: a
            // re-export of the same name from elsewhere would be shadowed by it.
            let here = ix.at_top(file, name, Want::Nameable);
            if !here.is_empty() {
                return one(here.into_iter().filter(|s| want.admits(&s.kind)).collect());
            }
        }
        if follow {
            match self.name(file, name) {
                Some(Slot::One((target, original))) => {
                    return self.script_export(ix, target, original, alias, want, false);
                }
                Some(Slot::Ambiguous) => return None,
                None => {}
            }
        }
        if name == "default" {
            return one(ix.at_top(file, alias, want));
        }
        if !follow {
            return None;
        }
        let mut found: BTreeMap<&str, &'a SymbolRec> = BTreeMap::new();
        for target in self.stars.get(file).into_iter().flatten() {
            if let Some(s) = self.script_export(ix, target, name, alias, want, false) {
                found.insert(&s.id, s);
            }
        }
        one(found.into_values().collect())
    }
}

/// Every directory and file name of the repository, without an extension.
struct PathNames {
    names: HashSet<String>,
    /// The names that each `package.json` gives its package: code of the workspace
    /// imports `shop-client` from a folder that is called `sdk`.
    packages: HashSet<String>,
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
        let manifests = ix
            .symbols()
            .filter(|s| s.name == "name" && s.file_path.ends_with("package.json"));
        PathNames {
            names,
            // `"name": "shop-client",`
            packages: manifests
                .filter_map(|s| s.body.split('"').nth(3))
                .map(str::to_string)
                .collect(),
        }
    }

    /// True for a module of Node. Any other bare specifier can be a package of
    /// the same workspace or a path alias of `tsconfig.json`, which are not read.
    fn lacks_script(&self, specifier: &str) -> bool {
        let root = specifier.split('/').next().unwrap_or(specifier);
        specifier.starts_with("node:") || (NODE_MODULES.contains(&root) && !self.names.contains(root))
    }

    /// True for a package when no file or directory has the name of one of its parts,
    /// and none of the repository is called so.
    fn lacks_package(&self, specifier: &str) -> bool {
        let ends = specifier.match_indices('/').map(|(at, _)| at).chain([specifier.len()]);
        !specifier.starts_with(['.', '/'])
            && !specifier.split('/').any(|part| self.names.contains(part))
            && !ends.into_iter().any(|end| self.packages.contains(&specifier[..end]))
    }
}

/// The modules of Node that code imports, without the `node:` in front.
const NODE_MODULES: [&str; 26] = [
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "crypto",
    "dns",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "querystring",
    "readline",
    "stream",
    "tls",
    "url",
    "util",
    "worker_threads",
    "zlib",
];

/// How many files that only hand a name on are followed.
const HANDED_ON: usize = 4;

/// The file a TypeScript or JavaScript specifier names. Only relative
/// specifiers can name a file of the repository; a bare one is a package.
///
/// `.`, `..` and a specifier with a trailing slash name a directory, so only
/// its index file fits: `..` from `web/src/app.ts` is `web/index.ts`, never
/// the file `web.ts` next to the directory.
fn script_module<'a>(ix: &Index<'a>, importer: &str, specifier: &str) -> Option<&'a FileRec> {
    let base = join_relative(importer, specifier)?;
    let script = |path: String| ix.file(&path).filter(|f| Lang::of(f) == Lang::Script);
    let directory = matches!(specifier.rsplit('/').next(), Some("" | "." | ".."));
    if !directory {
        if let Some(f) = script(base.clone()) {
            return Some(f);
        }
        if let Some(f) = SCRIPT_EXTENSIONS.iter().find_map(|ext| script(format!("{base}{ext}"))) {
            return Some(f);
        }
    }
    let dir = if base.is_empty() {
        String::new()
    } else {
        format!("{base}/")
    };
    if let Some(f) = SCRIPT_EXTENSIONS
        .iter()
        .find_map(|ext| script(format!("{dir}index{ext}")))
    {
        return Some(f);
    }
    if directory {
        return None;
    }
    // TypeScript sources name the compiled file: `./x.js` is `x.ts` on disk.
    for (written, sources) in [(".js", &[".ts", ".tsx"][..]), (".jsx", &[".tsx"][..])] {
        if let Some(stem) = base.strip_suffix(written) {
            if let Some(f) = sources.iter().find_map(|src| script(format!("{stem}{src}"))) {
                return Some(f);
            }
        }
    }
    None
}

/// `specifier` resolved against the directory of `importer`, as a path from the
/// indexed root. `None` for a bare specifier and for a path that leaves the root.
fn join_relative(importer: &str, specifier: &str) -> Option<String> {
    let relative = specifier == "." || specifier == ".." || specifier.starts_with("./") || specifier.starts_with("../");
    if !relative {
        return None;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for segment in specifier.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_specifiers_are_joined_to_the_importing_directory() {
        assert_eq!(
            join_relative("web/src/routes.ts", "./views").as_deref(),
            Some("web/src/views")
        );
        assert_eq!(
            join_relative("web/src/routes.ts", "../shared/util").as_deref(),
            Some("web/shared/util")
        );
        assert_eq!(join_relative("web/src/routes.ts", "../../lib/").as_deref(), Some("lib"));
        assert_eq!(join_relative("web/src/routes.ts", ".").as_deref(), Some("web/src"));
        assert_eq!(join_relative("web/src/routes.ts", "..").as_deref(), Some("web"));
        assert_eq!(join_relative("main.ts", "./a/./b").as_deref(), Some("a/b"));
        assert_eq!(join_relative("main.ts", ".").as_deref(), Some(""));
    }

    #[test]
    fn bare_specifiers_and_paths_above_the_root_name_no_file() {
        assert_eq!(join_relative("web/src/routes.ts", "express"), None);
        assert_eq!(join_relative("web/src/routes.ts", "@scope/pkg"), None);
        assert_eq!(join_relative("web/src/routes.ts", "/abs/path"), None);
        assert_eq!(join_relative("web/src/routes.ts", ".hidden"), None);
        assert_eq!(join_relative("main.ts", "../outside"), None);
        assert_eq!(join_relative("web/a.ts", "../../outside"), None);
    }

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
