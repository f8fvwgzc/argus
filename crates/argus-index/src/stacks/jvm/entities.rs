//! Tables described by classes: the entities of JPA and Hibernate, and those of
//! Spring Data JDBC and R2DBC.
//!
//! A name that is written is taken as it stands. One that is not is made with
//! Spring's naming rule and marked as not certain: a project can set another
//! rule, or rename everything. The rule changes written names too, so a written
//! `orderItem` is not certain either.

use super::routes::Path;
use super::syntax::{self, last_segment, Annotation, Class, ClassKind, Field, Type};
use super::{spring_name, Place, Reader};
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use tree_sitter::Node;

const JPA: &[&str] = &["jakarta.persistence", "javax.persistence"];
const HIBERNATE: &[&str] = &["org.hibernate.annotations"];
const RELATIONAL: &[&str] = &["org.springframework.data.relational.core.mapping"];
const SPRING_DATA: &[&str] = &["org.springframework.data.annotation"];

/// Base classes of libraries that bring a generated `id`.
const WITH_ID: &[(&str, &str)] = &[
    ("io.quarkus.hibernate.orm.panache", "PanacheEntity"),
    ("io.quarkus.hibernate.orm.panache.kotlin", "PanacheEntity"),
    ("org.springframework.data.jpa.domain", "AbstractPersistable"),
    ("org.springframework.data.jpa.domain", "AbstractAuditable"),
];

/// A field or getter that is stored.
struct Member<'a> {
    name: String,
    ty: Option<Type<'a>>,
    ty_text: String,
    annotations: Vec<Annotation<'a>>,
    line: i64,
    node: Node<'a>,
}

/// What the members of a class say about its table.
#[derive(Default)]
struct Parts {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    primary: Vec<String>,
    includes: Vec<String>,
    /// Tables of their own: between two classes, or for a list of values.
    tables: Vec<(TableDef, bool, (i64, i64))>,
    /// What could not be read, and where.
    unread: Vec<(String, (i64, i64))>,
    /// Columns this class gives to the table of another one.
    elsewhere: Vec<Elsewhere>,
    /// Relations whose columns are the id (`@MapsId`): the field of the id they
    /// stand for, "" for the whole of it, and their columns.
    shared_id: Vec<(String, Vec<String>)>,
}

struct Elsewhere {
    class: String,
    columns: Vec<ColumnDef>,
    key: Key,
    lines: (i64, i64),
}

/// A class with the columns of a table.
struct Entity<'n> {
    /// The table, and whether its name is certain.
    table: (String, bool),
    class: &'n str,
    /// What JPA calls it, which is in the names it makes.
    name: &'n str,
}

impl<'a> Reader<'a> {
    fn jpa<'s>(&'s self, a: &'s Annotation<'a>) -> Option<&'s str> {
        self.imports.from(a.name, JPA)
    }

    pub(super) fn find<'s>(
        &self,
        annotations: &'s [Annotation<'a>],
        packages: &[&str],
        name: &str,
    ) -> Option<&'s Annotation<'a>> {
        annotations
            .iter()
            .find(|a| self.imports.from(a.name, packages) == Some(name))
    }

    /// Reads a class that describes a table, or columns of one.
    pub(super) fn entity(&mut self, class: &Class<'a>, at: &Place<'a>, classes: &[Class<'a>]) {
        if matches!(class.kind, ClassKind::Interface | ClassKind::Annotation) {
            return;
        }
        let lines = self.src.lines(class.node);
        let source = SchemaSource::Model;
        if self.find(&class.annotations, JPA, "Entity").is_some() {
            return self.jpa_entity(class, at, classes);
        }
        let gives_columns = ["MappedSuperclass", "Embeddable"]
            .iter()
            .any(|n| self.find(&class.annotations, JPA, n).is_some());
        if gives_columns {
            let parts = self.parts(class, at, class.name, classes);
            let mut keys = parts.keys;
            keys.splice(0..0, primary_key(&parts.primary));
            let mut includes = self.bases_with_columns(class);
            includes.extend(parts.includes);
            let op = SchemaOp::Mixin {
                type_name: class.name.to_string(),
                columns: parts.columns,
                keys,
                includes,
                relations: Vec::new(),
            };
            self.site(at.id, lines, source, true, op);
            for (why, lines) in parts.unread {
                self.unread(at, why, lines);
            }
            return;
        }
        if let Some(table) = self.find(&class.annotations, RELATIONAL, "Table") {
            let name = self.text_of(table, &["name", "value"], at);
            let (name, sure) = named(name, class.name);
            let schema = self.text_of(table, &["schema"], at);
            let table = with_schema((name, sure), schema);
            let def = self.relational_table(class, at, &table.0);
            let op = SchemaOp::CreateTable(def);
            self.site(at.id, lines, source, table.1, op);
            self.table_model(at, &table, lines);
        }
    }

    pub(super) fn unread(&mut self, at: &Place<'a>, why: String, lines: (i64, i64)) {
        let op = SchemaOp::Unread {
            table: String::new(),
            why,
        };
        self.site(at.id, lines, SchemaSource::Model, false, op);
    }

    pub(super) fn table_model(&mut self, at: &Place<'a>, table: &(String, bool), lines: (i64, i64)) {
        self.fact(
            (at.id, (lines.0, lines.0)),
            fact::TABLE_MODEL,
            &table.0,
            "",
            table.1,
            "",
        );
    }

    /// The text of an argument, `None` when it is not written or empty.
    pub(super) fn text_of(&self, a: &Annotation<'a>, names: &[&str], at: &Place<'a>) -> Option<Path> {
        let by_position = names.contains(&"value");
        let arg = names
            .iter()
            .find_map(|n| a.args.iter().find(|arg| arg.name == *n))
            .or_else(|| a.args.iter().find(|arg| by_position && arg.name.is_empty()))?;
        let value = self.annotation_text(arg.value, at.frame);
        let key = value.key().replace(['`', '"'], "");
        (!key.trim().is_empty()).then(|| Path::new(key.trim(), value.literal()))
    }

    // -----------------------------------------------------------------------
    // JPA
    // -----------------------------------------------------------------------

    fn jpa_entity(&mut self, class: &Class<'a>, at: &Place<'a>, classes: &[Class<'a>]) {
        let lines = self.src.lines(class.node);
        if self.find(&class.annotations, HIBERNATE, "Subselect").is_some() {
            return self.unread(
                at,
                format!("{} is read from a query, not from a table", class.name),
                lines,
            );
        }
        let source = SchemaSource::Model;
        let table = self.table_name(class, at);
        let written = self.find(&class.annotations, JPA, "Table").cloned();
        let has_name = written
            .as_ref()
            .is_some_and(|t| self.text_of(t, &["name"], at).is_some());
        let entity_name = self.entity_name(class, at);
        let mut parts = self.parts(class, at, &entity_name, classes);
        let mut keys = Vec::new();
        if let Some(t) = &written {
            keys = self.table_keys(t, at);
        }

        // A class below another entity may have no table of its own.
        let root = self.root_entity(class, classes);
        if let Some((root, strategy)) = root.filter(|_| !has_name) {
            let place = Place {
                id: at.id,
                frame: self.class_frames[root],
            };
            let of_root = self.table_name(&classes[root], &place);
            if strategy == Strategy::Single {
                self.table_model(at, &of_root, lines);
                keys.extend(std::mem::take(&mut parts.keys));
                return self.parts_of_base(classes[root].name, keys, parts, at, lines);
            }
        }
        let extends = class.bases.iter().find(|b| b.is_class).map(|b| b.ty.name.clone());
        let below = extends.filter(|_| self.find(&class.annotations, JPA, "DiscriminatorValue").is_some());
        if let Some(base) = below.filter(|_| !has_name && root.is_none()) {
            // It is in another file, with its table.
            keys.extend(std::mem::take(&mut parts.keys));
            return self.parts_of_base(&base, keys, parts, at, lines);
        }

        let mut includes = match root {
            // The columns of the class above are in its own table.
            Some((_, Strategy::Joined)) => Vec::new(),
            _ => self.bases_with_columns(class),
        };
        includes.append(&mut parts.includes);
        self.library_id(class, &mut parts);
        self.joined_id(class, at, &mut parts);
        let mut all_keys = primary_key(&parts.primary);
        all_keys.append(&mut parts.keys);
        all_keys.append(&mut keys);
        let def = TableDef {
            name: table.0.clone(),
            type_name: class.name.to_string(),
            columns: parts.columns,
            keys: all_keys,
            includes,
            if_missing: false,
            comment: self
                .find(&class.annotations, HIBERNATE, "Comment")
                .and_then(|c| self.text_of(c, &["value"], at))
                .map_or(String::new(), |c| c.key),
            relations: Vec::new(),
        };
        self.site(at.id, lines, source, table.1, SchemaOp::CreateTable(def));
        self.table_model(at, &table, lines);
        self.beside_the_table(parts.tables, parts.unread, parts.elsewhere, at);
    }

    /// The fields of a class whose rows are in the table of the class it
    /// extends.
    fn parts_of_base(&mut self, base: &str, keys: Vec<Key>, parts: Parts, at: &Place<'a>, lines: (i64, i64)) {
        if !(parts.columns.is_empty() && keys.is_empty()) {
            let op = SchemaOp::OfType {
                type_name: base.to_string(),
                columns: parts.columns,
                keys,
            };
            self.site(at.id, lines, SchemaSource::Model, true, op);
        }
        self.beside_the_table(parts.tables, parts.unread, parts.elsewhere, at);
    }

    /// What the fields of a class say about other tables than its own.
    fn beside_the_table(
        &mut self,
        tables: Vec<(TableDef, bool, (i64, i64))>,
        unread: Vec<(String, (i64, i64))>,
        elsewhere: Vec<Elsewhere>,
        at: &Place<'a>,
    ) {
        for (def, sure, lines) in tables {
            self.site(at.id, lines, SchemaSource::Model, sure, SchemaOp::CreateTable(def));
        }
        for (why, lines) in unread {
            self.unread(at, why, lines);
        }
        for other in elsewhere {
            let op = SchemaOp::OfType {
                type_name: other.class,
                columns: other.columns,
                keys: vec![other.key],
            };
            self.site(at.id, other.lines, SchemaSource::Model, true, op);
        }
    }

    /// The name JPA knows an entity by.
    fn entity_name(&self, class: &Class<'a>, at: &Place<'a>) -> String {
        self.find(&class.annotations, JPA, "Entity")
            .and_then(|e| self.text_of(e, &["name", "value"], at))
            .map_or(class.name.to_string(), |n| n.key)
    }

    fn table_name(&self, class: &Class<'a>, at: &Place<'a>) -> (String, bool) {
        let written = self.find(&class.annotations, JPA, "Table");
        let name = written.and_then(|t| self.text_of(t, &["name"], at));
        let schema = written.and_then(|t| self.text_of(t, &["schema"], at));
        with_schema(named(name, &self.entity_name(class, at)), schema)
    }

    /// The topmost entity above a class and how the classes below it are
    /// stored, as far as both are in this file.
    fn root_entity(&self, class: &Class<'a>, classes: &[Class<'a>]) -> Option<(usize, Strategy)> {
        let mut root = None;
        let mut current = class;
        for _ in 0..16 {
            let Some(base) = current.bases.iter().find(|b| b.is_class) else {
                break;
            };
            let Some(&index) = self.class_names.get(base.ty.name.as_str()) else {
                break;
            };
            current = &classes[index];
            if self.find(&current.annotations, JPA, "Entity").is_some() {
                root = Some(index);
            }
        }
        let root = root?;
        let written = self
            .find(&classes[root].annotations, JPA, "Inheritance")
            .and_then(|a| a.arg(&["strategy"]))
            .map_or("", |s| last_segment(syntax::slice(s, self.text)));
        let strategy = match written {
            "JOINED" => Strategy::Joined,
            "TABLE_PER_CLASS" => Strategy::PerClass,
            _ => Strategy::Single,
        };
        Some((root, strategy))
    }

    /// The class it extends: if that one is marked to give its columns, the
    /// table has them too.
    pub(super) fn bases_with_columns(&self, class: &Class<'a>) -> Vec<String> {
        class
            .bases
            .iter()
            .filter(|b| b.is_class && self.library_base(&b.ty.name).is_none())
            .map(|b| b.ty.name.clone())
            .collect()
    }

    fn library_base(&self, name: &str) -> Option<&'static str> {
        WITH_ID
            .iter()
            .find(|(package, base)| self.imports.from(name, &[*package]) == Some(*base))
            .map(|(_, base)| *base)
    }

    fn library_id(&self, class: &Class<'a>, parts: &mut Parts) {
        let has_base = class.bases.iter().any(|b| self.library_base(&b.ty.name).is_some());
        if !has_base || !parts.primary.is_empty() {
            return;
        }
        let of_base = ColumnDef {
            name: "id".to_string(),
            data_type: "Long".to_string(),
            nullable: Some(false),
            generated: true,
            certain: true,
            line: self.src.lines(class.node).0,
            ..ColumnDef::default()
        };
        parts.columns.insert(0, of_base);
        parts.primary.push("id".to_string());
    }

    /// `@PrimaryKeyJoinColumn(name = "owner_id")` on a class below another
    /// entity: its id points at the table above.
    fn joined_id(&self, class: &Class<'a>, at: &Place<'a>, parts: &mut Parts) {
        let Some(join) = self.find(&class.annotations, JPA, "PrimaryKeyJoinColumn") else {
            return;
        };
        let (Some(name), Some(base)) = (
            self.text_of(join, &["name"], at),
            class.bases.iter().find(|b| b.is_class),
        ) else {
            return;
        };
        let (name, certain) = named(Some(name), "");
        parts.columns.insert(
            0,
            ColumnDef {
                name: name.clone(),
                data_type: base.ty.name.clone(),
                nullable: Some(false),
                certain,
                line: self.src.lines(join.node).0,
                ..ColumnDef::default()
            },
        );
        parts.primary = vec![name.clone()];
        parts.keys.push(foreign(vec![name], &base.ty.name, Vec::new()));
    }

    /// `uniqueConstraints` and `indexes` of `@Table`.
    fn table_keys(&self, table: &Annotation<'a>, at: &Place<'a>) -> Vec<Key> {
        let mut keys = Vec::new();
        let nested = |name: &str| {
            table
                .arg(&[name])
                .map_or(Vec::new(), |v| syntax::nested_annotations(v, self.text))
        };
        for unique in nested("uniqueConstraints") {
            let columns = unique.values(&["columnNames"], self.text);
            keys.push(Key {
                kind: KeyKind::Unique,
                name: self.text_of(&unique, &["name"], at).map_or(String::new(), |n| n.key),
                columns: columns
                    .into_iter()
                    .map(|c| self.annotation_text(c, at.frame).key())
                    .collect(),
                line: self.src.lines(unique.node).0,
                ..Key::default()
            });
        }
        for index in nested("indexes") {
            let list = self
                .text_of(&index, &["columnList"], at)
                .map_or(String::new(), |l| l.key);
            keys.push(Key {
                kind: match index.flag("unique", self.text) {
                    Some(true) => KeyKind::Unique,
                    _ => KeyKind::Index,
                },
                name: self.text_of(&index, &["name"], at).map_or(String::new(), |n| n.key),
                columns: list.split(',').map(without_order).filter(|c| !c.is_empty()).collect(),
                line: self.src.lines(index.node).0,
                ..Key::default()
            });
        }
        keys
    }

    /// The fields of a class, or its getters when those have the annotations.
    fn members(&self, class: &Class<'a>) -> Vec<Member<'a>> {
        let marked = |annotations: &[Annotation<'a>]| annotations.iter().any(|a| self.jpa(a).is_some());
        let by_access = self
            .find(&class.annotations, JPA, "Access")
            .and_then(|a| a.arg(&["value"]))
            .map(|v| last_segment(syntax::slice(v, self.text)) == "PROPERTY");
        let on_getters = class
            .methods
            .iter()
            .any(|m| getter(m.name).is_some() && marked(&m.annotations));
        let on_fields = class.fields.iter().any(|f| marked(&f.annotations));
        if by_access.unwrap_or(on_getters && !on_fields) {
            return class
                .methods
                .iter()
                .filter(|m| !m.is_static && !m.has_parameters)
                .filter_map(|m| {
                    Some(Member {
                        name: getter(m.name)?,
                        ty: m.returns.clone(),
                        ty_text: m.returns_text.clone(),
                        annotations: m.annotations.clone(),
                        line: m.node.child_by_field_name("name").map_or(0, |n| self.src.lines(n).0),
                        node: m.node,
                    })
                })
                .collect();
        }
        class
            .fields
            .iter()
            .filter(|f| self.is_stored(f) || (marked(&f.annotations) && !f.is_static))
            .map(|f| Member {
                name: f.name.trim_matches('`').to_string(),
                ty: f.ty.clone(),
                ty_text: self.type_text(f),
                annotations: f.annotations.clone(),
                line: f.line,
                node: f.node,
            })
            .collect()
    }

    /// The type of a field as it is written, or the one of its first value.
    pub(super) fn type_text(&self, f: &Field<'a>) -> String {
        let Some(value) = f.value.filter(|_| f.ty.is_none()) else {
            return f.ty_text.clone();
        };
        let written = syntax::slice(value, self.text);
        match value.kind() {
            "string_literal" | "multiline_string_literal" => "String".to_string(),
            "number_literal" if written.ends_with('L') => "Long".to_string(),
            "number_literal" if written.bytes().all(|b| b.is_ascii_digit()) => "Int".to_string(),
            _ if matches!(written, "true" | "false") => "Boolean".to_string(),
            _ => super::scope::made_type(value, self.text).unwrap_or_default(),
        }
    }

    fn is_stored(&self, f: &Field<'a>) -> bool {
        // A Java constant, and Kotlin's `by lazy { }` and properties with a getter.
        !f.is_static && !f.is_transient && !f.is_computed
    }

    fn parts(&self, class: &Class<'a>, at: &Place<'a>, entity: &str, classes: &[Class<'a>]) -> Parts {
        let mut parts = Parts::default();
        let owner = Entity {
            table: self.table_name(class, at),
            class: class.name,
            name: entity,
        };
        for m in self.members(class) {
            self.member(&m, &owner, at, classes, &mut parts);
        }
        share_id(&mut parts);
        merge_columns(&mut parts);
        parts
    }

    fn member(&self, m: &Member<'a>, owner: &Entity<'_>, at: &Place<'a>, classes: &[Class<'a>], parts: &mut Parts) {
        let jpa = |name: &str| self.find(&m.annotations, JPA, name);
        let is_transient = m
            .annotations
            .iter()
            .any(|a| last_segment(a.name) == "Transient" && (self.scope.kotlin || self.jpa(a).is_some()));
        // `@Formula` is computed by the query.
        if is_transient || self.find(&m.annotations, HIBERNATE, "Formula").is_some() {
            return;
        }
        for name in ["OneToMany", "ManyToMany"] {
            if let Some(relation) = jpa(name) {
                return self.to_many(m, relation, name == "OneToMany", owner, at, parts);
            }
        }
        if let Some(relation) = jpa("ManyToOne").or_else(|| jpa("OneToOne")) {
            return self.to_one(m, relation, owner, at, parts);
        }
        if jpa("ElementCollection").is_some() {
            return self.collection(m, owner, at, classes, parts);
        }
        let is_id = jpa("EmbeddedId").is_some();
        let ty = m.ty.as_ref().map_or("", |t| t.name.as_str());
        let embeddable = self.embeddable(ty, classes);
        if is_id || jpa("Embedded").is_some() || (embeddable.is_some() && jpa("Convert").is_none()) {
            return self.embedded(m, is_id, at, embeddable, classes, parts);
        }
        self.basic(m, at, parts);
    }

    /// A field with one column.
    fn basic(&self, m: &Member<'a>, at: &Place<'a>, parts: &mut Parts) {
        let column = self.find(&m.annotations, JPA, "Column");
        if let Some(table) = column.and_then(|c| self.text_of(c, &["table"], at)) {
            let why = format!("{} is a column of the secondary table {}", m.name, table.key);
            return parts.unread.push((why, self.src.lines(m.node)));
        }
        let def = self.column(m, column, at);
        if self.find(&m.annotations, JPA, "Id").is_some() {
            parts.primary.push(def.name.clone());
        }
        if column.and_then(|c| c.flag("unique", self.text)) == Some(true) {
            parts.keys.push(Key {
                kind: KeyKind::Unique,
                columns: vec![def.name.clone()],
                line: def.line,
                ..Key::default()
            });
        }
        parts.columns.push(def);
    }

    fn column(&self, m: &Member<'a>, column: Option<&Annotation<'a>>, at: &Place<'a>) -> ColumnDef {
        let written = column.and_then(|c| self.text_of(c, &["name"], at));
        let (name, certain) = named(written, &m.name);
        let definition = column.and_then(|c| self.text_of(c, &["columnDefinition"], at));
        let definition = definition.map(|d| Definition::of(&d.key)).unwrap_or_default();
        let number = |name: &str| column.and_then(|c| c.arg(&[name])).map(|v| syntax::slice(v, self.text));
        let sizes: Vec<&str> = match m.ty.as_ref().map(Type::simple) {
            Some("String" | "CharSequence") => number("length").into_iter().collect(),
            _ => number("precision").into_iter().chain(number("scale")).collect(),
        };
        let data_type = match (definition.data_type.is_empty(), self.vector_type(m), sizes.as_slice()) {
            (false, _, _) => definition.data_type,
            (true, Some(vector), _) => vector,
            (true, None, []) => plain_type(&m.ty_text),
            (true, None, sizes) => format!("{}({})", plain_type(&m.ty_text), sizes.join(", ")),
        };
        let is_id = self.find(&m.annotations, JPA, "Id").is_some();
        let basic = self.find(&m.annotations, JPA, "Basic");
        let nullable = if is_id {
            Some(false)
        } else {
            column
                .and_then(|c| c.flag("nullable", self.text))
                .or(definition.nullable)
                .or_else(|| basic.and_then(|b| b.flag("optional", self.text)))
                .or_else(|| self.is_primitive(m).then_some(false))
        };
        let default = self
            .find(&m.annotations, HIBERNATE, "ColumnDefault")
            .and_then(|d| self.text_of(d, &["value"], at))
            .map(|d| d.key)
            .or(definition.default);
        let comment = self
            .find(&m.annotations, HIBERNATE, "Comment")
            .and_then(|c| self.text_of(c, &["value"], at))
            .map_or(String::new(), |c| c.key);
        ColumnDef {
            file: String::new(),
            field: field_of(&m.name, &name),
            name,
            data_type,
            nullable,
            default,
            generated: self.find(&m.annotations, JPA, "GeneratedValue").is_some(),
            certain,
            line: m.line,
            comment,
        }
    }

    /// `@JdbcTypeCode(SqlTypes.VECTOR)` with `@Array(length = 1536)`: Hibernate
    /// keeps the array in a column of type `vector(1536)`, which pgvector gives.
    /// `SqlTypes.VECTOR_FLOAT32` is the same type. Without a length that is
    /// written as a number the type is `vector`.
    fn vector_type(&self, m: &Member<'a>) -> Option<String> {
        let code = self.find(&m.annotations, HIBERNATE, "JdbcTypeCode")?.arg(&["value"])?;
        let written = syntax::slice(code, self.text);
        let name = match written.rsplit_once('.') {
            // `SqlTypes.VECTOR`, also with the package in front.
            Some((class, name)) if self.imports.from(class, &["org.hibernate.type"]) == Some("SqlTypes") => name,
            Some(_) => return None,
            // `import static org.hibernate.type.SqlTypes.VECTOR`
            None => self.imports.from(written, &["org.hibernate.type.SqlTypes"])?,
        };
        if !matches!(name, "VECTOR" | "VECTOR_FLOAT32") {
            return None;
        }
        let length = self
            .find(&m.annotations, HIBERNATE, "Array")
            .and_then(|a| a.arg(&["length"]))
            // `1_536` is a number too.
            .map(|l| syntax::slice(l, self.text).replace('_', ""))
            .filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()));
        Some(length.map_or("vector".to_string(), |l| format!("vector({l})")))
    }

    /// A type that cannot hold null, which also stands as `NOT NULL` in the
    /// table Hibernate makes.
    fn is_primitive(&self, m: &Member<'a>) -> bool {
        self.is_primitive_type(&m.ty_text)
    }

    /// [`Reader::is_primitive`] of a type as it is written.
    pub(super) fn is_primitive_type(&self, ty_text: &str) -> bool {
        if self.scope.kotlin {
            let names = ["Int", "Long", "Short", "Byte", "Boolean", "Char", "Float", "Double"];
            return names.contains(&ty_text);
        }
        let names = ["int", "long", "short", "byte", "boolean", "char", "float", "double"];
        names.contains(&ty_text)
    }

    /// `@JoinColumn`, written once, several times, or in `@JoinColumns`.
    fn join_columns(&self, annotations: &[Annotation<'a>]) -> Vec<Annotation<'a>> {
        annotations
            .iter()
            .flat_map(|a| match self.jpa(a) {
                Some("JoinColumn") => vec![a.clone()],
                Some("JoinColumns") => a
                    .arg(&["value"])
                    .map_or(Vec::new(), |v| syntax::nested_annotations(v, self.text)),
                _ => Vec::new(),
            })
            .collect()
    }

    /// The class on the other side of a relation.
    fn relation_target(&self, m: &Member<'a>, relation: &Annotation<'a>, many: bool) -> Option<String> {
        if let Some(target) = relation.arg(&["targetEntity"]) {
            return syntax::class_literal(target, self.text).map(str::to_string);
        }
        let ty = m.ty.as_ref()?;
        if !many {
            return Some(ty.name.clone());
        }
        // The element of a list, the value of a map.
        Some(syntax::type_of(*ty.args.last()?, self.text)?.name)
    }

    /// The columns that point at another table, with their key. When a name
    /// follows from a rule the key is a guess too.
    fn pointers(
        &self,
        joins: &[Annotation<'a>],
        default: &str,
        target: &str,
        line: i64,
        at: &Place<'a>,
    ) -> (Vec<ColumnDef>, Key) {
        let mut columns = Vec::new();
        let mut referenced = Vec::new();
        for join in joins {
            let (name, certain) = match self.text_of(join, &["name"], at) {
                Some(name) => named(Some(name), ""),
                None => (default.to_string(), false),
            };
            referenced.extend(self.text_of(join, &["referencedColumnName"], at).map(|r| r.key));
            columns.push(ColumnDef {
                name,
                data_type: target.to_string(),
                nullable: join.flag("nullable", self.text),
                certain,
                line: self.src.lines(join.node).0,
                ..ColumnDef::default()
            });
        }
        if columns.is_empty() {
            columns.push(ColumnDef {
                name: default.to_string(),
                data_type: target.to_string(),
                line,
                ..ColumnDef::default()
            });
        }
        let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        if referenced.len() != names.len() {
            referenced.clear();
        }
        let mut key = foreign(names, target, referenced);
        let named = joins.iter().find_map(|j| {
            let key = syntax::nested_annotations(j.arg(&["foreignKey"])?, self.text);
            self.text_of(key.first()?, &["name"], at)
        });
        key.name = named.map_or(String::new(), |n| n.key);
        key.guessed = columns.iter().any(|c| !c.certain);
        key.line = line;
        (columns, key)
    }

    /// `@ManyToOne` and `@OneToOne`: a column of this table.
    fn to_one(&self, m: &Member<'a>, relation: &Annotation<'a>, owner: &Entity<'_>, at: &Place<'a>, parts: &mut Parts) {
        if relation.arg(&["mappedBy"]).is_some() {
            return;
        }
        let lines = self.src.lines(m.node);
        let Some(target) = self.relation_target(m, relation, false) else {
            let why = format!("the class {} points at is not written", m.name);
            return parts.unread.push((why, lines));
        };
        if let Some(table) = self.find(&m.annotations, JPA, "JoinTable") {
            return self.join_table(m, Some(table), &target, owner, at, parts);
        }
        let joins = self.join_columns(&m.annotations);
        let default = format!("{}_id", spring_name(&m.name));
        let (mut columns, mut key) = self.pointers(&joins, &default, &target, m.line, at);
        if let Some(to) = key.to.as_mut() {
            to.on_delete = self.on_delete(&m.annotations);
        }
        let maps_id = self.find(&m.annotations, JPA, "MapsId");
        let is_id = maps_id.is_some() || self.find(&m.annotations, JPA, "Id").is_some();
        let optional = relation.flag("optional", self.text);
        for (i, column) in columns.iter_mut().enumerate() {
            column.field = field_of(&m.name, &column.name);
            if is_id || (optional == Some(false) && column.nullable.is_none()) {
                column.nullable = Some(false);
            }
            let unique = joins.get(i).and_then(|j| j.flag("unique", self.text));
            if unique == Some(true) {
                parts.keys.push(Key {
                    kind: KeyKind::Unique,
                    columns: vec![column.name.clone()],
                    line: m.line,
                    ..Key::default()
                });
            }
        }
        let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        let is_unique = |k: &Key| k.kind == KeyKind::Unique && k.columns == names;
        if self.jpa(relation) == Some("OneToOne") && !is_id && !parts.keys.iter().any(is_unique) {
            // Hibernate makes one, and nobody has to write it.
            parts.keys.push(Key {
                kind: KeyKind::Unique,
                columns: names.clone(),
                guessed: true,
                line: m.line,
                ..Key::default()
            });
        }
        match maps_id {
            Some(a) => {
                let field = self.text_of(a, &["value"], at).map_or(String::new(), |f| f.key);
                parts.shared_id.push((field, names));
            }
            None if is_id => parts.primary.extend(names),
            None => {}
        }
        parts.columns.append(&mut columns);
        parts.keys.push(key);
    }

    /// Hibernate's `@OnDelete(action = OnDeleteAction.CASCADE)`.
    fn on_delete(&self, annotations: &[Annotation<'a>]) -> String {
        self.find(annotations, HIBERNATE, "OnDelete")
            .and_then(|a| a.arg(&["action"]))
            .map_or(String::new(), |v| {
                last_segment(syntax::slice(v, self.text))
                    .to_lowercase()
                    .replace('_', " ")
            })
    }

    /// `@OneToMany` and `@ManyToMany`: no column here, but maybe a table between
    /// the two, or a column of the other one.
    fn to_many(
        &self,
        m: &Member<'a>,
        relation: &Annotation<'a>,
        one_to_many: bool,
        owner: &Entity<'_>,
        at: &Place<'a>,
        parts: &mut Parts,
    ) {
        if relation.arg(&["mappedBy"]).is_some() {
            return;
        }
        let lines = self.src.lines(m.node);
        let Some(target) = self.relation_target(m, relation, true) else {
            let why = format!("the class of the elements of {} is not written", m.name);
            return parts.unread.push((why, lines));
        };
        let table = self.find(&m.annotations, JPA, "JoinTable");
        let joins = self.join_columns(&m.annotations);
        if !one_to_many || table.is_some() || joins.is_empty() {
            return self.join_table(m, table, &target, owner, at, parts);
        }
        let default = format!("{}_id", spring_name(&m.name));
        let (columns, key) = self.pointers(&joins, &default, owner.class, m.line, at);
        parts.elsewhere.push(Elsewhere {
            class: target,
            columns,
            key,
            lines,
        });
    }

    /// The table between two classes.
    fn join_table(
        &self,
        m: &Member<'a>,
        table: Option<&Annotation<'a>>,
        target: &str,
        owner: &Entity<'_>,
        at: &Place<'a>,
        parts: &mut Parts,
    ) {
        let written = table.and_then(|t| self.text_of(t, &["name"], at));
        let default = format!("{}_{}", last_segment(&owner.table.0), m.name);
        let schema = table.and_then(|t| self.text_of(t, &["schema"], at));
        let (name, sure) = with_schema(named(written, &default), schema);
        let side = |name: &str| {
            table
                .and_then(|t| t.arg(&[name]))
                .map_or(Vec::new(), |v| syntax::nested_annotations(v, self.text))
        };
        let own = format!("{}_id", spring_name(owner.name));
        let other = format!("{}_id", spring_name(&m.name));
        let (mut columns, to_owner) = self.pointers(&side("joinColumns"), &own, owner.class, m.line, at);
        let (more, to_target) = self.pointers(&side("inverseJoinColumns"), &other, target, m.line, at);
        columns.extend(more);
        let def = TableDef {
            name,
            columns,
            keys: vec![to_owner, to_target],
            ..TableDef::default()
        };
        parts.tables.push((def, sure, self.src.lines(m.node)));
    }

    /// `@ElementCollection`: a table with one row for each value.
    fn collection(&self, m: &Member<'a>, owner: &Entity<'_>, at: &Place<'a>, classes: &[Class<'a>], parts: &mut Parts) {
        let table = self.find(&m.annotations, JPA, "CollectionTable");
        let written = table.and_then(|t| self.text_of(t, &["name"], at));
        let schema = table.and_then(|t| self.text_of(t, &["schema"], at));
        let default = format!("{}_{}", owner.name, m.name);
        let (name, sure) = with_schema(named(written, &default), schema);
        let joins = table
            .and_then(|t| t.arg(&["joinColumns"]))
            .map_or(Vec::new(), |v| syntax::nested_annotations(v, self.text));
        let own = format!("{}_id", spring_name(owner.name));
        let (mut columns, key) = self.pointers(&joins, &own, owner.class, m.line, at);
        let mut includes = Vec::new();
        let args = m.ty.as_ref().map_or(&[][..], |t| t.args.as_slice());
        let types: Vec<Type<'a>> = args.iter().filter_map(|t| syntax::type_of(*t, self.text)).collect();
        if let [key, _] = types.as_slice() {
            let written = self
                .find(&m.annotations, JPA, "MapKeyColumn")
                .and_then(|c| self.text_of(c, &["name"], at));
            let (name, certain) = named(written, &format!("{}_KEY", m.name));
            columns.push(ColumnDef {
                name,
                data_type: key.name.clone(),
                certain,
                line: m.line,
                ..ColumnDef::default()
            });
        }
        if let Some(value) = types.last() {
            let column = self.find(&m.annotations, JPA, "Column");
            let embeddable = self.embeddable(&value.name, classes);
            if embeddable.is_some() || (column.is_none() && !is_basic(&value.name)) {
                includes.push(value.name.clone());
            } else {
                let element = Member {
                    name: m.name.clone(),
                    ty: Some(value.clone()),
                    ty_text: value.name.clone(),
                    annotations: Vec::new(),
                    line: m.line,
                    node: m.node,
                };
                columns.push(self.column(&element, column, at));
            }
        }
        let def = TableDef {
            name,
            columns,
            keys: vec![key],
            includes,
            ..TableDef::default()
        };
        parts.tables.push((def, sure, self.src.lines(m.node)));
    }

    /// `@Embedded`: the columns of another class are in this table.
    fn embedded(
        &self,
        m: &Member<'a>,
        is_id: bool,
        at: &Place<'a>,
        embeddable: Option<&Class<'a>>,
        classes: &[Class<'a>],
        parts: &mut Parts,
    ) {
        let Some(ty) = &m.ty else { return };
        let overrides = self.overrides(&m.annotations, at);
        let lines = self.src.lines(m.node);
        // Read here when its columns are renamed or are the key; a class that
        // holds itself would not end.
        let here = embeddable.filter(|_| (is_id || !overrides.is_empty()) && parts.columns.len() < 10_000);
        if let Some(class) = here {
            let place = Place {
                id: at.id,
                frame: self.frame_of(class, at),
            };
            for inner in self.members(class) {
                let inner_class = inner.ty.as_ref().map_or("", |t| t.name.as_str());
                let nested = self.embeddable(inner_class, classes);
                if nested.is_some() || inner.annotations.iter().any(|a| self.is_relation(a)) {
                    let why = format!("{}.{} is in the table under names not read", class.name, inner.name);
                    parts.unread.push((why, lines));
                    continue;
                }
                let renamed = overrides.iter().find(|(field, _)| *field == inner.name);
                let column = renamed
                    .map(|(_, c)| c.clone())
                    .or_else(|| self.find(&inner.annotations, JPA, "Column").cloned());
                let mut def = self.column(&inner, column.as_ref(), &place);
                if is_id {
                    def.nullable = Some(false);
                    parts.primary.push(def.name.clone());
                }
                parts.columns.push(def);
            }
            return;
        }
        if overrides.is_empty() {
            parts.includes.push(ty.name.clone());
            if is_id {
                let why = format!("the primary key is the columns of {}", ty.name);
                parts.unread.push((why, lines));
            }
            return;
        }
        for (field, column) in &overrides {
            let renamed = Member {
                name: field.clone(),
                ty: None,
                ty_text: String::new(),
                annotations: Vec::new(),
                line: self.src.lines(column.node).0,
                node: column.node,
            };
            parts.columns.push(self.column(&renamed, Some(column), at));
        }
        let why = format!("{} has more columns of {} than the ones renamed here", m.name, ty.name);
        parts.unread.push((why, lines));
    }

    /// The class of this file with this name, when its columns can be in a table.
    fn embeddable<'s>(&self, name: &str, classes: &'s [Class<'a>]) -> Option<&'s Class<'a>> {
        let class = &classes[*self.class_names.get(name)?];
        self.find(&class.annotations, JPA, "Embeddable")
            .is_some()
            .then_some(class)
    }

    fn frame_of(&self, class: &Class<'a>, at: &Place<'a>) -> usize {
        self.class_of
            .get(&class.node.id())
            .map_or(at.frame, |c| self.class_frames[*c])
    }

    fn is_relation(&self, a: &Annotation<'a>) -> bool {
        matches!(
            self.jpa(a),
            Some("OneToMany" | "ManyToMany" | "ManyToOne" | "OneToOne" | "ElementCollection" | "Embedded")
        )
    }

    /// `@AttributeOverride(name = "street", column = @Column(name = "home_street"))`
    fn overrides(&self, annotations: &[Annotation<'a>], at: &Place<'a>) -> Vec<(String, Annotation<'a>)> {
        annotations
            .iter()
            .flat_map(|a| match self.jpa(a) {
                Some("AttributeOverride") => vec![a.clone()],
                Some("AttributeOverrides") => a
                    .arg(&["value"])
                    .map_or(Vec::new(), |v| syntax::nested_annotations(v, self.text)),
                _ => Vec::new(),
            })
            .filter_map(|o| {
                let field = self.text_of(&o, &["name"], at)?.key;
                let column = syntax::nested_annotations(o.arg(&["column"])?, self.text)
                    .into_iter()
                    .next()?;
                Some((field, column))
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Spring Data JDBC and R2DBC
    // -----------------------------------------------------------------------

    fn relational_table(&self, class: &Class<'a>, at: &Place<'a>, table: &str) -> TableDef {
        let mut def = TableDef {
            name: table.to_string(),
            type_name: class.name.to_string(),
            includes: self.bases_with_columns(class),
            ..TableDef::default()
        };
        let mut primary = Vec::new();
        for f in class.fields.iter().filter(|f| self.is_stored(f)) {
            let on = |packages: &[&str], name: &str| self.find(&f.annotations, packages, name).is_some();
            if on(SPRING_DATA, "Transient") || on(RELATIONAL, "MappedCollection") {
                continue;
            }
            let ty = f.ty.clone().unwrap_or_default();
            if on(RELATIONAL, "Embedded") || f.annotations.iter().any(|a| a.name.starts_with("Embedded.")) {
                def.includes.push(ty.name.clone());
                continue;
            }
            // A list of other classes is a table of its own, below this one.
            let of_classes = matches!(
                ty.simple(),
                "List" | "Set" | "Map" | "Collection" | "MutableSet" | "MutableList"
            ) && !ty
                .args
                .iter()
                .all(|a| syntax::type_of(*a, self.text).is_some_and(|t| is_basic(&t.name)));
            let column = self.find(&f.annotations, RELATIONAL, "Column");
            if of_classes && column.is_none() {
                continue;
            }
            let written = column.and_then(|c| self.text_of(c, &["value"], at));
            let (name, certain) = named(written, f.name);
            let is_id = on(SPRING_DATA, "Id");
            if is_id {
                primary.push(name.clone());
            }
            let member = Member {
                name: f.name.to_string(),
                ty: f.ty.clone(),
                ty_text: f.ty_text.clone(),
                annotations: Vec::new(),
                line: f.line,
                node: f.node,
            };
            def.columns.push(ColumnDef {
                field: field_of(f.name, &name),
                name,
                data_type: plain_type(&self.type_text(f)),
                nullable: (is_id || self.is_primitive(&member)).then_some(false),
                certain,
                line: f.line,
                ..ColumnDef::default()
            });
        }
        def.keys = primary_key(&primary);
        def
    }
}

/// With `@MapsId` the column of a relation takes the place of a column of the id.
fn share_id(parts: &mut Parts) {
    for (field, names) in std::mem::take(&mut parts.shared_id) {
        let replaced: Vec<String> = if field.is_empty() {
            std::mem::take(&mut parts.primary)
        } else {
            let is_field = |c: &&ColumnDef| {
                if c.field.is_empty() {
                    c.name == field
                } else {
                    c.field == field
                }
            };
            let column = parts.columns.iter().find(is_field);
            column
                .map(|c| c.name.clone())
                .filter(|c| parts.primary.contains(c))
                .into_iter()
                .collect()
        };
        // The column of the relation is after those of the id, so the first one
        // with a name is the one that goes.
        for old in &replaced {
            if let Some(at) = parts.columns.iter().position(|c| c.name == *old) {
                parts.columns.remove(at);
            }
        }
        let at = replaced.first().and_then(|r| parts.primary.iter().position(|p| p == r));
        let at = at.unwrap_or(parts.primary.len());
        parts.primary.retain(|p| !replaced.contains(p));
        let at = at.min(parts.primary.len());
        parts.primary.splice(at..at, names);
    }
}

/// Keeps one of two fields for the same column: `shopId`, and the relation
/// `shop` that only reads it (`insertable = false`).
fn merge_columns(parts: &mut Parts) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut columns: Vec<ColumnDef> = Vec::with_capacity(parts.columns.len());
    for column in std::mem::take(&mut parts.columns) {
        match seen.entry(column.name.to_lowercase()) {
            Entry::Vacant(free) => {
                free.insert(columns.len());
                columns.push(column);
            }
            Entry::Occupied(first) => {
                let first = &mut columns[*first.get()];
                let to = |c: &ColumnDef| {
                    let mut foreign = parts.keys.iter().filter_map(|k| k.to.as_ref());
                    foreign.any(|to| to.table == c.data_type)
                };
                let nullable = first.nullable.or(column.nullable);
                // The type of the value says more than the class behind it.
                if to(first) && !to(&column) {
                    *first = column;
                }
                first.nullable = nullable;
            }
        }
    }
    parts.columns = columns;
}

/// How the classes below an entity are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strategy {
    /// All in the table of the topmost one.
    Single,
    Joined,
    PerClass,
}

/// A name as it is written, or made from a class or field. The second part says
/// whether the database has it for certain.
fn named(written: Option<Path>, fallback: &str) -> (String, bool) {
    match written {
        Some(name) => {
            let kept = spring_name(&name.key) == name.key.to_lowercase();
            (name.key, name.sure && kept)
        }
        None => (spring_name(fallback), false),
    }
}

fn with_schema(table: (String, bool), schema: Option<Path>) -> (String, bool) {
    match schema {
        Some(schema) => (format!("{}.{}", schema.key, table.0), table.1 && schema.sure),
        None => table,
    }
}

/// The field, when the column has another name.
pub(super) fn field_of(field: &str, column: &str) -> String {
    if field == column {
        String::new()
    } else {
        field.to_string()
    }
}

pub(super) fn primary_key(columns: &[String]) -> Vec<Key> {
    if columns.is_empty() {
        return Vec::new();
    }
    vec![Key {
        kind: KeyKind::Primary,
        columns: columns.to_vec(),
        ..Key::default()
    }]
}

fn foreign(columns: Vec<String>, class: &str, referenced: Vec<String>) -> Key {
    Key {
        kind: KeyKind::Foreign,
        columns,
        to: Some(Reference {
            table: class.to_string(),
            by_type: true,
            columns: referenced,
            on_delete: String::new(),
        }),
        ..Key::default()
    }
}

/// The type without Kotlin's `?`.
pub(super) fn plain_type(written: &str) -> String {
    written.trim_end_matches('?').to_string()
}

/// `last_name DESC` in the list of an index.
fn without_order(column: &str) -> String {
    let column = column.trim();
    let lower = column.to_ascii_lowercase();
    let end = [" asc", " desc"]
        .iter()
        .find(|o| lower.ends_with(**o))
        .map_or(column.len(), |o| column.len() - o.len());
    column[..end].trim().to_string()
}

/// The property a getter is for: `getLastName` and `isNew`.
fn getter(name: &str) -> Option<String> {
    let rest = name.strip_prefix("get").or_else(|| name.strip_prefix("is"))?;
    let mut chars = rest.chars();
    let first = chars.next().filter(|c| c.is_uppercase())?;
    // `getURL` is the property `URL`.
    if chars.clone().next().is_some_and(char::is_uppercase) {
        return Some(rest.to_string());
    }
    Some(first.to_lowercase().chain(chars).collect())
}

/// Types of the language that are one value in one column.
fn is_basic(ty: &str) -> bool {
    matches!(
        last_segment(ty),
        "String"
            | "Integer"
            | "Int"
            | "Long"
            | "Short"
            | "Byte"
            | "Boolean"
            | "Character"
            | "Char"
            | "Float"
            | "Double"
            | "BigDecimal"
            | "BigInteger"
            | "UUID"
            | "LocalDate"
            | "LocalDateTime"
            | "LocalTime"
            | "Instant"
            | "OffsetDateTime"
            | "ZonedDateTime"
            | "Date"
    )
}

/// What `columnDefinition` says: `varchar(20) not null default 'new'`.
#[derive(Debug, Default, PartialEq)]
struct Definition {
    data_type: String,
    nullable: Option<bool>,
    default: Option<String>,
}

impl Definition {
    fn of(text: &str) -> Definition {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let lower = text.to_ascii_lowercase();
        let ends = [
            " not null",
            " null",
            " default ",
            " unique",
            " primary key",
            " check",
            " references",
            " comment",
            " collate",
            " generated",
        ];
        let end = ends.iter().filter_map(|e| lower.find(e)).min().unwrap_or(text.len());
        let default = lower.find(" default ").map(|d| {
            let rest = &text[d + " default ".len()..];
            let end = match rest.strip_prefix('\'').and_then(|r| r.find('\'')) {
                Some(quote) => quote + 2,
                None => rest.find(' ').unwrap_or(rest.len()),
            };
            rest[..end].to_string()
        });
        Definition {
            data_type: text[..end].to_string(),
            nullable: lower.contains(" not null").then_some(false),
            default,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_definition_is_taken_apart() {
        let d = Definition::of("varchar(20)  NOT NULL default 'new one' unique");
        assert_eq!(d.data_type, "varchar(20)");
        assert_eq!(d.nullable, Some(false));
        assert_eq!(d.default.as_deref(), Some("'new one'"));
        assert_eq!(Definition::of("numeric(10, 2)").data_type, "numeric(10, 2)");
        assert_eq!(Definition::of("int default 0").default.as_deref(), Some("0"));
        assert_eq!(Definition::of("int default 'x").default.as_deref(), Some("'x"));
        assert_eq!(Definition::of(""), Definition::default());
    }

    #[test]
    fn getters_name_properties() {
        assert_eq!(getter("getLastName").as_deref(), Some("lastName"));
        assert_eq!(getter("isNew").as_deref(), Some("new"));
        assert_eq!(getter("getURL").as_deref(), Some("URL"));
        assert_eq!(getter("get"), None);
        assert_eq!(getter("issue"), None);
        assert_eq!(getter("getter"), None);
    }

    #[test]
    fn a_written_name_the_rule_would_change_is_not_certain() {
        let name = |n: &str| named(Some(Path::new(n, true)), "");
        assert_eq!(name("order_items"), ("order_items".to_string(), true));
        assert_eq!(name("ORDERS"), ("ORDERS".to_string(), true));
        assert_eq!(name("orderItems"), ("orderItems".to_string(), false));
        assert_eq!(named(None, "OrderItem"), ("order_item".to_string(), false));
    }
}
