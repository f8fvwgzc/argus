//! Which file of the repository an import of TypeScript or JavaScript names.
//!
//! `./card` is a way from the importing file. A name without a dot in front is
//! looked up in what the settings of the project say, in the order of the compiler
//! and of Node: the `imports` of its `package.json` (`#lib/card`), the `paths` and
//! the `baseUrl` of its `tsconfig.json` (`@/components/card`), and the packages that
//! stand in the same repository (`@shop/ui/card`). The indexer reads those files
//! ([`argus_core::modules`]); here they are put together.
//!
//! What is written leads to a file surely. Settings can also name what a build makes
//! (`dist/index.js`) without saying from what, and where there are none only a habit
//! says what `@/` is. Such a file is a guess, and so is every edge that rests on it.

use crate::edges::Prov;
use crate::imports::Module;
use crate::known_names::Project;
use crate::symbols::{one, Index, Lang, SCRIPT_EXTENSIONS};
use crate::written::folder_of;
use argus_core::{fact, modules, FactSite, FileRec};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Patterns, and the places each of them stands for, in the order they are tried.
type Patterns<'a, T> = Vec<(&'a str, Vec<T>)>;

/// The `paths` of a settings file as places of the repository: by the file, the folder they are
/// seen from, and the folder of the project where they name it. In a workspace thousands of
/// settings files take the same list.
type Placed<'a> = HashMap<(&'a str, String, Option<String>), Arc<Patterns<'a, String>>>;

#[derive(Default)]
pub(crate) struct ScriptModules<'a> {
    /// What each settings file of the compiler says itself, by its path.
    compilers: BTreeMap<&'a str, Compiler<'a>>,
    /// Folder -> what holds for the files in it: its own settings first, then those
    /// of the projects that they are made of, and whether a file here is of them.
    rules: HashMap<&'a str, Vec<(Rules<'a>, bool)>>,
    /// Folder -> where a build puts what it makes, and from which folder.
    built: HashMap<&'a str, Vec<Built>>,
    /// Folder -> what the `package.json` in it says.
    packages: BTreeMap<&'a str, Package<'a>>,
    /// Name -> the folders of the packages that are called so.
    named: HashMap<&'a str, Vec<&'a str>>,
    /// The folder of a package -> the one whose settings count it to a workspace.
    workspace: HashMap<&'a str, &'a str>,
}

#[derive(Default)]
struct Compiler<'a> {
    paths: Patterns<'a, &'a str>,
    base: Option<&'a str>,
    extends: Vec<&'a str>,
    parts: Vec<&'a str>,
    /// (`rootDir`, `outDir`)
    built: Option<(&'a str, &'a str)>,
}

/// What a settings file says together with the ones that it extends.
#[derive(Default)]
struct Rules<'a> {
    paths: Arc<Patterns<'a, String>>,
    base: Option<String>,
    built: Option<Built>,
}

/// Paths from the root of the repository.
struct Built {
    from: Option<String>,
    to: String,
}

#[derive(Default)]
struct Package<'a> {
    name: &'a str,
    /// `None` when it says nothing about them, and every file can be imported.
    exports: Option<Patterns<'a, &'a str>>,
    main: Vec<&'a str>,
    own: Patterns<'a, &'a str>,
    uses: HashSet<&'a str>,
    /// One of them puts names into the files of the project that no import there says.
    adds_names: bool,
    linked: HashMap<&'a str, &'a str>,
    members: Vec<&'a str>,
}

/// How many files that extend each other are followed.
const EXTENDED: usize = 8;
/// And so many settings files for one.
const MOST_EXTENDED: usize = 200;

impl<'a> ScriptModules<'a> {
    pub fn new(ix: &Index<'a>, facts: &'a [FactSite]) -> Self {
        let mut found = ScriptModules::default();
        let mut said: Vec<&FactSite> = facts.iter().filter(|f| f.kind == fact::MODULES).collect();
        said.sort_by(|a, b| (&a.file_path, a.line, &a.id).cmp(&(&b.file_path, b.line, &b.id)));
        for file in ix.files() {
            if file_name(&file.path) == "package.json" {
                found.packages.entry(folder_of(&file.path)).or_default();
            }
        }
        for f in said {
            let places = || f.target.lines().collect::<Vec<&'a str>>();
            let detail = f.detail.as_str();
            let package = || folder_of(&f.file_path);
            match f.key.as_str() {
                modules::PATH => found.compiler(f).paths.push((detail, places())),
                modules::BASE => found.compiler(f).base = Some(&f.target),
                modules::EXTENDS => found.compiler(f).extends = places(),
                modules::PARTS => found.compiler(f).parts = places(),
                modules::BUILT => found.compiler(f).built = Some((detail, &f.target)),
                modules::PACKAGE => {
                    found.packages.entry(package()).or_default().name = &f.target;
                }
                modules::EXPORT => {
                    let package = found.packages.entry(package()).or_default();
                    package.exports.get_or_insert_default().push((detail, places()));
                }
                modules::MAIN => found.packages.entry(package()).or_default().main = places(),
                modules::OWN => {
                    let package = found.packages.entry(package()).or_default();
                    package.own.push((detail, places()));
                }
                modules::USES => {
                    let package = found.packages.entry(package()).or_default();
                    package.adds_names |= places().into_iter().any(adds_names);
                    package.uses.extend(places());
                }
                modules::LINKED => {
                    let package = found.packages.entry(package()).or_default();
                    package.linked.insert(detail, &f.target);
                }
                modules::WORKSPACE => {
                    let package = found.packages.entry(package()).or_default();
                    package.members.extend(places());
                }
                _ => {}
            }
        }
        for (folder, package) in &found.packages {
            if !package.name.is_empty() {
                found.named.entry(package.name).or_default().push(folder);
            }
        }
        found.workspace = found.workspaces();
        found.settle(ix);
        found
    }

    fn compiler(&mut self, f: &'a FactSite) -> &mut Compiler<'a> {
        self.compilers.entry(&f.file_path).or_default()
    }

    /// Which packages are of which workspace: the nearest one that counts them.
    fn workspaces(&self) -> HashMap<&'a str, &'a str> {
        let mut of = HashMap::new();
        for folder in self.packages.keys().copied() {
            let root = folders_from(folder).find(|root| {
                let Some((root, package)) = self.packages.get_key_value(root) else {
                    return false;
                };
                !package.members.is_empty() && counts(root, &package.members, folder)
            });
            if let Some((root, _)) = root.and_then(|root| self.packages.get_key_value(root)) {
                of.insert(folder, *root);
            }
        }
        of
    }

    /// Put each settings file together with the ones it extends.
    fn settle(&mut self, ix: &Index<'a>) {
        let mut rules: HashMap<&'a str, Vec<(Rules<'a>, bool)>> = HashMap::new();
        let mut built: HashMap<&'a str, Vec<Built>> = HashMap::new();
        let mut placed = Placed::new();
        // The compiler and the editors take `tsconfig.json` before `jsconfig.json`.
        for name in ["tsconfig.json", "jsconfig.json"] {
            for file in ix.files().filter(|f| file_name(&f.path) == name) {
                let folder = folder_of(&file.path);
                if rules.contains_key(folder) {
                    continue;
                }
                let mut all = vec![(self.rules_of(&file.path, folder, &mut placed), true)];
                let parts = self.compilers.get(file.path.as_str()).map(|c| c.parts.as_slice());
                for part in parts.unwrap_or_default() {
                    if let Some(path) = self.settings_at(folder, part) {
                        // One in another folder is a project of its own.
                        all.push((
                            self.rules_of(path, folder_of(path), &mut placed),
                            folder_of(path) == folder,
                        ));
                    }
                }
                rules.insert(folder, all);
            }
        }
        for path in self.compilers.keys() {
            let folder = folder_of(path);
            built
                .entry(folder)
                .or_default()
                .extend(self.rules_of(path, folder, &mut placed).built);
        }
        self.rules = rules;
        self.built = built;
    }

    /// What holds for the settings file at a path, which is in the folder `root`.
    fn rules_of(&self, path: &str, root: &str, placed: &mut Placed<'a>) -> Rules<'a> {
        let mut rules = Rules::default();
        let place = |from: &str, written: &str| match written.strip_prefix("${configDir}") {
            Some(rest) => way(root, rest.trim_start_matches('/')),
            None => way(from, written),
        };
        // A place is seen from the `baseUrl` that holds in the end, or from the file
        // that has the `paths`.
        let mut paths: Option<(&'a str, &Patterns<'a, &'a str>)> = None;
        let mut order = Vec::new();
        self.extended(path, &mut Vec::new(), &mut order);
        for path in order {
            let Some(compiler) = self.compilers.get(path) else {
                continue;
            };
            let folder = folder_of(path);
            if let Some(base) = compiler.base {
                rules.base = place(folder, base);
            }
            if !compiler.paths.is_empty() {
                paths = Some((path, &compiler.paths));
            }
            if let Some((from, to)) = compiler.built {
                let from = Some(from).filter(|from| !from.is_empty());
                rules.built = place(folder, to).map(|to| Built {
                    from: from.and_then(|from| place(folder, from)),
                    to,
                });
            }
        }
        if let Some((file, patterns)) = paths {
            let from = rules.base.clone().unwrap_or_else(|| folder_of(file).to_string());
            let put = |places: &Vec<&str>| places.iter().filter_map(|p| place(&from, p)).collect();
            let in_project = patterns
                .iter()
                .flat_map(|(_, places)| places)
                .any(|p| p.starts_with("${configDir}"));
            let key = (file, from.clone(), in_project.then(|| root.to_string()));
            let all = placed.entry(key).or_insert_with(|| {
                let put = |(pattern, places): &(&'a str, Vec<&str>)| (*pattern, put(places));
                Arc::new(patterns.iter().map(put).collect())
            });
            rules.paths = Arc::clone(all);
        }
        rules
    }

    /// The settings files that hold for one, the last word last.
    fn extended(&self, path: &str, way: &mut Vec<&'a str>, order: &mut Vec<&'a str>) {
        let Some((path, compiler)) = self.compilers.get_key_value(path) else {
            return;
        };
        // One that leads to itself, or very many.
        if way.contains(path) || order.len() >= MOST_EXTENDED {
            return;
        }
        way.push(path);
        let goes_on = way.len() <= EXTENDED;
        for written in compiler.extends.iter().filter(|_| goes_on) {
            if let Some(from) = self.settings_at(folder_of(path), written) {
                self.extended(from, way, order);
            }
        }
        way.pop();
        order.push(path);
    }

    /// The settings file that `extends` or `references` names: `../base`, a folder, or
    /// one of a package of the repository (`@shop/config/next.json`).
    fn settings_at(&self, folder: &str, written: &str) -> Option<&'a str> {
        let base = match is_way(written) {
            true => way(folder, written)?,
            false => {
                let (name, rest) = package_of(written)?;
                let package = one(self.named.get(name)?.clone())?;
                let offered = self.packages[package].exports.as_ref();
                let offered = offered.and_then(|o| fitting(o, &offer(rest)));
                let place = offered.and_then(|places| places.into_iter().next());
                way(package, place.as_deref().unwrap_or(rest))?
            }
        };
        let names = ["", ".json", "/tsconfig.json"].map(|end| format!("{base}{end}"));
        let found = names
            .iter()
            .find_map(|name| self.compilers.get_key_value(name.trim_start_matches('/')));
        found.map(|(path, _)| *path)
    }

    /// The file that a specifier names, seen from the files of `folder`.
    pub fn find(&self, ix: &Index<'a>, folder: &str, specifier: &str) -> Option<Module<'a>> {
        // `./worker?worker` is a file and what a bundler does with it.
        let specifier = specifier.split('?').next().unwrap_or(specifier);
        if is_way(specifier) {
            let path = way(folder, specifier)?;
            let is_folder = matches!(specifier.rsplit('/').next(), Some("" | "." | ".."));
            return self.at(ix, &path, is_folder).or_else(|| {
                let package = self.packages.contains_key(path.as_str());
                package.then(|| self.entry(ix, &path, ""))?
            });
        }
        self.by_own_name(ix, folder, specifier)
            .or_else(|| self.by_paths(ix, folder, specifier))
            .or_else(|| self.by_package(ix, folder, specifier))
            .or_else(|| self.by_habit(ix, folder, specifier))
    }

    /// True when a specifier that leads to no file here names something that is
    /// installed: a module of Node, or a package that the project says it uses.
    pub fn is_installed(&self, folder: &str, specifier: &str) -> bool {
        // `node:fs`, `bun:test`, `npm:hono`, `https://...`
        let scheme = specifier.split_once(':').map(|(scheme, _)| scheme);
        if scheme.is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric())) {
            return true;
        }
        let Some((name, _)) = package_of(specifier) else {
            return false;
        };
        let types = format!("@types/{name}");
        let mut around = folders_from(folder).filter_map(|f| self.packages.get(f));
        NODE_MODULES.contains(&name)
            || (!self.named.contains_key(name)
                && around.any(|p| {
                    (p.uses.contains(name) || p.uses.contains(types.as_str())) && !p.linked.contains_key(name)
                }))
    }

    /// True when a tool of the project can put names into the files of `folder` that they
    /// do not import.
    pub fn adds_names(&self, folder: &str) -> bool {
        folders_from(folder).any(|f| self.packages.get(f).is_some_and(|p| p.adds_names))
    }

    /// The nearest project around a folder whose tools look into its folders for names.
    pub fn project_around(&self, folder: &str) -> Option<Project<'a>> {
        let mut around = folders_from(folder).filter_map(|f| self.packages.get_key_value(f));
        around.find_map(|(folder, package)| project(folder, &package.uses))
    }

    /// True when the repository has such a project.
    pub fn has_projects(&self) -> bool {
        let mut each = self.packages.iter();
        each.any(|(folder, package)| project(folder, &package.uses).is_some())
    }

    /// True when a package of the repository is called like the beginning of a specifier.
    pub fn is_here(&self, specifier: &str) -> bool {
        package_of(specifier).is_some_and(|(name, _)| self.named.contains_key(name))
    }

    /// `#lib/card`, from the `imports` of the package that a file is in.
    fn by_own_name(&self, ix: &Index<'a>, folder: &str, specifier: &str) -> Option<Module<'a>> {
        if !specifier.starts_with('#') {
            return None;
        }
        let package = self.package_around(folder)?;
        self.first_of(ix, package, fitting(&self.packages[package].own, specifier)?)
    }

    /// The `paths` and the `baseUrl` of the settings that hold for a folder. What only
    /// the ones further out say is a guess: the compiler does not read them.
    fn by_paths(&self, ix: &Index<'a>, folder: &str, specifier: &str) -> Option<Module<'a>> {
        let around = folders_from(folder).filter_map(|f| self.rules.get(f));
        for (n, rules) in around.enumerate() {
            let ((own, _), parts) = rules.split_first()?;
            let found = self.by_rules(ix, own, specifier).or_else(|| {
                let found = parts.iter().filter_map(|(part, is_of_it)| {
                    let found = self.by_rules(ix, part, specifier)?;
                    Some(if *is_of_it {
                        found
                    } else {
                        found.on(Prov::INFERRED_HIGH)
                    })
                });
                let mut each: BTreeMap<&str, Module> = BTreeMap::new();
                for m in found {
                    let known = each.entry(&m.file.path).or_insert(m);
                    if m.prov == Prov::IMPORTED {
                        *known = m;
                    }
                }
                one(each.into_values().collect())
            });
            if let Some(found) = found {
                return Some(match n {
                    0 => found,
                    _ => found.on(Prov::INFERRED_HIGH),
                });
            }
        }
        None
    }

    /// A name that one of the `paths` fits is looked up there only.
    fn by_rules(&self, ix: &Index<'a>, rules: &Rules<'a>, specifier: &str) -> Option<Module<'a>> {
        let at_base = || {
            let base = rules.base.as_ref().and_then(|base| way(base, specifier));
            base.into_iter().collect()
        };
        let places = fitting(&rules.paths, specifier).unwrap_or_else(at_base);
        places.iter().find_map(|path| {
            self.at(ix, path, false).or_else(|| {
                let package = self.packages.contains_key(path.as_str());
                package.then(|| self.entry(ix, path, ""))?
            })
        })
    }

    /// `@shop/ui/card`: a package that stands in the repository.
    fn by_package(&self, ix: &Index<'a>, folder: &str, specifier: &str) -> Option<Module<'a>> {
        let (name, rest) = package_of(specifier)?;
        let (package, prov) = self.package_called(folder, name)?;
        Some(self.entry(ix, package, rest)?.on(prov))
    }

    /// The folder of the package that `name` means for the files of a folder, and how
    /// sure it is that it is not one of that name that is installed.
    fn package_called(&self, folder: &str, name: &str) -> Option<(&'a str, Prov)> {
        let folders = self.named.get(name)?;
        let own = self.package_around(folder);
        if let Some(own) = own.filter(|own| folders.contains(own)) {
            return Some((own, Prov::IMPORTED));
        }
        let mut is_linked = false;
        for around in folders_from(folder) {
            let Some(written) = self.packages.get(around).and_then(|p| p.linked.get(name)) else {
                continue;
            };
            // `file:../ui`
            let linked = way(around, written).filter(|_| !written.is_empty());
            if let Some((linked, _)) = linked.and_then(|l| self.packages.get_key_value(l.as_str())) {
                return Some((linked, Prov::IMPORTED));
            }
            is_linked = true;
        }
        let workspace = own.and_then(|own| self.workspace.get(own));
        let is_beside = |f: &&&str| workspace.is_some() && self.workspace.get(**f) == workspace;
        let beside: Vec<&'a str> = folders.iter().filter(is_beside).copied().collect();
        if !beside.is_empty() {
            return Some((one(beside)?, Prov::IMPORTED));
        }
        let near = folders.iter().filter(|f| !stays_apart(f, folder)).copied();
        let only = one(near.collect())?;
        Some((only, if is_linked { Prov::IMPORTED } else { Prov::INFERRED_HIGH }))
    }

    /// The file that a package gives for `@shop/ui` ("") or `@shop/ui/card` (`card`).
    fn entry(&self, ix: &Index<'a>, folder: &str, rest: &str) -> Option<Module<'a>> {
        let package = self.packages.get(folder)?;
        let written = match (&package.exports, rest) {
            (Some(offers), _) => fitting(offers, &offer(rest)).and_then(|places| self.first_of(ix, folder, places)),
            (None, "") => {
                let main = package.main.iter().map(|m| m.to_string()).collect();
                self.first_of(ix, folder, main)
                    .or_else(|| file_at(ix, folder, true).map(Module::sure))
            }
            (None, _) => self.at(ix, &way(folder, rest)?, false),
        };
        // Nothing that is written leads to a file that is here: what is offered is
        // made by a build, as a rule from what is called so in `src`.
        written.or_else(|| {
            let name = if rest.is_empty() { "index" } else { rest };
            let mut places = ["src", ""].iter().filter_map(|from| way(&way(folder, from)?, name));
            let file = places.find_map(|path| file_at(ix, &path, false))?;
            Some(Module::sure(file).on(Prov::INFERRED_HIGH))
        })
    }

    /// The first of some places in a package that leads to a file, a sure one before
    /// a guess. What only describes the types of a module comes after the module.
    fn first_of(&self, ix: &Index<'a>, folder: &str, mut places: Vec<String>) -> Option<Module<'a>> {
        places.sort_by_key(|place| is_description(place));
        let found = places
            .iter()
            .filter_map(|place| self.at(ix, &way(folder, place)?, false));
        let found: Vec<Module> = found.collect();
        let sure = found.iter().find(|m| m.prov == Prov::IMPORTED);
        sure.or(found.first()).copied()
    }

    /// The source at a path: the file itself, or what a build makes it from.
    fn at(&self, ix: &Index<'a>, path: &str, is_folder: bool) -> Option<Module<'a>> {
        file_at(ix, path, is_folder)
            .map(Module::sure)
            .or_else(|| self.source_of(ix, path))
    }

    /// `packages/ui/dist/card.js` is made from `packages/ui/src/card.tsx`. The
    /// settings can say so; else it is a guess from how such folders are called.
    fn source_of(&self, ix: &Index<'a>, path: &str) -> Option<Module<'a>> {
        for folder in folders_from(folder_of(path)) {
            for built in self.built.get(folder).into_iter().flatten() {
                let from = built.from.as_deref().zip(below(path, &built.to));
                let source = from.and_then(|(from, rest)| uncompiled(ix, &way(from, rest)?));
                if let Some(file) = source {
                    return Some(Module::sure(file));
                }
            }
            if self.packages.contains_key(folder) {
                let mut rest = below(path, folder)?;
                let whole = rest;
                while let Some((_, inner)) = rest.split_once('/').filter(|(first, _)| MADE.contains(first)) {
                    rest = inner;
                }
                let made = Some(rest).filter(|rest| *rest != whole)?;
                let file = uncompiled(ix, &way(&way(folder, "src")?, made)?)?;
                return Some(Module::sure(file).on(Prov::INFERRED_HIGH));
            }
        }
        None
    }

    /// What no settings say: `$lib` is a folder of every project of SvelteKit, and
    /// `@/` and `~/` are in most projects the one with the sources. Settings that say
    /// what `@/` is leave nothing to guess.
    fn by_habit(&self, ix: &Index<'a>, folder: &str, specifier: &str) -> Option<Module<'a>> {
        let project = self.package_around(folder);
        if let Some(rest) = specifier
            .strip_prefix("$lib")
            .filter(|r| r.is_empty() || r.starts_with('/'))
        {
            let of_kit = |f: &&str| self.packages.get(*f).is_some_and(|p| p.uses.contains("@sveltejs/kit"));
            let project = folders_from(folder).find(of_kit)?;
            let path = way(project, &format!("src/lib{rest}"))?;
            return file_at(ix, &path, false).map(Module::sure);
        }
        let mark = ["@/", "~/"].into_iter().find(|mark| specifier.starts_with(mark))?;
        let path = &specifier[mark.len()..];
        let mut written = folders_from(folder).filter_map(|f| self.rules.get(f)).flatten();
        if written.any(|(rules, _)| rules.paths.iter().any(|(pattern, _)| pattern.starts_with(mark))) {
            return None;
        }
        let mut found: BTreeMap<&str, &'a FileRec> = BTreeMap::new();
        for around in folders_from(folder) {
            let is_project = Some(around) == project || around.is_empty();
            let inner = ["", "src", "app"].iter().take(if is_project { 3 } else { 1 });
            let places = inner.filter_map(|inner| way(&way(around, inner)?, path));
            let files = places.filter_map(|place| file_at(ix, &place, false));
            found.extend(files.map(|file| (file.path.as_str(), file)));
            if is_project {
                break;
            }
        }
        let file = one(found.into_values().collect())?;
        Some(Module::sure(file).on(Prov::INFERRED_HIGH))
    }

    /// The nearest folder with a `package.json`.
    pub fn package_around(&self, folder: &str) -> Option<&'a str> {
        let mut around = folders_from(folder);
        around.find_map(|f| self.packages.get_key_value(f).map(|(folder, _)| *folder))
    }
}

/// Whether a package puts names into files that do not import them: Nuxt does it with
/// what stands in `composables/`, and `unplugin-auto-import` with what it is told.
fn adds_names(package: &str) -> bool {
    let tools = [
        "nuxt",
        "nuxt3",
        "nitro",
        "nitropack",
        "unimport",
        "unplugin-vue-components",
        "wxt",
    ];
    tools.contains(&package) || package.contains("auto-import")
}

/// By what a package uses. `None` when none of it looks into the folders for names.
pub(crate) fn project<'a>(folder: &'a str, used: &HashSet<&str>) -> Option<Project<'a>> {
    let uses = |name: &str| used.contains(name);
    let is_nuxt = ["nuxt", "nuxt3", "@nuxt/bridge"].into_iter().any(uses);
    let project = Project {
        folder,
        is_nuxt,
        finds_components: is_nuxt || uses("unplugin-vue-components"),
        finds_functions: is_nuxt || uses("unplugin-auto-import"),
    };
    (project.finds_components || project.finds_functions).then_some(project)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A folder, the one around it, and so on to the root.
pub(crate) fn folders_from(folder: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(folder), |f| (!f.is_empty()).then(|| folder_of(f)))
}

/// `./card`, `..`: a way from where it is written.
fn is_way(specifier: &str) -> bool {
    specifier == "." || specifier == ".." || specifier.starts_with("./") || specifier.starts_with("../")
}

/// The path that a way from a folder leads to. `None` when it leaves the repository.
pub(crate) fn way(folder: &str, written: &str) -> Option<String> {
    if written.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in written.split('/') {
        match part {
            "" | "." => {}
            ".." => _ = parts.pop()?,
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The rest of a path in or below a folder.
fn below<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    match folder {
        "" => Some(path),
        _ => path.strip_prefix(folder)?.strip_prefix('/'),
    }
}

/// `@shop/ui/card` is `card` of the package `@shop/ui`.
fn package_of(specifier: &str) -> Option<(&str, &str)> {
    let slashes = if specifier.starts_with('@') { 2 } else { 1 };
    let mut ends = specifier.match_indices('/').map(|(at, _)| at).skip(slashes - 1);
    let (name, rest) = match ends.next() {
        Some(at) => (&specifier[..at], &specifier[at + 1..]),
        None => (specifier, ""),
    };
    let is_name = !name.is_empty() && !name.starts_with(['.', '/', '#']) && !name.ends_with('/');
    (is_name && (slashes == 1 || name.contains('/'))).then_some((name, rest))
}

/// The key of `exports` for the rest of a specifier.
fn offer(rest: &str) -> String {
    match rest {
        "" => ".".to_string(),
        _ => format!("./{rest}"),
    }
}

/// The places of the pattern that fits a name: one without a `*`, or the one with the
/// longest beginning. `None` when no pattern does.
fn fitting<T: AsRef<str>>(patterns: &Patterns<'_, T>, name: &str) -> Option<Vec<String>> {
    let mut best: Option<((usize, usize), &str, &Vec<T>)> = None;
    for (pattern, places) in patterns {
        let Some((start, end)) = pattern.split_once('*') else {
            if *pattern == name {
                return Some(places.iter().map(|p| p.as_ref().to_string()).collect());
            }
            continue;
        };
        let part = name.strip_prefix(start).and_then(|rest| rest.strip_suffix(end));
        let fits = (start.len(), pattern.len());
        if let Some(part) = part.filter(|_| best.is_none_or(|(other, ..)| fits > other)) {
            best = Some((fits, part, places));
        }
    }
    let (_, part, places) = best?;
    Some(places.iter().map(|p| p.as_ref().replace('*', part)).collect())
}

/// Whether the settings in `root` count a folder to their workspace.
fn counts(root: &str, members: &[&str], folder: &str) -> bool {
    let Some(rest) = below(folder, root) else {
        return folder == root;
    };
    if folder == root {
        return true;
    }
    let fits = |pattern: &str| {
        let pattern = pattern.trim_start_matches("./").trim_end_matches('/');
        let pattern: Vec<&str> = pattern.split('/').collect();
        matches(&pattern, &rest.split('/').collect::<Vec<_>>())
    };
    let (not, yes): (Vec<&str>, Vec<&str>) = members.iter().partition(|m| m.starts_with('!'));
    yes.iter().any(|m| fits(m)) && !not.iter().any(|m| fits(&m[1..]))
}

/// `packages/*`, `apps/**`, `libs/ui-*`
fn matches(pattern: &[&str], path: &[&str]) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((&"**", rest)), _) => (0..=path.len()).any(|n| matches(rest, &path[n..])),
        (Some((first, rest)), Some((part, inner))) => {
            let fits = match first.split_once('*') {
                Some((start, end)) => {
                    part.len() >= start.len() + end.len() && part.starts_with(start) && part.ends_with(end)
                }
                None => first == part,
            };
            fits && matches(rest, inner)
        }
        _ => false,
    }
}

/// A package that is only there for tests or to show something, seen from outside of it.
fn stays_apart(package: &str, folder: &str) -> bool {
    let mut parts = package.match_indices('/').map(|(at, _)| at).chain([package.len()]);
    parts.any(|end| {
        let around = &package[..end];
        APART.contains(&file_name(around)) && folder != around && below(folder, around).is_none()
    })
}

fn is_description(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|end| path.ends_with(end))
}

/// The file at a path that is written without its ending, or the `index` of a folder.
/// For `.`, `..` and a path with a slash at the end only the folder fits: `..` from
/// `web/src/app.ts` is `web/index.ts`, never the file `web.ts` next to the folder.
fn file_at<'a>(ix: &Index<'a>, base: &str, is_folder: bool) -> Option<&'a FileRec> {
    let script = |path: String| ix.file(&path).filter(|f| Lang::of(f) == Lang::Script);
    let with_ending = |stem: &str| {
        // Many projects of Vue have a bundler that takes `./OrderCard` for this file too.
        let mut endings = SCRIPT_EXTENSIONS.iter().chain([&".d.ts", &".vue"]);
        endings.find_map(|end| script(format!("{stem}{end}")))
    };
    let index = match base {
        "" => "index".to_string(),
        _ => format!("{base}/index"),
    };
    if is_folder {
        return with_ending(&index);
    }
    // TypeScript sources name the compiled file: `./x.js` is `x.ts` on disk.
    let source = || {
        let endings = [
            (".js", &[".ts", ".tsx"][..]),
            (".jsx", &[".tsx"][..]),
            (".mjs", &[".mts"][..]),
            (".cjs", &[".cts"][..]),
        ];
        endings.into_iter().find_map(|(written, sources)| {
            let stem = base.strip_suffix(written)?;
            sources.iter().find_map(|end| script(format!("{stem}{end}")))
        })
    };
    script(base.to_string())
        .or_else(|| with_ending(base))
        .or_else(|| with_ending(&index))
        .or_else(source)
}

/// The source of a file that a compiler makes: `card.d.ts` and `card.js` of `card.tsx`.
fn uncompiled<'a>(ix: &Index<'a>, path: &str) -> Option<&'a FileRec> {
    let endings = [".d.ts", ".d.mts", ".d.cts", ".js", ".mjs", ".cjs", ".jsx"];
    let stem = endings.iter().find_map(|end| path.strip_suffix(end));
    file_at(ix, stem.unwrap_or(path), false)
}

/// Folders of a package that a build writes.
const MADE: &[&str] = &[
    "build", "cjs", "dist", "es", "esm", "lib", "out", "output", "types", "typings", "umd",
];

/// Folders whose packages belong to a test or an example.
const APART: &[&str] = &[
    "__fixtures__",
    "__mocks__",
    "__tests__",
    "e2e",
    "example",
    "examples",
    "fixture",
    "fixtures",
    "templates",
    "test",
    "testdata",
    "tests",
];

/// The modules of Node that code imports, without the `node:` in front.
#[rustfmt::skip]
const NODE_MODULES: &[&str] = &[
    "assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram",
    "diagnostics_channel", "dns", "events", "fs", "http", "http2", "https", "inspector", "module", "net", "os", "path",
    "perf_hooks", "process", "punycode", "querystring", "readline", "repl", "stream", "string_decoder", "sys", "timers",
    "tls", "trace_events", "tty", "url", "util", "v8", "vm", "worker_threads", "zlib",
];
