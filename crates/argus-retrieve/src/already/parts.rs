//! The components that the pages of a package share, and the shared parts of the
//! project that a request names.

use super::tables::is_on_a_page;
use super::{is_filler, mark, Part, Request};
use crate::near_tables::words;
use crate::same::is_left_out;
use anyhow::Result;
use argus_core::{kind, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Components listed at most, the most used first.
const COMPONENTS: usize = 16;
/// Fewer than this are no set of components to choose from.
const FEWEST_COMPONENTS: usize = 3;
/// Shared parts named at most.
const NAMED: usize = 3;
/// A part is shared when this many files besides its own use it.
const SHARED_BY: usize = 2;
/// What can be one: also `orderSchema`, a constant that a call makes.
const KINDS: [&str; 6] = [
    kind::FUNCTION,
    kind::CLASS,
    kind::INTERFACE,
    kind::TYPE,
    kind::ENUM,
    kind::CONSTANT,
];
/// Things looked at that have one of the names in the request, and the uses
/// that are read of each.
const MOST_THINGS: usize = 60;
const MOST_USES: usize = 2000;

/// Files that hold components.
const PAGES: [&str; 5] = [".tsx", ".jsx", ".vue", ".svelte", ".astro"];
/// Those whose components can be known without an import: Nuxt gives them their names, or
/// an app does. Then a link to one is likely and no more.
const NAMED_FOR_ALL: &str = ".vue";
/// What the folder of a package has in it.
const MANIFESTS: [&str; 10] = [
    "package.json",
    "pyproject.toml",
    "setup.py",
    "requirements.txt",
    "Cargo.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "composer.json",
];

/// Only a page or a part of one is meant by these.
const PAGE: [&str; 21] = [
    "page",
    "button",
    "dialog",
    "modal",
    "popup",
    "popover",
    "screen",
    "sidebar",
    "navbar",
    "dropdown",
    "checkbox",
    "tooltip",
    "toast",
    "spinner",
    "textarea",
    "icon",
    "layout",
    "component",
    "frontend",
    "ui",
    "tailwind",
];

fn is_page(path: &str) -> bool {
    PAGES.iter().any(|end| path.ends_with(end))
}

/// The words of a name that say what it is for: all but the `use` of a hook of React.
fn telling(name: &str) -> BTreeSet<String> {
    let mut words = words(name);
    if is_hook(name) {
        words.remove(0);
    }
    words.into_iter().collect()
}

/// `useBank`: not `user`, not `use_bank`.
fn is_hook(name: &str) -> bool {
    name.strip_prefix("use")
        .is_some_and(|rest| rest.starts_with(char::is_uppercase))
}

/// `Button`, `AlertDialog`: not `cn`, not `MAX_ITEMS`.
fn is_component(name: &str, path: &str) -> bool {
    is_page(path) && name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase)
}

/// How many files besides its own use a part.
#[derive(Clone, Copy)]
struct Users {
    files: usize,
    /// The source says it of each of them.
    sure: bool,
}

impl Users {
    /// `used in 3 files`
    fn words(self) -> String {
        let how = if self.sure { "used" } else { "most likely used" };
        format!("{how} in {} files", self.files)
    }
}

/// The folders of the packages of a project.
struct Packages(BTreeSet<String>);

impl Packages {
    fn of(files: impl Iterator<Item = String>) -> Packages {
        let folder = |path: &str| {
            let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
            MANIFESTS.contains(&file).then(|| folder.to_string())
        };
        Packages(files.filter_map(|path| folder(&path)).collect())
    }

    /// The folder of the package a file is in, "" for the whole project.
    fn package<'p>(&self, path: &'p str) -> &'p str {
        let mut at = path;
        while let Some((folder, _)) = at.rsplit_once('/') {
            if self.0.contains(folder) {
                return folder;
            }
            at = folder;
        }
        ""
    }
}

fn is_in(path: &str, folder: &str) -> bool {
    folder.is_empty() || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// What the section says about shared parts, for a request that makes something:
/// each part that was not `told`, and the list of a package once.
pub(super) fn parts(
    store: &dyn GraphStore,
    request: &Request,
    starts: &[&NodeRec],
    told: &BTreeSet<String>,
) -> Result<Vec<Part>> {
    let files = store.file_hashes()?;
    let is_named_for_all = files.keys().any(|path| path.ends_with(NAMED_FOR_ALL));
    let packages = Packages::of(files.into_keys());
    let on_a_page = starts.iter().find(|n| is_page(&n.file_path));
    let about_pages = on_a_page.is_some() || request.has_any(&PAGE) || is_on_a_page(request, &BTreeSet::new());
    let named = named(store, request, starts, &packages, about_pages)?;
    let mut lines = Vec::new();
    let of_part = |n: &NodeRec| mark("part", &n.id);
    let new: Vec<&(NodeRec, Users)> = named.iter().filter(|(n, _)| !told.contains(&of_part(n))).collect();
    if !new.is_empty() {
        let names = names_in_templates(store, new.iter().map(|(n, users)| (n, users)))?;
        let each: Vec<String> = new
            .iter()
            .map(|(n, users)| {
                let name = names.get(&n.id).unwrap_or(&n.name);
                format!("{name} ({}:{}, {})", n.file_path, n.start_line, users.words())
            })
            .collect();
        let line = format!("Shared parts this request names: {}", each.join(", "));
        lines.push((line, new.iter().map(|(n, _)| of_part(n)).collect()));
    }
    if about_pages {
        let package = on_a_page.map(|n| packages.package(&n.file_path));
        let uses = uses_of_components(store, is_named_for_all)?;
        lines.extend(components(store, &uses, &packages, package, starts, &named, told)?);
    }
    let part = |line| Part {
        title: String::new(),
        lines: vec![line],
    };
    Ok(lines.into_iter().map(part).collect())
}

/// The symbols that have a name of words of the request and that other files
/// use, the ones with the most words first, each with the number of its files.
fn named(
    store: &dyn GraphStore,
    request: &Request,
    starts: &[&NodeRec],
    packages: &Packages,
    about_pages: bool,
) -> Result<Vec<(NodeRec, Users)>> {
    // The words of a name as far as they count: 0 when the request lacks one.
    let said = |name: &str| {
        let words = telling(name);
        let is_said = !words.is_empty() && words.iter().all(|w| request.has(w));
        words.iter().filter(|w| is_said && !is_filler(w)).count()
    };
    let is_hook = |name: &str| request.has("hook") && is_hook(name);
    let mut names: Vec<(usize, String)> = store
        .symbol_names(&KINDS)?
        .into_iter()
        .map(|name| (said(&name), name))
        // One word is a name only for a component: `Select`, not `select`. And for a hook,
        // when the request is about one.
        .filter(|(said, name)| {
            let is_component = || name.starts_with(char::is_uppercase);
            let is_done = || words(name).iter().any(|w| request.is_done(w));
            *said > 1 || (*said == 1 && (is_hook(name) || about_pages && is_component() && !is_done()))
        })
        .collect();
    names.sort_by(|a, b| (b.0, &a.1).cmp(&(a.0, &b.1)));
    let names: Vec<String> = names.into_iter().map(|(_, name)| name).collect();
    let here: BTreeSet<&str> = starts.iter().map(|n| packages.package(&n.file_path)).collect();
    let mut out: Vec<(bool, usize, NodeRec, Users)> = Vec::new();
    for n in store.symbols_named(&names, MOST_THINGS)? {
        let words = said(&n.name);
        let is_shown = starts.iter().any(|s| s.id == n.id);
        if n.is_test
            || is_shown
            || !KINDS.contains(&n.kind.as_str())
            || is_left_out(&n.file_path)
            || (words < 2 && !is_component(&n.name, &n.file_path) && !is_hook(&n.name))
        {
            continue;
        }
        let others = |uses: Vec<(String, bool)>| -> BTreeSet<String> {
            let uses = uses
                .into_iter()
                .filter(|(file, is_test)| !is_test && *file != n.file_path);
            uses.map(|(file, _)| file).collect()
        };
        let mut users = others(store.users_of(&n.id, MOST_USES)?);
        let sure = users.len();
        if n.file_path.ends_with(NAMED_FOR_ALL) {
            users.extend(others(store.guessed_users_of(&n.id, MOST_USES)?));
        }
        // It is of the package the work is in, or used there. Who asks for a hook often starts at
        // code that only has the same words, so one of another package is told too.
        let is_near = here.is_empty()
            || here.contains(packages.package(&n.file_path))
            || users.iter().any(|file| here.contains(packages.package(file)));
        if users.len() >= SHARED_BY && (is_near || is_hook(&n.name)) {
            let users = Users {
                files: users.len(),
                sure: sure == users.len(),
            };
            out.push((is_near, words, n, users));
        }
    }
    let place = |n: &NodeRec| (n.file_path.clone(), n.start_line);
    out.sort_by_cached_key(|(is_near, words, n, users)| Reverse((*is_near, *words, users.files, Reverse(place(n)))));
    out.truncate(NAMED);
    Ok(out.into_iter().map(|(_, _, n, users)| (n, users)).collect())
}

/// Which files use what, for all components: the pairs that are certain, and those that
/// are only likely.
fn uses_of_components(store: &dyn GraphStore, is_named_for_all: bool) -> Result<BTreeMap<(String, String), bool>> {
    let sure = store.uses_of_files(&PAGES)?;
    let likely = match is_named_for_all {
        true => store.guessed_uses_of_files(&[NAMED_FOR_ALL])?,
        false => Vec::new(),
    };
    let mut uses: BTreeMap<(String, String), bool> = likely.into_iter().map(|use_| (use_, false)).collect();
    uses.extend(sure.into_iter().map(|use_| (use_, true)));
    Ok(uses)
}

/// What the templates call these components, by their ids. One that is imported everywhere
/// has the name of its file.
fn names_in_templates<'n>(
    store: &dyn GraphStore,
    components: impl Iterator<Item = (&'n NodeRec, &'n Users)>,
) -> Result<HashMap<String, String>> {
    let known_without_import = components.filter(|(_, users)| !users.sure).map(|(n, _)| n);
    crate::components::names_in_templates(store, known_without_import)
}

/// The components that the files of a package use most, wherever they are. Of a
/// project with several packages, the one with the most pages when the starting
/// points are on none.
fn components(
    store: &dyn GraphStore,
    uses: &BTreeMap<(String, String), bool>,
    packages: &Packages,
    package: Option<&str>,
    starts: &[&NodeRec],
    named: &[(NodeRec, Users)],
    told: &BTreeSet<String>,
) -> Result<Option<(String, Vec<String>)>> {
    let mut by_package: BTreeMap<&str, usize> = BTreeMap::new();
    let files: BTreeSet<&str> = uses.keys().map(|(_, file)| file.as_str()).collect();
    for file in &files {
        *by_package.entry(packages.package(file)).or_insert(0) += 1;
    }
    let largest = || by_package.iter().max_by_key(|(name, files)| (**files, Reverse(**name)));
    let Some(package) = package.or_else(|| largest().map(|(name, _)| *name)) else {
        return Ok(None);
    };
    let of_package = mark("components of", package);
    if told.contains(&of_package) {
        return Ok(None);
    }
    let mut users: HashMap<&str, Users> = HashMap::new();
    for ((id, file), sure) in uses {
        if is_in(file, package) {
            let known = users.entry(id.as_str()).or_insert(Users { files: 0, sure: true });
            known.files += 1;
            known.sure &= sure;
        }
    }
    users.retain(|_, users| users.files >= SHARED_BY);
    let ids: Vec<String> = users.keys().map(|id| id.to_string()).collect();
    let mut all: Vec<(Users, NodeRec)> = store
        .nodes(&ids)?
        .into_iter()
        .filter(|n| is_component(&n.name, &n.file_path) && !is_left_out(&n.file_path))
        .filter(|n| matches!(n.kind.as_str(), kind::FUNCTION | kind::CLASS))
        .map(|n| (users[n.id.as_str()], n))
        .collect();
    // `DialogTitle` comes along with `Dialog`.
    let names: BTreeSet<(String, String)> = all.iter().map(|(_, n)| (n.file_path.clone(), n.name.clone())).collect();
    all.retain(|(_, n)| {
        let is_part = |(file, name): &(String, String)| {
            *file == n.file_path
                && n.name
                    .strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.starts_with(char::is_uppercase))
        };
        !names.iter().any(is_part)
    });
    if all.len() < FEWEST_COMPONENTS {
        return Ok(None);
    }
    // Those the pack has with their place are not named again.
    all.retain(|(_, n)| !starts.iter().any(|s| s.id == n.id) && !named.iter().any(|(s, _)| s.id == n.id));
    all.sort_by(|a, b| (b.0.files, &a.1.name, &a.1.file_path).cmp(&(a.0.files, &b.1.name, &b.1.file_path)));
    if all.is_empty() {
        return Ok(None);
    }
    let left = all.len().saturating_sub(COMPONENTS);
    let folder = main_folder(all.iter().take(COMPONENTS).map(|(_, n)| n.file_path.as_str()));
    let listed = || all.iter().take(COMPONENTS);
    let names = names_in_templates(store, listed().map(|(users, n)| (n, users)))?;
    let each: Vec<String> = listed()
        .map(|(users, n)| format!("{} {}", names.get(&n.id).unwrap_or(&n.name), users.files))
        .collect();
    let how = match listed().all(|(users, _)| users.sure) {
        true => "use",
        false => "most likely use",
    };
    let more = if left > 0 {
        format!(", and {left} more")
    } else {
        String::new()
    };
    let place = folder.map_or(String::new(), |f| format!(". Most are in {f}"));
    let line = format!(
        "Shared components, each with the number of files that {how} it: {}{more}{place}.",
        each.join(", ")
    );
    Ok(Some((line, vec![of_package])))
}

/// The folder that holds more than half of these files.
fn main_folder<'a>(files: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
    let mut all = 0;
    for file in files {
        *folders
            .entry(file.rsplit_once('/').map_or("", |(folder, _)| folder))
            .or_insert(0) += 1;
        all += 1;
    }
    let (folder, most) = folders
        .into_iter()
        .max_by_key(|(name, n)| (*n, std::cmp::Reverse(*name)))?;
    (most * 2 > all && !folder.is_empty()).then_some(folder)
}
