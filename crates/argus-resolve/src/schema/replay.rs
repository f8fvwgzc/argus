//! Runs the statements of one database one after the other.
//!
//! Tables, columns and enums are kept by their place in a list, and a key holds
//! those places and not names. So a rename is one change, whatever points at
//! the table or column, and nothing has to be searched for.

use super::classes::{class_name, Included};
use super::words::{pieces, Piece};
use argus_core::schema::{
    compared, is_graph_name, last_part, ColumnDef, Database, EnumDef, Extension, Key, KeyKind, Place, Reference,
    SchemaOp, SchemaSite, SchemaSource, Table, TableDef,
};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Default)]
pub(super) struct Replay {
    tables: Vec<TableState>,
    /// The tables that are there, by [`compared`] name.
    by_name: HashMap<String, usize>,
    /// The same tables by their name without a schema.
    by_last: HashMap<String, BTreeSet<usize>>,
    /// Class, in small letters -> the tables it was given as the class of.
    by_class: HashMap<String, BTreeSet<usize>>,
    /// The same for a class that got another name since its table was created.
    other_classes: HashMap<String, usize>,
    /// Name -> keys that have it or get it from the database.
    key_names: HashMap<String, Vec<(usize, usize)>>,
    /// How many keys without a name would get this one.
    implied: HashMap<String, usize>,
    /// Name of a table that is not there -> the references to it.
    waiting: HashMap<String, Vec<(usize, usize)>>,
    /// The tables that were dropped, in this order.
    dropped: Vec<usize>,
    /// Name -> the tables that had it and were dropped, while no other has it.
    free: HashMap<String, Vec<usize>>,
    enums: Vec<EnumState>,
    enum_names: HashMap<String, usize>,
    /// The extensions that are there, in the order they came.
    extensions: Vec<Extension>,
    /// The tables are those of classes: a class can say one thing twice, at
    /// itself and where it is configured, and its rules give way to what is
    /// written.
    of_classes: bool,
    pub unread: Vec<Place>,
}

struct TableState {
    /// Without its columns and keys, which are below.
    table: Table,
    columns: Vec<ColumnState>,
    column_names: HashMap<String, usize>,
    keys: Vec<KeyState>,
    /// The names its keys have here, also those only this table knows
    /// (MySQL calls an index without a name like its first column).
    key_names: HashMap<String, usize>,
    primary: Option<usize>,
    references: usize,
    /// The keys that do not start with a column.
    keys_over_text: Vec<usize>,
    /// Some column has another name than the field behind it.
    has_fields: bool,
    /// Once it is dropped: the table that got its name.
    successor: Option<Successor>,
    is_there: bool,
    created: bool,
    /// Its name follows from that of its class. Nothing else about it is in
    /// doubt as long as [`Table::certain`] holds.
    named_by_rule: bool,
    /// The file that created it, when nothing says where that file stands in
    /// the chain.
    unplaced: Option<String>,
}

struct ColumnState {
    def: ColumnDef,
    is_there: bool,
    /// The enum its type names.
    of_enum: Option<usize>,
    /// The keys over it.
    keys: Vec<usize>,
    /// The field behind it is of a class, so it is no column unless a statement
    /// says so.
    doubt: Option<Doubt>,
}

/// A field whose type is a class of the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Doubt {
    /// The class has a table: the field is the way to its row, and the column
    /// of the key is another one.
    Relation,
    /// The columns of the class may be in this table, under names nobody wrote.
    Parts,
}

struct KeyState {
    key: Key,
    over: Vec<Expression>,
    condition: Expression,
    to: Option<Target>,
    is_there: bool,
}

/// What a key is over: one column, or an expression with columns in it.
type Expression = Vec<Piece>;

enum Target {
    Table {
        table: usize,
        columns: Vec<Expression>,
    },
    /// A table that was never there, as far as it was read.
    Name,
    Class,
}

/// A table that took the place of another, and what each column of the other is
/// in it: `None` for one that was dropped before.
#[derive(Clone)]
struct Successor {
    table: usize,
    columns: Vec<Option<Piece>>,
}

struct EnumState {
    def: EnumDef,
    known: HashSet<String>,
    is_there: bool,
    renamed: bool,
}

/// A reference that names a class no statement of this database created a
/// table for, as the place of its table and key in the finished database.
pub(super) struct OpenReference {
    pub table: usize,
    pub key: usize,
    pub file: String,
}

/// What a replay leaves.
pub(super) struct Finished {
    pub database: Database,
    pub open: Vec<OpenReference>,
    /// (class in small letters, table in the database) for tables that were
    /// given a class.
    pub classes: Vec<(String, usize)>,
    /// The tables whose name follows from that of their class, and about which
    /// nothing else is in doubt.
    pub named_by_rule: HashSet<usize>,
}

/// What was said about a table before it was created.
struct Before {
    table: Table,
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
}

/// The table a statement creates. Its columns and keys name the file they are
/// written in.
pub(super) struct NewTable {
    pub name: String,
    pub class: String,
    pub comment: String,
    pub if_missing: bool,
    pub columns: Vec<ColumnDef>,
    pub keys: Vec<Key>,
    /// False when it may have more than that.
    pub complete: bool,
}

impl NewTable {
    /// What one statement says, with what the classes it names bring.
    pub fn new(site: &SchemaSite, def: &TableDef, included: Included) -> NewTable {
        let mut columns = included.columns;
        columns.extend(def.columns.iter().map(|c| column_at(site, c)));
        let mut keys = included.keys;
        keys.extend(def.keys.iter().map(|k| key_at(site, k)));
        NewTable {
            name: def.name.trim().to_string(),
            class: def.type_name.clone(),
            comment: def.comment.clone(),
            if_missing: def.if_missing,
            columns,
            keys,
            complete: !included.open,
        }
    }
}

/// The type of a column with the size of another: `string` and `text(40)` are
/// `string(40)`.
fn with_size(data_type: &str, sized: &str) -> Option<String> {
    let base = data_type.split('(').next().filter(|base| !base.trim().is_empty())?;
    Some(format!("{}{}", base.trim_end(), &sized[sized.find('(')?..]))
}

/// A column with the place it is written at.
pub(super) fn column_at(site: &SchemaSite, column: &ColumnDef) -> ColumnDef {
    let mut column = column.clone();
    column.file.clone_from(&site.file_path);
    if column.line == 0 {
        column.line = site.line;
    }
    column
}

/// A key with the place it is written at.
pub(super) fn key_at(site: &SchemaSite, key: &Key) -> Key {
    let mut key = key.clone();
    key.file.clone_from(&site.file_path);
    if key.line == 0 {
        key.line = site.line;
    }
    key
}

pub(super) fn place_of(site: &SchemaSite, what: &str) -> Place {
    Place {
        file: site.file_path.clone(),
        line: site.line,
        what: what.to_string(),
    }
}

impl Replay {
    pub fn with_unread(unread: Vec<Place>) -> Replay {
        Replay {
            unread,
            ..Replay::default()
        }
    }

    pub fn of_classes() -> Replay {
        Replay {
            of_classes: true,
            ..Replay::default()
        }
    }

    /// Runs one statement. `placed`: a number or a step says where its file
    /// stands in the chain. `included` gives what a class named by a new table
    /// brings.
    pub fn run<'s>(&mut self, site: &'s SchemaSite, placed: bool, included: impl FnOnce(&'s TableDef) -> Included) {
        if is_marker(&site.op) {
            return;
        }
        let table = table_of(&site.op);
        if table.is_some_and(|table| table.trim().is_empty()) {
            self.unread(At::new(site, placed), "a change of a table whose name is not known");
            return;
        }
        let certain = site.certain || table.is_some_and(|table| self.names_a_class(site, table));
        let at = At {
            certain,
            ..At::new(site, placed)
        };
        match &site.op {
            SchemaOp::CreateTable(def) => {
                let included = match self.like(site, def) {
                    Some(columns) => Included {
                        columns,
                        ..Included::default()
                    },
                    None => included(def),
                };
                // Its columns are known, but its name is made from that of the class.
                let named_by_rule = !site.certain && !def.type_name.is_empty() && !def.name.trim().is_empty();
                let at = At {
                    certain: site.certain || named_by_rule,
                    ..at
                };
                let Some(t) = self.create_table(at, NewTable::new(site, def, included)) else {
                    return;
                };
                self.tables[t].named_by_rule |= named_by_rule;
                let class = class_name(&def.type_name).1.to_lowercase();
                if !class.is_empty() {
                    self.other_classes.remove(&class);
                    self.by_class.entry(class).or_default().insert(t);
                }
            }
            SchemaOp::DropTable { table } => self.drop_table(at, table),
            SchemaOp::RenameTable { table, to } => self.rename_table(at, table, to),
            SchemaOp::AddColumn { table, column } => self.add_column(at, table, column),
            SchemaOp::DropColumn { table, column } => self.drop_column(at, table, column),
            SchemaOp::RenameColumn { table, column, to } => self.rename_column(at, table, column, to),
            SchemaOp::ChangeColumn {
                table,
                column,
                data_type,
                nullable,
                default,
            } => {
                // In code only the type can be in doubt: a length is written where
                // the class with the type is not read.
                let is_guess = self.of_classes && !at.certain;
                let at = At {
                    certain: at.certain || is_guess,
                    ..at
                };
                let t = self.changed(at, table);
                self.order_matters(at, t);
                let Some(c) = self.column(at, t, column) else { return };
                let mut data_type = data_type.clone();
                if is_guess {
                    let def = &mut self.tables[t].columns[c].def;
                    let sized = data_type.as_deref().and_then(|guess| with_size(&def.data_type, guess));
                    def.certain &= sized.is_some();
                    data_type = sized.or(data_type);
                }
                let of_enum = data_type.as_deref().map(|d| self.enum_of(d));
                let column = &mut self.tables[t].columns[c];
                if let (Some(data_type), Some(of_enum)) = (data_type, of_enum) {
                    column.def.data_type = data_type;
                    column.of_enum = of_enum;
                }
                column.def.nullable = nullable.or(column.def.nullable);
                if let Some(default) = default {
                    column.def.default = (!default.is_empty()).then(|| default.clone());
                }
            }
            SchemaOp::AddKey { table, key } => {
                let mut key = key_at(site, key);
                key.guessed |= !at.certain;
                self.add_key_to(at, table, key);
            }
            SchemaOp::DropKey { table, name } => self.drop_key(at, table, name),
            SchemaOp::CreateEnum { name, values } => self.create_enum(at, name, values),
            SchemaOp::AddEnumValue { name, value } => match self.enum_names.get(&compared(name)) {
                Some(&e) => {
                    if self.enums[e].known.insert(value.clone()) {
                        self.enums[e].def.values.push(value.clone());
                    }
                }
                None => self.unread(at, &format!("a value for the enum {name}, which nothing creates")),
            },
            SchemaOp::DropEnum { name } => {
                // One that may still be there stays.
                if site.certain {
                    if let Some(e) = self.enum_names.remove(&compared(name)) {
                        self.enums[e].is_there = false;
                    }
                }
            }
            SchemaOp::Comment { table, column, text } => {
                let t = self.table(at, table);
                if column.is_empty() {
                    self.tables[t].table.comment = text.clone();
                } else {
                    let Some(c) = self.column(at, t, column) else { return };
                    self.tables[t].columns[c].def.comment = text.clone();
                }
            }
            SchemaOp::CreateExtension { name, schema } => {
                let there = self.extensions.iter().any(|e| compared(&e.name) == compared(name));
                // One that may not be there is left out.
                if !there && at.certain && !name.trim().is_empty() {
                    self.extensions.push(Extension {
                        name: name.trim().to_string(),
                        schema: schema.trim().to_string(),
                        file: site.file_path.clone(),
                        line: site.line,
                    });
                }
            }
            SchemaOp::DropExtension { name } => {
                // One that may still be there stays.
                if at.certain {
                    self.extensions.retain(|e| compared(&e.name) != compared(name));
                }
            }
            // Looked up by the classes that name it.
            SchemaOp::Mixin { .. } => {}
            // No table ([`super::no_tables`]).
            SchemaOp::View { .. } => {}
            // Given to a table by `Replay::give`, once its class is found.
            SchemaOp::OfType { .. } => {}
            SchemaOp::Unread { table, why } => {
                self.unread(at, why);
                let is_enum = self.enum_names.contains_key(&compared(table));
                if !table.trim().is_empty() && !(is_enum && self.find(table).is_none()) {
                    let t = self.table(at, table);
                    self.tables[t].table.certain = false;
                }
            }
        }
    }

    /// Creates the table of a class. Who refers to the class finds it outside,
    /// among the classes of the whole repository. `doubts` are the columns that
    /// may be none.
    pub fn create(&mut self, site: &SchemaSite, new: NewTable, doubts: &[(String, Doubt)]) {
        let Some(t) = self.create_table(At::new(site, true), new) else {
            return;
        };
        for (column, doubt) in doubts {
            if let Some(c) = self.tables[t].column_called(column) {
                let column = &mut self.tables[t].columns[c];
                // What a key is over is a column, whatever its type is called.
                column.doubt = column.keys.is_empty().then_some(*doubt);
            }
        }
    }

    /// Gives a table the columns and keys that another class says it has. Both
    /// sides of a relation can say the same; the one with the type counts then.
    pub fn give(&mut self, site: &SchemaSite, table: &str, columns: &[ColumnDef], keys: &[Key]) {
        let at = At::new(site, true);
        let Some((t, _)) = self.find(table) else { return };
        for column in columns {
            let mut column = column_at(site, column);
            column.certain &= at.certain;
            match self.tables[t].find_column(&column.name) {
                Some(c) => {
                    let there = &mut self.tables[t].columns[c];
                    there.doubt = None;
                    if there.def.data_type.is_empty() {
                        there.def.data_type = column.data_type;
                    } else {
                        there.def.certain &= !contradict(&there.def, &column);
                    }
                }
                None => self.put_column(t, column),
            }
            self.touch(at, t);
        }
        for key in keys {
            let mut key = key_at(site, key);
            key.guessed |= !at.certain;
            let missing = key.columns.iter().find(|c| self.tables[t].find_column(c).is_none());
            if let Some(missing) = missing {
                // The other class was read, so it would be there.
                let name = &self.tables[t].table.name;
                let why = format!("a key of {name} is over {missing}, which its class does not have");
                self.unread(at, &why);
                continue;
            }
            if matches!(self.key_there(t, &key), KeyThere::No) {
                self.touch(at, t);
            }
            self.add_key(t, key);
        }
    }

    /// The names of all tables that a statement created, also of those that are
    /// gone, as they are compared.
    pub fn created(&self) -> HashSet<String> {
        let created = self.tables.iter().filter(|t| t.created);
        created.map(|t| compared(&t.table.name)).collect()
    }

    /// True when the statements need nothing that they do not create.
    pub fn is_whole(&self) -> bool {
        !self.tables.is_empty() && self.tables.iter().all(|t| t.created) && self.waiting.is_empty()
    }

    /// For the definition of a table in a file beside the migrations, when no
    /// migration creates the table and these create all others.
    pub fn is_only_beside(&mut self, site: &SchemaSite, def: &TableDef) {
        let Some(&t) = self.by_name.get(&compared(&def.name)) else {
            return;
        };
        self.tables[t].table.certain = false;
        let why = format!("the table {} is here, and no migration creates it", def.name.trim());
        self.unread.push(place_of(site, &why));
    }

    /// Adds what the definition of a table in a file beside the migrations knows
    /// about the table they create: its class, the fields behind its columns, and
    /// that the two are not the same.
    pub fn compare(&mut self, site: &SchemaSite, def: &TableDef, columns: &[ColumnDef]) {
        let name = def.name.trim();
        let Some(&t) = self.by_name.get(&compared(name)) else {
            let why = format!("the table {name} is here, and the migrations take it away");
            self.unread.push(place_of(site, &why));
            return;
        };
        let state = &mut self.tables[t];
        let mut missing = Vec::new();
        for column in columns.iter().chain(&def.columns) {
            let wanted = column.name.trim().to_lowercase();
            match state.column_called(&wanted) {
                Some(c) => {
                    let there = &mut state.columns[c].def;
                    if there.field.is_empty() {
                        there.field.clone_from(&column.field);
                    }
                    state.has_fields |= !column.field.is_empty();
                }
                // One that a migration took away is gone.
                None if state.columns.iter().any(|c| c.def.name.to_lowercase() == wanted) => {}
                None => missing.push(column.name.trim()),
            }
        }
        if !missing.is_empty() {
            state.table.certain = false;
            let why = format!("{name} has {} here, and no migration adds it", missing.join(", "));
            self.unread.push(place_of(site, &why));
        }
        let class = class_name(&def.type_name).1.to_lowercase();
        if !class.is_empty() {
            self.tables[t].table.models.push(place_of(site, &def.type_name));
            self.by_class.entry(class).or_default().insert(t);
        }
    }

    fn unread(&mut self, at: At, why: &str) {
        self.unread.push(place_of(at.site, why));
    }

    // -- tables -------------------------------------------------------------

    /// The table a statement names, and whether the name says so. A name
    /// without a schema can be the one table of that name in a schema (a search
    /// path), which is a guess.
    fn find(&self, name: &str) -> Option<(usize, bool)> {
        let wanted = compared(name);
        if let Some(&t) = self.by_name.get(&wanted) {
            return Some((t, true));
        }
        // A label or relationship type has no schema, and no class gives it.
        if wanted.contains('.') || is_graph_name(&wanted) {
            return None;
        }
        let Some(same) = self.by_last.get(&wanted).filter(|same| !same.is_empty()) else {
            return Some((self.by_rule(&wanted)?, true));
        };
        let only = same.iter().next().filter(|_| same.len() == 1)?;
        Some((*only, false))
    }

    /// The one table a class stands for.
    fn of_class(&self, class: &str) -> Option<usize> {
        let class = class.to_lowercase();
        let there = |t: &&usize| self.tables[**t].is_there;
        let mut found = self.by_class.get(&class).into_iter().flatten().filter(there);
        match (found.next(), found.next()) {
            (Some(only), None) => Some(*only),
            (None, _) => self.other_classes.get(&class).filter(there).copied(),
            _ => None,
        }
    }

    /// The table of the class that `name` is made from (`shop_order` from the
    /// class `Order`). Steps that name a class and not its table come with such
    /// a name, also when the table got another one in an earlier file.
    fn by_rule(&self, name: &str) -> Option<usize> {
        if self.by_class.is_empty() || is_graph_name(name) {
            return None;
        }
        let starts = name.match_indices('_').map(|(at, _)| at + 1);
        std::iter::once(0)
            .chain(starts)
            .find_map(|start| self.of_class(&name[start..]))
    }

    /// True for a statement whose only doubt is the name of its table, when
    /// that name leads to the table of a class.
    fn names_a_class(&self, site: &SchemaSite, table: &str) -> bool {
        site.source == SchemaSource::Migration
            && match self.by_name.get(&compared(table)) {
                Some(t) => self.tables[*t].named_by_rule,
                None => self.by_rule(&compared(table)).is_some(),
            }
    }

    /// The table a statement is about. One that nothing created is made, so
    /// that it is known, and is not certain.
    fn table(&mut self, at: At, name: &str) -> usize {
        match self.find(name) {
            Some((t, sure)) => {
                self.tables[t].table.certain &= sure && at.certain;
                t
            }
            None => {
                let table = Table {
                    name: name.trim().to_string(),
                    place: place_of(at.site, ""),
                    ..Table::default()
                };
                let t = self.insert(TableState::new(table));
                self.enter(t);
                t
            }
        }
    }

    /// [`Replay::table`] for a statement that changes it.
    fn changed(&mut self, at: At, name: &str) -> usize {
        let t = self.table(at, name);
        self.touch(at, t);
        t
    }

    fn touch(&mut self, at: At, t: usize) {
        let place = place_of(at.site, "");
        let changes = &mut self.tables[t].table.changes;
        // One statement can do several things (`ALTER TABLE ... ADD, ADD`).
        if changes.last() != Some(&place) {
            changes.push(place);
        }
    }

    /// Whether the statement may have run before the table was created: nothing
    /// says how their files are ordered.
    fn may_come_before(&self, at: At, t: usize) -> bool {
        let created_in = self.tables[t].unplaced.as_deref();
        let other = created_in.unwrap_or(&self.tables[t].table.place.file) != at.site.file_path;
        other && (created_in.is_some() || !at.placed)
    }

    /// For a statement whose effect depends on what ran before it.
    fn order_matters(&mut self, at: At, t: usize) {
        if self.may_come_before(at, t) {
            self.tables[t].table.certain = false;
        }
    }

    fn insert(&mut self, state: TableState) -> usize {
        self.tables.push(state);
        self.tables.len() - 1
    }

    /// Makes a table known under its name. The references that wait for this
    /// name point at it, and it takes the place of the table that had the name
    /// before: dropping a table and giving its name to a new one is how SQLite
    /// changes a column.
    fn enter(&mut self, t: usize) {
        self.tables[t].is_there = true;
        let name = compared(&self.tables[t].table.name);
        self.by_last.entry(last_part(&name).to_string()).or_default().insert(t);
        for (from, key) in self.waiting.remove(&name).unwrap_or_default() {
            self.point_at(from, key, t);
        }
        for old in self.free.remove(&name).unwrap_or_default() {
            let columns = self.tables[old].columns.iter().map(|c| {
                let here = self.tables[t].find_column(&c.def.name).map(Piece::Column);
                c.is_there
                    .then(|| here.unwrap_or_else(|| Piece::Text(c.def.name.clone())))
            });
            self.tables[old].successor = Some(Successor {
                columns: columns.collect(),
                table: t,
            });
        }
        self.by_name.insert(name, t);
    }

    fn leave(&mut self, t: usize) {
        self.tables[t].is_there = false;
        let name = compared(&self.tables[t].table.name);
        if let Some(same) = self.by_last.get_mut(last_part(&name)) {
            same.remove(&t);
        }
        if self.by_name.get(&name) == Some(&t) {
            self.by_name.remove(&name);
        }
    }

    /// The table that is there after the statement; `None` when its name is
    /// not known.
    fn create_table(&mut self, at: At, new: NewTable) -> Option<usize> {
        if new.name.is_empty() {
            self.unread(at, "a table whose name is not known");
            return None;
        }
        if is_graph_name(&new.name) {
            if let Some(&t) = self.by_name.get(&compared(&new.name)) {
                return Some(self.merge_graph(at, t, new));
            }
        }
        let named = |c: &ColumnDef| !c.name.trim().is_empty();
        let mut certain = at.certain && new.complete && new.columns.iter().all(named);
        let mut before = None;
        if let Some(&t) = self.by_name.get(&compared(&new.name)) {
            let unsure_order = self.may_come_before(at, t);
            let old = &self.tables[t];
            let same = old.is_defined_by(&new);
            if !old.created {
                // Something was said about it before: both count.
                certain = false;
                before = Some(self.said_before(t));
            } else if new.if_missing || !at.certain {
                // It is there, so nothing happens.
                self.tables[t].table.certain &= same || !unsure_order;
                return Some(t);
            } else if same && old.table.certain {
                return Some(t);
            } else {
                // A plain CREATE works only when there is none. If there was one
                // for sure, a statement in between was missed.
                certain &= !old.table.certain && !unsure_order;
            }
            self.forget(t);
        }
        let mut state = TableState::new(Table {
            name: new.name,
            comment: new.comment,
            place: place_of(at.site, &new.class),
            certain,
            ..Table::default()
        });
        state.created = true;
        state.unplaced = (!at.placed).then(|| at.site.file_path.clone());
        let t = self.insert(state);
        for column in new.columns.into_iter().filter(named) {
            self.put_column(t, column);
        }
        // With its columns, which the references to it may name.
        self.enter(t);
        for key in new.keys {
            self.add_key(t, key);
        }
        if let Some(Before { table, columns, keys }) = before {
            for column in columns {
                if self.tables[t].column_called(&column.name).is_none() {
                    self.put_column(t, column);
                }
            }
            for key in keys {
                self.add_key(t, key);
            }
            let new = &mut self.tables[t].table;
            new.changes = table.changes;
            if new.comment.is_empty() {
                new.comment = table.comment;
            }
        }
        Some(t)
    }

    /// A label or relationship type that is there already. A graph database has
    /// no statement that creates one: every pattern, constraint and index says a
    /// part of it, and all of them count.
    fn merge_graph(&mut self, at: At, t: usize, new: NewTable) -> usize {
        let mut added = false;
        if !self.tables[t].created {
            // Something was said about it before, and it was in doubt.
            let state = &mut self.tables[t];
            state.created = true;
            state.unplaced = (!at.placed).then(|| at.site.file_path.clone());
            state.table.place = place_of(at.site, &new.class);
            added = true;
        }
        for column in new.columns.into_iter().filter(|c| !c.name.trim().is_empty()) {
            let Some(c) = self.tables[t].column_called(&column.name) else {
                self.put_column(t, column);
                added = true;
                continue;
            };
            let there = &mut self.tables[t].columns[c].def;
            if there.data_type.is_empty() && !column.data_type.is_empty() {
                there.data_type = column.data_type;
                added = true;
            }
            let nullable = column.nullable.or(there.nullable);
            if nullable != there.nullable {
                there.nullable = nullable;
                added = true;
            }
        }
        for key in new.keys {
            added |= matches!(self.key_there(t, &key), KeyThere::No);
            self.add_key(t, key);
        }
        let table = &mut self.tables[t].table;
        if table.comment.is_empty() && !new.comment.is_empty() {
            table.comment = new.comment;
        }
        table.certain &= at.certain && new.complete;
        if added {
            self.touch(at, t);
        }
        t
    }

    /// What was said about a table that nothing created.
    fn said_before(&self, t: usize) -> Before {
        let state = &self.tables[t];
        let there = state.keys.iter().filter(|k| k.is_there);
        Before {
            table: state.table.clone(),
            columns: self.columns_of(t),
            keys: there.filter_map(|k| self.key_of(t, k)).collect(),
        }
    }

    /// The columns of the tables a new one is made like (`LIKE orders`), when
    /// all it includes are tables of this database.
    fn like(&self, site: &SchemaSite, def: &TableDef) -> Option<Vec<ColumnDef>> {
        if def.includes.is_empty() || !def.type_name.is_empty() {
            return None;
        }
        let mut columns = Vec::new();
        for name in &def.includes {
            let from = *self.by_name.get(&compared(name))?;
            let there = self.tables[from].columns.iter().filter(|c| c.is_there);
            // Written here, by the statement that names the other table.
            columns.extend(there.map(|c| {
                let mut def = c.def.clone();
                def.line = 0;
                column_at(site, &def)
            }));
        }
        Some(columns)
    }

    fn drop_table(&mut self, at: At, name: &str) {
        let Some((t, sure)) = self.find(name) else { return };
        if !sure || !at.certain || self.may_come_before(at, t) {
            // It may still be there.
            self.touch(at, t);
            self.tables[t].table.certain = false;
            return;
        }
        self.forget(t);
    }

    /// Takes a table away. The references to it are settled at the end, when it
    /// is known whether another table got its name.
    fn forget(&mut self, t: usize) {
        self.leave(t);
        self.dropped.push(t);
        let name = compared(&self.tables[t].table.name);
        self.free.entry(name).or_default().push(t);
    }

    fn rename_table(&mut self, at: At, name: &str, to: &str) {
        let to = to.trim();
        if to.is_empty() {
            let t = self.changed(at, name);
            self.tables[t].table.certain = false;
            self.unread(at, "a table gets a name that is not known");
            return;
        }
        if self.find(name).is_none() && self.rename_enum(name, to) {
            return;
        }
        let nobody_created_it = self.find(name).is_none();
        // One that nothing created is known by its new name only.
        let t = self.changed(at, if nobody_created_it { to } else { name });
        if nobody_created_it {
            return;
        }
        self.order_matters(at, t);
        if !at.site.certain {
            // A step that only takes the written name away comes with the name by
            // rule twice. In all others the class has another name now, and a
            // table with a name of its own keeps that.
            let by_rule_again = compared(name) == compared(to);
            if let Some(class) = self.renamed_class(name, to) {
                self.other_classes.insert(class, t);
                if !self.tables[t].named_by_rule && !by_rule_again {
                    return;
                }
            }
            self.tables[t].named_by_rule |= by_rule_again;
        }
        self.tables[t].named_by_rule &= !at.site.certain;
        let old = self.tables[t].table.name.clone();
        let to = match old.rsplit_once('.') {
            Some((schema, _)) if !to.contains('.') && !is_graph_name(&old) => format!("{schema}.{to}"),
            _ => to.to_string(),
        };
        self.leave(t);
        if let Some(&other) = self.by_name.get(&compared(&to)) {
            // It must have been gone before.
            let was_certain = self.tables[other].table.certain;
            self.tables[t].table.certain &= !was_certain;
            self.forget(other);
        }
        self.tables[t].table.name = to;
        self.enter(t);
    }

    /// The name a class gets with a step that renames `shop_order` to
    /// `shop_purchase`, in small letters: what stands in front of it stays.
    fn renamed_class(&self, name: &str, to: &str) -> Option<String> {
        let (name, to) = (compared(name), compared(to));
        let starts = name.match_indices('_').map(|(at, _)| at + 1);
        let start = std::iter::once(0)
            .chain(starts)
            .find(|start| self.of_class(&name[*start..]).is_some())?;
        to.strip_prefix(&name[..start]).map(str::to_string)
    }

    // -- columns ------------------------------------------------------------

    fn put_column(&mut self, t: usize, def: ColumnDef) {
        let of_enum = self.enum_of(&def.data_type);
        let state = &mut self.tables[t];
        let name = def.name.to_lowercase();
        let column = ColumnState {
            def,
            is_there: true,
            of_enum,
            keys: Vec::new(),
            doubt: None,
        };
        state.has_fields |= !column.def.field.is_empty();
        match state.column_names.get(&name) {
            // It keeps its place when it is said again.
            Some(&c) => {
                let keys = std::mem::take(&mut state.columns[c].keys);
                state.columns[c] = ColumnState { keys, ..column };
            }
            None => {
                state.column_names.insert(name, state.columns.len());
                state.columns.push(column);
            }
        }
    }

    /// The column a statement is about; one that nothing created is made, and
    /// neither it nor its table is certain. `None` when no name is given.
    fn column(&mut self, at: At, t: usize, name: &str) -> Option<usize> {
        match self.tables[t].find_column(name) {
            Some(c) => {
                let column = &mut self.tables[t].columns[c];
                column.def.certain &= at.certain;
                column.doubt = None;
                Some(c)
            }
            None if name.trim().is_empty() => {
                self.tables[t].table.certain = false;
                self.unread(at, "a change of a column whose name is not known");
                None
            }
            None => {
                self.tables[t].table.certain = false;
                self.put_column(
                    t,
                    column_at(
                        at.site,
                        &ColumnDef {
                            name: name.trim().to_string(),
                            ..ColumnDef::default()
                        },
                    ),
                );
                self.tables[t].find_column(name)
            }
        }
    }

    fn add_column(&mut self, at: At, table: &str, column: &ColumnDef) {
        // `ADD COLUMN IF NOT EXISTS`, or the same behind a condition: the one
        // that is there stays, unless it is not certain that it is there.
        if let Some((t, sure)) = self.find(table) {
            let state = &mut self.tables[t];
            let there = state.column_called(&column.name).map(|c| &mut state.columns[c].def);
            if let Some(there) = there.filter(|there| there.certain || !at.certain) {
                state.table.certain &= sure && !contradict(there, column);
                if there.data_type.is_empty() {
                    there.data_type.clone_from(&column.data_type);
                }
                return;
            }
        }
        let t = self.changed(at, table);
        if column.name.trim().is_empty() {
            self.tables[t].table.certain = false;
            self.unread(at, "a column whose name is not known");
            return;
        }
        let mut def = column_at(at.site, column);
        def.certain &= at.certain;
        self.put_column(t, def);
    }

    fn drop_column(&mut self, at: At, table: &str, column: &str) {
        let t = self.changed(at, table);
        let Some(c) = self.tables[t].find_column(column) else {
            // `DROP COLUMN IF EXISTS` says nothing about one that is not there.
            // A field of a class was there, under a name that was not read.
            self.tables[t].table.certain &= !column.trim().is_empty() && at.site.certain;
            return;
        };
        if !at.certain || self.may_come_before(at, t) {
            // It may still be there.
            self.tables[t].table.certain = false;
            self.tables[t].columns[c].def.certain = false;
            return;
        }
        self.remove_column(t, c);
    }

    fn remove_column(&mut self, t: usize, c: usize) {
        let state = &mut self.tables[t];
        let name = state.columns[c].def.name.clone();
        state.columns[c].is_there = false;
        state.column_names.remove(&name.to_lowercase());
        for k in std::mem::take(&mut state.columns[c].keys) {
            state.keys[k].is_there = false;
        }
    }

    fn rename_column(&mut self, at: At, table: &str, column: &str, to: &str) {
        let t = self.changed(at, table);
        self.order_matters(at, t);
        let to = to.trim();
        if to.is_empty() {
            self.tables[t].table.certain = false;
            self.unread(at, "a column gets a name that is not known");
            return;
        }
        let Some(c) = self.tables[t].find_column(column) else {
            self.column(at, t, to);
            self.tables[t].table.certain = false;
            return;
        };
        let to = self.new_column_name(t, c, column, to);
        if let Some(other) = self.tables[t].column_called(&to).filter(|other| *other != c) {
            // It must have been gone before.
            self.remove_column(t, other);
            self.tables[t].table.certain = false;
        }
        let state = &mut self.tables[t];
        state.column_names.insert(to.to_lowercase(), c);
        let column = &mut state.columns[c];
        column.doubt = None;
        // In code the name that is written for a column is its name, whatever
        // the rule was.
        column.def.certain = at.certain && (column.def.certain || self.of_classes);
        let old = std::mem::replace(&mut column.def.name, to.clone());
        if !old.eq_ignore_ascii_case(&to) && state.column_names.get(&old.to_lowercase()) == Some(&c) {
            state.column_names.remove(&old.to_lowercase());
        }
    }

    /// The name a column gets, and the field behind it along with it. In a
    /// migration a step can name the field: `customer_id` of the field
    /// `customer` becomes `buyer_id` with the field `buyer`, and a column whose
    /// name has nothing to do with its field keeps it.
    fn new_column_name(&mut self, t: usize, c: usize, written: &str, to: &str) -> String {
        let state = &mut self.tables[t];
        let by_name = state.column_called(written) == Some(c);
        let def = &mut state.columns[c].def;
        if self.of_classes {
            if by_name && def.field.is_empty() {
                def.field.clone_from(&def.name);
                state.has_fields = true;
            }
            return to.to_string();
        }
        let behind = def.name.strip_prefix(&def.field).filter(|_| !def.field.is_empty());
        let behind = behind.map(str::to_string);
        match (by_name, behind) {
            (true, Some(behind)) => {
                def.field = to.strip_suffix(&behind).unwrap_or(to).to_string();
                to.to_string()
            }
            (true, None) => to.to_string(),
            (false, behind) => {
                def.field = to.to_string();
                behind.map_or_else(|| def.name.clone(), |behind| format!("{to}{behind}"))
            }
        }
    }

    // -- keys ---------------------------------------------------------------

    /// Adds a key unless it is there (`CREATE INDEX IF NOT EXISTS`).
    fn add_key_to(&mut self, at: At, table: &str, key: Key) {
        if let Some((t, sure)) = self.find(table) {
            if !matches!(self.key_there(t, &key), KeyThere::No) {
                self.tables[t].table.certain &= sure;
                self.add_key(t, key);
                return;
            }
        }
        // The doubt about an index or a constraint is kept at the key itself. A
        // primary key changes its columns too.
        let certain = at.certain || key.kind != KeyKind::Primary;
        let t = self.changed(At { certain, ..at }, table);
        if key.kind == KeyKind::Primary {
            let state = &mut self.tables[t];
            for name in &key.columns {
                if let Some(c) = state.find_column(name) {
                    state.columns[c].def.nullable = Some(false);
                }
            }
            // The first one must have been taken away before. A label of Neo4j
            // can have several node keys.
            let first = state.primary.map(|k| &state.keys[k]).filter(|k| k.is_there);
            let several = is_graph_name(&state.table.name);
            state.table.certain &= self.of_classes || several || first.is_none_or(|k| k.key.guessed);
        }
        self.add_key(t, key);
    }

    /// Whether a table has a key like this one. A written name counts first: no
    /// table has two keys of one name.
    fn key_there(&self, t: usize, key: &Key) -> KeyThere {
        let state = &self.tables[t];
        let name = key_name(&key.name);
        let is_named = |k: &Key| !k.name.trim().is_empty();
        let over = state.expressions(&key.columns);
        let condition = state.expression(&key.condition);
        // What one of them does not say is no difference.
        let fits = |a: &str, b: &str| a.is_empty() || b.is_empty() || a == b;
        let ops_fit = |a: &[String]| a.is_empty() || key.ops.is_empty() || a == key.ops.as_slice();
        let same = |k: &KeyState| {
            k.key.kind == key.kind
                && k.over == over
                && k.condition == condition
                && fits(&k.key.method, &key.method)
                && ops_fit(&k.key.ops)
                && self.points_like(k, key)
        };
        let called = state.key_called(&name).filter(|k| is_named(&state.keys[*k].key));
        if let Some(k) = called.filter(|_| !name.is_empty()) {
            return match same(&state.keys[k]) {
                true => KeyThere::Same(k),
                false => KeyThere::Other,
            };
        }
        // Without a name it is the same key when it says the same.
        let candidates: &[usize] = match over.first().map(Vec::as_slice) {
            Some([Piece::Column(c), ..]) => &state.columns[*c].keys,
            _ => &state.keys_over_text,
        };
        let found = candidates.iter().copied().find(|k| {
            let k = &state.keys[*k];
            let in_doubt = self.of_classes || key.guessed || k.key.guessed;
            let one_name = name.is_empty() && !is_named(&k.key) || in_doubt && (name.is_empty() || !is_named(&k.key));
            // Two written indexes without a name are two when their methods or
            // operator classes differ (`USING hnsw` and none).
            let one_kind = in_doubt || k.key.method == key.method && k.key.ops == key.ops;
            // In code the class behind a relation can be a guess, and no column
            // points at two of them.
            let one_relation = self.of_classes
                && (key.guessed || k.key.guessed)
                && key.kind == KeyKind::Foreign
                && k.key.kind == KeyKind::Foreign
                && k.over == over;
            k.is_there && one_name && (one_relation || one_kind && same(k))
        });
        found.map_or(KeyThere::No, KeyThere::Same)
    }

    fn add_key(&mut self, t: usize, mut key: Key) {
        match self.key_there(t, &key) {
            KeyThere::Same(k) if !key.guessed && !self.points_like(&self.tables[t].keys[k], &key) => {
                // Only the rule points somewhere else.
                self.tables[t].keys[k].is_there = false;
            }
            KeyThere::Same(k) => {
                let there = &mut self.tables[t].keys[k].key;
                // The one that is written says more than the one a rule gives.
                if there.guessed && !key.guessed {
                    (there.guessed, there.line) = (false, key.line);
                    there.file = std::mem::take(&mut key.file);
                }
                if there.name.trim().is_empty() && !key.name.trim().is_empty() {
                    there.name.clone_from(&key.name);
                    let name = key_name(&key.name);
                    self.name_key(t, k, vec![name]);
                }
                let there = &mut self.tables[t].keys[k].key;
                if there.method.is_empty() {
                    there.method = std::mem::take(&mut key.method);
                }
                if there.ops.is_empty() {
                    there.ops = std::mem::take(&mut key.ops);
                }
                if there.options.is_empty() {
                    there.options = std::mem::take(&mut key.options);
                }
                if let Some((there, new)) = there.to.as_mut().zip(key.to) {
                    if there.on_delete.is_empty() {
                        there.on_delete = new.on_delete;
                    }
                }
                return;
            }
            KeyThere::Other => {
                self.tables[t].table.certain = false;
                return;
            }
            KeyThere::No => {}
        }
        if self.of_classes && key.kind == KeyKind::Foreign {
            self.put_columns_of(t, &key);
        }
        let state = &mut self.tables[t];
        let over = state.expressions(&key.columns);
        let condition = state.expression(&key.condition);
        if key.kind == KeyKind::Primary {
            // A table has one; a second takes the place of the first, unless
            // that is written and this one is not. A label of Neo4j can have
            // several node keys.
            let several = is_graph_name(&state.table.name);
            if let Some(old) = state.primary.filter(|k| state.keys[*k].is_there && !several) {
                if key.guessed && !state.keys[old].key.guessed {
                    return;
                }
                state.keys[old].is_there = false;
            }
            state.primary = Some(state.keys.len());
        }
        if key.kind == KeyKind::Foreign {
            state.references += 1;
        }
        let k = state.keys.len();
        if !matches!(over.first().map(Vec::as_slice), Some([Piece::Column(_), ..])) {
            state.keys_over_text.push(k);
        }
        for piece in over.iter().flatten().chain(&condition) {
            if let Piece::Column(c) = piece {
                let column = &mut state.columns[*c];
                column.doubt = None;
                if column.keys.last() != Some(&k) {
                    column.keys.push(k);
                }
            }
        }
        let names = self.names_of(t, &key, &over, &condition);
        self.tables[t].keys.push(KeyState {
            to: key.to.as_ref().map(|to| match to.by_type {
                true => Target::Class,
                false => Target::Name,
            }),
            key,
            over,
            condition,
            is_there: true,
        });
        self.name_key(t, k, names);
        let Some(to) = self.tables[t].keys[k].key.to.clone() else {
            return;
        };
        let target = match to.by_type {
            true => self.class_here(&to.table),
            false => self.by_name.get(&compared(&to.table)).copied(),
        };
        match target {
            Some(target) => self.point_at(t, k, target),
            None if !to.by_type => self.waiting.entry(compared(&to.table)).or_default().push((t, k)),
            None => {}
        }
    }

    /// A library gives the table of a class the columns of its references, also
    /// when the class has no field for them.
    fn put_columns_of(&mut self, t: usize, key: &Key) {
        for name in &key.columns {
            let is_name = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if is_name && self.tables[t].find_column(name).is_none() {
                let column = ColumnDef {
                    name: name.clone(),
                    certain: !key.guessed,
                    line: key.line,
                    file: key.file.clone(),
                    ..ColumnDef::default()
                };
                self.put_column(t, column);
            }
        }
    }

    /// Whether a key that is there points where a new one does.
    fn points_like(&self, old: &KeyState, new: &Key) -> bool {
        let (Some(a), Some(b)) = (&old.key.to, &new.to) else {
            return old.key.to.is_none() && new.to.is_none();
        };
        let to_same_table = match &old.to {
            Some(Target::Table { table, columns }) => {
                let target = match b.by_type {
                    true => self.class_here(&b.table),
                    false => self.by_name.get(&compared(&b.table)).copied(),
                };
                let no_columns = columns.is_empty() || b.columns.is_empty();
                target == Some(*table) && (no_columns || self.tables[*table].expressions(&b.columns) == *columns)
            }
            _ => {
                let same = match b.by_type {
                    true => class_name(&a.table).1 == class_name(&b.table).1,
                    false => compared(&a.table) == compared(&b.table),
                };
                let no_columns = a.columns.is_empty() || b.columns.is_empty();
                let both = || {
                    a.columns
                        .iter()
                        .map(|c| c.to_lowercase())
                        .eq(b.columns.iter().map(|c| c.to_lowercase()))
                };
                a.by_type == b.by_type && same && (no_columns || both())
            }
        };
        // Only one side of a relation says what happens with the rows.
        let in_doubt = self.of_classes && (a.on_delete.is_empty() || b.on_delete.is_empty());
        to_same_table && (in_doubt || old.key.guessed || new.guessed || a.on_delete == b.on_delete)
    }

    /// The table of a class that a statement of this database created. With a
    /// package in front (`auth.User`) the file of the table must be in it.
    fn class_here(&self, written: &str) -> Option<usize> {
        let (package, name) = class_name(written);
        let t = self.of_class(name)?;
        let file = &self.tables[t].table.place.file;
        let fits = package.is_none_or(|p| file.split(['/', '.']).any(|part| part.eq_ignore_ascii_case(p)));
        fits.then_some(t)
    }

    fn point_at(&mut self, t: usize, k: usize, target: usize) {
        let columns = match &self.tables[t].keys[k].key.to {
            Some(to) => self.tables[target].expressions(&to.columns),
            None => return,
        };
        self.tables[t].keys[k].to = Some(Target::Table { table: target, columns });
    }

    /// The names a key can be dropped by: the written one, or the one
    /// PostgreSQL gives it, and behind that the one MySQL gives it.
    fn names_of(&self, t: usize, key: &Key, over: &[Expression], condition: &Expression) -> Vec<String> {
        if !key.name.trim().is_empty() {
            return vec![key_name(&key.name)];
        }
        let state = &self.tables[t];
        let table = compared(&state.table.name);
        let table = last_part(&table);
        let parts: Vec<String> = over.iter().map(|e| name_part(e, &state.columns)).collect();
        let joined = parts.join("_");
        let made = |end: &str| made_name(table, &joined, end);
        let with_first = |name: String| std::iter::once(name).chain(parts.first().cloned()).collect();
        match key.kind {
            KeyKind::Primary => vec![made_name(table, "", "pkey")],
            KeyKind::Unique => with_first(made("key")),
            KeyKind::Index => with_first(made("idx")),
            KeyKind::Foreign => vec![made("fkey"), format!("{table}_ibfk_{}", state.references)],
            KeyKind::Check => {
                // Named after the column it is about, when that is only one.
                let mut about: Vec<&Piece> = condition.iter().filter(|p| matches!(p, Piece::Column(_))).collect();
                about.dedup();
                let column = match about[..] {
                    [] if over.len() == 1 => joined,
                    [Piece::Column(c)] => state.columns[*c].def.name.to_lowercase(),
                    _ => String::new(),
                };
                vec![made_name(table, &column, "check")]
            }
        }
    }

    fn name_key(&mut self, t: usize, k: usize, names: Vec<String>) {
        for (i, mut name) in names.into_iter().enumerate() {
            let implied = self.tables[t].keys[k].key.name.trim().is_empty();
            if i == 0 {
                if implied && !self.keys_called(&name).is_empty() {
                    // PostgreSQL counts on when the name is taken.
                    let more = self.implied.entry(name.clone()).or_insert(0);
                    *more += 1;
                    name = format!("{name}{more}");
                }
                self.key_names.entry(name.clone()).or_default().push((t, k));
            }
            let own = &mut self.tables[t];
            if !implied || own.key_called(&name).is_none() {
                own.key_names.insert(name, k);
            }
        }
    }

    /// The keys that have a name or get it, in any table.
    fn keys_called(&mut self, name: &str) -> &[(usize, usize)] {
        let Some(named) = self.key_names.get_mut(name) else {
            return &[];
        };
        let tables = &self.tables;
        named.retain(|(t, k)| tables[*t].is_there && tables[*t].keys[*k].is_there);
        named
    }

    fn drop_key(&mut self, at: At, table: &str, name: &str) {
        let wanted = key_name(name);
        if wanted.is_empty() {
            self.unread(at, "a key is dropped whose name is not known");
            if !table.is_empty() {
                let t = self.changed(at, table);
                self.tables[t].table.certain = false;
            }
            return;
        }
        if !table.is_empty() {
            let t = self.changed(at, table);
            let state = &self.tables[t];
            let k = match wanted.as_str() {
                "primary" | "primary key" => state.primary.filter(|k| state.keys[*k].is_there),
                _ => state.key_called(&wanted),
            };
            // One without a name can have this one in another product.
            let nameless = |k: &KeyState| k.is_there && k.key.kind != KeyKind::Primary && k.key.name.is_empty();
            match k {
                Some(k) => self.remove_key(at, t, k),
                None if state.keys.iter().any(nameless) => self.tables[t].table.certain = false,
                None => {}
            }
            return;
        }
        let called = self.keys_called(&wanted).to_vec();
        // An index of Neo4j over several labels (`FOR (n:Movie|Book)`) is a key of
        // each, and its name is one in the database.
        let of_graph = |&(t, _): &(usize, usize)| is_graph_name(&self.tables[t].table.name);
        if called.len() > 1 && !called.iter().all(of_graph) {
            for (t, _) in called {
                self.tables[t].table.certain = false;
            }
            return;
        }
        for (t, k) in called {
            self.tables[t].table.certain &= at.certain;
            self.touch(at, t);
            self.remove_key(at, t, k);
        }
    }

    fn remove_key(&mut self, at: At, t: usize, k: usize) {
        self.order_matters(at, t);
        // With an uncertain statement its table is uncertain already.
        if !at.certain {
            return;
        }
        self.tables[t].keys[k].is_there = false;
    }

    // -- enums --------------------------------------------------------------

    fn create_enum(&mut self, at: At, name: &str, values: &[String]) {
        let wanted = compared(name);
        if wanted.is_empty() {
            self.unread(at, "an enum whose name is not known");
            return;
        }
        if let Some(&e) = self.enum_names.get(&wanted) {
            if !at.site.certain || self.enums[e].def.values == values {
                return;
            }
            self.enums[e].is_there = false;
        }
        self.enum_names.insert(wanted, self.enums.len());
        self.enums.push(EnumState {
            def: EnumDef {
                name: name.trim().to_string(),
                values: values.to_vec(),
                place: place_of(at.site, ""),
            },
            known: values.iter().cloned().collect(),
            is_there: true,
            renamed: false,
        });
    }

    /// The model has no operation for the new name of an enum. It comes as that
    /// of a table, and no table has the name.
    fn rename_enum(&mut self, name: &str, to: &str) -> bool {
        let Some(e) = self.enum_names.remove(&compared(name)) else {
            return false;
        };
        let old = self.enums[e].def.name.clone();
        let to = match old.rsplit_once('.') {
            Some((schema, _)) if !to.contains('.') => format!("{schema}.{to}"),
            _ => to.to_string(),
        };
        if let Some(other) = self.enum_names.insert(compared(&to), e) {
            self.enums[other].is_there = false;
        }
        self.enums[e].def.name = to;
        self.enums[e].renamed = true;
        true
    }

    fn enum_of(&self, data_type: &str) -> Option<usize> {
        if self.enum_names.is_empty() {
            return None;
        }
        self.enum_names
            .get(&compared(data_type.trim_end_matches("[]")))
            .copied()
    }

    // -- the end ------------------------------------------------------------

    /// What is there after all statements, without a name for the database.
    /// Tables and enums are sorted by name.
    pub fn finish(mut self) -> Finished {
        self.settle_references();
        let mut there: Vec<usize> = (0..self.tables.len()).filter(|t| self.tables[*t].is_there).collect();
        there.sort_by_cached_key(|t| (self.tables[*t].table.name.to_lowercase(), *t));
        let mut finished = Finished {
            database: Database::default(),
            open: Vec::new(),
            classes: Vec::new(),
            named_by_rule: HashSet::new(),
        };
        let place: HashMap<usize, usize> = there.iter().enumerate().map(|(at, t)| (*t, at)).collect();
        for (class, tables) in &self.by_class {
            let found = tables.iter().filter_map(|t| place.get(t));
            finished.classes.extend(found.map(|at| (class.clone(), *at)));
        }
        let renamed = self.other_classes.iter();
        let renamed = renamed.filter_map(|(class, t)| Some((class.clone(), *place.get(t)?)));
        finished.classes.extend(renamed);
        finished.classes.sort();
        for (at, t) in there.iter().enumerate() {
            self.settle_doubts(*t);
            let mut table = self.tables[*t].table.clone();
            table.columns = self.columns_of(*t);
            for state in self.tables[*t].keys.iter().filter(|k| k.is_there) {
                let Some(key) = self.key_of(*t, state) else { continue };
                if matches!(state.to, Some(Target::Class)) {
                    finished.open.push(OpenReference {
                        table: at,
                        key: table.keys.len(),
                        file: key.file.clone(),
                    });
                }
                table.keys.push(key);
            }
            // Only what another file adds names that file.
            let files = table.columns.iter_mut().map(|c| &mut c.file);
            for file in files.chain(table.keys.iter_mut().map(|k| &mut k.file)) {
                if *file == table.place.file {
                    file.clear();
                }
            }
            if self.tables[*t].named_by_rule && table.certain {
                finished.named_by_rule.insert(at);
                table.certain = false;
            }
            finished.database.tables.push(table);
        }
        let enums = self.enums.into_iter().filter(|e| e.is_there).map(|e| e.def);
        finished.database.enums = enums.collect();
        finished.database.enums.sort_by_cached_key(|e| e.name.to_lowercase());
        finished.database.unread = self.unread;
        finished.database.extensions = self.extensions;
        finished
    }

    /// Takes away the fields that are no columns.
    fn settle_doubts(&mut self, t: usize) {
        for c in 0..self.tables[t].columns.len() {
            let column = &self.tables[t].columns[c];
            let Some(doubt) = column.doubt.filter(|_| column.is_there) else {
                continue;
            };
            if doubt == Doubt::Parts {
                let ColumnDef {
                    name,
                    field,
                    data_type,
                    line,
                    file,
                    ..
                } = &column.def;
                let field = if field.is_empty() { name } else { field };
                self.unread.push(Place {
                    file: file.clone(),
                    line: *line,
                    what: format!(
                        "the field {field} is of the class {data_type}, which may have columns in this table"
                    ),
                });
                self.tables[t].table.certain = false;
            }
            self.remove_column(t, c);
        }
    }

    /// Follows every reference to the table it points at now, and takes away the
    /// ones that have none.
    fn settle_references(&mut self) {
        // The last one that was dropped has a successor that is still there.
        let mut now: HashMap<usize, Successor> = HashMap::new();
        for t in std::mem::take(&mut self.dropped).into_iter().rev() {
            let Some(mut next) = self.tables[t].successor.take() else {
                continue;
            };
            if !self.tables[next.table].is_there {
                let Some(last) = now.get(&next.table) else { continue };
                for column in &mut next.columns {
                    if let Some(Piece::Column(c)) = column {
                        *column = last.columns[*c].clone();
                    }
                }
                next.table = last.table;
            }
            now.insert(t, next);
        }
        for t in 0..self.tables.len() {
            if self.tables[t].is_there {
                self.settle_references_of(t, &now);
            }
        }
    }

    fn settle_references_of(&mut self, t: usize, now: &HashMap<usize, Successor>) {
        let mut direct: HashSet<(Vec<Expression>, usize)> = HashSet::new();
        let mut moved = Vec::new();
        for k in 0..self.tables[t].keys.len() {
            let state = &self.tables[t].keys[k];
            match (&state.to, &state.key.to) {
                _ if !state.is_there => {}
                // A class whose table came later than the reference to it.
                (Some(Target::Class), Some(to)) => {
                    if let Some(target) = self.class_here(&to.table) {
                        self.point_at(t, k, target);
                    }
                }
                (Some(Target::Table { table, .. }), _) if self.tables[*table].is_there => {
                    direct.insert((state.over.clone(), *table));
                }
                (Some(Target::Table { table, columns }), _) => {
                    let to = now.get(table).and_then(|next| {
                        let columns: Option<Vec<Expression>> = columns.iter().map(|c| next.follow(c)).collect();
                        Some((next.table, columns?))
                    });
                    moved.push((k, to));
                }
                _ => {}
            }
        }
        for (k, to) in moved {
            let state = &mut self.tables[t].keys[k];
            match to {
                // Not when the same reference was made again since.
                Some((table, columns)) if !direct.contains(&(state.over.clone(), table)) => {
                    state.to = Some(Target::Table { table, columns });
                }
                _ => state.is_there = false,
            }
        }
    }

    fn columns_of(&self, t: usize) -> Vec<ColumnDef> {
        let there = self.tables[t].columns.iter().filter(|c| c.is_there);
        there
            .map(|c| {
                let mut def = c.def.clone();
                if let Some(e) = c.of_enum.map(|e| &self.enums[e]).filter(|e| e.renamed && e.is_there) {
                    let plain = def.data_type.trim_end_matches("[]").len();
                    def.data_type = format!("{}{}", e.def.name, &def.data_type[plain..]);
                }
                def
            })
            .collect()
    }

    /// The key with the names its columns and its target have now; `None` when
    /// what it points at is gone.
    fn key_of(&self, t: usize, state: &KeyState) -> Option<Key> {
        let mut key = state.key.clone();
        let own = &self.tables[t].columns;
        key.columns = written(&state.over, own);
        key.condition = text_of(&state.condition, own);
        match &state.to {
            Some(Target::Table { table, columns }) => {
                let target = &self.tables[*table];
                let gone = |piece: &Piece| matches!(piece, Piece::Column(c) if !target.columns[*c].is_there);
                let gone = columns.iter().flatten().any(gone);
                if gone {
                    return None;
                }
                key.to = Some(Reference {
                    table: target.table.name.clone(),
                    by_type: false,
                    columns: written(columns, &target.columns),
                    on_delete: key.to.map(|to| to.on_delete).unwrap_or_default(),
                });
            }
            Some(Target::Name | Target::Class) | None => {}
        }
        Some(key)
    }
}

impl Successor {
    /// What an expression over the columns of the old table is over in the new
    /// one; `None` when a column is gone.
    fn follow(&self, expression: &Expression) -> Option<Expression> {
        let pieces = expression.iter().map(|piece| match piece {
            Piece::Column(c) => self.columns[*c].clone(),
            text => Some(text.clone()),
        });
        pieces.collect()
    }
}

/// A statement, and whether its file has a place in the chain.
#[derive(Clone, Copy)]
struct At<'a> {
    site: &'a SchemaSite,
    placed: bool,
    /// Whether it runs, and on the table that was found for it.
    certain: bool,
}

impl<'a> At<'a> {
    fn new(site: &'a SchemaSite, placed: bool) -> At<'a> {
        At {
            site,
            placed,
            certain: site.certain,
        }
    }
}

/// Whether a table has a key already.
enum KeyThere {
    Same(usize),
    /// One of that name which is not the same.
    Other,
    No,
}

/// True for a site that only marks the place of its file in the chain.
pub(super) fn is_marker(op: &SchemaOp) -> bool {
    matches!(op, SchemaOp::Unread { table, why } if table.is_empty() && why.is_empty())
}

/// True when two definitions of one column do not go together. What one of them
/// does not say is no difference, but a default is there or not.
fn contradict(a: &ColumnDef, b: &ColumnDef) -> bool {
    let words = |text: &str| text.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    let typed = !a.data_type.is_empty() && !b.data_type.is_empty();
    let (default_a, default_b) = (a.default.as_deref(), b.default.as_deref());
    typed && words(&a.data_type) != words(&b.data_type)
        || a.nullable.zip(b.nullable).is_some_and(|(a, b)| a != b)
        || default_a.map(words) != default_b.map(words)
}

/// A name as PostgreSQL makes it: cut to 63 bytes, at the longer part.
fn made_name(table: &str, columns: &str, end: &str) -> String {
    const LONGEST: usize = 63;
    let between = if columns.is_empty() { 1 } else { 2 };
    let room = LONGEST - end.len() - between;
    let (mut a, mut b) = (table.len(), columns.len());
    while a + b > room {
        if a > b {
            a -= 1;
        } else {
            b -= 1;
        }
    }
    let cut = |text: &str, mut to: usize| {
        while !text.is_char_boundary(to) {
            to -= 1;
        }
        text[..to].to_string()
    };
    match columns.is_empty() {
        true => format!("{}_{end}", cut(table, a)),
        false => format!("{}_{}_{end}", cut(table, a), cut(columns, b)),
    }
}

/// What an expression gives to the name of its key: the name of a column, or of
/// the function around it.
fn name_part(expression: &Expression, columns: &[ColumnState]) -> String {
    match expression.as_slice() {
        // `created_at DESC`
        [Piece::Column(c)] => columns[*c].def.name.to_lowercase(),
        [Piece::Column(c), Piece::Text(text)] if text.starts_with(' ') => columns[*c].def.name.to_lowercase(),
        _ => {
            let text = text_of(expression, columns).to_lowercase();
            let word = text
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(text.len());
            match text[word..].chars().next() {
                None if word > 0 => text,
                Some('(') if word > 0 => text[..word].to_string(),
                _ => "expr".to_string(),
            }
        }
    }
}

/// What a key is compared by: its name without case and schema.
fn key_name(name: &str) -> String {
    last_part(&compared(name)).to_string()
}

/// The text of an expression, with the names the columns have now.
fn text_of(expression: &[Piece], columns: &[ColumnState]) -> String {
    let text = expression.iter().map(|piece| match piece {
        Piece::Column(c) => columns[*c].def.name.as_str(),
        Piece::Text(text) => text.as_str(),
    });
    text.collect()
}

fn written(expressions: &[Expression], columns: &[ColumnState]) -> Vec<String> {
    expressions.iter().map(|e| text_of(e, columns)).collect()
}

/// The table a statement changes. Left out are the ones that may say nothing
/// about it.
pub(super) fn table_of(op: &SchemaOp) -> Option<&str> {
    match op {
        SchemaOp::DropTable { table }
        | SchemaOp::RenameTable { table, .. }
        | SchemaOp::AddColumn { table, .. }
        | SchemaOp::DropColumn { table, .. }
        | SchemaOp::RenameColumn { table, .. }
        | SchemaOp::ChangeColumn { table, .. }
        | SchemaOp::AddKey { table, .. }
        | SchemaOp::Comment { table, .. } => Some(table),
        _ => None,
    }
}

impl TableState {
    /// A table nothing is known about yet but its name and place.
    fn new(table: Table) -> TableState {
        TableState {
            table,
            columns: Vec::new(),
            column_names: HashMap::new(),
            keys: Vec::new(),
            key_names: HashMap::new(),
            primary: None,
            references: 0,
            keys_over_text: Vec::new(),
            has_fields: false,
            successor: None,
            is_there: true,
            created: false,
            named_by_rule: false,
            unplaced: None,
        }
    }

    /// The key that has this name or gets it.
    fn key_called(&self, name: &str) -> Option<usize> {
        let k = *self.key_names.get(name)?;
        self.keys[k].is_there.then_some(k)
    }

    fn column_called(&self, name: &str) -> Option<usize> {
        self.column_names.get(&name.trim().to_lowercase()).copied()
    }

    /// The column of this name, or else the one of the only field of this name.
    fn find_column(&self, name: &str) -> Option<usize> {
        self.column_called(name).or_else(|| {
            let name = name.trim();
            if !self.has_fields || name.is_empty() {
                return None;
            }
            let of_field = |c: &usize| self.columns[*c].is_there && self.columns[*c].def.field == name;
            let mut found = (0..self.columns.len()).filter(of_field);
            let only = found.next()?;
            found.next().is_none().then_some(only)
        })
    }

    /// The columns in a text of SQL.
    fn expression(&self, text: &str) -> Expression {
        pieces(text, |name| self.column_called(name))
    }

    /// What a key is over: columns, or the fields behind them, or expressions.
    fn expressions(&self, texts: &[String]) -> Vec<Expression> {
        let one = |text: &String| match self.find_column(text) {
            Some(c) => vec![Piece::Column(c)],
            None => self.expression(text),
        };
        texts.iter().map(one).collect()
    }

    /// True when the table has exactly the columns a new definition gives it.
    fn is_defined_by(&self, new: &NewTable) -> bool {
        let there: Vec<&ColumnDef> = self.columns.iter().filter(|c| c.is_there).map(|c| &c.def).collect();
        there.len() == new.columns.len()
            && there.iter().zip(&new.columns).all(|(a, b)| {
                a.name.eq_ignore_ascii_case(&b.name)
                    && a.data_type.eq_ignore_ascii_case(&b.data_type)
                    && a.nullable == b.nullable
            })
    }
}
