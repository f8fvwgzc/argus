//! Finding a class by its name, as written in another class or in a reference.

use super::order::folder_of;
use super::replay::{column_at, key_at};
use crate::symbols::family;
use argus_core::schema::{ColumnDef, Key, SchemaOp, SchemaSite, TableDef};
use argus_core::FileRec;
use std::collections::{HashMap, HashSet};

/// More things than this that are equally near are not kept: they are "too
/// many" for every question asked here.
pub(super) const MOST_TIED: usize = 16;

/// Things with names, found by how near they are to a file: in the same file,
/// then in its folder, then in the folder around that with the fewest folders
/// between. A lookup walks up the folders of the file and never over the things.
pub(super) struct Nearest<'a, T> {
    by_name: HashMap<String, HashMap<&'a str, Tied<T>>>,
}

struct Tied<T> {
    below: usize,
    things: Vec<T>,
}

/// What is nearest: how many folders it shares with the file that asks, how
/// many lie between, and the things themselves.
pub(super) struct Hit<'n, T> {
    shared: usize,
    below: usize,
    pub things: &'n [T],
}

impl<T> Hit<'_, T> {
    pub fn is_nearer_than<U>(&self, other: &Hit<U>) -> bool {
        (self.shared, std::cmp::Reverse(self.below)) > (other.shared, std::cmp::Reverse(other.below))
    }
}

/// A path, its folder, and so on up to "": each with its number of parts.
fn upwards(path: &str) -> impl Iterator<Item = (&str, usize)> {
    let parts = if path.is_empty() { 0 } else { path.split('/').count() };
    let mut next = Some((path, parts));
    std::iter::from_fn(move || {
        let (current, parts) = next?;
        next = (!current.is_empty()).then(|| (folder_of(current), parts - 1));
        Some((current, parts))
    })
}

impl<'a, T: PartialEq> Nearest<'a, T> {
    pub fn new() -> Nearest<'a, T> {
        Nearest {
            by_name: HashMap::new(),
        }
    }

    pub fn add(&mut self, name: &str, path: &'a str, thing: T)
    where
        T: Clone,
    {
        let places = match self.by_name.get_mut(name) {
            Some(places) => places,
            None => self.by_name.entry(name.to_string()).or_default(),
        };
        for (below, (above, _)) in upwards(path).enumerate() {
            let tied = places.entry(above).or_insert(Tied {
                below,
                things: Vec::new(),
            });
            if below < tied.below {
                tied.below = below;
                tied.things.clear();
            }
            if below == tied.below && tied.things.len() <= MOST_TIED && !tied.things.contains(&thing) {
                tied.things.push(thing.clone());
            }
        }
    }

    pub fn find(&self, name: &str, path: &str) -> Option<Hit<'_, T>> {
        let places = self.by_name.get(name)?;
        upwards(path).find_map(|(above, shared)| {
            let tied = places.get(above)?;
            Some(Hit {
                shared,
                below: tied.below,
                things: &tied.things,
            })
        })
    }
}

/// Splits a class as it is written into the last part of what stands in front
/// of it and its own name, without type arguments: `shop.orders.Order`,
/// `Base<Long>`, `crate::models::Order`, `*User`.
pub(super) fn class_name(written: &str) -> (Option<&str>, &str) {
    let written = written.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_');
    let end = written
        .find(|c: char| matches!(c, '<' | '[' | '(' | '?' | '!') || c.is_whitespace())
        .unwrap_or(written.len());
    let mut parts = written[..end].rsplit(['.', ':', '\\', '/']).filter(|p| !p.is_empty());
    let name = parts.next().unwrap_or("");
    let package = parts
        .next()
        .filter(|p| !matches!(*p, "self" | "crate" | "super" | "this"));
    (package, name)
}

/// The classes of one kind, by the language family and the name.
pub(super) struct Named<'a, T> {
    near: Nearest<'a, T>,
    /// `package.Name` for every package somebody writes in front of a class.
    pub wanted: &'a HashSet<String>,
}

/// What a class name stands for.
pub(super) enum Meant<T> {
    One(T),
    /// Several fit equally, or one of that name is there but not in the package
    /// that is written.
    Open,
    Nothing,
}

fn scoped(family: &str, name: &str) -> String {
    format!("{family} {name}")
}

impl<'a, T: PartialEq + Clone> Named<'a, T> {
    pub fn new(wanted: &'a HashSet<String>) -> Named<'a, T> {
        Named {
            near: Nearest::new(),
            wanted,
        }
    }

    /// `type_name` as the file at `path` declares it.
    pub fn add(&mut self, family: &str, type_name: &'a str, path: &'a str, thing: T) {
        let (package, name) = class_name(type_name);
        if name.is_empty() {
            return;
        }
        self.near.add(&scoped(family, name), path, thing.clone());
        let mut packages: Vec<String> = path.split(['/', '.']).map(str::to_lowercase).collect();
        packages.pop();
        packages.extend(package.map(str::to_lowercase));
        packages.sort();
        packages.dedup();
        for package in packages {
            let full = format!("{package}.{name}");
            if self.wanted.contains(&full) {
                self.near.add(&scoped(family, &full), path, thing.clone());
            }
        }
    }

    /// The nearest classes `written` can mean in the file at `path`, and
    /// whether the package written in front of it fits.
    pub fn find(&self, family: &str, written: &str, path: &str) -> Option<(Hit<'_, T>, bool)> {
        let (package, name) = class_name(written);
        if let Some(package) = package {
            let full = wanted_name(package, name);
            if let Some(hit) = self.near.find(&scoped(family, &full), path) {
                return Some((hit, true));
            }
        }
        let hit = self.near.find(&scoped(family, name), path)?;
        Some((hit, package.is_none()))
    }

    pub fn meant(&self, family: &str, written: &str, path: &str) -> Meant<T> {
        match self.find(family, written, path) {
            None => Meant::Nothing,
            Some((hit, true)) if hit.things.len() == 1 => Meant::One(hit.things[0].clone()),
            Some(_) => Meant::Open,
        }
    }
}

/// `package.Name`, as [`Named`] keeps it.
pub(super) fn wanted_name(package: &str, name: &str) -> String {
    format!("{}.{name}", package.to_lowercase())
}

/// The language family of each file, so that a class of Java is not looked for
/// in Python.
pub(super) struct Families<'a> {
    by_path: HashMap<&'a str, &'a str>,
}

impl<'a> Families<'a> {
    pub fn new(files: &'a [FileRec]) -> Families<'a> {
        // The smallest counts when a path is there twice, in any order.
        let mut by_path: HashMap<&str, &str> = HashMap::new();
        for f in files {
            let own = family(f);
            by_path
                .entry(&f.path)
                .and_modify(|known| *known = own.min(*known))
                .or_insert(own);
        }
        Families { by_path }
    }

    pub fn of(&self, path: &str) -> &'a str {
        self.by_path.get(path).copied().unwrap_or("")
    }
}

/// The columns and keys a table class takes from the classes it names, each
/// with the file it is written in.
#[derive(Default)]
pub(super) struct Included {
    pub columns: Vec<ColumnDef>,
    pub keys: Vec<Key>,
    /// False when one of the classes could not be told, or is not certain itself.
    pub open: bool,
}

/// What tells one class from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ClassId<'a> {
    /// The place among the sites of the one that declares it.
    Declared(usize),
    /// Its language family and its name, when nothing says which class of that
    /// name is meant.
    Called(&'a str, &'a str),
}

/// What the type of a field is.
pub(super) enum FieldType {
    Plain,
    /// A class with a table of its own: the field is the way to its row.
    Table,
    /// Another class of the repository.
    Class,
}

/// The classes of a repository that give columns or are tables.
pub(super) struct Classes<'a> {
    pub families: Families<'a>,
    mixins: Named<'a, usize>,
    tables: Named<'a, usize>,
    /// Both, without what only speaks about a class of another place.
    declared: Named<'a, usize>,
    sites: &'a [&'a SchemaSite],
}

/// True for a table that is configured apart from its class: it names that
/// class among the ones it has its columns from.
pub(super) fn is_about_another(def: &TableDef) -> bool {
    let own = class_name(&def.type_name).1;
    !own.is_empty() && def.includes.iter().any(|i| class_name(i).1 == own)
}

impl<'a> Classes<'a> {
    pub fn new(files: &'a [FileRec], sites: &'a [&'a SchemaSite], wanted: &'a HashSet<String>) -> Classes<'a> {
        let families = Families::new(files);
        let mut classes = Classes {
            families,
            mixins: Named::new(wanted),
            tables: Named::new(wanted),
            declared: Named::new(wanted),
            sites,
        };
        for (i, site) in sites.iter().enumerate() {
            let path = site.file_path.as_str();
            let family = classes.families.of(path);
            match &site.op {
                SchemaOp::Mixin { type_name, .. } => {
                    classes.mixins.add(family, type_name, path, i);
                    classes.declared.add(family, type_name, path, i);
                }
                SchemaOp::CreateTable(def) => {
                    classes.tables.add(family, &def.type_name, path, i);
                    if !is_about_another(def) {
                        classes.declared.add(family, &def.type_name, path, i);
                    }
                }
                _ => {}
            }
        }
        classes
    }

    /// The class the table at place `i` of the sites is about.
    pub fn class_of(&self, i: usize, def: &'a TableDef) -> ClassId<'a> {
        if !is_about_another(def) {
            return ClassId::Declared(i);
        }
        let path = self.sites[i].file_path.as_str();
        let family = self.families.of(path);
        match self.declared.meant(family, &def.type_name, path) {
            Meant::One(declared) => ClassId::Declared(declared),
            _ => ClassId::Called(family, class_name(&def.type_name).1),
        }
    }

    /// What the type of a field written in the file at `path` is.
    pub fn field_type(&self, data_type: &str, path: &str) -> FieldType {
        let family = self.families.of(path);
        if self.tables.find(family, data_type, path).is_some() {
            FieldType::Table
        } else if self.mixins.find(family, data_type, path).is_some() {
            FieldType::Class
        } else {
            FieldType::Plain
        }
    }

    /// Everything the classes in `names`, written in the file at `path`, give,
    /// through all the classes they name in turn. The farthest comes first, and
    /// of two columns of one name the nearer counts. `own` is the class that
    /// names them: one configured in another file than it is written in names
    /// itself.
    pub fn included(&self, own: &str, names: &'a [String], path: &'a str) -> Included {
        let mut found = Included::default();
        let mut mixins: Vec<&SchemaSite> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        // A stack of its own: a chain of classes can be longer than that of calls.
        let mut open: Vec<(&str, &str)> = names.iter().rev().map(|n| (n.as_str(), path)).collect();
        while let Some((name, path)) = open.pop() {
            let family = self.families.of(path);
            let table = match class_name(name).1 == class_name(own).1 {
                true => None,
                false => self.tables.find(family, name, path),
            };
            let Some((hit, fits)) = self.mixins.find(family, name, path) else {
                // A table class gives its columns or not, by rules of its framework.
                found.open |= table.is_some();
                continue;
            };
            let hidden = table.is_some_and(|(t, _)| t.is_nearer_than(&hit));
            let ([only], true, false) = (hit.things, fits, hidden) else {
                found.open = true;
                continue;
            };
            let site = self.sites[*only];
            if !seen.insert(*only) {
                continue;
            }
            found.open |= !site.certain;
            mixins.push(site);
            if let SchemaOp::Mixin { includes, .. } = &site.op {
                open.extend(includes.iter().rev().map(|n| (n.as_str(), site.file_path.as_str())));
            }
        }
        let mut columns = ColumnList::default();
        for site in mixins.into_iter().rev() {
            if let SchemaOp::Mixin {
                columns: given, keys, ..
            } = &site.op
            {
                columns.extend(given.iter().map(|c| column_at(site, c)));
                found.keys.extend(keys.iter().map(|k| key_at(site, k)));
            }
        }
        found.columns = columns.list;
        found
    }
}

/// Columns in the order they came; a later one takes the place of an earlier
/// one of its name.
#[derive(Default)]
pub(super) struct ColumnList {
    pub list: Vec<ColumnDef>,
    by_name: HashMap<String, usize>,
}

impl ColumnList {
    pub fn extend(&mut self, columns: impl IntoIterator<Item = ColumnDef>) {
        for c in columns {
            match self.by_name.get(&c.name.to_lowercase()) {
                Some(&at) => self.list[at] = c,
                None => {
                    self.by_name.insert(c.name.to_lowercase(), self.list.len());
                    self.list.push(c);
                }
            }
        }
    }

    /// Adds the ones whose name is new. Returns whether there was one.
    pub fn fill(&mut self, columns: impl IntoIterator<Item = ColumnDef>) -> bool {
        let before = self.list.len();
        for c in columns {
            if !self.by_name.contains_key(&c.name.to_lowercase()) {
                self.extend([c]);
            }
        }
        self.list.len() > before
    }
}
