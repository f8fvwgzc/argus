//! Django: model classes and the operations of a migration.

use super::values::{Names, Value};
use super::{is_true, last, lines, text, Class, Family, Known, Reader};
use crate::sites::{foreign, join_table, key, on_delete, sql_literal, unread};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

/// Modules whose `...Field` classes stand for a column.
const FIELD_MODULES: &[&str] = &[
    "django.db.models.",
    "django.contrib.postgres.fields.",
    "django.contrib.gis.db.models.",
    "pgvector.django.",
];

/// The types of pgvector's fields, and the argument that gives their size.
const VECTOR_FIELDS: &[(&str, &str, &str)] = &[
    ("VectorField", "vector", "dimensions"),
    ("HalfVectorField", "halfvec", "dimensions"),
    ("SparseVectorField", "sparsevec", "dimensions"),
    ("BitField", "bit", "length"),
];

/// The classes of indexes that say how the index is kept, with the settings
/// each of them writes into `WITH (...)`, in the order Django writes them.
const INDEX_METHODS: &[(&str, &str, &[&str])] = &[
    ("GinIndex", "gin", &["fastupdate", "gin_pending_list_limit"]),
    ("GistIndex", "gist", &["buffering", "fillfactor"]),
    ("BrinIndex", "brin", &["autosummarize", "pages_per_range"]),
    ("HashIndex", "hash", &["fillfactor"]),
    ("BTreeIndex", "btree", &["fillfactor", "deduplicate_items"]),
    ("SpGistIndex", "spgist", &["fillfactor"]),
    ("BloomIndex", "bloom", &["length"]),
    ("HnswIndex", "hnsw", &["m", "ef_construction"]),
    ("IvfflatIndex", "ivfflat", &["lists"]),
];

/// The operations of `django.contrib.postgres.operations` and pgvector that
/// install one extension, with its name.
const EXTENSIONS: &[(&str, &str)] = &[
    ("BloomExtension", "bloom"),
    ("BtreeGinExtension", "btree_gin"),
    ("BtreeGistExtension", "btree_gist"),
    ("CITextExtension", "citext"),
    ("CryptoExtension", "pgcrypto"),
    ("HStoreExtension", "hstore"),
    ("TrigramExtension", "pg_trgm"),
    ("UnaccentExtension", "unaccent"),
    ("VectorExtension", "vector"),
];

const MODEL_BASES: &[&str] = &["django.db.models.Model", "django.contrib.gis.db.models.Model"];

/// What one field of a model says.
#[derive(Default)]
struct FieldRead {
    /// `None` for a many-to-many field: its rows are in a table of their own.
    column: Option<ColumnDef>,
    keys: Vec<Key>,
    primary: bool,
    many: Option<Many>,
}

/// A many-to-many field.
struct Many {
    field: String,
    to: Reference,
    /// The class of the other model, as it is written.
    class: String,
    /// The model in between, when one is written. Else Django makes a table.
    through: Option<String>,
    /// The name of that table, when it is written.
    table: Option<String>,
    line: i64,
}

impl Many {
    /// What is between the two, for a field of the model with this table.
    fn between(&self, table: &str) -> String {
        let written = self.through.clone().or_else(|| self.table.clone());
        written.unwrap_or_else(|| format!("{table}_{}", self.field))
    }

    /// The table that Django makes for a field of `model`, and whether its name
    /// is written.
    fn made(&self, model: &str, table: &str) -> Option<(SchemaOp, bool)> {
        if self.through.is_some() {
            return None;
        }
        let own = model.to_lowercase();
        let columns = match last(&self.class).to_lowercase().as_str() {
            other if other == "self" || other == own => [format!("from_{own}_id"), format!("to_{own}_id")],
            // What the setting names is called `User` when nobody changed it.
            "auth_user_model" => [format!("{own}_id"), "user_id".to_string()],
            other => [format!("{own}_id"), format!("{other}_id")],
        };
        let side = |to: Reference| Reference {
            on_delete: "cascade".to_string(),
            ..to
        };
        let own_side = side(Reference {
            table: table.to_string(),
            ..Reference::default()
        });
        let sides = columns.into_iter().zip([own_side, side(self.to.clone())]);
        let mut made = join_table(self.between(table), self.line, sides.collect());
        let id = ColumnDef {
            name: "id".to_string(),
            nullable: Some(false),
            generated: true,
            certain: true,
            line: self.line,
            ..ColumnDef::default()
        };
        made.columns.insert(0, id);
        made.keys.insert(0, key(KeyKind::Primary, "", vec!["id".to_string()]));
        Some((SchemaOp::CreateTable(made), self.table.is_some()))
    }
}

/// A model as the operations of one migration know it.
struct Model {
    /// `None` for a proxy: it has no table of its own.
    table: Option<(String, bool)>,
    columns: HashMap<String, String>,
    /// It has sets of fields that are unique or indexed together: an operation
    /// that sets them anew takes these away, and they have no name.
    together: bool,
    many: Vec<Many>,
    /// Another migration makes it, so its fields and the way its table got its
    /// name are not known here.
    elsewhere: bool,
}

impl Model {
    fn take_many(&mut self, field: &str) -> Option<Many> {
        let at = self.many.iter().position(|m| m.field == field)?;
        Some(self.many.remove(at))
    }

    /// The tables between this model and others take the name of its own table
    /// along when that gets another one.
    fn renamed_between(&self, table: &str, to: &str) -> Vec<(SchemaOp, bool)> {
        let names = self.many.iter().map(|m| (m.between(table), m.between(to)));
        names.filter_map(|(before, after)| renamed(before, after)).collect()
    }
}

fn renamed(table: String, to: String) -> Option<(SchemaOp, bool)> {
    (table != to).then_some((SchemaOp::RenameTable { table, to }, false))
}

/// The model an operation names; one of another file is known from here on.
fn known_model<'m>(models: &'m mut HashMap<String, Model>, name: &str, table: (String, bool)) -> &'m mut Model {
    models.entry(name.to_string()).or_insert_with(|| Model {
        table: Some(table),
        columns: HashMap::new(),
        together: true,
        many: Vec::new(),
        elsewhere: true,
    })
}

impl<'t, 'a> Reader<'t, 'a> {
    /// `CharField` for `models.CharField(...)`.
    fn django_field(&self, node: Node) -> Option<String> {
        let full = self.callee(node)?;
        let known = FIELD_MODULES.iter().any(|m| full.starts_with(m));
        let name = last(&full);
        (known && (name.ends_with("Field") || name == "ForeignKey")).then(|| name.to_string())
    }

    /// `CharField(255)`, `DecimalField(10, 2)`, `ArrayField(IntegerField)`, and
    /// pgvector's `VectorField(dimensions=1536)` as `vector(1536)`.
    fn django_type(&self, call: Node<'t>, name: &str) -> String {
        let args = self.args(call);
        let vector = VECTOR_FIELDS.iter().find(|(field, ..)| *field == name);
        let from_pgvector = || self.callee(call).is_some_and(|full| full.starts_with("pgvector."));
        if let Some((_, data_type, size)) = vector.filter(|_| from_pgvector()) {
            match args.keyword(size) {
                None => return data_type.to_string(),
                Some(n) if n.kind() == "integer" => return format!("{data_type}({})", text(n, self.src)),
                // A size that is not written as a number stays as it is written.
                Some(n) => return format!("{name}({})", self.source(n)),
            }
        }
        let mut inside: Vec<String> = ["max_length", "max_digits", "decimal_places"]
            .iter()
            .filter_map(|k| args.keyword(k))
            .map(|n| self.source(n))
            .collect();
        if name == "ArrayField" {
            let of = args.get(0, "base_field");
            inside.extend(of.and_then(|n| Some(self.django_type(n, &self.django_field(n)?))));
        }
        match inside.is_empty() {
            true => name.to_string(),
            false => format!("{name}({})", inside.join(", ")),
        }
    }

    /// The model a relation points at: `Customer`, `"shop.Customer"`, `"self"`.
    fn django_target(&self, value: &Value<'t>, own_table: &str) -> Option<Reference> {
        let written = match value.word() {
            Some((word, _)) => word,
            None => super::dotted(value.node()?, self.src)?,
        };
        let own = written == "self";
        let class = match written.strip_prefix("settings.") {
            Some(_) => written.as_str(),
            None => last(&written),
        };
        let table = match own {
            true => Some(own_table.to_string()),
            false => self.known.get(class).and_then(|k| k.table.clone()),
        };
        Some(Reference {
            by_type: table.is_none(),
            table: table.unwrap_or_else(|| class.to_string()),
            ..Reference::default()
        })
    }

    fn django_column(&self, name: &str, call: Node<'t>, kind: &str, own_table: &str) -> FieldRead {
        let names = Names::default();
        let args = self.args(call);
        let is = |keyword: &str| args.keyword(keyword).is_some_and(|n| is_true(n, self.src));
        let word = |keyword: &str| args.keyword(keyword).and_then(|n| self.value(n, &names).word());
        let target = args
            .get(0, "to")
            .and_then(|n| self.django_target(&self.value(n, &names), own_table));
        if kind == "ManyToManyField" {
            let written = |n: Node<'t>| {
                let value = self.value(n, &names);
                value.word().map_or_else(|| self.source(n), |(word, _)| word)
            };
            return FieldRead {
                many: target.map(|to| Many {
                    field: name.to_string(),
                    to,
                    class: args.get(0, "to").map(written).unwrap_or_default(),
                    through: args.keyword("through").map(written),
                    table: word("db_table").map(|w| w.0),
                    line: lines(call).0,
                }),
                ..FieldRead::default()
            };
        }
        let relation = matches!(kind, "ForeignKey" | "OneToOneField");
        let db_column = word("db_column");
        let column_name = match &db_column {
            Some((column, _)) => column.clone(),
            None if relation => format!("{name}_id"),
            None => name.to_string(),
        };
        let primary = is("primary_key");
        let nullable = args.keyword("null").map(|n| text(n, self.src));
        let default = args.keyword("db_default").map(|n| {
            let value = self.value(n, &names);
            value
                .word()
                .map_or_else(|| self.source(n), |(word, _)| sql_literal(&word))
        });
        let column = ColumnDef {
            file: String::new(),
            field: if column_name == name {
                String::new()
            } else {
                name.to_string()
            },
            name: column_name.clone(),
            data_type: self.django_type(call, kind),
            // Django's rule: `NOT NULL` unless `null=True`.
            nullable: match nullable {
                None | Some("False") => Some(false),
                Some("True") => Some(!primary),
                Some(_) => None,
            },
            default,
            generated: kind.ends_with("AutoField") || kind == "GeneratedField",
            certain: db_column.is_none_or(|(_, whole)| whole),
            line: lines(call).0,
            comment: word("db_comment").map(|w| w.0).unwrap_or_default(),
        };
        let own = || vec![column_name.clone()];
        let mut keys = Vec::new();
        if let Some(mut to) = target.filter(|_| relation) {
            let rule = args.get(1, "on_delete").map(|n| self.source(n)).unwrap_or_default();
            to.on_delete = on_delete(last(rule.split('(').next().unwrap_or("")));
            if to.on_delete == "do nothing" {
                to.on_delete = "no action".to_string();
            }
            to.columns.extend(word("to_field").map(|w| w.0));
            keys.push(foreign(own(), to));
        }
        if !primary && (is("unique") || kind == "OneToOneField") {
            keys.push(key(KeyKind::Unique, "", own()));
        } else if is("db_index") {
            keys.push(key(KeyKind::Index, "", own()));
        }
        FieldRead {
            column: Some(column),
            keys,
            primary,
            many: None,
        }
    }

    /// `models.Index(fields=[...])`, `models.UniqueConstraint(...)`,
    /// `models.CheckConstraint(...)`.
    fn django_key(&self, call: Node<'t>, fields: &HashMap<String, String>) -> Option<Key> {
        let names = Names::default();
        let full = self.callee(call)?;
        let kind = last(&full);
        let args = self.args(call);
        let of_index = full.starts_with("django.") || full.starts_with("pgvector.django.");
        let mut k = match kind {
            "UniqueConstraint" => key(KeyKind::Unique, "", Vec::new()),
            "CheckConstraint" => key(KeyKind::Check, "", Vec::new()),
            _ if kind.ends_with("Index") && of_index => key(KeyKind::Index, "", Vec::new()),
            _ => return None,
        };
        let named = args.keyword("fields").map(|n| self.value(n, &names));
        let mut ops = Vec::new();
        k.columns = match named {
            Some(list) => self.field_names(&list, fields),
            // `Index(Lower("title"), name="...")`, `OpClass(F("title"), name="...")`
            None => args
                .positional
                .iter()
                .map(|n| match self.op_class(*n, fields) {
                    Some((column, class)) => {
                        ops.push(class);
                        column
                    }
                    None => {
                        ops.push(String::new());
                        self.source(*n)
                    }
                })
                .collect(),
        };
        let classes = args.keyword("opclasses").map(|n| self.value(n, &names));
        if let Some(classes) = classes {
            ops = classes.items().iter().map(|v| v.plain().unwrap_or_default()).collect();
        }
        if ops.iter().any(|o| !o.is_empty()) {
            ops.resize(k.columns.len(), String::new());
            k.ops = ops;
        }
        let method = INDEX_METHODS
            .iter()
            .find(|(class, ..)| *class == kind)
            .filter(|_| of_index);
        if let Some((_, method, settings)) = method {
            k.method = method.to_string();
            let written = settings.iter().filter_map(|name| {
                let value = args.keyword(name)?;
                let value = match value.kind() {
                    "integer" => text(value, self.src),
                    "true" => "on",
                    "false" => "off",
                    _ => return None,
                };
                Some(format!("{name} = {value}"))
            });
            k.options = written.collect::<Vec<_>>().join(", ");
        }
        let condition = args.keyword("condition").or_else(|| args.keyword("check"));
        k.condition = condition.map(|n| self.source(n)).unwrap_or_default();
        k.name = args
            .keyword("name")
            .and_then(|n| self.value(n, &names).word())
            .map(|w| w.0)
            .unwrap_or_default();
        Some(k)
    }

    /// `OpClass(F("title"), name="gin_trgm_ops")` or `OpClass("title", ...)`: the
    /// column and its operator class. `None` for any other expression.
    fn op_class(&self, node: Node<'t>, fields: &HashMap<String, String>) -> Option<(String, String)> {
        let names = Names::default();
        let full = self.callee(node)?;
        if !full.starts_with("django.contrib.postgres.") || last(&full) != "OpClass" {
            return None;
        }
        let args = self.args(node);
        let class = args.get(1, "name").and_then(|n| self.value(n, &names).plain())?;
        let expression = args.get(0, "expression")?;
        let field = match self.value(expression, &names).plain() {
            Some(field) => field,
            None => {
                let full = self.callee(expression)?;
                let inner = self.args(expression);
                let first = inner.positional.first().copied().filter(|_| last(&full) == "F");
                first.and_then(|n| self.value(n, &names).plain())?
            }
        };
        let column = fields.get(&field).cloned().unwrap_or(field);
        Some((column, class))
    }

    fn field_names(&self, list: &Value<'t>, fields: &HashMap<String, String>) -> Vec<String> {
        let names = list.items().iter().filter_map(|v| v.word());
        names
            .map(|(name, _)| {
                // `-created_at`: newest first.
                let name = name.trim_start_matches('-').to_string();
                fields.get(&name).cloned().unwrap_or(name)
            })
            .collect()
    }

    /// `unique_together`: one list of names or a list of such lists.
    fn together(&self, value: &Value<'t>, kind: KeyKind, fields: &HashMap<String, String>) -> Vec<Key> {
        let lists: Vec<&Value<'t>> = match value.items().first() {
            Some(Value::List(_)) => value.items().iter().collect(),
            Some(_) => vec![value],
            None => Vec::new(),
        };
        lists
            .into_iter()
            .map(|list| key(kind, "", self.field_names(list, fields)))
            .filter(|k| !k.columns.is_empty())
            .collect()
    }

    /// The app of a file: the folder that holds `models.py`, `models/` or `migrations/`.
    fn django_app(&self) -> String {
        let mut folders: Vec<&str> = self.path.split('/').collect();
        folders.pop();
        if let Some(at) = folders.iter().rposition(|f| matches!(*f, "models" | "migrations")) {
            folders.truncate(at);
        }
        folders.last().map(|f| f.to_string()).unwrap_or_default()
    }

    fn django_table(&self, app: &str, model: &str) -> String {
        let model = model.to_lowercase();
        match app {
            "" => model,
            app => format!("{app}_{model}"),
        }
    }

    pub(super) fn django_model(&mut self, class: &Class<'t, 'a>) -> Option<Known> {
        let fields: Vec<(&str, Node, String)> = class
            .fields
            .iter()
            .filter_map(|f| {
                let call = f.value?;
                Some((f.name, call, self.django_field(call)?))
            })
            .collect();
        let of_django = |base: &str| {
            let full = self.full(base);
            let known = self.known.get(base).is_some_and(|k| k.family == Family::Django);
            known || MODEL_BASES.contains(&full.as_str()) || full.starts_with("django.contrib.auth.models.Abstract")
        };
        let names = Names::default();
        let meta = class
            .inner
            .iter()
            .filter_map(|n| self.class_of(*n, true))
            .find(|c| c.name == "Meta");
        let option = |name: &str| meta.as_ref().and_then(|m| m.value(name));
        if !class.bases.iter().any(|b| of_django(b)) && option("db_table").is_none() {
            // A class that extends one of another file is a model when it has
            // fields. `output_field = TextField()` is how an expression says
            // what it returns.
            let from_elsewhere = |b: &String| {
                let root = b.split('.').next().unwrap_or("");
                self.imports.contains_key(root) && !self.full(b).starts_with("django.")
            };
            let may_be = class.bases.is_empty() || class.bases.iter().any(from_elsewhere);
            if !may_be || fields.iter().all(|(name, ..)| *name == "output_field") {
                return None;
            }
        }
        let word = |name: &str| option(name).and_then(|n| self.value(n, &names).word());
        let is = |name: &str| option(name).is_some_and(|n| is_true(n, self.src));
        let parent = class
            .bases
            .iter()
            .filter_map(|b| Some((b, self.known.get(b.as_str())?)))
            .find(|(_, k)| k.table.is_some());
        let is_abstract = is("abstract") || class.bases.is_empty();
        let (name, whole) = match word("db_table") {
            Some((name, whole)) => (name, whole),
            None => {
                let app = word("app_label").map_or_else(|| self.django_app(), |w| w.0);
                (self.django_table(&app, class.name), false)
            }
        };
        if is("proxy") {
            return Some(Known {
                family: Family::Django,
                table: parent.and_then(|(_, k)| k.table.clone()),
                columns: HashMap::new(),
                has_key: true,
                names_tables: false,
            });
        }
        let includes = self.includes(class);
        let mut columns = Vec::new();
        let mut keys = Vec::new();
        let mut primary: Option<String> = None;
        let mut by_field = HashMap::new();
        let mut many = Vec::new();
        for (field, call, kind) in fields {
            let read = self.django_column(field, call, &kind, &name);
            many.extend(read.many);
            keys.extend(read.keys);
            let Some(column) = read.column else { continue };
            by_field.insert(field.to_string(), column.name.clone());
            if read.primary {
                primary = Some(column.name.clone());
            }
            columns.push(column);
        }
        let inherited_key = class.bases.iter().any(|b| {
            self.known
                .get(b.as_str())
                .is_some_and(|k| k.has_key && k.table.is_none())
        });
        let has_key = primary.is_some() || inherited_key;
        let mut unknown_base = false;
        if !is_abstract && !has_key {
            // The key Django adds itself: a link to the table of the parent
            // class, or a number.
            unknown_base = includes.iter().any(|b| !self.known.contains_key(b.as_str()));
            let mut column = ColumnDef {
                name: "id".to_string(),
                nullable: Some(false),
                generated: true,
                certain: !unknown_base,
                line: lines(class.node).0,
                ..ColumnDef::default()
            };
            if let Some((base, known)) = parent {
                column.name = format!("{}_ptr_id", base.to_lowercase());
                column.field = format!("{}_ptr", base.to_lowercase());
                column.data_type = "OneToOneField".to_string();
                column.generated = false;
                let to = Reference {
                    table: known.table.clone().unwrap_or_default(),
                    on_delete: "cascade".to_string(),
                    ..Reference::default()
                };
                keys.insert(0, foreign(vec![column.name.clone()], to));
            }
            primary = Some(column.name.clone());
            columns.insert(0, column);
        }
        // A base of another file may bring a key: then this one is no more than likely.
        let primary = primary.map(|column| key(KeyKind::Primary, "", vec![column]));
        let (likely, primary) = if unknown_base { (primary, None) } else { (None, primary) };
        keys.splice(0..0, primary);
        for (name, kind) in [("unique_together", KeyKind::Unique), ("index_together", KeyKind::Index)] {
            if let Some(value) = option(name).map(|n| self.value(n, &names)) {
                keys.extend(self.together(&value, kind, &by_field));
            }
        }
        for list in ["indexes", "constraints"] {
            let list = option(list).map(|n| self.value(n, &names));
            let calls = list.iter().flat_map(|l| l.items()).filter_map(|v| v.node());
            keys.extend(calls.filter_map(|n| self.django_key(n, &by_field)));
        }
        let known = Known {
            family: Family::Django,
            table: (!is_abstract).then(|| name.clone()),
            columns: by_field,
            has_key,
            names_tables: false,
        };
        let op = if is_abstract {
            if columns.is_empty() && includes.is_empty() {
                return Some(known);
            }
            SchemaOp::Mixin {
                type_name: class.name.to_string(),
                columns,
                keys,
                includes,
                relations: Vec::new(),
            }
        } else {
            let comment = word("db_table_comment").map(|w| w.0).unwrap_or_default();
            SchemaOp::CreateTable(TableDef {
                comment: with_many(comment, &name, &many),
                name: name.clone(),
                type_name: class.name.to_string(),
                columns,
                keys,
                includes,
                if_missing: false,
                relations: Vec::new(),
            })
        };
        self.add_model(class, is_abstract || whole, op);
        // Those of an abstract class are made for each class that extends it.
        for (op, written) in many.iter().filter_map(|m| m.made(class.name, &name)) {
            if !is_abstract {
                self.add_model(class, written, op);
            }
        }
        if let Some(key) = likely {
            self.add_model(class, false, SchemaOp::AddKey { table: name, key });
        }
        Some(known)
    }

    // -----------------------------------------------------------------------
    // Migrations
    // -----------------------------------------------------------------------

    /// The class of a Django migration, by its place among the classes of the file.
    pub(super) fn django_migration(&self) -> Option<usize> {
        self.classes.iter().position(|c| {
            let is_one = |b: &String| self.full(b) == "django.db.migrations.Migration";
            c.name == "Migration" && c.bases.iter().any(is_one)
        })
    }

    pub(super) fn migrate_django(&mut self, at: usize) {
        let names = Names::default();
        let app = self.django_app();
        let file = self.path.rsplit('/').next().unwrap_or(self.path);
        let step = file.strip_suffix(".py").unwrap_or(file);
        let class = self.classes.swap_remove(at);
        self.sites.step = format!("{app}.{step}");
        if let Some(list) = class.value("dependencies").map(|n| self.value(n, &names)) {
            let before = list.items().iter().filter_map(|d| match d.items() {
                [app, step] => Some(format!("{}.{}", app.plain()?, step.plain()?)),
                _ => None,
            });
            self.sites.after = before.collect();
        }
        // A squashed migration stands next to the ones it replaces until those
        // are deleted: its tables must not be made twice.
        let replaces = class.value("replaces").is_some();
        let mut models = HashMap::new();
        if let Some(operations) = class.value("operations") {
            let operations = self.value(operations, &names);
            self.django_operations(&operations, &app, replaces, &mut models, 0);
        }
        if self.sites.is_empty() {
            self.sites
                .add(lines(class.node), SchemaSource::Migration, true, SchemaOp::default());
        }
        // The steps this one stands for, after its own name: whoever runs the
        // migrations leaves out the files of these.
        let list = class.value("replaces").map(|n| self.value(n, &names));
        let own = self.sites.step.clone();
        for replaced in list.iter().flat_map(|l| l.items()) {
            if let [app, step] = replaced.items() {
                if let Some((app, step)) = app.plain().zip(step.plain()) {
                    self.sites.step = format!("{app}.{step}");
                    self.sites
                        .add(lines(class.node), SchemaSource::Migration, true, SchemaOp::default());
                }
            }
        }
        self.sites.step = own;
    }

    fn django_operations(
        &mut self,
        list: &Value<'t>,
        app: &str,
        replaces: bool,
        models: &mut HashMap<String, Model>,
        depth: usize,
    ) {
        if list.items().is_empty() && list.node().is_some() {
            let at = list.node().map_or((1, 1), lines);
            let op = unread("", "the operations of the migration are put together when it runs");
            self.sites.add(at, SchemaSource::Migration, false, op);
        }
        for operation in list.items().iter().filter_map(|v| v.node()) {
            let name = self.callee(operation).map(|full| last(&full).to_string());
            let Some(name) = name else {
                let op = unread("", "an operation this file does not spell out");
                self.sites.add(lines(operation), SchemaSource::Migration, false, op);
                continue;
            };
            if name == "SeparateDatabaseAndState" {
                let args = self.args(operation);
                if let Some(inner) = args.get(0, "database_operations").filter(|_| depth < 4) {
                    let inner = self.value(inner, &Names::default());
                    self.django_operations(&inner, app, replaces, models, depth + 1);
                }
                continue;
            }
            self.django_operation(operation, &name, app, replaces, models);
        }
    }

    fn django_operation(
        &mut self,
        call: Node<'t>,
        operation: &str,
        app: &str,
        replaces: bool,
        models: &mut HashMap<String, Model>,
    ) {
        let names = Names::default();
        let args = self.args(call);
        let word = |at: usize, name: &str| args.get(at, name).and_then(|n| self.value(n, &names).plain());
        let mut found: Vec<(SchemaOp, bool)> = Vec::new();
        match operation {
            "RunPython" | "AlterModelOptions" | "AlterModelManagers" | "ValidateConstraint" => return,
            _ if operation.ends_with("Extension") => {
                let extension = self.django_extension(call, operation);
                let op = extension.map(|name| SchemaOp::CreateExtension {
                    name,
                    schema: String::new(),
                });
                found.extend(op.map(|op| (op, true)));
            }
            _ if operation.ends_with("Collation") => return,
            "RunSQL" => {
                let Some(sql) = args.get(0, "sql") else { return };
                self.django_sql(&self.value(sql, &names), 0);
                return;
            }
            "CreateModel" => {
                let Some(name) = word(0, "name") else { return };
                found.extend(self.create_model(call, &name, app, replaces, models));
            }
            _ => {
                // Every other operation names a model of the app.
                let keyword = match operation {
                    "DeleteModel"
                    | "AlterModelTable"
                    | "AlterUniqueTogether"
                    | "AlterIndexTogether"
                    | "AlterOrderWithRespectTo"
                    | "AlterModelTableComment" => "name",
                    "RenameModel" => "old_name",
                    _ => "model_name",
                };
                let model = word(0, keyword).map(|m| m.to_lowercase());
                let Some(model) = model else {
                    found.push((unread("", format!("the operation {operation}")), false));
                    return self.add_migration(call, found);
                };
                let guess = || (self.django_table(app, &model), false);
                // What the table is called at this point, as far as this file says.
                let (own, known) = match models.get(&model) {
                    Some(Model { table: None, .. }) => return,
                    Some(Model { table: Some(t), .. }) => t.clone(),
                    None => guess(),
                };
                // The name made from that of a model leads to its table, whatever
                // another migration calls it, and to the fields it has there.
                let (table, certain) = match models.get(&model) {
                    Some(model) if !model.elsewhere => (own.clone(), known),
                    _ => guess(),
                };
                let no_columns = HashMap::new();
                let columns = models.get(&model).map_or(&no_columns, |m| &m.columns);
                let column = |field: &str| columns.get(field).cloned().unwrap_or_else(|| field.to_string());
                let in_file = |field: &str| certain && columns.contains_key(field);
                match operation {
                    "AddField" | "AlterField" => {
                        let field = word(1, "name").zip(args.get(2, "field"));
                        let field = field.and_then(|(n, f)| Some((n, f, self.value(f, &names).node()?)));
                        let kind = field.as_ref().and_then(|(_, _, f)| self.field_kind(*f));
                        let (Some((name, _, node)), Some(kind)) = (field, kind) else {
                            let op = unread(&table, format!("{operation} of a field this file does not spell out"));
                            found.push((op, false));
                            return self.add_migration(call, found);
                        };
                        let read = self.django_column(&name, node, &kind, &own);
                        if let Some(many) = read.many {
                            if operation == "AddField" {
                                let comment = SchemaOp::Comment {
                                    text: with_many(String::new(), &own, std::slice::from_ref(&many)),
                                    table: table.clone(),
                                    column: String::new(),
                                };
                                found.push((comment, certain));
                                found.extend(many.made(&model, &own));
                                known_model(models, &model, (own, known)).many.push(many);
                            }
                            return self.add_migration(call, found);
                        }
                        let Some(column) = read.column else { return };
                        let field = (name, column.name.clone());
                        let column_table = table.clone();
                        if operation == "AddField" {
                            let added = SchemaOp::AddColumn {
                                table: table.clone(),
                                column,
                            };
                            found.push((added, certain));
                            for key in read.keys {
                                let table = table.clone();
                                found.push((SchemaOp::AddKey { table, key }, certain));
                            }
                        } else {
                            let changed = SchemaOp::ChangeColumn {
                                table,
                                column: column.name,
                                data_type: Some(column.data_type),
                                nullable: column.nullable,
                                default: column.default,
                            };
                            found.push((changed, certain));
                            // The field stands here as a whole: what is unique may
                            // have been before.
                            for key in read.keys.into_iter().filter(|k| k.kind != KeyKind::Foreign) {
                                let table = column_table.clone();
                                found.push((SchemaOp::AddKey { table, key }, certain));
                            }
                        }
                        if let Some(model) = models.get_mut(&model) {
                            model.columns.insert(field.0, field.1);
                        }
                    }
                    "RemoveField" => {
                        if let Some(name) = word(1, "name") {
                            let (column, sure) = (column(&name), in_file(&name));
                            match models.get_mut(&model).and_then(|m| m.take_many(&name)) {
                                Some(many) if many.through.is_some() => {}
                                Some(many) => {
                                    let table = many.between(&own);
                                    found.push((SchemaOp::DropTable { table }, false));
                                }
                                None => found.push((SchemaOp::DropColumn { table, column }, sure)),
                            }
                        }
                    }
                    "RenameField" => {
                        if let Some((old, new)) = word(1, "old_name").zip(word(2, "new_name")) {
                            let before = column(&old);
                            // The column of a relation ends in `_id`, and a written one stays.
                            let to = match before == old || before == format!("{old}_id") {
                                true => before.replacen(&old, &new, 1),
                                false => before.clone(),
                            };
                            let sure = in_file(&old);
                            let between = models.get_mut(&model).and_then(|known| {
                                let many = known.many.iter_mut().find(|m| m.field == old)?;
                                let before = many.between(&own);
                                many.field.clone_from(&new);
                                Some(renamed(before, many.between(&own)))
                            });
                            if let Some(between) = between {
                                found.extend(between);
                                return self.add_migration(call, found);
                            }
                            if let Some(model) = models.get_mut(&model) {
                                model.columns.remove(&old);
                                model.columns.insert(new.clone(), to.clone());
                            }
                            // A column that keeps its name is behind another field now.
                            let (column, to) = if before == to { (old, new) } else { (before, to) };
                            found.push((SchemaOp::RenameColumn { table, column, to }, sure));
                        }
                    }
                    "DeleteModel" => found.push((SchemaOp::DropTable { table }, certain)),
                    "RenameModel" => {
                        let Some(new) = word(1, "new_name") else { return };
                        let to = self.django_table(app, &new);
                        // A later operation of this file calls it by its new name.
                        known_model(models, &model, (own.clone(), known)).table = Some((to.clone(), false));
                        if let Some(known) = models.remove(&model) {
                            found.extend(known.renamed_between(&own, &to));
                            models.insert(new.to_lowercase(), known);
                        }
                        found.insert(0, (SchemaOp::RenameTable { table, to }, false));
                    }
                    "AlterModelTable" => {
                        let written = word(1, "table");
                        let whole = written.is_some();
                        let to = written.unwrap_or_else(|| self.django_table(app, &model));
                        // The model leads to its table, whatever it was called.
                        let known = known_model(models, &model, (own.clone(), known));
                        known.table = Some((to.clone(), whole));
                        let between = known.renamed_between(&own, &to);
                        found.push((SchemaOp::RenameTable { table, to }, whole));
                        found.extend(between);
                    }
                    "AlterModelTableComment" => {
                        let text = word(1, "table_comment").unwrap_or_default();
                        let column = String::new();
                        found.push((SchemaOp::Comment { table, column, text }, certain));
                    }
                    "AlterUniqueTogether" | "AlterIndexTogether" => {
                        let (name, kind) = match operation {
                            "AlterUniqueTogether" => ("unique_together", KeyKind::Unique),
                            _ => ("index_together", KeyKind::Index),
                        };
                        if models.get(&model).is_none_or(|m| m.together) {
                            let why = format!("{name} is set anew: what it was before is not taken away");
                            found.push((unread(&table, why), false));
                        }
                        if let Some(value) = args.get(1, name).map(|n| self.value(n, &names)) {
                            for key in self.together(&value, kind, columns) {
                                let table = table.clone();
                                found.push((SchemaOp::AddKey { table, key }, certain));
                            }
                        }
                        if let Some(known) = models.get_mut(&model) {
                            known.together = true;
                        }
                    }
                    "AddIndex" | "AddIndexConcurrently" | "AddConstraint" | "AddConstraintNotValid" => {
                        let written = args.positional.get(1).copied();
                        let keyword = args.keyword("index").or_else(|| args.keyword("constraint"));
                        let key = written.or(keyword).and_then(|n| self.django_key(n, columns));
                        found.push(match key {
                            Some(key) => (SchemaOp::AddKey { table, key }, certain),
                            None => (unread(&table, format!("the operation {operation}")), false),
                        });
                    }
                    "RemoveIndex" | "RemoveIndexConcurrently" | "RemoveConstraint" => {
                        if let Some(name) = word(1, "name") {
                            found.push((SchemaOp::DropKey { table, name }, certain));
                        }
                    }
                    "AlterOrderWithRespectTo" => {
                        let column = ColumnDef {
                            name: "_order".to_string(),
                            data_type: "OrderWrt".to_string(),
                            nullable: Some(false),
                            certain: true,
                            line: lines(call).0,
                            ..ColumnDef::default()
                        };
                        found.push(match word(1, "order_with_respect_to") {
                            Some(_) => (SchemaOp::AddColumn { table, column }, certain),
                            None => (
                                SchemaOp::DropColumn {
                                    table,
                                    column: column.name,
                                },
                                certain,
                            ),
                        });
                    }
                    _ => found.push((unread("", format!("the operation {operation}")), false)),
                }
            }
        }
        self.add_migration(call, found);
    }

    /// The extension an operation of `django.contrib.postgres.operations` or of
    /// pgvector installs: `CreateExtension("vector")`, `TrigramExtension()`.
    /// `None` for one of another package, and for a name that is not written.
    fn django_extension(&self, call: Node<'t>, operation: &str) -> Option<String> {
        let full = self.callee(call)?;
        if !full.starts_with("django.contrib.postgres.") && !full.starts_with("pgvector.django.") {
            return None;
        }
        if operation == "CreateExtension" {
            let name = self.args(call).get(0, "name")?;
            let name = self.value(name, &Names::default()).plain();
            return name.filter(|n| !n.is_empty() && !n.contains(char::is_whitespace));
        }
        let known = EXTENSIONS.iter().find(|(class, _)| *class == operation);
        known.map(|(_, name)| name.to_string())
    }

    fn add_migration(&mut self, call: Node<'t>, found: Vec<(SchemaOp, bool)>) {
        for (op, certain) in found {
            self.sites.add(lines(call), SchemaSource::Migration, certain, op);
        }
    }

    /// The class of a field in a migration. Those of other packages are fields too there.
    fn field_kind(&self, node: Node) -> Option<String> {
        self.django_field(node).or_else(|| {
            let full = self.callee(node)?;
            Some(last(&full).to_string())
        })
    }

    fn create_model(
        &self,
        call: Node<'t>,
        name: &str,
        app: &str,
        replaces: bool,
        models: &mut HashMap<String, Model>,
    ) -> Vec<(SchemaOp, bool)> {
        let names = Names::default();
        let args = self.args(call);
        let options = args.get(2, "options").filter(|o| o.kind() == "dictionary");
        let option = |key: &str| options.and_then(|o| self.entry(o, key));
        let is = |key: &str| option(key).is_some_and(|n| is_true(n, self.src));
        let no = |key: &str| option(key).is_some_and(|n| text(n, self.src) == "False");
        let written = option("db_table").and_then(|n| self.value(n, &names).word());
        let (table, certain) = written.unwrap_or_else(|| (self.django_table(app, name), false));
        let mut model = Model {
            table: Some((table.clone(), certain)),
            columns: HashMap::new(),
            together: option("unique_together").or(option("index_together")).is_some(),
            many: Vec::new(),
            elsewhere: false,
        };
        if is("proxy") || is("abstract") {
            model.table = None;
            models.insert(name.to_lowercase(), model);
            return Vec::new();
        }
        let mut columns = Vec::new();
        let mut keys = Vec::new();
        let mut more = Vec::new();
        let fields = args.get(1, "fields").map(|n| self.value(n, &names));
        for pair in fields.iter().flat_map(|f| f.items()) {
            let read = match pair.items() {
                [field, value] => field.plain().zip(value.node()),
                _ => None,
            };
            let read = read.and_then(|(field, node)| Some((field, node, self.field_kind(node)?)));
            let Some((field, node, kind)) = read else {
                more.push("a field this file does not spell out");
                continue;
            };
            let read = self.django_column(&field, node, &kind, &table);
            model.many.extend(read.many);
            let Some(column) = read.column else { continue };
            if read.primary {
                keys.push(key(KeyKind::Primary, "", vec![column.name.clone()]));
            }
            keys.extend(read.keys);
            model.columns.insert(field, column.name.clone());
            columns.push(column);
        }
        if let Some(value) = option("unique_together").map(|n| self.value(n, &names)) {
            keys.extend(self.together(&value, KeyKind::Unique, &model.columns));
        }
        for list in ["indexes", "constraints"] {
            let list = option(list).map(|n| self.value(n, &names));
            let calls = list.iter().flat_map(|l| l.items()).filter_map(|v| v.node());
            keys.extend(calls.filter_map(|n| self.django_key(n, &model.columns)));
        }
        let comment = option("db_table_comment").and_then(|n| self.value(n, &names).plain());
        if no("managed") {
            more.push("Django does not make this table: somebody else does");
        }
        let more = more.into_iter().map(|why| (unread(&table, why.to_string()), false));
        let more: Vec<(SchemaOp, bool)> = more.collect();
        let between: Vec<(SchemaOp, bool)> = model.many.iter().filter_map(|m| m.made(name, &table)).collect();
        let table = TableDef {
            comment: with_many(comment.unwrap_or_default(), &table, &model.many),
            name: table,
            type_name: name.to_string(),
            columns,
            keys,
            includes: Vec::new(),
            if_missing: replaces,
            relations: Vec::new(),
        };
        models.insert(name.to_lowercase(), model);
        let mut found = vec![(SchemaOp::CreateTable(table), certain)];
        found.extend(more);
        found.extend(between);
        found
    }

    /// `RunSQL`: one text, or a list of texts and of `(text, values)`.
    fn django_sql(&mut self, sql: &Value<'t>, depth: usize) {
        match sql {
            Value::Text(pieces, at) => {
                self.sites.add_sql(pieces, *at, true);
            }
            Value::List(items) if depth < 2 => {
                // `("UPDATE ...", [values])` is one statement.
                let pair = matches!(items.as_slice(), [Value::Text(..), Value::List(_) | Value::Node(_)]);
                let count = if pair { 1 } else { items.len() };
                for item in items.iter().take(count) {
                    self.django_sql(item, depth + 1);
                }
            }
            Value::Node(node) if !text(*node, self.src).ends_with("noop") => {
                let op = unread("", "SQL this file does not spell out");
                self.sites.add(lines(*node), SchemaSource::Migration, false, op);
            }
            _ => {}
        }
    }
}

/// A many-to-many field has a table of its own between the two. It is named in
/// the comment of the table the field is in.
fn with_many(comment: String, table: &str, many: &[Many]) -> String {
    let links = many.iter().map(|m| {
        let between = m.between(table);
        format!("many to many: {} -> {} (table {between})", m.field, m.to.table)
    });
    let own = (!comment.is_empty()).then_some(comment);
    own.into_iter().chain(links).collect::<Vec<_>>().join("; ")
}
