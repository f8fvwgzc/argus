//! Knex: `knex.schema.createTable("orders", (t) => { t.increments() })`.

use super::{Chain, Link, Place, Reader};
use crate::sites::{foreign, key, on_delete, sql_literal, unread};
use crate::typescript::strings::dotted;
use crate::typescript::{is_function_value, lines, text, unwrap};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use tree_sitter::Node;

/// What `knex.schema` can do, apart from asking.
const OPERATIONS: &[&str] = &[
    "createTable",
    "createTableIfNotExists",
    "createTableLike",
    "alterTable",
    "table",
    "dropTable",
    "dropTableIfExists",
    "renameTable",
    "raw",
];

/// Methods of a table that make a column whose name comes first.
const TYPES: &[&str] = &[
    "integer",
    "int",
    "tinyint",
    "smallint",
    "mediumint",
    "bigint",
    "bigInteger",
    "text",
    "string",
    "float",
    "double",
    "decimal",
    "boolean",
    "bool",
    "date",
    "datetime",
    "dateTime",
    "time",
    "timestamp",
    "timestamptz",
    "geometry",
    "geography",
    "point",
    "binary",
    "enum",
    "enu",
    "json",
    "jsonb",
    "uuid",
    "specificType",
    "increments",
    "bigIncrements",
    "bigincrements",
];

/// What one call on the table says.
enum Item {
    Column {
        column: ColumnDef,
        keys: Vec<Key>,
        /// `.alter()`: it changes a column that is there.
        alter: bool,
    },
    Op(SchemaOp, bool),
}

/// A call on the table, with its lines and whether it always happens.
struct Said {
    at: (i64, i64),
    certain: bool,
    item: Item,
}

impl<'t, 'a> Reader<'t, 'a> {
    /// Reads a chain on `knex.schema`. True when it was one; what stands in its
    /// other calls (`.then(() => ...)`) is left to the walk.
    pub(super) fn knex_call(
        &mut self,
        chain: &Chain<'t, 'a>,
        place: Place<'a>,
        stack: &mut Vec<(Node<'t>, Place<'a>)>,
    ) -> bool {
        let on_schema = chain.root.and_then(|root| dotted(root, self.src)).is_some_and(|root| {
            let (object, last) = root.rsplit_once('.').unwrap_or(("", root.as_str()));
            last == "schema" && !object.is_empty()
        });
        let is_knex = on_schema && chain.links.iter().any(|l| OPERATIONS.contains(&l.name));
        if !is_knex {
            return false;
        }
        let mut schema = None;
        let mut rest = Vec::new();
        for link in &chain.links {
            if link.name == "withSchema" {
                schema = link.args.first().and_then(|s| self.plain(*s));
                continue;
            }
            if !OPERATIONS.contains(&link.name) || link.name == "raw" {
                let sql = link.args.first().and_then(|a| self.pieces(*a));
                if let (Some((pieces, at)), "raw") = (sql, link.name) {
                    let certain = self.in_migration && !place.conditional;
                    self.sites.add_sql(&pieces, at, certain);
                    continue;
                }
                let mut inside = place.inside();
                inside.conditional |= link.name == "catch";
                rest.extend(link.args.iter().map(|a| (*a, inside)));
                continue;
            }
            self.knex_operation(link, schema.as_deref(), place);
        }
        stack.extend(rest.into_iter().rev());
        true
    }

    fn knex_operation(&mut self, link: &Link<'t, 'a>, schema: Option<&str>, place: Place<'a>) {
        // Outside of a migration nobody can say when it runs.
        let certain = self.in_migration && !place.conditional;
        let at = lines(link.node);
        let Some((name, whole)) = link.args.first().and_then(|n| self.word(*n)) else {
            let op = super::not_read("", link.name);
            self.sites.add(at, SchemaSource::Migration, false, op);
            return;
        };
        let sure = certain && whole;
        let in_schema = |name: String| match schema {
            Some(schema) => format!("{schema}.{name}"),
            None => name,
        };
        let table = in_schema(name);
        let build = match link.name {
            "dropTable" | "dropTableIfExists" => {
                self.sites
                    .add(at, SchemaSource::Migration, sure, SchemaOp::DropTable { table });
                return;
            }
            "renameTable" => {
                let to = link.args.get(1).and_then(|n| self.word(*n));
                let (op, known) = match to {
                    Some((to, known)) => (
                        SchemaOp::RenameTable {
                            table,
                            to: in_schema(to),
                        },
                        known,
                    ),
                    None => (super::not_read(&table, link.name), false),
                };
                self.sites.add(at, SchemaSource::Migration, sure && known, op);
                return;
            }
            "createTableLike" => None,
            _ => link.args.iter().skip(1).find_map(|f| self.callback(*f)),
        };
        let Some(build) = build else {
            // Kysely starts the same way and goes on with other calls.
            let op = super::not_read(&table, link.name);
            self.sites.add(at, SchemaSource::Migration, false, op);
            return;
        };
        let (said, mut complete) = self.said(build, &table);
        if !link.name.starts_with("createTable") {
            for one in said {
                let sure = sure && one.certain;
                for op in as_changes(&table, one.item) {
                    let (op, known) = op;
                    self.sites.add(one.at, SchemaSource::Migration, sure && known, op);
                }
            }
            if !complete {
                let op = unread(&table, "some of its changes are not written in this file");
                self.sites.add(at, SchemaSource::Migration, false, op);
            }
            return;
        }
        let mut made = TableDef {
            name: table.clone(),
            if_missing: link.name == "createTableIfNotExists",
            ..TableDef::default()
        };
        let mut primary: Vec<String> = Vec::new();
        let mut others = Vec::new();
        for one in said {
            match one.item {
                Item::Column { mut column, keys, .. } => {
                    column.certain &= one.certain;
                    for k in keys {
                        if k.kind == KeyKind::Primary {
                            primary.extend(k.columns);
                        } else {
                            made.keys.push(k);
                        }
                    }
                    made.columns.push(column);
                }
                Item::Op(SchemaOp::AddKey { key, .. }, known) => {
                    complete &= known && one.certain;
                    made.keys.push(key);
                }
                Item::Op(SchemaOp::Comment { text, .. }, _) => made.comment = text,
                Item::Op(op, known) => others.push((one.at, op, known && one.certain)),
            }
        }
        if !primary.is_empty() {
            made.keys.insert(0, key(KeyKind::Primary, "", primary));
        }
        for k in made.keys.iter().filter(|k| k.kind == KeyKind::Primary) {
            for c in made.columns.iter_mut().filter(|c| k.columns.contains(&c.name)) {
                c.nullable = Some(false);
            }
        }
        self.sites.add(
            at,
            SchemaSource::Migration,
            sure && complete,
            SchemaOp::CreateTable(made),
        );
        for (at, op, known) in others {
            self.sites.add(at, SchemaSource::Migration, sure && known, op);
        }
    }

    fn callback(&self, node: Node<'t>) -> Option<Node<'t>> {
        let value = self.value(node);
        if is_function_value(value) {
            return Some(value);
        }
        (value.kind() == "identifier").then(|| self.function(text(value, self.src)))?
    }

    /// Every call on the table inside the function that builds it, in order.
    /// False when a part of it is done somewhere else.
    fn said(&self, build: Node<'t>, table: &str) -> (Vec<Said>, bool) {
        let mut found = Vec::new();
        let mut complete = true;
        let Some(first) = super::parameters(build, self.src)
            .first()
            .copied()
            .filter(|p| !p.is_empty())
        else {
            return (found, false);
        };
        let mut stack: Vec<(Node<'t>, &'a str, bool, usize)> = Vec::new();
        stack.extend(build.child_by_field_name("body").map(|b| (b, first, true, 0)));
        while let Some((n, t, certain, depth)) = stack.pop() {
            let mut inside = certain;
            match n.kind() {
                "if_statement" | "for_in_statement" | "for_statement" | "ternary_expression" => inside = false,
                "call_expression" => {
                    let Some(chain) = self.chain(n) else { continue };
                    let on_table = chain.root.is_some_and(|root| text(root, self.src) == t);
                    if on_table {
                        let items = self.knex_items(&chain, table);
                        let at = lines(n);
                        found.extend(items.into_iter().map(|item| Said { at, certain, item }));
                        continue;
                    }
                    // `addStamps(table)`
                    let first = &chain.links[0];
                    let given = first.args.iter().position(|a| text(unwrap(*a), self.src) == t);
                    if let Some(given) = given {
                        let helper = self.function(first.name).filter(|_| chain.root.is_none() && depth < 4);
                        let inner = helper.and_then(|h| {
                            let name = super::parameters(h, self.src).get(given).copied()?;
                            Some((h.child_by_field_name("body")?, name, certain, depth + 1))
                        });
                        complete &= inner.is_some() && found.len() < 5_000;
                        stack.extend(inner.filter(|_| found.len() < 5_000));
                        continue;
                    }
                }
                _ => {}
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.named_children(&mut c).collect();
            stack.extend(children.into_iter().rev().map(|child| (child, t, inside, depth)));
        }
        (found, complete)
    }

    /// What one chain on the table says: `t.string("name").notNullable()`.
    fn knex_items(&self, chain: &Chain<'t, 'a>, table: &str) -> Vec<Item> {
        let first = &chain.links[0];
        let arg = |at: usize| first.args.get(at).copied();
        let words = |at: usize| arg(at).and_then(|n| self.words(n));
        let t = || table.to_string();
        let unknown = || Item::Op(super::not_read(table, first.name), false);
        if TYPES.contains(&first.name) {
            return vec![self.knex_column(chain).unwrap_or_else(unknown)];
        }
        // The name of a key: a string, or in an object.
        let named = |at: usize| {
            let written = arg(at).map(|n| self.value(n));
            let written = written.and_then(|n| match n.kind() {
                "object" => ["indexName", "constraintName"].iter().find_map(|k| self.prop(n, k)),
                _ => Some(n),
            });
            written.and_then(|n| self.word(n)).map(|w| w.0).unwrap_or_default()
        };
        match first.name {
            "timestamps" => self.knex_stamps(first),
            "dropTimestamps" => {
                let camel = self.is(arg(0), "useCamelCase") == Some(true) || arg(0).is_some_and(|a| a.kind() == "true");
                let names = if camel {
                    ["createdAt", "updatedAt"]
                } else {
                    ["created_at", "updated_at"]
                };
                let drop = |column: &str| SchemaOp::DropColumn {
                    table: t(),
                    column: column.to_string(),
                };
                names.iter().map(|n| Item::Op(drop(n), true)).collect()
            }
            "primary" | "unique" | "index" => {
                let Some((columns, known)) = words(0) else {
                    return vec![unknown()];
                };
                let kind = match first.name {
                    "primary" => KeyKind::Primary,
                    "unique" => KeyKind::Unique,
                    _ => KeyKind::Index,
                };
                let mut k = key(kind, &named(1), columns);
                let predicate = first.args.iter().find_map(|a| self.prop(*a, "predicate"));
                k.condition = predicate.map(|p| self.source(p)).unwrap_or_default();
                vec![Item::Op(SchemaOp::AddKey { table: t(), key: k }, known)]
            }
            "foreign" => {
                let Some((columns, known)) = words(0) else {
                    return vec![unknown()];
                };
                match self.knex_reference(&chain.links[1..]) {
                    Some((to, whole)) => {
                        let mut k = foreign(columns, to);
                        k.name = named(1);
                        vec![Item::Op(SchemaOp::AddKey { table: t(), key: k }, known && whole)]
                    }
                    None => vec![unknown()],
                }
            }
            "check" => {
                let mut k = key(KeyKind::Check, &named(2), Vec::new());
                k.condition = arg(0).and_then(|c| self.word(c)).map(|w| w.0).unwrap_or_default();
                vec![Item::Op(SchemaOp::AddKey { table: t(), key: k }, true)]
            }
            "dropColumn" | "dropColumns" => {
                let mut items = Vec::new();
                for a in &first.args {
                    let Some((names, known)) = self.words(*a) else {
                        return vec![unknown()];
                    };
                    items.extend(
                        names
                            .into_iter()
                            .map(|column| Item::Op(SchemaOp::DropColumn { table: t(), column }, known)),
                    );
                }
                items
            }
            "renameColumn" => match words(0).zip(words(1)) {
                Some(((from, a), (to, b))) if from.len() == 1 && to.len() == 1 => {
                    let renamed = SchemaOp::RenameColumn {
                        table: t(),
                        column: from[0].clone(),
                        to: to[0].clone(),
                    };
                    vec![Item::Op(renamed, a && b)]
                }
                _ => vec![unknown()],
            },
            "setNullable" | "dropNullable" => match words(0) {
                Some((names, known)) => names
                    .into_iter()
                    .map(|column| {
                        let changed = SchemaOp::ChangeColumn {
                            table: t(),
                            column,
                            data_type: None,
                            nullable: Some(first.name == "setNullable"),
                            default: None,
                        };
                        Item::Op(changed, known)
                    })
                    .collect(),
                None => vec![unknown()],
            },
            "dropForeign" | "dropUnique" | "dropIndex" | "dropPrimary" | "dropChecks" => {
                let written = named(if first.name == "dropPrimary" { 0 } else { 1 });
                if !written.is_empty() {
                    return vec![Item::Op(
                        SchemaOp::DropKey {
                            table: t(),
                            name: written,
                        },
                        true,
                    )];
                }
                // Knex makes the name from the table and the columns.
                let end = match first.name {
                    "dropForeign" => "foreign",
                    "dropUnique" => "unique",
                    "dropIndex" => "index",
                    _ => return vec![unknown()],
                };
                let Some((columns, _)) = words(0) else {
                    return vec![unknown()];
                };
                let name = format!("{}_{}_{end}", table, columns.join("_")).to_ascii_lowercase();
                let name = name.replace(['.', '-'], "_");
                vec![Item::Op(SchemaOp::DropKey { table: t(), name }, false)]
            }
            "comment" => {
                let text = arg(0).and_then(|c| self.word(c)).map(|w| w.0).unwrap_or_default();
                let comment = SchemaOp::Comment {
                    table: t(),
                    column: String::new(),
                    text,
                };
                vec![Item::Op(comment, true)]
            }
            "engine" | "charset" | "collate" | "inherits" | "queryContext" => Vec::new(),
            _ => vec![unknown()],
        }
    }

    /// `t.timestamps(true, true)`: `created_at` and `updated_at`.
    fn knex_stamps(&self, link: &Link<'t, 'a>) -> Vec<Item> {
        let options = link
            .args
            .first()
            .copied()
            .map(|o| self.value(o))
            .filter(|o| o.kind() == "object");
        let is = |at: usize, name: &str| match options {
            Some(_) => self.is(options, name) == Some(true),
            None => link.args.get(at).is_some_and(|a| a.kind() == "true"),
        };
        let data_type = if is(0, "useTimestamps") {
            "timestamp"
        } else {
            "datetime"
        };
        let defaults = is(1, "defaultToNow");
        let names = match is(2, "useCamelCase") {
            true => ["createdAt", "updatedAt"],
            false => ["created_at", "updated_at"],
        };
        let column = |name: &&str| Item::Column {
            column: ColumnDef {
                name: name.to_string(),
                data_type: data_type.to_string(),
                nullable: Some(!defaults),
                default: defaults.then(|| "now()".to_string()),
                certain: true,
                line: lines(link.node).0,
                ..ColumnDef::default()
            },
            keys: Vec::new(),
            alter: false,
        };
        names.iter().map(column).collect()
    }

    /// `.references("id").inTable("users").onDelete("CASCADE")`
    fn knex_reference(&self, links: &[Link<'t, 'a>]) -> Option<(Reference, bool)> {
        let word = |name: &str| {
            let link = links.iter().find(|l| l.name == name)?;
            self.words(*link.args.first()?)
        };
        let (mut columns, mut whole) = word("references")?;
        let table = match word("inTable") {
            Some((table, known)) => {
                whole &= known;
                table.into_iter().next()?
            }
            None => {
                // `.references("users.id")`
                let written = columns.first()?.clone();
                let (table, column) = written.rsplit_once('.')?;
                columns = vec![column.to_string()];
                table.to_string()
            }
        };
        let rule = word("onDelete").and_then(|(rule, _)| rule.into_iter().next());
        let to = Reference {
            table,
            by_type: false,
            columns,
            on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
        };
        Some((to, whole))
    }

    fn knex_column(&self, chain: &Chain<'t, 'a>) -> Option<Item> {
        let first = &chain.links[0];
        let counts = first.name.to_ascii_lowercase().ends_with("increments");
        let (name, whole) = match first.args.first() {
            Some(name) if self.value(*name).kind() != "object" => self.word(*name)?,
            _ if counts => ("id".to_string(), true),
            _ => return None,
        };
        let rest: Vec<Node<'t>> = first.args.iter().skip(1).copied().collect();
        let options = first.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let mut column = ColumnDef {
            name,
            data_type: self.knex_type(first.name, &rest),
            nullable: Some(!counts),
            generated: counts,
            certain: whole,
            line: lines(first.node).0,
            ..ColumnDef::default()
        };
        let own = vec![column.name.clone()];
        let mut keys = Vec::new();
        if (counts || self.is(options, "primaryKey") == Some(true)) && self.is(options, "primaryKey") != Some(false) {
            keys.push(key(KeyKind::Primary, "", own.clone()));
            column.nullable = Some(false);
        }
        let mut alter = false;
        for link in &chain.links[1..] {
            let arg = link.args.first().copied();
            let named = || {
                let written = arg.map(|n| self.value(n));
                let written = written.and_then(|n| match n.kind() {
                    "object" => ["indexName", "constraintName"].iter().find_map(|k| self.prop(n, k)),
                    _ => Some(n),
                });
                written.and_then(|n| self.word(n)).map(|w| w.0).unwrap_or_default()
            };
            match link.name {
                "notNullable" | "notNull" => column.nullable = Some(false),
                "nullable" => column.nullable = Some(arg.is_none_or(|a| a.kind() != "false")),
                "primary" => {
                    keys.retain(|k| k.kind != KeyKind::Primary);
                    keys.push(key(KeyKind::Primary, &named(), own.clone()));
                    column.nullable = Some(false);
                }
                "unique" => keys.push(key(KeyKind::Unique, &named(), own.clone())),
                "index" => keys.push(key(KeyKind::Index, &named(), own.clone())),
                "references" => {
                    let (to, known) = self.knex_reference(&chain.links[1..])?;
                    column.certain &= known;
                    keys.push(foreign(own.clone(), to));
                }
                "withKeyName" => {
                    let last = keys.iter_mut().rev().find(|k| k.kind == KeyKind::Foreign);
                    if let Some(k) = last {
                        k.name = named();
                    }
                }
                "defaultTo" => column.default = arg.and_then(|d| self.knex_default(d)),
                "unsigned" => column.data_type.push_str(" unsigned"),
                "comment" => column.comment = arg.and_then(|c| self.word(c)).map(|w| w.0).unwrap_or_default(),
                "alter" => alter = true,
                _ => {}
            }
        }
        Some(Item::Column { column, keys, alter })
    }

    fn knex_type(&self, method: &str, rest: &[Node<'t>]) -> String {
        match method {
            "specificType" => {
                let written = rest.first().and_then(|t| self.word(*t)).map(|w| w.0);
                return written.unwrap_or_default();
            }
            "enum" | "enu" => {
                let name = rest
                    .get(1)
                    .and_then(|o| self.prop(*o, "enumName"))
                    .and_then(|n| self.plain(n));
                if let Some(name) = name {
                    return name;
                }
                let values = rest.first().and_then(|v| self.words(*v)).unwrap_or_default().0;
                let quoted: Vec<String> = values.iter().map(|v| sql_literal(v)).collect();
                return format!("enum({})", quoted.join(", "));
            }
            _ => {}
        }
        let sizes: Vec<&str> = rest
            .iter()
            .map(|n| self.value(*n))
            .take_while(|n| n.kind() == "number")
            .map(|n| text(n, self.src))
            .collect();
        match sizes.is_empty() {
            true => method.to_string(),
            false => format!("{method}({})", sizes.join(", ")),
        }
    }

    /// `knex.fn.now()`, `knex.raw("...")`, or a value.
    fn knex_default(&self, node: Node<'t>) -> Option<String> {
        let Some(chain) = self.chain(node) else {
            return self.literal(node);
        };
        let link = chain.links.last()?;
        match link.name {
            "now" => Some("now()".to_string()),
            "uuid" => Some("gen_random_uuid()".to_string()),
            "raw" => link.args.first().and_then(|a| self.word(*a)).map(|w| w.0),
            _ => Some(self.source(node)),
        }
    }
}

/// A call on a table that is there as changes of it.
fn as_changes(table: &str, item: Item) -> Vec<(SchemaOp, bool)> {
    let (column, keys, alter) = match item {
        Item::Op(op, known) => return vec![(op, known)],
        Item::Column { column, keys, alter } => (column, keys, alter),
    };
    let first = if alter {
        SchemaOp::ChangeColumn {
            table: table.to_string(),
            column: column.name,
            data_type: Some(column.data_type),
            nullable: column.nullable,
            default: Some(column.default.unwrap_or_default()),
        }
    } else {
        SchemaOp::AddColumn {
            table: table.to_string(),
            column,
        }
    };
    let mut found = vec![(first, true)];
    found.extend(super::add_keys(table, keys).map(|op| (op, true)));
    found
}
