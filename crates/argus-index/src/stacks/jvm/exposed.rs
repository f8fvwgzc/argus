//! Exposed's tables: `object Users : IntIdTable("users") { val name = varchar("name", 50) }`.

use super::syntax::{self, Class, ClassKind, Link};
use super::{Place, Reader};
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use tree_sitter::Node;

pub(super) const PACKAGE: &str = "org.jetbrains.exposed";

/// The classes a table extends, with the type of the `id` some of them bring.
const TABLES: &[(&str, Option<&str>)] = &[
    ("Table", None),
    ("IdTable", None),
    ("IntIdTable", Some("integer")),
    ("LongIdTable", Some("long")),
    ("UUIDTable", Some("uuid")),
    ("UIntIdTable", Some("uinteger")),
    ("ULongIdTable", Some("ulong")),
    ("CompositeIdTable", None),
];

/// Whether an operation on a table writes it. `None` for any other name.
pub(super) fn operation(name: &str) -> Option<bool> {
    match name {
        "selectAll" | "select" | "selectBatched" | "slice" | "selectAllBatched" => Some(false),
        "insert"
        | "insertAndGetId"
        | "insertIgnore"
        | "insertIgnoreAndGetId"
        | "insertReturning"
        | "batchInsert"
        | "batchReplace"
        | "batchUpsert"
        | "replace"
        | "upsert"
        | "upsertReturning"
        | "update"
        | "updateReturning"
        | "deleteWhere"
        | "deleteAll"
        | "deleteIgnoreWhere"
        | "deleteReturning" => Some(true),
        _ => None,
    }
}

impl<'a> Reader<'a> {
    /// Reads an object that is a table, or an abstract class that gives its
    /// columns to tables.
    pub(super) fn exposed_table(&mut self, class: &Class<'a>, at: &Place<'a>, classes: &[Class<'a>]) {
        if !self.uses.exposed || matches!(class.kind, ClassKind::Interface | ClassKind::Enum) {
            return;
        }
        let Some(base) = class.bases.iter().find(|b| b.is_class) else {
            return;
        };
        let mut known = self.exposed_base(&base.ty.name);
        // `object Users : NamedTable("users")` below a class of this file.
        let mut above = known.is_none().then(|| base.ty.name.clone());
        let mut includes: Vec<String> = above.iter().cloned().collect();
        for _ in 0..8 {
            let Some(name) = above.take() else { break };
            let next = self.class_names.get(name.as_str());
            let next = next.and_then(|c| classes[*c].bases.iter().find(|b| b.is_class));
            if let Some(next) = next {
                known = self.exposed_base(&next.ty.name);
                above = known.is_none().then(|| next.ty.name.clone());
            }
        }
        let mut def = TableDef {
            type_name: class.name.to_string(),
            ..TableDef::default()
        };
        let mut primary = Vec::new();
        for f in &class.fields {
            self.exposed_column(f.name, f.value, f.line, at, &mut def, &mut primary);
        }
        // The base is in another file: a table only if it has columns.
        let sure = known.is_some();
        if !sure && def.columns.is_empty() {
            return;
        }
        let direct = self.exposed_base(&base.ty.name);
        if let Some(Some(id)) = direct {
            let name = base.args.get(1).map(|a| self.scope.eval(a.value, at.frame));
            let id = ColumnDef {
                name: name.and_then(|n| n.plain()).unwrap_or("id".to_string()),
                data_type: id.to_string(),
                nullable: Some(false),
                generated: true,
                certain: true,
                line: self.src.lines(class.node).0,
                ..ColumnDef::default()
            };
            primary = vec![id.name.clone()];
            def.columns.insert(0, id);
        }
        let name = self.exposed_keys(class, at, &mut def, &mut primary);
        if !primary.is_empty() {
            let key = Key {
                kind: KeyKind::Primary,
                name,
                columns: primary,
                ..Key::default()
            };
            def.keys.insert(0, key);
        }
        let lines = self.src.lines(class.node);
        if class.is_abstract || class.kind != ClassKind::Object {
            let op = SchemaOp::Mixin {
                type_name: class.name.to_string(),
                columns: def.columns,
                keys: def.keys,
                includes,
                relations: Vec::new(),
            };
            return self.site(at.id, lines, SchemaSource::Model, sure, op);
        }
        let written = base
            .args
            .iter()
            .find(|a| a.name.is_empty() || a.name == "name")
            .map(|a| self.scope.eval(a.value, at.frame))
            .filter(|v| v.has_text());
        let (name, name_sure) = match written {
            Some(name) => (name.key(), name.literal()),
            // Exposed takes the name of the object without `Table`.
            None => (class.name.trim_end_matches("Table").to_string(), false),
        };
        def.name = name;
        def.includes.append(&mut includes);
        self.fact(
            (at.id, (lines.0, lines.0)),
            fact::TABLE_MODEL,
            &def.name,
            "",
            sure && name_sure,
            "",
        );
        self.site(
            at.id,
            lines,
            SchemaSource::Model,
            sure && name_sure,
            SchemaOp::CreateTable(def),
        );
    }

    /// Whether a name is one of Exposed's tables, and the type of its `id`.
    fn exposed_base(&self, name: &str) -> Option<Option<&'static str>> {
        if !self.imports.is_from(name, PACKAGE) {
            return None;
        }
        let simple = syntax::last_segment(name);
        TABLES.iter().find(|(t, _)| *t == simple).map(|(_, id)| *id)
    }

    /// `val city = reference("city_id", Cities).nullable()`
    fn exposed_column(
        &self,
        field: &str,
        value: Option<Node<'a>>,
        line: i64,
        at: &Place<'a>,
        def: &mut TableDef,
        primary: &mut Vec<String>,
    ) {
        let Some(value) = value.filter(|v| matches!(v.kind(), "call_expression" | "infix_expression")) else {
            return;
        };
        // `(integer("city_id") references Cities.id).nullable()`
        let mut links: Vec<Link<'a>> = Vec::new();
        let mut infix: Vec<(&'a str, Node<'a>)> = Vec::new();
        let mut node = Some(value);
        for _ in 0..8 {
            let Some(n) = node else { break };
            if n.kind() == "infix_expression" {
                let parts = syntax::children(n);
                let [left, word, right] = parts.as_slice() else { return };
                infix.push((syntax::slice(*word, self.text), *right));
                node = Some(*left);
                continue;
            }
            let chain = syntax::chain(n, self.text);
            links.splice(0..0, chain.links);
            node = chain.root;
        }
        let Some((first, rest)) = links.split_first() else {
            return;
        };
        // `PrimaryKey(id)` is no column.
        let is_column = first.is_call && first.name.starts_with(char::is_lowercase);
        let Some(name) = first.arg(0, &["name"]).filter(|_| is_column) else {
            return;
        };
        if !matches!(name.kind(), "string_literal" | "identifier" | "binary_expression") {
            return;
        }
        let name = self.scope.eval(name, at.frame);
        if !name.has_text() {
            return;
        }
        let key = name.key();
        let is_pointer = matches!(first.name, "reference" | "optReference");
        let mut column = ColumnDef {
            field: if field == key { String::new() } else { field.to_string() },
            name: key.clone(),
            certain: name.literal(),
            nullable: Some(first.name.starts_with("opt")),
            line,
            ..ColumnDef::default()
        };
        let mut pointer = None;
        if is_pointer {
            if let Some(to) = first.arg(1, &["foreign", "refColumn"]) {
                pointer = Some((to, first));
            }
            column.data_type = "reference".to_string();
        } else {
            let sizes: Vec<&str> = first.args[1..]
                .iter()
                .filter(|a| !matches!(a.name, "collate" | "eagerLoading"))
                .map(|a| syntax::slice(a.value, self.text))
                .collect();
            column.data_type = match sizes.is_empty() {
                true => first.name.to_string(),
                false => format!("{}({})", first.name, sizes.join(", ")),
            };
        }
        for link in rest {
            match link.name {
                "nullable" => column.nullable = Some(true),
                "autoIncrement" | "autoinc" | "autoGenerate" => column.generated = true,
                "default" | "defaultExpression" => {
                    let written = link.arg(0, &[]).map(|d| syntax::one_line(d, self.text));
                    column.default = written;
                }
                "primaryKey" => primary.push(key.clone()),
                "uniqueIndex" | "index" => {
                    let is_unique = link.name == "uniqueIndex"
                        || link.args.iter().any(|a| syntax::slice(a.value, self.text) == "true");
                    let name = link
                        .args
                        .iter()
                        .find(|a| a.value.kind() == "string_literal")
                        .and_then(|a| self.scope.eval(a.value, at.frame).plain());
                    def.keys.push(Key {
                        kind: if is_unique { KeyKind::Unique } else { KeyKind::Index },
                        name: name.unwrap_or_default(),
                        columns: vec![key.clone()],
                        ..Key::default()
                    });
                }
                "references" => pointer = link.arg(0, &["ref"]).map(|to| (to, link)),
                _ => {}
            }
        }
        let referenced = infix
            .iter()
            .find(|(word, _)| *word == "references")
            .map(|(_, to)| (*to, None))
            .or(pointer.map(|(to, link)| (to, Some(link))));
        if let Some((to, link)) = referenced {
            let on_delete = link
                .and_then(|l| l.args.iter().find(|a| a.name == "onDelete"))
                .map_or("", |a| syntax::last_segment(syntax::slice(a.value, self.text)));
            let written = syntax::slice(to, self.text);
            // `Cities.id` names a property of the object, not a column.
            let table = written.split('.').next().unwrap_or(written).trim();
            def.keys.push(Key {
                kind: KeyKind::Foreign,
                columns: vec![key],
                to: Some(Reference {
                    table: table.to_string(),
                    by_type: true,
                    columns: Vec::new(),
                    on_delete: on_delete.to_lowercase().replace('_', " "),
                }),
                ..Key::default()
            });
        }
        def.columns.push(column);
    }

    /// `override val primaryKey = PrimaryKey(a, b)`, and the indexes in `init`.
    /// Returns the name of the primary key.
    fn exposed_keys(&self, class: &Class<'a>, at: &Place<'a>, def: &mut TableDef, primary: &mut Vec<String>) -> String {
        // The column of a property, whose name may be another one.
        let names: Vec<(String, String)> = def
            .columns
            .iter()
            .map(|c| {
                let field = if c.field.is_empty() { &c.name } else { &c.field };
                (field.clone(), c.name.clone())
            })
            .collect();
        let columns = |link: &Link<'a>| -> Vec<String> {
            link.args
                .iter()
                .filter(|a| a.value.kind() == "identifier" && a.name.is_empty())
                .map(|a| syntax::slice(a.value, self.text))
                .filter(|w| !matches!(*w, "true" | "false"))
                .map(|w| {
                    let found = names.iter().find(|(field, _)| field == w);
                    found.map_or(w.to_string(), |(_, column)| column.clone())
                })
                .collect()
        };
        let text = |link: &Link<'a>| {
            let written = link.args.iter().find(|a| a.value.kind() == "string_literal");
            written
                .and_then(|a| self.scope.eval(a.value, at.frame).plain())
                .unwrap_or_default()
        };
        let mut primary_name = String::new();
        if let Some(value) = class
            .fields
            .iter()
            .find(|f| f.name == "primaryKey")
            .and_then(|f| f.value)
        {
            let chain = syntax::chain(value, self.text);
            if let Some(link) = chain.links.first().filter(|l| l.name == "PrimaryKey") {
                *primary = columns(link);
                primary_name = text(link);
            }
        }
        let Some(body) = syntax::child_of_kind(class.node, "class_body") else {
            return primary_name;
        };
        let blocks = syntax::children(body)
            .into_iter()
            .filter(|m| m.kind() == "anonymous_initializer")
            .filter_map(|m| syntax::child_of_kind(m, "block"));
        for statement in blocks.flat_map(syntax::children) {
            if statement.kind() != "call_expression" {
                continue;
            }
            let chain = syntax::chain(statement, self.text);
            let [link] = chain.links.as_slice() else { continue };
            let is_unique = match link.name {
                "uniqueIndex" => true,
                "index" => link.args.iter().any(|a| syntax::slice(a.value, self.text) == "true"),
                _ => continue,
            };
            def.keys.push(Key {
                kind: if is_unique { KeyKind::Unique } else { KeyKind::Index },
                name: text(link),
                columns: columns(link),
                ..Key::default()
            });
        }
        primary_name
    }
}
