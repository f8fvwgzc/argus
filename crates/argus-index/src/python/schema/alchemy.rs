//! SQLAlchemy and SQLModel: declarative classes, `Table(...)` and `Index(...)`.
//! The columns and constraints of an Alembic migration are written the same way.

use super::values::{Names, Value};
use super::{is_true, last, lines, text, Class, Family, Field, Known, Place, Reader};
use crate::sites::{foreign, key, on_delete, snake_case, sql_literal, unread, without_unknown_schema};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

/// Packages whose names are SQLAlchemy's.
const PACKAGES: &[&str] = &["sqlalchemy", "sqlmodel", "flask_sqlalchemy"];

/// A column as one call writes it.
#[derive(Default)]
pub(super) struct ColumnRead {
    pub(super) column: ColumnDef,
    /// What stands behind it, without the primary key.
    pub(super) keys: Vec<Key>,
    pub(super) primary: bool,
    /// `nullable=` is written.
    said_nullable: bool,
    /// Nothing says that the database should not count an integer key up.
    counts: bool,
}

/// The columns and constraints of a table.
#[derive(Default)]
pub(super) struct Parts {
    columns: Vec<ColumnRead>,
    keys: Vec<Key>,
    /// False when there may be more than what was read.
    pub(super) complete: bool,
}

impl Parts {
    /// Puts the primary key together and settles what it says about its columns.
    pub(super) fn settle(self) -> (Vec<ColumnDef>, Vec<Key>) {
        let mut keys = Vec::new();
        let inline: Vec<String> = self
            .columns
            .iter()
            .filter(|c| c.primary)
            .map(|c| c.column.name.clone())
            .collect();
        if !inline.is_empty() {
            keys.push(key(KeyKind::Primary, "", inline));
        }
        let constraint = self.keys.iter().find(|k| k.kind == KeyKind::Primary);
        let primary: Vec<String> = constraint
            .or(keys.first())
            .map(|k| k.columns.clone())
            .unwrap_or_default();
        if constraint.is_some() {
            keys.clear();
        }
        let mut columns = Vec::new();
        for mut read in self.columns {
            if primary.contains(&read.column.name) {
                if !read.said_nullable || constraint.is_some() {
                    read.column.nullable = Some(false);
                }
                let points_away = read.keys.iter().any(|k| k.kind == KeyKind::Foreign);
                let counted = ["Integer", "BigInteger", "SmallInteger", "INTEGER", "BIGINT", "int"];
                let is_integer = counted.contains(&read.column.data_type.as_str());
                if primary.len() == 1 && read.counts && is_integer && !points_away {
                    read.column.generated = true;
                }
            }
            keys.append(&mut read.keys);
            columns.push(read.column);
        }
        keys.extend(self.keys);
        (columns, keys)
    }
}

impl<'t, 'a> Reader<'t, 'a> {
    /// The last segment of a name that comes from SQLAlchemy.
    fn alchemy_name(&self, node: Node) -> Option<String> {
        let full = self.full_name(node)?;
        let package = full.split('.').next().unwrap_or("");
        let from_alchemy = PACKAGES.contains(&package) || package.starts_with("sqlalchemy_");
        from_alchemy.then(|| last(&full).to_string())
    }

    /// The last segment of what a call calls, when that comes from SQLAlchemy.
    pub(super) fn alchemy_callee(&self, node: Node) -> Option<String> {
        if node.kind() != "call" {
            return None;
        }
        self.alchemy_name(node.child_by_field_name("function")?)
    }

    /// The positional arguments of a call, `*items` taken apart. False when
    /// some of them are not known.
    pub(super) fn positional(&self, call: Node<'t>, names: &Names<'t>) -> (Vec<Value<'t>>, bool) {
        let mut found = Vec::new();
        let mut complete = true;
        let list = call
            .child_by_field_name("arguments")
            .filter(|l| l.kind() == "argument_list");
        let Some(list) = list else { return (found, false) };
        let mut c = list.walk();
        for n in list.named_children(&mut c) {
            match n.kind() {
                "comment" | "keyword_argument" | "dictionary_splat" => {}
                "list_splat" => match n.named_child(0).map(|inner| self.value(inner, names)) {
                    Some(Value::List(items)) => found.extend(items.iter().cloned()),
                    _ => complete = false,
                },
                _ => found.push(self.value(n, names)),
            }
        }
        (found, complete)
    }

    fn flag(&self, node: Node<'t>, names: &Names<'t>) -> Option<bool> {
        let value = self.value(node, names).node()?;
        match text(value, self.src) {
            "True" => Some(true),
            "False" => Some(false),
            _ => None,
        }
    }

    /// `Column(...)`, `mapped_column(...)` or `sa.Column(...)`. In a class the
    /// column has the name of its `field` unless a string comes first; elsewhere
    /// the name always comes first.
    pub(super) fn column(&self, call: Node<'t>, names: &Names<'t>, field: Option<&str>) -> ColumnRead {
        let mut read = ColumnRead {
            column: ColumnDef {
                name: field.unwrap_or("").to_string(),
                certain: true,
                line: lines(call).0,
                ..ColumnDef::default()
            },
            counts: true,
            ..ColumnRead::default()
        };
        self.column_into(&mut read, call, names, field);
        if !read.said_nullable && read.column.nullable.is_none() {
            read.column.nullable = Some(!read.primary);
        }
        read
    }

    fn column_into(&self, read: &mut ColumnRead, call: Node<'t>, names: &Names<'t>, field: Option<&str>) {
        let (positional, complete) = self.positional(call, names);
        let args = self.args(call);
        read.column.certain &= complete;
        let mut name = args.keyword("name").map(|n| self.value(n, names));
        let mut parts = positional.into_iter();
        if name.is_none() {
            let rest = parts.as_slice();
            if rest.first().is_some_and(|v| field.is_none() || v.word().is_some()) {
                name = parts.next();
            }
        }
        if let Some(name) = name {
            let word = name.word();
            read.column.certain &= word.as_ref().is_some_and(|(_, whole)| *whole);
            read.column.name = word.map(|(word, _)| word).unwrap_or_default();
        }
        for part in parts.filter_map(|p| p.node()) {
            self.column_part(read, part, names);
        }
        let mut unique = false;
        let mut indexed = false;
        for (keyword, value) in &args.keyword {
            match *keyword {
                "type_" | "sa_type" => self.column_part(read, *value, names),
                "nullable" => {
                    read.column.nullable = self.flag(*value, names);
                    read.said_nullable = true;
                }
                "primary_key" => read.primary = is_true(*value, self.src),
                "unique" => unique = is_true(*value, self.src),
                "index" => indexed = is_true(*value, self.src),
                "autoincrement" => match self.flag(*value, names) {
                    Some(true) => read.column.generated = true,
                    _ => read.counts &= text(*value, self.src).contains("auto"),
                },
                "server_default" => {
                    read.counts = false;
                    if self.alchemy_callee(*value).as_deref() == Some("Identity") {
                        self.generated(read);
                    } else {
                        read.column.default = self.server_default(*value, names);
                    }
                }
                "default" | "default_factory" | "insert_default" => read.counts = false,
                "comment" => {
                    read.column.comment = self.value(*value, names).word().map(|w| w.0).unwrap_or_default();
                }
                _ => {}
            }
        }
        let column = || vec![read.column.name.clone()];
        let more = match (unique, indexed) {
            (true, _) => Some(key(KeyKind::Unique, "", column())),
            (_, true) => Some(key(KeyKind::Index, "", column())),
            _ => None,
        };
        read.keys.extend(more);
        // What stood behind the column before its name was read.
        for k in &mut read.keys {
            if k.kind != KeyKind::Check {
                k.columns = vec![read.column.name.clone()];
            }
        }
    }

    fn generated(&self, read: &mut ColumnRead) {
        read.column.generated = true;
        read.counts = false;
    }

    /// A type, a foreign key or a rule written inside `Column(...)`.
    fn column_part(&self, read: &mut ColumnRead, part: Node<'t>, names: &Names<'t>) {
        if part.kind() == "none" {
            return;
        }
        match self.alchemy_callee(part).as_deref() {
            Some("ForeignKey") => {
                let args = self.args(part);
                let Some(target) = args.get(0, "column").map(|n| self.value(n, names)) else {
                    return;
                };
                let Some((mut to, whole)) = self.reference(&target) else {
                    return;
                };
                read.column.certain &= whole;
                let rule = args.keyword("ondelete").and_then(|n| self.value(n, names).plain());
                to.on_delete = rule.map(|r| on_delete(&r)).unwrap_or_default();
                let mut k = foreign(vec![read.column.name.clone()], to);
                k.name = self.name_of(&args.keyword("name").map(|n| self.value(n, names)));
                read.keys.push(k);
            }
            Some("Identity") => {
                self.generated(read);
                if !read.said_nullable {
                    read.column.nullable = Some(false);
                }
            }
            Some("Computed" | "Sequence" | "FetchedValue") => self.generated(read),
            Some("CheckConstraint") => read.keys.extend(self.constraint(part, names, &HashMap::new())),
            _ if read.column.data_type.is_empty() => read.column.data_type = self.type_text(part),
            _ => {}
        }
    }

    /// A type of pgvector as PostgreSQL names it: `Vector(1536)` gives
    /// `vector(1536)`, `HALFVEC(dim=3)` `halfvec(3)`, `SPARSEVEC` `sparsevec` and
    /// `BIT(8)` `bit(8)`. `None` for any other type, and for a size that is not
    /// written as a number.
    fn vector_type(&self, part: Node<'t>) -> Option<String> {
        let called = part.kind() == "call";
        let callee = match called {
            true => part.child_by_field_name("function")?,
            false => part,
        };
        let full = self.full_name(callee)?;
        if !full.starts_with("pgvector.") {
            return None;
        }
        let name = match last(&full) {
            "Vector" | "VECTOR" => "vector",
            "HALFVEC" => "halfvec",
            "SPARSEVEC" => "sparsevec",
            "BIT" => "bit",
            _ => return None,
        };
        let args = self.args(part);
        let size = match called {
            true => args.get(0, "dim").or_else(|| args.keyword("length")),
            false => None,
        };
        match size {
            None => Some(name.to_string()),
            Some(size) if size.kind() == "integer" => Some(format!("{name}({})", text(size, self.src))),
            Some(size) if size.kind() == "none" => Some(name.to_string()),
            Some(_) => None,
        }
    }

    /// `"users.id"`, `User.id` or `users.c.id` as a reference, and whether all
    /// of it is known.
    fn reference(&self, target: &Value<'t>) -> Option<(Reference, bool)> {
        if let Some((word, whole)) = target.word() {
            let (table, column) = match word.rsplit_once('.') {
                Some((table, column)) => (table, vec![column.to_string()]),
                None => (word.as_str(), Vec::new()),
            };
            let to = Reference {
                table: without_unknown_schema(table),
                columns: column,
                ..Reference::default()
            };
            return Some((to, whole));
        }
        let written = super::dotted(target.node()?, self.src)?;
        let (class, column) = written.rsplit_once('.')?;
        let class = class.trim_end_matches(".c").trim_end_matches(".columns");
        let class = class.trim_end_matches(".__table__");
        let known = self.known.get(class);
        let column = known
            .and_then(|k| k.columns.get(column))
            .map_or(column, String::as_str)
            .to_string();
        let table = known.and_then(|k| k.table.clone());
        Some((
            Reference {
                by_type: table.is_none(),
                table: table.unwrap_or_else(|| last(class).to_string()),
                columns: vec![column],
                on_delete: String::new(),
            },
            true,
        ))
    }

    /// The type as it is written, without the modules in front of it and
    /// without empty parentheses: `String(255)`, `ARRAY(Text)`. A type of
    /// pgvector is the one PostgreSQL has: `vector(1536)`.
    pub(super) fn type_text(&self, node: Node<'t>) -> String {
        if let Some(vector) = self.vector_type(node) {
            return vector;
        }
        let mut cuts: Vec<(usize, usize)> = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            if n.kind() == "attribute" {
                let name = n.child_by_field_name("attribute");
                if let Some(name) = name.filter(|_| self.alchemy_name(n).is_some()) {
                    cuts.push((n.start_byte(), name.start_byte()));
                    continue;
                }
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
        cuts.sort_unstable();
        let mut written: Vec<u8> = Vec::new();
        let mut at = node.start_byte();
        for (from, to) in cuts {
            written.extend_from_slice(&self.src[at..from.max(at)]);
            at = to.max(at);
        }
        written.extend_from_slice(&self.src[at..node.end_byte()]);
        let written = String::from_utf8_lossy(&written).replace("()", "");
        written.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The default the database sets, as SQL where that is written. `None` for `None`.
    pub(super) fn server_default(&self, node: Node<'t>, names: &Names<'t>) -> Option<String> {
        let value = self.value(node, names);
        if let Some((word, _)) = value.word() {
            // `"0"` is a text the database stores, `text("now()")` is SQL.
            let quoted = matches!(node.kind(), "string" | "concatenated_string");
            return Some(if quoted { sql_literal(&word) } else { word });
        }
        let node = value.node()?;
        if node.kind() == "none" {
            return None;
        }
        let written = super::dotted(node.child_by_field_name("function").unwrap_or(node), self.src).unwrap_or_default();
        let name = last(&written);
        if node.kind() == "call" && matches!(name, "true" | "false" | "null") {
            return Some(name.to_string());
        }
        let source = self.source(node);
        let is_function = written.starts_with("func.") || written.contains(".func.");
        Some(match source.find("func.").filter(|_| is_function) {
            Some(at) => source[at + "func.".len()..].to_string(),
            None => source,
        })
    }

    fn name_of(&self, value: &Option<Value<'t>>) -> String {
        value.as_ref().and_then(|v| v.word()).map(|w| w.0).unwrap_or_default()
    }

    /// One column of a key: a name, a field of the class, or an expression.
    pub(super) fn key_column(&self, value: &Value<'t>, fields: &HashMap<String, String>) -> String {
        if let Some((word, _)) = value.word() {
            return word;
        }
        let Some(node) = value.node() else { return String::new() };
        if let Some(written) = super::dotted(node, self.src) {
            let name = last(&written);
            let class = written.split('.').next().unwrap_or("");
            let known = fields.get(name).or_else(|| self.known.get(class)?.columns.get(name));
            return known.cloned().unwrap_or_else(|| name.to_string());
        }
        // `Order.created_at.desc()`
        let method = node
            .child_by_field_name("function")
            .filter(|f| f.kind() == "attribute")
            .and_then(|f| Some((f.child_by_field_name("object")?, f.child_by_field_name("attribute")?)));
        if let Some((object, name)) = method {
            let inner = || self.key_column(&Value::Node(object), fields);
            match text(name, self.src) {
                "desc" | "asc" => return inner(),
                _ => {}
            }
        }
        self.source(node).replace("sa.func.", "").replace("func.", "")
    }

    /// `UniqueConstraint(...)`, `ForeignKeyConstraint(...)`, `Index(...)` and
    /// their like. `fields` maps the fields of the class around it to columns.
    pub(super) fn constraint(
        &self,
        call: Node<'t>,
        names: &Names<'t>,
        fields: &HashMap<String, String>,
    ) -> Option<Key> {
        let kind = self.alchemy_callee(call)?;
        let (positional, _) = self.positional(call, names);
        let args = self.args(call);
        let columns =
            |values: &[Value<'t>]| -> Vec<String> { values.iter().map(|v| self.key_column(v, fields)).collect() };
        let mut k = match kind.as_str() {
            "PrimaryKeyConstraint" => key(KeyKind::Primary, "", columns(&positional)),
            "UniqueConstraint" => key(KeyKind::Unique, "", columns(&positional)),
            "ForeignKeyConstraint" => {
                let list = |at: usize, name: &str| {
                    let keyword = args.keyword(name).map(|n| self.value(n, names));
                    keyword.or_else(|| positional.get(at).cloned())
                };
                let from = list(0, "columns")?;
                let targets: Vec<Reference> = list(1, "refcolumns")?
                    .items()
                    .iter()
                    .filter_map(|v| self.reference(v).map(|(to, _)| to))
                    .collect();
                let rule = args.keyword("ondelete").and_then(|n| self.value(n, names).plain());
                let to = Reference {
                    table: targets.first()?.table.clone(),
                    by_type: targets.first()?.by_type,
                    columns: targets.iter().flat_map(|t| t.columns.clone()).collect(),
                    on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
                };
                foreign(columns(from.items()), to)
            }
            "CheckConstraint" => {
                let check = args.get(0, "sqltext").map(|n| self.value(n, names))?;
                let mut k = key(KeyKind::Check, "", Vec::new());
                k.condition = match check.word() {
                    Some((word, _)) => word,
                    None => check.node().map(|n| self.source(n)).unwrap_or_default(),
                };
                k
            }
            "Index" => {
                let unique = args.keyword("unique").and_then(|n| self.flag(n, names)) == Some(true);
                let kind = if unique { KeyKind::Unique } else { KeyKind::Index };
                let mut k = key(kind, "", columns(positional.get(1..).unwrap_or(&[])));
                k.name = self.name_of(&positional.first().cloned());
                k.condition = self.partial(&args.keyword, names);
                self.index_details(&mut k, &args.keyword, names, fields);
                return Some(k);
            }
            _ => return None,
        };
        k.name = self.name_of(&args.keyword("name").map(|n| self.value(n, names)));
        Some(k)
    }

    /// The condition of a partial index (`postgresql_where=text("...")`).
    pub(super) fn partial(&self, keywords: &[(&str, Node<'t>)], names: &Names<'t>) -> String {
        let condition = keywords.iter().find(|(k, _)| k.ends_with("_where"));
        let Some((_, node)) = condition else {
            return String::new();
        };
        let value = self.value(*node, names);
        let written = value.word().map(|w| w.0);
        written.unwrap_or_else(|| {
            value
                .node()
                .filter(|n| n.kind() != "none")
                .map(|n| self.source(n))
                .unwrap_or_default()
        })
    }

    /// How an index of PostgreSQL is kept: `postgresql_using="hnsw"` (or MySQL's
    /// `mysql_using="hash"`), `postgresql_ops={"embedding": "vector_cosine_ops"}`
    /// for the operator classes of its columns, and `postgresql_with={"m": 16}`
    /// for its settings. `fields` maps the fields of the class around it to
    /// columns, as the names in `postgresql_ops` may be either.
    pub(super) fn index_details(
        &self,
        k: &mut Key,
        keywords: &[(&str, Node<'t>)],
        names: &Names<'t>,
        fields: &HashMap<String, String>,
    ) {
        let keyword = |name: &str| keywords.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
        let using = ["postgresql_using", "mysql_using", "mariadb_using"]
            .into_iter()
            .find_map(keyword);
        let method = using.and_then(|n| self.value(n, names).plain());
        if let Some(method) = method.filter(|m| !m.is_empty() && !m.contains(char::is_whitespace)) {
            k.method = method.to_lowercase();
        }
        let ops = keyword("postgresql_ops")
            .map(|n| self.dictionary(n, names))
            .unwrap_or_default();
        if !ops.is_empty() {
            let of = |column: &String| {
                let found = ops
                    .iter()
                    .find(|(name, _)| fields.get(name).unwrap_or(name) == column || name == column);
                found.map(|(_, ops)| ops.clone()).unwrap_or_default()
            };
            let ops: Vec<String> = k.columns.iter().map(of).collect();
            if ops.iter().any(|o| !o.is_empty()) {
                k.ops = ops;
            }
        }
        let settings = keyword("postgresql_with").map(|n| self.dictionary(n, names));
        let settings = settings.unwrap_or_default();
        k.options = settings
            .iter()
            .map(|(name, value)| format!("{name} = {value}"))
            .collect::<Vec<_>>()
            .join(", ");
    }

    /// The entries of a dictionary whose keys are strings, with each value as a
    /// text: a string without its quotes, a number or a name as it is written.
    /// An entry that is no such pair is left out.
    fn dictionary(&self, node: Node<'t>, names: &Names<'t>) -> Vec<(String, String)> {
        let Some(dict) = self.value(node, names).node().filter(|n| n.kind() == "dictionary") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut c = dict.walk();
        for pair in dict.named_children(&mut c).filter(|n| n.kind() == "pair") {
            let key = pair
                .child_by_field_name("key")
                .and_then(|k| self.value(k, names).plain());
            let Some((key, value)) = key.zip(pair.child_by_field_name("value")) else {
                continue;
            };
            let value = match self.value(value, names) {
                Value::Text(..) => self.value(value, names).plain(),
                Value::Node(n) if matches!(n.kind(), "integer" | "float" | "true" | "false") => {
                    Some(text(n, self.src).to_string())
                }
                _ => None,
            };
            out.extend(value.map(|value| (key, value)));
        }
        out
    }

    /// The columns and constraints among the arguments of `Table(...)` or
    /// `op.create_table(...)`.
    pub(super) fn table_parts(&self, values: &[Value<'t>], complete: bool, names: &Names<'t>) -> Parts {
        let mut parts = Parts {
            complete,
            ..Parts::default()
        };
        let mut constraints = Vec::new();
        for value in values {
            let Some(node) = value.node() else {
                parts.complete = false;
                continue;
            };
            match self.alchemy_callee(node).as_deref() {
                Some("Column") => {
                    let read = self.column(node, names, None);
                    if read.column.name.is_empty() {
                        parts.complete = false;
                    } else {
                        parts.columns.push(read);
                    }
                }
                Some(_) => constraints.push(node),
                None => parts.complete = false,
            }
        }
        let fields = HashMap::new();
        for node in constraints {
            parts.keys.extend(self.constraint(node, names, &fields));
        }
        parts
    }

    /// `Table("orders", metadata, Column(...), ...)` and `Index("name",
    /// Order.email)`. True when the call is one of them.
    pub(super) fn alchemy_call(&mut self, call: Node<'t>, place: Place<'a>) -> bool {
        let names = Names::default();
        let certain = !place.conditional && !place.in_function;
        match self.alchemy_callee(call).as_deref() {
            Some("Table") => self.table_call(call, place.bound_to, "", certain),
            Some("Index") => {
                let (positional, _) = self.positional(call, &names);
                let table = positional.iter().skip(1).find_map(|v| self.table_of(v.node()?));
                let Some(table) = table else { return false };
                if let Some(key) = self.constraint(call, &names, &HashMap::new()) {
                    self.sites.add(
                        lines(call),
                        SchemaSource::Model,
                        certain,
                        SchemaOp::AddKey { table, key },
                    );
                }
                true
            }
            _ => false,
        }
    }

    /// The table a column belongs to: `Order.email`, `orders.c.email.desc()`,
    /// `func.lower(Order.email)`.
    fn table_of(&self, node: Node) -> Option<String> {
        let mut stack = vec![node];
        let mut steps = 0;
        while let Some(n) = stack.pop() {
            steps += 1;
            if steps > 50 {
                return None;
            }
            if n.kind() == "identifier" {
                let table = self.known.get(text(n, self.src)).and_then(|k| k.table.clone());
                if table.is_some() {
                    return table;
                }
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
        None
    }

    fn table_call(&mut self, call: Node<'t>, bound_to: &'a str, class: &str, certain: bool) -> bool {
        let names = Names::default();
        let (positional, complete) = self.positional(call, &names);
        let Some((name, whole)) = positional.first().and_then(|v| v.word()) else {
            return false;
        };
        let args = self.args(call);
        let name = self.with_schema(&name, args.keyword("schema"), &names);
        let from_database = args.keyword.iter().any(|(k, _)| k.starts_with("autoload"));
        let parts = self.table_parts(positional.get(2..).unwrap_or(&[]), complete, &names);
        if from_database && parts.columns.is_empty() {
            let op = unread(&name, "its columns are read from the database when the program runs");
            self.sites.add(lines(call), SchemaSource::Model, false, op);
            return true;
        }
        let certain = certain && whole && parts.complete && !from_database;
        let (columns, keys) = parts.settle();
        let type_name = if class.is_empty() { bound_to } else { class };
        if !bound_to.is_empty() {
            let known = Known {
                family: Family::Alchemy,
                table: Some(name.clone()),
                columns: columns.iter().map(|c| (c.name.clone(), c.name.clone())).collect(),
                has_key: true,
                names_tables: false,
            };
            self.known.insert(bound_to, known);
        }
        let table = TableDef {
            name,
            type_name: type_name.to_string(),
            columns,
            keys,
            comment: self.name_of(&args.keyword("comment").map(|n| self.value(n, &names))),
            ..TableDef::default()
        };
        self.sites
            .add(lines(call), SchemaSource::Model, certain, SchemaOp::CreateTable(table));
        true
    }

    /// `auth.users` for `schema="auth"`.
    pub(super) fn with_schema(&self, table: &str, schema: Option<Node<'t>>, names: &Names<'t>) -> String {
        let table = without_unknown_schema(table);
        match schema.and_then(|n| self.value(n, names).plain()) {
            Some(schema) => format!("{schema}.{table}"),
            None => table,
        }
    }

    /// `__table_args__`: keys, and the dictionary of options at its end.
    fn table_args(&self, node: Node<'t>, parts: &mut Parts, fields: &HashMap<String, String>, table: &mut TableDef) {
        let names = Names::default();
        let mut waiting = vec![self.value(node, &names)];
        let mut items = Vec::new();
        for _ in 0..16 {
            let Some(value) = waiting.pop() else { break };
            match &value {
                Value::List(list) => items.extend(list.iter().cloned()),
                Value::Node(n) if n.kind() == "binary_operator" => {
                    for side in ["right", "left"] {
                        waiting.extend(n.child_by_field_name(side).map(|s| self.value(s, &names)));
                    }
                }
                _ => items.push(value),
            }
        }
        for item in items.iter().filter_map(|i| i.node()) {
            match item.kind() {
                "call" => parts.keys.extend(self.constraint(item, &names, fields)),
                "dictionary" => {
                    if let Some(schema) = self.entry(item, "schema") {
                        table.name = self.with_schema(&table.name, Some(schema), &names);
                    }
                    table.comment = self.name_of(&self.entry(item, "comment").map(|n| self.value(n, &names)));
                }
                // Keys of another class (`Base.__table_args__`).
                _ => parts.complete = false,
            }
        }
    }

    /// The value of a key written as a string in a dictionary.
    pub(super) fn entry(&self, dictionary: Node<'t>, name: &str) -> Option<Node<'t>> {
        let mut c = dictionary.walk();
        let found = dictionary
            .named_children(&mut c)
            .filter(|p| p.kind() == "pair")
            .find(|p| {
                let written = p.child_by_field_name("key").map(|k| text(k, self.src));
                written.is_some_and(|w| w.trim_matches(['"', '\'']) == name)
            })
            .and_then(|p| p.child_by_field_name("value"));
        found
    }

    /// What a method of a class returns, when it does nothing else before.
    fn returned(&self, method: Node<'t>) -> Option<Node<'t>> {
        let body = method.child_by_field_name("body")?;
        let mut c = body.walk();
        let result = body
            .named_children(&mut c)
            .find(|s| s.kind() == "return_statement")
            .and_then(|s| s.named_child(0));
        result
    }

    /// `Mapped[Optional[str]]`: the type inside, and whether it may be `None`.
    /// `None` when the annotation is no `Mapped`.
    fn mapped(&self, annotation: Node) -> Option<(String, bool)> {
        let written = collapsed(text(annotation, self.src));
        let (name, inner) = written.strip_suffix(']')?.split_once('[')?;
        let full = self.full(name.trim());
        let is_mapped = last(&full) == "Mapped" && PACKAGES.contains(&full.split('.').next().unwrap_or(""));
        is_mapped.then(|| optional(inner))
    }

    /// The column a field of a declarative class stands for.
    fn declared_column(&self, field: &Field<'t, 'a>) -> Option<ColumnRead> {
        let names = Names::default();
        let mapped = field.annotation.and_then(|a| self.mapped(a));
        let mut value = field.value;
        // `deferred(Column(...))`
        if let Some(call) = value.filter(|v| self.alchemy_callee(*v).as_deref() == Some("deferred")) {
            value = self.args(call).positional.first().copied();
        }
        let callee = value.and_then(|v| self.alchemy_callee(v));
        let call = match (value, callee.as_deref()) {
            (Some(v), Some("Column" | "mapped_column")) => Some(v),
            // `id: Mapped[int]`, or one made by a helper of the project.
            (None, _) if mapped.is_some() => None,
            (Some(v), None) if mapped.is_some() && v.kind() == "call" => None,
            _ => return None,
        };
        let mut read = ColumnRead {
            column: ColumnDef {
                name: field.name.to_string(),
                certain: call.is_some() || value.is_none(),
                ..ColumnDef::default()
            },
            counts: true,
            ..ColumnRead::default()
        };
        let alias = mapped.as_ref().and_then(|(inner, _)| self.annotated(inner));
        if let Some((_, Some(inside))) = &alias {
            self.column_into(&mut read, *inside, &names, Some(field.name));
        }
        if let Some(call) = call {
            self.column_into(&mut read, call, &names, Some(field.name));
        }
        read.column.line = lines(field.node).0;
        if read.column.name != field.name {
            read.column.field = field.name.to_string();
        }
        let mut nullable = true;
        if let Some((mut inner, mut optional)) = mapped {
            if let Some((of_alias, _)) = alias {
                (inner, optional) = (of_alias.0, of_alias.1 || optional);
            }
            if read.column.data_type.is_empty() {
                read.column.data_type = inner;
            }
            nullable = optional;
        }
        if !read.said_nullable && read.column.nullable.is_none() {
            read.column.nullable = Some(nullable && !read.primary);
        }
        Some(read)
    }

    /// `intpk = Annotated[int, mapped_column(primary_key=True)]`: the type, and
    /// the call that says more about the column.
    fn annotated(&self, name: &str) -> Option<((String, bool), Option<Node<'t>>)> {
        let alias = self.values.get(name).filter(|v| v.kind() == "subscript")?;
        let maker = alias.child_by_field_name("value")?;
        if last(text(maker, self.src)) != "Annotated" {
            return None;
        }
        let mut c = alias.walk();
        let parts: Vec<Node> = alias.children_by_field_name("subscript", &mut c).collect();
        let of = optional(&collapsed(text(*parts.first()?, self.src)));
        let call = parts
            .iter()
            .find(|p| self.alchemy_callee(**p).as_deref() == Some("mapped_column"))
            .copied();
        Some((of, call))
    }

    /// A declarative class of SQLAlchemy: its table, or the columns it gives to
    /// the classes that extend it.
    pub(super) fn alchemy_model(&mut self, class: &Class<'t, 'a>) -> Option<Known> {
        let mut parts = Parts {
            complete: true,
            ..Parts::default()
        };
        let mut fields = HashMap::new();
        for field in class.fields.iter().filter(|f| !f.name.starts_with("__")) {
            if let Some(read) = self.declared_column(field) {
                fields.insert(field.name.to_string(), read.column.name.clone());
                parts.columns.push(read);
            }
        }
        let mut names_tables = false;
        let mut args = class.value("__table_args__");
        for (name, method, decorators) in &class.methods {
            if !decorators.iter().any(|d| d.contains("declared_attr")) {
                continue;
            }
            match *name {
                "__tablename__" => names_tables = true,
                "__table_args__" => args = self.returned(*method),
                name => {
                    let column = self.returned(*method).map(|value| Field {
                        name,
                        annotation: method.child_by_field_name("return_type"),
                        value: Some(value),
                        node: *method,
                    });
                    if let Some(read) = column.and_then(|f| self.declared_column(&f)) {
                        fields.insert(name.to_string(), read.column.name.clone());
                        parts.columns.push(read);
                    }
                }
            }
        }
        let written = class.value("__tablename__").map(|n| self.value(n, &Names::default()));
        let has_key = parts.columns.iter().any(|c| c.primary);
        let abstract_class = class.value("__abstract__").is_some_and(|v| is_true(v, self.src));
        let flask = class
            .bases
            .iter()
            .any(|b| b.strip_suffix(".Model").is_some_and(|r| self.databases.contains(r)));
        let parent = class.bases.iter().find_map(|b| self.known.get(b.as_str()));
        let parent = parent.filter(|k| k.family == Family::Alchemy);
        let inherits_name = class
            .bases
            .iter()
            .any(|b| self.known.get(b.as_str()).is_some_and(|k| k.names_tables));
        let parent_table = parent.and_then(|k| k.table.clone());
        if let Some(call) = class.value("__table__") {
            if self.alchemy_callee(call).as_deref() == Some("Table") {
                self.table_call(call, class.name, class.name, class.certain);
                return self.known.remove(class.name);
            }
        }
        let evidence = !parts.columns.is_empty() || flask || names_tables || parent.is_some();
        let imports_alchemy = || {
            let mut modules = self.imports.values().chain(&self.stars);
            modules.any(|m| PACKAGES.contains(&m.split('.').next().unwrap_or("")))
        };
        if !evidence && (written.is_none() || !imports_alchemy()) {
            return None;
        }
        let known = |table: Option<String>, names_tables: bool| Known {
            family: Family::Alchemy,
            table,
            columns: fields.clone(),
            has_key: has_key || parent.is_some_and(|p| p.has_key),
            names_tables: names_tables || inherits_name,
        };
        // A class that extends one with a table, and names none, is kept in that table.
        if let (None, Some(table), false) = (&written, &parent_table, abstract_class) {
            let found = known(Some(table.clone()), false);
            let table = table.clone();
            let (columns, keys) = parts.settle();
            for column in columns {
                let table = table.clone();
                self.add_model(class, true, SchemaOp::AddColumn { table, column });
            }
            for key in keys {
                let table = table.clone();
                self.add_model(class, true, SchemaOp::AddKey { table, key });
            }
            return Some(found);
        }
        // Without a name of its own a class is a table only when something names it.
        let has_base = class.bases.iter().any(|b| {
            let parent = self.known.get(b.as_str());
            parent.is_none_or(|k| k.names_tables) && b != "object"
        });
        let named = match &written {
            Some(value) => Some(value.word().unwrap_or_else(|| (snake_case(class.name), false))),
            None if abstract_class || names_tables => None,
            None if flask || inherits_name => Some((snake_case(class.name), false)),
            None if has_base && has_key => Some((class.name.to_lowercase(), false)),
            None => None,
        };
        let mut table = TableDef {
            name: named
                .as_ref()
                .map(|(name, _)| without_unknown_schema(name))
                .unwrap_or_default(),
            type_name: class.name.to_string(),
            includes: self.includes(class),
            ..TableDef::default()
        };
        let is_table = named.is_some();
        let known = known(None, names_tables);
        if let Some(args) = args {
            self.table_args(args, &mut parts, &fields, &mut table);
        }
        let certain = parts.complete && named.is_none_or(|(_, whole)| whole);
        let (columns, keys) = parts.settle();
        if !is_table {
            if columns.is_empty() {
                return Some(known);
            }
            let op = SchemaOp::Mixin {
                type_name: table.type_name,
                columns,
                keys,
                includes: table.includes,
                relations: Vec::new(),
            };
            self.add_model(class, certain, op);
            return Some(known);
        }
        let known = Known {
            table: Some(table.name.clone()),
            names_tables: false,
            ..known
        };
        table.columns = columns;
        table.keys = keys;
        self.add_model(class, certain, SchemaOp::CreateTable(table));
        Some(known)
    }

    /// `class Hero(SQLModel, table=True)`. Without `table=True` it is no table,
    /// but a class that has one can extend it.
    pub(super) fn sql_model(&mut self, class: &Class<'t, 'a>) -> Option<Known> {
        let extends = |name: &str| {
            let known = self.known.get(name).is_some_and(|k| k.family == Family::SqlModel);
            known || self.full(name) == "sqlmodel.SQLModel" || self.full(name) == "sqlmodel.main.SQLModel"
        };
        let direct = class.bases.iter().any(|b| self.full(b).starts_with("sqlmodel."));
        let imports_it = self.imports.values().any(|m| m.split('.').next() == Some("sqlmodel"));
        let is_table = class.keyword("table").is_some_and(|v| is_true(v, self.src)) && imports_it;
        if !is_table && !class.bases.iter().any(|b| extends(b)) {
            return None;
        }
        let names = Names::default();
        let mut parts = Parts {
            complete: true,
            ..Parts::default()
        };
        let mut fields = HashMap::new();
        for field in &class.fields {
            let Some(annotation) = field.annotation.filter(|_| !field.name.starts_with('_')) else {
                continue;
            };
            let written = collapsed(text(annotation, self.src));
            let value = field.value.filter(|v| v.kind() == "call");
            let callee = value.and_then(|v| self.alchemy_callee(v));
            if written.contains("ClassVar") || callee.as_deref() == Some("Relationship") {
                continue;
            }
            let (data_type, is_optional) = optional(&written);
            let mut read = ColumnRead {
                column: ColumnDef {
                    name: field.name.to_string(),
                    certain: true,
                    ..ColumnDef::default()
                },
                counts: true,
                ..ColumnRead::default()
            };
            if let Some(call) = value.filter(|_| callee.as_deref() == Some("Field")) {
                let args = self.args(call);
                let column = args.keyword("sa_column").and_then(|n| self.value(n, &names).node());
                match column.filter(|c| self.alchemy_callee(*c).as_deref() == Some("Column")) {
                    Some(column) => {
                        self.column_into(&mut read, column, &names, Some(field.name));
                        if !read.said_nullable && !read.primary {
                            read.column.nullable = Some(true);
                        }
                    }
                    None => self.sql_model_field(&mut read, call, &names),
                }
            }
            read.column.line = lines(field.node).0;
            if read.column.name != field.name {
                read.column.field = field.name.to_string();
            }
            if read.column.data_type.is_empty() {
                read.column.data_type = data_type;
            }
            if !read.said_nullable && read.column.nullable.is_none() {
                read.column.nullable = Some(is_optional && !read.primary);
            }
            fields.insert(field.name.to_string(), read.column.name.clone());
            parts.columns.push(read);
        }
        let written = class.value("__tablename__").map(|n| self.value(n, &names));
        let (name, whole) = written
            .and_then(|v| v.word())
            .unwrap_or_else(|| (class.name.to_lowercase(), false));
        let mut table = TableDef {
            name: without_unknown_schema(&name),
            type_name: class.name.to_string(),
            includes: self.includes(class),
            ..TableDef::default()
        };
        if let Some(args) = class.value("__table_args__") {
            self.table_args(args, &mut parts, &fields, &mut table);
        }
        let known = Known {
            family: Family::SqlModel,
            table: is_table.then(|| table.name.clone()),
            columns: fields,
            has_key: parts.columns.iter().any(|c| c.primary),
            names_tables: false,
        };
        let certain = parts.complete;
        let (columns, keys) = parts.settle();
        if is_table {
            table.columns = columns;
            table.keys = keys;
            self.add_model(class, certain && whole, SchemaOp::CreateTable(table));
        } else if !columns.is_empty() && (direct || self.extended.contains(class.name)) {
            let op = SchemaOp::Mixin {
                type_name: table.type_name,
                columns,
                keys,
                includes: table.includes,
                relations: Vec::new(),
            };
            self.add_model(class, certain, op);
        }
        Some(known)
    }

    /// `Field(primary_key=True, foreign_key="team.id")` of SQLModel.
    fn sql_model_field(&self, read: &mut ColumnRead, call: Node<'t>, names: &Names<'t>) {
        let args = self.args(call);
        let is = |name: &str| args.keyword(name).and_then(|n| self.flag(n, names)) == Some(true);
        read.primary = is("primary_key");
        if let Some(nullable) = args.keyword("nullable") {
            read.column.nullable = self.flag(nullable, names);
            read.said_nullable = true;
        }
        // `default=None` of a key is what makes the database count it up.
        read.counts = args.keyword("default_factory").is_none();
        if let Some(sa_type) = args.keyword("sa_type") {
            read.column.data_type = self.type_text(sa_type);
        }
        // What is handed on to `Column(...)` can rename it.
        read.column.certain &= args.keyword("sa_column_kwargs").is_none();
        let column = || vec![read.column.name.clone()];
        let target = args.keyword("foreign_key").map(|n| self.value(n, names));
        if let Some((mut to, whole)) = target.and_then(|t| self.reference(&t)) {
            let rule = args.keyword("ondelete").and_then(|n| self.value(n, names).plain());
            to.on_delete = rule.map(|r| on_delete(&r)).unwrap_or_default();
            read.keys.push(foreign(column(), to));
            read.column.certain &= whole;
        }
        if is("unique") {
            read.keys.push(key(KeyKind::Unique, "", column()));
        } else if is("index") {
            read.keys.push(key(KeyKind::Index, "", column()));
        }
    }
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A type annotation without the part that allows `None`, and whether there was one:
/// `Optional[str]`, `str | None`, `Union[str, None]`, `"str | None"`.
fn optional(annotation: &str) -> (String, bool) {
    let written = annotation.trim().trim_matches(['"', '\'']).trim();
    for wrapper in ["Optional[", "typing.Optional[", "t.Optional["] {
        if let Some(inner) = written.strip_prefix(wrapper).and_then(|r| r.strip_suffix(']')) {
            return (inner.trim().to_string(), true);
        }
    }
    let (inner, separator) = match written.strip_prefix("Union[").and_then(|r| r.strip_suffix(']')) {
        Some(inner) => (inner, ','),
        None => (written, '|'),
    };
    let parts = split_outside(inner, separator);
    let kept: Vec<&str> = parts.iter().map(|p| p.trim()).filter(|p| *p != "None").collect();
    if kept.len() == parts.len() {
        return (written.to_string(), false);
    }
    let between = if separator == '|' { " | " } else { ", " };
    (kept.join(between), true)
}

/// Splits at a separator that stands outside of brackets.
fn split_outside(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (at, c) in text.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            c if c == separator && depth == 0 => {
                parts.push(&text[start..at]);
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}
