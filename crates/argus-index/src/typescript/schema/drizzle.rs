//! Drizzle: `pgTable(...)` and its like for MySQL and SQLite, schemas, table
//! creators, enums, and groups of columns that tables share.

use super::{Chain, Link, Place, Reader};
use crate::facts::Piece;
use crate::sites::{foreign, key, on_delete, sql_literal, unread};
use crate::typescript::strings::dotted;
use crate::typescript::{arguments, is_function_value, lines, member_name, text, unwrap, Ctx};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

/// Functions that make a table.
const TABLES: &[&str] = &[
    "pgTable",
    "mysqlTable",
    "sqliteTable",
    "singlestoreTable",
    "gelTable",
    "mssqlTable",
    "cockroachTable",
];

const CREATORS: &[&str] = &[
    "pgTableCreator",
    "mysqlTableCreator",
    "sqliteTableCreator",
    "singlestoreTableCreator",
    "gelTableCreator",
    "mssqlTableCreator",
    "cockroachTableCreator",
];

const SCHEMAS: &[&str] = &[
    "pgSchema",
    "mysqlSchema",
    "mysqlDatabase",
    "singlestoreSchema",
    "gelSchema",
    "mssqlSchema",
    "cockroachSchema",
];

const ENUMS: &[&str] = &["pgEnum", "cockroachEnum"];

/// Most columns one file can have: groups of columns that contain each other
/// several times would grow without an end.
const MAX_COLUMNS: usize = 20_000;

/// How deep groups of columns and helper functions are followed.
const MAX_FOLLOWED: usize = 6;

/// What the names of a file stand for that Drizzle gives them.
#[derive(Default)]
pub(super) struct Objects<'a> {
    /// The file imports Drizzle.
    imported: bool,
    tables: HashMap<&'a str, Table>,
    columns_read: std::cell::Cell<usize>,
}

/// A table bound to a name.
#[derive(Default)]
struct Table {
    name: String,
    certain: bool,
    /// Field -> column.
    columns: HashMap<String, String>,
}

/// A call that makes a table.
struct Maker<'t> {
    /// Which call of the chain it is.
    at: usize,
    schema: String,
    /// `(name) => `app_${name}``
    rename: Option<Node<'t>>,
    certain: bool,
    /// Only the shape of the call says that it makes a table.
    by_shape: bool,
    sqlite: bool,
}

#[derive(Default)]
struct Columns {
    found: Vec<Column>,
    includes: Vec<String>,
    /// False when there may be more columns than these.
    complete: bool,
}

struct Column {
    field: String,
    column: ColumnDef,
    keys: Vec<Key>,
    primary: bool,
    /// The builder is one of Drizzle's, or of this file.
    known: bool,
}

/// What the names inside the expressions of one table stand for.
#[derive(Clone, Copy)]
struct Around<'n> {
    /// The table itself: `t` in `(t) => [index().on(t.email)]`.
    own: &'n str,
    table: &'n str,
    columns: &'n HashMap<String, String>,
}

impl<'t, 'a> Reader<'t, 'a> {
    /// The name of a Drizzle function: `pgTable` for a name imported under an
    /// alias, for `pg.pgTable`, and for a constant of this file that is one.
    fn drizzle_name(&self, link: &Link<'t, 'a>, root: Option<Node<'t>>) -> Option<&'a str> {
        if let Some(root) = root {
            let (module, name) = self.imported(dotted(root, self.src)?.as_str())?;
            return (is_drizzle(module) && matches!(name, "*" | "default")).then_some(link.name);
        }
        let mut name = link.name;
        for _ in 0..3 {
            if let Some((module, original)) = self.imported(name) {
                return is_drizzle(module).then_some(original);
            }
            let alias = self.constants.get(name).copied().map(unwrap);
            name = text(alias.filter(|a| a.kind() == "identifier")?, self.src);
        }
        None
    }

    /// The call of a chain that makes a table.
    fn table_maker(&self, chain: &Chain<'t, 'a>) -> Option<Maker<'t>> {
        let first = chain.links.first()?;
        let made_by = |at: usize, certain: bool, by_shape: bool, sqlite: bool| Maker {
            at,
            schema: String::new(),
            rename: None,
            certain,
            by_shape,
            sqlite,
        };
        match self.drizzle_name(first, chain.root) {
            Some(name) if TABLES.contains(&name) => {
                return Some(made_by(0, true, false, name.starts_with("sqlite")));
            }
            // `pgSchema("auth").table("users", { ... })`
            Some(name) if SCHEMAS.contains(&name) => {
                chain.links.get(1).filter(|l| l.name == "table")?;
                let (schema, whole) = self.word(*first.args.first()?)?;
                return Some(Maker {
                    schema,
                    ..made_by(1, whole, false, false)
                });
            }
            Some(_) => return None,
            None => {}
        }
        let Some(root) = chain.root else {
            let creator = self.constants.get(first.name).and_then(|c| self.chain(*c));
            if let Some(creator) = creator {
                let name = self.drizzle_name(&creator.links[0], creator.root)?;
                if !CREATORS.contains(&name) || creator.links.len() > 1 {
                    return None;
                }
                let rename = creator.links[0].args.first().copied().map(unwrap);
                return Some(Maker {
                    rename: rename.filter(|r| is_function_value(*r)),
                    ..made_by(0, true, false, name.starts_with("sqlite"))
                });
            }
            // A creator of another file, or Drizzle handed on by a package of the project.
            let (_, name) = self.imported(first.name)?;
            let is_table = TABLES.contains(&name) || name.to_ascii_lowercase().contains("table");
            return is_table.then(|| made_by(0, false, true, name.starts_with("sqlite")));
        };
        // `pgTable.withRLS(...)`
        if first.name == "withRLS" {
            let (module, name) = self.imported(text(root, self.src))?;
            return (is_drizzle(module) && TABLES.contains(&name)).then(|| made_by(0, true, false, false));
        }
        if first.name != "table" || root.kind() != "identifier" {
            return None;
        }
        // `auth.table("users", { ... })`
        let object = text(root, self.src);
        match self.schema_named(object) {
            Some((schema, whole)) => Some(Maker {
                schema,
                ..made_by(0, whole, false, false)
            }),
            None => self.imported(object).map(|_| made_by(0, false, true, false)),
        }
    }

    /// `auth` after `const auth = pgSchema("auth")`.
    fn schema_named(&self, name: &str) -> Option<(String, bool)> {
        let chain = self.chain(*self.constants.get(name)?)?;
        let first = chain.links.first()?;
        let maker = self.drizzle_name(first, chain.root)?;
        SCHEMAS.contains(&maker).then(|| self.word(*first.args.first()?))?
    }

    /// The name of the table a call makes, and whether it is the real one.
    fn drizzle_table_name(&self, maker: &Maker<'t>, link: &Link<'t, 'a>) -> Option<(String, bool)> {
        let (written, mut certain) = self.word(*link.args.first()?)?;
        certain &= maker.certain;
        let mut name = written;
        if let Some(rename) = maker.rename {
            let parameter = super::parameters(rename, self.src).first().copied().unwrap_or("");
            let result = self.returned(rename).and_then(|r| self.filled(r, 0));
            match result {
                Some(pieces) if !parameter.is_empty() => {
                    let mut out = String::new();
                    for piece in pieces {
                        match piece {
                            Piece::Text(t) => out.push_str(&t),
                            Piece::Hole(expr) if expr == parameter => out.push_str(&name),
                            Piece::Hole(expr) => {
                                certain = false;
                                out.push_str(&format!("${{{expr}}}"));
                            }
                        }
                    }
                    name = out;
                }
                _ => {
                    // `(name) => name`
                    let same = self
                        .returned(rename)
                        .is_some_and(|r| !parameter.is_empty() && text(r, self.src) == parameter);
                    certain &= same;
                }
            }
        }
        if !maker.schema.is_empty() {
            name = format!("{}.{name}", maker.schema);
        }
        Some((name, certain))
    }

    /// Finds the tables that are bound to a name, with their columns: a foreign
    /// key can point at a table further down.
    pub(super) fn find_tables(&mut self) {
        self.drizzle.imported = self.imports.values().any(|(module, _)| is_drizzle(module));
        let mut found: Vec<(&'a str, Chain<'t, 'a>, Maker<'t>)> = Vec::new();
        for (name, value) in &self.constants {
            let Some(chain) = self.chain(*value) else { continue };
            if let Some(maker) = self.table_maker(&chain) {
                found.push((name, chain, maker));
            }
        }
        let names: Vec<(&'a str, Table)> = found
            .iter()
            .filter_map(|(bound, chain, maker)| {
                let link = chain.links.get(maker.at)?;
                let (name, certain) = self.drizzle_table_name(maker, link)?;
                let columns = self.drizzle_columns(*link.args.get(1)?, maker.sqlite, 0);
                if maker.by_shape && !columns.found.iter().any(|c| c.known) {
                    return None;
                }
                let columns = columns.found.into_iter().map(|c| (c.field, c.column.name));
                let table = Table {
                    name,
                    certain,
                    columns: columns.collect(),
                };
                Some((*bound, table))
            })
            .collect();
        self.drizzle.tables = names.into_iter().collect();
        self.drizzle.columns_read.set(0);
    }

    /// Reads a call that makes a table or an enum. True when it was one.
    pub(super) fn drizzle_call(&mut self, chain: &Chain<'t, 'a>, place: Place<'a>) -> bool {
        let Some(first) = chain.links.first() else { return false };
        let name = self.drizzle_name(first, chain.root);
        let certain = !place.conditional && !place.in_function;
        // Views, policies, roles and sequences are no tables.
        let is_relations = matches!(
            name,
            Some("relations" | "defineRelations" | "pgView" | "pgMaterializedView")
        );
        if is_relations {
            return true;
        }
        if let Some((op, whole)) = self.drizzle_enum(chain, name) {
            self.sites
                .add(lines(first.node), SchemaSource::Model, certain && whole, op);
            return true;
        }
        let Some(maker) = self.table_maker(chain) else {
            return false;
        };
        let link = &chain.links[maker.at];
        let Some(written) = link.args.get(1) else { return false };
        let columns = self.drizzle_columns(*written, maker.sqlite, 0);
        if maker.by_shape && !columns.found.iter().any(|c| c.known) {
            return false;
        }
        let at = lines(link.node);
        let Some((table, whole)) = self.drizzle_table_name(&maker, link) else {
            let op = unread("", "a table with a name that is put together when the program runs");
            self.sites.add(at, SchemaSource::Model, false, op);
            return true;
        };
        let mut by_field = HashMap::new();
        let mut definitions = Vec::new();
        let mut primary = Vec::new();
        let mut keys = Vec::new();
        for c in columns.found {
            by_field.insert(c.field, c.column.name.clone());
            if c.primary {
                primary.push(c.column.name.clone());
            }
            definitions.push(c.column);
            keys.extend(c.keys);
        }
        if !primary.is_empty() {
            keys.insert(0, key(KeyKind::Primary, "", primary));
        }
        for k in &mut keys {
            self.point_at(k, &table, &by_field);
        }
        let mut all_keys = true;
        if let Some(extra) = link.args.get(2) {
            let (more, complete) = self.drizzle_keys(*extra, &table, &by_field);
            keys.extend(more);
            all_keys = complete;
        }
        for k in keys.iter().filter(|k| k.kind == KeyKind::Primary) {
            for c in definitions.iter_mut().filter(|c| k.columns.contains(&c.name)) {
                c.nullable = Some(false);
            }
        }
        let type_name = self.exported.get(place.bound_to).copied().unwrap_or(place.bound_to);
        let op = SchemaOp::CreateTable(TableDef {
            name: table.clone(),
            type_name: type_name.to_string(),
            columns: definitions,
            keys,
            includes: columns.includes,
            ..TableDef::default()
        });
        self.sites
            .add(at, SchemaSource::Model, certain && whole && columns.complete, op);
        if !all_keys {
            let op = unread(&table, "some of its keys are not written in this file");
            self.sites.add(at, SchemaSource::Model, false, op);
        }
        true
    }

    /// `pgEnum("status", ["new", "paid"])`, `auth.enum("role", [...])`.
    fn drizzle_enum(&self, chain: &Chain<'t, 'a>, name: Option<&str>) -> Option<(SchemaOp, bool)> {
        let first = chain.links.first()?;
        let (link, schema) = match name {
            Some(name) if ENUMS.contains(&name) => (first, None),
            Some(name) if SCHEMAS.contains(&name) => {
                let link = chain.links.get(1).filter(|l| l.name == "enum")?;
                (link, Some(self.word(*first.args.first()?)?))
            }
            None if first.name == "enum" => (first, Some(self.schema_named(text(chain.root?, self.src))?)),
            _ => return None,
        };
        let (written, mut certain) = self.word(*link.args.first()?)?;
        let name = match schema {
            Some((schema, whole)) => {
                certain &= whole;
                format!("{schema}.{written}")
            }
            None => written,
        };
        let (values, whole) = link.args.get(1).map(|v| self.enum_values(*v)).unwrap_or_default();
        Some((SchemaOp::CreateEnum { name, values }, certain && whole))
    }

    /// The values of an enum: a list of strings, an object, an enum of the
    /// language, or `Object.values(...)` of one.
    fn enum_values(&self, node: Node<'t>) -> (Vec<String>, bool) {
        let mut node = unwrap(node);
        if let Some(chain) = self.chain(node) {
            let of_object =
                chain.links[0].name == "values" && chain.root.is_some_and(|r| text(r, self.src) == "Object");
            match chain.links[0].args.first().filter(|_| of_object) {
                Some(object) => node = unwrap(*object),
                None => return (Vec::new(), false),
            }
        }
        let body = self.enums.get(text(node, self.src)).copied();
        let object = body.unwrap_or_else(|| self.value(node));
        if !matches!(object.kind(), "object" | "enum_body") {
            return self.words(node).unwrap_or_default();
        }
        let mut whole = true;
        let mut values = Vec::new();
        let mut c = object.walk();
        for member in object.named_children(&mut c).filter(|m| m.kind() != "comment") {
            let value = member.child_by_field_name("value").and_then(|v| self.plain(v));
            whole &= value.is_some();
            values.extend(value);
        }
        (values, whole)
    }

    // -----------------------------------------------------------------------
    // Columns
    // -----------------------------------------------------------------------

    /// The columns of a table: an object, or a function that is given the
    /// builders (`(d) => ({ id: d.serial() })`).
    fn drizzle_columns(&self, node: Node<'t>, sqlite: bool, depth: usize) -> Columns {
        let mut columns = Columns {
            complete: true,
            ..Columns::default()
        };
        self.add_columns(node, "", sqlite, depth, &mut columns);
        columns
    }

    fn add_columns(&self, node: Node<'t>, builders: &str, sqlite: bool, depth: usize, columns: &mut Columns) {
        let value = self.value(node);
        if is_function_value(value) || value.kind() == "function_declaration" {
            let builders = super::parameters(value, self.src).first().copied().unwrap_or("");
            match self.returned(value).filter(|_| depth < MAX_FOLLOWED) {
                Some(object) => self.add_columns(object, builders, sqlite, depth + 1, columns),
                None => columns.complete = false,
            }
            return;
        }
        if value.kind() != "object" {
            columns.complete = false;
            return;
        }
        let mut c = value.walk();
        for member in value.named_children(&mut c) {
            let count = self.drizzle.columns_read.get() + 1;
            self.drizzle.columns_read.set(count);
            if count > MAX_COLUMNS {
                columns.complete = false;
                return;
            }
            let (field, builder) = match member.kind() {
                "comment" => continue,
                "spread_element" => {
                    if let Some(group) = member.named_child(0) {
                        self.add_group(group, builders, sqlite, depth, columns);
                    }
                    continue;
                }
                "shorthand_property_identifier" => (Some(text(member, self.src).to_string()), Some(member)),
                _ => (
                    member_name(member.child_by_field_name("key"), self.src),
                    member.child_by_field_name("value"),
                ),
            };
            let column = field.zip(builder).and_then(|(field, builder)| {
                let column = self.drizzle_column(&field, builder, builders, sqlite, depth)?;
                Some((field, column))
            });
            match column {
                Some((field, column)) => {
                    // A later field takes the place of one from a group.
                    let few = columns.found.len() < 2_000;
                    match columns.found.iter().position(|c| few && c.field == field) {
                        Some(at) => columns.found[at] = column,
                        None => columns.found.push(column),
                    }
                }
                None => columns.complete = false,
            }
        }
    }

    /// `...timestamps`, `...timestamps()`, `...shared.timestamps`.
    fn add_group(&self, group: Node<'t>, builders: &str, sqlite: bool, depth: usize, columns: &mut Columns) {
        let group = unwrap(group);
        let chain = self.chain(group).filter(|c| c.links.len() == 1);
        let name = match &chain {
            Some(chain) => match chain.root {
                Some(root) => dotted(root, self.src).map(|root| format!("{root}.{}", chain.links[0].name)),
                None => Some(chain.links[0].name.to_string()),
            },
            None => dotted(group, self.src),
        };
        let here = match (&chain, &name) {
            (Some(_), Some(name)) => self.function(name),
            _ => Some(self.value(group)).filter(|v| v.kind() == "object"),
        };
        if let Some(here) = here.filter(|_| depth < MAX_FOLLOWED) {
            self.add_columns(here, builders, sqlite, depth + 1, columns);
            return;
        }
        let name = name.unwrap_or_default();
        let (root, member) = name.split_once('.').unwrap_or((name.as_str(), ""));
        match self.imported(root) {
            // Others import the group under its own name.
            Some((_, "*" | "default")) if !member.is_empty() => {
                let name = member.rsplit('.').next().unwrap_or(member);
                columns.includes.push(name.to_string());
            }
            Some((_, name)) if member.is_empty() && !matches!(name, "*" | "default") => {
                columns.includes.push(name.to_string());
            }
            Some(_) => columns.includes.push(name.clone()),
            None => columns.complete = false,
        }
    }

    /// One column: `varchar("name", { length: 255 }).notNull()`.
    fn drizzle_column(
        &self,
        field: &str,
        builder: Node<'t>,
        builders: &str,
        sqlite: bool,
        depth: usize,
    ) -> Option<Column> {
        let value = self.value(builder);
        let mut column = ColumnDef {
            name: field.to_string(),
            nullable: Some(true),
            line: lines(builder).0,
            ..ColumnDef::default()
        };
        if matches!(
            value.kind(),
            "identifier" | "shorthand_property_identifier" | "member_expression"
        ) {
            // A column another file defines (`email: emailColumn`).
            column.nullable = None;
            return Some(Column {
                field: field.to_string(),
                column,
                keys: Vec::new(),
                primary: false,
                known: false,
            });
        }
        let chain = self.chain(value)?;
        let first = &chain.links[0];
        let is_builder = chain
            .root
            .is_some_and(|root| !builders.is_empty() && text(root, self.src) == builders);
        let drizzle = match is_builder {
            true => Some(first.name),
            false => self.drizzle_name(first, chain.root),
        };
        let mut found = Column {
            field: field.to_string(),
            column,
            keys: Vec::new(),
            primary: false,
            known: true,
        };
        match drizzle {
            Some(maker) => {
                self.name_column(&mut found, first);
                found.column.data_type = self.drizzle_type(maker, first);
                if maker.ends_with("erial") {
                    found.column.generated = true;
                    found.column.nullable = Some(false);
                }
            }
            None if chain.root.is_none() && first.name.is_empty() => return None,
            None => {
                let here = chain.root.is_none().then(|| self.function(first.name)).flatten();
                let made = here.filter(|_| depth < MAX_FOLLOWED).and_then(|f| self.returned(f));
                let of_helper = made.and_then(|made| self.drizzle_column(field, made, builders, sqlite, depth + 1));
                if let Some(of_helper) = of_helper {
                    found = of_helper;
                    found.column.line = lines(builder).0;
                } else {
                    self.name_column(&mut found, first);
                    match self.own_type(&chain) {
                        Some(data_type) => found.column.data_type = data_type,
                        // An enum or a type of another file.
                        None => {
                            found.known = false;
                            found.column.data_type = self.imported_type(&chain)?;
                        }
                    }
                }
            }
        }
        for link in &chain.links[1..] {
            self.drizzle_modifier(&mut found, link, sqlite);
        }
        if found.column.name != field {
            found.column.field = field.to_string();
        }
        for k in &mut found.keys {
            k.columns = vec![found.column.name.clone()];
        }
        Some(found)
    }

    /// The name written as the first argument. Without one the column is named
    /// after the field, by a rule that stands where the database is opened.
    fn name_column(&self, found: &mut Column, maker: &Link<'t, 'a>) {
        let name = maker.args.first().and_then(|n| self.word(*n));
        if let Some((name, whole)) = name.filter(|(name, _)| !name.is_empty()) {
            found.column.name = name;
            found.column.certain = whole;
        }
    }

    /// The type behind `status("status")` after `const status = pgEnum(...)`,
    /// or `const status = customType(...)`.
    fn own_type(&self, chain: &Chain<'t, 'a>) -> Option<String> {
        let first = chain.links.first().filter(|_| chain.root.is_none())?;
        let made = self.chain(*self.constants.get(first.name)?)?;
        let maker = self.drizzle_name(&made.links[0], made.root);
        if let Some((SchemaOp::CreateEnum { name, .. }, _)) = self.drizzle_enum(&made, maker) {
            return Some(name);
        }
        if maker != Some("customType") {
            return None;
        }
        let options = made.links[0].args.first().copied().filter(|o| o.kind() == "object")?;
        let mut c = options.walk();
        let function = options.named_children(&mut c).find_map(|member| {
            let name = member
                .child_by_field_name("name")
                .or_else(|| member.child_by_field_name("key"))?;
            let function = member.child_by_field_name("value").unwrap_or(member);
            (text(name, self.src) == "dataType").then_some(function)
        });
        let data_type = function.and_then(|f| self.returned(f)).and_then(|r| self.word(r));
        Some(data_type.map_or_else(|| first.name.to_string(), |(word, _)| word))
    }

    fn imported_type(&self, chain: &Chain<'t, 'a>) -> Option<String> {
        let first = &chain.links[0];
        let Some(root) = chain.root else {
            return self.imported(first.name).map(|(_, name)| name.to_string());
        };
        let root = dotted(root, self.src)?;
        self.imported(root.split('.').next()?)?;
        Some(format!("{root}.{}", first.name))
    }

    /// The SQL type a builder stands for, with its length or precision.
    fn drizzle_type(&self, maker: &str, link: &Link<'t, 'a>) -> String {
        let options = link.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let option = |name: &str| options.and_then(|o| self.prop(o, name)).map(|n| self.source(n));
        let is = |name: &str| self.is(options, name) == Some(true);
        let sized = |base: &str, size: Option<String>| match size {
            Some(size) => format!("{base}({size})"),
            None => base.to_string(),
        };
        match maker {
            "varchar" | "char" | "nvarchar" | "nchar" | "varbinary" | "binary" => sized(maker, option("length")),
            "numeric" | "decimal" => match (option("precision"), option("scale")) {
                (Some(precision), Some(scale)) => format!("{maker}({precision}, {scale})"),
                (precision, _) => sized(maker, precision),
            },
            "timestamp" | "time" | "datetime" | "datetime2" => {
                let base = sized(maker, option("precision").or_else(|| option("fsp")));
                if is("withTimezone") {
                    format!("{base} with time zone")
                } else {
                    base
                }
            }
            "interval" => {
                let fields = options.and_then(|o| self.prop(o, "fields")).and_then(|f| self.plain(f));
                let base = fields.map_or_else(|| maker.to_string(), |fields| format!("interval {fields}"));
                sized(&base, option("precision"))
            }
            "doublePrecision" => "double precision".to_string(),
            "vector" | "halfvec" | "sparsevec" | "bit" => sized(maker, option("dimensions")),
            "geometry" => {
                let kind = options.and_then(|o| self.prop(o, "type")).and_then(|t| self.plain(t));
                let parts: Vec<String> = kind.into_iter().chain(option("srid")).collect();
                sized(maker, (!parts.is_empty()).then(|| parts.join(", ")))
            }
            "mysqlEnum" | "singlestoreEnum" => {
                let values = link
                    .args
                    .iter()
                    .find_map(|a| self.items(*a).and_then(|_| self.words(*a)));
                let values = values.map(|(words, _)| words).unwrap_or_default();
                let quoted: Vec<String> = values.iter().map(|v| sql_literal(v)).collect();
                sized("enum", (!quoted.is_empty()).then(|| quoted.join(", ")))
            }
            "int" | "tinyint" | "smallint" | "mediumint" | "bigint" | "float" | "double" | "real" if is("unsigned") => {
                format!("{maker} unsigned")
            }
            _ => maker.to_string(),
        }
    }

    fn drizzle_modifier(&self, found: &mut Column, link: &Link<'t, 'a>, sqlite: bool) {
        let first = link.args.first().copied();
        let column = &mut found.column;
        match link.name {
            "notNull" => column.nullable = Some(false),
            "primaryKey" => {
                found.primary = true;
                column.nullable = Some(false);
                // SQLite counts every integer key up.
                let counts = sqlite && column.data_type == "integer";
                column.generated |= counts || self.is(first, "autoIncrement") == Some(true);
            }
            "autoincrement" | "generatedAlwaysAs" => column.generated = true,
            "generatedAlwaysAsIdentity" | "generatedByDefaultAsIdentity" | "identity" => {
                column.generated = true;
                column.nullable = Some(false);
            }
            "default" => column.default = first.and_then(|value| self.drizzle_default(value, &column.data_type)),
            "defaultNow" => column.default = Some("now()".to_string()),
            "defaultRandom" => column.default = Some("gen_random_uuid()".to_string()),
            "array" => {
                let size = first.filter(|n| n.kind() == "number").map_or("", |n| text(n, self.src));
                column.data_type.push_str(&format!("[{size}]"));
            }
            "unique" => {
                let name = first.and_then(|n| self.word(n)).map(|w| w.0).unwrap_or_default();
                found.keys.push(key(KeyKind::Unique, &name, Vec::new()));
            }
            "references" => {
                let target = first.filter(|f| is_function_value(*f)).and_then(|f| self.returned(f));
                let Some(mut to) = target.and_then(|t| self.drizzle_reference(t)) else {
                    return;
                };
                let rule = link.args.get(1).and_then(|o| self.prop(*o, "onDelete"));
                to.on_delete = rule
                    .and_then(|r| self.plain(r))
                    .map(|r| on_delete(&r))
                    .unwrap_or_default();
                found.keys.push(foreign(Vec::new(), to));
            }
            // `$type`, `$defaultFn`, `$onUpdate` and `$inferSelect` are the program's.
            _ => {}
        }
    }

    fn drizzle_default(&self, value: Node<'t>, data_type: &str) -> Option<String> {
        if let Some(sql) = self.drizzle_sql(value, None) {
            return Some(sql);
        }
        let value = self.value(value);
        if value.kind() == "array" && data_type.ends_with(']') {
            let (items, whole) = self.words(value)?;
            return whole.then(|| sql_literal(&format!("{{{}}}", items.join(","))));
        }
        self.literal(value).or_else(|| Some(self.source(value)))
    }

    /// The text of sql`...` with the columns in it by name. `None` for anything else.
    fn drizzle_sql(&self, node: Node<'t>, around: Option<Around>) -> Option<String> {
        let chain = self.chain(node)?;
        let first = chain.links.first().filter(|l| l.name == "sql" || l.name == "raw")?;
        let written = first.node.child_by_field_name("arguments")?;
        if written.kind() != "template_string" {
            // `sql.raw("now()")`
            return self.word(*first.args.first()?).map(|(word, _)| word);
        }
        let mut out = String::new();
        let mut c = written.walk();
        for part in written.named_children(&mut c) {
            let Some(inner) = part
                .named_child(0)
                .filter(|_| part.kind() == "template_substitution")
                .map(unwrap)
            else {
                out.push_str(text(part, self.src));
                continue;
            };
            let column = around.and_then(|around| self.column_of(inner, around));
            let known = column.or_else(|| self.word(inner).map(|(word, _)| word));
            out.push_str(&known.unwrap_or_else(|| format!("${{{}}}", self.source(inner))));
        }
        Some(super::collapse(&out))
    }

    // -----------------------------------------------------------------------
    // Keys
    // -----------------------------------------------------------------------

    /// `users.id` as a reference: the real table and column when they are in
    /// this file, else the names of the exported constant and its field. A
    /// reference to the table around it has no table yet.
    fn drizzle_reference(&self, target: Node<'t>) -> Option<Reference> {
        let written = dotted(target, self.src)?;
        let (object, field) = written.rsplit_once('.')?;
        if let Some(table) = self.drizzle.tables.get(object) {
            return Some(Reference {
                table: table.name.clone(),
                columns: vec![table.columns.get(field).cloned().unwrap_or_else(|| field.to_string())],
                ..Reference::default()
            });
        }
        let (root, member) = object.split_once('.').unwrap_or((object, ""));
        let table = match self.imported(root) {
            Some((_, name)) if member.is_empty() && !matches!(name, "*" | "default") => name,
            Some(_) if !member.is_empty() => member,
            _ => object,
        };
        Some(Reference {
            table: table.to_string(),
            by_type: true,
            columns: vec![field.to_string()],
            ..Reference::default()
        })
    }

    /// Nothing to settle for most keys; a name that is bound twice in the file
    /// can only be the table itself.
    fn point_at(&self, k: &mut Key, table: &str, columns: &HashMap<String, String>) {
        let Some(to) = k.to.as_mut().filter(|to| to.by_type) else {
            return;
        };
        let is_own = self
            .drizzle
            .tables
            .get(to.table.as_str())
            .is_some_and(|t| t.name == table);
        if is_own {
            to.table = table.to_string();
            to.by_type = false;
            for c in &mut to.columns {
                if let Some(name) = columns.get(c) {
                    c.clone_from(name);
                }
            }
        }
    }

    /// The name of the column behind `t.email`.
    fn column_of(&self, node: Node<'t>, around: Around) -> Option<String> {
        let written = dotted(unwrap(node), self.src)?;
        let (object, field) = written.rsplit_once('.')?;
        if object == around.own {
            let name = around.columns.get(field).map_or(field, String::as_str);
            return Some(name.to_string());
        }
        let table = self.drizzle.tables.get(object)?;
        Some(table.columns.get(field).cloned().unwrap_or_else(|| field.to_string()))
    }

    /// The third argument of a table: `(t) => [...]`, `(t) => ({ ... })`.
    fn drizzle_keys(&self, node: Node<'t>, table: &str, columns: &HashMap<String, String>) -> (Vec<Key>, bool) {
        let mut value = self.value(node);
        let mut own = "";
        if is_function_value(value) {
            own = super::parameters(value, self.src).first().copied().unwrap_or("");
            match self.returned(value) {
                Some(returned) => value = returned,
                None => return (Vec::new(), false),
            }
        }
        let around = Around { own, table, columns };
        let mut keys = Vec::new();
        let mut complete = true;
        if !matches!(value.kind(), "object" | "array") {
            return (keys, false);
        }
        let mut c = value.walk();
        for member in value.named_children(&mut c).filter(|n| n.kind() != "comment") {
            let written = match member.kind() {
                "pair" => member.child_by_field_name("value"),
                "spread_element" | "method_definition" => None,
                _ => Some(member),
            };
            let chain = written.and_then(|w| self.chain(self.value(w)));
            let name = chain
                .as_ref()
                .and_then(|chain| self.drizzle_name(chain.links.first()?, chain.root));
            match (chain, name) {
                (Some(chain), Some(name)) => keys.extend(self.drizzle_key(name, &chain, around)),
                _ => complete = false,
            }
        }
        (keys, complete)
    }

    /// `index("ix").on(t.email)`, `primaryKey({ columns: [t.a, t.b] })`,
    /// `foreignKey({ ... }).onDelete("cascade")`, `check("ck", sql`...`)`.
    fn drizzle_key(&self, maker: &str, chain: &Chain<'t, 'a>, around: Around) -> Option<Key> {
        let first = &chain.links[0];
        let options = first.args.first().copied();
        let named = |node: Option<Node<'t>>| node.and_then(|n| self.word(n)).map(|w| w.0).unwrap_or_default();
        let columns =
            |nodes: &[Node<'t>]| -> Vec<String> { nodes.iter().map(|n| self.key_expression(*n, around)).collect() };
        let list = |name: &str| -> Vec<Node<'t>> {
            let value = options.and_then(|o| self.prop(o, name));
            value
                .and_then(|v| self.items(v))
                .map(|(items, _)| items)
                .unwrap_or_default()
        };
        let mut k = match maker {
            "index" | "uniqueIndex" | "unique" | "vectorIndex" => {
                let kind = if maker.starts_with("unique") {
                    KeyKind::Unique
                } else {
                    KeyKind::Index
                };
                key(kind, &named(options), Vec::new())
            }
            "primaryKey" => match options.map(|o| self.value(o)).filter(|o| o.kind() == "object") {
                Some(object) => key(
                    KeyKind::Primary,
                    &named(self.prop(object, "name")),
                    columns(&list("columns")),
                ),
                None => key(KeyKind::Primary, "", columns(&first.args)),
            },
            "foreignKey" => {
                let targets: Vec<Reference> = list("foreignColumns")
                    .into_iter()
                    .filter_map(|n| self.foreign_column(n, around))
                    .collect();
                let mut to = targets.first()?.clone();
                to.columns = targets.into_iter().flat_map(|t| t.columns).collect();
                let mut k = foreign(columns(&list("columns")), to);
                k.name = named(options.and_then(|o| self.prop(o, "name")));
                k
            }
            "check" => {
                let mut k = key(KeyKind::Check, &named(options), Vec::new());
                let condition = first.args.get(1).copied();
                k.condition = condition
                    .and_then(|c| self.drizzle_sql(c, Some(around)))
                    .or_else(|| condition.map(|c| self.source(c)))
                    .unwrap_or_default();
                return Some(k);
            }
            // Policies and the like.
            _ => return None,
        };
        for link in &chain.links[1..] {
            let arg = link.args.first().copied();
            match link.name {
                "on" | "onOnly" => {
                    k.columns = columns(&link.args);
                    k.ops = self.index_ops(&link.args);
                }
                // `.using("gin", t.tags)`, and `.using(sql`...`)` of old versions
                "using" if link.args.len() > 1 => {
                    k.columns = columns(&link.args[1..]);
                    k.ops = self.index_ops(&link.args[1..]);
                    k.method = self.index_method(link.args[0]);
                }
                // MySQL's `.on(t.name).using("hash")`
                "using" => k.method = arg.map(|a| self.index_method(a)).unwrap_or_default(),
                // `.with({ m: 16, ef_construction: 64 })`
                "with" => k.options = arg.map(|a| self.index_options(a)).unwrap_or_default(),
                "where" => {
                    let condition = arg.and_then(|c| self.drizzle_sql(c, Some(around)));
                    k.condition = condition.or_else(|| arg.map(|c| self.source(c))).unwrap_or_default();
                }
                "onDelete" => {
                    if let (Some(to), Some(rule)) = (&mut k.to, arg.and_then(|a| self.plain(a))) {
                        to.on_delete = on_delete(&rule);
                    }
                }
                _ => {}
            }
        }
        Some(k)
    }

    /// How an index is kept, `"hnsw"` in small letters; "" for what is not one
    /// plain word, such as the `sql` template of old versions.
    fn index_method(&self, node: Node<'t>) -> String {
        let method = self
            .plain(node)
            .filter(|m| !m.is_empty() && !m.contains(char::is_whitespace));
        method.unwrap_or_default().to_lowercase()
    }

    /// The operator class of each column of an index, "" for one without:
    /// `t.embedding.op("vector_cosine_ops")`. Empty when no column has one.
    fn index_ops(&self, nodes: &[Node<'t>]) -> Vec<String> {
        let one = |node: &Node<'t>| {
            let chain = self.chain(*node);
            let op = chain.and_then(|chain| {
                let link = chain.links.into_iter().find(|link| link.name == "op")?;
                self.plain(*link.args.first()?)
            });
            op.unwrap_or_default()
        };
        let ops: Vec<String> = nodes.iter().map(one).collect();
        match ops.iter().all(String::is_empty) {
            true => Vec::new(),
            false => ops,
        }
    }

    /// The settings of an index as `name = value` with ", " between, of the
    /// object `{ m: 16, ef_construction: 64 }`. What is not written as such is
    /// left out.
    fn index_options(&self, node: Node<'t>) -> String {
        let mut settings: Vec<(String, Option<String>)> = Vec::new();
        self.settings(node, &mut settings, 0);
        let written = settings
            .into_iter()
            .filter_map(|(name, value)| Some(format!("{name} = {}", value?)));
        written.collect::<Vec<_>>().join(", ")
    }

    /// The entries of an object of settings in the order JavaScript keeps them,
    /// with what `...base` spreads in; `None` for a value that is not written.
    fn settings(&self, node: Node<'t>, out: &mut Vec<(String, Option<String>)>, depth: usize) {
        let object = self.value(node);
        if object.kind() != "object" || depth > 4 {
            // What it spreads in may write over each setting before it.
            out.iter_mut().for_each(|(_, value)| *value = None);
            return;
        }
        let mut c = object.walk();
        for member in object.named_children(&mut c) {
            if member.kind() == "spread_element" {
                if let Some(spread) = member.named_child(0) {
                    self.settings(spread, out, depth + 1);
                }
                continue;
            }
            let name = member_name(member.child_by_field_name("key"), self.src);
            let Some((name, value)) = name.zip(member.child_by_field_name("value")) else {
                continue;
            };
            let value = self.value(value);
            let written = match value.kind() {
                "number" | "true" | "false" => Some(self.source(value)),
                _ => self.plain(value),
            };
            // A name written again keeps its place and takes the new value.
            match out.iter_mut().find(|(known, _)| *known == name) {
                Some(entry) => entry.1 = written,
                None => out.push((name, written)),
            }
        }
    }

    fn foreign_column(&self, node: Node<'t>, around: Around) -> Option<Reference> {
        let written = dotted(unwrap(node), self.src)?;
        let (object, _) = written.rsplit_once('.')?;
        if object == around.own {
            return Some(Reference {
                table: around.table.to_string(),
                columns: vec![self.column_of(node, around)?],
                ..Reference::default()
            });
        }
        self.drizzle_reference(node)
    }

    /// One column of a key: `t.email`, sql`lower(...)`. The order of
    /// `t.createdAt.desc()` is left out: the name is what leads to the column.
    fn key_expression(&self, node: Node<'t>, around: Around) -> String {
        if let Some(name) = self.column_of(node, around) {
            return name;
        }
        if let Some(sql) = self.drizzle_sql(node, Some(around)) {
            return sql;
        }
        let Some(chain) = self.chain(node) else {
            return self.word(node).map_or_else(|| self.source(node), |(word, _)| word);
        };
        // `desc(t.createdAt)`
        let object = match chain.root {
            Some(root) => Some(root),
            None => chain.links[0].args.first().copied(),
        };
        let column = object.and_then(|o| self.column_of(o, around).or_else(|| self.drizzle_sql(o, Some(around))));
        column.unwrap_or_else(|| self.source(node))
    }

    /// `export const timestamps = { createdAt: timestamp() }`: columns that
    /// tables of other files spread into theirs.
    pub(super) fn drizzle_group(&mut self, name: &'a str, value: Node<'t>) {
        let Some(public) = self.exported.get(name).copied().filter(|_| self.drizzle.imported) else {
            return;
        };
        let object = match value.kind() {
            "object" => value,
            _ if super::is_function(value) => match self.returned(value).filter(|r| r.kind() == "object") {
                Some(object) => object,
                None => return,
            },
            _ => return,
        };
        // Objects of tables, queries and settings are no columns.
        let mut c = object.walk();
        let makes_column = |member: Node<'t>| {
            let chain = member.child_by_field_name("value").and_then(|v| self.chain(v));
            chain.is_some_and(|chain| {
                let name = self.drizzle_name(&chain.links[0], chain.root);
                name.is_some_and(is_column_builder)
            })
        };
        let is_group = object.named_children(&mut c).any(makes_column);
        if !is_group {
            return;
        }
        let columns = self.drizzle_columns(value, false, 0);
        if !columns.found.iter().any(|c| c.known) {
            return;
        }
        let mut definitions = Vec::new();
        let mut keys = Vec::new();
        for c in columns.found {
            if c.primary {
                keys.push(key(KeyKind::Primary, "", vec![c.column.name.clone()]));
            }
            definitions.push(c.column);
            keys.extend(c.keys);
        }
        let op = SchemaOp::Mixin {
            type_name: public.to_string(),
            columns: definitions,
            keys,
            includes: columns.includes,
            relations: Vec::new(),
        };
        self.sites.add(lines(value), SchemaSource::Model, columns.complete, op);
    }
}

fn is_drizzle(module: &str) -> bool {
    module == "drizzle-orm" || module.starts_with("drizzle-orm/")
}

/// False for what else `drizzle-orm/pg-core` exports.
fn is_column_builder(name: &str) -> bool {
    let others = [
        "sql",
        "index",
        "uniqueIndex",
        "unique",
        "primaryKey",
        "foreignKey",
        "check",
        "customType",
        "relations",
        "alias",
        "eq",
        "and",
        "or",
        "desc",
        "asc",
    ];
    let makes_objects = ["Table", "Creator", "Schema", "Policy", "Role", "View", "Sequence"];
    !others.contains(&name) && !ENUMS.contains(&name) && !makes_objects.iter().any(|end| name.ends_with(end))
}

/// The tables this file defines, by the name they are bound to: the name of the
/// table, and whether that is certain. For the facts about reads and writes.
pub(in crate::typescript) fn table_objects(root: Node, ctx: &Ctx) -> HashMap<String, (String, bool)> {
    let written = text(root, ctx.src);
    if !written.contains("drizzle-orm") && !TABLES.iter().any(|t| written.contains(t)) {
        return HashMap::new();
    }
    let mut reader = Reader::new(root, ctx);
    reader.find_tables();
    let tables = std::mem::take(&mut reader.drizzle.tables);
    tables
        .into_iter()
        .map(|(bound, table)| (bound.to_string(), (table.name, table.certain)))
        .collect()
}

/// True when a file imports Drizzle.
pub(in crate::typescript) fn is_imported(ctx: &Ctx) -> bool {
    ctx.import_sources.values().any(|(module, _)| is_drizzle(module))
}

/// The table `alias(users, "u")` gives another name.
pub(in crate::typescript) fn aliased<'t>(value: Node<'t>, ctx: &Ctx) -> Option<Node<'t>> {
    let function = value
        .child_by_field_name("function")
        .filter(|f| f.kind() == "identifier")?;
    let (module, name) = ctx.import_sources.get(text(function, ctx.src))?;
    let first = arguments(value).first().copied();
    first.filter(|_| is_drizzle(module) && (name == "alias" || name == "aliasedTable"))
}
