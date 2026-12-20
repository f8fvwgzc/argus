//! Structs that stand for a table: the tags of GORM, bun and xorm.

use super::imports::Library;
use super::naming::{plural, singular, snake, snake_of_xorm};
use super::syntax::{one_line, tag_value};
use super::types::{Declared, Field, Home, Shape, Type};
use super::walk::Reader;
use super::Site;
use crate::facts::{fact_site, table_name};
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, Relation, SchemaOp, SchemaSource, TableDef};
use std::collections::{HashMap, HashSet};

/// The library whose tags a struct has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mapper {
    Gorm,
    Bun,
    Xorm,
}

/// Columns a table has beside what it is about. A struct with nothing else and
/// no table of its own is made to be embedded.
const HOUSEKEEPING: &[&str] = &[
    "id",
    "uuid",
    "created_at",
    "updated_at",
    "deleted_at",
    "created_by",
    "updated_by",
    "deleted_by",
    "version",
];

/// Structs inside structs are followed this far.
const MAX_DEPTH: usize = 4;

/// What the fields of a struct say about its table.
#[derive(Debug, Default)]
struct Body {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    /// Columns of a key by its name, each with its priority.
    parts: HashMap<String, Vec<(i64, String)>>,
    includes: Vec<String>,
    /// Structs of this file whose columns it has.
    embeds: Vec<String>,
    /// Keys in the table of another struct, which may be in another file. They
    /// name its fields and not its columns.
    elsewhere: Vec<(String, Key)>,
    /// Join tables, each with its line and whether its name is as written.
    joins: Vec<(TableDef, i64, bool)>,
    relations: Vec<Relation>,
    /// Fields whose type is in another file, so that they may be a column or a relation.
    unsure: Vec<String>,
    /// Why something could not be read.
    unread: Vec<String>,
}

/// What a field is.
#[derive(Debug, PartialEq)]
enum Role {
    Column,
    /// A struct with a table of its own, or a list of them.
    Relation,
    /// A column or a relation: its type is in another file.
    Unsure,
    Nothing,
}

type Settings = Vec<(String, String)>;

fn setting<'s>(settings: &'s Settings, names: &[&str]) -> Option<&'s str> {
    settings
        .iter()
        .find(|(k, _)| names.contains(&k.as_str()))
        .map(|(_, v)| v.as_str())
}

/// `column:id;not null;default:'a\\;b'` as names in capitals with their values.
fn gorm_settings(tag: &str) -> Settings {
    let mut parts: Vec<String> = Vec::new();
    let mut part = String::new();
    let mut escaped = false;
    for c in tag.chars() {
        match c {
            ';' if escaped => {
                part.pop();
                part.push(';');
            }
            ';' => parts.push(std::mem::take(&mut part)),
            c => part.push(c),
        }
        escaped = c == '\\' && !escaped;
    }
    parts.push(part);
    parts
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let (name, value) = p.split_once(':').unwrap_or((p, ""));
            (name.trim().to_uppercase(), value.trim().to_string())
        })
        .collect()
}

/// Splits at a sign that stands outside of parentheses and quotes.
fn split_outside(text: &str, at: impl Fn(char) -> bool) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut depth, mut quoted) = (0usize, false);
    for c in text.chars() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        if at(c) && depth == 0 && !quoted {
            out.push(String::new());
        } else if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out
}

fn is_exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

fn is_integer(name: &str) -> bool {
    name.strip_prefix('u').unwrap_or(name).starts_with("int")
}

fn is_nullable_type(of: &Type) -> bool {
    of.name.starts_with("Null") || of.is(Library::Gorm, "DeletedAt") || of.path.ends_with("/null") || {
        of.path.contains("/null.") || of.path.contains("/null/")
    }
}

impl<'a> Reader<'a> {
    /// The schema the structs of the file describe, and a fact for each model.
    pub(super) fn models(&mut self) -> Vec<Site> {
        let mut sites = Vec::new();
        let order = self.types.order.clone();
        let (mapped, related) = self.mapped(&order);
        if mapped.is_empty() {
            return sites;
        }
        let parts = self.embedded_structs(&order, &mapped);
        let mut bodies = Vec::new();
        for name in &order {
            let Some(mapper) = mapped.get(name).copied() else {
                // `type Address struct` without tags, embedded by a model.
                if parts.contains(name) {
                    bodies.push((name, Mapper::Gorm, self.body(name, Mapper::Gorm)));
                }
                continue;
            };
            bodies.push((name, mapper, self.body(name, mapper)));
        }
        let mut base_model = false;
        let mut join_tables: HashSet<String> = HashSet::new();
        for (name, mapper, body) in bodies {
            let Some(declared) = self.types.declared.get(name) else {
                continue;
            };
            let (lines, start) = (self.lines(declared.node), declared.node.start_byte());
            let owner = self
                .classes
                .get(name)
                .map_or(self.module.id.as_str(), |s| s.id.as_str());
            let site = |certain: bool, op: SchemaOp| Site {
                start,
                lines,
                owner: owner.to_string(),
                source: SchemaSource::Model,
                certain,
                op,
            };
            if body.includes.iter().any(|i| i == "gorm.Model") && !base_model {
                base_model = true;
                sites.push(site(true, gorm_model()));
            }
            let has_table = self.table_names.contains_key(name)
                || self.stored.contains_key(name)
                || related.contains(name)
                || mapper == Mapper::Bun;
            let only_parts = body.columns.iter().all(|c| HOUSEKEEPING.contains(&c.name.as_str()))
                && body.includes.is_empty()
                && body.joins.is_empty()
                && body.elsewhere.is_empty();
            let is_part = parts.contains(name) || declared.generic || (only_parts && mapper == Mapper::Gorm);
            if is_part {
                let mixin = SchemaOp::Mixin {
                    type_name: name.to_string(),
                    columns: body.columns.clone(),
                    keys: body.keys.clone(),
                    includes: body.includes.clone(),
                    relations: Vec::new(),
                };
                sites.push(site(true, mixin));
            }
            if (is_part && !has_table) || !mapped.contains_key(name) {
                continue;
            }
            if !has_table && mapper == Mapper::Gorm && self.is_result_row(name, &body) {
                continue;
            }
            let (table, certain) = self.name_of_table(name, mapper);
            if table.is_empty() {
                continue;
            }
            if let Some(key) = table_name(&table) {
                let fact = fact_site(self.path, owner, fact::TABLE_MODEL, &key, "", lines, certain);
                self.facts.push(fact);
            }
            let mut unread = body.unread;
            if !body.unsure.is_empty() {
                unread.push(format!(
                    "the types of these fields are in another file, so each may be a column or a relation: {}",
                    body.unsure.join(", ")
                ));
            }
            let def = TableDef {
                name: table.clone(),
                type_name: name.to_string(),
                columns: body.columns,
                keys: body.keys,
                includes: body.includes,
                if_missing: false,
                comment: String::new(),
                relations: body.relations,
            };
            sites.push(site(certain, SchemaOp::CreateTable(def)));
            for why in unread {
                let table = table.clone();
                sites.push(site(false, SchemaOp::Unread { table, why }));
            }
            for (other, key) in body.elsewhere {
                let op = SchemaOp::OfType {
                    type_name: other,
                    columns: Vec::new(),
                    keys: vec![key],
                };
                sites.push(site(true, op));
            }
            for (join, line, certain) in body.joins {
                if join_tables.insert(join.name.clone()) {
                    sites.push(Site {
                        lines: (line, line),
                        ..site(certain, SchemaOp::CreateTable(join))
                    });
                }
            }
        }
        sites
    }

    /// The structs of the file that a library maps to a table. GORM and bun need
    /// no import for that: their tag is their sign. With
    /// them the structs that others relate to, which have a table of their own.
    fn mapped(&self, order: &[&'a str]) -> (HashMap<&'a str, Mapper>, HashSet<&'a str>) {
        let mut out = HashMap::new();
        let mut has_gorm = self.has(Library::Gorm);
        for name in order {
            let Some(fields) = self.types.struct_fields(name) else {
                continue;
            };
            let tagged = |key: &str| fields.iter().any(|f| tag_value(&f.tag, key).is_some());
            let embeds = |library: Library, base: &str, written: &str| {
                fields.iter().any(|f| {
                    f.embedded
                        && f.type_
                            .is_some_and(|t| t.is(library, base) || (t.path.is_empty() && t.written == written))
                })
            };
            if tagged("gorm") || embeds(Library::Gorm, "Model", "gorm.Model") {
                has_gorm = true;
                out.insert(*name, Mapper::Gorm);
            } else if embeds(Library::Bun, "BaseModel", "bun.BaseModel") || fields.iter().any(is_of_bun_table) {
                out.insert(*name, Mapper::Bun);
            } else if tagged("xorm") {
                out.insert(*name, Mapper::Xorm);
            }
        }
        for name in order {
            let stored = self.stored.get(name).copied();
            let mapper = match stored {
                Some(Library::Xorm) => Mapper::Xorm,
                Some(_) => Mapper::Gorm,
                None if has_gorm && self.table_names.contains_key(name) => Mapper::Gorm,
                None => continue,
            };
            if self.types.struct_fields(name).is_some() {
                out.entry(name).or_insert(mapper);
            }
        }
        let related = self.related(&mut out);
        // A struct that embeds a model of this file is one too.
        for _ in 0..MAX_DEPTH {
            let before = out.len();
            for name in order {
                let fields = self.types.struct_fields(name).unwrap_or_default();
                let base = fields
                    .iter()
                    .filter(|f| f.embedded)
                    .filter_map(|f| f.type_)
                    .find_map(|t| out.get(t.name).copied().filter(|_| t.home == Home::Here));
                if let Some(mapper) = base {
                    out.entry(name).or_insert(mapper);
                }
            }
            if out.len() == before {
                break;
            }
        }
        (out, related)
    }

    /// A struct that a field of a model relates to has a table as well, also when
    /// it has no tag of its own.
    /// Gives all structs that are related to.
    fn related(&self, mapped: &mut HashMap<&'a str, Mapper>) -> HashSet<&'a str> {
        let mut out = HashSet::new();
        let is_gorm = |m: &Mapper| *m == Mapper::Gorm;
        let mut todo: Vec<&'a str> = mapped.iter().filter(|(_, m)| is_gorm(m)).map(|(n, _)| *n).collect();
        while let Some(name) = todo.pop() {
            let fields = self.types.struct_fields(name).unwrap_or_default();
            for f in fields.iter().filter(|f| !f.embedded && is_exported(f.name)) {
                let settings = gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default());
                let skipped = setting(&settings, &["-", "EMBEDDED", "EMBEDDEDPREFIX"]).is_some();
                let Some(of) = f.type_.filter(|t| !skipped && t.home == Home::Here) else {
                    continue;
                };
                let is_struct = self.types.struct_fields(of.name).is_some();
                if is_struct && self.role(f, fields, &settings) == Role::Relation {
                    out.insert(of.name);
                    if !mapped.contains_key(of.name) {
                        mapped.insert(of.name, Mapper::Gorm);
                        todo.push(of.name);
                    }
                }
            }
        }
        out
    }

    /// The structs of this file whose columns a model takes in.
    fn embedded_structs(&self, order: &[&'a str], mapped: &HashMap<&'a str, Mapper>) -> HashSet<&'a str> {
        let mut out = HashSet::new();
        let mut todo: Vec<&'a str> = order.iter().copied().filter(|n| mapped.contains_key(n)).collect();
        while let Some(name) = todo.pop() {
            for f in self.types.struct_fields(name).unwrap_or_default() {
                let Some(of) = f.type_.filter(|t| t.home == Home::Here && !t.list) else {
                    continue;
                };
                let settings = gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default());
                let takes_in = (f.embedded && setting(&settings, &["-"]).is_none())
                    || (setting(&settings, &["EMBEDDED"]).is_some()
                        && setting(&settings, &["EMBEDDEDPREFIX"]).is_none());
                if takes_in && self.types.struct_fields(of.name).is_some() && out.insert(of.name) {
                    todo.push(of.name);
                }
            }
        }
        out
    }

    /// A struct that only takes what a query gives back: it has no key, and it is
    /// scanned into, or its tags only name columns.
    fn is_result_row(&self, name: &str, body: &Body) -> bool {
        let has_key = body.keys.iter().any(|k| k.kind == KeyKind::Primary) || !body.includes.is_empty();
        let fields = self.types.struct_fields(name).unwrap_or_default();
        !has_key && (self.scanned.contains(name) || !fields.iter().any(says_more_than_the_name))
    }

    /// The name of the table of a struct, and whether it is written.
    fn name_of_table(&self, name: &'a str, mapper: Mapper) -> (String, bool) {
        if let Some(written) = self.table_names.get(name) {
            match written {
                Some(key) if !key.text.contains("${") => return (key.text.replace(['"', '`'], ""), key.literal),
                // It is made while the program runs; the rule would name another one.
                _ => return (format!("${{{name}.TableName()}}"), false),
            }
        }
        match mapper {
            Mapper::Gorm => (plural(&snake(name)), false),
            Mapper::Xorm => (snake_of_xorm(name), false),
            Mapper::Bun => {
                let fields = self.types.struct_fields(name).unwrap_or_default();
                let base = fields.iter().find(|f| f.embedded && f.name == "BaseModel");
                let options = base.and_then(|f| tag_value(&f.tag, "bun")).unwrap_or_default();
                let table = split_outside(&options, |c| c == ',')
                    .iter()
                    .find_map(|o| o.strip_prefix("table:").map(str::to_string));
                match table {
                    Some(table) => (table, true),
                    None => (plural(&snake(name)), false),
                }
            }
        }
    }

    fn body(&self, name: &str, mapper: Mapper) -> Body {
        let mut body = Body::default();
        match mapper {
            Mapper::Gorm => {
                self.gorm_fields(name, "", 0, &mut body);
                self.gorm_primary(name, &mut body);
                self.gorm_relations(name, &mut body);
            }
            Mapper::Bun => self.bun_fields(name, &mut body),
            Mapper::Xorm => self.xorm_fields(name, &mut body),
        }
        // A key over several columns has them by their priority.
        for (name, mut columns) in std::mem::take(&mut body.parts) {
            columns.sort_by_key(|(priority, _)| *priority);
            if let Some(key) = body.keys.iter_mut().find(|k| k.name == name) {
                key.columns = columns.into_iter().map(|(_, c)| c).collect();
            }
        }
        body
    }

    // -----------------------------------------------------------------------
    // GORM
    // -----------------------------------------------------------------------

    fn gorm_fields(&self, name: &str, prefix: &str, depth: usize, body: &mut Body) {
        let Some(fields) = self.types.struct_fields(name) else {
            return;
        };
        for f in fields {
            let settings = gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default());
            if setting(&settings, &["-"]).is_some_and(|v| v.is_empty() || v.eq_ignore_ascii_case("all")) {
                continue;
            }
            if f.embedded {
                self.gorm_embedded(f, prefix, depth, body);
                continue;
            }
            if !is_exported(f.name) {
                continue;
            }
            if setting(&settings, &["EMBEDDED", "EMBEDDEDPREFIX"]).is_some() {
                let more = setting(&settings, &["EMBEDDEDPREFIX"]).unwrap_or("");
                self.gorm_part(f, &format!("{prefix}{more}"), depth, body);
                continue;
            }
            match self.role(f, fields, &settings) {
                Role::Column => {}
                Role::Unsure => body.unsure.push(f.name.to_string()),
                Role::Relation | Role::Nothing => continue,
            }
            gorm_column(f, &settings, prefix, body);
        }
    }

    /// An embedded struct (`gorm.Model`, `Base`).
    fn gorm_embedded(&self, f: &Field<'a>, prefix: &str, depth: usize, body: &mut Body) {
        let Some(of) = f.type_ else { return };
        if of.name == "Model" && (of.is(Library::Gorm, "Model") || of.written == "gorm.Model") {
            body.includes.push("gorm.Model".to_string());
        } else if of.may_be_model() && !self.types.is_interface(&of) {
            self.gorm_part(f, prefix, depth, body);
        }
    }

    /// The columns of a struct inside a struct. Without a prefix it is named; with
    /// one its columns have other names, so they are written out.
    fn gorm_part(&self, f: &Field<'a>, prefix: &str, depth: usize, body: &mut Body) {
        let Some(of) = f.type_.filter(|t| t.may_be_model() && !t.list) else {
            return;
        };
        let is_here = of.home == Home::Here && self.types.struct_fields(of.name).is_some();
        if prefix.is_empty() {
            let is_other_kind = of.home == Home::Here && self.types.declared.contains_key(of.name) && !is_here;
            if !is_other_kind && !body.includes.iter().any(|i| i == of.written) {
                body.includes.push(of.written.to_string());
                if is_here {
                    body.embeds.push(of.name.to_string());
                }
            }
        } else if is_here && depth < MAX_DEPTH {
            self.gorm_fields(of.name, prefix, depth + 1, body);
        } else {
            body.unread.push(format!(
                "the columns of {} with the prefix {prefix} are in another file",
                of.written
            ));
        }
    }

    /// Whether a field is a column or a relation to another table.
    fn role(&self, f: &Field<'a>, fields: &[Field<'a>], settings: &Settings) -> Role {
        let relation = setting(
            settings,
            &[
                "FOREIGNKEY",
                "REFERENCES",
                "MANY2MANY",
                "POLYMORPHIC",
                "ASSOCIATION_FOREIGNKEY",
            ],
        )
        .is_some();
        let column = setting(
            settings,
            &["COLUMN", "TYPE", "SERIALIZER", "SIZE", "DEFAULT", "NOT NULL"],
        )
        .is_some();
        let Some(of) = f.type_ else {
            return if column { Role::Column } else { Role::Nothing };
        };
        match of.home {
            _ if relation => Role::Relation,
            Home::Language if of.list && !matches!(of.name, "byte" | "uint8") => {
                if column {
                    Role::Column
                } else {
                    Role::Nothing
                }
            }
            Home::Language => Role::Column,
            _ if column => Role::Column,
            Home::Package(Library::Other) if is_value_package(&of) => Role::Column,
            Home::Package(Library::Standard) => {
                let is_value = matches!(
                    of.written,
                    "time.Time"
                        | "time.Duration"
                        | "time.Month"
                        | "time.Weekday"
                        | "json.RawMessage"
                        | "net.IP"
                        | "net.IPNet"
                        | "netip.Addr"
                        | "netip.Prefix"
                        | "big.Int"
                        | "big.Float"
                        | "big.Rat"
                );
                if is_value {
                    Role::Column
                } else {
                    Role::Nothing
                }
            }
            Home::Package(Library::Sql | Library::Pgx | Library::Database) => Role::Column,
            Home::Package(Library::Gorm) if of.name == "DeletedAt" => Role::Column,
            Home::Package(Library::Other) | Home::Here => self.role_of_named(f, &of, fields),
            Home::Package(_) => Role::Nothing,
        }
    }

    fn role_of_named(&self, f: &Field<'a>, of: &Type<'a>, fields: &[Field<'a>]) -> Role {
        let declared = self.types.declared.get(of.name).filter(|_| of.home == Home::Here);
        match declared.map(|d: &Declared| &d.shape) {
            Some(Shape::Struct(_)) => {
                let has = |method: &str| self.methods.contains_key(&(of.name, method));
                // A struct that says how it is stored is one column.
                let is_value = has("Value") || has("Scan") || has("GormDataType");
                if is_value {
                    Role::Column
                } else {
                    Role::Relation
                }
            }
            Some(Shape::Interface) => Role::Nothing,
            Some(_) if of.list => Role::Nothing,
            Some(_) => Role::Column,
            None if of.list => Role::Relation,
            None => {
                let key = [format!("{}ID", f.name), format!("{}Id", f.name)];
                if fields.iter().any(|g| key.iter().any(|k| k == g.name)) {
                    Role::Relation
                } else {
                    Role::Unsure
                }
            }
        }
    }

    /// GORM takes the field `ID` for the primary key when no tag names one.
    fn gorm_primary(&self, name: &str, body: &mut Body) {
        let fields = self.types.struct_fields(name).unwrap_or_default();
        let columns: Vec<String> = match body.keys.iter().find(|k| k.kind == KeyKind::Primary) {
            Some(key) => key.columns.clone(),
            None => {
                let Some(at) = body.columns.iter().position(|c| c.field == "ID" || c.name == "id") else {
                    return;
                };
                let id = body.columns[at].name.clone();
                body.columns[at].nullable = Some(false);
                body.keys.insert(0, primary(vec![id.clone()]));
                vec![id]
            }
        };
        // One whole number is counted up unless something else is said.
        if let [only] = columns.as_slice() {
            let column = body.columns.iter_mut().find(|c| c.name == *only);
            if let Some(column) = column.filter(|c| c.default.is_none()) {
                let field = fields.iter().find(|f| f.name == column.field || f.name == column.name);
                let settings = field.map(|f| gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default()));
                let off = settings
                    .as_ref()
                    .and_then(|s| setting(s, &["AUTOINCREMENT", "AUTO_INCREMENT"]))
                    .is_some_and(|v| v.eq_ignore_ascii_case("false"));
                let whole_number = field.and_then(|f| f.type_).is_some_and(|t| is_integer(t.name));
                column.generated |= whole_number && !off;
            }
        }
    }

    /// Foreign keys and join tables.
    fn gorm_relations(&self, name: &str, body: &mut Body) {
        let Some(fields) = self.types.struct_fields(name) else {
            return;
        };
        for f in fields.iter().filter(|f| !f.embedded && is_exported(f.name)) {
            let settings = gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default());
            let skipped = setting(&settings, &["-", "EMBEDDED", "EMBEDDEDPREFIX"]).is_some();
            if skipped || self.role(f, fields, &settings) != Role::Relation {
                continue;
            }
            let Some(to) = f.type_ else { continue };
            let mut relation = Relation {
                field: f.name.to_string(),
                class: to.written.to_string(),
                ..Relation::default()
            };
            let named = |names: &[&str]| -> Vec<String> {
                let value = setting(&settings, names).unwrap_or("");
                let parts = value.split(',').map(|p| p.trim().to_string());
                parts.filter(|p| !p.is_empty()).collect()
            };
            if let Some(table) = setting(&settings, &["MANY2MANY"]).filter(|t| !t.is_empty()) {
                let own = named(&["JOINFOREIGNKEY"]);
                let other = named(&["JOINREFERENCES"]);
                let certain = name_of_join_table(table).1;
                let table = self.join_table(name, f, &to, table, own, other);
                relation.through = table.name.clone();
                relation.guessed = !certain;
                body.relations.push(relation);
                body.joins.push((table, f.line, certain));
                continue;
            }
            if setting(&settings, &["POLYMORPHIC"]).is_some() {
                body.relations.push(relation);
                continue;
            }
            let on_delete = setting(&settings, &["CONSTRAINT"]).map(on_delete).unwrap_or_default();
            let references = named(&["REFERENCES", "ASSOCIATION_FOREIGNKEY"]);
            let mut keys = named(&["FOREIGNKEY"]);
            let by_rule = keys.is_empty();
            let key_to = |columns: Vec<String>, class: &str, of_other: Vec<String>| Key {
                guessed: by_rule,
                line: f.line,
                ..foreign(columns, class, of_other, on_delete.clone())
            };
            let is_own = |keys: &[String]| keys.iter().all(|k| fields.iter().any(|g| g.name == k));
            if keys.is_empty() && !to.list {
                let default = [format!("{}ID", f.name), format!("{}Id", f.name)];
                keys = default
                    .into_iter()
                    .filter(|k| fields.iter().any(|g| g.name == k))
                    .take(1)
                    .collect();
            }
            relation.holds_key = !keys.is_empty() && !to.list && is_own(&keys);
            body.relations.push(relation.clone());
            if relation.holds_key {
                // The key is in this table.
                let columns = keys.iter().map(|k| self.column_of(name, k)).collect();
                let of_other = references.iter().map(|r| self.column_of(to.name, r)).collect();
                body.keys.push(key_to(columns, to.written, of_other));
            } else {
                // The key is in the table of the other struct.
                if by_rule {
                    keys = vec![format!("{name}ID")];
                }
                let of_own = references.iter().map(|r| self.column_of(name, r)).collect();
                body.elsewhere
                    .push((to.written.to_string(), key_to(keys, name, of_own)));
            }
        }
    }

    /// The column of a field of a struct: as its tag says, or by the rule.
    fn column_of(&self, name: &str, field: &str) -> String {
        let fields = self.types.struct_fields(name).unwrap_or_default();
        let tag = fields.iter().find(|f| f.name == field).map(|f| f.tag.as_str());
        let settings = gorm_settings(&tag.and_then(|t| tag_value(t, "gorm")).unwrap_or_default());
        match setting(&settings, &["COLUMN"]) {
            Some(column) if !column.is_empty() => column.to_string(),
            _ => snake(field),
        }
    }

    /// The table GORM makes for `many2many:article_tags`.
    fn join_table(
        &self,
        name: &str,
        f: &Field<'a>,
        to: &Type<'a>,
        table: &str,
        own: Vec<String>,
        other: Vec<String>,
    ) -> TableDef {
        let written = |columns: Vec<String>, default: String| match columns.first() {
            Some(first) => (snake(first), true),
            None => (default, false),
        };
        let own = written(own, format!("{}_id", snake(name)));
        // Both ends are the same struct: the field tells them apart.
        let other_end = if to.name == name {
            singular(&snake(f.name))
        } else {
            snake(to.name)
        };
        let other = written(other, format!("{other_end}_id"));
        let column = |(column, certain): &(String, bool), of: &str| ColumnDef {
            name: column.clone(),
            data_type: self.type_of_id(of),
            nullable: Some(false),
            certain: *certain,
            line: f.line,
            ..ColumnDef::default()
        };
        let pointer = |(column, certain): &(String, bool), class: &str| Key {
            guessed: !certain,
            ..foreign(vec![column.clone()], class, Vec::new(), String::new())
        };
        TableDef {
            name: name_of_join_table(table).0,
            columns: vec![column(&own, name), column(&other, to.name)],
            keys: vec![
                Key {
                    guessed: !(own.1 && other.1),
                    ..primary(vec![own.0.clone(), other.0.clone()])
                },
                pointer(&own, name),
                pointer(&other, to.written),
            ],
            if_missing: true,
            ..TableDef::default()
        }
    }

    /// The type of the field `ID` of a struct of this file, "" when it is not here.
    fn type_of_id(&self, name: &str) -> String {
        let fields = self.types.struct_fields(name).unwrap_or_default();
        if let Some(id) = fields.iter().find(|f| f.name == "ID") {
            let settings = gorm_settings(&tag_value(&id.tag, "gorm").unwrap_or_default());
            return one_line(setting(&settings, &["TYPE"]).unwrap_or(id.type_text));
        }
        let has_model = fields.iter().any(|f| f.embedded && f.type_text == "gorm.Model");
        if has_model {
            "uint".to_string()
        } else {
            String::new()
        }
    }

    // -----------------------------------------------------------------------
    // bun and xorm
    // -----------------------------------------------------------------------

    fn bun_fields(&self, name: &str, body: &mut Body) {
        let Some(fields) = self.types.struct_fields(name) else {
            return;
        };
        for f in fields {
            let tag = tag_value(&f.tag, "bun").unwrap_or_default();
            let options = split_outside(&tag, |c| c == ',');
            let first = options.first().map(|o| o.trim()).unwrap_or("");
            if first == "-" || (f.embedded && f.name == "BaseModel") {
                continue;
            }
            if f.embedded {
                body.includes
                    .extend(f.type_.filter(Type::may_be_model).map(|t| t.written.to_string()));
                continue;
            }
            if !is_exported(f.name) {
                continue;
            }
            let option = |key: &str| options.iter().find_map(|o| o.trim().strip_prefix(key));
            let has = |key: &str| options.iter().skip(1).any(|o| o.trim() == key);
            if let Some(relation) = option("rel:") {
                // `join:team_id=id`: the key is in this table only here.
                let join = option("join:").and_then(|j| j.split_once('='));
                if let (true, Some((own, other)), Some(to)) = (relation == "belongs-to", join, f.type_) {
                    let other = vec![other.trim().to_string()];
                    body.keys.push(Key {
                        // bun reads by it, and makes a key only when it is asked to.
                        guessed: true,
                        line: f.line,
                        ..foreign(vec![own.trim().to_string()], to.written, other, String::new())
                    });
                }
                continue;
            }
            if option("m2m:").is_some() || has("scanonly") || option("embed:").is_some() {
                continue;
            }
            let written = !first.is_empty() && !first.contains(':');
            let column = if written { first.to_string() } else { snake(f.name) };
            let not_null = has("notnull") || has("pk");
            body.columns.push(ColumnDef {
                file: String::new(),
                name: column.clone(),
                field: other_name(f.name, &column),
                data_type: one_line(option("type:").unwrap_or(f.type_text)),
                nullable: nullable(f, not_null),
                default: option("default:").map(str::to_string),
                generated: has("autoincrement") || has("identity"),
                certain: written,
                line: f.line,
                comment: String::new(),
            });
            if has("pk") {
                add_primary(body, &column);
            }
            if has("unique") {
                body.keys.push(one_column(KeyKind::Unique, &column));
            } else if let Some(group) = option("unique:") {
                add_part(body, KeyKind::Unique, group, 0, &column);
            }
        }
    }

    fn xorm_fields(&self, name: &str, body: &mut Body) {
        let Some(fields) = self.types.struct_fields(name) else {
            return;
        };
        for f in fields {
            let tag = tag_value(&f.tag, "xorm").unwrap_or_default();
            let words: Vec<String> = split_outside(&tag, char::is_whitespace)
                .into_iter()
                .filter(|w| !w.is_empty())
                .collect();
            let has = |word: &str| words.iter().any(|w| w.eq_ignore_ascii_case(word));
            if has("-") {
                continue;
            }
            if f.embedded || has("extends") {
                body.includes
                    .extend(f.type_.filter(Type::may_be_model).map(|t| t.written.to_string()));
                continue;
            }
            if !is_exported(f.name) {
                continue;
            }
            let mut column = None;
            let mut data_type = None;
            let mut default = None;
            let mut keys: Vec<(KeyKind, String)> = Vec::new();
            let mut comment = String::new();
            let mut not_null = has("pk") || has("notnull");
            let mut at = 0;
            while at < words.len() {
                let word = words[at].as_str();
                let lower = word.to_ascii_lowercase();
                let (head, inside) = match word.split_once('(') {
                    Some((head, rest)) => (
                        head.to_ascii_lowercase(),
                        rest.trim_end_matches(')').trim_matches('\'').to_string(),
                    ),
                    None => (lower.clone(), String::new()),
                };
                match head.as_str() {
                    _ if word.starts_with('\'') => column = Some(word.trim_matches('\'').to_string()),
                    "unique" => keys.push((KeyKind::Unique, inside)),
                    "index" => keys.push((KeyKind::Index, inside)),
                    "comment" => comment = inside,
                    "default" => {
                        at += 1;
                        default = words.get(at).cloned();
                    }
                    "not" => {
                        not_null = true;
                        at += 1;
                    }
                    "pk" | "autoincr" | "null" | "notnull" | "created" | "updated" | "deleted" | "version" | "utc"
                    | "local" | "json" | "<-" | "->" | "nocache" | "cache" => {}
                    _ if is_sql_type(&head) => data_type = Some(word.to_string()),
                    _ => column = column.or(Some(word.to_string())),
                }
                at += 1;
            }
            let certain = column.is_some();
            let column = column.unwrap_or_else(|| snake_of_xorm(f.name));
            let is_id = tag.is_empty() && f.name == "Id" && f.type_text == "int64";
            body.columns.push(ColumnDef {
                file: String::new(),
                name: column.clone(),
                field: other_name(f.name, &column),
                data_type: data_type.unwrap_or_else(|| one_line(f.type_text)),
                nullable: nullable(f, not_null || is_id),
                default,
                generated: has("autoincr") || is_id,
                certain,
                line: f.line,
                comment,
            });
            if has("pk") || is_id {
                add_primary(body, &column);
            }
            for (kind, group) in keys {
                if group.is_empty() {
                    body.keys.push(one_column(kind, &column));
                } else {
                    add_part(body, kind, &group, 0, &column);
                }
            }
        }
    }
}

/// GORM takes the name of a join table as it is when it is in small letters, and
/// makes one by its rule otherwise (`UserSpeak` is `user_speaks`).
fn name_of_join_table(written: &str) -> (String, bool) {
    if written.chars().any(char::is_uppercase) {
        (plural(&snake(written)), false)
    } else {
        (written.to_string(), true)
    }
}

/// A tag of bun that only the struct of a table has: its key, or how it relates to
/// others. A row that a query gives back has names of columns only.
fn is_of_bun_table(f: &Field) -> bool {
    let tag = tag_value(&f.tag, "bun").unwrap_or_default();
    let options = split_outside(&tag, |c| c == ',');
    options.iter().any(|o| o.trim() == "pk" || o.trim().starts_with("rel:"))
}

/// Whether a tag of GORM says more than the name of a column.
fn says_more_than_the_name(f: &Field) -> bool {
    let settings = gorm_settings(&tag_value(&f.tag, "gorm").unwrap_or_default());
    settings
        .iter()
        .any(|(k, _)| !matches!(k.as_str(), "COLUMN" | "-" | "->" | "<-"))
}

/// Packages of types that are stored in one column.
fn is_value_package(of: &Type) -> bool {
    let package = of.written.split('.').next().unwrap_or("");
    let known = |p: &str| {
        matches!(
            p,
            "uuid"
                | "decimal"
                | "datatypes"
                | "pgtype"
                | "null"
                | "zero"
                | "pq"
                | "civil"
                | "ulid"
                | "xid"
                | "soft_delete"
                | "optimisticlock"
                | "pgvector"
                | "bson"
        )
    };
    let mut parts = of.path.rsplit('/');
    known(package) || parts.any(known)
}

fn nullable(f: &Field, not_null: bool) -> Option<bool> {
    if not_null {
        Some(false)
    } else if f.pointer || f.type_.is_some_and(|t| !t.list && is_nullable_type(&t)) {
        Some(true)
    } else {
        None
    }
}

/// The name of the field when the column has another one.
fn other_name(field: &str, column: &str) -> String {
    if field == column {
        String::new()
    } else {
        field.to_string()
    }
}

fn gorm_column(f: &Field, settings: &Settings, prefix: &str, body: &mut Body) {
    let written = setting(settings, &["COLUMN"]).filter(|c| !c.is_empty());
    let name = format!("{prefix}{}", written.map_or_else(|| snake(f.name), str::to_string));
    let is_on = |names: &[&str]| setting(settings, names).is_some_and(|v| !v.eq_ignore_ascii_case("false"));
    let is_primary = is_on(&["PRIMARYKEY", "PRIMARY_KEY"]);
    let size = setting(settings, &["SIZE"]).filter(|s| !s.is_empty());
    let data_type = match (setting(settings, &["TYPE"]).filter(|t| !t.is_empty()), size) {
        (Some(of), _) => one_line(of),
        (None, Some(size)) => format!("{}({size})", one_line(f.type_text)),
        (None, None) => one_line(f.type_text),
    };
    body.columns.push(ColumnDef {
        file: String::new(),
        name: name.clone(),
        field: other_name(f.name, &name),
        data_type,
        nullable: nullable(f, is_on(&["NOT NULL", "NOTNULL"]) || is_primary),
        default: setting(settings, &["DEFAULT"]).map(str::to_string),
        generated: is_on(&["AUTOINCREMENT", "AUTO_INCREMENT"]),
        certain: written.is_some(),
        line: f.line,
        comment: setting(settings, &["COMMENT"]).unwrap_or("").to_string(),
    });
    if is_primary {
        add_primary(body, &name);
    }
    if is_on(&["UNIQUE"]) {
        body.keys.push(one_column(KeyKind::Unique, &name));
    }
    for (key, value) in settings {
        match key.as_str() {
            "INDEX" => gorm_index(body, KeyKind::Index, value, &name),
            "UNIQUEINDEX" | "UNIQUE_INDEX" => gorm_index(body, KeyKind::Unique, value, &name),
            "CHECK" => {
                // `check:name_checker,name <> 'x'` or only the condition.
                let (title, condition) = match value.split_once(',') {
                    Some((title, rest)) if title.chars().all(|c| c.is_alphanumeric() || c == '_') => (title, rest),
                    _ => ("", value.as_str()),
                };
                body.keys.push(Key {
                    kind: KeyKind::Check,
                    name: title.to_string(),
                    condition: condition.trim().to_string(),
                    ..Key::default()
                });
            }
            _ => {}
        }
    }
}

/// `index`, `index:idx_name,unique,priority:2,where:age > 10`.
fn gorm_index(body: &mut Body, kind: KeyKind, value: &str, column: &str) {
    let mut options = value.split(',').map(str::trim);
    let title = options.next().unwrap_or("").to_string();
    let mut kind = kind;
    let mut priority = 10;
    let mut condition = String::new();
    for option in options {
        let (name, value) = option.split_once(':').unwrap_or((option, ""));
        match name.to_ascii_lowercase().as_str() {
            "unique" => kind = KeyKind::Unique,
            "class" if value.eq_ignore_ascii_case("unique") => kind = KeyKind::Unique,
            "priority" => priority = value.trim().parse().unwrap_or(priority),
            "where" => condition = value.to_string(),
            _ => {}
        }
    }
    if title.is_empty() {
        body.keys.push(Key {
            condition,
            ..one_column(kind, column)
        });
        return;
    }
    add_part(body, kind, &title, priority, column);
    if let Some(key) = body.keys.iter_mut().find(|k| k.name == title) {
        if key.condition.is_empty() {
            key.condition = condition;
        }
    }
}

/// Adds a column to the key of a name, which several fields can share.
fn add_part(body: &mut Body, kind: KeyKind, name: &str, priority: i64, column: &str) {
    let part = body.parts.entry(name.to_string()).or_default();
    if part.is_empty() {
        body.keys.push(Key {
            kind,
            name: name.to_string(),
            ..Key::default()
        });
    }
    part.push((priority, column.to_string()));
}

fn add_primary(body: &mut Body, column: &str) {
    match body.keys.iter_mut().find(|k| k.kind == KeyKind::Primary) {
        Some(key) => key.columns.push(column.to_string()),
        None => body.keys.push(primary(vec![column.to_string()])),
    }
}

fn primary(columns: Vec<String>) -> Key {
    Key {
        kind: KeyKind::Primary,
        columns,
        ..Key::default()
    }
}

fn one_column(kind: KeyKind, column: &str) -> Key {
    Key {
        kind,
        columns: vec![column.to_string()],
        ..Key::default()
    }
}

fn foreign(columns: Vec<String>, class: &str, of_other: Vec<String>, on_delete: String) -> Key {
    Key {
        kind: KeyKind::Foreign,
        columns,
        to: Some(Reference {
            table: class.to_string(),
            by_type: true,
            columns: of_other,
            on_delete,
        }),
        ..Key::default()
    }
}

/// `set null` of `OnUpdate:CASCADE,OnDelete:SET NULL`.
fn on_delete(constraint: &str) -> String {
    constraint
        .split(',')
        .filter_map(|c| c.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("ondelete"))
        .map(|(_, what)| one_line(what).to_lowercase())
        .unwrap_or_default()
}

/// What `gorm.Model` gives to a struct that embeds it.
fn gorm_model() -> SchemaOp {
    let column = |name: &str, field: &str, data_type: &str, nullable: Option<bool>| ColumnDef {
        name: name.to_string(),
        field: field.to_string(),
        data_type: data_type.to_string(),
        nullable,
        generated: name == "id",
        certain: true,
        ..ColumnDef::default()
    };
    SchemaOp::Mixin {
        type_name: "gorm.Model".to_string(),
        columns: vec![
            column("id", "ID", "uint", Some(false)),
            column("created_at", "CreatedAt", "time.Time", None),
            column("updated_at", "UpdatedAt", "time.Time", None),
            column("deleted_at", "DeletedAt", "gorm.DeletedAt", Some(true)),
        ],
        keys: vec![
            primary(vec!["id".to_string()]),
            one_column(KeyKind::Index, "deleted_at"),
        ],
        includes: Vec::new(),
        relations: Vec::new(),
    }
}

fn is_sql_type(word: &str) -> bool {
    matches!(
        word,
        "bit"
            | "tinyint"
            | "smallint"
            | "mediumint"
            | "int"
            | "integer"
            | "bigint"
            | "char"
            | "varchar"
            | "nchar"
            | "nvarchar"
            | "tinytext"
            | "text"
            | "mediumtext"
            | "longtext"
            | "ntext"
            | "binary"
            | "varbinary"
            | "date"
            | "datetime"
            | "time"
            | "timestamp"
            | "timestampz"
            | "timestamptz"
            | "real"
            | "float"
            | "double"
            | "decimal"
            | "numeric"
            | "money"
            | "blob"
            | "tinyblob"
            | "mediumblob"
            | "longblob"
            | "bytea"
            | "bool"
            | "boolean"
            | "serial"
            | "bigserial"
            | "enum"
            | "set"
            | "jsonb"
            | "uuid"
            | "clob"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_a_gorm_tag() {
        let settings = gorm_settings(r"column:id; not null ;default:'a\;b';check:x > 1;;");
        let want = [
            ("COLUMN", "id"),
            ("NOT NULL", ""),
            ("DEFAULT", "'a;b'"),
            ("CHECK", "x > 1"),
        ];
        let want: Settings = want.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(settings, want);
    }

    #[test]
    fn texts_are_split_outside_of_parentheses() {
        assert_eq!(
            split_outside("id,type:numeric(10,2),default:'a,b'", |c| c == ','),
            ["id", "type:numeric(10,2)", "default:'a,b'"]
        );
        assert_eq!(
            split_outside(")),(", |c| c == ','),
            [")),(".split_once(',').unwrap().0, "("]
        );
    }
}
