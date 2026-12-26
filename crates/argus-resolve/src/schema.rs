//! The databases a repository describes, after all its files have run.
//!
//! The readers say what one place in one file says ([`SchemaSite`]). Here the
//! sites become tables: the files of one folder of migrations run one after the
//! other, a snapshot file stands for itself, and the classes of a service are
//! joined to the tables they stand for. Nothing here knows a language, a
//! framework or a database product; where products differ, the rule is the one
//! of PostgreSQL, and the text at the rule says so.
//!
//! Three things keep it honest:
//! * a statement that may not run, or whose place in the order is a guess,
//!   leaves its table with `certain: false`;
//! * a name that fits several classes or tables is left as it is written;
//! * what was seen and not understood is listed in [`Database::unread`].

mod apart;
mod beside;
mod classes;
mod completed;
mod models;
mod order;
mod replay;
mod words;

use crate::shared::owners;
pub(crate) use apart::{makes_tables, Apart, Known};
use argus_core::schema::{
    compared, Database, Key, NoTable, Schema, SchemaOp, SchemaSite, SchemaSource, TableDef, WhyNoTable,
};
use argus_core::FileRec;
use beside::Beside;
use classes::{class_name, wanted_name, Classes, Included, Meant, Named};
pub(crate) use completed::completed;
use models::Models;
use order::{chain_folder, folder_of, in_order, ChainFile, Paths};
pub(crate) use order::{is_aside, is_numbered};
use replay::{Finished, OpenReference, Replay};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Replays what the files of a repository say about its databases.
///
/// One database comes out for each folder of migrations, for each snapshot file
/// that does not describe the same database as one of these folders
/// ([`beside::belonging`]), and for the classes of each service that stand for
/// no table of these.
/// The result is sorted, and the same for every order of `files` and `sites`.
pub fn schema(files: &[FileRec], sites: &[SchemaSite]) -> Schema {
    let shared = HashSet::new();
    let sites = completed(files, &[], sites, &shared);
    schema_of(files, &sites, &shared, &Apart::default())
}

/// [`schema`] of a repository in which the services of `shared` are no more than
/// the database of the others ([`crate::shared`]), and the migrations of `apart`
/// have their classes in another service. `sites` are [`completed`].
pub(crate) fn schema_of(files: &[FileRec], sites: &[SchemaSite], shared: &HashSet<&str>, apart: &Apart) -> Schema {
    let mut sites = relevant(files, sites);
    sites.retain(|s| !matches!(s.op, SchemaOp::View { .. }));
    let wanted = wanted_packages(&sites);
    let classes = Classes::new(files, &sites, &wanted);
    let services = owners(files.iter().map(|f| (f.path.as_str(), f.service.as_str())), shared);
    let snapshots = by_file(&sites, SchemaSource::Snapshot);
    let (mut found, joined) = migrations(&sites, &snapshots, &classes, &services);
    for chain in &mut found {
        for joined in apart.of_chain(chain.path) {
            chain.services.push(joined.service);
            chain.finished.database.unread.extend(joined.doubt());
        }
    }
    found.extend(databases_of(&snapshots, &joined, &classes, &services));
    let mut models = Models::new(&sites, &services, &classes, &wanted, &mut found);
    let of_models = models.databases(&classes, &found);
    found.extend(of_models);
    name_references(&mut found, models.classes, &classes);
    let mut databases: Vec<Database> = found.into_iter().map(|d| d.finished.database).collect();
    for database in &mut databases {
        // A class may have given a table its name after the replay sorted them.
        database.tables.sort_by_cached_key(|t| t.name.to_lowercase());
    }
    databases
        .retain(|d| !(d.tables.is_empty() && d.enums.is_empty() && d.unread.is_empty() && d.extensions.is_empty()));
    databases.sort_by(|a, b| (a.source, &a.name).cmp(&(b.source, &b.name)));
    Schema { databases }
}

/// The names that some file says something about and that `schema` has no table for:
/// views, and tables that are renamed, dropped, or made by a test or a file that
/// nobody runs. One answer for each name, sorted.
pub fn no_tables(sites: &[SchemaSite], schema: &Schema) -> Vec<NoTable> {
    let tables = schema.databases.iter().flat_map(|d| &d.tables);
    let there: HashSet<String> = tables.map(|t| compared(&t.name)).collect();
    let mut found: BTreeMap<String, NoTable> = BTreeMap::new();
    for site in sites {
        let (name, why) = match &site.op {
            SchemaOp::View { name, reads } => (name, WhyNoTable::View { reads: reads.clone() }),
            SchemaOp::RenameTable { table, to } => (table, WhyNoTable::Renamed { to: to.clone() }),
            SchemaOp::DropTable { table } => (table, WhyNoTable::Dropped),
            SchemaOp::CreateTable(def) if is_aside(&site.file_path, !site.step.is_empty()) => {
                (&def.name, WhyNoTable::Aside)
            }
            _ => continue,
        };
        let key = compared(name);
        if key.is_empty() || there.contains(&key) {
            continue;
        }
        let place = replay::place_of(site, "");
        let name = name.clone();
        let new = NoTable { name, why, place };
        // Of several drops the last is the one that counts.
        let order = |n: &NoTable| (rank_of(&n.why), Reverse(n.place.clone()));
        if found.get(&key).is_none_or(|known| order(&new) < order(known)) {
            found.insert(key, new);
        }
    }
    found.into_values().collect()
}

/// What explains a name best comes first.
fn rank_of(why: &WhyNoTable) -> u8 {
    match why {
        WhyNoTable::View { .. } => 0,
        WhyNoTable::Renamed { .. } => 1,
        WhyNoTable::Dropped => 2,
        WhyNoTable::Aside => 3,
    }
}

/// A database and where it stands, for a class that looks for its table.
struct Described<'a> {
    finished: Finished,
    /// The service of its files, and those whose classes are found in it all the
    /// same ([`Apart`]).
    services: Vec<&'a str>,
    /// The folder of the migrations, or the snapshot file.
    path: &'a str,
}

// ---------------------------------------------------------------------------
// Which sites count
// ---------------------------------------------------------------------------

/// The sites in a fixed order, each once, without the ways back, and without
/// tests, examples and fixtures when there is anything else.
fn relevant<'a>(files: &'a [FileRec], sites: &'a [SchemaSite]) -> Vec<&'a SchemaSite> {
    let mut sorted: Vec<&SchemaSite> = sites.iter().collect();
    sorted.sort_by(|a, b| in_fixed_order(a, b));
    sorted.dedup();
    let known = files.iter().map(|f| f.path.as_str());
    let paths = Paths::new(known.chain(sites.iter().map(|s| s.file_path.as_str())));
    // One look at each file, whatever number of sites it has.
    let mut aside: HashMap<&str, bool> = HashMap::new();
    let mut kept: Vec<&SchemaSite> = Vec::with_capacity(sorted.len());
    for of_file in sorted.chunk_by(|a, b| a.file_path == b.file_path) {
        let path = of_file[0].file_path.as_str();
        let back = paths.is_way_back(path);
        let is_step = of_file.iter().any(|s| !s.step.is_empty());
        aside.insert(path, is_aside(path, is_step));
        kept.extend(of_file.iter().filter(|s| s.source == SchemaSource::Model || !back));
    }
    if kept.iter().any(|s| !aside[s.file_path.as_str()]) {
        kept.retain(|s| !aside[s.file_path.as_str()]);
    }
    kept
}

/// The order of the statements in a file. Two sites that claim the same place
/// (two readers of one file) are told apart by everything else they say.
fn in_fixed_order(a: &SchemaSite, b: &SchemaSite) -> Ordering {
    let key = |s: &SchemaSite| (s.seq, s.line, s.end_line, s.source, !s.certain);
    let text = |s: &SchemaSite| serde_json::to_string(&s.op).unwrap_or_default();
    a.file_path
        .cmp(&b.file_path)
        .then_with(|| key(a).cmp(&key(b)))
        .then_with(|| (&a.step, &a.after, &a.id, &a.symbol_id).cmp(&(&b.step, &b.after, &b.id, &b.symbol_id)))
        .then_with(|| if a == b { Ordering::Equal } else { text(a).cmp(&text(b)) })
}

/// `package.Name` for each class that is written with a package in front.
fn wanted_packages<'a>(sites: &[&'a SchemaSite]) -> HashSet<String> {
    let mut written: Vec<&str> = Vec::new();
    let in_key = |key: &'a Key| key.to.as_ref().filter(|to| to.by_type).map(|to| to.table.as_str());
    for site in sites {
        match &site.op {
            SchemaOp::CreateTable(TableDef { keys, includes, .. }) | SchemaOp::Mixin { keys, includes, .. } => {
                written.extend(keys.iter().filter_map(in_key));
                written.extend(includes.iter().map(String::as_str));
            }
            SchemaOp::OfType { type_name, keys, .. } => {
                written.extend(keys.iter().filter_map(in_key));
                written.push(type_name);
            }
            SchemaOp::AddKey { key, .. } => written.extend(in_key(key)),
            _ => {}
        }
    }
    let packaged = written.into_iter().filter_map(|written| match class_name(written) {
        (Some(package), name) => Some(wanted_name(package, name)),
        _ => None,
    });
    packaged.collect()
}

// ---------------------------------------------------------------------------
// Migrations and snapshots
// ---------------------------------------------------------------------------

/// The sites of one source, file by file.
fn by_file<'a>(sites: &[&'a SchemaSite], source: SchemaSource) -> Vec<Vec<&'a SchemaSite>> {
    let of_source: Vec<&SchemaSite> = sites.iter().copied().filter(|s| s.source == source).collect();
    of_source
        .chunk_by(|a, b| a.file_path == b.file_path)
        .map(<[&SchemaSite]>::to_vec)
        .collect()
}

/// The databases of the migrations, and the snapshots that went into them, as
/// places in `snapshots`.
fn migrations<'a>(
    sites: &[&'a SchemaSite],
    snapshots: &[Vec<&'a SchemaSite>],
    classes: &Classes<'a>,
    services: &HashMap<&'a str, &'a str>,
) -> (Vec<Described<'a>>, HashSet<usize>) {
    let mut chains: BTreeMap<&str, Vec<ChainFile>> = BTreeMap::new();
    for sites in by_file(sites, SchemaSource::Migration) {
        let path = sites[0].file_path.as_str();
        let chain = chains.entry(chain_folder(path)).or_default();
        chain.push(ChainFile::new(path, sites));
    }
    let belonging = beside::belonging(&chains, snapshots);
    let mut found = Vec::new();
    for (folder, files) in chains {
        let service = services.get(files[0].path).copied().unwrap_or("");
        let (files, circles) = in_order(files);
        let run = |before: &[&'a SchemaSite]| {
            let mut replay = Replay::with_unread(circles.clone());
            for site in before {
                replay.run(site, true, |def| included(classes, def, site));
            }
            for file in &files {
                for site in &file.sites {
                    replay.run(site, file.placed, |def| included(classes, def, site));
                }
            }
            replay
        };
        let mut replay = run(&[]);
        if let Some(belonging) = belonging.get(folder) {
            let sites = belonging.iter().flat_map(|at| snapshots[*at].iter().copied());
            let beside = Beside::new(sites, &files, &replay);
            add_snapshots(&mut replay, beside, run, classes);
        }
        let mut finished = replay.finish();
        finished.database.name = folder.to_string();
        finished.database.source = SchemaSource::Migration;
        found.push(Described {
            finished,
            services: vec![service],
            path: folder,
        });
    }
    (found, belonging.into_values().flatten().collect())
}

/// Adds to the tables of a chain what the snapshots beside it say. `run` runs
/// the chain again, behind other statements.
fn add_snapshots<'a>(
    replay: &mut Replay,
    beside: Beside<'a>,
    run: impl Fn(&[&'a SchemaSite]) -> Replay,
    classes: &Classes<'a>,
) {
    let is_whole = replay.is_whole();
    if !beside.before.is_empty() {
        *replay = run(&beside.before);
    }
    for site in beside.before {
        if let (true, SchemaOp::CreateTable(def)) = (is_whole, &site.op) {
            replay.is_only_beside(site, def);
        }
    }
    for site in beside.known {
        if let SchemaOp::CreateTable(def) = &site.op {
            replay.compare(site, def, &included(classes, def, site).columns);
        }
    }
}

/// The databases of the snapshots that are in no other, each of its own.
fn databases_of<'a>(
    snapshots: &[Vec<&'a SchemaSite>],
    joined: &HashSet<usize>,
    classes: &Classes<'a>,
    services: &HashMap<&'a str, &'a str>,
) -> Vec<Described<'a>> {
    let mut in_folder: HashMap<&str, usize> = HashMap::new();
    for sites in snapshots {
        *in_folder.entry(folder_of(&sites[0].file_path)).or_insert(0) += 1;
    }
    let mut found = Vec::new();
    for (at, sites) in snapshots.iter().enumerate() {
        if joined.contains(&at) {
            continue;
        }
        let path = sites[0].file_path.as_str();
        let mut replay = Replay::default();
        for site in sites {
            replay.run(site, true, |def| included(classes, def, site));
        }
        let mut finished = replay.finish();
        // The folder names it, and the file when the folder has two.
        let folder = folder_of(path);
        let name = if in_folder[folder] == 1 { folder } else { path };
        finished.database.name = name.to_string();
        finished.database.source = SchemaSource::Snapshot;
        found.push(Described {
            finished,
            services: vec![services.get(path).copied().unwrap_or("")],
            path,
        });
    }
    found
}

fn included<'a>(classes: &Classes<'a>, def: &'a TableDef, site: &'a SchemaSite) -> Included {
    classes.included(def, &site.file_path)
}

// ---------------------------------------------------------------------------
// References by type
// ---------------------------------------------------------------------------

/// Gives every reference that names a class the table of that class. What was
/// found inside one chain of migrations is done already.
fn name_references<'a>(found: &mut [Described], tables: Named<'a, String>, classes: &Classes<'a>) {
    // Classes that only a migration or a snapshot names. A step may write such
    // a name in small letters (`shop.customer` for the class `Customer`).
    let mut created: Vec<(String, String, String)> = Vec::new();
    for d in found.iter() {
        for (class, t) in &d.finished.classes {
            let table = &d.finished.database.tables[*t];
            created.push((class.clone(), table.place.file.clone(), table.name.clone()));
        }
    }
    let wanted = tables.wanted.iter().map(|w| w.to_lowercase()).collect();
    let mut seen = Named::new(&wanted);
    for (class, path, table) in &created {
        seen.add(classes.families.of(path), class, path, table.clone());
    }
    let columns = columns_of_fields(found);
    for d in found {
        for OpenReference { table, key, file } in &d.finished.open {
            let table = &mut d.finished.database.tables[*table];
            let Some(to) = table.keys[*key].to.as_mut() else {
                continue;
            };
            let family = classes.families.of(file);
            let meant = match tables.meant(family, &to.table, file) {
                Meant::Nothing => seen.meant(family, &to.table.to_lowercase(), file),
                known => known,
            };
            match meant {
                Meant::One(name) => {
                    if let Some(columns) = columns.get(&compared(&name)) {
                        for field in &mut to.columns {
                            if let Some(Some(column)) = columns.get(field) {
                                field.clone_from(column);
                            }
                        }
                    }
                    to.table = name;
                    to.by_type = false;
                }
                Meant::Open => table.certain = false,
                Meant::Nothing => {}
            }
        }
    }
}

/// The column of each field that has another name, by table. `None` when two
/// tables of one name do not agree.
fn columns_of_fields(found: &[Described]) -> HashMap<String, HashMap<String, Option<String>>> {
    let mut columns: HashMap<String, HashMap<String, Option<String>>> = HashMap::new();
    for table in found.iter().flat_map(|d| &d.finished.database.tables) {
        for column in table.columns.iter().filter(|c| !c.field.is_empty()) {
            if table.columns.iter().any(|c| c.name == column.field) {
                continue;
            }
            let of_table = columns.entry(compared(&table.name)).or_default();
            let known = of_table
                .entry(column.field.clone())
                .or_insert_with(|| Some(column.name.clone()));
            if known.as_ref() != Some(&column.name) {
                *known = None;
            }
        }
    }
    columns
}
