//! Files with a whole schema that describe the same database as a folder of
//! migrations: the schema of Prisma beside its migrations, a dump beside the
//! steps that led to it, the `CREATE` statements of a program beside what it
//! changes in a database that is there already.

use super::order::{file_name, folder_of, ChainFile};
use super::replay::{is_marker, table_of, Replay};
use argus_core::schema::{compared, SchemaOp, SchemaSite};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The snapshot files that belong to each chain, by the folder of the chain,
/// as places in `snapshots`.
///
/// A file belongs to the nearest chain, in this order: one with steps in the
/// file itself, the one of its folder, one in a folder of its folder, and one
/// in the folder next to its own. Of equally near ones it is the one with the
/// most tables in common, and none when that is no answer either. Outside one
/// file at least half of the tables of the smaller side must be in both: two
/// databases that stand next to each other can both have `users`.
///
/// Two files with one table are the schema for two products, or an old and a new
/// one. Nothing says which of them the migrations lead to, so the nearer one
/// counts, and of equally near ones none.
pub(super) fn belonging<'a>(
    chains: &BTreeMap<&'a str, Vec<ChainFile<'a>>>,
    snapshots: &[Vec<&'a SchemaSite>],
) -> BTreeMap<&'a str, Vec<usize>> {
    let mut found: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    if snapshots.is_empty() {
        return found;
    }
    let mut by_file: HashMap<&str, &str> = HashMap::new();
    let mut within: HashMap<&str, Vec<&str>> = HashMap::new();
    for (folder, files) in chains {
        by_file.extend(files.iter().map(|f| (f.path, *folder)));
        if !folder.is_empty() {
            within.entry(folder_of(folder)).or_default().push(folder);
        }
    }
    let mut spoken_of: HashMap<&str, HashSet<String>> = HashMap::new();
    let tables: Vec<HashSet<String>> = snapshots.iter().map(|sites| tables_in(sites)).collect();
    // Chain -> (how far away, the file) of those that could belong to it.
    let mut near: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for (at, sites) in snapshots.iter().enumerate() {
        let path = sites[0].file_path.as_str();
        let folder = folder_of(path);
        let of_migrations = |chain: &&str| file_name(chain).to_lowercase().contains("migrat");
        let in_folder = |above: &str| within.get(above).into_iter().flatten().copied();
        let mut candidates: Vec<(usize, &str)> = Vec::new();
        candidates.extend(by_file.get(path).map(|chain| (0, *chain)));
        candidates.extend(chains.get_key_value(folder).map(|(chain, _)| (1, *chain)));
        let inside = in_folder(folder).filter(|chain| !folder.is_empty() || of_migrations(chain));
        candidates.extend(inside.map(|chain| (2, chain)));
        if !folder.is_empty() {
            let beside = in_folder(folder_of(folder)).filter(of_migrations);
            candidates.extend(beside.map(|chain| (3, chain)));
        }
        let mut best: Vec<((usize, Reverse<usize>), &str)> = Vec::new();
        for (distance, chain) in candidates {
            let of_chain = spoken_of.entry(chain).or_insert_with(|| {
                let sites = chains[chain].iter().flat_map(|f| &f.sites);
                tables_in(&sites.copied().collect::<Vec<_>>())
            });
            let both = tables[at].intersection(of_chain).count();
            let is_enough = distance == 0 || 2 * both >= tables[at].len().min(of_chain.len());
            if both > 0 && is_enough {
                best.push(((distance, Reverse(both)), chain));
            }
        }
        best.sort();
        best.dedup_by_key(|(_, chain)| *chain);
        match best[..] {
            [(first, _), (second, _), ..] if first == second => {}
            [((distance, _), chain), ..] => near.entry(chain).or_default().push((distance, at)),
            [] => {}
        }
    }
    for (chain, mut files) in near {
        files.sort();
        let mut taken: HashSet<&String> = HashSet::new();
        let of_chain = found.entry(chain).or_default();
        for same in files.chunk_by(|a, b| a.0 == b.0) {
            let mut described: HashMap<&String, usize> = HashMap::new();
            for table in same.iter().flat_map(|(_, at)| &tables[*at]) {
                *described.entry(table).or_insert(0) += 1;
            }
            let alone = |at: &usize| {
                let mut own = tables[*at].iter();
                own.all(|table| described[table] == 1 && !taken.contains(table))
            };
            let belong: Vec<usize> = same.iter().map(|(_, at)| *at).filter(alone).collect();
            taken.extend(belong.iter().flat_map(|at| &tables[*at]));
            of_chain.extend(belong);
        }
    }
    found
}

/// The tables that the statements name, as they are compared.
pub(super) fn tables_in(sites: &[&SchemaSite]) -> HashSet<String> {
    let mut names: HashSet<String> = HashSet::new();
    for site in sites {
        names.extend(table_in(&site.op).map(compared));
        if let SchemaOp::RenameTable { to, .. } = &site.op {
            names.insert(compared(to));
        }
    }
    names.remove("");
    names
}

/// The table a statement creates or changes.
fn table_in(op: &SchemaOp) -> Option<&str> {
    match op {
        SchemaOp::CreateTable(def) => Some(&def.name),
        op => table_of(op),
    }
}

/// What the snapshots of a chain say, by what the chain itself says.
pub(super) struct Beside<'a> {
    /// Statements about tables that no migration creates, and about enums. They
    /// run first: the migrations change what they create, and an enum that a
    /// migration creates takes the place of one from here.
    pub before: Vec<&'a SchemaSite>,
    /// Definitions of tables that a migration creates. The migrations say what
    /// these are.
    pub known: Vec<&'a SchemaSite>,
}

impl<'a> Beside<'a> {
    /// `replay` is the chain after its last statement.
    pub fn new(sites: impl Iterator<Item = &'a SchemaSite>, chain: &[ChainFile<'a>], replay: &Replay) -> Beside<'a> {
        let mut tables = replay.created();
        for site in chain.iter().flat_map(|f| &f.sites) {
            if let SchemaOp::CreateTable(def) = &site.op {
                tables.insert(compared(&def.name));
            }
        }
        let mut found = Beside {
            before: Vec::new(),
            known: Vec::new(),
        };
        for site in sites.filter(|s| !is_marker(&s.op)) {
            let is_known = match &site.op {
                SchemaOp::Unread { table, .. } => !table.is_empty() && tables.contains(&compared(table)),
                op => table_in(op).is_some_and(|table| tables.contains(&compared(table))),
            };
            match is_known {
                false => found.before.push(site),
                true if matches!(site.op, SchemaOp::CreateTable(_)) => found.known.push(site),
                true => {}
            }
        }
        found
    }
}
