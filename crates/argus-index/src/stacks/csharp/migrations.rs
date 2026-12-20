//! Migrations of Entity Framework Core: what `Up` does with a
//! `MigrationBuilder`, call by call.

use super::entities::with_schema;
use super::fluent::on_delete;
use super::syntax::{children, number, one_line, Args, Chain, Link, Type};
use super::walk::Reader;
use crate::ddl;
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Calls that change no table.
const NO_TABLES: &[&str] = &[
    "AlterSequence",
    "CreateSequence",
    "DropSequence",
    "RenameSequence",
    "RestartSequence",
    "EnsureSchema",
    "DropSchema",
    "Annotation",
    "OldAnnotation",
    "GetType",
    "ToString",
    "IsSqlServer",
    "IsNpgsql",
    "IsSqlite",
    "IsMySql",
];

impl<'a> Reader<'_, 'a> {
    /// The calls on a `MigrationBuilder`. Outside of `Up` nobody can say here in
    /// which direction they are used.
    pub(super) fn migration_links(&mut self, up: bool, links: &[Link<'a>]) {
        let Some(link) = links.first() else { return };
        let Some(args) = link.args.clone() else { return };
        let node = links.last().map_or(link.node, |l| l.node);
        if NO_TABLES.contains(&link.name) {
            return;
        }
        if !up {
            let table = args.named("table").or_else(|| args.get("name", 0));
            let table = table.map_or_else(String::new, |t| self.name_in(t).0);
            let why = format!("{} in a method that is not Up", link.name);
            self.step(node, false, SchemaOp::Unread { table, why });
            return;
        }
        match link.name {
            "CreateTable" => self.create_table(&args, node),
            "Sql" => self.migration_sql(&args, node),
            "AlterDatabase" => self.enums(&links[1..], node),
            "InsertData" | "UpdateData" | "DeleteData" => {
                if let Some(table) = args.get("table", 0) {
                    let (table, certain) = self.name_in(table);
                    self.fact(fact::DB_WRITE, &table, "", node, certain);
                }
            }
            _ => self.small_step(link, &args, &links[1..], node),
        }
    }

    fn step(&mut self, node: Node, certain: bool, op: SchemaOp) {
        let certain = certain && !self.frame().conditional;
        self.site(self.src.lines(node), SchemaSource::Migration, certain, op);
    }

    /// A text argument, "" with no such argument.
    fn word(&self, args: &Args<'a>, name: &str, position: usize) -> (String, bool) {
        let node = args.get(name, position).filter(|n| n.kind() != "null_literal");
        node.map_or_else(|| (String::new(), true), |n| self.name_in(n))
    }

    fn small_step(&mut self, link: &Link<'a>, args: &Args<'a>, annotations: &[Link<'a>], node: Node<'a>) {
        // Where the schema stands differs; nobody writes it without its name.
        let schema_at = match link.name {
            "DropTable" => 1,
            "DropColumn"
            | "DropIndex"
            | "DropForeignKey"
            | "DropPrimaryKey"
            | "DropUniqueConstraint"
            | "DropCheckConstraint" => 2,
            "RenameColumn" | "CreateIndex" | "AddPrimaryKey" | "AddUniqueConstraint" | "AddCheckConstraint" => 3,
            _ => usize::MAX,
        };
        let (schema, schema_certain) = self.word(args, "schema", schema_at);
        let (name, name_certain) = self.word(args, "name", 0);
        let (bare, table_certain) = self.word(args, "table", 1);
        let table = with_schema(Some(&schema), &bare);
        let certain = schema_certain && name_certain && table_certain;
        let key = |kind: KeyKind, columns: Vec<String>| Key {
            kind,
            name: name.clone(),
            columns,
            ..Key::default()
        };
        let columns = || {
            let columns = args.named("columns").or_else(|| args.get("column", 2));
            columns.map_or_else(Vec::new, |c| self.names_in(c))
        };
        let op = match link.name {
            "DropTable" => SchemaOp::DropTable {
                table: with_schema(Some(&schema), &name),
            },
            "RenameTable" => {
                let (schema, _) = self.word(args, "schema", 1);
                let (new_name, _) = self.word(args, "newName", 2);
                let (new_schema, _) = self.word(args, "newSchema", 3);
                let new_name = if new_name.is_empty() { &name } else { &new_name };
                let new_schema = if new_schema.is_empty() { &schema } else { &new_schema };
                SchemaOp::RenameTable {
                    table: with_schema(Some(&schema), &name),
                    to: with_schema(Some(new_schema), new_name),
                }
            }
            "AddColumn" => SchemaOp::AddColumn {
                table,
                column: ColumnDef {
                    name: name.clone(),
                    certain: name_certain,
                    ..self.column_def(link, args, annotations)
                },
            },
            "AlterColumn" => {
                let column = self.column_def(link, args, annotations);
                let had_default = ["oldDefaultValue", "oldDefaultValueSql"];
                let had_default = had_default.iter().any(|a| args.named(a).is_some());
                SchemaOp::ChangeColumn {
                    table,
                    column: name.clone(),
                    data_type: Some(column.data_type).filter(|t| !t.is_empty()),
                    nullable: column.nullable,
                    default: column.default.or(had_default.then(String::new)),
                }
            }
            "DropColumn" => SchemaOp::DropColumn {
                table,
                column: name.clone(),
            },
            "RenameColumn" => SchemaOp::RenameColumn {
                table,
                column: name.clone(),
                to: self.word(args, "newName", 2).0,
            },
            "CreateIndex" => {
                let unique = args.get("unique", 4).is_some_and(|u| self.src.text(u) == "true");
                let kind = if unique { KeyKind::Unique } else { KeyKind::Index };
                let mut key = key(kind, columns());
                key.condition = self.word(args, "filter", 5).0;
                SchemaOp::AddKey { table, key }
            }
            "AddPrimaryKey" => SchemaOp::AddKey {
                table,
                key: key(KeyKind::Primary, columns()),
            },
            "AddUniqueConstraint" => SchemaOp::AddKey {
                table,
                key: key(KeyKind::Unique, columns()),
            },
            "AddCheckConstraint" => {
                let mut key = key(KeyKind::Check, Vec::new());
                key.condition = self.word(args, "sql", 2).0;
                SchemaOp::AddKey { table, key }
            }
            "AddForeignKey" => {
                let mut key = key(KeyKind::Foreign, columns());
                key.to = Some(self.reference(args));
                SchemaOp::AddKey { table, key }
            }
            "DropIndex" | "DropForeignKey" | "DropPrimaryKey" | "DropUniqueConstraint" | "DropCheckConstraint" => {
                SchemaOp::DropKey {
                    table,
                    name: name.clone(),
                }
            }
            "AlterTable" => match args.named("comment") {
                Some(comment) => SchemaOp::Comment {
                    table: with_schema(Some(&schema), &name),
                    column: String::new(),
                    text: self.text_of(comment).whole().unwrap_or_default(),
                },
                None => return,
            },
            "RenameIndex" => {
                let to = self.word(args, "newName", 1).0;
                let table = with_schema(Some(&schema), &self.word(args, "table", 2).0);
                let why = format!("renames the index {name} to {to}");
                return self.step(node, false, SchemaOp::Unread { table, why });
            }
            other => {
                // An extension method of this project or of a provider.
                let why = format!("{other} is not known");
                return self.step(
                    node,
                    false,
                    SchemaOp::Unread {
                        table: String::new(),
                        why,
                    },
                );
            }
        };
        self.step(node, certain, op);
    }

    /// Type, null and default of `table.Column<int>(type: "integer", ...)` and
    /// `AddColumn<int>(...)`. A column is `NOT NULL` unless `nullable: true`.
    fn column_def(&self, link: &Link<'a>, args: &Args<'a>, annotations: &[Link<'a>]) -> ColumnDef {
        let src = self.src;
        // `AddColumn` has the column and the table first, and the schema in between.
        let shift = if link.name == "Column" { 0 } else { 2 };
        let written = args.get("type", shift).and_then(|t| self.text_of(t).whole());
        let length = args.get("maxLength", shift + 2).and_then(|l| number(src, l));
        let precision = args.named("precision").and_then(|p| number(src, p));
        let scale = args.named("scale").and_then(|p| number(src, p));
        let size = [length.or(precision), scale].into_iter().flatten().collect::<Vec<_>>();
        let given = link.types.first().map_or_else(String::new, |t| one_line(src.text(*t)));
        let data_type = written.unwrap_or_else(|| match size.as_slice() {
            [] => given,
            size => format!("{given}({})", size.join(", ")),
        });
        let sql = args.named("defaultValueSql").and_then(|d| self.text_of(d).whole());
        let value = args.named("defaultValue").filter(|d| d.kind() != "null_literal");
        let generated = args.named("computedColumnSql").is_some()
            || args.named("rowVersion").is_some_and(|r| src.text(r) == "true")
            || annotations.iter().any(|a| self.is_identity(a));
        let comment = args.named("comment").and_then(|c| self.text_of(c).whole());
        ColumnDef {
            data_type,
            nullable: Some(args.named("nullable").is_some_and(|n| src.text(n) == "true")),
            default: sql.or_else(|| value.map(|v| self.default_text(v))),
            generated,
            certain: true,
            line: src.lines(link.node).0,
            comment: comment.unwrap_or_default(),
            ..ColumnDef::default()
        }
    }

    /// `.Annotation("SqlServer:Identity", "1, 1")`: the database counts.
    fn is_identity(&self, link: &Link<'a>) -> bool {
        let name = link.arg("name", 0).and_then(|n| self.text_of(n).whole());
        let value = link.arg("value", 1).map_or("", |v| self.src.text(v));
        link.name == "Annotation"
            && name.is_some_and(|name| match name.as_str() {
                "SqlServer:Identity" | "Sqlite:Autoincrement" | "MySql:ValueGeneratedOnAdd" | "Oracle:Identity" => true,
                name => {
                    name.ends_with(":ValueGenerationStrategy")
                        && (value.contains("Identity") || value.contains("Serial"))
                }
            })
    }

    fn reference(&self, args: &Args<'a>) -> Reference {
        let schema = args.named("principalSchema").map(|s| self.name_in(s).0);
        let columns = args
            .named("principalColumns")
            .or_else(|| args.get("principalColumn", 3));
        let action = args.named("onDelete").map_or("", |a| self.src.text(a));
        Reference {
            table: with_schema(schema.as_deref(), &self.word(args, "principalTable", 2).0),
            by_type: false,
            columns: columns.map_or_else(Vec::new, |c| self.names_in(c)),
            on_delete: on_delete(action.rsplit('.').next().unwrap_or("")).to_string(),
        }
    }

    fn create_table(&mut self, args: &Args<'a>, node: Node<'a>) {
        let src = self.src;
        let (name, name_certain) = self.word(args, "name", 0);
        let (schema, schema_certain) = self.word(args, "schema", 2);
        let mut table = TableDef {
            name: with_schema(Some(&schema), &name),
            comment: self.word(args, "comment", 4).0,
            ..TableDef::default()
        };
        // The constraints name the properties of the anonymous type.
        let mut by_property: HashMap<&str, String> = HashMap::new();
        for (property, value) in self.column_list(args.get("columns", 1)) {
            let chain = Chain::of(src, value);
            let Some(at) = chain.links.iter().position(|l| l.name == "Column") else {
                continue;
            };
            let link = &chain.links[at];
            let link_args = link.args.clone().unwrap_or_default();
            let written = link_args.named("name").map(|n| self.name_in(n));
            let mut column = self.column_def(link, &link_args, &chain.links[at + 1..]);
            column.line = src.lines(value).0;
            (column.name, column.certain) = written.unwrap_or((property.to_string(), true));
            if column.name != property {
                column.field = property.to_string();
            }
            by_property.insert(property, column.name.clone());
            table.columns.push(column);
        }
        if table.columns.is_empty() {
            let why = "its columns are not written in the call".to_string();
            let table = table.name;
            return self.step(node, false, SchemaOp::Unread { table, why });
        }
        let column = |name: String| by_property.get(name.as_str()).cloned().unwrap_or(name);
        for call in args.get("constraints", 3).map_or_else(Vec::new, lambda_calls) {
            let chain = Chain::of(src, call);
            let Some(link) = chain.links.first() else { continue };
            let args = link.args.clone().unwrap_or_default();
            let of = |name: &str, at: usize| {
                let columns = args.get(name, at).map_or_else(Vec::new, |c| self.columns_in(c));
                columns.into_iter().map(&column).collect::<Vec<_>>()
            };
            let key = |kind: KeyKind, columns: Vec<String>| Key {
                kind,
                name: self.word(&args, "name", 0).0,
                columns,
                ..Key::default()
            };
            table.keys.push(match link.name {
                "PrimaryKey" => key(KeyKind::Primary, of("columns", 1)),
                "UniqueConstraint" => key(KeyKind::Unique, of("columns", 1)),
                "CheckConstraint" => Key {
                    condition: self.word(&args, "sql", 1).0,
                    ..key(KeyKind::Check, Vec::new())
                },
                "ForeignKey" => {
                    let one = of("column", 1);
                    Key {
                        to: Some(self.reference(&args)),
                        ..key(KeyKind::Foreign, if one.is_empty() { of("columns", 1) } else { one })
                    }
                }
                _ => continue,
            });
        }
        self.step(node, name_certain && schema_certain, SchemaOp::CreateTable(table));
    }

    /// The properties of `table => new { Id = table.Column<int>(), ... }`.
    fn column_list(&self, lambda: Option<Node<'a>>) -> Vec<(&'a str, Node<'a>)> {
        let body = lambda.and_then(|l| l.child_by_field_name("body"));
        let Some(body) = body.filter(|b| b.kind() == "anonymous_object_creation_expression") else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut name = None;
        for part in children(body) {
            match (part.kind(), name) {
                ("identifier", None) => name = Some(self.src.text(part)),
                (_, Some(property)) => {
                    found.push((property, part));
                    name = None;
                }
                _ => {}
            }
        }
        found
    }

    /// `x => x.Id` and `x => new { x.A, x.B }`.
    fn columns_in(&self, lambda: Node<'a>) -> Vec<String> {
        let Some(body) = lambda.child_by_field_name("body") else {
            return Vec::new();
        };
        let parts = match body.kind() {
            "anonymous_object_creation_expression" => children(body),
            _ => vec![body],
        };
        let names = parts.into_iter().filter(|p| p.kind() == "member_access_expression");
        let names = names.filter_map(|p| p.child_by_field_name("name"));
        names.map(|n| Type::of(self.src, n).name.to_string()).collect()
    }

    fn migration_sql(&mut self, args: &Args<'a>, node: Node<'a>) {
        let Some(value) = args.get("sql", 0) else { return };
        let text = self.text_of(value);
        let Some(whole) = text.whole() else {
            let why = "SQL text that is not written here".to_string();
            let table = String::new();
            self.step(node, false, SchemaOp::Unread { table, why });
            self.run_sql(value, node);
            return;
        };
        let lines = self.src.lines(value);
        let certain = !self.frame().conditional;
        for statement in ddl::statements(&whole, lines.0 + text.line_offset) {
            let statement = statement.within(lines);
            self.site(
                statement.lines,
                SchemaSource::Migration,
                certain && statement.certain,
                statement.op,
            );
        }
        self.run_sql(value, node);
    }

    /// PostgreSQL enums, which Entity Framework keeps in annotations of the
    /// database: `.Annotation("Npgsql:Enum:state", "new,paid")`.
    fn enums(&mut self, links: &[Link<'a>], node: Node<'a>) {
        let mut before: HashMap<String, String> = HashMap::new();
        let mut now: Vec<(String, String)> = Vec::new();
        for link in links {
            let name = link.arg("name", 0).and_then(|n| self.text_of(n).whole());
            let values = link.arg("value", 1).and_then(|n| self.text_of(n).whole());
            let (Some(name), Some(values)) = (name, values) else {
                continue;
            };
            let Some(name) = name.strip_prefix("Npgsql:Enum:") else {
                continue;
            };
            match link.name {
                "Annotation" => now.push((name.to_string(), values)),
                _ => drop(before.insert(name.to_string(), values)),
            }
        }
        let list = |values: &str| values.split(',').map(str::to_string).collect::<Vec<_>>();
        for (name, values) in now {
            let Some(old) = before.remove(&name) else {
                let values = list(&values);
                self.step(node, true, SchemaOp::CreateEnum { name, values });
                continue;
            };
            let old: HashSet<String> = list(&old).into_iter().collect();
            for value in list(&values).into_iter().filter(|v| !old.contains(v)) {
                let name = name.clone();
                self.step(node, true, SchemaOp::AddEnumValue { name, value });
            }
        }
        let mut gone: Vec<String> = before.into_keys().collect();
        gone.sort();
        for name in gone {
            self.step(node, true, SchemaOp::DropEnum { name });
        }
    }
}

/// The calls a lambda makes, in a block or as its only expression.
fn lambda_calls(lambda: Node) -> Vec<Node> {
    let Some(body) = lambda.child_by_field_name("body") else {
        return Vec::new();
    };
    if body.kind() == "invocation_expression" {
        return vec![body];
    }
    super::endpoints::calls_in(lambda)
}
