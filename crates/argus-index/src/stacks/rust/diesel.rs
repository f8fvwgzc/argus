//! diesel: the tables of `table! { ... }`, the structs that stand for a row, and
//! the queries written with `users::table` and `users::dsl`.

use super::tree::{last_segment, path_before, At};
use super::{File, Out, Site};
use crate::facts::table_name;
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;

pub(super) fn read(file: &File, out: &mut Out) {
    let named = file.names.mentions(&["diesel", "diesel_async"]);
    let tree = file.tree;
    let mut tables: HashMap<String, String> = HashMap::new();
    for at in 0..tree.len() {
        if tree.kind(at) != "macro_invocation" {
            continue;
        }
        let name = tree.child(at, "macro").map_or("", |m| last_segment(tree.text(m)));
        let Some(tokens) = tree.children(at).find(|c| tree.kind(*c) == "token_tree") else {
            continue;
        };
        match name {
            "table" => {
                if let Some((module, table)) = table(file, tokens) {
                    tables.insert(module, table.name.clone());
                    out.sites.push(Site {
                        at,
                        lines: tree.get(at).lines,
                        source: SchemaSource::Model,
                        certain: named,
                        op: SchemaOp::CreateTable(table),
                    });
                }
            }
            "joinable" if named => joinable(file, at, tokens, &tables, out),
            _ => {}
        }
    }
    if !named {
        return;
    }
    models(file, &tables, out);
    queries(file, &tables, out);
}

/// `auth.users (id) { id -> Int4, name -> Nullable<Varchar>, }`, and the name
/// of the module diesel makes for it.
fn table(file: &File, tokens: At) -> Option<(String, TableDef)> {
    let tree = file.tree;
    let parts: Vec<At> = tree.children(tokens).collect();
    let body = *parts.iter().rev().find(|p| tree.kind(**p) == "token_tree")?;
    if !tree.text(body).starts_with('{') {
        return None;
    }
    let before = &parts[1..parts.iter().position(|p| *p == body)?];
    // The last names before the body: after `use diesel::sql_types::*;` and the
    // attributes of the table.
    let mut key: Option<At> = None;
    let mut names: Vec<At> = Vec::new();
    let mut written: Option<String> = None;
    let mut hash = false;
    for part in before {
        match tree.kind(*part) {
            ";" => names.clear(),
            "#" => {
                hash = true;
                continue;
            }
            "token_tree" if hash => {
                written = tree_option(file, *part, "sql_name").or(written);
            }
            "token_tree" => key = Some(*part),
            "identifier" => names.push(*part),
            _ => {}
        }
        hash = false;
    }
    let module = tree.text(*names.last()?).to_string();
    let name = written.unwrap_or_else(|| module.clone());
    let schema = names.len().checked_sub(2).map(|i| tree.text(names[i]));
    let mut columns: Vec<ColumnDef> = Vec::new();
    for group in tree.groups(body) {
        columns.push(column(file, &group)?);
    }
    if columns.is_empty() {
        return None;
    }
    let primary: Vec<String> = match key {
        Some(key) => tree
            .groups(key)
            .iter()
            .map(|g| column_name(&columns, tree.text(g[0])))
            .collect(),
        // diesel takes `id` when no key is written.
        None => vec![column_name(&columns, "id")],
    };
    let table = TableDef {
        name: schema.map_or(name.clone(), |s| format!("{s}.{name}")),
        keys: vec![Key {
            kind: KeyKind::Primary,
            columns: primary,
            ..Key::default()
        }],
        columns,
        ..TableDef::default()
    };
    Some((module, table))
}

/// The database's name of the column with this name in code.
fn column_name(columns: &[ColumnDef], name: &str) -> String {
    columns
        .iter()
        .find(|c| c.field == name || c.name == name)
        .map_or(name, |c| c.name.as_str())
        .to_string()
}

fn tree_option(file: &File, tokens: At, name: &str) -> Option<String> {
    let value = file.tree.option(tokens, name)?;
    file.strings.key(*value.first()?).map(|k| k.0)
}

/// `#[max_length = 255] name -> Nullable<Varchar>`.
fn column(file: &File, group: &[At]) -> Option<ColumnDef> {
    let tree = file.tree;
    let arrow = group.iter().position(|t| tree.kind(*t) == "->")?;
    let name = *group.get(arrow.checked_sub(1)?)?;
    let field = tree.text(name).trim_start_matches("r#");
    let written = group[..arrow]
        .iter()
        .filter(|t| tree.kind(**t) == "token_tree")
        .find_map(|t| tree_option(file, *t, "sql_name"));
    let length = group[..arrow]
        .iter()
        .filter(|t| tree.kind(**t) == "token_tree")
        .find_map(|t| tree.option(*t, "max_length"))
        .map(|v| tree.joined(&v));
    let mut data_type = tree.joined(group.get(arrow + 1..).filter(|t| !t.is_empty())?);
    let nullable = data_type.starts_with("Nullable<");
    if nullable {
        data_type = data_type["Nullable<".len()..].trim_end_matches(',').to_string();
        data_type.pop();
    }
    if let Some(length) = length {
        data_type = format!("{data_type}({length})");
    }
    Some(ColumnDef {
        name: written.clone().unwrap_or_else(|| field.to_string()),
        field: written.map_or(String::new(), |_| field.to_string()),
        data_type,
        nullable: Some(nullable),
        certain: true,
        line: tree.get(name).lines.0,
        ..ColumnDef::default()
    })
}

/// `joinable!(posts -> users (user_id))`. diesel's own output has one for each
/// foreign key; one written by hand only promises that the columns fit.
fn joinable(file: &File, at: At, tokens: At, tables: &HashMap<String, String>, out: &mut Out) {
    let tree = file.tree;
    let parts: Vec<At> = tree.children(tokens).collect();
    let [_, from, arrow, to, column, ..] = parts.as_slice() else {
        return;
    };
    if tree.kind(*arrow) != "->" || tree.kind(*column) != "token_tree" {
        return;
    }
    let name = |at: At| {
        let name = tree.text(at).to_string();
        tables.get(&name).cloned().unwrap_or(name)
    };
    let columns: Vec<String> = tree.groups(*column).iter().map(|g| tree.joined(g)).collect();
    out.sites.push(Site {
        at,
        lines: tree.get(at).lines,
        source: SchemaSource::Model,
        certain: true,
        op: SchemaOp::AddKey {
            table: name(*from),
            key: Key {
                kind: KeyKind::Foreign,
                columns,
                guessed: !file.src.text.contains("@generated"),
                to: Some(Reference {
                    table: name(*to),
                    ..Reference::default()
                }),
                ..Key::default()
            },
        },
    });
}

/// The name a table has in the database, for its module in code, and whether
/// that is sure. diesel puts a `_` behind a name that is a word of Rust.
fn database_name(tables: &HashMap<String, String>, module: &str) -> (String, bool) {
    match tables.get(module) {
        Some(name) => (table_name(name).unwrap_or_else(|| name.to_string()), true),
        None => (module.to_string(), !module.ends_with('_')),
    }
}

/// `#[derive(Queryable)] #[diesel(table_name = users)] struct User`.
fn models(file: &File, tables: &HashMap<String, String>, out: &mut Out) {
    let tree = file.tree;
    for at in 0..tree.len() {
        if tree.kind(at) != "struct_item" {
            continue;
        }
        let Some(name) = tree.child(at, "name") else { continue };
        let mut written: Option<String> = None;
        let mut needs_one = false;
        let mut first = tree.get(at).lines.0;
        for attribute in file.names.attributes(tree, at) {
            let path = last_segment(attribute.path);
            match (path, attribute.tokens, attribute.value) {
                ("diesel", Some(tokens), _) => {
                    if let Some(value) = tree.option(tokens, "table_name") {
                        written = Some(match value.as_slice() {
                            [one] if file.strings.is_literal(*one) => {
                                file.strings.key(*one).map_or_else(String::new, |k| k.0)
                            }
                            path => tree.joined(path),
                        });
                        first = tree.get(attribute.at).lines.0;
                    }
                }
                // Before diesel 2: `#[table_name = "users"]`.
                ("table_name", _, Some(value)) => {
                    written = file.strings.key(value).map(|k| k.0);
                    first = tree.get(attribute.at).lines.0;
                }
                ("derive", Some(tokens), _) => {
                    needs_one = tree.groups(tokens).iter().any(|g| {
                        let derived = tree.joined(g);
                        matches!(
                            last_segment(&derived),
                            "Insertable" | "Identifiable" | "AsChangeset" | "Selectable"
                        )
                    });
                }
                _ => {}
            }
        }
        let (table, literal) = match written {
            Some(path) => database_name(tables, last_segment(&path)),
            // The rule of diesel: the struct's name in small letters with an "s".
            None if needs_one => (format!("{}s", super::sea_orm::snake_case(tree.text(name))), false),
            None => continue,
        };
        if table.is_empty() {
            continue;
        }
        let owner = tree.get(at).lines.0;
        out.fact_on(file, owner, (first, owner), fact::TABLE_MODEL, &table, "", literal, "");
    }
}

/// `users::table`, or `users` after `use schema::users::dsl::*`.
fn queries(file: &File, tables: &HashMap<String, String>, out: &mut Out) {
    let tree = file.tree;
    for at in 0..tree.len() {
        let module = match tree.kind(at) {
            "scoped_identifier" if is_value(file, at) => {
                let path = file.path(at);
                table_module(&path).map(str::to_string)
            }
            "identifier" if is_value(file, at) => {
                let name = tree.text(at);
                if file.names.vars.find(name, at).is_some() {
                    continue;
                }
                let path = file.path(at);
                let used = (path != name)
                    .then(|| table_module(&path).map(str::to_string))
                    .flatten();
                used.or_else(|| dsl_import(file, name, at).then(|| name.to_string()))
            }
            _ => continue,
        };
        let Some(module) = module else { continue };
        let (table, literal) = database_name(tables, &module);
        let kind = if is_written(file, at) {
            fact::DB_WRITE
        } else {
            fact::DB_READ
        };
        out.fact(file, tree.get(at).lines, kind, &table, "", literal);
    }
}

/// Whether a name stands where a value does: an argument, or what a method is
/// called on. Types, columns and `use` declarations are none.
fn is_value(file: &File, at: At) -> bool {
    let tree = file.tree;
    let parent = tree.parent(at);
    match tree.kind(parent) {
        "arguments" | "let_declaration" | "reference_expression" | "block" => tree.get(at).field != "pattern",
        "field_expression" => tree.get(at).field == "value" && tree.kind(tree.parent(parent)) == "call_expression",
        _ => false,
    }
}

/// `schema::users::table` and `schema::users::dsl::users` are the table of the
/// module `users`.
fn table_module(path: &str) -> Option<&str> {
    let before = path_before(path);
    let module = match last_segment(path) {
        "table" => last_segment(before),
        name => {
            let dsl = last_segment(before) == "dsl" && last_segment(path_before(before)) == name;
            return dsl.then_some(name);
        }
    };
    (!module.is_empty()).then_some(module)
}

/// Whether `use schema::users::dsl::*` is why `users` is known here.
fn dsl_import(file: &File, name: &str, at: At) -> bool {
    file.names.dsl(name, at)
}

/// Whether the table is the one that `insert_into`, `update` or `delete` is
/// given: directly, or as the start of `users.find(1)`.
fn is_written(file: &File, at: At) -> bool {
    let tree = file.tree;
    let mut at = at;
    loop {
        let parent = tree.parent(at);
        match tree.kind(parent) {
            "field_expression" if tree.get(at).field == "value" => at = tree.parent(parent),
            "reference_expression" | "parenthesized_expression" => at = parent,
            "arguments" => {
                let Some(name) = super::sql::called_with(file, at) else {
                    return false;
                };
                return matches!(
                    name,
                    "insert_into"
                        | "insert_or_ignore_into"
                        | "replace_into"
                        | "update"
                        | "delete"
                        | "copy_from"
                        | "into"
                );
            }
            _ => return false,
        }
    }
}
