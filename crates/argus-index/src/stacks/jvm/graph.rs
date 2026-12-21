//! Neo4j: the classes of Spring Data Neo4j and of Neo4j-OGM that stand for node
//! labels and relationship types, and the Cypher that code gives to the Java
//! driver, `Neo4jClient`, `Neo4jTemplate`, OGM's `Session` and repositories.
//!
//! A label is the table `:Person` and a relationship type the table
//! `[:ACTED_IN]`; their properties are columns, and a type starts and ends at
//! the labels of its nodes ([`relation_end`]). What the program makes when it
//! runs is left out: `@DynamicLabels`, relationships kept in a map by their type,
//! a label put into a query from a variable.

use super::entities::{field_of, plain_type, primary_key};
use super::scope::{is_stringlike, Value};
use super::syntax::{self, last_segment, Annotation, Class, ClassKind, Field, Type};
use super::{Call, Ctx, Place, Reader};
use crate::cypher::{cypher_uses, is_cypher};
use crate::facts::Piece;
use argus_core::schema::{
    graph_label, graph_relation, relation_end, ColumnDef, Key, KeyKind, SchemaOp, SchemaSource, TableDef,
};
use argus_core::{described, fact};
use tree_sitter::Node;

/// Packages whose calls take Cypher.
pub(super) const PACKAGES: &[&str] = &["org.neo4j.driver", "org.springframework.data.neo4j", "org.neo4j.ogm"];

/// The packages of the annotations of a repository method that hold Cypher:
/// Spring Data Neo4j from version 6 on, and the one before it.
pub(super) const QUERY: &[&str] = &[
    "org.springframework.data.neo4j.repository.query",
    "org.springframework.data.neo4j.annotation",
];

const SDN: &[&str] = &["org.springframework.data.neo4j.core.schema"];
const OGM: &[&str] = &["org.neo4j.ogm.annotation"];
const SPRING_DATA: &[&str] = &["org.springframework.data.annotation"];
const DRIVER: &[&str] = &["org.neo4j.driver"];

/// The classes that take Cypher and classes, by their package.
const TEMPLATES: &[(&str, &[&str])] = &[
    (
        "org.springframework.data.neo4j.core",
        &[
            "Neo4jTemplate",
            "Neo4jOperations",
            "ReactiveNeo4jTemplate",
            "ReactiveNeo4jOperations",
        ],
    ),
    ("org.neo4j.ogm.session", &["Session"]),
];

/// The methods of those classes that read or write the nodes of a class.
/// `find(Person.class)` begins a query of `Neo4jTemplate` that `matching`
/// may give Cypher to.
const TEMPLATE_READS: &[&str] = &[
    "find",
    "findAll",
    "findById",
    "findAllById",
    "existsById",
    "count",
    "load",
    "loadAll",
    "countEntitiesOfType",
];
const TEMPLATE_WRITES: &[&str] = &["save", "saveAll", "delete", "deleteById", "deleteAllById", "deleteAll"];

/// The methods that take Cypher as text: the driver's `run`, `runAsync` and
/// `executableQuery`, `query` of `Neo4jClient` and of OGM's `Session`, and the
/// methods of `Neo4jTemplate` that take a statement.
const CYPHER_CALLS: &[&str] = &[
    "run",
    "runAsync",
    "executableQuery",
    "query",
    "queryForObject",
    "findAll",
    "findOne",
    "count",
    "matching",
];

/// The types an id that Neo4j gives a node or a relationship can have: `id(n)`
/// is a number and `elementId(n)` a text. An id of another type (`UUID`) is
/// one that a generator of the program gives, and a property.
const OWN_ID_TYPES: &[&str] = &["Long", "long", "String"];

/// The types whose values a property keeps.
const VALUES: &[&str] = &[
    "String",
    "CharSequence",
    "Integer",
    "Int",
    "int",
    "Long",
    "long",
    "Short",
    "short",
    "Byte",
    "byte",
    "Boolean",
    "boolean",
    "Character",
    "Char",
    "char",
    "Float",
    "float",
    "Double",
    "double",
    "BigDecimal",
    "BigInteger",
    "UUID",
    "LocalDate",
    "LocalDateTime",
    "LocalTime",
    "OffsetTime",
    "OffsetDateTime",
    "ZonedDateTime",
    "Instant",
    "Date",
    "Duration",
    "Period",
    "IsoDuration",
    "Point",
    "Vector",
    "URI",
    "URL",
    "Locale",
    "ZoneId",
    "ByteArray",
    "ShortArray",
    "IntArray",
    "LongArray",
    "FloatArray",
    "DoubleArray",
    "BooleanArray",
    "CharArray",
];

/// Types that hold several values or nodes.
const LISTS: &[&str] = &[
    "List",
    "Set",
    "Collection",
    "Iterable",
    "SortedSet",
    "ArrayList",
    "HashSet",
    "LinkedHashSet",
    "MutableList",
    "MutableSet",
    "MutableCollection",
    "Array",
];
const MAPS: &[&str] = &["Map", "HashMap", "LinkedHashMap", "SortedMap", "TreeMap", "MutableMap"];

/// Which library maps a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Library {
    /// Spring Data Neo4j, from version 6 on.
    Sdn,
    Ogm,
}

impl Library {
    /// The package of its annotations.
    fn annotations(self) -> &'static [&'static str] {
        match self {
            Library::Sdn => SDN,
            Library::Ogm => OGM,
        }
    }
}

/// What a class of the file is to the graph.
#[derive(Debug, Clone)]
enum Kind {
    /// `@Node`, `@NodeEntity`: its labels, its own first, each with whether
    /// the name is certain. Empty when the label is not written out.
    Node(Vec<(String, bool)>),
    /// `@RelationshipProperties`: the properties of the relationship type that a
    /// field of a node class names, and the node at its other end.
    Properties,
    /// OGM's `@RelationshipEntity(type = "ACTED_IN")`: the type, and its nodes.
    Relationship(Option<(String, bool)>),
}

/// The node at the other end of a relationship, as far as this file says.
#[derive(Debug, Clone)]
enum End {
    /// The label of a node class of this file.
    Label(String, bool),
    /// A class of another file, whose label is the one of its class there.
    Class(String),
}

/// What the fields of a class say.
#[derive(Default)]
struct Props {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    /// The field that is the id Neo4j gives the node, which is no property.
    own_id: Option<String>,
    /// Relationship types, with whether their name is certain and the lines of
    /// the field.
    types: Vec<(TableDef, bool, (i64, i64))>,
    /// `@TargetNode` of Spring Data, `@StartNode` and `@EndNode` of OGM.
    target: Option<End>,
    start: Option<End>,
    end: Option<End>,
    unread: Vec<(String, (i64, i64))>,
}

impl<'a> Reader<'a> {
    // -----------------------------------------------------------------------
    // Classes
    // -----------------------------------------------------------------------

    /// Reads a class that stands for a label or a relationship type.
    pub(super) fn graph_class(&mut self, class: &Class<'a>, at: &Place<'a>, classes: &[Class<'a>]) {
        if !matches!(class.kind, ClassKind::Class) {
            return;
        }
        let Some((library, kind)) = self.graph_kind(class, at) else {
            return;
        };
        let lines = self.src.lines(class.node);
        let source = SchemaSource::Model;
        let props = self.props(class, library, &kind, at, classes);
        let what = if matches!(kind, Kind::Relationship(_)) {
            "relationship"
        } else {
            "node"
        };
        let comment = props.own_id.as_ref().map_or(String::new(), |id| {
            format!("{id} is the id Neo4j gives each {what} (elementId or id), not a property")
        });
        match kind {
            Kind::Node(labels) => {
                let Some(((own, sure), more)) = labels.split_first() else {
                    let why = format!("the label of {} is not written out", class.name);
                    return self.unread(at, why, lines);
                };
                let def = TableDef {
                    name: graph_label(own),
                    type_name: class.name.to_string(),
                    columns: props.columns.clone(),
                    keys: props.keys,
                    includes: self.bases_with_columns(class),
                    comment,
                    ..TableDef::default()
                };
                self.site(at.id, lines, source, *sure, SchemaOp::CreateTable(def));
                self.table_model(at, &(graph_label(own), *sure), lines);
                for (other, sure) in more {
                    let def = TableDef {
                        name: graph_label(other),
                        columns: props.columns.clone(),
                        ..TableDef::default()
                    };
                    self.site(at.id, lines, source, *sure, SchemaOp::CreateTable(def));
                }
            }
            Kind::Properties => {
                // The node at the other end, as a key of the end. Which end it is
                // the relationship type that names the class says.
                let op = SchemaOp::Mixin {
                    type_name: class.name.to_string(),
                    columns: props.columns,
                    keys: props.target.iter().map(|t| end_key(false, t)).collect(),
                    includes: self.bases_with_columns(class),
                    relations: Vec::new(),
                };
                self.site(at.id, lines, source, true, op);
            }
            Kind::Relationship(name) => {
                let Some((name, sure)) = name else {
                    let why = format!("the relationship type of {} is not written out", class.name);
                    return self.unread(at, why, lines);
                };
                let mut keys = props.keys;
                keys.extend(props.start.iter().map(|e| end_key(true, e)));
                keys.extend(props.end.iter().map(|e| end_key(false, e)));
                let def = TableDef {
                    name: graph_relation(&name),
                    type_name: class.name.to_string(),
                    columns: props.columns,
                    keys,
                    includes: self.bases_with_columns(class),
                    comment,
                    ..TableDef::default()
                };
                self.site(at.id, lines, source, sure, SchemaOp::CreateTable(def));
                self.table_model(at, &(graph_relation(&name), sure), lines);
            }
        }
        for (def, sure, lines) in props.types {
            self.site(at.id, lines, source, sure, SchemaOp::CreateTable(def));
        }
        for (why, lines) in props.unread {
            self.unread(at, why, lines);
        }
    }

    /// Whether a class is one of the graph, and of which library.
    fn graph_kind(&self, class: &Class<'a>, at: &Place<'a>) -> Option<(Library, Kind)> {
        let on = |packages: &[&str], name: &str| self.find(&class.annotations, packages, name);
        if let Some(node) = on(SDN, "Node") {
            // `primaryLabel` is the label of the class; otherwise the first of
            // `labels`, which `value` is another name for.
            let primary = node.arg(&["primaryLabel"]).into_iter();
            let listed = primary.chain(node.values(&["labels", "value"], self.text));
            let names: Vec<Option<(String, bool)>> = listed.map(|l| self.written(l, at.frame)).collect();
            let labels = match names.first() {
                None => vec![(class.name.to_string(), true)],
                // Put together from something that is not known here.
                Some(None) => Vec::new(),
                Some(Some(_)) => names.into_iter().flatten().collect(),
            };
            return Some((Library::Sdn, Kind::Node(labels)));
        }
        if on(SDN, "RelationshipProperties").is_some() {
            return Some((Library::Sdn, Kind::Properties));
        }
        if let Some(node) = on(OGM, "NodeEntity") {
            let label = match node.arg(&["label", "value"]) {
                Some(label) => self.written(label, at.frame).into_iter().collect(),
                None => vec![(class.name.to_string(), true)],
            };
            return Some((Library::Ogm, Kind::Node(label)));
        }
        if let Some(relationship) = on(OGM, "RelationshipEntity") {
            let name = relationship
                .arg(&["type", "value"])
                .and_then(|t| self.written(t, at.frame));
            return Some((Library::Ogm, Kind::Relationship(name)));
        }
        None
    }

    /// The text of an argument when all of it is known, and whether it is
    /// certain.
    fn written(&self, node: Node<'a>, frame: usize) -> Option<(String, bool)> {
        let value = self.annotation_text(node, frame);
        let text = value.plain()?;
        let text = text.trim();
        (!text.is_empty()).then(|| (text.to_string(), value.certain))
    }

    /// The properties of a class, and the relationship types its fields name.
    fn props(&self, class: &Class<'a>, library: Library, kind: &Kind, at: &Place<'a>, classes: &[Class<'a>]) -> Props {
        let mut props = Props::default();
        let mut primary = Vec::new();
        // OGM takes the field `Long id` for the id Neo4j gives the node, unless
        // another field is that id.
        let ogm_id = library == Library::Ogm
            && !class.fields.iter().any(|f| {
                let on = |name: &str| self.find(&f.annotations, OGM, name);
                let own = on("GeneratedValue").is_some_and(|g| self.is_own_id(g));
                on("GraphId").is_some() || (on("Id").is_some() && own)
            });
        for f in &class.fields {
            let is_transient = f.annotations.iter().any(|a| last_segment(a.name) == "Transient");
            if f.is_static || f.is_transient || f.is_computed || is_transient {
                continue;
            }
            let packages = library.annotations();
            let on = |name: &str| self.find(&f.annotations, packages, name).is_some();
            let lines = self.src.lines(f.node);
            if let Some(relationship) = self.find(&f.annotations, packages, "Relationship") {
                if let Some(def) = self.relationship(f, relationship, kind, classes, at) {
                    props.types.push(def);
                }
                continue;
            }
            let ty = f.ty.as_ref();
            let end = || ty.map(|t| self.end(&t.name, classes));
            match library {
                Library::Sdn if on("TargetNode") => {
                    props.target = end();
                    continue;
                }
                Library::Ogm if on("StartNode") => {
                    props.start = end();
                    continue;
                }
                Library::Ogm if on("EndNode") => {
                    props.end = end();
                    continue;
                }
                Library::Sdn if on("RelationshipId") => continue,
                _ => {}
            }
            if on("DynamicLabels") || on("Labels") {
                continue;
            }
            if on("CompositeProperty") || on("Properties") {
                let why = format!("the properties {} keeps are named when the program runs", f.name);
                props.unread.push((why, lines));
                continue;
            }
            let Some(certain) = self.kept(f, classes) else {
                continue;
            };
            let is_id = on("Id") || self.find(&f.annotations, SPRING_DATA, "Id").is_some();
            let generated = self.find(&f.annotations, packages, "GeneratedValue");
            let ty = last_segment(plain_type(&self.type_text(f)).as_str()).to_string();
            let own_id = match library {
                // OGM 2 marks it `@GraphId`.
                Library::Ogm if on("GraphId") => true,
                Library::Ogm if ogm_id && f.name == "id" && f.annotations.is_empty() => {
                    matches!(ty.as_str(), "Long" | "long")
                }
                _ => is_id && generated.is_some_and(|g| self.is_own_id(g)) && OWN_ID_TYPES.contains(&ty.as_str()),
            };
            if own_id {
                props.own_id = Some(f.name.trim_matches('`').to_string());
                continue;
            }
            let renamed = self
                .find(&f.annotations, packages, "Property")
                .and_then(|p| self.text_of(p, &["name", "value"], at));
            let field = f.name.trim_matches('`');
            let (name, named_sure) = renamed.map_or((field.to_string(), true), |r| (r.key, r.sure));
            let required = library == Library::Ogm && on("Required");
            let nullable = (is_id || required || self.is_primitive_type(&f.ty_text)).then_some(false);
            if is_id {
                primary.push(name.clone());
            }
            if let Some(index) = self
                .find(&f.annotations, OGM, "Index")
                .filter(|_| library == Library::Ogm)
            {
                let unique = index.flag("unique", self.text) == Some(true);
                props.keys.push(Key {
                    kind: if unique { KeyKind::Unique } else { KeyKind::Index },
                    columns: vec![name.clone()],
                    line: f.line,
                    ..Key::default()
                });
            }
            props.columns.push(ColumnDef {
                field: field_of(field, &name),
                name,
                data_type: plain_type(&self.type_text(f)),
                nullable,
                generated: generated.is_some(),
                certain: certain && named_sure,
                line: f.line,
                ..ColumnDef::default()
            });
        }
        props.keys.splice(0..0, primary_key(&primary));
        props
    }

    /// `@GeneratedValue` without a generator of its own: the id is the one Neo4j
    /// gives (`id(n)`, `elementId(n)`), and no property holds it.
    fn is_own_id(&self, generated: &Annotation<'a>) -> bool {
        let generator = generated.arg(&["value", "generatorClass", "strategy", "generatorRef"]);
        generator.is_none_or(|g| {
            let written = syntax::slice(g, self.text);
            let class = syntax::class_literal(g, self.text).unwrap_or(written);
            matches!(last_segment(class), "InternalIdGenerator" | "InternalIdStrategy")
        })
    }

    /// Whether a field is kept in a property: `Some(false)` when it may be a
    /// relationship instead, a field of a class of another file. `None` for a
    /// field that leads to other nodes, or keeps a map.
    fn kept(&self, f: &Field<'a>, classes: &[Class<'a>]) -> Option<bool> {
        let written = plain_type(&self.type_text(f));
        if let Some(element) = written.strip_suffix("[]") {
            return self.is_value(element, classes).then_some(true);
        }
        // Kotlin's `var name = ""` has the type of its value.
        let Some(ty) = &f.ty else {
            return Some(self.is_value(&written, classes));
        };
        let simple = ty.simple();
        if MAPS.contains(&simple) {
            return None;
        }
        if LISTS.contains(&simple) {
            let element = element_type(ty, self.text).map_or(String::new(), |e| e.name);
            return self.is_value(&element, classes).then_some(true);
        }
        if self.is_value(&ty.name, classes) {
            return Some(true);
        }
        match self.class_here(&ty.name, classes) {
            // A node or relationship class of this file is a relationship.
            Some(class) if class.kind != ClassKind::Enum => None,
            Some(_) => Some(true),
            None => Some(false),
        }
    }

    fn is_value(&self, ty: &str, classes: &[Class<'a>]) -> bool {
        let simple = last_segment(ty.trim_end_matches('?'));
        VALUES.contains(&simple)
            || self
                .class_here(simple, classes)
                .is_some_and(|c| c.kind == ClassKind::Enum)
    }

    fn class_here<'s>(&self, name: &str, classes: &'s [Class<'a>]) -> Option<&'s Class<'a>> {
        let name = last_segment(name);
        self.class_names.get(name).map(|at| &classes[*at])
    }

    /// The node at the other end: the label of a node class of this file, else
    /// the class.
    fn end(&self, class: &str, classes: &[Class<'a>]) -> End {
        let here = self.class_here(class, classes).map(|c| {
            let place = Place {
                id: "",
                frame: self.class_of.get(&c.node.id()).map_or(0, |i| self.class_frames[*i]),
            };
            self.graph_kind(c, &place)
        });
        match here.flatten() {
            Some((_, Kind::Node(labels))) => match labels.first() {
                Some((label, sure)) => End::Label(label.clone(), *sure),
                None => End::Class(class.to_string()),
            },
            _ => End::Class(class.to_string()),
        }
    }

    /// `@Relationship(type = "ACTED_IN", direction = INCOMING) List<Movie> movies`
    /// on a node class: the type, from the node of the one end to that of the
    /// other.
    fn relationship(
        &self,
        f: &Field<'a>,
        relationship: &Annotation<'a>,
        kind: &Kind,
        classes: &[Class<'a>],
        at: &Place<'a>,
    ) -> Option<(TableDef, bool, (i64, i64))> {
        let Kind::Node(labels) = kind else { return None };
        let (own, own_sure) = labels.first()?;
        let (name, sure) = relationship
            .arg(&["type", "value"])
            .and_then(|t| self.written(t, at.frame))?;
        let ty = f.ty.as_ref()?;
        // A map holds relationships of the types that are its keys.
        if MAPS.contains(&ty.simple()) {
            return None;
        }
        let mut element = match LISTS.contains(&ty.simple()) {
            true => element_type(ty, self.text)?,
            false => ty.clone(),
        };
        // `Movie[] movies`
        element.name = element.name.trim_end_matches("[]").to_string();
        let direction = relationship.arg(&["direction"]).map_or("OUTGOING", |d| {
            last_segment(syntax::slice(d, self.text).trim_matches('"'))
        });
        // OGM keeps one of `UNDIRECTED` in either direction.
        let outgoing = match direction {
            "OUTGOING" => Some(true),
            "INCOMING" => Some(false),
            _ => None,
        };
        let mut def = TableDef {
            name: graph_relation(&name),
            ..TableDef::default()
        };
        let mut other = None;
        match self.class_here(&element.name, classes) {
            Some(class) => {
                let place = Place {
                    id: at.id,
                    frame: self
                        .class_of
                        .get(&class.node.id())
                        .map_or(at.frame, |i| self.class_frames[*i]),
                };
                match self.graph_kind(class, &place) {
                    Some((_, Kind::Node(_))) => other = Some(self.end(&element.name, classes)),
                    Some((library, kind @ Kind::Properties)) => {
                        let props = self.props(class, library, &kind, &place, classes);
                        def.columns = props.columns;
                        other = props.target;
                    }
                    // OGM's relationship class says its type itself.
                    Some((_, Kind::Relationship(_))) => return None,
                    None => {}
                }
            }
            // Its properties, when it is a class of `@RelationshipProperties`.
            None => {
                def.includes.push(element.name.clone());
                other = Some(End::Class(element.name.clone()));
            }
        }
        if let Some(outgoing) = outgoing {
            let own = End::Label(own.clone(), *own_sure);
            def.keys.push(end_key(outgoing, &own));
            def.keys.extend(other.iter().map(|o| end_key(!outgoing, o)));
            if !outgoing {
                def.keys.reverse();
            }
        }
        Some((def, sure, self.src.lines(f.node)))
    }

    // -----------------------------------------------------------------------
    // Cypher in code
    // -----------------------------------------------------------------------

    /// Adds what a text of Cypher reads and writes. False when the text is no
    /// Cypher, or a part that is not known here can be a label or a type.
    pub(super) fn cypher(&mut self, text: &Value, owner: &str, lines: (i64, i64)) -> bool {
        let Some(query) = cypher_text(text) else {
            return false;
        };
        for (name, write) in cypher_uses(&query) {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact((owner, lines), kind, &name, described::SURE, text.certain, "");
        }
        true
    }

    /// `session.run("MATCH ...")`, `tx.run(QUERY)`, `client.query("...")`,
    /// `template.findAll(Person.class)`, `template.save(person)`.
    pub(super) fn graph_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let mut cypher = false;
        let is_query = link.name == "Query" && call.is_bare() && self.imports.from("Query", DRIVER) == Some("Query");
        if is_query || CYPHER_CALLS.contains(&link.name) {
            let texts: Vec<Node<'a>> = link
                .args
                .iter()
                .map(|a| a.value)
                .filter(|v| is_stringlike(*v))
                .collect();
            for node in texts {
                for mut text in self.scope.texts(node, ctx.frame) {
                    // A function of the class itself.
                    text.certain &= !call.is_bare() || is_query;
                    cypher |= self.cypher(&text, ctx.owner, link.lines);
                }
            }
        }
        if !cypher {
            self.template_call(call, ctx);
        }
    }

    /// `new Query("MATCH ...")` of the driver.
    pub(super) fn driver_query(&mut self, ty: &str, text: Option<Node<'a>>, lines: (i64, i64), ctx: &Ctx<'a>) {
        if self.imports.from(ty, DRIVER) != Some("Query") {
            return;
        }
        let Some(node) = text.filter(|t| is_stringlike(*t)) else {
            return;
        };
        for text in self.scope.texts(node, ctx.frame) {
            self.cypher(&text, ctx.owner, lines);
        }
    }

    /// Whether a type is `Neo4jTemplate`, its interface or OGM's `Session`, also
    /// when it is imported with a wildcard.
    pub(super) fn is_graph_template(&self, ty: &str) -> bool {
        TEMPLATES
            .iter()
            .any(|(package, names)| self.imports.from(ty, &[package]).is_some_and(|n| names.contains(&n)))
    }

    /// The methods of `Neo4jTemplate` and OGM's `Session` that name a class or
    /// take an object of one.
    fn template_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let write = TEMPLATE_WRITES.contains(&link.name);
        if !write && !TEMPLATE_READS.contains(&link.name) {
            return;
        }
        let Some(ty) = self.receiver_type(call, ctx) else {
            return;
        };
        if !self.is_graph_template(&ty) {
            return;
        }
        let literal = link.args.iter().find_map(|a| syntax::class_literal(a.value, self.text));
        let class = match literal {
            Some(class) => Some(class.to_string()),
            None if matches!(link.name, "save" | "delete") => {
                link.arg(0, &[]).and_then(|a| self.type_of_object(a, ctx))
            }
            None => None,
        };
        if let Some(class) = class {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact((ctx.owner, link.lines), kind, "", "", true, &class);
        }
    }
}

/// The key of a relationship type to the node at one end.
fn end_key(start: bool, end: &End) -> Key {
    match end {
        End::Label(label, sure) => Key {
            guessed: !sure,
            ..relation_end(start, label)
        },
        // Named as the label of a class that has none written; the table is
        // found by the class.
        End::Class(class) => {
            let mut key = relation_end(start, last_segment(class));
            if let Some(to) = key.to.as_mut() {
                to.table = class.clone();
                to.by_type = true;
            }
            key.guessed = true;
            key
        }
    }
}

/// The type of the elements of a list.
fn element_type<'a>(ty: &Type<'a>, text: &'a str) -> Option<Type<'a>> {
    syntax::type_of(*ty.args.first()?, text)
}

/// The text of a value as Cypher, with a parameter for each part that is not
/// known here. `None` when it is no Cypher, or when such a part can be a label
/// or a type: it stands where a name is, or behind `:` that is not one of a map.
fn cypher_text(value: &Value) -> Option<String> {
    let mut out = String::new();
    for (i, piece) in value.pieces.iter().enumerate() {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Hole(_) => {
                let after = match value.pieces.get(i + 1) {
                    Some(Piece::Text(next)) => next.chars().next(),
                    _ => None,
                };
                let touches = out.chars().next_back().is_some_and(is_name_char) || after.is_some_and(is_name_char);
                if touches || is_label_place(&out) {
                    return None;
                }
                out.push_str("$value");
            }
        }
    }
    is_cypher(&out).then_some(out)
}

/// Whether a text is Cypher, whatever the parts that are not known here are.
pub(super) fn is_cypher_value(value: &Value) -> bool {
    let text: String = value
        .pieces
        .iter()
        .map(|p| match p {
            Piece::Text(text) => text.as_str(),
            Piece::Hole(_) => "$value",
        })
        .collect();
    is_cypher(&text)
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '`' | '$')
}

/// Whether what follows the text is a label or a type: it ends in `:`, `|`,
/// `&` or `!`, and the `:` is not the one behind a key of a map (`{name: `).
fn is_label_place(before: &str) -> bool {
    let before = before.trim_end();
    if before.ends_with(['|', '&', '!']) {
        return true;
    }
    let Some(rest) = before.strip_suffix(':') else {
        return false;
    };
    let rest = rest.trim_end();
    let key = rest.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '`');
    let is_key = key.len() < rest.len() && key.trim_end().ends_with(['{', ',']);
    !is_key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(pieces: &[&str]) -> Value {
        let pieces = pieces
            .iter()
            .map(|p| match p.strip_prefix('#') {
                Some(hole) => Piece::Hole(hole.to_string()),
                None => Piece::Text(p.to_string()),
            })
            .collect();
        Value {
            pieces,
            certain: true,
            lines: (0, 0),
        }
    }

    #[test]
    fn a_part_that_is_not_known_is_a_parameter_unless_it_can_be_a_name() {
        let text = |pieces: &[&str]| cypher_text(&value(pieces));
        assert_eq!(
            text(&["MATCH (p:Person {name: ", "#name", "}) RETURN p"]).as_deref(),
            Some("MATCH (p:Person {name: $value}) RETURN p")
        );
        assert!(text(&["MATCH (p:Person) WHERE p.born > ", "#year", " RETURN p"]).is_some());
        assert!(text(&["MATCH (p:Person) WHERE p.name = '", "#name", "' RETURN p"]).is_some());
        assert!(text(&["MATCH (p:Person {a: 1, name: ", "#name", "}) RETURN p"]).is_some());
        for label in [
            &["MATCH (p:", "#label", ") RETURN p"][..],
            &["MATCH (p: ", "#label", ") RETURN p"],
            &["MATCH (p:Person", "#more", ") RETURN p"],
            &["MATCH (p:A|", "#label", ") RETURN p"],
            &["MATCH ()-[r:", "#type", "]->() RETURN r"],
            &["MATCH (p) WHERE p:", "#label", " RETURN p"],
            &["MATCH (p", "#labels", ") RETURN p"],
        ] {
            assert_eq!(text(label), None, "{label:?}");
        }
        assert_eq!(text(&["SELECT * FROM people"]), None);
        assert_eq!(text(&["Match the people"]), None);
        assert_eq!(text(&["#query"]), None);
    }
}
