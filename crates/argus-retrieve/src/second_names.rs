//! Things under another name than their own: `Button` of `export { BaseButton as Button }`,
//! `Card` of `export const Card = BaseCard`, `Config` of `Config = Provider`, `open_store` of
//! `use store::open as open_store`. No symbol is called so, and the links lead to the thing
//! itself. Who asks for such a name is answered about the thing, and is told that it is one.
//!
//! A name is followed from file to file as its imports say. Where that does not lead to a
//! thing of the repository, nothing is said: `Button as LibButton` from a library is not the
//! `Button` that stands here.

use crate::members::hit;
use crate::names::{clean_target, display_name, local_name};
use anyhow::Result;
use argus_core::{at_top, fact, file_id, kind, Direction, EdgeType, Hit, ImportSite, NodeRec};
use argus_store::GraphStore;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};

/// From how many places a name is followed to what it stands for.
const MOST_PLACES: usize = 40;

/// How many files, one behind the other, can hand a thing on.
const MOST_STEPS: usize = 4;

/// How many files are read for one question. Behind that nothing is said.
const MOST_READ: usize = 1_000;

/// The name of what a file of TypeScript or JavaScript hands out without one.
const DEFAULT: &str = "default";

/// The uses of a thing by the code of a file.
const USES: [EdgeType; 4] = [
    EdgeType::Calls,
    EdgeType::References,
    EdgeType::Inherits,
    EdgeType::Implements,
];

/// A thing, and where it gets the name that was asked for.
#[derive(Debug, Clone)]
pub(crate) struct SecondName {
    pub node: NodeRec,
    /// `src/ui/button.tsx:6`, or the file alone where the line is not known.
    pub places: Vec<String>,
}

/// The second names of a graph. They are read once, and only when a name is asked for that
/// nothing has.
#[derive(Default)]
pub(crate) struct SecondNames {
    read: OnceCell<Known>,
}

struct Known {
    /// Names that a file gives something in it, or something that it has imported.
    given: Vec<Given>,
    /// Names that an import gives something.
    imported: Vec<ImportSite>,
    /// The file and the id of what each file hands out as its default.
    defaults: Vec<(String, String)>,
    /// What a file hands out under a name, with so many steps left. Many places import one thing
    /// from the same index file, and index files hand out each other.
    handed: RefCell<HashMap<(String, String, usize), Vec<NodeRec>>>,
    /// The files that each file imports.
    links: RefCell<HashMap<String, Vec<String>>>,
}

struct Given {
    name: String,
    file: String,
    /// The thing as the file writes it: `BaseButton`, `policy.Mode`.
    written: String,
    line: i64,
}

impl Known {
    fn read(store: &dyn GraphStore) -> Result<Known> {
        let is_another = |detail: &str| matches!(detail, at_top::HANDED_OUT | at_top::ALSO);
        let facts = store.facts_of_kind(fact::AT_TOP)?.into_iter();
        let given = facts.filter(|f| is_another(&f.detail)).map(|f| Given {
            name: f.key,
            file: f.file_path,
            written: f.target,
            line: f.line,
        });
        let defaults = store.facts_of_kind(fact::DEFAULT_EXPORT)?.into_iter();
        Ok(Known {
            given: given.collect(),
            imported: store.renamed_imports()?,
            defaults: defaults.map(|f| (f.file_path, f.symbol_id)).collect(),
            handed: RefCell::default(),
            links: RefCell::default(),
        })
    }

    /// What `written` is in the code of `file`: `BaseButton`, `policy.Mode`.
    fn meant(&self, store: &dyn GraphStore, file: &str, written: &str, steps: usize) -> Result<Vec<NodeRec>> {
        let own = in_file(store, file, written)?;
        if !own.is_empty() || steps == 0 {
            return Ok(own);
        }
        let (first, rest) = match written.split_once('.') {
            Some((first, rest)) => (first, Some(rest)),
            None => (written, None),
        };
        let imports = store.imports_of(&[file.to_string()])?;
        let named: Vec<&ImportSite> = imports.iter().filter(|i| name_in_file(i) == first).collect();
        if named.is_empty() {
            // `export * from "./button"`, `from .base import *`
            let mut found = Vec::new();
            for all in imports.iter().filter(|i| i.name == "*") {
                for there in self.files_meant(store, all)? {
                    found.extend(self.handed_out(store, &there, written, steps - 1)?);
                }
            }
            return Ok(found);
        }
        let mut found = Vec::new();
        for import in named {
            found.extend(self.behind(store, import, rest, steps - 1)?);
        }
        Ok(found)
    }

    /// What another file gets that takes `name` from `file`.
    fn handed_out(&self, store: &dyn GraphStore, file: &str, name: &str, steps: usize) -> Result<Vec<NodeRec>> {
        let key = (file.to_string(), name.to_string(), steps);
        let known = self.handed.borrow().get(&key).cloned();
        if let Some(found) = known {
            return Ok(found);
        }
        if self.handed.borrow().len() >= MOST_READ {
            return Ok(Vec::new());
        }
        let found = self.found_in(store, file, name, steps)?;
        self.handed.borrow_mut().insert(key, found.clone());
        Ok(found)
    }

    fn found_in(&self, store: &dyn GraphStore, file: &str, name: &str, steps: usize) -> Result<Vec<NodeRec>> {
        if let Some(other) = self.given.iter().find(|g| g.file == file && g.name == name) {
            return self.meant(store, file, &other.written, steps);
        }
        if name == DEFAULT {
            let defaults = self.defaults.iter().filter(|(of, _)| of == file);
            let ids: Vec<String> = defaults.map(|(_, id)| id.clone()).collect();
            if !ids.is_empty() {
                return store.nodes(&ids);
            }
        }
        self.meant(store, file, name, steps)
    }

    /// The files that the module of an import can be, among those that its file imports.
    fn files_meant(&self, store: &dyn GraphStore, import: &ImportSite) -> Result<Vec<String>> {
        if let Some(files) = self.links.borrow().get(&import.file_path) {
            return Ok(meant_by(import, files));
        }
        let files = imported_by(store, &import.file_path)?;
        let meant = meant_by(import, &files);
        self.links.borrow_mut().insert(import.file_path.clone(), files);
        Ok(meant)
    }

    /// What an import brings in, or `part` of that.
    fn behind(
        &self,
        store: &dyn GraphStore,
        import: &ImportSite,
        part: Option<&str>,
        steps: usize,
    ) -> Result<Vec<NodeRec>> {
        let mut found = Vec::new();
        for file in self.files_meant(store, import)? {
            // `from shop import base`: the module, and not something in it.
            if stem(&file).rsplit('/').next() == Some(&import.name) {
                found.extend(match part {
                    Some(part) => self.handed_out(store, &file, part, steps)?,
                    None => store.nodes(&[file_id(&file)])?,
                });
            }
            let name = match part {
                Some(part) => format!("{}.{part}", import.name),
                None => import.name.clone(),
            };
            found.extend(self.handed_out(store, &file, &name, steps)?);
        }
        if found.is_empty() && part.is_none() {
            found = used_by(store, import)?;
        }
        Ok(found)
    }
}

impl SecondNames {
    /// The things that some file calls `name`, each once.
    pub fn called(&self, store: &dyn GraphStore, name: &str) -> Result<Vec<SecondName>> {
        if !is_name(name) || name == DEFAULT {
            return Ok(Vec::new());
        }
        let known = match self.read.get() {
            Some(known) => known,
            None => {
                let read = Known::read(store)?;
                self.read.get_or_init(|| read)
            }
        };
        let mut found: Vec<SecondName> = Vec::new();
        let mut keep = |nodes: Vec<NodeRec>, place: String| {
            for node in nodes {
                match found.iter_mut().find(|s| s.node.id == node.id) {
                    Some(same) if !same.places.contains(&place) => same.places.push(place.clone()),
                    Some(_) => {}
                    None => found.push(SecondName {
                        node,
                        places: vec![place.clone()],
                    }),
                }
            }
        };
        for given in known.given.iter().filter(|g| g.name == name).take(MOST_PLACES) {
            let nodes = known.meant(store, &given.file, &given.written, MOST_STEPS)?;
            keep(nodes, format!("{}:{}", given.file, given.line));
        }
        let imported = known.imported.iter().filter(|i| name_in_file(i) == name);
        for import in imported.take(MOST_PLACES) {
            keep(known.behind(store, import, None, MOST_STEPS)?, import.file_path.clone());
        }
        Ok(found)
    }
}

/// [`SecondNames::called`] for one name: the things alone.
pub(crate) fn called(store: &dyn GraphStore, name: &str) -> Result<Vec<NodeRec>> {
    let found = SecondNames::default().called(store, name)?;
    Ok(found.into_iter().map(|s| s.node).collect())
}

/// The things that some file calls `name`, for a search, with a sentence that says so.
pub fn called_otherwise(store: &dyn GraphStore, name: &str) -> Result<Option<(String, Vec<Hit>)>> {
    let found = SecondNames::default().called(store, name)?;
    let said = told(name, &found);
    let hits: Vec<Hit> = found.into_iter().map(|s| hit(s.node)).collect();
    Ok((!hits.is_empty()).then_some((said, hits)))
}

/// What to say when `nodes` were found for `raw` and it is only another name of them:
/// "`Button` is another name of `BaseButton` (src/ui/button.tsx:6)."
pub fn second_name(store: &dyn GraphStore, raw: &str, nodes: &[NodeRec]) -> Result<Option<String>> {
    let name = clean_target(raw).text;
    if nodes.is_empty() || !is_name(&name) || nodes.iter().any(|n| n.name == name || n.id == name) {
        return Ok(None);
    }
    let mut found = SecondNames::default().called(store, &name)?;
    found.retain(|s| nodes.iter().any(|n| n.id == s.node.id));
    Ok((!found.is_empty()).then(|| told(&name, &found)))
}

pub(crate) fn told(name: &str, found: &[SecondName]) -> String {
    let of: Vec<String> = found
        .iter()
        .map(|s| {
            let more = match s.places.len() - 1 {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            format!("`{}` ({}{more})", display_name(&s.node), s.places[0])
        })
        .collect();
    format!("`{name}` is another name of {}.", of.join(" and of "))
}

/// One word of code, which can be the name of something.
fn is_name(text: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    text.chars().all(is_part) && text.starts_with(|c: char| !c.is_numeric()) && text != "_"
}

/// The name that an import gives in its file: `open` of `pub open` and `tests::open` in Rust.
fn name_in_file(import: &ImportSite) -> &str {
    import.alias.rsplit([' ', ':']).next().unwrap_or_default()
}

/// The things of a file that are called so in it.
fn in_file(store: &dyn GraphStore, file: &str, name: &str) -> Result<Vec<NodeRec>> {
    let mut own = store.symbols_of_file(file)?;
    own.retain(|n| !matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT | kind::SECTION) && local_name(n) == name);
    Ok(own)
}

/// The files that a file imports.
fn imported_by(store: &dyn GraphStore, file: &str) -> Result<Vec<String>> {
    let links = store.edges(&[file_id(file)], &[EdgeType::Imports], Direction::Out)?;
    let to: BTreeSet<String> = links.into_iter().map(|e| e.to).collect();
    let nodes = store.nodes(&to.into_iter().collect::<Vec<_>>())?;
    let files: BTreeSet<String> = nodes.into_iter().map(|n| n.file_path).collect();
    Ok(files.into_iter().collect())
}

/// Those of the files that a file imports which the module of an import can be.
fn meant_by(import: &ImportSite, files: &[String]) -> Vec<String> {
    let mut files: Vec<String> = files
        .iter()
        .filter(|file| can_be(&import.module, file))
        .cloned()
        .collect();
    let is_it =
        |file: &String| last_word(&import.module).is_none_or(|last| stem(file).rsplit('/').next() == Some(last));
    if files.iter().any(is_it) {
        files.retain(is_it);
    }
    files
}

/// The thing that an import brings in, where no link leads from file to file (Rust, C#): what
/// the code of the file uses of that name, from a place that the import can mean.
fn used_by(store: &dyn GraphStore, import: &ImportSite) -> Result<Vec<NodeRec>> {
    let ids: Vec<String> = store.find(&import.name)?.into_iter().map(|h| h.id).collect();
    let mut there = store.nodes(&ids)?;
    let is_of_this_crate = ["crate", "self", "super"].contains(&import.module.split(':').next().unwrap_or_default());
    there.retain(|n| {
        n.kind != kind::MODULE
            && local_name(n).rsplit('.').next() == Some(&import.name)
            && (is_of_this_crate || can_be(&import.module, &n.file_path))
    });
    if there.is_empty() {
        return Ok(there);
    }
    let own: Vec<String> = store
        .symbols_of_file(&import.file_path)?
        .into_iter()
        .map(|n| n.id)
        .collect();
    let used = store.edges(&own, &USES, Direction::Out)?;
    let used: HashSet<String> = used.into_iter().map(|e| e.to).collect();
    there.retain(|n| used.contains(&n.id));
    Ok(there)
}

/// The path of a file without its ending, and without the name that stands for its folder.
fn stem(file: &str) -> &str {
    let name = file.rfind('/').map_or(0, |at| at + 1);
    let stem = file
        .rfind('.')
        .filter(|dot| *dot > name)
        .map_or(file, |dot| &file[..dot]);
    let of_folder = ["/index", "/__init__", "/mod", "/lib"];
    of_folder.iter().find_map(|end| stem.strip_suffix(end)).unwrap_or(stem)
}

/// The last word of a module as an import writes it: `ui` of `./ui`, `@/shared/ui`,
/// `./ui.js`, `shop.ui` and `shop::ui`. `None` for the folder of the file itself: `.`, `crate`.
fn last_word(module: &str) -> Option<&str> {
    const ENDINGS: [&str; 9] = [
        ".js", ".ts", ".jsx", ".tsx", ".mjs", ".cjs", ".vue", ".svelte", ".astro",
    ];
    let module = module.trim_end_matches('/');
    let last = match module.rsplit_once('/') {
        Some((_, name)) => ENDINGS.iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name),
        None => module.rsplit(['.', ':']).next().unwrap_or_default(),
    };
    let last = last.trim_start_matches(['@', '$', '~', '#']);
    (!matches!(last, "" | "." | ".." | "crate" | "self" | "super")).then_some(last)
}

/// Whether an import of `module` can lead to the file: its last word is the name of the file
/// or of a folder above it. `@shop/ui` is `packages/ui/src/index.ts`, and the crate `shop_ui`
/// is in the folder `shop-ui`.
fn can_be(module: &str, file: &str) -> bool {
    let Some(last) = last_word(module) else { return true };
    let is_last = |word: &str| word == last || word.replace('-', "_") == last;
    stem(file).split('/').any(is_last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_can_be_the_files_that_have_its_last_word_in_their_path() {
        for (module, file) in [
            ("./ui", "src/ui/index.ts"),
            ("./ui.js", "src/ui.ts"),
            ("../core/types.gen", "src/core/types.gen.ts"),
            ("@/shared/ui", "web/src/shared/ui.tsx"),
            ("@shop/ui", "packages/ui/src/index.ts"),
            ("$lib", "src/lib/index.ts"),
            ("shop.store", "shop/store/__init__.py"),
            (".", "shop/base.py"),
            ("..", "shop/base.py"),
            ("../", "shop/base.ts"),
            ("crate", "shop/src/files.rs"),
            ("omnigraph_api_types", "crates/omnigraph-api-types/src/lib.rs"),
            ("shop::files", "shop/src/files.rs"),
        ] {
            assert!(can_be(module, file), "{module} {file}");
        }
        for (module, file) in [
            ("antd", "src/ui/button.tsx"),
            ("@radix-ui/react-dialog", "src/ui/dialog.tsx"),
            ("./ui", "src/pages/till.tsx"),
            ("node:path", "src/paths.ts"),
            ("datafusion::common", "src/query/plan.rs"),
        ] {
            assert!(!can_be(module, file), "{module} {file}");
        }
    }
}
