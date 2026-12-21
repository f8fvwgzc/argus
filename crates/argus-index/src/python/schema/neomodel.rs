//! Graph databases in Python classes: the nodes and relationships of neomodel
//! (Neo4j) and of gqlalchemy (Memgraph).
//!
//! A class of nodes is the table of its label: `class User(StructuredNode)` is
//! `:User`, or the label that its `__label__` names. A relationship type is the
//! table `[:FRIEND]`, which starts and ends at labels where a field says so
//! (`RelationshipTo('User', 'FRIEND')`). Properties are columns. A class of
//! nodes has the properties of the classes of this file that it extends.

use super::values::Names;
use super::{is_true, last, lines, text, Class, Family, Known, Reader};
use crate::sites::key;
use argus_core::schema::{
    graph_label, graph_relation, relation_end, relation_end_of, ColumnDef, Key, KeyKind, Relation, SchemaOp, TableDef,
};
use std::collections::HashMap;
use tree_sitter::Node;

/// The classes of neomodel that nodes and relationships extend, without the
/// `Async` in front of their forms for `await`.
const NEOMODEL_NODES: &[&str] = &["StructuredNode", "SemiStructuredNode"];
const NEOMODEL_RELATIONSHIPS: &[&str] = &["StructuredRel"];

/// The properties of neomodel and the type of what they keep.
const NEOMODEL_PROPERTIES: &[(&str, &str)] = &[
    ("ArrayProperty", "LIST"),
    ("BooleanProperty", "BOOLEAN"),
    ("DateProperty", "DATE"),
    ("DateTimeFormatProperty", "STRING"),
    ("DateTimeNeo4jFormatProperty", "DATETIME"),
    ("DateTimeProperty", "DATETIME"),
    ("EmailProperty", "STRING"),
    ("FloatProperty", "FLOAT"),
    ("IntegerProperty", "INTEGER"),
    ("JSONProperty", "MAP"),
    ("NormalizedProperty", "STRING"),
    ("PointProperty", "POINT"),
    ("RegexProperty", "STRING"),
    ("StringProperty", "STRING"),
    ("UniqueIdProperty", "STRING"),
];

/// The fields of neomodel that lead to other nodes.
const NEOMODEL_EDGES: &[&str] = &["RelationshipTo", "RelationshipFrom", "Relationship"];

/// The types of a field of gqlalchemy and what a graph keeps of them.
const GQL_TYPES: &[(&str, &str)] = &[
    ("bool", "BOOLEAN"),
    ("date", "DATE"),
    ("datetime", "DATETIME"),
    ("dict", "MAP"),
    ("float", "FLOAT"),
    ("int", "INTEGER"),
    ("list", "LIST"),
    ("set", "LIST"),
    ("str", "STRING"),
    ("tuple", "LIST"),
];

/// What a class of a graph is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GraphKind {
    Node,
    /// A relationship type of gqlalchemy: `class Friend(Relationship, type="FRIENDS")`.
    Relationship,
    /// The properties of a relationship of neomodel (`StructuredRel`): the type is
    /// the one of the field that names the class as its `model`.
    RelationshipModel,
    /// A class of nodes with `__abstract_node__ = True`: no label of its own, and
    /// the classes that extend it are classes of nodes.
    Abstract,
    /// A class of properties that classes of nodes extend.
    Mixin,
}

/// Which library a class of a graph is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Library {
    Neomodel,
    Gqlalchemy,
}

/// What a class of a graph of this file is, and what it gives to the classes
/// that extend it.
#[derive(Clone)]
pub(super) struct GraphClass {
    kind: GraphKind,
    library: Library,
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
}

/// A field of neomodel that leads to other nodes.
struct Edge {
    field: String,
    /// The other class as written, without its module.
    class: String,
    relation: String,
    /// `Some(true)` when it starts at this class, `Some(false)` when it ends
    /// here, `None` for either.
    outgoing: Option<bool>,
    /// The class of the properties of the relationship (`model=FriendRel`).
    model: Option<String>,
    line: i64,
}

/// What the fields of a class say.
#[derive(Default)]
struct Fields {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    edges: Vec<Edge>,
}

/// The name without the `Async` of a form for `await`.
fn synchronous(name: &str) -> &str {
    name.strip_prefix("Async").unwrap_or(name)
}

impl<'t, 'a> Reader<'t, 'a> {
    /// Reads a class of neomodel or gqlalchemy. `None` when it is none.
    pub(super) fn graph_model(&mut self, class: &Class<'t, 'a>) -> Option<Known> {
        let (kind, library) = self.graph_kind(class)?;
        let read = match library {
            Library::Neomodel => self.neomodel_fields(class),
            Library::Gqlalchemy => self.gqlalchemy_fields(class),
        };
        // What the classes of this file that it extends give, and the names of
        // those of other files.
        let mut columns: Vec<ColumnDef> = Vec::new();
        let mut keys: Vec<Key> = Vec::new();
        let mut includes = Vec::new();
        for base in &class.bases {
            match self.graph_classes.get(base.as_str()) {
                Some(given) => {
                    columns.extend(given.columns.iter().cloned());
                    keys.extend(given.keys.iter().cloned());
                }
                None if self.is_other_class(base) => includes.push(base.clone()),
                None => {}
            }
        }
        for column in read.columns {
            columns.retain(|c| c.name != column.name);
            columns.push(column);
        }
        keys.extend(read.keys);
        let by_field = columns
            .iter()
            .map(|c| match c.field.is_empty() {
                true => (c.name.clone(), c.name.clone()),
                false => (c.field.clone(), c.name.clone()),
            })
            .collect();
        let given = GraphClass {
            kind,
            library,
            columns: columns.clone(),
            keys: keys.clone(),
        };
        self.graph_classes.insert(class.name, given);
        let table = match kind {
            GraphKind::Node => Some(self.label_of(class)),
            GraphKind::Relationship => Some(graph_relation(&self.written_name(class, class.keyword("type")))),
            GraphKind::RelationshipModel | GraphKind::Abstract | GraphKind::Mixin => None,
        };
        let known = Known {
            family: Family::Graph,
            table: table.clone(),
            columns: by_field,
            has_key: true,
            names_tables: false,
        };
        let Some(name) = table else {
            // What it gives, for the classes of other files that extend it.
            let is_part = matches!(kind, GraphKind::Abstract | GraphKind::Mixin);
            if is_part && (!columns.is_empty() || !includes.is_empty()) {
                let op = SchemaOp::Mixin {
                    type_name: class.name.to_string(),
                    columns,
                    keys,
                    includes,
                    relations: Vec::new(),
                };
                self.add_model(class, true, op);
            }
            return Some(known);
        };
        let relations = read.edges.iter().map(|edge| Relation {
            field: edge.field.clone(),
            class: edge.class.clone(),
            through: graph_relation(&edge.relation),
            ..Relation::default()
        });
        // A relationship of gqlalchemy is named after its class unless it says
        // otherwise, and that rule is no more than likely.
        let certain = kind != GraphKind::Relationship || class.keyword("type").is_some();
        let op = SchemaOp::CreateTable(TableDef {
            name: name.clone(),
            type_name: class.name.to_string(),
            columns,
            keys,
            includes,
            relations: relations.collect(),
            ..TableDef::default()
        });
        self.add_model(class, certain, op);
        for edge in &read.edges {
            let table = self.relationship_table(&name, edge);
            // Both of its ends often name a relationship: it is said once.
            let ends = table.keys.iter().filter(|k| relation_end_of(k).is_some());
            let ends: Vec<String> = ends.filter_map(|k| k.to.as_ref().map(|to| to.table.clone())).collect();
            if self
                .graph_edges
                .insert((table.name.clone(), ends, table.type_name.clone()))
            {
                self.add_model(class, true, SchemaOp::CreateTable(table));
            }
        }
        Some(known)
    }

    /// Whether a class is one of a graph, what kind, and of which library.
    fn graph_kind(&self, class: &Class) -> Option<(GraphKind, Library)> {
        let mut kinds = Vec::new();
        for base in &class.bases {
            if let Some(known) = self.graph_classes.get(base.as_str()) {
                kinds.push((known.kind, known.library));
                continue;
            }
            let full = self.full(base);
            let own = synchronous(last(&full));
            let of = |library: &str| full.strip_prefix(library).is_some_and(|r| r.starts_with('.'));
            // `DjangoNode` of django_neomodel is a `StructuredNode` too.
            let is_node =
                of("neomodel") && NEOMODEL_NODES.contains(&own) || of("django_neomodel") && own == "DjangoNode";
            if is_node {
                kinds.push((GraphKind::Node, Library::Neomodel));
            } else if of("neomodel") && NEOMODEL_RELATIONSHIPS.contains(&own) {
                kinds.push((GraphKind::RelationshipModel, Library::Neomodel));
            } else if of("gqlalchemy") && own == "Node" {
                kinds.push((GraphKind::Node, Library::Gqlalchemy));
            } else if of("gqlalchemy") && own == "Relationship" {
                kinds.push((GraphKind::Relationship, Library::Gqlalchemy));
            }
        }
        let is = |wanted: &[GraphKind]| kinds.iter().find(|(kind, _)| wanted.contains(kind)).map(|(_, l)| *l);
        let found = if let Some(library) = is(&[GraphKind::Node, GraphKind::Abstract]) {
            (GraphKind::Node, library)
        } else if let Some(library) = is(&[GraphKind::Relationship]) {
            (GraphKind::Relationship, library)
        } else if let Some(library) = is(&[GraphKind::RelationshipModel]) {
            (GraphKind::RelationshipModel, library)
        } else if let Some(library) = is(&[GraphKind::Mixin]) {
            (GraphKind::Mixin, library)
        } else if self.is_neomodel_mixin(class) {
            (GraphKind::Mixin, Library::Neomodel)
        } else {
            return None;
        };
        let is_abstract = class.value("__abstract_node__").is_some_and(|v| is_true(v, self.src));
        match found {
            (GraphKind::Node, library) if is_abstract => Some((GraphKind::Abstract, library)),
            found => Some(found),
        }
    }

    /// Whether a class without a base of neomodel has properties of neomodel and
    /// nothing else: `class Named: name = StringProperty()`.
    fn is_neomodel_mixin(&self, class: &Class) -> bool {
        let values: Vec<Node> = class.fields.iter().filter_map(|f| f.value).collect();
        !values.is_empty() && values.iter().all(|v| self.neomodel_property(*v).is_some())
    }

    /// Whether a base is a class of another file of the repository, which can
    /// give properties.
    fn is_other_class(&self, base: &str) -> bool {
        let root = base.split('.').next().unwrap_or("");
        let full = self.full(base);
        let of_library = ["neomodel", "django_neomodel", "gqlalchemy", "pydantic", "typing", "abc"]
            .iter()
            .any(|l| full.strip_prefix(l).is_some_and(|r| r.is_empty() || r.starts_with('.')));
        self.imports.contains_key(root) && !of_library
    }

    /// The label of a class of nodes: the one that `__label__` of neomodel, or
    /// the keyword `label` of gqlalchemy (`class User(Node, label="Member")`),
    /// names; else the name of the class.
    fn label_of(&self, class: &Class<'t, 'a>) -> String {
        let written = class.value("__label__").or_else(|| class.keyword("label"));
        graph_label(&self.written_name(class, written))
    }

    /// The name that `written` gives, else the name of the class.
    fn written_name(&self, class: &Class<'t, 'a>, written: Option<Node<'t>>) -> String {
        let named = written.and_then(|n| self.value(n, &Names::default()).plain());
        named.unwrap_or_else(|| class.name.to_string())
    }

    /// The table of the relationship type that a field of the class with the
    /// label `own` names, with the labels it starts and ends at.
    fn relationship_table(&self, own: &str, edge: &Edge) -> TableDef {
        let here = self.graph_labels.get(edge.class.as_str());
        let other = here.cloned().unwrap_or_else(|| graph_label(&edge.class));
        let mut keys = Vec::new();
        if let Some(outgoing) = edge.outgoing {
            let (start, end) = match outgoing {
                true => (own, other.as_str()),
                false => (other.as_str(), own),
            };
            for (is_start, label) in [(true, start), (false, end)] {
                keys.push(Key {
                    line: edge.line,
                    // The label of a class of another file is guessed from its name.
                    guessed: here.is_none() && label == other,
                    ..relation_end(is_start, label)
                });
            }
        }
        let model = edge.model.as_deref().and_then(|m| self.graph_classes.get(m));
        if let Some(model) = model {
            keys.extend(model.keys.iter().cloned());
        }
        TableDef {
            name: graph_relation(&edge.relation),
            // The class of its properties stands for it.
            type_name: edge.model.as_deref().map_or("", last).to_string(),
            columns: model.map(|m| m.columns.clone()).unwrap_or_default(),
            keys,
            ..TableDef::default()
        }
    }

    // -----------------------------------------------------------------------
    // neomodel
    // -----------------------------------------------------------------------

    /// `StringProperty` for `StringProperty(...)` and `neomodel.StringProperty(...)`.
    fn neomodel_property(&self, call: Node) -> Option<&'static str> {
        let full = self.callee(call)?;
        let name = synchronous(last(&full));
        let found = NEOMODEL_PROPERTIES.iter().find(|(p, _)| *p == name);
        found.filter(|_| full.starts_with("neomodel.")).map(|(p, _)| *p)
    }

    fn neomodel_fields(&self, class: &Class<'t, 'a>) -> Fields {
        let mut read = Fields::default();
        for field in &class.fields {
            let Some(call) = field.value.filter(|v| v.kind() == "call") else {
                continue;
            };
            if let Some(property) = self.neomodel_property(call) {
                let (column, keys) = self.neomodel_column(field.name, call, property);
                read.columns.push(column);
                read.keys.extend(keys);
            } else if let Some(edge) = self.neomodel_edge(field.name, call) {
                read.edges.push(edge);
            }
        }
        read
    }

    fn neomodel_column(&self, field: &str, call: Node<'t>, property: &str) -> (ColumnDef, Vec<Key>) {
        let names = Names::default();
        let args = self.args(call);
        let is = |keyword: &str| args.keyword(keyword).is_some_and(|n| is_true(n, self.src));
        let renamed = args.keyword("db_property").map(|n| self.value(n, &names).word());
        let name = match &renamed {
            Some(Some((name, _))) => name.clone(),
            _ => field.to_string(),
        };
        let data_type = NEOMODEL_PROPERTIES
            .iter()
            .find(|(p, _)| *p == property)
            .map_or("", |(_, t)| *t);
        let line = lines(call).0;
        let column = ColumnDef {
            field: if name == field {
                String::new()
            } else {
                field.to_string()
            },
            name: name.clone(),
            data_type: data_type.to_string(),
            // A property that is not required may be missing.
            nullable: Some(!is("required")),
            default: args.keyword("default").map(|n| self.source(n)),
            certain: renamed
                .as_ref()
                .is_none_or(|r| r.as_ref().is_some_and(|(_, whole)| *whole)),
            line,
            ..ColumnDef::default()
        };
        let own = || vec![name.clone()];
        let mut keys = Vec::new();
        if is("unique_index") || property == "UniqueIdProperty" {
            keys.push(key(KeyKind::Unique, "", own()));
        } else if is("index") {
            keys.push(key(KeyKind::Index, "", own()));
        }
        // `vector_index=VectorIndex(dimensions=1536, similarity_function="cosine")`.
        for (keyword, method) in [("vector_index", "vector"), ("fulltext_index", "fulltext")] {
            if let Some(index) = args.keyword(keyword).filter(|n| n.kind() == "call") {
                keys.push(Key {
                    method: method.to_string(),
                    options: self.index_options(index),
                    ..key(KeyKind::Index, "", own())
                });
            }
        }
        for k in &mut keys {
            k.line = line;
        }
        (column, keys)
    }

    /// The settings of an index of neomodel as `name = value`, named as Neo4j
    /// names them in its own statements.
    fn index_options(&self, index: Node<'t>) -> String {
        let args = self.args(index);
        let options = args.keyword.iter().map(|(name, node)| {
            let name = match *name {
                "similarity_function" => "similarity",
                other => other,
            };
            let value = self.value(*node, &Names::default()).plain();
            format!("{name} = {}", value.unwrap_or_else(|| self.source(*node)))
        });
        options.collect::<Vec<_>>().join(", ")
    }

    /// `RelationshipTo('Movie', 'ACTED_IN', model=Role)` and its brothers.
    fn neomodel_edge(&self, field: &str, call: Node<'t>) -> Option<Edge> {
        let full = self.callee(call)?;
        let name = synchronous(last(&full));
        if !full.starts_with("neomodel.") || !NEOMODEL_EDGES.contains(&name) {
            return None;
        }
        let names = Names::default();
        let args = self.args(call);
        let written = |n: Node<'t>| self.value(n, &names).plain().or_else(|| super::dotted(n, self.src));
        let class = args.get(0, "cls_name").and_then(written)?;
        let relation = args
            .get(1, "relation_type")
            .and_then(|n| self.value(n, &names).plain())?;
        Some(Edge {
            field: field.to_string(),
            class: last(&class).to_string(),
            relation,
            outgoing: match name {
                "RelationshipTo" => Some(true),
                "RelationshipFrom" => Some(false),
                _ => None,
            },
            model: args.keyword("model").and_then(|n| super::dotted(n, self.src)),
            line: lines(call).0,
        })
    }

    // -----------------------------------------------------------------------
    // gqlalchemy
    // -----------------------------------------------------------------------

    /// `name: Optional[str] = Field(index=True, exists=True, db=memgraph)`.
    fn gqlalchemy_fields(&self, class: &Class<'t, 'a>) -> Fields {
        let mut read = Fields::default();
        for field in &class.fields {
            let Some(annotation) = field.annotation else { continue };
            let written = text(annotation, self.src);
            if field.name.starts_with('_') || written.contains("ClassVar") {
                continue;
            }
            let (data_type, optional) = gql_type(written);
            let call = field.value.filter(|v| v.kind() == "call");
            let is_field = call.and_then(|c| self.callee(c)).is_some_and(|c| last(&c) == "Field");
            let args = call.filter(|_| is_field).map(|c| self.args(c));
            let is = |keyword: &str| {
                let given = args.as_ref().and_then(|a| a.keyword(keyword));
                given.is_some_and(|n| is_true(n, self.src))
            };
            let default = match (&args, field.value) {
                (Some(args), _) => args.get(0, "default").map(|n| self.source(n)),
                (None, Some(value)) => Some(self.source(value)),
                (None, None) => None,
            };
            let line = lines(field.node).0;
            read.columns.push(ColumnDef {
                name: field.name.to_string(),
                data_type: data_type.to_string(),
                nullable: Some(optional && !is("exists")),
                default,
                certain: true,
                line,
                ..ColumnDef::default()
            });
            for (keyword, kind) in [("unique", KeyKind::Unique), ("index", KeyKind::Index)] {
                if is(keyword) {
                    read.keys.push(Key {
                        line,
                        ..key(kind, "", vec![field.name.to_string()])
                    });
                }
            }
        }
        read
    }
}

/// The type a graph keeps of an annotation of gqlalchemy, and whether it may be
/// missing: `Optional[str]` is `STRING` that may be.
fn gql_type(written: &str) -> (&'static str, bool) {
    let written: String = written.split_whitespace().collect();
    let optional_of = written.strip_prefix("Optional[").and_then(|r| r.strip_suffix(']'));
    let parts: Vec<&str> = written.split('|').filter(|p| *p != "None").collect();
    let (inner, optional) = match optional_of {
        Some(inner) => (inner, true),
        None if parts.len() == 1 && written.contains('|') => (parts[0], true),
        None => (written.as_str(), false),
    };
    let outer = last(inner.split('[').next().unwrap_or("")).to_ascii_lowercase();
    let found = GQL_TYPES.iter().find(|(t, _)| *t == outer);
    (found.map_or("", |(_, t)| *t), optional)
}

/// The label of each class of a file: what `__label__`, or `label` of
/// gqlalchemy, names, else the name of the class.
pub(super) fn labels<'a>(reader: &Reader<'_, 'a>) -> HashMap<&'a str, String> {
    let of = |class: &Class<'_, 'a>| (class.name, reader.label_of(class));
    reader.classes.iter().map(of).collect()
}
