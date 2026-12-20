//! Sequelize: `define`, `init` and `belongsTo` of models, and the query
//! interface of its migrations. Both write columns the same way.

use super::{add_keys, Chain, Link, Place, Reader};
use crate::sites::{foreign, key, on_delete, snake_case};
use crate::typescript::strings::dotted;
use crate::typescript::{lines, member_name, text, unwrap};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

/// The columns of a model or of a table in a migration.
#[derive(Default)]
struct Attributes {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    complete: bool,
    /// How many have a type of Sequelize: what tells these objects from others.
    typed: usize,
}

pub(super) struct Model {
    table: String,
    /// The columns, by their name and by their field.
    columns: HashMap<String, String>,
    underscored: bool,
}

/// `Order.belongsTo(models.User, { foreignKey: "userId" })`, and the same said
/// by the other side: `User.hasMany(Order, { foreignKey: "userId" })`.
pub(super) struct Relation<'t, 'a> {
    model: &'a str,
    /// The column is in the table of the other model.
    from_other: bool,
    call: Node<'t>,
    args: Vec<Node<'t>>,
}

impl Attributes {
    fn has_key(&self) -> bool {
        self.keys.iter().any(|k| k.kind == KeyKind::Primary)
    }

    /// The columns and keys, with one primary key.
    fn settle(self) -> (Vec<ColumnDef>, Vec<Key>) {
        let mut primary = Vec::new();
        let mut keys = Vec::new();
        for k in self.keys {
            if k.kind == KeyKind::Primary {
                primary.extend(k.columns);
            } else {
                keys.push(k);
            }
        }
        if !primary.is_empty() {
            keys.insert(0, key(KeyKind::Primary, "", primary));
        }
        (self.columns, keys)
    }
}

impl<'t, 'a> Reader<'t, 'a> {
    /// `DataTypes.STRING(255)` as `STRING(255)`; `None` for what is no type.
    fn sequelize_type(&self, node: Node<'t>) -> Option<String> {
        let node = self.value(node);
        let named = match self.chain(node) {
            Some(chain) => dotted(chain.root?, self.src)?,
            None => dotted(node, self.src)?.rsplit_once('.')?.0.to_string(),
        };
        let mut parts = named.split('.');
        let is_type = parts.any(|p| {
            let original = self.imported(p).filter(|(module, _)| *module == "sequelize");
            p == "DataTypes" || p == "Sequelize" || original.is_some()
        });
        if !is_type {
            return None;
        }
        let mut written = self.source(node);
        for prefix in [
            "Sequelize.DataTypes.",
            "sequelize.DataTypes.",
            "DataTypes.",
            "Sequelize.",
        ] {
            written = written.replace(prefix, "");
        }
        let renamed = named.split('.').next().unwrap_or("");
        Some(written.replace(&format!("{renamed}."), ""))
    }

    /// `{ id: { type: DataTypes.INTEGER, primaryKey: true }, name: DataTypes.STRING }`.
    /// `fixed` says that a key is the name of the column; in a model a setting
    /// of the connection can change it.
    fn attributes(&self, node: Node<'t>, fixed: bool, underscored: bool) -> Option<Attributes> {
        let object = self.value(node);
        if object.kind() != "object" {
            return None;
        }
        let mut read = Attributes {
            complete: true,
            ..Attributes::default()
        };
        let mut c = object.walk();
        for member in object.named_children(&mut c).filter(|n| n.kind() != "comment") {
            let field = member_name(member.child_by_field_name("key"), self.src);
            let value = member.child_by_field_name("value").map(|v| self.value(v));
            let Some((field, value)) = field.zip(value) else {
                read.complete = false;
                continue;
            };
            if let Some(column) = self.attribute(&field, value, fixed, underscored, &mut read) {
                read.columns.push(ColumnDef {
                    line: lines(member).0,
                    ..column
                });
            }
        }
        Some(read)
    }

    fn attribute(
        &self,
        field: &str,
        value: Node<'t>,
        fixed: bool,
        underscored: bool,
        read: &mut Attributes,
    ) -> Option<ColumnDef> {
        let mut column = ColumnDef {
            name: if underscored {
                snake_case(field)
            } else {
                field.to_string()
            },
            nullable: Some(true),
            certain: fixed,
            ..ColumnDef::default()
        };
        if value.kind() != "object" {
            let Some(data_type) = self.sequelize_type(value) else {
                read.complete = false;
                return None;
            };
            read.typed += 1;
            if data_type.starts_with("VIRTUAL") {
                return None;
            }
            column.data_type = data_type;
            if column.name != field {
                column.field = field.to_string();
            }
            return Some(column);
        }
        let option = |name: &str| self.prop(value, name);
        let is = |name: &str| self.is(Some(value), name) == Some(true);
        let word = |name: &str| option(name).and_then(|n| self.word(n));
        let data_type = option("type").map(|t| match self.sequelize_type(t) {
            Some(written) => {
                read.typed += 1;
                written
            }
            None => self.word(t).map_or_else(|| self.source(t), |w| w.0),
        });
        column.data_type = data_type.unwrap_or_default();
        if column.data_type.starts_with("VIRTUAL") {
            return None;
        }
        if let Some((name, whole)) = word("field") {
            column.name = name;
            column.certain = whole;
        }
        if column.name != field {
            column.field = field.to_string();
        }
        let primary = is("primaryKey");
        column.nullable = match option("allowNull") {
            _ if primary => Some(false),
            Some(_) => self.is(Some(value), "allowNull"),
            None => Some(true),
        };
        column.generated = is("autoIncrement") || is("autoIncrementIdentity");
        column.default = option("defaultValue").and_then(|d| self.sequelize_default(d));
        column.comment = word("comment").map(|w| w.0).unwrap_or_default();
        let own = || vec![column.name.clone()];
        if primary {
            read.keys.push(key(KeyKind::Primary, "", own()));
        }
        if let Some(unique) = option("unique").filter(|u| u.kind() != "false") {
            let name = match unique.kind() {
                "object" => self.prop(unique, "name").and_then(|n| self.word(n)),
                _ => self.word(unique),
            };
            read.keys
                .push(key(KeyKind::Unique, &name.map(|w| w.0).unwrap_or_default(), own()));
        }
        if let Some(to) = option("references").and_then(|r| self.sequelize_reference(r)) {
            let rule = word("onDelete").map(|w| on_delete(&w.0)).unwrap_or_default();
            read.keys.push(foreign(own(), Reference { on_delete: rule, ..to }));
        }
        Some(column)
    }

    /// `references: { model: "users", key: "id" }`
    fn sequelize_reference(&self, node: Node<'t>) -> Option<Reference> {
        let node = self.value(node);
        let model = match node.kind() {
            "object" => self.prop(node, "model").or_else(|| self.prop(node, "table"))?,
            _ => node,
        };
        let columns = self.prop(node, "key").and_then(|k| self.words(k)).unwrap_or_default().0;
        let (table, by_type) = match self.table_argument(model) {
            Some((table, _)) => (table, false),
            None => {
                let name = dotted(model, self.src)?;
                (name.rsplit('.').next().unwrap_or(&name).to_string(), true)
            }
        };
        Some(Reference {
            table,
            by_type,
            columns,
            ..Reference::default()
        })
    }

    /// Only what Sequelize writes into the statement: `NOW`, `UUIDV4` and
    /// functions are worked out by the program.
    fn sequelize_default(&self, node: Node<'t>) -> Option<String> {
        let Some(chain) = self.chain(node) else {
            return self.literal(node);
        };
        let link = chain.links.last()?;
        let first = link.args.first().and_then(|a| self.word(*a)).map(|w| w.0);
        match link.name {
            "literal" => first,
            "fn" => first.filter(|_| link.args.len() == 1).map(|name| format!("{name}()")),
            _ => None,
        }
    }

    /// `sequelize.define("Order", { ... })`, `Order.init({ ... }, { sequelize })`
    /// and `Order.belongsTo(User, { foreignKey: "userId" })`.
    pub(super) fn sequelize_call(&mut self, chain: &Chain<'t, 'a>, place: Place<'a>) -> bool {
        let ([link], Some(root)) = (chain.links.as_slice(), chain.root) else {
            return false;
        };
        let certain = !place.conditional;
        match link.name {
            "define" | "init" => {}
            "belongsTo" | "hasMany" | "hasOne" => {
                let model = match root.kind() {
                    "this" => place.class,
                    _ => text(root, self.src),
                };
                self.relations.push(Relation {
                    model,
                    from_other: link.name != "belongsTo",
                    call: link.node,
                    args: link.args.clone(),
                });
                return false;
            }
            _ => return false,
        }
        let defines = link.name == "define";
        let Some(attributes) = link.args.get(usize::from(defines)) else {
            return false;
        };
        let options = link.args.get(1 + usize::from(defines)).copied();
        let is = |name: &str| self.is(options, name);
        let word = |name: &str| options.and_then(|o| self.prop(o, name)).and_then(|n| self.word(n));
        let underscored = is("underscored") == Some(true);
        let Some(mut read) = self.attributes(*attributes, false, underscored).filter(|a| a.typed > 0) else {
            return false;
        };
        let model = match defines {
            true => self.word(link.args[0]).map(|w| w.0),
            false if matches!(root.kind(), "super" | "this") => Some(place.class.to_string()),
            false => dotted(root, self.src),
        };
        let model = word("modelName").map(|w| w.0).or(model).unwrap_or_default();
        let type_name = match (defines, place.bound_to) {
            (true, "") | (true, "default" | "exports") => model.clone(),
            (true, bound) => bound.to_string(),
            (false, _) if matches!(root.kind(), "super" | "this") => place.class.to_string(),
            (false, _) => dotted(root, self.src).unwrap_or_default(),
        };
        let (mut name, whole) = match word("tableName") {
            Some(written) => written,
            None if is("freezeTableName") == Some(true) => (model, true),
            None if model.is_empty() => return false,
            None => (plural(&model), false),
        };
        if let Some((schema, _)) = word("schema") {
            name = format!("{schema}.{name}");
        }
        let at = lines(link.node);
        if !read.has_key() {
            read.columns.insert(
                0,
                ColumnDef {
                    name: "id".to_string(),
                    data_type: "INTEGER".to_string(),
                    nullable: Some(false),
                    generated: true,
                    line: at.0,
                    ..ColumnDef::default()
                },
            );
            read.keys.push(key(KeyKind::Primary, "", vec!["id".to_string()]));
        }
        // `createdAt` and `updatedAt`, unless the options say otherwise.
        let stamps = is("timestamps") != Some(false);
        for (stamp, nullable) in [("createdAt", false), ("updatedAt", false), ("deletedAt", true)] {
            let wanted = if nullable { is("paranoid") == Some(true) } else { stamps };
            let known = read.columns.iter().any(|c| c.name == stamp || c.field == stamp);
            if !wanted || known || is(stamp) == Some(false) {
                continue;
            }
            let written = word(stamp).map(|w| w.0);
            let name = written.unwrap_or_else(|| match underscored {
                true => snake_case(stamp),
                false => stamp.to_string(),
            });
            read.columns.push(ColumnDef {
                field: if name == stamp {
                    String::new()
                } else {
                    stamp.to_string()
                },
                name,
                data_type: "DATE".to_string(),
                nullable: Some(nullable),
                line: at.0,
                ..ColumnDef::default()
            });
        }
        let indexes = options
            .and_then(|o| self.prop(o, "indexes"))
            .and_then(|l| self.items(l));
        for index in indexes.unwrap_or_default().0 {
            let unique = self.is(Some(index), "unique") == Some(true);
            let columns = self
                .prop(index, "fields")
                .and_then(|f| self.index_fields(f, &read.columns));
            let Some(columns) = columns else { continue };
            let name = self.prop(index, "name").and_then(|n| self.word(n)).map(|w| w.0);
            let kind = if unique { KeyKind::Unique } else { KeyKind::Index };
            read.keys.push(key(kind, &name.unwrap_or_default(), columns));
        }
        let complete = read.complete;
        let (columns, keys) = read.settle();
        if let Some(bound) = self.known_name(&type_name) {
            let model = Model {
                table: name.clone(),
                columns: columns
                    .iter()
                    .flat_map(|c| [(c.field.clone(), c.name.clone()), (c.name.clone(), c.name.clone())])
                    .filter(|(written, _)| !written.is_empty())
                    .collect(),
                underscored,
            };
            self.models.insert(bound, model);
        }
        let op = SchemaOp::CreateTable(TableDef {
            name,
            type_name,
            columns,
            keys,
            ..TableDef::default()
        });
        self.sites
            .add(at, SchemaSource::Model, certain && whole && complete, op);
        true
    }

    /// The name as it stands in the file.
    fn known_name(&self, name: &str) -> Option<&'a str> {
        let constant = self.constants.get_key_value(name).map(|(k, _)| *k);
        let local = || self.locals.get_key_value(name).map(|(k, _)| *k);
        let class = || self.class_names.get(name).copied();
        constant.or_else(local).or_else(class)
    }

    /// The columns of an index: names of fields or columns, or `{ name: "a" }`.
    fn index_fields(&self, node: Node<'t>, columns: &[ColumnDef]) -> Option<Vec<String>> {
        let (items, _) = self.items(node)?;
        let names = items.into_iter().filter_map(|item| {
            let name = self.word(item).or_else(|| self.word(self.prop(item, "name")?));
            name.map(|w| w.0).or_else(|| Some(self.source(item)))
        });
        let column = |name: String| {
            let of_field = columns.iter().take(500).find(|c| c.field == name);
            of_field.map_or(name, |c| c.name.clone())
        };
        Some(names.map(column).collect())
    }

    /// `User` in `Order.belongsTo(models.User, ...)`.
    fn other_model(&self, relation: &Relation<'t, 'a>) -> Option<String> {
        let target = dotted(unwrap(*relation.args.first()?), self.src)?;
        target.rsplit('.').next().map(str::to_string)
    }

    /// `User.hasMany(Order, { foreignKey: "userId" })`: a column in the table of
    /// `Order`. Only when its name is written, and the two are one to many.
    fn column_of_other(&mut self, model: &str, other: String, call: Node<'t>, args: &[Node<'t>]) {
        let Some(table) = self.models.get(model).map(|m| m.table.clone()) else {
            return;
        };
        let options = args.get(1).copied();
        let written = options.and_then(|o| self.prop(o, "foreignKey"));
        let object = written.filter(|f| f.kind() == "object");
        let name = match object {
            Some(o) => self.prop(o, "name").or_else(|| self.prop(o, "field")),
            None => written,
        };
        let Some((field, _)) = name.and_then(|n| self.word(n)) else {
            return;
        };
        let known = self.models.get(other.as_str());
        let has_it = known.and_then(|m| m.columns.get(&field)).cloned();
        let name = match (&has_it, known) {
            (Some(name), _) => name.clone(),
            (None, Some(m)) if m.underscored => snake_case(&field),
            _ => field.clone(),
        };
        let rule = options
            .and_then(|o| self.prop(o, "onDelete"))
            .and_then(|r| self.plain(r));
        let to = Reference {
            table,
            on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
            ..Reference::default()
        };
        let at = lines(call);
        let column = ColumnDef {
            field: if name == field { String::new() } else { field },
            name: name.clone(),
            nullable: Some(self.is(object, "allowNull") != Some(false)),
            // Only the model itself says how its names are written.
            certain: known.is_some(),
            line: at.0,
            ..ColumnDef::default()
        };
        let op = SchemaOp::OfType {
            type_name: other,
            columns: if has_it.is_some() { Vec::new() } else { vec![column] },
            keys: vec![Key {
                guessed: true,
                line: at.0,
                ..foreign(vec![name], to)
            }],
        };
        self.sites.add(at, SchemaSource::Model, true, op);
    }

    /// Relations to one other model bring the column they need, with a key that
    /// nobody writes. Those of a model that is not in this file are left out.
    pub(super) fn sequelize_relations(&mut self) {
        let relations = std::mem::take(&mut self.relations);
        let own: Vec<(&str, String)> = relations
            .iter()
            .filter(|r| !r.from_other)
            .filter_map(|r| Some((r.model, self.other_model(r)?)))
            .collect();
        for relation in relations {
            let Some(target) = self.other_model(&relation) else {
                continue;
            };
            let Relation {
                model,
                from_other,
                call,
                args,
            } = relation;
            if from_other {
                // The other side says the same, and more.
                if !own.iter().any(|(from, to)| *from == target && to == model) {
                    self.column_of_other(model, target, call, &args);
                }
                continue;
            }
            let Some(model) = self.models.get(model) else { continue };
            let options = args.get(1).copied();
            let option = |name: &str| options.and_then(|o| self.prop(o, name));
            let word = |node: Option<Node<'t>>| node.and_then(|n| self.word(n)).map(|w| w.0);
            let key_options = option("foreignKey").filter(|f| f.kind() == "object");
            let field = match key_options {
                Some(f) => word(self.prop(f, "name")).or_else(|| word(self.prop(f, "field"))),
                None => word(option("foreignKey")),
            };
            let named = field.is_some();
            // Without one it is named after the relation.
            let field = field.unwrap_or_else(|| format!("{}Id", word(option("as")).unwrap_or(target.clone())));
            let known = model.columns.get(&field);
            let written = key_options.and_then(|f| word(self.prop(f, "field")));
            let name = match (known, written) {
                (Some(name), _) => name.clone(),
                (None, Some(name)) => name,
                (None, None) if model.underscored => snake_case(&field),
                (None, None) => field.clone(),
            };
            let rule = option("onDelete").and_then(|r| self.plain(r));
            let to = Reference {
                table: target,
                by_type: true,
                on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
                ..Reference::default()
            };
            let (at, table) = (lines(call), model.table.clone());
            if known.is_none() {
                let column = ColumnDef {
                    field: if name == field { String::new() } else { field },
                    name: name.clone(),
                    nullable: Some(self.is(key_options, "allowNull") != Some(false)),
                    certain: named,
                    line: at.0,
                    ..ColumnDef::default()
                };
                let op = SchemaOp::AddColumn {
                    table: table.clone(),
                    column,
                };
                self.sites.add(at, SchemaSource::Model, true, op);
            }
            let key = Key {
                guessed: true,
                ..foreign(vec![name], to)
            };
            self.sites
                .add(at, SchemaSource::Model, true, SchemaOp::AddKey { table, key });
        }
    }

    // -----------------------------------------------------------------------
    // Migrations
    // -----------------------------------------------------------------------

    /// What one call on the query interface does. `None` when it is none of its
    /// operations.
    pub(super) fn sequelize_operation(&self, link: &Link<'t, 'a>) -> Option<Vec<(SchemaOp, bool)>> {
        let known = [
            "createTable",
            "addColumn",
            "removeColumn",
            "changeColumn",
            "addIndex",
            "removeIndex",
            "addConstraint",
            "removeConstraint",
        ];
        if !known.contains(&link.name) {
            return None;
        }
        let arg = |at: usize| link.args.get(at).copied();
        let Some((table, whole)) = self.table_argument(arg(0)?) else {
            return Some(vec![(super::not_read("", link.name), false)]);
        };
        let t = || table.clone();
        let unknown = || vec![(super::not_read(&table, link.name), false)];
        let word = |at: usize| arg(at).and_then(|n| self.word(n));
        let option = |at: usize, name: &str| arg(at).and_then(|o| self.prop(o, name));
        let named = |at: usize| {
            option(at, "name")
                .and_then(|n| self.word(n))
                .map(|w| w.0)
                .unwrap_or_default()
        };
        Some(match link.name {
            "createTable" => {
                let Some(read) = arg(1).and_then(|a| self.attributes(a, true, false)) else {
                    return Some(unknown());
                };
                let complete = read.complete;
                let (columns, keys) = read.settle();
                let schema = option(2, "schema").and_then(|s| self.plain(s));
                let table = TableDef {
                    name: schema.map_or_else(t, |schema| format!("{schema}.{table}")),
                    columns,
                    keys,
                    comment: option(2, "comment").and_then(|c| self.plain(c)).unwrap_or_default(),
                    ..TableDef::default()
                };
                vec![(SchemaOp::CreateTable(table), whole && complete)]
            }
            "addColumn" | "changeColumn" => {
                let mut read = Attributes {
                    complete: true,
                    ..Attributes::default()
                };
                let column = word(1).zip(arg(2)).and_then(|((name, known), attribute)| {
                    let attribute = self.value(attribute);
                    let column = self.attribute(&name, attribute, true, false, &mut read)?;
                    Some((name, known, column, attribute))
                });
                let Some((name, known, mut column, attribute)) = column else {
                    return Some(unknown());
                };
                column.line = lines(link.node).0;
                let sure = whole && known;
                if link.name == "addColumn" {
                    let (_, keys) = read.settle();
                    let added = SchemaOp::AddColumn { table: t(), column };
                    let mut found = vec![(added, sure)];
                    found.extend(add_keys(&table, keys).map(|op| (op, sure)));
                    found
                } else {
                    let says = |name: &str| self.prop(attribute, name).is_some();
                    let changed = SchemaOp::ChangeColumn {
                        table: t(),
                        column: name,
                        data_type: Some(column.data_type).filter(|t| !t.is_empty()),
                        nullable: column.nullable.filter(|_| says("allowNull")),
                        default: column.default,
                    };
                    let mut found = vec![(changed, sure)];
                    found.extend(add_keys(&table, read.settle().1).map(|op| (op, sure)));
                    found
                }
            }
            "removeColumn" => match word(1) {
                Some((column, known)) => vec![(SchemaOp::DropColumn { table: t(), column }, whole && known)],
                None => unknown(),
            },
            "addIndex" => {
                // `(table, ["a"], { name })` or `(table, { fields: ["a"], name })`
                let fields = match arg(1).map(|n| self.value(n)).filter(|n| n.kind() == "array") {
                    Some(list) => Some((list, 2)),
                    None => option(1, "fields").map(|list| (list, 1)),
                };
                let read = fields.and_then(|(list, at)| Some((self.index_fields(list, &[])?, at)));
                let Some((columns, at)) = read else {
                    return Some(unknown());
                };
                let is_unique = self.is(arg(at), "unique") == Some(true)
                    || option(at, "type")
                        .and_then(|t| self.plain(t))
                        .is_some_and(|t| t.eq_ignore_ascii_case("unique"));
                let kind = if is_unique { KeyKind::Unique } else { KeyKind::Index };
                let key = key(kind, &named(at), columns);
                vec![(SchemaOp::AddKey { table: t(), key }, whole)]
            }
            "addConstraint" => {
                // Old versions have the columns as the second argument.
                let at = if arg(1).is_some_and(|n| self.value(n).kind() == "array") {
                    2
                } else {
                    1
                };
                let fields = option(at, "fields").or_else(|| arg(1));
                let columns = fields.and_then(|f| self.index_fields(f, &[])).unwrap_or_default();
                let kind = option(at, "type").and_then(|t| self.plain(t)).unwrap_or_default();
                let mut k = match kind.to_ascii_lowercase().as_str() {
                    "unique" => key(KeyKind::Unique, "", columns),
                    "primary key" => key(KeyKind::Primary, "", columns),
                    "check" => {
                        let mut k = key(KeyKind::Check, "", Vec::new());
                        k.condition = option(at, "where").map(|w| self.source(w)).unwrap_or_default();
                        k
                    }
                    "foreign key" => {
                        let target = option(at, "references").and_then(|r| {
                            let (table, _) = self.table_argument(self.prop(r, "table")?)?;
                            let field = self.prop(r, "field").or_else(|| self.prop(r, "fields"));
                            let columns = field.and_then(|f| self.words(f)).unwrap_or_default().0;
                            Some((table, columns))
                        });
                        let Some((table, targets)) = target else {
                            return Some(unknown());
                        };
                        let rule = option(at, "onDelete").and_then(|r| self.plain(r));
                        let to = Reference {
                            table,
                            columns: targets,
                            on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
                            by_type: false,
                        };
                        foreign(columns, to)
                    }
                    _ => return Some(unknown()),
                };
                k.name = named(at);
                vec![(SchemaOp::AddKey { table: t(), key: k }, whole)]
            }
            _ => match word(1) {
                Some((name, known)) => vec![(SchemaOp::DropKey { table: t(), name }, whole && known)],
                None => unknown(),
            },
        })
    }
}

/// The name Sequelize gives the table of a model: its plural. The rules of
/// English go further than this; the result is never certain.
fn plural(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let ends = |endings: &[&str]| endings.iter().any(|e| lower.ends_with(e));
    if lower.ends_with('y') && !ends(&["ay", "ey", "oy", "uy"]) {
        return format!("{}ies", &name[..name.len() - 1]);
    }
    if ends(&["s", "x", "z", "ch", "sh"]) {
        return format!("{name}es");
    }
    format!("{name}s")
}
