//! Routes that come from the folder a file is in (Next.js, SvelteKit).
//!
//! The indexer says which methods a file answers. Here the folders above it are
//! read as the framework reads them, and only when they are in a project of it:
//! many programs have a folder `app` that serves nothing.

use crate::edges::Prov;
use crate::imports::Slot;
use crate::lookup::Resolver;
use crate::symbols::{Want, SCRIPT_EXTENSIONS};
use crate::written::folder_of;
use argus_core::{fact, folders, normalize_route, project, FactSite, ImportSite, ResolveInput, SymbolRec};
use std::collections::{BTreeMap, HashMap, HashSet};

/// How a framework goes by folders.
struct Way {
    framework: &'static str,
    /// The folder in the project below which the folders are the path.
    below: &'static str,
    /// What an import of the framework begins with.
    package: &'static str,
}

impl Way {
    fn of(name: &str) -> Option<Way> {
        let (framework, below, package) = match name {
            folders::NEXT_APP => (project::NEXT, "app", "next"),
            folders::NEXT_PAGES => (project::NEXT, "pages", "next"),
            folders::SVELTEKIT => (project::SVELTEKIT, "src/routes", "@sveltejs/kit"),
            _ => return None,
        };
        Some(Way {
            framework,
            below,
            package,
        })
    }
}

/// The endings of files that Next.js takes for routes when nobody says others.
const ENDINGS: [&str; 4] = ["tsx", "ts", "jsx", "js"];

/// The routes of one file, all with the same handler.
pub(crate) struct Served<'a> {
    /// The folder of the project.
    pub project: &'a str,
    /// Normalized. Two when a part of the path can be left out.
    pub routes: Vec<String>,
    /// Whether the project, and what it puts in front, is written and not guessed.
    pub is_sure: bool,
}

#[derive(Default)]
pub(crate) struct Projects<'a> {
    /// Every folder with a `package.json`, and the frameworks it depends on.
    packages: BTreeMap<&'a str, Vec<&'a str>>,
    /// (framework, folder) -> the path in front of all routes, and the endings.
    settings: HashMap<(&'a str, &'a str), &'a FactSite>,
    endings: HashMap<(&'a str, &'a str), &'a FactSite>,
    /// Every folder that has a file in it or below.
    folders: HashSet<&'a str>,
    /// The folders of the projects that serve a file because of its folder.
    serving: HashSet<&'a str>,
    /// The imports of the files that answer by their folder, by file.
    imports: HashMap<&'a str, Vec<&'a ImportSite>>,
}

impl<'a> Projects<'a> {
    /// `facts` are in a fixed order.
    pub fn new(input: &'a ResolveInput, facts: &[&'a FactSite]) -> Projects<'a> {
        let mut found = Projects::default();
        for f in facts.iter().filter(|f| f.kind == fact::API_BY_FOLDER) {
            found.imports.entry(&f.file_path).or_default();
        }
        if found.imports.is_empty() {
            return found;
        }
        for site in &input.imports {
            if let Some(of_file) = found.imports.get_mut(site.file_path.as_str()) {
                of_file.push(site);
            }
        }
        for file in &input.files {
            let mut folder = folder_of(&file.path);
            if file.path.ends_with("package.json")
                && file.path[folder.len()..].trim_start_matches('/') == "package.json"
            {
                found.packages.entry(folder).or_default();
            }
            while found.folders.insert(folder) && !folder.is_empty() {
                folder = folder_of(folder);
            }
        }
        for f in facts.iter().filter(|f| f.kind == fact::WEB_PROJECT) {
            let key = (f.key.as_str(), folder_of(&f.file_path));
            match f.detail.as_str() {
                project::DEPENDS => found.packages.entry(key.1).or_default().push(key.0),
                // Next.js takes `next.config.js` before the others, and so does the order.
                project::SETTINGS => _ = found.settings.entry(key).or_insert(f),
                project::ENDINGS => _ = found.endings.entry(key).or_insert(f),
                _ => {}
            }
        }
        let by_folder = facts.iter().filter(|f| f.kind == fact::API_BY_FOLDER);
        found.serving = by_folder.filter_map(|f| Some(found.served(f)?.project)).collect();
        found
    }

    /// The paths under which the file of an `api_by_folder` fact answers.
    pub fn served(&self, f: &'a FactSite) -> Option<Served<'a>> {
        let way = Way::of(&f.key)?;
        let file = f.file_path.as_str();
        let mut best: Option<(&str, &str, bool)> = None;
        for (project, rest) in places(file, way.below) {
            let Some(is_sure) = self.is_project(&way, project, file) else {
                continue;
            };
            // The outermost, unless a deeper one is sure: `app/app/api/orders`.
            if best.is_none_or(|(.., sure)| is_sure && !sure) {
                best = Some((project, rest, is_sure));
            }
        }
        let (project, rest, mut is_sure) = best?;
        let key = (way.framework, project);
        let endings = self.endings.get(&key);
        is_sure &= endings.is_none_or(|e| e.literal);
        let written: Vec<&str> = match endings {
            Some(e) if e.literal => e.target.split(' ').collect(),
            None if way.framework == project::NEXT => ENDINGS.to_vec(),
            _ => Vec::new(),
        };
        let parts = parts_of(&f.key, rest, &written)?;
        let mut base = "";
        if let Some(settings) = self.settings.get(&key) {
            is_sure &= settings.literal;
            base = settings.target.as_str();
        }
        Some(Served {
            project,
            routes: routes(base, &parts),
            is_sure,
        })
    }

    /// Whether a framework runs the code of `project`, and whether that is sure.
    /// `file` is one that would answer in it.
    fn is_project(&self, way: &Way, project: &str, file: &str) -> Option<bool> {
        let own = self.packages.get(project);
        let depends = own.is_some_and(|p| p.contains(&way.framework));
        if depends || self.settings.contains_key(&(way.framework, project)) {
            // With a folder `app` in the project itself, `src/app` is not looked at.
            let beside = joined(project, way.below);
            let is_passed_over = !file.starts_with(&format!("{beside}/")) && self.folders.contains(beside.as_str());
            return (!is_passed_over).then_some(true);
        }
        let mut around = project;
        let above = loop {
            if around.is_empty() {
                break None;
            }
            around = folder_of(around);
            if let Some(package) = self.packages.get(around) {
                break Some(package);
            }
        };
        let imports = &self.imports[file];
        let is_imported = || {
            let of_package = |module: &str| module == way.package || module.starts_with(&format!("{}/", way.package));
            imports.iter().any(|i| of_package(&i.module))
        };
        match (own, above) {
            // Only a part of the project was indexed: nothing speaks against it.
            (None, None) => is_imported().then_some(true),
            // One `package.json` for several projects. When it is a project itself,
            // this folder is none of its own.
            (None, Some(package)) if package.contains(&way.framework) && !self.has_routes(way, around) => Some(false),
            _ => is_imported().then_some(false),
        }
    }

    /// Whether the folder is a project itself, and not only the root of several.
    fn has_routes(&self, way: &Way, folder: &str) -> bool {
        let of_next = ["app", "pages", "src/app", "src/pages"];
        let below = if way.framework == project::NEXT {
            &of_next[..]
        } else {
            &[way.below]
        };
        self.settings.contains_key(&(way.framework, folder))
            || below.iter().any(|b| self.folders.contains(joined(folder, b).as_str()))
    }

    /// The folder of the program that a script is a part of: the nearest one around it
    /// with a project or a `package.json`. A Python file below a project of Next.js is a
    /// part of another program.
    pub fn program<'f>(&self, file: &'f str) -> Option<&'f str> {
        if !SCRIPT_EXTENSIONS.iter().any(|ending| file.ends_with(ending)) {
            return None;
        }
        let has_settings = |folder: &str| self.settings.keys().any(|(_, f)| *f == folder);
        let mut folder = folder_of(file);
        loop {
            if self.serving.contains(folder) || self.packages.contains_key(folder) || has_settings(folder) {
                return Some(folder);
            }
            if folder.is_empty() {
                return None;
            }
            folder = folder_of(folder);
        }
    }

    /// Whether a framework runs the program in a folder, which then answers the
    /// requests of its own pages.
    pub fn is_app(&self, folder: &str) -> bool {
        let ways = [folders::NEXT_APP, folders::SVELTEKIT];
        self.serving.contains(folder)
            || ways.into_iter().filter_map(Way::of).any(|way| {
                let depends = self.packages.get(folder).is_some_and(|p| p.contains(&way.framework));
                depends && self.has_routes(&way, folder)
            })
    }

    /// What is written in front of every route of the program in a folder, "" for
    /// nothing and for what is not known.
    pub fn base_path(&self, folder: &str) -> &'a str {
        let settings = [project::NEXT, project::SVELTEKIT].map(|framework| self.settings.get(&(framework, folder)));
        let known = settings.into_iter().flatten().find(|s| s.literal);
        known.map_or("", |s| s.target.trim_end_matches('/'))
    }

    /// Whether an expression is called like the base path of the program in a folder:
    /// `process.env.NEXT_PUBLIC_BASE_PATH`, `base` of SvelteKit.
    pub fn is_base_path(&self, folder: &str, written: &str) -> bool {
        let name = written.rsplit('.').next().unwrap_or(written);
        let name = name.replace('_', "").to_lowercase();
        let packages = self.packages.get(folder).into_iter().flatten();
        let is_svelte = || packages.into_iter().any(|framework| *framework == project::SVELTEKIT);
        name.ends_with("basepath") || (name == "base" && is_svelte())
    }

    /// The function that the file of a fact names and another file defines, also one
    /// that a module, an object or a class holds (`books.list`).
    pub fn imported(
        &self,
        resolver: &Resolver<'_, 'a>,
        f: &'a FactSite,
        project: &str,
    ) -> Option<(&'a SymbolRec, Prov)> {
        let file = f.file_path.as_str();
        let (name, member) = f.target.split_once('.').unwrap_or((&f.target, ""));
        let (ix, imports) = (resolver.ix, resolver.imports);
        let function_in = |from: &str, original: &str| match (original, member) {
            (_, "") => imports.exported(ix, from, original, name, Want::Function),
            ("*", _) => imports.exported(ix, from, member, member, Want::Function),
            _ => {
                let whole = format!("{}.{original}.{member}", ix.module_of(from)?.qualified_name);
                ix.member(from, &whole, Want::Member)
            }
        };
        let bound = imports.name(file, name);
        let module = imports.module(file, name);
        let module = module.map(|slot| match slot {
            Slot::One(from) => Slot::One((from, "*")),
            Slot::Ambiguous => Slot::Ambiguous,
        });
        match bound.or(module) {
            Some(Slot::One((from, original))) => {
                return Some((function_in(from, original)?, imports.prov(file, name)));
            }
            Some(Slot::Ambiguous) => return None,
            None => {}
        }
        // `@/` and `~/` are the folder of the project or its `src`, in nearly every
        // one. `tsconfig.json` says it, and is not read.
        let site = self.imports[file]
            .iter()
            .filter(|i| i.alias == name)
            .min_by_key(|i| &i.module)?;
        let path = site
            .module
            .strip_prefix("@/")
            .or_else(|| site.module.strip_prefix("~/"))?;
        let mut roots = [joined(project, "src"), project.to_string()];
        if !file.starts_with(&format!("{}/", roots[0])) {
            roots.reverse();
        }
        for folder in roots {
            let base = joined(&folder, path);
            let files = SCRIPT_EXTENSIONS.iter().map(|e| format!("{base}{e}"));
            let files = files.chain(SCRIPT_EXTENSIONS.iter().map(|e| format!("{base}/index{e}")));
            for from in files.filter(|f| ix.file(f).is_some()) {
                if let Some(function) = function_in(&from, &site.name) {
                    return Some((function, Prov::INFERRED_HIGH));
                }
            }
        }
        None
    }
}

fn joined(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_string(),
        _ => format!("{folder}/{name}"),
    }
}

/// Where the folder `below` is in the path of a file, from the outside in: the
/// project around it, and the path from there on. A project can have its sources
/// in `src`.
fn places<'p>(file: &'p str, below: &'static str) -> impl Iterator<Item = (&'p str, &'p str)> {
    let is_folder = move |at: usize| {
        let begins = at == 0 || file.as_bytes()[at - 1] == b'/';
        begins && file[at + below.len()..].starts_with('/')
    };
    let found = file
        .match_indices(below)
        .map(|(at, _)| at)
        .filter(move |at| is_folder(*at));
    found.flat_map(move |at| {
        let around = file[..at].trim_end_matches('/');
        let without = match around {
            "src" => Some(""),
            _ => around.strip_suffix("/src"),
        };
        let rest = &file[at + below.len() + 1..];
        [without, Some(around)]
            .into_iter()
            .flatten()
            .map(move |project| (project, rest))
    })
}

/// A part of a path between two slashes.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    Written(String),
    /// `[id]`; `[[lang]]` of SvelteKit can be left out.
    One {
        is_optional: bool,
    },
    /// `[...path]`: one segment or more; `[[...path]]`, and the one of SvelteKit: also none.
    Rest {
        is_optional: bool,
    },
}

/// The path that the folders below `app`, `pages` or `src/routes` make. `None`
/// for a file that the framework does not serve, and for one of which that is not
/// clear. Without `endings` every ending counts.
fn parts_of(way: &str, rest: &str, endings: &[&str]) -> Option<Vec<Part>> {
    let mut names: Vec<&str> = rest.split('/').collect();
    let file = names.pop()?;
    let stem = |file: &'_ str| -> Option<usize> {
        match endings {
            [] => file.rfind('.'),
            _ => {
                let fits = endings.iter().filter_map(|e| file.strip_suffix(e)?.strip_suffix('.'));
                fits.map(str::len).min()
            }
        }
    };
    let stem = &file[..stem(file)?];
    match way {
        folders::NEXT_PAGES if stem != "index" => names.push(stem),
        folders::NEXT_PAGES => {}
        folders::NEXT_APP if stem != "route" => return None,
        _ => {}
    }
    let mut parts = Vec::new();
    for name in names {
        let part = match way {
            // Private, with everything below.
            folders::NEXT_APP if name.starts_with('_') => return None,
            // `(.)photo` shows a page inside of another one.
            folders::NEXT_APP if name.starts_with("(.") => return None,
            // A slot has no part in the path.
            folders::NEXT_APP if name.starts_with('@') => continue,
            folders::NEXT_APP | folders::SVELTEKIT if name.starts_with('(') && name.ends_with(')') => continue,
            folders::NEXT_APP => part_of(&name.replace("%5F", "_"), false)?,
            _ => part_of(name, way == folders::SVELTEKIT)?,
        };
        parts.push(part);
    }
    let is_optional = |part: &&Part| match part {
        Part::Written(_) => false,
        Part::One { is_optional } | Part::Rest { is_optional } => *is_optional,
    };
    // Each of them doubles the routes. No real path has more than one or two.
    (parts.iter().filter(is_optional).count() <= 4).then_some(parts)
}

fn part_of(name: &str, is_svelte: bool) -> Option<Part> {
    let (inner, is_optional) = match name.strip_prefix("[[").and_then(|n| n.strip_suffix("]]")) {
        Some(inner) => (inner, true),
        None => match name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
            Some(inner) => (inner, false),
            // `report-[id]` is neither a written part nor any.
            None => return (!name.contains(['[', ']'])).then(|| Part::Written(name.to_string())),
        },
    };
    let (rest, inner) = match inner.strip_prefix("...") {
        Some(inner) => (true, inner),
        None => (false, inner),
    };
    let is_name = |c: char| c.is_alphanumeric() || "_-=$".contains(c);
    if inner.is_empty() || !inner.chars().all(is_name) {
        return None;
    }
    match rest {
        true => Some(Part::Rest {
            is_optional: is_optional || is_svelte,
        }),
        false if is_optional && !is_svelte => None,
        false => Some(Part::One { is_optional }),
    }
}

/// The routes of a path, the longest first: with every part that can be left out,
/// and without.
fn routes(base: &str, parts: &[Part]) -> Vec<String> {
    let mut found = vec![base.trim_end_matches('/').to_string()];
    for part in parts {
        let (written, is_optional) = match part {
            Part::Written(name) => (name.as_str(), false),
            Part::One { is_optional } => ("[id]", *is_optional),
            Part::Rest { is_optional } => ("[...path]", *is_optional),
        };
        let without = if is_optional { found.clone() } else { Vec::new() };
        for route in &mut found {
            route.push('/');
            route.push_str(written);
        }
        found.extend(without);
    }
    found.iter().map(|route| normalize_route(route)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The routes of a file below `app`, `pages` or `src/routes`.
    fn of(way: &str, rest: &str) -> Vec<String> {
        let endings: &[&str] = if way == folders::SVELTEKIT { &[] } else { &ENDINGS };
        parts_of(way, rest, endings).map_or(Vec::new(), |parts| routes("", &parts))
    }

    #[test]
    fn the_folders_below_app_are_the_path() {
        for (file, routes) in [
            ("route.ts", &["/"][..]),
            ("api/books/route.ts", &["/api/books"]),
            ("(shop)/api/@modal/books/route.js", &["/api/books"]),
            ("api/books/[id]/route.tsx", &["/api/books/{}"]),
            ("api/files/[...path]/route.ts", &["/api/files/{...}"]),
            ("docs/[[...slug]]/route.ts", &["/docs/{...}", "/docs"]),
            ("api/%5Finternal/route.ts", &["/api/_internal"]),
            ("feed.xml/route.ts", &["/feed.xml"]),
            // Private folders, pages inside of others, what is no route at all.
            ("api/_lib/route.ts", &[]),
            ("shop/(.)photo/route.ts", &[]),
            ("api/report-[id]/route.ts", &[]),
            ("api/[[id]]/route.ts", &[]),
            ("api/books/route.mjs", &[]),
            ("api/books/route.api.ts", &[]),
        ] {
            assert_eq!(of(folders::NEXT_APP, file), routes, "{file}");
        }
    }

    #[test]
    fn a_file_below_pages_is_a_part_of_the_path() {
        for (file, routes) in [
            ("api.ts", &["/api"][..]),
            ("api/index.ts", &["/api"]),
            ("api/books.ts", &["/api/books"]),
            ("api/books/index.js", &["/api/books"]),
            ("api/books/[id].ts", &["/api/books/{}"]),
            ("api/auth/[...nextauth].ts", &["/api/auth/{...}"]),
            ("api/robots.txt.ts", &["/api/robots.txt"]),
            // Neither groups nor private folders are known here.
            ("api/(old)/_books.ts", &["/api/(old)/_books"]),
            ("api/books.mjs", &[]),
        ] {
            assert_eq!(of(folders::NEXT_PAGES, file), routes, "{file}");
        }
    }

    #[test]
    fn sveltekit_has_parts_that_can_be_left_out() {
        for (file, routes) in [
            ("api/books/+server.ts", &["/api/books"][..]),
            ("(shop)/books/[id=number]/+server.js", &["/books/{}"]),
            ("[[lang]]/books/+server.ts", &["/{}/books", "/books"]),
            ("files/[...path]/+server.ts", &["/files/{...}", "/files"]),
            ("_lib/+server.ts", &["/_lib"]),
            ("books/[id].json/+server.ts", &[]),
        ] {
            assert_eq!(of(folders::SVELTEKIT, file), routes, "{file}");
        }
    }

    #[test]
    fn a_path_of_many_parts_that_can_be_left_out_is_not_followed() {
        let file = |parts: usize| format!("{}+server.ts", "[[a]]/".repeat(parts));
        assert_eq!(of(folders::SVELTEKIT, &file(4)).len(), 16);
        assert!(of(folders::SVELTEKIT, &file(40)).is_empty());
    }

    #[test]
    fn other_endings_take_the_place_of_the_usual_ones() {
        let parts = |file| parts_of(folders::NEXT_PAGES, file, &["api.ts", "page.tsx"]);
        assert_eq!(
            parts("api/books.api.ts").map(|p| routes("", &p)),
            Some(vec!["/api/books".to_string()])
        );
        assert_eq!(parts("api/books.ts"), None);
    }

    #[test]
    fn a_project_can_have_its_sources_in_a_folder_of_their_own() {
        let found: Vec<(&str, &str)> = places("app/src/app/api/route.ts", "app").collect();
        assert_eq!(
            found,
            [
                ("", "src/app/api/route.ts"),
                ("app", "api/route.ts"),
                ("app/src", "api/route.ts")
            ]
        );
        assert_eq!(places("myapp/apps/route.ts", "app").count(), 0);
    }
}
