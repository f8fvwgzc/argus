//! sea-orm: entities (`#[sea_orm(table_name = "cake")] struct Model`), queries
//! on them, and the migrations written with `Table::create()`.
//!
//! Every entity is a module with a struct `Model` and an `Entity` that a macro
//! makes. A model is therefore called `cake::Model` here, wherever it is named.

use super::names::{strip_type_arguments, type_name};
use super::text::one_line;
use super::tree::{last_segment, path_before, At, Chain, Step, NONE};
use super::{File, Out, Site};
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;

pub(super) fn read(file: &File, out: &mut Out) {
    if !file.names.mentions(&["sea_orm", "sea_orm_migration", "sea_query"]) {
        return;
    }
    let entities = entities(file, out);
    for chain in &file.chains {
        query(file, chain, &entities, out);
        statement(file, chain, out);
    }
}

/// `CustomerId` is `customer_id`, `HTTPServer` is `http_server`: the rule of
/// the crate `heck`, which the macros use.
pub(super) fn snake_case(name: &str) -> String {
    #[derive(PartialEq)]
    enum Last {
        /// A word starts here.
        Start,
        Small,
        Capital,
    }
    let mut words: Vec<String> = Vec::new();
    for part in name.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()) {
        let chars: Vec<char> = part.chars().collect();
        let mut start = 0;
        let mut last = Last::Start;
        for i in 0..chars.len() - 1 {
            let (c, next) = (chars[i], chars[i + 1]);
            // A digit goes on with what was before it.
            let now = if c.is_lowercase() {
                Last::Small
            } else if c.is_uppercase() {
                Last::Capital
            } else if last == Last::Small {
                Last::Small
            } else if last == Last::Capital {
                Last::Capital
            } else {
                Last::Start
            };
            if now == Last::Small && next.is_uppercase() {
                words.push(chars[start..=i].iter().collect());
                (start, last) = (i + 1, Last::Start);
            } else if last == Last::Capital && c.is_uppercase() && next.is_lowercase() {
                words.push(chars[start..i].iter().collect());
                (start, last) = (i, Last::Start);
            } else {
                last = now;
            }
        }
        words.push(chars[start..].iter().collect());
    }
    words.join("_").to_lowercase()
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

/// The table of each entity of the file, by its module.
type Entities = HashMap<String, String>;

/// The name of the module `at` is in: of a `mod` in the file, or of the file.
fn module_name(file: &File, at: At) -> String {
    let tree = file.tree;
    let mut scope = tree.get(at).scope;
    for _ in 0..32 {
        let holder = tree.parent(scope);
        if holder == NONE {
            break;
        }
        if tree.kind(holder) == "mod_item" {
            return tree.child(holder, "name").map_or("", |n| tree.text(n)).to_string();
        }
        scope = tree.get(scope).scope;
    }
    let mut parts = file.src.path.rsplit('/');
    let stem = parts.next().unwrap_or("").trim_end_matches(".rs");
    if matches!(stem, "mod" | "lib" | "main") {
        return parts.next().unwrap_or(stem).to_string();
    }
    stem.to_string()
}

fn entities(file: &File, out: &mut Out) -> Entities {
    let tree = file.tree;
    let mut entities = Entities::new();
    let mut relations: Vec<At> = Vec::new();
    let mut columns: HashMap<String, Vec<ColumnDef>> = HashMap::new();
    for at in 0..tree.len() {
        match tree.kind(at) {
            "struct_item" => {}
            "enum_item" if derives(file, at, "DeriveRelation") => {
                relations.push(at);
                continue;
            }
            _ => continue,
        }
        if !derives(file, at, "DeriveEntityModel") {
            continue;
        }
        let attributes = file.names.attributes(tree, at);
        let option = |name: &str| {
            attributes
                .iter()
                .filter(|a| last_segment(a.path) == "sea_orm")
                .find_map(|a| string_option(file, a.tokens?, name))
        };
        let Some(table) = option("table_name") else { continue };
        let module = module_name(file, at);
        let first = attributes
            .first()
            .map_or(tree.get(at).lines.0, |a| tree.get(a.at).lines.0);
        let definition = table_of_model(file, at, &table, option("schema_name"), &module);
        let table = definition.name.clone();
        columns.insert(module.clone(), definition.columns.clone());
        out.sites.push(Site {
            at,
            lines: tree.get(at).lines,
            source: SchemaSource::Model,
            certain: true,
            op: SchemaOp::CreateTable(definition),
        });
        let owner = tree.get(at).lines.0;
        out.fact_on(file, owner, (first, owner), fact::TABLE_MODEL, &table, "", true, "");
        entities.insert(module, table);
    }
    for at in relations {
        let module = module_name(file, at);
        if let (Some(table), Some(columns)) = (entities.get(&module), columns.get(&module)) {
            relation(file, at, table, columns, out);
        }
    }
    entities
}

fn derives(file: &File, at: At, name: &str) -> bool {
    file.names.attributes(file.tree, at).iter().any(|a| {
        a.path == "derive"
            && a.tokens.is_some_and(|t| {
                file.tree
                    .groups(t)
                    .iter()
                    .any(|g| last_segment(&file.tree.joined(g)) == name)
            })
    })
}

/// The string behind `name =` in an attribute.
fn string_option(file: &File, tokens: At, name: &str) -> Option<String> {
    let value = file.tree.option(tokens, name)?;
    file.strings.key(*value.first()?).map(|k| k.0)
}

fn table_of_model(file: &File, at: At, table: &str, schema: Option<String>, module: &str) -> TableDef {
    let tree = file.tree;
    let mut definition = TableDef {
        name: schema.map_or(table.to_string(), |s| format!("{s}.{table}")),
        type_name: format!("{module}::Model"),
        ..TableDef::default()
    };
    let mut primary = Vec::new();
    let Some(body) = tree.child(at, "body") else {
        return definition;
    };
    for field in tree.children(body).filter(|f| tree.kind(*f) == "field_declaration") {
        let (Some(name), Some(declared)) = (tree.child(field, "name"), tree.child(field, "type")) else {
            continue;
        };
        let attributes = file.names.attributes(tree, field);
        let tokens: Vec<At> = attributes
            .iter()
            .filter(|a| last_segment(a.path) == "sea_orm")
            .filter_map(|a| a.tokens)
            .collect();
        let flag = |word: &str| tokens.iter().any(|t| tree.flag(*t, word));
        let option = |word: &str| tokens.iter().find_map(|t| string_option(file, *t, word));
        let written_type = tree.text(declared);
        // The newer form writes relations as fields.
        let is_relation = matches!(type_name(written_type), "HasOne" | "HasMany" | "BelongsTo");
        if flag("ignore") || is_relation {
            if let (true, Some(from)) = (flag("belongs_to"), option("from")) {
                let to = written_type
                    .split_once('<')
                    .map_or("", |(_, t)| t.trim_end_matches('>'));
                let key = foreign(&from, to, option("to"), option("on_delete"), &definition.columns);
                definition.keys.push(key);
            }
            continue;
        }
        let field_name = tree.text(name).trim_start_matches("r#");
        let written = option("column_name");
        let (nullable, inner) = match written_type.strip_prefix("Option<") {
            Some(inner) => (true, inner.strip_suffix('>').unwrap_or(inner)),
            None => (flag("nullable"), written_type),
        };
        let column = ColumnDef {
            file: String::new(),
            name: written.clone().unwrap_or_else(|| snake_case(field_name)),
            field: if written.is_some() {
                field_name.to_string()
            } else {
                String::new()
            },
            data_type: option("column_type").unwrap_or_else(|| one_line(inner)),
            nullable: Some(nullable),
            default: tokens.iter().find_map(|t| {
                let value = tree.option(*t, "default_value")?;
                Some(tree.joined(&value))
            }),
            // An integer key counts up unless the model says otherwise.
            generated: flag("primary_key")
                && matches!(inner, "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64")
                && !tokens.iter().any(|t| tree.option(*t, "auto_increment").is_some()),
            certain: written.is_some(),
            line: tree.get(field).lines.0,
            comment: String::new(),
        };
        let mut single = |kind: KeyKind| {
            definition.keys.push(Key {
                kind,
                columns: vec![column.name.clone()],
                ..Key::default()
            });
        };
        if flag("unique") {
            single(KeyKind::Unique);
        }
        if flag("indexed") {
            single(KeyKind::Index);
        }
        if flag("primary_key") {
            primary.push(column.name.clone());
        }
        definition.columns.push(column);
    }
    if !primary.is_empty() {
        let key = Key {
            kind: KeyKind::Primary,
            columns: primary,
            ..Key::default()
        };
        definition.keys.insert(0, key);
    }
    definition
}

/// The columns written as `Column::CustomerId`, `(Column::A, Column::B)` or `user_id`.
fn columns_named(written: &str, columns: &[ColumnDef]) -> Vec<String> {
    written
        .trim_matches(['(', ')'])
        .split(',')
        .map(|c| snake_case(last_segment(c.trim())))
        .filter(|c| !c.is_empty())
        .map(|c| {
            let known = columns.iter().find(|k| k.field == c);
            known.map_or(c, |k| k.name.clone())
        })
        .collect()
}

/// A foreign key to the entity written as `super::customer::Entity`.
fn foreign(from: &str, to: &str, to_columns: Option<String>, on_delete: Option<String>, columns: &[ColumnDef]) -> Key {
    let module = last_segment(path_before(to.trim()));
    Key {
        kind: KeyKind::Foreign,
        columns: columns_named(from, columns),
        to: Some(Reference {
            table: format!("{module}::Model"),
            by_type: true,
            columns: to_columns.map_or_else(Vec::new, |c| columns_named(&c, &[])),
            on_delete: on_delete.map_or(String::new(), |d| action(&d)),
        }),
        ..Key::default()
    }
}

/// `SetNull` is `set null`.
fn action(written: &str) -> String {
    snake_case(last_segment(written)).replace('_', " ")
}

/// `#[sea_orm(belongs_to = "super::customer::Entity", from = "Column::CustomerId", to = "...")]`.
fn relation(file: &File, at: At, table: &str, columns: &[ColumnDef], out: &mut Out) {
    let tree = file.tree;
    let Some(body) = tree.child(at, "body") else { return };
    for variant in tree.children(body).filter(|v| tree.kind(*v) == "enum_variant") {
        for attribute in file.names.attributes(tree, variant) {
            let Some(tokens) = attribute.tokens else { continue };
            let option = |name: &str| string_option(file, tokens, name);
            let (Some(to), Some(from)) = (option("belongs_to"), option("from")) else {
                continue;
            };
            out.sites.push(Site {
                at: variant,
                lines: (tree.get(attribute.at).lines.0, tree.get(variant).lines.1),
                source: SchemaSource::Model,
                certain: true,
                op: SchemaOp::AddKey {
                    table: table.to_string(),
                    key: foreign(&from, &to, option("to"), option("on_delete"), columns),
                },
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// The entity a path names.
enum Named {
    /// One of this file, by its table.
    Table(String),
    /// `module::Model`, and whether the path says so itself.
    Model(String, bool),
}

/// The entity behind `cake::Entity`, `Entity`, or `Cake` from a prelude.
/// `part` is what the path must end with.
fn entity(file: &File, path: &str, at: At, part: &str, entities: &Entities) -> Option<Named> {
    let before = path_before(path);
    if last_segment(path) == part {
        let module = match last_segment(before) {
            "" | "self" | "super" | "crate" => {
                // The entity of the module around: of this one, or, in a module
                // inside it (its tests), of the file.
                let own = module_name(file, at);
                if let Some(table) = entities.get(&own) {
                    return Some(Named::Table(table.clone()));
                }
                let stem = module_name(file, 0);
                return entities.get(&stem).map(|t| Named::Table(t.clone()));
            }
            module => module,
        };
        return Some(match entities.get(module) {
            Some(table) => Named::Table(table.clone()),
            None => Named::Model(format!("{module}::Model"), true),
        });
    }
    // `pub use super::cake::Entity as Cake;` in a prelude written by sea-orm's
    // tool: the name is that of the module in capitals.
    let from_prelude = match last_segment(before) {
        "prelude" => !path.starts_with("sea_orm"),
        "" => ["prelude", "entities", "entity"]
            .iter()
            .any(|p| file.names.glob(p, at).is_some_and(|g| !g.starts_with("sea_orm"))),
        _ => false,
    };
    let name = last_segment(path);
    (part == "Entity" && from_prelude && name.starts_with(char::is_uppercase))
        .then(|| Named::Model(format!("{}::Model", snake_case(name)), false))
}

fn give(file: &File, lines: (i64, i64), kind: &str, named: Named, out: &mut Out) {
    match named {
        Named::Table(table) => out.fact(file, lines, kind, &table, "", true),
        Named::Model(model, literal) => out.fact_for(file, lines, kind, "", "", literal, &model),
    }
}

fn query(file: &File, chain: &Chain, entities: &Entities, out: &mut Out) {
    let tree = file.tree;
    if let Some(callee) = tree.called_path(chain.base) {
        let path = file.path(callee);
        let kind = match last_segment(&path) {
            "find" | "find_by_id" | "find_related" => Some(fact::DB_READ),
            "insert" | "insert_many" | "update" | "update_many" | "delete" | "delete_many" | "delete_by_id" => {
                Some(fact::DB_WRITE)
            }
            _ => None,
        };
        if let Some(kind) = kind {
            if let Some(named) = entity(file, path_before(&path), callee, "Entity", entities) {
                give(file, tree.get(chain.base).lines, kind, named, out);
            }
        }
    }
    for step in &chain.steps {
        let joins = matches!(
            step.name,
            "find_also_related" | "find_with_related" | "find_related" | "left_join" | "inner_join" | "right_join"
        );
        if !joins {
            continue;
        }
        let Some(first) = tree.arguments(step.call).first().map(|a| tree.strip(*a)) else {
            continue;
        };
        if matches!(tree.kind(first), "identifier" | "scoped_identifier") {
            if let Some(named) = entity(file, &file.path(first), first, "Entity", entities) {
                give(file, step.lines, fact::DB_READ, named, out);
            }
        }
    }
    saved(file, chain, entities, out);
}

/// `cake::ActiveModel { .. }.insert(db)`, also through a variable.
fn saved(file: &File, chain: &Chain, entities: &Entities, out: &mut Out) {
    let tree = file.tree;
    let Some(step) = chain
        .steps
        .iter()
        .find(|s| matches!(s.name, "insert" | "save" | "update" | "delete"))
    else {
        return;
    };
    let mut at = chain.base;
    if tree.kind(at) == "identifier" {
        let Some(var) = file.names.vars.find(tree.text(at), at).map(|v| file.names.vars.get(v)) else {
            return;
        };
        if let Some(declared) = var.value.declared {
            let path = file
                .names
                .expand(tree, tree.text(declared).trim_start_matches(['&', ' ']), declared);
            let part = last_segment(&path).to_string();
            if matches!(part.as_str(), "ActiveModel" | "Model") && (part != "Model" || step.name == "delete") {
                if let Some(named) = entity(file, &path, declared, &part, entities) {
                    give(file, step.lines, fact::DB_WRITE, named, out);
                }
            }
            return;
        }
        match var.value.value {
            Some(value) => at = tree.strip(value),
            None => return,
        }
    }
    if tree.kind(at) != "struct_expression" {
        return;
    }
    let Some(name) = tree.child(at, "name") else { return };
    if let Some(named) = entity(file, &file.path(name), name, "ActiveModel", entities) {
        give(file, step.lines, fact::DB_WRITE, named, out);
    }
}

// ---------------------------------------------------------------------------
// Migrations
// ---------------------------------------------------------------------------

fn statement(file: &File, chain: &Chain, out: &mut Out) {
    let tree = file.tree;
    let Some(callee) = tree.called_path(chain.base) else {
        return;
    };
    let written = strip_type_arguments(tree.text(callee));
    let mut parts = written.rsplit("::");
    let made = (parts.nth(1).unwrap_or(""), last_segment(&written));
    if !matches!(made.0, "Table" | "Index" | "ForeignKey" | "Type") {
        return;
    }
    // What `down` does undoes the step.
    let function = tree.get(chain.base).function;
    if function == NONE || tree.child(function, "name").is_some_and(|n| tree.text(n) == "down") {
        return;
    }
    let top = chain.steps.last().map_or(chain.base, |s| s.call);
    // A key written inside the statement of its table comes with the table.
    let inside =
        given_to(file, top).is_some_and(|n| matches!(n, "index" | "primary_key" | "foreign_key" | "add_foreign_key"));
    if inside {
        return;
    }
    let mut ops = Statement {
        file,
        certain: !tree.get(chain.base).conditional,
        ops: Vec::new(),
    };
    match made {
        ("Table", "create") => ops.create(chain),
        ("Table", "alter") => ops.alter(chain),
        ("Table", "drop") => {
            for table in ops.names(chain, "table") {
                ops.add(SchemaOp::DropTable { table });
            }
        }
        ("Table", "rename") => {
            if let Some(step) = chain.steps.iter().find(|s| s.name == "table") {
                if let [from, to] = ops.arguments(step).as_slice() {
                    let (table, to) = (from.clone(), to.clone());
                    ops.add(SchemaOp::RenameTable { table, to });
                }
            }
        }
        ("Index", "create") => {
            if let (Some(table), key) = ops.index(chain) {
                ops.add(SchemaOp::AddKey { table, key });
            }
        }
        ("Index" | "ForeignKey", "drop") => {
            let table = ops.names(chain, "table").pop().unwrap_or_default();
            if let Some(name) = ops.names(chain, "name").pop() {
                ops.add(SchemaOp::DropKey { table, name });
            }
        }
        ("ForeignKey", "create") => {
            if let (Some(table), key) = ops.foreign_key(chain) {
                ops.add(SchemaOp::AddKey { table, key });
            }
        }
        ("Type", "create") => {
            if let Some(name) = ops.names(chain, "as_enum").pop() {
                let values = ops.values(chain);
                ops.add(SchemaOp::CreateEnum { name, values });
            }
        }
        ("Type", "drop") => {
            for name in ops.names(chain, "name") {
                ops.add(SchemaOp::DropEnum { name });
            }
        }
        _ => return,
    }
    let (certain, ops) = (ops.certain, ops.ops);
    for op in ops {
        out.sites.push(Site {
            at: chain.base,
            lines: (tree.get(chain.base).lines.0, tree.get(top).lines.1),
            source: SchemaSource::Migration,
            certain,
            op,
        });
    }
}

/// The method an expression is an argument of, also behind `&mut`.
fn given_to<'a>(file: &File<'a>, at: At) -> Option<&'a str> {
    let mut at = at;
    while matches!(
        file.tree.kind(file.tree.parent(at)),
        "reference_expression" | "parenthesized_expression"
    ) {
        at = file.tree.parent(at);
    }
    super::sql::called_with(file, at)
}

/// The steps of one `Table::create()...` as operations.
struct Statement<'f, 'a> {
    file: &'f File<'a>,
    certain: bool,
    ops: Vec<SchemaOp>,
}

impl<'a> Statement<'_, 'a> {
    fn add(&mut self, op: SchemaOp) {
        self.ops.push(op);
    }

    /// The name an identifier of sea-query stands for. The names of an enum of
    /// this file follow from the rule of its macro; those of another file may
    /// have a name of their own there.
    fn name(&mut self, at: At) -> Option<String> {
        let file = self.file;
        let tree = file.tree;
        let at = tree.strip(at);
        if let Some((text, _)) = file.strings.key(at) {
            return Some(text);
        }
        match tree.kind(at) {
            "call_expression" => {
                let callee = tree.called_path(tree.chain(at).base)?;
                let first = *tree.arguments(tree.chain(at).base).first()?;
                if strip_type_arguments(tree.text(callee)).ends_with("Alias::new") {
                    return file.strings.key(first).map(|k| k.0);
                }
                None
            }
            // `(Schema::Auth, User::Table)`
            "tuple_expression" => {
                let parts: Vec<At> = tree.children(at).collect();
                let [schema, table] = parts.as_slice() else { return None };
                // One pair only, however deep the text is nested.
                if parts.iter().any(|p| tree.kind(tree.strip(*p)) == "tuple_expression") {
                    return None;
                }
                Some(format!("{}.{}", self.name(*schema)?, self.name(*table)?))
            }
            "identifier" | "scoped_identifier" => {
                let path = file.path(at);
                let (of, variant) = (last_segment(path_before(&path)), last_segment(&path));
                let holder = file
                    .names
                    .types
                    .get(of)
                    .copied()
                    .filter(|t| tree.kind(*t) == "enum_item");
                let Some(holder) = holder else {
                    self.certain = false;
                    return Some(match (of, variant) {
                        ("", _) => snake_case(variant),
                        (of, "Table" | "Entity") => snake_case(of),
                        _ => snake_case(variant),
                    });
                };
                let renamed = |item: At| {
                    file.names.attributes(tree, item).iter().find_map(|a| {
                        match (last_segment(a.path), a.tokens, a.value) {
                            ("sea_orm" | "iden", Some(tokens), _) => {
                                string_option(file, tokens, "iden").or_else(|| {
                                    let first = tree.groups(tokens).first().map(|g| g[0])?;
                                    (a.path == "iden").then(|| file.strings.key(first).map(|k| k.0))?
                                })
                            }
                            ("iden", _, Some(value)) => file.strings.key(value).map(|k| k.0),
                            _ => None,
                        }
                    })
                };
                let body = tree.child(holder, "body")?;
                let written = tree
                    .children(body)
                    .filter(|v| tree.kind(*v) == "enum_variant")
                    .find(|v| tree.child(*v, "name").is_some_and(|n| tree.text(n) == variant));
                if let Some(name) = written.and_then(renamed) {
                    return Some(name);
                }
                if variant == "Table" {
                    return renamed(holder).or_else(|| Some(snake_case(of)));
                }
                Some(snake_case(variant))
            }
            _ => None,
        }
    }

    fn arguments(&mut self, step: &Step) -> Vec<String> {
        let arguments = self.file.tree.arguments(step.call);
        arguments.into_iter().filter_map(|a| self.name(a)).collect()
    }

    /// The names given to every call of this method.
    fn names(&mut self, chain: &Chain, method: &str) -> Vec<String> {
        chain
            .steps
            .iter()
            .filter(|s| s.name == method)
            .filter_map(|s| {
                let first = *self.file.tree.arguments(s.call).first()?;
                self.name(first)
            })
            .collect()
    }

    fn values(&mut self, chain: &Chain) -> Vec<String> {
        let tree = self.file.tree;
        let Some(step) = chain.steps.iter().find(|s| s.name == "values") else {
            return Vec::new();
        };
        let list = tree.arguments(step.call).first().map(|a| tree.strip(*a));
        let items: Vec<At> = list
            .filter(|l| tree.kind(*l) == "array_expression")
            .map(|l| tree.children(l).collect())
            .unwrap_or_default();
        if items.is_empty() {
            self.certain = false;
        }
        items.into_iter().filter_map(|i| self.name(i)).collect()
    }

    fn create(&mut self, chain: &Chain<'a>) {
        let tree = self.file.tree;
        let Some(name) = self.names(chain, "table").pop() else {
            self.add(SchemaOp::Unread {
                table: String::new(),
                why: "the name of the table is not written here".to_string(),
            });
            return;
        };
        let mut table = TableDef {
            name,
            ..TableDef::default()
        };
        let mut missing = false;
        for step in &chain.steps {
            let first = tree.arguments(step.call).first().copied();
            match (step.name, first) {
                ("if_not_exists", _) => table.if_missing = true,
                ("comment", Some(text)) => {
                    table.comment = self.file.strings.key(text).map_or(String::new(), |k| k.0);
                }
                ("col", Some(written)) => match self.column(written) {
                    Some((column, keys)) => {
                        table.columns.push(column);
                        table.keys.extend(keys);
                    }
                    None => missing = true,
                },
                ("primary_key" | "index", Some(written)) => {
                    let (_, mut key) = self.index(&tree.chain(written));
                    if step.name == "primary_key" {
                        key.kind = KeyKind::Primary;
                    }
                    table.keys.push(key);
                }
                ("foreign_key", Some(written)) => {
                    let (_, key) = self.foreign_key(&tree.chain(written));
                    table.keys.push(key);
                }
                _ => {}
            }
        }
        let name = table.name.clone();
        self.add(SchemaOp::CreateTable(table));
        if missing {
            self.add(SchemaOp::Unread {
                table: name,
                why: "a column is made somewhere else".to_string(),
            });
        }
    }

    fn alter(&mut self, chain: &Chain<'a>) {
        let tree = self.file.tree;
        let Some(table) = self.names(chain, "table").pop() else {
            return;
        };
        for step in &chain.steps {
            let arguments = tree.arguments(step.call);
            match (step.name, arguments.as_slice()) {
                ("add_column" | "add_column_if_not_exists", [written]) => match self.column(*written) {
                    Some((column, keys)) => {
                        self.add(SchemaOp::AddColumn {
                            table: table.clone(),
                            column,
                        });
                        for key in keys {
                            self.add(SchemaOp::AddKey {
                                table: table.clone(),
                                key,
                            });
                        }
                    }
                    None => self.add(SchemaOp::Unread {
                        table: table.clone(),
                        why: "a column is made somewhere else".to_string(),
                    }),
                },
                ("modify_column", [written]) => {
                    if let Some((column, _)) = self.column(*written) {
                        let steps = tree.chain(*written).steps;
                        let says = |names: &[&str]| steps.iter().any(|s| names.contains(&s.name));
                        self.add(SchemaOp::ChangeColumn {
                            table: table.clone(),
                            column: column.name,
                            data_type: Some(column.data_type).filter(|t| !t.is_empty()),
                            nullable: column.nullable.filter(|_| says(&["null", "not_null"])),
                            default: column.default,
                        });
                    }
                }
                ("drop_column", [column]) => {
                    if let Some(column) = self.name(*column) {
                        let table = table.clone();
                        self.add(SchemaOp::DropColumn { table, column });
                    }
                }
                ("rename_column", [from, to]) => {
                    if let (Some(column), Some(to)) = (self.name(*from), self.name(*to)) {
                        let table = table.clone();
                        self.add(SchemaOp::RenameColumn { table, column, to });
                    }
                }
                ("add_foreign_key", [written]) => {
                    let (_, key) = self.foreign_key(&tree.chain(*written));
                    let table = table.clone();
                    self.add(SchemaOp::AddKey { table, key });
                }
                ("drop_foreign_key", [name]) => {
                    if let Some(name) = self.name(*name) {
                        let table = table.clone();
                        self.add(SchemaOp::DropKey { table, name });
                    }
                }
                _ => {}
            }
        }
    }

    /// `ColumnDef::new(Cake::Id).integer().not_null()`, or a function of
    /// `sea_orm_migration::schema` such as `string_null(Cake::Name)`.
    fn column(&mut self, at: At) -> Option<(ColumnDef, Vec<Key>)> {
        let tree = self.file.tree;
        let chain = tree.chain(at);
        let callee = tree.called_path(chain.base)?;
        let path = strip_type_arguments(tree.text(callee));
        let arguments = tree.arguments(chain.base);
        let name = self.name(*arguments.first()?)?;
        let mut column = ColumnDef {
            name: name.clone(),
            nullable: Some(true),
            certain: self.certain,
            line: tree.get(chain.base).lines.0,
            ..ColumnDef::default()
        };
        let mut keys: Vec<KeyKind> = Vec::new();
        let function = last_segment(&path);
        if path.ends_with("ColumnDef::new_with_type") {
            column.data_type = arguments.get(1).map_or(String::new(), |t| one_line(tree.text(*t)));
        } else if !path.ends_with("ColumnDef::new") {
            // Only the functions of the crate: the name is the type.
            if !function.starts_with(|c: char| c.is_ascii_lowercase())
                || path.contains("::") && !path.contains("schema")
            {
                return None;
            }
            let mut kind = function;
            column.nullable = Some(false);
            for (end, what) in [("_null", 0), ("_uniq", 1)] {
                if let Some(rest) = kind.strip_suffix(end) {
                    kind = rest;
                    if what == 0 {
                        column.nullable = Some(true);
                    } else {
                        keys.push(KeyKind::Unique);
                    }
                }
            }
            if let Some(rest) = kind.strip_prefix("pk_") {
                keys.push(KeyKind::Primary);
                column.generated = rest == "auto";
                kind = if rest == "auto" { "integer" } else { rest };
            }
            let more: Vec<String> = arguments[1..].iter().map(|a| one_line(tree.text(*a))).collect();
            // `custom(Items::Embedding, Alias::new("vector(3)"))`: the type is the name.
            let custom = arguments
                .get(1)
                .filter(|_| kind == "custom")
                .and_then(|a| self.custom_type(*a));
            column.data_type = if let Some(custom) = custom {
                custom
            } else if more.is_empty() {
                kind.to_string()
            } else {
                format!("{kind}({})", more.join(", "))
            };
        }
        for step in &chain.steps {
            let inner: Vec<String> = tree
                .arguments(step.call)
                .iter()
                .map(|a| one_line(tree.text(*a)))
                .collect();
            match step.name {
                "not_null" => column.nullable = Some(false),
                "null" => column.nullable = Some(true),
                "auto_increment" => column.generated = true,
                "primary_key" => {
                    keys.push(KeyKind::Primary);
                    column.nullable = Some(false);
                }
                "unique_key" => keys.push(KeyKind::Unique),
                "default" => column.default = inner.first().cloned(),
                "comment" => {
                    let text = tree.arguments(step.call).first().copied();
                    column.comment = text
                        .and_then(|t| self.file.strings.key(t))
                        .map_or(String::new(), |k| k.0);
                }
                "to_owned" | "take" | "check" | "extra" | "generated" | "using" => {}
                // `.custom(Alias::new("vector(3)"))`
                "custom" if column.data_type.is_empty() => {
                    let written = tree.arguments(step.call).first().and_then(|a| self.custom_type(*a));
                    column.data_type = written.unwrap_or_else(|| format!("custom({})", inner.join(", ")));
                }
                // pgvector's `.vector(Some(1536))` is `vector(1536)`, `.vector(None)` `vector`.
                "vector" if column.data_type.is_empty() => {
                    let size = match inner.as_slice() {
                        [] => Some(""),
                        [one] if one == "None" => Some(""),
                        [one] => one.strip_prefix("Some(").and_then(|s| s.strip_suffix(')')),
                        _ => None,
                    };
                    column.data_type = match size {
                        Some("") => "vector".to_string(),
                        Some(n) if n.bytes().all(|b| b.is_ascii_digit()) => format!("vector({n})"),
                        _ => format!("vector({})", inner.join(", ")),
                    };
                }
                // The first other method is the type: `string_len(32)`.
                name if column.data_type.is_empty() => {
                    column.data_type = if inner.is_empty() {
                        name.to_string()
                    } else {
                        format!("{name}({})", inner.join(", "))
                    };
                }
                _ => {}
            }
        }
        let keys = keys.into_iter().map(|kind| Key {
            kind,
            columns: vec![name.clone()],
            ..Key::default()
        });
        Some((column, keys.collect()))
    }

    /// `Index::create().name("x").table(Cake::Table).col(Cake::Name).unique()`.
    fn index(&mut self, chain: &Chain<'a>) -> (Option<String>, Key) {
        let says = |name: &str| chain.steps.iter().any(|s| s.name == name);
        let kind = if says("primary") {
            KeyKind::Primary
        } else if says("unique") {
            KeyKind::Unique
        } else {
            KeyKind::Index
        };
        let types = chain.steps.iter().filter(|s| s.name == "index_type");
        let method = types.filter_map(|s| self.index_type(s.call)).next_back();
        let key = Key {
            kind,
            name: self.names(chain, "name").pop().unwrap_or_default(),
            columns: self.index_columns(chain),
            method: method.unwrap_or_default(),
            ..Key::default()
        };
        (self.names(chain, "table").pop(), key)
    }

    /// The name of a type of the database that is written as a text:
    /// `Alias::new("vector(3)")` or `"vector(3)"`. `None` for anything else.
    fn custom_type(&mut self, at: At) -> Option<String> {
        let tree = self.file.tree;
        let at = tree.strip(at);
        let is_text = self.file.strings.key(at).is_some();
        (is_text || tree.kind(at) == "call_expression")
            .then(|| self.name(at))
            .flatten()
            .filter(|t| !t.trim().is_empty())
    }

    /// `.index_type(IndexType::Hash)`: how the index is kept, in small letters.
    /// `IndexType::Custom(...)` names it with a text; `FullText` is left out, as
    /// what it is depends on the database (`GIN` or a `FULLTEXT` index).
    fn index_type(&mut self, call: At) -> Option<String> {
        let tree = self.file.tree;
        let argument = tree.strip(*tree.arguments(call).first()?);
        let written = strip_type_arguments(&one_line(tree.text(argument)));
        let variant = written.rsplit_once("IndexType::").map(|(_, v)| v)?;
        match variant {
            "Hash" => Some("hash".to_string()),
            "BTree" => Some("btree".to_string()),
            _ if variant.starts_with("Custom(") => {
                // The one text inside: `Custom(SeaRc::new(Alias::new("hnsw")))`.
                let mut stack = vec![argument];
                let mut found = Vec::new();
                while let Some(at) = stack.pop() {
                    if tree.kind(at) == "call_expression" && tree.text(at).trim_start().starts_with("Alias::new") {
                        found.extend(self.name(at));
                        continue;
                    }
                    if let Some((text, _)) = self.file.strings.key(at) {
                        found.push(text);
                        continue;
                    }
                    stack.extend(tree.children(at));
                }
                match found.as_slice() {
                    [one] if !one.is_empty() && !one.contains(char::is_whitespace) => Some(one.to_lowercase()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The columns of an index; `(Cake::Name, IndexOrder::Desc)` is one.
    fn index_columns(&mut self, chain: &Chain) -> Vec<String> {
        let tree = self.file.tree;
        let mut columns = Vec::new();
        for step in chain.steps.iter().filter(|s| s.name == "col") {
            let Some(first) = tree.arguments(step.call).first().map(|a| tree.strip(*a)) else {
                continue;
            };
            let first = match tree.kind(first) {
                "tuple_expression" => tree.children(first).next().unwrap_or(first),
                _ => first,
            };
            columns.extend(self.name(first));
        }
        columns
    }

    /// `ForeignKey::create().from(A::Table, A::X).to(B::Table, B::Id).on_delete(..)`.
    fn foreign_key(&mut self, chain: &Chain<'a>) -> (Option<String>, Key) {
        let tree = self.file.tree;
        let mut table = None;
        let mut key = Key {
            kind: KeyKind::Foreign,
            ..Key::default()
        };
        let mut to = Reference::default();
        for step in &chain.steps {
            let arguments = tree.arguments(step.call);
            match (step.name, arguments.as_slice()) {
                ("name", [name]) => key.name = self.name(*name).unwrap_or_default(),
                ("from", [of, columns]) => {
                    table = self.name(*of);
                    key.columns = self.several(*columns);
                }
                ("to", [of, columns]) => {
                    to.table = self.name(*of).unwrap_or_default();
                    to.columns = self.several(*columns);
                }
                ("from_tbl", [of]) => table = self.name(*of),
                ("to_tbl", [of]) => to.table = self.name(*of).unwrap_or_default(),
                ("from_col", [column]) => key.columns.extend(self.name(*column)),
                ("to_col", [column]) => to.columns.extend(self.name(*column)),
                ("on_delete", [what]) => to.on_delete = action(tree.text(*what)),
                _ => {}
            }
        }
        key.to = Some(to);
        (table, key)
    }

    /// One column, or a tuple of them.
    fn several(&mut self, at: At) -> Vec<String> {
        let tree = self.file.tree;
        let at = tree.strip(at);
        if tree.kind(at) == "tuple_expression" {
            return tree.children(at).filter_map(|c| self.name(c)).collect();
        }
        self.name(at).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_those_of_the_database() {
        for (name, wanted) in [
            ("Cake", "cake"),
            ("CustomerId", "customer_id"),
            ("HTTPServer", "http_server"),
            ("Address2", "address2"),
            ("OAuth2Token", "o_auth2_token"),
            ("X2Y", "x2y"),
            ("order_item", "order_item"),
            ("ID", "id"),
        ] {
            assert_eq!(snake_case(name), wanted, "{name}");
        }
    }
}
