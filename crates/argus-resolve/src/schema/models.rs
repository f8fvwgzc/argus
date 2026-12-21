//! The classes of a service that stand for tables: joined to the tables of its
//! migrations and snapshots, and the rest as a database of their own.
//!
//! One class can be spoken about in several places: where it is written, where
//! a context lists it, and where it is configured. All of them say something
//! about one table.

use super::classes::{
    class_name, is_about_another, without_guessed_ends, ClassId, Classes, ColumnList, FieldType, Included, Meant,
    Named, Nearest, MOST_TIED,
};
use super::order::folder_of;
use super::replay::{is_marker, place_of, Doubt, NewTable, Replay};
use super::Described;
use crate::shared::SHARED;
use crate::tables::{schema_of as schema_in, SCHEMAS_OF_PRODUCTS};
use argus_core::schema::{
    compared, is_graph_relation, last_part, Database, Place, SchemaOp, SchemaSite, SchemaSource, Table, TableDef,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

/// A table of a database that is described without the classes: which
/// database, and which of its tables.
type TableAt = (usize, usize);

/// What one place says about the table of a class.
#[derive(Clone, Copy)]
struct Said<'a> {
    site: &'a SchemaSite,
    def: &'a TableDef,
}

/// A class that stands for a table no migration or snapshot has.
struct Own<'a> {
    /// The place that gives the table its name.
    site: &'a SchemaSite,
    table: NewTable,
    doubts: Vec<(String, Doubt)>,
    places: Vec<Place>,
}

/// The classes of one service.
#[derive(Default)]
struct Service<'a> {
    paths: Vec<&'a str>,
    /// What changes a table that a class stands for, or is about none.
    steps: Vec<&'a SchemaSite>,
    /// By the name of the table.
    own: BTreeMap<String, Vec<Own<'a>>>,
    /// The name each file writes for a table -> the name that counts for that
    /// class; `None` when the class has several tables.
    written: HashMap<(&'a str, String), Option<String>>,
}

pub(super) struct Models<'a> {
    by_service: BTreeMap<&'a str, Service<'a>>,
    /// Class -> the name of its table, by service: for statements that name
    /// the class (`Entity<Order>().HasIndex(...)`).
    names: HashMap<&'a str, Named<'a, String>>,
    /// `service table` of every table that a migration or snapshot has.
    described: HashSet<String>,
    /// The classes of the whole repository with the name of their table.
    pub classes: Named<'a, String>,
}

fn in_service(service: &str, table: &str) -> String {
    format!("{service}\n{}", compared(table))
}

/// How much a place knows about the name of the table, the best first: the
/// name a configuration writes, the one written at the class, a name that is no
/// more than likely, and the name of the class itself.
fn weight_of_name(said: &Said) -> u8 {
    match (said.site.certain, is_about_another(said.def)) {
        (true, true) => 0,
        (true, false) => 1,
        _ if compared(&said.def.name) == class_name(&said.def.type_name).1.to_lowercase() => 3,
        _ => 2,
    }
}

/// The names of the table of one class, each with the places that give it. More
/// than one when two places know equally much and say something different.
fn names_of_table<'a>(said: &[Said<'a>]) -> BTreeMap<String, Vec<Said<'a>>> {
    let best = said.iter().map(weight_of_name).min();
    let mut names: BTreeMap<String, Vec<Said>> = BTreeMap::new();
    for one in said.iter().filter(|one| Some(weight_of_name(one)) == best) {
        names.entry(compared(&one.def.name)).or_default().push(*one);
    }
    names
}

/// The tables of migrations and snapshots, as a class looks for its own.
struct Tables<'a> {
    /// Migrations and snapshots apart: a class is in both when both have it.
    by_name: [Nearest<'a, TableAt>; 2],
    /// Tables with a schema, by their name without it.
    by_last_part: Nearest<'a, TableAt>,
    /// By the class a migration names. The name of these tables follows from
    /// that of the class.
    by_class: Nearest<'a, TableAt>,
}

impl<'a> Tables<'a> {
    /// `asked`: only tables that a class stands for have to be found.
    fn new(described: &[Described<'a>], asked: &HashSet<String>) -> Tables<'a> {
        let mut tables = Tables {
            by_name: [Nearest::new(), Nearest::new()],
            by_last_part: Nearest::new(),
            by_class: Nearest::new(),
        };
        for (d, found) in described.iter().enumerate() {
            let database = &found.finished.database;
            let side = usize::from(database.source != SchemaSource::Migration);
            for (t, table) in database.tables.iter().enumerate() {
                for service in &found.services {
                    let name = in_service(service, &table.name);
                    if asked.contains(&name) {
                        tables.by_name[side].add(&name, found.path, (d, t));
                    }
                    let of_product = |schema| SCHEMAS_OF_PRODUCTS.contains(&schema);
                    let last = in_service(service, last_part(&compared(&table.name)));
                    let has_schema = schema_in(&compared(&table.name)).is_some_and(|s| !of_product(s));
                    if has_schema && asked.contains(&last) {
                        tables.by_last_part.add(&last, "", (d, t));
                    }
                }
            }
            let of_classes = found.finished.classes.iter();
            for (class, t) in of_classes.filter(|(_, t)| found.finished.named_by_rule.contains(t)) {
                for service in &found.services {
                    let name = in_service(service, class);
                    tables.by_class.add(&name, found.path, (d, *t));
                }
            }
        }
        tables
    }

    /// The tables a class means with this name: those of its service, or else
    /// those that all services share. A class that writes no schema can have it
    /// from its base class or from the connection, so it also means the only table
    /// of that name in a schema, when the columns fit that one.
    fn named(&self, described: &[Described], service: &str, name: &str, said: &Said) -> Vec<TableAt> {
        let path = said.site.file_path.as_str();
        let is_fitting = |(d, t): &TableAt| {
            let columns = &described[*d].finished.database.tables[*t].columns;
            let names = columns.iter().flat_map(|c| [plain(&c.name), plain(&c.field)]);
            fits(said.def, &names.collect()) == Some(true)
        };
        let of = |service: &str| -> Vec<TableAt> {
            let wanted = in_service(service, name);
            let hits = self.by_name.iter().filter_map(|near| near.find(&wanted, path));
            let exact: Vec<TableAt> = hits
                .filter(|hit| hit.things.len() <= MOST_TIED)
                .flat_map(|hit| hit.things.iter().copied())
                .collect();
            if !exact.is_empty() {
                return exact;
            }
            let in_schema = self.by_last_part.find(&wanted, path);
            let only = in_schema.filter(|hit| hit.things.len() == 1 && hit.things.iter().all(is_fitting));
            only.map_or_else(Vec::new, |hit| hit.things.to_vec())
        };
        match of(service) {
            own if own.is_empty() => of(SHARED),
            own => own,
        }
    }

    /// The table a migration made for this class under a name that follows from
    /// a rule, when the class stands beside the folder of the migrations.
    fn of_class(&self, described: &[Described], service: &str, class: &str, path: &str) -> Option<TableAt> {
        let hit = self.by_class.find(&in_service(service, &class.to_lowercase()), path)?;
        let [(d, t)] = hit.things else { return None };
        let beside = folder_of(described[*d].path);
        let stands_there = beside.is_empty() || path.strip_prefix(beside).is_some_and(|rest| rest.starts_with('/'));
        stands_there.then_some((*d, *t))
    }
}

/// A column as it is compared: a setting of the connection can write
/// `supplierId` as `supplier_id`.
pub(super) fn plain(column: &str) -> String {
    column.trim().replace('_', "").to_lowercase()
}

/// Whether the table with these columns, which are [`plain`], can be the one that
/// a class stands for: it has at least half of those that the class writes. `id`
/// does not count, because every table has it. `None` when one of the two has no
/// other.
pub(super) fn fits(class: &TableDef, columns: &HashSet<String>) -> Option<bool> {
    let says_something = |name: &str| !name.is_empty() && name != "id";
    let written = class.columns.iter().filter(|c| c.certain).map(|c| plain(&c.name));
    let written: Vec<String> = written.filter(|name| says_something(name)).collect();
    if written.is_empty() || !columns.iter().any(|name| says_something(name)) {
        return None;
    }
    let there = written.iter().filter(|name| columns.contains(*name)).count();
    Some(2 * there >= written.len())
}

/// The columns a class says its table has and that nothing gives the table: a
/// migration is missing, or the class is not up to date. Which of the two is not
/// in the source, so the table stays what the migrations say. Nothing is said
/// when they may say more than was read.
fn not_in_table(said: &Said, table: &Table) -> Option<Place> {
    if !table.certain || !said.site.certain {
        return None;
    }
    let there: HashSet<String> = table
        .columns
        .iter()
        .flat_map(|c| [plain(&c.name), plain(&c.field)])
        .collect();
    let columns = said.def.columns.iter().filter(|c| c.certain);
    let missing: Vec<&str> = columns
        .map(|c| c.name.trim())
        .filter(|name| !name.is_empty() && !there.contains(&plain(name)))
        .collect();
    let why = format!(
        "the class {} has {} here, and the table {} does not",
        class_name(&said.def.type_name).1,
        missing.join(", "),
        table.name
    );
    (!missing.is_empty()).then(|| place_of(said.site, &why))
}

impl<'a> Models<'a> {
    /// Sorts the classes to the tables they stand for, and notes them there.
    pub fn new(
        sites: &[&'a SchemaSite],
        services: &HashMap<&'a str, &'a str>,
        classes: &Classes<'a>,
        wanted: &'a HashSet<String>,
        described: &mut [Described<'a>],
    ) -> Models<'a> {
        let mut models = Models {
            by_service: BTreeMap::new(),
            names: HashMap::new(),
            described: HashSet::new(),
            classes: Named::new(wanted),
        };
        let mut said: BTreeMap<(&str, ClassId), Vec<Said>> = BTreeMap::new();
        for (i, site) in sites.iter().enumerate() {
            if site.source != SchemaSource::Model {
                continue;
            }
            let service = services.get(site.file_path.as_str()).copied().unwrap_or("");
            let own = models.by_service.entry(service).or_default();
            own.paths.push(&site.file_path);
            match &site.op {
                SchemaOp::CreateTable(def) if !def.name.trim().is_empty() => {
                    let class = classes.class_of(i, def);
                    said.entry((service, class)).or_default().push(Said { site, def });
                }
                _ => own.steps.push(site),
            }
        }
        let mut asked: HashSet<String> = HashSet::new();
        for ((service, _), said) in &said {
            for service in [service, SHARED] {
                asked.extend(said.iter().map(|s| in_service(service, &s.def.name)));
            }
        }
        let tables = Tables::new(described, &asked);
        let mut renames: BTreeMap<TableAt, String> = BTreeMap::new();
        let mut unlike: Vec<(usize, Place)> = Vec::new();
        for ((service, class), said) in &said {
            let declared = match class {
                ClassId::Declared(i) => Some(sites[*i]),
                ClassId::Called(..) => None,
            };
            let class = class_name(&said[0].def.type_name).1;
            let places: Vec<Place> = match declared {
                Some(site) => vec![place_of(site, &said[0].def.type_name)],
                None => said.iter().map(|s| place_of(s.site, &s.def.type_name)).collect(),
            };
            let mut finals: Vec<String> = Vec::new();
            for (name, from) in names_of_table(said) {
                let first = from[0];
                let path = declared.unwrap_or(first.site).file_path.as_str();
                let mut found = Vec::new();
                for one in &from {
                    found.extend(tables.named(described, service, &name, one));
                }
                if found.is_empty() && first.site.certain {
                    // The class writes the name that the migration did not.
                    if let Some(at) = tables.of_class(described, service, class, path) {
                        renames.insert(at, first.def.name.trim().to_string());
                        found.push(at);
                    }
                } else if first.site.certain {
                    for at in &found {
                        renames.insert(*at, described[at.0].finished.database.tables[at.1].name.clone());
                    }
                }
                for (d, t) in &found {
                    let table = &mut described[*d].finished.database.tables[*t];
                    table.models.extend(places.iter().cloned());
                    unlike.extend(from.iter().filter_map(|one| Some((*d, not_in_table(one, table)?))));
                    if !name.contains('.') && compared(&table.name).ends_with(&format!(".{name}")) {
                        let why = format!(
                            "the class {class} writes no schema, and is taken for {} because no other table has that name",
                            table.name
                        );
                        unlike.push((*d, place_of(first.site, &why)));
                    }
                }
                let table = found.first().map(|at| {
                    let name = || described[at.0].finished.database.tables[at.1].name.clone();
                    renames.get(at).cloned().unwrap_or_else(name)
                });
                if table.is_none() {
                    let own = models.by_service.entry(service).or_default();
                    let table = own_table(first, said, classes, &places);
                    own.own.entry(name).or_default().push(table);
                }
                finals.push(table.unwrap_or_else(|| first.def.name.trim().to_string()));
            }
            models.note_names(service, declared, said, &finals, classes, wanted);
        }
        for (d, place) in unlike {
            described[d].finished.database.unread.push(place);
        }
        for (d, found) in described.iter_mut().enumerate() {
            let of_this = renames.range((d, 0)..(d + 1, 0)).map(|((_, t), name)| (*t, name));
            give_written_names(found, of_this);
            for table in &mut found.finished.database.tables {
                let services = found.services.iter();
                models.described.extend(services.map(|s| in_service(s, &table.name)));
                table.models.sort();
                table.models.dedup();
            }
        }
        models
    }

    /// Notes under which names the files speak about a class, and what its table
    /// is called.
    fn note_names(
        &mut self,
        service: &'a str,
        declared: Option<&'a SchemaSite>,
        said: &[Said<'a>],
        finals: &[String],
        classes: &Classes<'a>,
        wanted: &'a HashSet<String>,
    ) {
        let own = self.by_service.entry(service).or_default();
        let names = self.names.entry(service).or_insert_with(|| Named::new(wanted));
        for one in said {
            let name = compared(&one.def.name);
            let same = finals.iter().find(|f| compared(f) == name);
            let only = finals.first().filter(|_| finals.len() == 1);
            let table = same.or(only).cloned();
            own.written
                .entry((&one.site.file_path, name))
                .and_modify(|known| {
                    if *known != table {
                        *known = None;
                    }
                })
                .or_insert(table);
        }
        let type_name = said[0].def.type_name.as_str();
        let paths = said.iter().map(|s| s.site).chain(declared);
        for path in paths.map(|s| s.file_path.as_str()) {
            let family = classes.families.of(path);
            for table in finals {
                names.add(family, type_name, path, table.clone());
                self.classes.add(family, type_name, path, table.clone());
            }
        }
    }

    /// The database of each service for the classes whose table nothing else
    /// describes.
    pub fn databases(&mut self, classes: &Classes<'a>, described: &[Described<'a>]) -> Vec<Described<'a>> {
        let mut enums: HashSet<String> = HashSet::new();
        for found in described {
            for service in &found.services {
                let names = found.finished.database.enums.iter();
                enums.extend(names.map(|e| in_service(service, &e.name)));
            }
        }
        let by_service = std::mem::take(&mut self.by_service);
        let mut found: Vec<Described> = by_service
            .into_iter()
            .map(|(service, own)| self.database(service, own, classes, &enums))
            .collect();
        // Two services in one folder: the folder alone does not tell them apart.
        let mut named: HashMap<String, usize> = HashMap::new();
        for d in &found {
            *named.entry(d.finished.database.name.clone()).or_insert(0) += 1;
        }
        for d in &mut found {
            let name = &mut d.finished.database.name;
            if named[name.as_str()] > 1 {
                *name = match name.as_str() {
                    "" => d.services.concat(),
                    folder => format!("{folder} ({})", d.services.concat()),
                };
            }
        }
        found
    }

    fn database(
        &self,
        service: &'a str,
        own: Service<'a>,
        classes: &Classes<'a>,
        enums: &HashSet<String>,
    ) -> Described<'a> {
        let mut replay = Replay::of_classes();
        let mut places: HashMap<String, Vec<Place>> = HashMap::new();
        let names: HashSet<String> = own.own.keys().cloned().collect();
        for (name, of_table) in own.own {
            let found = of_table.iter().flat_map(|own| own.places.iter().cloned()).collect();
            places.insert(name, found);
            create(&mut replay, of_table);
        }
        let is_described = |table: &str| {
            let mut services = [service, SHARED].into_iter();
            !names.contains(&compared(table))
                && services.any(|service| self.described.contains(&in_service(service, table)))
        };
        let is_enum = |name: &str| {
            let mut services = [service, SHARED].into_iter();
            services.any(|service| enums.contains(&in_service(service, name)))
        };
        // The columns first: a step can be about one of them.
        for site in &own.steps {
            let SchemaOp::OfType {
                type_name,
                columns,
                keys,
            } = &site.op
            else {
                continue;
            };
            let path = site.file_path.as_str();
            let family = classes.families.of(path);
            let meant = match self.names.get(service) {
                Some(names) => names.meant(family, type_name, path),
                None => Meant::Nothing,
            };
            let why = match meant {
                // The migrations and snapshots say what that table has.
                Meant::One(table) if is_described(&table) => continue,
                Meant::One(table) => {
                    replay.give(site, &table, columns, keys);
                    continue;
                }
                Meant::Open => "which is there more than once",
                Meant::Nothing => "for which no table was found",
            };
            let why = format!(
                "{} belongs to the table of the class {type_name}, {why}",
                named(&site.op)
            );
            replay.unread.push(place_of(site, &why));
        }
        for site in &own.steps {
            match &site.op {
                SchemaOp::OfType { .. } => continue,
                SchemaOp::CreateEnum { name, .. } if is_enum(name) => continue,
                op if is_marker(op) => continue,
                _ => {}
            }
            let mut site: SchemaSite = (*site).clone();
            if let Some(name) = table_of(&mut site.op).filter(|name| !name.is_empty()) {
                let path = site.file_path.as_str();
                let table = match own.written.get(&(path, compared(name))) {
                    Some(Some(table)) => table.clone(),
                    Some(None) => {
                        let why = format!("a change of {name}, whose class has several tables");
                        replay.unread.push(place_of(&site, &why));
                        continue;
                    }
                    None => self.name_for(service, classes, path, name),
                };
                if is_described(&table) {
                    // The migrations and snapshots say what that table has.
                    if let SchemaOp::Unread { why, .. } = &site.op {
                        replay.unread.push(place_of(&site, why));
                    }
                    continue;
                }
                *name = table;
            }
            replay.run(&site, true, |_| Included::default());
        }
        let mut finished = replay.finish();
        for table in &mut finished.database.tables {
            table.models = places.remove(&compared(&table.name)).unwrap_or_default();
            table.models.sort();
            table.models.dedup();
        }
        finished.database.name = common_folder(own.paths.into_iter()).to_string();
        finished.database.source = SchemaSource::Model;
        Described {
            finished,
            services: vec![service],
            path: "",
        }
    }

    /// The table that a statement in the file at `path` is about: the one of
    /// the class, when `written` is a class, or else the table itself.
    fn name_for(&self, service: &str, classes: &Classes<'a>, path: &str, written: &str) -> String {
        let names = self.names.get(service);
        match names.map(|names| names.meant(classes.families.of(path), written, path)) {
            Some(Meant::One(table)) => table,
            _ => written.to_string(),
        }
    }
}

/// Gives tables that a migration named after their class the name that the
/// class writes. With it nothing about them is in doubt.
fn give_written_names<'n>(found: &mut Described, names: impl Iterator<Item = (usize, &'n String)>) {
    let Database { tables, .. } = &mut found.finished.database;
    let mut now: HashMap<String, &String> = HashMap::new();
    for (t, name) in names {
        if !found.finished.named_by_rule.contains(&t) {
            continue;
        }
        let taken = tables
            .iter()
            .enumerate()
            .any(|(other, table)| other != t && compared(&table.name) == compared(name));
        if taken {
            continue;
        }
        tables[t].certain = true;
        if tables[t].name != *name {
            let old = std::mem::replace(&mut tables[t].name, name.clone());
            now.insert(compared(&old), name);
        }
    }
    for key in tables.iter_mut().flat_map(|t| &mut t.keys) {
        if let Some(to) = key.to.as_mut().filter(|to| !to.by_type) {
            if let Some(name) = now.get(&compared(&to.table)) {
                to.table = name.to_string();
            }
        }
    }
}

/// The table of one class, from everything that is said about it. `first` gives
/// it its name.
fn own_table<'a>(first: Said<'a>, said: &[Said<'a>], classes: &Classes<'a>, places: &[Place]) -> Own<'a> {
    // The class itself knows the order of its columns.
    let mut said = said.to_vec();
    said.sort_by_key(|one| is_about_another(one.def));
    let mut columns = ColumnList::default();
    let mut keys = Vec::new();
    let mut complete = true;
    let mut comment = first.def.comment.clone();
    for Said { site, def } in said {
        let mut included = classes.included(def, &site.file_path);
        let ends = std::mem::take(&mut included.ends);
        let mut one = NewTable::new(site, def, included);
        one.keys = ends.of(one.keys);
        let mut own = ColumnList::default();
        own.extend(one.columns);
        columns.fill(own.list);
        keys.extend(one.keys);
        complete &= one.complete;
        if comment.is_empty() {
            comment = one.comment;
        }
    }
    // A table nothing is known about but its name.
    complete &= !(columns.list.is_empty() && is_about_another(first.def));
    let doubt = |data_type: &str, path: &str| match classes.field_type(data_type, path) {
        FieldType::Plain => None,
        FieldType::Table => Some(Doubt::Relation),
        FieldType::Class => Some(Doubt::Parts),
    };
    let fields = columns.list.iter().filter(|c| !c.certain && !c.data_type.is_empty());
    let doubts = fields.filter_map(|c| Some((c.name.clone(), doubt(&c.data_type, &c.file)?)));
    Own {
        site: first.site,
        doubts: doubts.collect(),
        places: places.to_vec(),
        table: NewTable {
            name: first.def.name.trim().to_string(),
            class: first.def.type_name.clone(),
            comment,
            if_missing: false,
            columns: columns.list,
            keys,
            complete,
        },
    }
}

/// Creates one table from all the classes that stand for it. The one that says
/// the most counts. When another has more columns they are added, and then
/// nothing says that the table has them all.
fn create(replay: &mut Replay, mut of_table: Vec<Own>) {
    let size = |i: &usize| of_table[*i].table.columns.len();
    let most = (0..of_table.len()).max_by_key(|i| (of_table[*i].site.certain, size(i), Reverse(*i)));
    let Some(most) = most else { return };
    let Own {
        site,
        mut table,
        mut doubts,
        ..
    } = of_table.remove(most);
    let mut columns = ColumnList::default();
    columns.extend(std::mem::take(&mut table.columns));
    for other in of_table {
        table.complete &= !columns.fill(other.table.columns);
        table.keys.extend(other.table.keys);
        doubts.extend(other.doubts);
    }
    table.columns = columns.list;
    if is_graph_relation(&table.name) {
        without_guessed_ends(&mut table.keys);
    }
    replay.create(site, table, &doubts);
}

/// What a site gives to the table of another class.
fn named(op: &SchemaOp) -> String {
    let SchemaOp::OfType { columns, keys, .. } = op else {
        return String::new();
    };
    let mut names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    if names.is_empty() {
        names.extend(keys.iter().flat_map(|k| k.columns.iter().map(String::as_str)));
    }
    match names.as_slice() {
        [one] => format!("the column {one}"),
        names => format!("the columns {}", names.join(", ")),
    }
}

/// The table a statement names.
pub(super) fn table_of(op: &mut SchemaOp) -> Option<&mut String> {
    match op {
        SchemaOp::DropTable { table }
        | SchemaOp::RenameTable { table, .. }
        | SchemaOp::AddColumn { table, .. }
        | SchemaOp::DropColumn { table, .. }
        | SchemaOp::RenameColumn { table, .. }
        | SchemaOp::ChangeColumn { table, .. }
        | SchemaOp::AddKey { table, .. }
        | SchemaOp::DropKey { table, .. }
        | SchemaOp::Comment { table, .. }
        | SchemaOp::Unread { table, .. } => Some(table),
        SchemaOp::CreateTable(_)
        | SchemaOp::CreateEnum { .. }
        | SchemaOp::AddEnumValue { .. }
        | SchemaOp::DropEnum { .. }
        | SchemaOp::Mixin { .. }
        | SchemaOp::OfType { .. }
        | SchemaOp::View { .. }
        | SchemaOp::CreateExtension { .. }
        | SchemaOp::DropExtension { .. } => None,
    }
}

/// The folder that holds all the files.
fn common_folder<'a>(mut paths: impl Iterator<Item = &'a str>) -> &'a str {
    let mut common = folder_of(paths.next().unwrap_or(""));
    for path in paths {
        while !(common.is_empty() || path.strip_prefix(common).is_some_and(|rest| rest.starts_with('/'))) {
            common = folder_of(common);
        }
    }
    common
}
