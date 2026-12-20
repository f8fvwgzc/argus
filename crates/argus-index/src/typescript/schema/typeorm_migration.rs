//! The query runner of a TypeORM migration.

use super::{add_keys, Link, Reader};
use crate::sites::{foreign, key, on_delete};
use crate::typescript::{arguments, lines, text};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, TableDef};
use tree_sitter::Node;

type Found = Vec<(SchemaOp, bool)>;

impl<'t, 'a> Reader<'t, 'a> {
    /// The options of `new Table({ ... })`.
    fn made(&self, node: Option<Node<'t>>, class: &str) -> Option<Node<'t>> {
        let node = self.value(node?);
        if node.kind() != "new_expression" {
            return None;
        }
        let name = text(node.child_by_field_name("constructor")?, self.src);
        let options = arguments(node).first().map(|o| self.value(*o))?;
        (name.rsplit('.').next() == Some(class) && options.kind() == "object").then_some(options)
    }

    /// What one call on the query runner does. `None` when it is none of its operations.
    pub(super) fn typeorm_operation(&self, link: &Link<'t, 'a>) -> Option<Found> {
        let arg = |at: usize| link.args.get(at).copied();
        if link.name == "createTable" {
            return self.create_typeorm_table(arg(0)?, arg(1));
        }
        let known = [
            "dropTable",
            "renameTable",
            "addColumn",
            "addColumns",
            "dropColumn",
            "dropColumns",
            "renameColumn",
            "changeColumn",
            "createForeignKey",
            "createForeignKeys",
            "createIndex",
            "createIndices",
            "createUniqueConstraint",
            "createUniqueConstraints",
            "createCheckConstraint",
            "createPrimaryKey",
            "dropForeignKey",
            "dropIndex",
            "dropUniqueConstraint",
            "dropCheckConstraint",
        ];
        if !known.contains(&link.name) {
            return None;
        }
        let Some((table, whole)) = self.table_argument(arg(0)?) else {
            let op = super::not_read("", link.name);
            return Some(vec![(op, false)]);
        };
        let t = || table.clone();
        let unknown = || vec![(super::not_read(&table, link.name), false)];
        // One thing, or a list of them.
        let many = |at: usize| match arg(at).map(|n| self.value(n)) {
            Some(list) if list.kind() == "array" => self.items(list).unwrap_or_default().0,
            Some(one) => vec![one],
            None => Vec::new(),
        };
        let found: Found = match link.name {
            "dropTable" => vec![(SchemaOp::DropTable { table: t() }, whole)],
            "renameTable" => match arg(1).and_then(|n| self.word(n)) {
                Some((to, known)) => vec![(SchemaOp::RenameTable { table: t(), to }, whole && known)],
                None => unknown(),
            },
            "addColumn" | "addColumns" => {
                let mut found = Vec::new();
                for column in many(1) {
                    // Sequelize has `addColumn(table, name, attributes)`.
                    let options = self.made(Some(column), "TableColumn")?;
                    let Some((column, keys)) = self.typeorm_column(options) else {
                        found.extend(unknown());
                        continue;
                    };
                    found.push((SchemaOp::AddColumn { table: t(), column }, whole));
                    found.extend(add_keys(&table, keys).map(|op| (op, whole)));
                }
                found
            }
            "dropColumn" | "dropColumns" => {
                let mut found = Vec::new();
                for column in many(1) {
                    let options = self.made(Some(column), "TableColumn");
                    let name = options.and_then(|o| self.prop(o, "name")).unwrap_or(column);
                    found.extend(match self.word(name) {
                        Some((column, known)) => vec![(SchemaOp::DropColumn { table: t(), column }, whole && known)],
                        None => unknown(),
                    });
                }
                found
            }
            "renameColumn" => {
                let to = self
                    .made(arg(2), "TableColumn")
                    .and_then(|o| self.prop(o, "name"))
                    .or(arg(2));
                let names = arg(1).and_then(|n| self.word(n)).zip(to.and_then(|n| self.word(n)));
                match names {
                    Some(((column, a), (to, b))) => {
                        vec![(SchemaOp::RenameColumn { table: t(), column, to }, whole && a && b)]
                    }
                    None => unknown(),
                }
            }
            "changeColumn" => {
                let options = self.made(arg(2), "TableColumn")?;
                let before = arg(1).and_then(|n| self.word(n));
                let Some(((column, known), (to, _))) = before.zip(self.typeorm_column(options)) else {
                    return Some(unknown());
                };
                let mut found = vec![(
                    SchemaOp::ChangeColumn {
                        table: t(),
                        column: column.clone(),
                        data_type: Some(to.data_type),
                        nullable: to.nullable,
                        default: Some(to.default.unwrap_or_default()),
                    },
                    whole && known,
                )];
                if to.name != column {
                    let renamed = SchemaOp::RenameColumn {
                        table: t(),
                        column,
                        to: to.name,
                    };
                    found.push((renamed, whole && known));
                }
                found
            }
            "createPrimaryKey" => match arg(1).and_then(|n| self.words(n)) {
                Some((columns, known)) => {
                    let name = arg(2).and_then(|n| self.plain(n)).unwrap_or_default();
                    let key = key(KeyKind::Primary, &name, columns);
                    vec![(SchemaOp::AddKey { table: t(), key }, whole && known)]
                }
                None => unknown(),
            },
            create if create.starts_with("create") => {
                let class = match create {
                    "createIndex" | "createIndices" => "TableIndex",
                    "createForeignKey" | "createForeignKeys" => "TableForeignKey",
                    "createCheckConstraint" => "TableCheck",
                    _ => "TableUnique",
                };
                let mut found = Vec::new();
                for one in many(1) {
                    let made = self.made(Some(one), class).and_then(|o| self.typeorm_key(class, o));
                    found.extend(match made {
                        Some(key) => vec![(SchemaOp::AddKey { table: t(), key }, whole)],
                        None => unknown(),
                    });
                }
                found
            }
            _ => {
                let one = arg(1).map(|n| self.value(n));
                let options = one
                    .filter(|n| n.kind() == "new_expression")
                    .and_then(|n| arguments(n).first().copied());
                let name = options.and_then(|o| self.prop(o, "name")).or(one);
                match name.and_then(|n| self.word(n)) {
                    Some((name, known)) => vec![(SchemaOp::DropKey { table: t(), name }, whole && known)],
                    None => unknown(),
                }
            }
        };
        Some(found)
    }

    /// `createTable(new Table({ name, columns, foreignKeys, indices }), true)`.
    fn create_typeorm_table(&self, made: Node<'t>, if_missing: Option<Node<'t>>) -> Option<Found> {
        let options = self.made(Some(made), "Table")?;
        let Some((name, whole)) = self.prop(options, "name").and_then(|n| self.word(n)) else {
            return Some(vec![(super::not_read("", "createTable"), false)]);
        };
        let mut complete = true;
        let mut columns = Vec::new();
        let mut keys: Vec<Key> = Vec::new();
        let list = |name: &str| self.prop(options, name).and_then(|l| self.items(l));
        match list("columns") {
            Some((items, all)) => {
                complete &= all;
                for item in items {
                    let options = self.made(Some(item), "TableColumn").unwrap_or_else(|| self.value(item));
                    match self.typeorm_column(options) {
                        Some((column, more)) => {
                            columns.push(column);
                            keys.extend(more);
                        }
                        None => complete = false,
                    }
                }
            }
            None => complete = false,
        }
        // Several primary columns are one key.
        let primary: Vec<String> = keys
            .iter()
            .filter(|k| k.kind == KeyKind::Primary)
            .flat_map(|k| k.columns.clone())
            .collect();
        keys.retain(|k| k.kind != KeyKind::Primary);
        if !primary.is_empty() {
            keys.insert(0, key(KeyKind::Primary, "", primary));
        }
        let parts = [
            ("foreignKeys", "TableForeignKey"),
            ("indices", "TableIndex"),
            ("uniques", "TableUnique"),
            ("checks", "TableCheck"),
        ];
        for (name, class) in parts {
            let Some((items, all)) = list(name) else { continue };
            complete &= all;
            for item in items {
                let options = self.made(Some(item), class).unwrap_or_else(|| self.value(item));
                match self.typeorm_key(class, options) {
                    Some(key) => keys.push(key),
                    None => complete = false,
                }
            }
        }
        let table = TableDef {
            name,
            columns,
            keys,
            if_missing: if_missing.is_some_and(|n| n.kind() == "true"),
            ..TableDef::default()
        };
        Some(vec![(SchemaOp::CreateTable(table), whole && complete)])
    }

    fn typeorm_column(&self, options: Node<'t>) -> Option<(ColumnDef, Vec<Key>)> {
        let option = |name: &str| self.prop(options, name);
        let word = |name: &str| option(name).map(|n| self.word(n).map_or_else(|| self.source(n), |w| w.0));
        let is = |name: &str| self.is(Some(options), name) == Some(true);
        let (name, certain) = self.word(option("name")?)?;
        let mut data_type = word("type").unwrap_or_default();
        if !data_type.contains('(') {
            match (word("length"), word("precision"), word("scale")) {
                (Some(length), ..) if !length.is_empty() => data_type.push_str(&format!("({length})")),
                (_, Some(precision), Some(scale)) => data_type.push_str(&format!("({precision}, {scale})")),
                (_, Some(precision), None) => data_type.push_str(&format!("({precision})")),
                _ => {}
            }
        }
        if let Some((values, _)) = option("enum").and_then(|e| self.words(e)) {
            let quoted: Vec<String> = values.iter().map(|v| crate::sites::sql_literal(v)).collect();
            data_type.push_str(&format!("({})", quoted.join(", ")));
        }
        if is("isArray") {
            data_type.push_str("[]");
        }
        let nullable = match option("isNullable") {
            Some(_) => self.is(Some(options), "isNullable"),
            None => Some(false),
        };
        let own = || vec![name.clone()];
        let mut keys = Vec::new();
        if is("isPrimary") {
            keys.push(key(KeyKind::Primary, "", own()));
        }
        if is("isUnique") {
            keys.push(key(KeyKind::Unique, "", own()));
        }
        // What is written there goes into the statement as it is.
        let default = option("default").and_then(|d| match self.word(d) {
            Some((word, _)) => Some(word),
            None => self.literal(d),
        });
        let column = ColumnDef {
            name: name.clone(),
            data_type,
            nullable: if is("isPrimary") { Some(false) } else { nullable },
            default,
            generated: is("isGenerated") || option("generationStrategy").is_some(),
            certain,
            line: lines(options).0,
            comment: word("comment").unwrap_or_default(),
            ..ColumnDef::default()
        };
        Some((column, keys))
    }

    fn typeorm_key(&self, class: &str, options: Node<'t>) -> Option<Key> {
        let words = |name: &str| self.prop(options, name).and_then(|n| self.words(n)).map(|w| w.0);
        let word = |name: &str| self.prop(options, name).and_then(|n| self.word(n)).map(|w| w.0);
        let mut k = match class {
            "TableForeignKey" => {
                let to = Reference {
                    table: word("referencedTableName")?,
                    columns: words("referencedColumnNames").unwrap_or_default(),
                    on_delete: word("onDelete").map(|r| on_delete(&r)).unwrap_or_default(),
                    by_type: false,
                };
                foreign(words("columnNames")?, to)
            }
            "TableCheck" => {
                let mut k = key(KeyKind::Check, "", Vec::new());
                k.condition = word("expression")?;
                k
            }
            "TableUnique" => key(KeyKind::Unique, "", words("columnNames")?),
            _ => {
                let unique = self.is(Some(options), "isUnique") == Some(true);
                let kind = if unique { KeyKind::Unique } else { KeyKind::Index };
                let mut k = key(kind, "", words("columnNames")?);
                k.condition = word("where").unwrap_or_default();
                k
            }
        };
        k.name = word("name").unwrap_or_default();
        Some(k)
    }
}
