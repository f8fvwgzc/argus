//! Folders that hold the database of other services.
//!
//! A repository with a folder for each service often has one more for the
//! database that they share (`migrations/`, `prisma/`, `alembic/`). Its files
//! are given a service of their own, but nothing runs in it: its tables are
//! those of the services that use them.

use crate::schema::{is_aside, is_numbered};
use crate::written::folder_of;
use argus_core::schema::SchemaSource;
use argus_core::{described, fact, kind, FactSite, ResolveInput};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Stands for the service of a table that the services of the repository share.
/// No folder has this name.
pub(crate) const SHARED: &str = "/";

/// The files that work with a table, or for a route or a queue.
pub(crate) fn working_files(input: &ResolveInput) -> HashSet<&str> {
    let is_work = |kind: &str| {
        matches!(
            kind,
            fact::DB_READ
                | fact::DB_WRITE
                | fact::TABLE_MODEL
                | fact::API_EXPOSE
                | fact::API_MOUNT
                | fact::API_DOCUMENTED
                | fact::API_BY_FOLDER
                | fact::QUEUE_PUBLISH
                | fact::QUEUE_CONSUME
        )
    };
    // Many a function is given something that is called `app`, and what is only one when
    // another file says so is none here.
    let is_open = |f: &FactSite| {
        let is_queue = f.kind == fact::QUEUE_PUBLISH && f.key.is_empty();
        is_queue || [fact::GIVEN, described::IF_CLIENT].contains(&f.detail.as_str())
    };
    let working = input.facts.iter().filter(|f| is_work(&f.kind) && !is_open(f));
    working.map(|f| f.file_path.as_str()).collect()
}

/// The services that are no more than a database: something in them describes
/// one, and they have no code but that of the migrations. That is
///
/// * a migration itself, whatever it reads and writes;
/// * what stands in the folder of migrations that are code and runs them, like
///   `lib.rs` beside `m0001_create_orders.rs`. It works neither with a table nor
///   for a route or a queue;
/// * `env.py` of Alembic, under the same condition, and the script that fills a
///   new database (`prisma/seed.ts`), beside the migrations or above them.
///
/// `works` are the [`working_files`].
pub(crate) fn database_folders<'a>(input: &'a ResolveInput, works: &HashSet<&str>) -> HashSet<&'a str> {
    let mut describing: HashSet<&str> = HashSet::new();
    let mut steps: HashSet<&str> = HashSet::new();
    for site in input.schema.iter().filter(|s| s.source != SchemaSource::Model) {
        describing.insert(&site.file_path);
        if !site.step.is_empty() || is_numbered(&site.file_path) {
            steps.insert(&site.file_path);
        }
    }
    let code_kinds = [kind::FUNCTION, kind::METHOD, kind::CLASS, kind::INTERFACE, kind::TYPE];
    let has_code: HashSet<&str> = input
        .symbols
        .iter()
        .filter(|s| code_kinds.contains(&s.kind.as_str()))
        .map(|s| s.file_path.as_str())
        .collect();
    let mut by_service: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for f in &input.files {
        by_service.entry(&f.service).or_default().push(&f.path);
    }
    if by_service.len() < 2 {
        return HashSet::new();
    }
    let is_database = |paths: &[&str]| {
        let mut above: HashSet<&str> = HashSet::new();
        let mut beside: HashSet<(&str, &str)> = HashSet::new();
        for path in paths.iter().filter(|p| describing.contains(**p)) {
            let mut folder = folder_of(path);
            beside.insert((folder, ending_of(path)));
            while above.insert(folder) && !folder.is_empty() {
                folder = folder_of(folder);
            }
        }
        !above.is_empty()
            && paths.iter().all(|path| {
                let folder = folder_of(path);
                let name = path.rsplit('/').next().unwrap_or(path);
                let of_tool = |start: &str| above.contains(folder) && name.starts_with(start);
                let runs_them = || beside.contains(&(folder, ending_of(path))) || of_tool("env.py");
                match works.contains(path) {
                    _ if is_aside(path, false) || of_tool("seed") => true,
                    true => steps.contains(path),
                    false => !has_code.contains(path) || runs_them(),
                }
            })
    };
    by_service
        .into_iter()
        .filter(|(_, paths)| is_database(paths))
        .map(|(service, _)| service)
        .collect()
}

/// `py` of `alembic/env.py`.
fn ending_of(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, ending)| ending)
}

/// The service each file is of when it is asked whose tables it has.
pub(crate) fn owners<'a>(
    files: impl Iterator<Item = (&'a str, &'a str)>,
    shared: &HashSet<&str>,
) -> HashMap<&'a str, &'a str> {
    let mut found: HashMap<&str, &str> = HashMap::new();
    for (path, service) in files {
        let service = if shared.contains(service) { SHARED } else { service };
        let known = found.entry(path).or_insert(service);
        *known = (*known).min(service);
    }
    found
}
