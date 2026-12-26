//! The tables of the databases a repository describes: their nodes, which of
//! them a name means, and which of them refer to each other.

use crate::edges::{edge, Evidence, Output, Prov};
use crate::facts::{AMBIGUOUS, EXTERNAL};
use crate::near::{Near, Whose, MOST_TIED};
use crate::schema::{is_aside, Apart};
use crate::symbols::Index;
use argus_core::schema::{compared, is_graph_name, last_part, Key, KeyKind, Schema, SchemaOp, SchemaSite, Table};
use argus_core::{table_id, table_id_in, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Schemas that hold what a product keeps for itself (PostgreSQL, MySQL, SQL
/// Server, SQLite, Supabase): no table without a schema is meant by one of them.
pub(crate) const SCHEMAS_OF_PRODUCTS: [&str; 8] = [
    "auth",
    "information_schema",
    "mysql",
    "performance_schema",
    "pg_catalog",
    "storage",
    "sys",
    "temp",
];

/// How the tables whose schema is not written are found by a name with one.
fn without_schema(table: &str) -> String {
    format!("?.{table}")
}

/// The schema in a name that is written with one. A label or relationship type
/// of a graph database has none, whatever is in its name.
pub(crate) fn schema_of(name: &str) -> Option<&str> {
    if is_graph_name(name) {
        return None;
    }
    name.rsplit_once('.').map(|(before, _)| last_part(before))
}

/// A table of a database.
struct Described<'a> {
    id: String,
    table: &'a Table,
    /// The service of its file.
    service: &'a str,
}

/// A table of the same database, by name.
#[derive(Clone, Copy)]
struct InDatabase {
    table: usize,
    /// False when it has a schema that was not written.
    is_exact: bool,
}

pub(crate) struct Tables<'a> {
    tables: Vec<Described<'a>>,
    /// For each database its tables by [`compared`] name, and by their name
    /// without a schema where only one has it.
    databases: Vec<HashMap<String, InDatabase>>,
    /// The same names over all databases.
    near: Near<'a, usize>,
    /// Names that only tables of several schemas of one database have.
    unclear: HashSet<String>,
    ids: HashSet<String>,
    /// Schemas in which a database has a table.
    schemas: HashSet<String>,
    /// Tables and the services that have them by nothing but their names
    /// ([`Apart`]).
    perhaps_of: HashSet<(usize, &'a str)>,
    /// The services that are no more than a database of the others.
    shared: HashSet<String>,
    /// The other services whose code a file imports, by its path.
    imported: HashMap<&'a str, BTreeSet<&'a str>>,
}

/// The table, or the tables, a name in some file stands for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Meant<'a> {
    /// Tables of databases, as [`Tables`] numbers them: one, or one of each
    /// database when several are equally near.
    Described {
        tables: &'a [usize],
        /// True when the name says which table it is and the table is certain.
        is_sure: bool,
    },
    /// All that is known of the table is this name.
    Named {
        name: &'a str,
        /// True when no database has it. Otherwise it is one that a database has,
        /// and nothing says which.
        is_sure: bool,
    },
}

impl<'a> Meant<'a> {
    /// The same for two names of the same tables.
    pub fn key(&self) -> (&'a [usize], String) {
        match self {
            Meant::Described { tables, .. } => (tables, String::new()),
            Meant::Named { name, .. } => (&[], compared(name)),
        }
    }

    pub fn is_same(&self, other: &Meant) -> bool {
        match (self, other) {
            (Meant::Described { tables: a, .. }, Meant::Described { tables: b, .. }) => a == b,
            (Meant::Named { name: a, .. }, Meant::Named { name: b, .. }) => compared(a) == compared(b),
            _ => false,
        }
    }

    /// Whether some database has it, also when nothing says which.
    pub fn is_described(&self) -> bool {
        !matches!(self, Meant::Named { is_sure: true, .. })
    }

    /// False when a read or write of it can be at most inferred.
    pub fn is_sure(&self) -> bool {
        match self {
            Meant::Described { is_sure, .. } | Meant::Named { is_sure, .. } => *is_sure,
        }
    }
}

impl<'a> Tables<'a> {
    /// `shared`: the services that are no more than a database of the others
    /// ([`crate::shared`]). `apart`: the migrations whose classes are in another
    /// service. `edges` are those between files, among others.
    pub fn new<'e>(
        ix: &Index<'a>,
        schema: &'a Schema,
        shared: &HashSet<&str>,
        apart: &Apart<'a>,
        edges: impl Iterator<Item = &'e EdgeRec>,
    ) -> Tables<'a> {
        let mut found = Tables {
            tables: Vec::new(),
            databases: Vec::new(),
            near: Near::new(),
            unclear: HashSet::new(),
            ids: HashSet::new(),
            schemas: HashSet::new(),
            perhaps_of: HashSet::new(),
            shared: shared.iter().map(|service| service.to_string()).collect(),
            imported: HashMap::new(),
        };
        for edge in edges.filter(|e| e.edge_type == EdgeType::Imports && !schema.databases.is_empty()) {
            let (Some(from), Some(to)) = (ix.file_by_id(&edge.from), ix.file_by_id(&edge.to)) else {
                continue;
            };
            if from.service != to.service && !shared.contains(to.service.as_str()) {
                found.imported.entry(&from.path).or_default().insert(&to.service);
            }
        }
        for database in &schema.databases {
            let database_id = database.id();
            let first = found.tables.len();
            let names: Vec<String> = database.tables.iter().map(|t| compared(&t.name)).collect();
            let mut of_last: HashMap<&str, usize> = HashMap::new();
            for name in &names {
                *of_last.entry(last_part(name)).or_insert(0) += 1;
            }
            let mut by_name: HashMap<String, InDatabase> = HashMap::new();
            for (at, name) in names.iter().enumerate() {
                let is_exact = true;
                let table = first + at;
                by_name.entry(name.clone()).or_insert(InDatabase { table, is_exact });
            }
            for (at, (table, name)) in database.tables.iter().zip(&names).enumerate() {
                let last = last_part(name);
                let guess = InDatabase {
                    table: first + at,
                    is_exact: false,
                };
                if of_last[last] == 1 {
                    by_name.entry(last.to_string()).or_insert(guess);
                }
                // `public.orders` is in no other schema; a bare `orders` is in the
                // one the program connects to, whatever it is called.
                match table.name.contains('.') {
                    _ if is_graph_name(name) => {}
                    true => found.schemas.extend(schema_of(name).map(str::to_string)),
                    false => {
                        by_name.entry(without_schema(last)).or_insert(guess);
                    }
                }
                let id = table_id_in(&database_id, &table.name);
                found.ids.insert(id.clone());
                found.tables.push(Described {
                    id,
                    table,
                    service: ix.file(&table.place.file).map_or("", |f| &f.service),
                });
            }
            for (last, tables) in of_last {
                if tables > 1 && !by_name.contains_key(last) {
                    found.unclear.insert(last.to_string());
                }
            }
            for (name, InDatabase { table, .. }) in &by_name {
                let Described { service, table: t, .. } = &found.tables[*table];
                found.near.add(name, service, &t.place.file, *table);
                if shared.contains(service) {
                    found.near.share(name, &t.place.file, *table);
                }
                for joined in apart.of_database(database) {
                    found.near.add_for(name, joined.service, &t.place.file, *table);
                    if !joined.is_sure {
                        found.perhaps_of.insert((*table, joined.service));
                    }
                }
            }
            found.databases.push(by_name);
        }
        found
    }

    /// Which table a read, a write or a model class means by `name`, written in
    /// the file at `path` of `service`.
    ///
    /// * Names are compared without case, without quotes and without the default
    ///   schemas `public`, `dbo` and `main`. With another schema in front a name
    ///   means the table of that schema. When no database writes that schema
    ///   anywhere, it can be the one the tables without a schema are in; that is
    ///   a guess. A name without one can also mean the only table of that name in
    ///   a schema of the database; that is a guess too.
    /// * Every database of the repository that has such a table is a candidate.
    /// * The only one in the service of the file is meant; without one in that
    ///   service, the only one of those that the services share
    ///   ([`crate::shared`]), when no other place of the repository has one.
    ///   Otherwise that of another service, as a guess: the own service can have a
    ///   database that nothing here describes. The service whose code the file
    ///   imports comes first, when one alone of these has such a table: a test fills
    ///   the database of what it calls.
    /// * Of several the nearest is meant, which is a guess: first those of the
    ///   same service, then those whose table is written in the folder that
    ///   shares the longest path with the file. So a database of another service
    ///   is never chosen when the own service has one.
    /// * Several that are equally near (a folder of migrations for each dialect)
    ///   are all meant, each as a guess. More than [`MOST_TIED`] of them say
    ///   nothing any more: which one is meant is not known then.
    /// * When no database has it, the table is one that only its name is known of.
    ///   The same when which one is meant is not known, and that is a guess.
    ///
    /// Sure is a choice that was none, of a table that is certain.
    pub fn meant<'n>(&'n self, name: &'n str, service: &str, path: &str) -> Meant<'n> {
        let nearest = self.nearest(name, service, path);
        let is_open = |(_, is_sure, whose): &(_, bool, Whose)| !is_sure && *whose != Whose::Service(service);
        let nearest = match &nearest {
            Some(hit) if is_open(hit) => self.of_imported(name, path).or(nearest),
            _ => nearest,
        };
        match nearest {
            Some((tables, is_sure, _)) if tables.len() <= MOST_TIED => Meant::Described { tables, is_sure },
            Some(_) => Meant::Named { name, is_sure: false },
            None => Meant::Named {
                name,
                is_sure: !self.unclear.contains(&compared(name)),
            },
        }
    }

    /// The nearest tables of the only service that has some, of those whose code the
    /// file at `path` imports.
    fn of_imported<'s>(&'s self, name: &str, path: &str) -> Option<(&'s [usize], bool, Whose<'s>)> {
        let services = self.imported.get(path).filter(|all| all.len() <= MOST_TIED)?;
        let of = |service: &&'s str| {
            let (tables, _, whose) = self.nearest(name, service, path)?;
            (whose == Whose::Service(service)).then_some((tables, false, whose))
        };
        let mut found = services.iter().filter_map(of);
        found.next().filter(|_| found.next().is_none())
    }

    /// The nearest tables, whether the name says which one is meant, and whose
    /// they are.
    fn nearest<'s>(&self, name: &str, service: &'s str, path: &str) -> Option<(&[usize], bool, Whose<'s>)> {
        let wanted = compared(name);
        let in_no_written_schema = || {
            let schema = schema_of(&wanted)?;
            let is_another = SCHEMAS_OF_PRODUCTS.contains(&schema) || self.schemas.contains(schema);
            let table = without_schema(last_part(&wanted));
            (!is_another).then(|| self.near.find(&table, service, path))?
        };
        let hit = self.near.find(&wanted, service, path).or_else(in_no_written_schema)?;
        let is_sure = hit.is_only
            && hit.whose != Whose::Any
            // Some database can have it in several schemas, and is not among these.
            && !(hit.whose == Whose::Shared && self.unclear.contains(&wanted))
            && hit.things.iter().all(|t| {
                let table = self.tables[*t].table;
                let is_of_service = hit.whose != Whose::Service(service) || !self.perhaps_of.contains(&(*t, service));
                table.certain && compared(&table.name) == wanted && is_of_service
            });
        Some((hit.things, is_sure, hit.whose))
    }

    /// Adds an edge of `user` to everything that is meant, and the node of a
    /// table that only its name is known of.
    pub fn touch(&self, user: &str, meant: &Meant, edge_type: EdgeType, prov: Prov, ev: Evidence, out: &mut Output) {
        match meant {
            Meant::Described { tables, is_sure } => {
                let prov = prov.unless_literal(*is_sure);
                for t in *tables {
                    out.add_edge(edge(user, &self.tables[*t].id, edge_type, prov, ev));
                }
            }
            Meant::Named { name, is_sure } => {
                // One table, whether the usual schema is written or not.
                let name = if compared(name).contains('.') {
                    name
                } else {
                    last_part(name)
                };
                let id = table_id(name);
                out.add_node(NodeRec::bare(&id, NodeLabel::DbTable, name, name, ""));
                out.add_edge(edge(user, &id, edge_type, prov.unless_literal(*is_sure), ev));
            }
        }
    }

    /// Whether a service is no more than a database of the others.
    pub fn is_shared(&self, service: &str) -> bool {
        self.shared.contains(service)
    }

    /// Whether a node stands for a table of a database, and not for a name.
    pub fn is_described(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Adds a node for each table, also for one that no code uses.
    pub fn add_nodes(&self, schema: &Schema, out: &mut Output) {
        let mut tables = self.tables.iter();
        for database in &schema.databases {
            let kind = database.id();
            for Described { id, table, service } in tables.by_ref().take(database.tables.len()) {
                let mut node = NodeRec::bare(id, NodeLabel::DbTable, &table.name, &table.name, &kind);
                node.file_path = table.place.file.clone();
                node.start_line = table.place.line;
                node.end_line = table.place.line;
                node.service = service.to_string();
                out.add_node(node);
            }
        }
    }

    /// Adds an edge from each table to the tables its foreign keys name: in its
    /// own database, or else in another one of the same service. Keys between
    /// the same two tables are one edge, with the surest of them as evidence and
    /// of equally sure ones the first.
    pub fn add_keys(&self, schema: &Schema, out: &mut Output) {
        let mut first = 0;
        for (names, database) in self.databases.iter().zip(&schema.databases) {
            for from in first..first + database.tables.len() {
                let mut found: BTreeMap<usize, (bool, Evidence)> = BTreeMap::new();
                for key in &self.tables[from].table.keys {
                    if key.kind != KeyKind::Foreign {
                        continue;
                    }
                    let place = place_of(self.tables[from].table, key);
                    let Some((tables, is_sure)) = self.referred(names, from, key, place.file, out) else {
                        continue;
                    };
                    for to in tables {
                        let known = found.entry(*to).or_insert((is_sure, place));
                        if is_sure && !known.0 {
                            *known = (is_sure, place);
                        }
                    }
                }
                for (to, (is_sure, place)) in found {
                    let (from, to) = (&self.tables[from].id, &self.tables[to].id);
                    out.add_edge(edge(from, to, EdgeType::RefersTo, Prov::written(is_sure), place));
                }
            }
            first += database.tables.len();
        }
    }

    /// Adds what the views read: an edge from where a view is written.
    pub fn add_views(&self, ix: &Index, sites: &[SchemaSite], out: &mut Output) {
        for site in sites {
            let SchemaOp::View { reads, .. } = &site.op else {
                continue;
            };
            if is_aside(&site.file_path, !site.step.is_empty()) || ix.sym(&site.symbol_id).is_none() {
                continue;
            }
            let service = ix.file(&site.file_path).map_or("", |f| &f.service);
            let place = Evidence::lines(&site.file_path, site.line, site.end_line);
            for name in reads {
                let meant = self.meant(name, service, &site.file_path);
                let prov = Prov::written(site.certain);
                self.touch(&site.symbol_id, &meant, EdgeType::ReadsFrom, prov, place, out);
            }
        }
    }

    /// The tables a foreign key points at, and whether that is certain. A key
    /// whose target is not found is counted.
    fn referred<'n>(
        &'n self,
        names: &'n HashMap<String, InDatabase>,
        from: usize,
        key: &Key,
        file: &str,
        out: &mut Output,
    ) -> Option<(&'n [usize], bool)> {
        // One that still names a class: the class of no table, or of several.
        let to = key.to.as_ref().filter(|to| !to.by_type);
        let Described { table, service, .. } = self.tables[from];
        let found = to.and_then(|to| {
            if let Some(InDatabase { table, is_exact }) = names.get(&compared(&to.table)) {
                let is_sure = *is_exact && self.tables[*table].table.certain;
                return Some((std::slice::from_ref(table), is_sure));
            }
            // A key stays in its database, and another service has its own. A class
            // can be one of the tables the services share, which nothing says.
            let (tables, is_sure, whose) = self.nearest(&to.table, service, file)?;
            let is_of_service = whose == Whose::Service(service);
            let is_class = table.models.iter().any(|class| class.file == table.place.file);
            let may_be_shared = whose == Whose::Shared && is_class;
            (is_of_service || may_be_shared).then_some((tables, is_sure && is_of_service))
        });
        match found {
            Some((tables, _)) if tables.len() > MOST_TIED => out.stats.add(EdgeType::RefersTo, AMBIGUOUS),
            Some((tables, is_sure)) => return Some((tables, is_sure && table.certain && !key.guessed)),
            None => out.stats.add(EdgeType::RefersTo, EXTERNAL),
        }
        None
    }
}

/// Where a key is written. A line counts only together with its own file: a key
/// without a line has that of its first column, and then the file of the column.
/// The line of the whole table is no line of a key: it is there when the reader
/// knows no better one.
fn place_of<'a>(table: &'a Table, key: &'a Key) -> Evidence<'a> {
    let or_own = |file: &'a str| {
        if file.is_empty() {
            table.place.file.as_str()
        } else {
            file
        }
    };
    let (file, of_table) = (or_own(&key.file), (table.place.file.as_str(), table.place.line));
    if key.line > 0 && (file, key.line) != of_table {
        return Evidence::line(file, key.line);
    }
    let first = key.columns.first();
    let column = first.and_then(|name| table.columns.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
    match column {
        Some(column) if column.line > 0 => Evidence::line(or_own(&column.file), column.line),
        _ => Evidence::line(&table.place.file, table.place.line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::schema::{ColumnDef, Place};

    /// A line of one file says nothing in another: what a later migration adds
    /// is shown there.
    #[test]
    fn a_key_is_shown_in_the_file_that_its_line_is_of() {
        let column = |name: &str, file: &str, line: i64| ColumnDef {
            name: name.into(),
            file: file.into(),
            line,
            ..ColumnDef::default()
        };
        let table = Table {
            columns: vec![column("a", "", 3), column("b", "2.sql", 7), column("c", "2.sql", 0)],
            place: Place {
                file: "1.sql".into(),
                line: 1,
                ..Place::default()
            },
            ..Table::default()
        };
        let shown = |column: &str, file: &str, line: i64| {
            let key = Key {
                columns: vec![column.into()],
                file: file.into(),
                line,
                ..Key::default()
            };
            let Evidence { file, start, .. } = place_of(&table, &key);
            (file.to_string(), start)
        };
        assert_eq!(shown("a", "3.sql", 9), ("3.sql".into(), 9));
        assert_eq!(shown("a", "", 9), ("1.sql".into(), 9));
        assert_eq!(shown("A", "", 0), ("1.sql".into(), 3));
        // Line 1 is where the table begins, which says less than its column.
        assert_eq!(shown("a", "", 1), ("1.sql".into(), 3));
        assert_eq!(shown("a", "3.sql", 1), ("3.sql".into(), 1));
        assert_eq!(shown("b", "", 0), ("2.sql".into(), 7));
        assert_eq!(shown("c", "", 0), ("1.sql".into(), 1));
        assert_eq!(shown("unknown", "", 0), ("1.sql".into(), 1));
    }
}
