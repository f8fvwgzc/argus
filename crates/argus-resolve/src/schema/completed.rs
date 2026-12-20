//! The names of tables that only a tool wrote down whole.
//!
//! A tool that makes the migrations from the classes can keep a file beside them
//! that says which table every class has in the end (the model snapshot of Entity
//! Framework). The code itself often says less: `ToTable("orders")` in one file
//! while the schema of all tables is set in another, or no name at all, so that
//! one is made from the name of a property. Such a class would look for a table
//! that the migrations do not have, and stand in a database of its own.

use super::classes::{class_name, is_about_another, Families};
use super::models::table_of;
use super::order::folder_of;
use crate::shared::{owners, SHARED};
use argus_core::schema::{compared, last_part, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{kind, FileRec, SymbolRec};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// The class and table of a site that says no more than that they belong
/// together: the table has its columns from the class, and the site none.
fn pair(site: &SchemaSite) -> Option<(&str, &str)> {
    let SchemaOp::CreateTable(def) = &site.op else {
        return None;
    };
    let is_pair =
        site.source == SchemaSource::Snapshot && is_about_another(def) && def.columns.is_empty() && def.keys.is_empty();
    (is_pair && site.certain && !def.name.trim().is_empty()).then(|| (class_name(&def.type_name).1, def.name.trim()))
}

/// The table class that a site of the code describes.
fn model(site: &SchemaSite) -> Option<&TableDef> {
    match &site.op {
        SchemaOp::CreateTable(def) if site.source == SchemaSource::Model && !def.name.trim().is_empty() => Some(def),
        _ => None,
    }
}

/// Whether `written` can be the table `whole`: the same name, or the same without
/// the schema.
fn can_be(written: &str, whole: &str) -> bool {
    let (written, whole) = (compared(written), compared(whole));
    written == whole || (!written.contains('.') && written == last_part(&whole))
}

/// A class and its table as the file at `path` says it.
struct Pair<'a> {
    path: &'a str,
    /// `Shop.Data.Order`.
    class: &'a str,
    table: &'a str,
}

/// How many folders two files have in common.
fn shared_folders(a: &str, b: &str) -> usize {
    let (a, b) = (folder_of(a).split('/'), folder_of(b).split('/'));
    a.zip(b).take_while(|(a, b)| a == b && !a.is_empty()).count()
}

/// The table of the pair that shares the most folders with the file at `path`.
/// `None` when that is not one: two contexts of a project can have one class, and
/// it only looks as if the one with the shorter way to its file was meant.
fn nearest<'a>(pairs: &[Pair<'a>], path: &str) -> Option<&'a str> {
    let most = pairs.iter().map(|pair| shared_folders(pair.path, path)).max()?;
    let mut near = pairs.iter().filter(|pair| shared_folders(pair.path, path) == most);
    let table = near.next()?.table;
    near.all(|pair| compared(pair.table) == compared(table))
        .then_some(table)
}

/// Whether `classes`, the qualified names of all classes of one name, have one
/// that no pair is about.
fn has_another(classes: &[&str], pairs: &[Pair]) -> bool {
    let is_known = |class: &&str| {
        pairs.iter().any(|pair| {
            let whole = pair.class.split('<').next().unwrap_or(pair.class);
            let before = class.strip_suffix(whole);
            before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
        })
    };
    !classes.iter().all(is_known)
}

/// The sites, with the names of tables as the pairs of class and table say them,
/// and without these pairs, which describe no table themselves.
///
/// * A class is the one of the pair with its name in its service, or else in what
///   the services share. Of several it is the [`nearest`].
/// * A name that the code writes without a schema gets the one of the pair. A name
///   that a rule made gives way to the pair, also when it is another one; then
///   the service must have no class of that name without a pair.
/// * A class for which the code writes another name has moved on since the tool
///   ran: what the code says about it stays as it is.
pub(crate) fn completed<'a>(
    files: &[FileRec],
    symbols: &[SymbolRec],
    sites: &'a [SchemaSite],
    shared: &HashSet<&str>,
) -> Cow<'a, [SchemaSite]> {
    if !sites.iter().any(|s| pair(s).is_some()) {
        return Cow::Borrowed(sites);
    }
    let families = Families::new(files);
    let services = owners(files.iter().map(|f| (f.path.as_str(), f.service.as_str())), shared);
    let named = |service: &str, path: &str, class: &str| format!("{service}\n{} {class}", families.of(path));
    let service_of = |path: &str| services.get(path).copied().unwrap_or("");
    let mut pairs: HashMap<String, Vec<Pair>> = HashMap::new();
    let mut asked: HashSet<&str> = HashSet::new();
    for site in sites {
        if let (Some((name, table)), SchemaOp::CreateTable(def)) = (pair(site), &site.op) {
            let (path, class) = (site.file_path.as_str(), def.type_name.as_str());
            let key = named(service_of(path), path, name);
            pairs.entry(key).or_default().push(Pair { path, class, table });
            asked.insert(name);
        }
    }
    let mut classes: HashMap<String, Vec<&str>> = HashMap::new();
    for s in symbols.iter().filter(|s| asked.contains(s.name.as_str())) {
        if [kind::CLASS, kind::INTERFACE, kind::TYPE].contains(&s.kind.as_str()) {
            let key = named(service_of(&s.file_path), &s.file_path, &s.name);
            classes.entry(key).or_default().push(&s.qualified_name);
        }
    }
    // Place of a model site -> its class, and the table the pair names.
    let mut found: HashMap<usize, (String, &str)> = HashMap::new();
    let mut moved_on: HashSet<(String, &str)> = HashSet::new();
    for (at, site) in sites.iter().enumerate() {
        let Some(def) = model(site) else { continue };
        let (path, class) = (site.file_path.as_str(), class_name(&def.type_name).1);
        let own = named(service_of(path), path, class);
        let Some(of_class) = pairs.get(&own).or_else(|| pairs.get(&named(SHARED, path, class))) else {
            continue;
        };
        let Some(table) = nearest(of_class, path) else { continue };
        if can_be(&def.name, table) {
            found.insert(at, (own, table));
        } else if site.certain {
            moved_on.insert((own, table));
        } else if !classes.get(&own).is_some_and(|classes| has_another(classes, of_class)) {
            found.insert(at, (own, table));
        }
    }
    found.retain(|_, named| !moved_on.contains(named));
    // What else a file says about a table names it as its class does there.
    // `None` when that name is the one of several tables.
    let mut names: HashMap<(&str, String), Option<&str>> = HashMap::new();
    for (at, site) in sites.iter().enumerate() {
        let Some(def) = model(site) else { continue };
        let table = found.get(&at).map_or(def.name.trim(), |(_, table)| table);
        let known = names.entry((&site.file_path, compared(&def.name)));
        let known = known.or_insert(Some(table));
        if known.is_some_and(|known| compared(known) != compared(table)) {
            *known = None;
        }
    }
    let mut out = Vec::with_capacity(sites.len());
    for (at, site) in sites.iter().enumerate() {
        if pair(site).is_some() {
            continue;
        }
        let mut site = site.clone();
        if let Some((_, table)) = found.get(&at) {
            if let SchemaOp::CreateTable(def) = &mut site.op {
                def.name = table.to_string();
                site.certain = true;
            }
        } else if site.source == SchemaSource::Model {
            if let Some(name) = table_of(&mut site.op) {
                if let Some(Some(table)) = names.get(&(sites[at].file_path.as_str(), compared(name))) {
                    *name = table.to_string();
                }
            }
        }
        out.push(site);
    }
    Cow::Owned(out)
}
