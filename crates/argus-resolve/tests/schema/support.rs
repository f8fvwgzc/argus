//! Short ways to write sites, and the checks every schema must pass.

use argus_core::schema::{
    is_graph_name, ColumnDef, Database, EnumDef, Key, KeyKind, NoTable, Reference, Schema, SchemaOp, SchemaSite,
    SchemaSource, Table, TableDef,
};
use argus_core::{file_id, stable_id, FileRec};
use std::collections::{BTreeMap, BTreeSet};

/// The files of a repository with what they say about its databases.
#[derive(Default, Clone)]
pub struct Files {
    pub files: Vec<FileRec>,
    pub sites: Vec<SchemaSite>,
    places: BTreeMap<String, i64>,
}

fn lang_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "py" => "python",
        "ts" | "tsx" => "typescript",
        "go" => "go",
        "rs" => "rust",
        "java" => "java",
        "kt" => "kotlin",
        "cs" => "csharp",
        "sql" => "sql",
        _ => "",
    }
}

impl Files {
    pub fn new() -> Files {
        Files::default()
    }

    pub fn file_of(&mut self, path: &str, service: &str) {
        if !self.files.iter().any(|f| f.path == path) {
            self.files.push(FileRec {
                id: file_id(path),
                path: path.to_string(),
                service: service.to_string(),
                lang: lang_of(path).to_string(),
                content_hash: String::new(),
            });
        }
    }

    /// Adds one site behind the others of its file; line and place in the file
    /// count up. The service is "shop" unless the file was added before.
    pub fn site(&mut self, path: &str, source: SchemaSource, op: SchemaOp) -> &mut SchemaSite {
        self.file_of(path, "shop");
        let seq = self.places.entry(path.to_string()).or_insert(0);
        let at = *seq;
        *seq += 1;
        self.sites.push(SchemaSite {
            id: stable_id(&["schema", path, &at.to_string()]),
            symbol_id: stable_id(&["symbol", path]),
            file_path: path.to_string(),
            line: at * 10 + 1,
            end_line: at * 10 + 5,
            seq: at,
            source,
            certain: true,
            step: String::new(),
            after: Vec::new(),
            op,
        });
        self.sites.last_mut().expect("just added")
    }

    pub fn migration(&mut self, path: &str, op: SchemaOp) -> &mut SchemaSite {
        self.site(path, SchemaSource::Migration, op)
    }

    pub fn snapshot(&mut self, path: &str, op: SchemaOp) -> &mut SchemaSite {
        self.site(path, SchemaSource::Snapshot, op)
    }

    pub fn model(&mut self, path: &str, op: SchemaOp) -> &mut SchemaSite {
        self.site(path, SchemaSource::Model, op)
    }

    /// A step that names the steps before it.
    pub fn step(&mut self, path: &str, step: &str, after: &[&str], op: SchemaOp) {
        let site = self.migration(path, op);
        site.step = step.to_string();
        site.after = after.iter().map(|s| s.to_string()).collect();
    }

    /// The schema, checked.
    pub fn schema(&self) -> Schema {
        let found = argus_resolve::schema(&self.files, &self.sites);
        check(&found);
        for seed in 1..=6 {
            let (mut files, mut sites) = (self.files.clone(), self.sites.clone());
            let mut state = seed * 0x9E37_79B9 + 1;
            shuffle(&mut files, &mut state);
            shuffle(&mut sites, &mut state);
            assert_eq!(found, argus_resolve::schema(&files, &sites), "shuffled input");
        }
        // Now and then the store hands the same sites over twice.
        let twice: Vec<SchemaSite> = self.sites.iter().chain(&self.sites).cloned().collect();
        assert_eq!(found, argus_resolve::schema(&self.files, &twice), "every site twice");
        found
    }

    /// The names that are no table, the same for every order of the input.
    pub fn no_tables(&self) -> Vec<NoTable> {
        let schema = self.schema();
        let found = argus_resolve::no_tables(&self.sites, &schema);
        let mut state = 7;
        for _ in 0..6 {
            let mut sites = self.sites.clone();
            shuffle(&mut sites, &mut state);
            assert_eq!(found, argus_resolve::no_tables(&sites, &schema), "shuffled input");
        }
        found
    }

    /// The one database there must be.
    pub fn only(&self) -> Database {
        let mut found = self.schema().databases;
        assert_eq!(found.len(), 1, "{found:#?}");
        found.remove(0)
    }
}

/// What was seen and not understood, of all databases.
pub fn said(schema: &Schema) -> Vec<&str> {
    let unread = schema.databases.iter().flat_map(|d| &d.unread);
    unread.map(|p| p.what.as_str()).collect()
}

pub fn shuffle<T>(items: &mut [T], state: &mut u64) {
    for i in (1..items.len()).rev() {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let j = (*state >> 33) as usize % (i + 1);
        items.swap(i, j);
    }
}

/// What holds for every schema, whatever it was made from.
pub fn check(schema: &Schema) {
    let mut names = BTreeSet::new();
    for db in &schema.databases {
        assert!(
            names.insert((db.source, db.name.clone())),
            "two databases {:?}",
            db.name
        );
        let empty = db.tables.is_empty() && db.enums.is_empty() && db.unread.is_empty() && db.extensions.is_empty();
        assert!(!empty, "a database of nothing: {:?}", db.name);
        let mut tables = BTreeSet::new();
        for t in &db.tables {
            // Labels and relationship types are told apart by their case.
            let name = match is_graph_name(&t.name) {
                true => t.name.clone(),
                false => t.name.to_lowercase(),
            };
            assert!(tables.insert(name), "table twice: {}", t.name);
            assert!(!t.name.is_empty());
            let mut columns = BTreeSet::new();
            for c in &t.columns {
                assert!(
                    columns.insert(c.name.to_lowercase()),
                    "column twice: {}.{}",
                    t.name,
                    c.name
                );
            }
            let primary = t.keys.iter().filter(|k| k.kind == KeyKind::Primary).count();
            // A label of Neo4j can have several node keys.
            assert!(primary < 2 || is_graph_name(&t.name), "two primary keys: {}", t.name);
            for k in &t.keys {
                assert_eq!(k.to.is_some(), k.kind == KeyKind::Foreign, "{}: {k:?}", t.name);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------

/// `"id uuid"`: a column with its type; `"id"` has none.
pub fn column(written: &str) -> ColumnDef {
    let (name, data_type) = written.split_once(' ').unwrap_or((written, ""));
    ColumnDef {
        name: name.to_string(),
        data_type: data_type.to_string(),
        certain: true,
        ..ColumnDef::default()
    }
}

pub fn columns(written: &[&str]) -> Vec<ColumnDef> {
    written.iter().map(|c| column(c)).collect()
}

pub fn table(name: &str, written: &[&str]) -> TableDef {
    TableDef {
        name: name.to_string(),
        columns: columns(written),
        ..TableDef::default()
    }
}

pub fn create(name: &str, written: &[&str]) -> SchemaOp {
    SchemaOp::CreateTable(table(name, written))
}

pub fn create_with(name: &str, written: &[&str], keys: Vec<Key>) -> SchemaOp {
    SchemaOp::CreateTable(TableDef {
        keys,
        ..table(name, written)
    })
}

pub fn create_if_missing(name: &str, written: &[&str]) -> SchemaOp {
    SchemaOp::CreateTable(TableDef {
        if_missing: true,
        ..table(name, written)
    })
}

/// A class that stands for a table.
pub fn class(type_name: &str, name: &str, written: &[&str], includes: &[&str]) -> SchemaOp {
    SchemaOp::CreateTable(TableDef {
        type_name: type_name.to_string(),
        includes: includes.iter().map(|i| i.to_string()).collect(),
        ..table(name, written)
    })
}

pub fn mixin(type_name: &str, written: &[&str], includes: &[&str]) -> SchemaOp {
    SchemaOp::Mixin {
        type_name: type_name.to_string(),
        columns: columns(written),
        keys: Vec::new(),
        includes: includes.iter().map(|i| i.to_string()).collect(),
        relations: Vec::new(),
    }
}

/// What one class gives to the table of another.
pub fn of_type(type_name: &str, written: &[&str], keys: Vec<Key>) -> SchemaOp {
    SchemaOp::OfType {
        type_name: type_name.to_string(),
        columns: columns(written),
        keys,
    }
}

/// A column whose name follows from that of its field.
pub fn by_rule(written: &str) -> ColumnDef {
    ColumnDef {
        certain: false,
        ..column(written)
    }
}

/// A column behind a field of another name.
pub fn behind(written: &str, field: &str) -> ColumnDef {
    ColumnDef {
        field: field.to_string(),
        ..column(written)
    }
}

pub fn drop_table(table: &str) -> SchemaOp {
    SchemaOp::DropTable { table: table.into() }
}

pub fn rename_table(table: &str, to: &str) -> SchemaOp {
    SchemaOp::RenameTable {
        table: table.into(),
        to: to.into(),
    }
}

pub fn add(table: &str, written: &str) -> SchemaOp {
    SchemaOp::AddColumn {
        table: table.into(),
        column: column(written),
    }
}

pub fn drop_column(table: &str, column: &str) -> SchemaOp {
    SchemaOp::DropColumn {
        table: table.into(),
        column: column.into(),
    }
}

pub fn rename_column(table: &str, column: &str, to: &str) -> SchemaOp {
    SchemaOp::RenameColumn {
        table: table.into(),
        column: column.into(),
        to: to.into(),
    }
}

pub fn change_type(table: &str, column: &str, data_type: &str) -> SchemaOp {
    SchemaOp::ChangeColumn {
        table: table.into(),
        column: column.into(),
        data_type: Some(data_type.into()),
        nullable: None,
        default: None,
    }
}

pub fn add_key(table: &str, key: Key) -> SchemaOp {
    SchemaOp::AddKey {
        table: table.into(),
        key,
    }
}

pub fn drop_key(table: &str, name: &str) -> SchemaOp {
    SchemaOp::DropKey {
        table: table.into(),
        name: name.into(),
    }
}

pub fn unread(table: &str, why: &str) -> SchemaOp {
    SchemaOp::Unread {
        table: table.into(),
        why: why.into(),
    }
}

pub fn create_enum(name: &str, values: &[&str]) -> SchemaOp {
    SchemaOp::CreateEnum {
        name: name.into(),
        values: values.iter().map(|v| v.to_string()).collect(),
    }
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

pub fn key(kind: KeyKind, name: &str, over: &[&str]) -> Key {
    Key {
        guessed: false,
        line: 0,
        file: String::new(),
        kind,
        name: name.to_string(),
        columns: over.iter().map(|c| c.to_string()).collect(),
        to: None,
        condition: String::new(),
        ..Key::default()
    }
}

pub fn primary(over: &[&str]) -> Key {
    key(KeyKind::Primary, "", over)
}

pub fn index(name: &str, over: &[&str]) -> Key {
    key(KeyKind::Index, name, over)
}

pub fn foreign(over: &[&str], table: &str, columns: &[&str]) -> Key {
    Key {
        to: Some(Reference {
            table: table.to_string(),
            by_type: false,
            columns: columns.iter().map(|c| c.to_string()).collect(),
            on_delete: String::new(),
        }),
        ..key(KeyKind::Foreign, "", over)
    }
}

pub fn foreign_to_class(over: &[&str], class: &str) -> Key {
    let mut key = foreign(over, class, &[]);
    key.to.as_mut().expect("a reference").by_type = true;
    key
}

// ---------------------------------------------------------------------------
// Reading results
// ---------------------------------------------------------------------------

pub fn database<'s>(schema: &'s Schema, name: &str) -> &'s Database {
    let found: Vec<&Database> = schema.databases.iter().filter(|d| d.name == name).collect();
    assert_eq!(
        found.len(),
        1,
        "databases called {name:?}: {:#?}",
        database_names(schema)
    );
    found[0]
}

pub fn database_names(schema: &Schema) -> Vec<(SchemaSource, &str)> {
    schema.databases.iter().map(|d| (d.source, d.name.as_str())).collect()
}

pub fn table_names(db: &Database) -> Vec<&str> {
    db.tables.iter().map(|t| t.name.as_str()).collect()
}

pub fn table_of<'d>(db: &'d Database, name: &str) -> &'d Table {
    db.tables
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no table {name}: {:?}", table_names(db)))
}

pub fn enum_of<'d>(db: &'d Database, name: &str) -> &'d EnumDef {
    db.enums
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no enum {name}: {:#?}", db.enums))
}

pub fn names(table: &Table) -> Vec<&str> {
    table.columns.iter().map(|c| c.name.as_str()).collect()
}

pub fn column_of<'t>(table: &'t Table, name: &str) -> &'t ColumnDef {
    table
        .columns
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}: {:?}", names(table)))
}

/// Each key as `kind name(columns) -> table(columns)`, sorted.
pub fn keys(table: &Table) -> Vec<String> {
    let mut found: Vec<String> = table
        .keys
        .iter()
        .map(|k| {
            let mut text = format!("{:?} {}({})", k.kind, k.name, k.columns.join(", "));
            if let Some(to) = &k.to {
                let how = if to.by_type { "class " } else { "" };
                text.push_str(&format!(" -> {how}{}({})", to.table, to.columns.join(", ")));
            }
            if !k.condition.is_empty() {
                text.push_str(&format!(" where {}", k.condition));
            }
            text
        })
        .collect();
    found.sort();
    found
}

/// `file:line` of each change.
pub fn changes(table: &Table) -> Vec<String> {
    table.changes.iter().map(|p| format!("{}:{}", p.file, p.line)).collect()
}

/// `class file` of each model.
pub fn models(table: &Table) -> Vec<String> {
    table.models.iter().map(|p| format!("{} {}", p.what, p.file)).collect()
}
