//! Classes in one folder of the repository and the migrations that make their
//! tables in another one that also has code of its own: `core/models.py` and
//! `db/alembic/versions/`, with `db/session.py` beside it.

use super::beside::tables_in;
use super::models::{fits, plain};
use super::order::{chain_folder, file_name, folder_of, is_aside, is_numbered};
use super::replay::place_of;
use argus_core::schema::{
    compared, last_part, ColumnDef, Database, Place, SchemaOp, SchemaSite, SchemaSource, TableDef,
};
use argus_core::{CallSite, EdgeRec, EdgeType, FileRec};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Calls by which a program makes the tables of its classes itself: SQLAlchemy,
/// peewee, Tortoise.
const MAKES_TABLES: [&str; 3] = ["create_all", "create_tables", "generate_schemas"];

/// Whether a program makes the tables of its classes with this call. A test, an
/// example or a script does it for itself.
pub(crate) fn makes_tables(call: &CallSite) -> bool {
    MAKES_TABLES.contains(&call.name.as_str()) && !is_aside(&call.file_path, false)
}

/// For a folder of migrations the services, besides its own, whose classes stand
/// for its tables.
#[derive(Default)]
pub(crate) struct Apart<'a>(HashMap<&'a str, Vec<Joined<'a>>>);

/// A service whose classes stand for the tables of some migrations.
pub(crate) struct Joined<'a> {
    pub service: &'a str,
    /// False when only the names of the tables say so.
    pub is_sure: bool,
    /// The first class of a table that is in both.
    class: &'a SchemaSite,
}

/// What is known of a chain of migrations.
#[derive(Default)]
struct Chain<'a> {
    service: &'a str,
    sites: Vec<&'a SchemaSite>,
}

/// A class and the table that it stands for.
type Class<'a> = (&'a SchemaSite, &'a TableDef);

/// What joins the two sides.
pub(crate) struct Known<'a, 's> {
    pub files: &'a [FileRec],
    pub sites: &'a [SchemaSite],
    /// Files with a call that [`makes_tables`].
    pub making_tables: &'s HashSet<String>,
    /// The services that are no more than the database of the others
    /// ([`crate::shared`]): these need nothing from here.
    pub shared: &'s HashSet<&'s str>,
    /// Files that read, write or serve something.
    pub working: &'s HashSet<&'a str>,
}

impl<'a> Apart<'a> {
    /// The classes and the migrations are of one database
    ///
    /// * when `env.py` of Alembic beside the migrations imports a file of the
    ///   service of the classes that has them or leads to them, and at least half
    ///   of the tables of the smaller side are in both, as for a file beside its
    ///   migrations ([`super::beside::belonging`]);
    /// * or perhaps, when no import leads to classes, when the tables say it
    ///   alone: at least two and half of the larger side are in both, for the
    ///   classes of one service only. That service neither describes a database
    ///   nor makes the tables itself, and the one of the migrations has no classes
    ///   and does not work with tables or routes.
    ///
    /// A table is in both when the columns of the class fit it too. Where both
    /// services have a class for one of the tables, they stay two: both can have
    /// `users`.
    ///
    /// `imports` are the edges between files.
    pub fn new<'e>(known: &Known<'a, '_>, imports: impl Iterator<Item = &'e EdgeRec>) -> Apart<'a> {
        let service_of: HashMap<&str, &str> = known
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.service.as_str()))
            .collect();
        let mut classes: BTreeMap<&str, BTreeMap<String, Vec<Class>>> = BTreeMap::new();
        let mut chains: BTreeMap<&str, Chain> = BTreeMap::new();
        let mut describing: HashSet<&str> = HashSet::new();
        for site in known.sites {
            let path = site.file_path.as_str();
            let Some(service) = service_of.get(path).filter(|s| !known.shared.contains(**s)) else {
                continue;
            };
            if is_aside(path, !site.step.is_empty()) {
                continue;
            }
            match (site.source, &site.op) {
                (SchemaSource::Model, SchemaOp::CreateTable(def)) if !def.name.trim().is_empty() => {
                    let of_service = classes.entry(service).or_default();
                    let table = last_part(&compared(&def.name)).to_string();
                    of_service.entry(table).or_default().push((site, def));
                }
                (SchemaSource::Model, _) => {}
                (source, _) => {
                    describing.insert(service);
                    if source == SchemaSource::Migration {
                        let chain = chains.entry(chain_folder(path)).or_default();
                        chain.service = service;
                        chain.sites.push(site);
                    }
                }
            }
        }
        chains.retain(|_, chain| classes.keys().any(|service| *service != chain.service));
        let mut found = Apart::default();
        if chains.is_empty() {
            return found;
        }
        let making_tables = known.making_tables.iter().map(String::as_str);
        describing.extend(making_tables.filter_map(|path| service_of.get(path)));
        let imported = Imported::new(known.files, imports);
        for (folder, chain) in &chains {
            let columns = columns_in(&chain.sites);
            let both = |classes: &BTreeMap<String, Vec<Class>>| {
                let is_in_both = |(table, classes): &(&String, &Vec<Class>)| {
                    let columns = columns.get(*table);
                    columns.is_some_and(|columns| classes.iter().any(|(_, def)| fits(def, columns) != Some(false)))
                };
                classes.iter().filter(is_in_both).count()
            };
            let own = classes.get(chain.service);
            // A table that has a class in both services.
            let has_two = |classes: &BTreeMap<String, Vec<Class>>| {
                let is_double = |table: &String| columns.contains_key(table) && classes.contains_key(table);
                own.is_some_and(|own| own.keys().any(is_double))
            };
            let others = classes
                .iter()
                .filter(|(service, classes)| **service != chain.service && !has_two(classes));
            let env = [folder_of(folder), *folder].map(|around| match around {
                "" => "env.py".to_string(),
                around => format!("{around}/env.py"),
            });
            let leads = |classes: &BTreeMap<String, Vec<Class>>| {
                let files: HashSet<&str> = classes.values().flatten().map(|(s, _)| s.file_path.as_str()).collect();
                env.iter().any(|env| imported.leads(env, &files))
            };
            let is_meant = |classes: &BTreeMap<String, Vec<Class>>| {
                let both = both(classes);
                both > 0 && 2 * both >= classes.len().min(columns.len()) && leads(classes)
            };
            let mut joined: Vec<_> = others.clone().filter(|(_, classes)| is_meant(classes)).collect();
            let is_sure = !joined.is_empty();
            let is_only_database = || {
                let works = |path: &&str| service_of.get(*path) == Some(&chain.service) && !is_numbered(path);
                let is_step = |path: &str| chain.sites.iter().any(|s| s.file_path == path);
                !known.working.iter().filter(|p| works(p)).any(|p| !is_step(p))
            };
            let no_import_leads = || !classes.values().any(leads);
            if !is_sure && own.is_none() && no_import_leads() && is_only_database() {
                joined = others
                    .filter(|(service, classes)| {
                        let both = both(classes);
                        !describing.contains(*service) && both > 1 && 2 * both >= classes.len().max(columns.len())
                    })
                    .collect();
                joined.truncate(if joined.len() > 1 { 0 } else { 1 });
            }
            let joined = joined.into_iter().filter_map(|(service, classes)| {
                let in_both = classes.iter().filter(|(table, _)| columns.contains_key(*table));
                let in_both = in_both.flat_map(|(_, classes)| classes).map(|(class, _)| *class);
                let class = in_both.min_by_key(|class| (&class.file_path, class.line))?;
                Some(Joined {
                    service,
                    is_sure,
                    class,
                })
            });
            found.0.insert(folder, joined.collect());
        }
        found
    }

    /// The services whose classes stand for tables of the migrations in `folder`.
    pub fn of_chain(&self, folder: &str) -> &[Joined<'a>] {
        self.0.get(folder).map_or(&[], Vec::as_slice)
    }

    /// The same for a database, which has the name of that folder.
    pub fn of_database(&self, database: &Database) -> &[Joined<'a>] {
        match database.source {
            SchemaSource::Migration => self.of_chain(&database.name),
            _ => &[],
        }
    }
}

impl Joined<'_> {
    /// What is said about a database that is joined by the names alone.
    pub fn doubt(&self) -> Option<Place> {
        let why = "the classes here are taken for this database because the names of the tables agree; \
                   nothing that was read says so";
        (!self.is_sure).then(|| place_of(self.class, why))
    }
}

/// The tables that statements name, by their last part, each with the columns
/// that it has at some time.
fn columns_in(sites: &[&SchemaSite]) -> HashMap<String, HashSet<String>> {
    let last = |table: &str| last_part(&compared(table)).to_string();
    let mut found: HashMap<String, HashSet<String>> = HashMap::new();
    for table in tables_in(sites) {
        found.entry(last(&table)).or_default();
    }
    for site in sites {
        let (table, columns): (&str, &[ColumnDef]) = match &site.op {
            SchemaOp::CreateTable(def) => (&def.name, &def.columns),
            SchemaOp::AddColumn { table, column } => (table, std::slice::from_ref(column)),
            SchemaOp::RenameColumn { table, to, .. } => {
                found.entry(last(table)).or_default().insert(plain(to));
                continue;
            }
            _ => continue,
        };
        let names = columns.iter().flat_map(|c| [plain(&c.name), plain(&c.field)]);
        found.entry(last(table)).or_default().extend(names);
    }
    found.remove("");
    found
}

/// What the files of Alembic called `env.py` import, and what that imports.
struct Imported<'a> {
    /// File -> the files that it imports: of each `env.py`, and of the files that
    /// one of them leads to within a service.
    by_file: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Imported<'a> {
    fn new<'e>(files: &'a [FileRec], imports: impl Iterator<Item = &'e EdgeRec>) -> Imported<'a> {
        let by_id: HashMap<&str, &FileRec> = files.iter().map(|f| (f.id.as_str(), f)).collect();
        let mut by_file: HashMap<&str, Vec<&str>> = HashMap::new();
        if files.iter().any(|f| file_name(&f.path) == "env.py") {
            for edge in imports.filter(|e| e.edge_type == EdgeType::Imports) {
                let (Some(from), Some(to)) = (by_id.get(edge.from.as_str()), by_id.get(edge.to.as_str())) else {
                    continue;
                };
                // What the settings of a service import from another one says
                // nothing about its classes.
                if from.service == to.service || file_name(&from.path) == "env.py" {
                    by_file.entry(&from.path).or_default().push(&to.path);
                }
            }
        }
        Imported { by_file }
    }

    /// Whether what `env` imports is one of `wanted`, or imports one of them.
    fn leads(&self, env: &str, wanted: &HashSet<&str>) -> bool {
        let mut open = self.by_file.get(env).cloned().unwrap_or_default();
        let mut seen: HashSet<&str> = open.iter().copied().collect();
        while let Some(path) = open.pop() {
            if wanted.contains(path) {
                return true;
            }
            let next = self.by_file.get(path).into_iter().flatten().copied();
            open.extend(next.filter(|path| seen.insert(path)));
        }
        false
    }
}
