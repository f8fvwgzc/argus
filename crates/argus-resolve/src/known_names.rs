//! Names that a file uses without an import: the components that an app of Vue makes
//! known everywhere (`app.component("BaseButton", BaseButton)`), and in a project of Nuxt
//! the components in `components/` and what stands in `composables/`, `utils/` and
//! `stores/`.
//!
//! The file that uses such a name says nothing about where it is from, so a link by it is
//! a guess, and there is one only when exactly one thing of the project has the name.

use crate::edges::Prov;
use crate::imports::Imports;
use crate::script_modules::{self, ScriptModules};
use crate::symbols::{is_script, one, Index, Want};
use crate::written::folder_of;
use argus_core::{fact, kind, lang, modules, store, FactSite, SymbolRec};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A project whose tools look into some of its folders and add what they find there to the
/// files that use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Project<'a> {
    pub folder: &'a str,
    /// Nuxt, whose rules are known. Another tool can be told what it looks into and how a
    /// component is called.
    pub is_nuxt: bool,
    pub finds_components: bool,
    pub finds_functions: bool,
}

/// What a folder of the repository belongs to.
#[derive(Debug, Clone, Copy)]
struct Home<'a> {
    /// The nearest folder with a `package.json`.
    package: &'a str,
    project: Option<Project<'a>>,
}

/// Which of the two programs of a project a file belongs to. They do not see the
/// functions of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    App,
    Server,
}

type Symbols<'a> = Vec<&'a SymbolRec>;

#[derive(Default)]
pub(crate) struct KnownNames<'a> {
    /// The folders with scripts in them.
    homes: HashMap<&'a str, Home<'a>>,
    /// The name of a component -> what is registered so, and by a file of which package.
    registered: HashMap<&'a str, Vec<(&'a str, &'a SymbolRec)>>,
    /// (project, name) -> the components that Nuxt calls so because of their folders.
    by_folder: HashMap<(&'a str, String), Symbols<'a>>,
    /// (project, name) -> the components whose file is called so.
    by_file: HashMap<(&'a str, &'a str), Symbols<'a>>,
    /// (project, side, name) -> what else needs no import.
    others: HashMap<(&'a str, Side, String), Symbols<'a>>,
}

impl<'a> KnownNames<'a> {
    pub fn new(ix: &Index<'a>, scripts: &ScriptModules<'a>, imports: &Imports<'a>, facts: &'a [FactSite]) -> Self {
        let mut found = KnownNames::default();
        let registered: Vec<&FactSite> = facts.iter().filter(|f| f.kind == fact::COMPONENT).collect();
        if registered.is_empty() && !scripts.has_projects() {
            return found;
        }
        for file in ix.files().filter(|f| is_script(&f.path)) {
            let folder = folder_of(&file.path);
            found.homes.entry(folder).or_insert_with(|| Home {
                package: scripts.package_around(folder).unwrap_or(""),
                project: scripts.project_around(folder),
            });
        }
        for f in registered {
            if let Some(component) = imports.registered(ix, f).filter(|s| is_component(ix, s)) {
                let package = found.homes.get(folder_of(&f.file_path)).map_or("", |home| home.package);
                found.registered.entry(&f.key).or_default().push((package, component));
            }
        }
        found.look_into_folders(ix, imports);
        found
    }

    /// Goes over the folders that the tools look into.
    fn look_into_folders(&mut self, ix: &Index<'a>, imports: &Imports<'a>) {
        for s in ix.symbols().filter(|s| !s.is_test) {
            let Some((project, path)) = self.place_of(&s.file_path) else {
                continue;
            };
            if is_component(ix, s) {
                let path = of_app(path, "components").filter(|_| project.finds_components);
                let Some(path) = path else { continue };
                self.by_file.entry((project.folder, &s.name)).or_default().push(s);
                if project.is_nuxt {
                    let name = name_by_folders(path);
                    self.by_folder.entry((project.folder, name)).or_default().push(s);
                }
            } else if project.finds_functions && is_at_the_top(ix, s) {
                let name = match imports.is_default(s) {
                    true => name_by_file(path),
                    false => s.name.clone(),
                };
                self.add(project, path, &name, s);
            }
        }
        // `export { useOrders } from "./orders/list"` in `composables/index.ts`
        for [file, alias, from, name] in imports.bound_names() {
            let Some((project, path)) = self.place_of(file) else {
                continue;
            };
            if project.finds_functions && file_name(file).starts_with("index.") && !sides_that_see(path).is_empty() {
                if let Some((s, _)) = imports.exported(ix, from, name, alias, Want::Value) {
                    self.add(project, path, alias, s);
                }
            }
        }
    }

    /// The project of a file, and its path in there.
    fn place_of<'p>(&self, file: &'p str) -> Option<(Project<'a>, &'p str)> {
        let project = self.homes.get(folder_of(file))?.project?;
        Some((project, below(file, project.folder)?))
    }

    fn add(&mut self, project: Project<'a>, path: &str, name: &str, s: &'a SymbolRec) {
        for side in sides_that_see(path) {
            let key = (project.folder, *side, name.to_string());
            self.others.entry(key).or_default().push(s);
        }
    }

    /// What `name` means in a file that neither declares nor imports it.
    pub fn find(&self, ix: &Index<'a>, file: &str, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        let home = self.homes.get(folder_of(file))?;
        let may_be_tag = name.starts_with(char::is_uppercase) && lang::is_component(ix.lang_name(file));
        let components = may_be_tag.then(|| self.components(home, name)).flatten();
        let (found, prov) = components.or_else(|| self.others(home, file, name))?;
        let each: BTreeMap<&str, &SymbolRec> = found.into_iter().map(|s| (s.id.as_str(), s)).collect();
        one(each.into_values().collect()).map(|s| (s, prov))
    }

    /// The components that a tag can mean. What the package of the file says comes first,
    /// and a name that rests on the folders before one that is only that of a file.
    fn components(&self, home: &Home<'a>, name: &str) -> Option<(Symbols<'a>, Prov)> {
        let registered = self.registered.get(name).map(Vec::as_slice).unwrap_or_default();
        let own = registered.iter().filter(|(package, _)| *package == home.package);
        let mut own: Symbols = own.map(|(_, s)| *s).collect();
        let folder = home.project.map(|project| project.folder);
        let by_folder = |name: &str| self.by_folder.get(&(folder?, name.to_string()));
        // `<LazyMediaCard>` is loaded when it is first shown.
        let known = by_folder(name).or_else(|| by_folder(name.strip_prefix("Lazy")?));
        own.extend(known.into_iter().flatten());
        if !own.is_empty() {
            return Some((own, Prov::INFERRED_HIGH));
        }
        let by_file = folder.and_then(|folder| self.by_file.get(&(folder, name)));
        let others = || registered.iter().map(|(_, s)| *s).collect();
        let found: Symbols = by_file.cloned().unwrap_or_else(others);
        (!found.is_empty()).then_some((found, Prov::INFERRED_BARE))
    }

    fn others(&self, home: &Home<'a>, file: &str, name: &str) -> Option<(Symbols<'a>, Prov)> {
        let project = home.project?;
        let side = match without_layer(below(file, project.folder)?).starts_with("server/") {
            true => Side::Server,
            false => Side::App,
        };
        let found = self.others.get(&(project.folder, side, name.to_string()))?;
        let prov = match project.is_nuxt {
            true => Prov::INFERRED_HIGH,
            false => Prov::INFERRED_BARE,
        };
        Some((found.clone(), prov))
    }
}

/// What the templates of a project of Nuxt call the components in its folders, for an answer
/// that names one or is asked for one.
pub struct NuxtNames {
    /// The folder of each project whose tools look for components, and whether it is of Nuxt.
    projects: BTreeMap<String, bool>,
}

impl NuxtNames {
    /// By what the settings files of a repository say ([`fact::MODULES`]).
    pub fn new(said: &[FactSite]) -> Self {
        let mut used: BTreeMap<&str, HashSet<&str>> = BTreeMap::new();
        for f in said {
            if f.kind == fact::MODULES && f.key == modules::USES {
                used.entry(folder_of(&f.file_path))
                    .or_default()
                    .extend(f.target.lines());
            }
        }
        let is_nuxt = |(folder, used): (&&str, &HashSet<&str>)| {
            let project = script_modules::project(folder, used)?;
            Some((folder.to_string(), project.is_nuxt))
        };
        NuxtNames {
            projects: used.iter().filter_map(is_nuxt).collect(),
        }
    }

    /// `MediaCard` for `components/media/Card.vue`. `None` for a file in no such folder.
    pub fn of(&self, path: &str) -> Option<String> {
        let mut around = script_modules::folders_from(folder_of(path));
        let (folder, is_nuxt) = around.find_map(|folder| self.projects.get_key_value(folder))?;
        let path = of_app(below(path, folder)?, "components").filter(|_| *is_nuxt)?;
        Some(name_by_folders(path))
    }
}

/// Whether a symbol is the component that its file is.
fn is_component(ix: &Index, s: &SymbolRec) -> bool {
    ix.store(s) == Some(store::COMPONENT)
}

/// Whether a symbol is a value that another file could import by its name.
fn is_at_the_top(ix: &Index, s: &SymbolRec) -> bool {
    let is_value = matches!(
        s.kind.as_str(),
        kind::CLASS | kind::CONSTANT | kind::ENUM | kind::FUNCTION
    );
    let around = s.qualified_name.rsplit_once('.').map(|(around, _)| around);
    is_value && around == ix.module_of(&s.file_path).map(|m| m.qualified_name.as_str())
}

/// The rest of a path in a folder.
fn below<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    match folder {
        "" => Some(path),
        _ => path.strip_prefix(folder)?.strip_prefix('/'),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A layer of Nuxt is built like a project: `layers/shop/components/Card.vue`.
fn without_layer(path: &str) -> &str {
    let inside = path.strip_prefix("layers/").and_then(|rest| rest.split_once('/'));
    inside.map_or(path, |(_, rest)| rest)
}

/// The rest of a path in a folder of the app: `media/Card.vue` for
/// `components/media/Card.vue`, for `app/components/media/Card.vue` and in a layer.
fn of_app<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    let path = without_layer(path);
    let root = ["app/", "src/"].iter().find_map(|root| path.strip_prefix(root));
    below(root.unwrap_or(path), folder)
}

/// Whose files need no import for what stands at the top of a file of a project.
fn sides_that_see(path: &str) -> &'static [Side] {
    // Only the files in the folder itself and the `index` of one in it.
    let is_looked_at = |rest: &str| match rest.split_once('/') {
        Some((_, file)) => file.starts_with("index."),
        None => true,
    };
    let mut of_the_app = ["composables", "stores", "utils"].iter();
    if of_the_app.any(|folder| of_app(path, folder).is_some_and(is_looked_at)) {
        return &[Side::App];
    }
    let path = without_layer(path);
    if path.strip_prefix("shared/utils/").is_some_and(is_looked_at) {
        return &[Side::App, Side::Server];
    }
    match path.starts_with("server/utils/") {
        true => &[Side::Server],
        false => &[],
    }
}

/// The name of what a file exports as its default: `useOrders` for `use-orders.ts` and for
/// `useOrders/index.ts`.
fn name_by_file(path: &str) -> String {
    let stem = |path: &str| file_name(path).split('.').next().unwrap_or_default().to_string();
    let name = match stem(path) {
        name if name == "index" => stem(folder_of(path)),
        name => name,
    };
    if !name.contains(['-', '_']) {
        return name;
    }
    let mut letters = words(&name).into_iter().map(with_capital).collect::<String>();
    letters.get_mut(..1).map(str::make_ascii_lowercase);
    letters
}

/// The name that Nuxt gives a component below `components/`: `MediaCard` for
/// `media/Card.vue`, and `BaseButton` for `base/BaseButton.vue`, because words that repeat
/// are written once.
fn name_by_folders(path: &str) -> String {
    // What is in these two is known by the path in them.
    let mut of_all = ["global/", "islands/"].iter();
    let path = of_all.find_map(|folder| path.strip_prefix(folder)).unwrap_or(path);
    let folders = words(folder_of(path));
    let file = match file_name(path).split('.').next().unwrap_or_default() {
        name if name.eq_ignore_ascii_case("index") => Vec::new(),
        name => words(name),
    };
    let is_same = |(a, b): (&&str, &&str)| a.eq_ignore_ascii_case(b);
    let starts_file = |from: &usize| {
        let end = &folders[*from..];
        end.len() <= file.len() && end.iter().zip(&file).all(is_same)
    };
    let mut kept = (0..folders.len()).find(starts_file).unwrap_or(folders.len());
    // `item/item/Item.vue` is `Item`.
    while kept > 0 && kept < folders.len() && file.len() == 1 && is_same((&folders[kept - 1], &file[0])) {
        kept -= 1;
    }
    folders[..kept].iter().chain(&file).copied().map(with_capital).collect()
}

fn with_capital(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// `order-list/OrderCard` as `order`, `list`, `Order`, `Card`.
fn words(written: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for part in written.split(['-', '_', '/', '.']).filter(|part| !part.is_empty()) {
        let letters: Vec<(usize, char)> = part.char_indices().collect();
        let is_lower = |i: usize| letters.get(i).is_some_and(|(_, c)| c.is_lowercase());
        let mut start = 0;
        for (i, (at, letter)) in letters.iter().enumerate().skip(1) {
            if letter.is_uppercase() && (is_lower(i - 1) || is_lower(i + 1)) {
                found.push(&part[start..*at]);
                start = *at;
            }
        }
        found.push(&part[start..]);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nuxt_calls_a_component_like_its_folders_and_its_file() {
        for (path, name) in [
            ("Card.vue", "Card"),
            ("media/Card.vue", "MediaCard"),
            ("media/player/ControlBar.vue", "MediaPlayerControlBar"),
            ("base/BaseButton.vue", "BaseButton"),
            ("base/form/BaseFormField.vue", "BaseFormField"),
            ("base/form/FormField.vue", "BaseFormField"),
            ("order-list/OrderListRow.vue", "OrderListRow"),
            ("order-list/order-list-row.vue", "OrderListRow"),
            ("order-list/index.vue", "OrderList"),
            ("item/item/Item.vue", "Item"),
            ("media/Chart.client.vue", "MediaChart"),
            ("global/Notice.vue", "Notice"),
            ("svg/XMLIcon.vue", "SvgXMLIcon"),
            ("Chart3D.vue", "Chart3D"),
        ] {
            assert_eq!(name_by_folders(path), name, "{path}");
        }
    }

    #[test]
    fn a_name_by_folders_is_told_for_the_projects_of_nuxt_alone() {
        let uses = |package: &str, libraries: &str| FactSite {
            kind: fact::MODULES.to_string(),
            key: modules::USES.to_string(),
            target: libraries.to_string(),
            file_path: package.to_string(),
            ..FactSite::default()
        };
        let names = NuxtNames::new(&[
            uses("package.json", "eslint"),
            uses("web/package.json", "nuxt\nvue"),
            uses("admin/package.json", "vue"),
            uses("web/tools/package.json", "unplugin-vue-components"),
        ]);
        let of = |path| names.of(path);
        assert_eq!(of("web/components/media/Card.vue").as_deref(), Some("MediaCard"));
        assert_eq!(of("web/app/components/Card.vue").as_deref(), Some("Card"));
        assert_eq!(of("web/pages/media/Card.vue"), None);
        assert_eq!(of("admin/components/media/Card.vue"), None);
        assert_eq!(of("web/tools/components/media/Card.vue"), None);
    }

    #[test]
    fn a_default_export_is_called_like_its_file() {
        for (path, name) in [
            ("composables/useOrders.ts", "useOrders"),
            ("composables/use-orders.ts", "useOrders"),
            ("composables/useOrders/index.ts", "useOrders"),
            ("utils/to_money.js", "toMoney"),
        ] {
            assert_eq!(name_by_file(path), name, "{path}");
        }
    }

    #[test]
    fn only_some_files_of_nuxt_are_known_without_an_import() {
        use Side::{App, Server};
        let sides: [(&str, &[Side]); 11] = [
            ("composables/useOrders.ts", &[App]),
            ("app/composables/useOrders.ts", &[App]),
            ("src/utils/orders/index.ts", &[App]),
            ("layers/shop/stores/cart.ts", &[App]),
            ("composables/orders/useOrders.ts", &[]),
            ("shared/utils/money.ts", &[App, Server]),
            ("server/utils/db/client.ts", &[Server]),
            ("server/api/orders.ts", &[]),
            ("lib/utils/money.ts", &[]),
            ("utils.ts", &[]),
            ("components/utils/Card.vue", &[]),
        ];
        for (path, seen_by) in sides {
            assert_eq!(sides_that_see(path), seen_by, "{path}");
        }
    }
}
