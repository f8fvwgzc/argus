//! What a Python file says about a database: SQLAlchemy, SQLModel and Django
//! models, Alembic and Django migrations, the classes of neomodel and
//! gqlalchemy, and SQL and Cypher in strings.

mod alchemy;
mod alembic;
mod django;
mod neomodel;
mod values;

use super::strings::{dotted, text_of};
use super::{lines, text, Args, Ctx};
use crate::run::{is_only_data, By};
use crate::sites::{as_cypher, cypher_statements, may_be_ddl, takes_away, Sites};
use argus_core::schema::{SchemaOp, SchemaSite, SchemaSource};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// The schema sites of one file, in the order they run.
pub(super) fn read(root: Node, ctx: &Ctx) -> Vec<SchemaSite> {
    if ctx.file_is_test {
        return Vec::new();
    }
    let written = text(root, ctx.src);
    let framework = [
        "sqlalchemy",
        "sqlmodel",
        "alembic",
        "django",
        ".Model",
        "neomodel",
        "gqlalchemy",
    ];
    let constraint = ctx.imports_graph && written.to_ascii_lowercase().contains("constraint");
    if !framework.iter().any(|w| written.contains(w)) && !may_be_ddl(written) && !constraint {
        return Vec::new();
    }
    let mut reader = Reader::new(root, ctx);
    if reader.is_alembic() {
        reader.alembic();
    } else if let Some(migration) = reader.django_migration() {
        reader.migrate_django(migration);
    } else {
        reader.walk(root);
    }
    reader.sites.finish()
}

struct Reader<'t, 'a> {
    src: &'a [u8],
    path: &'a str,
    root: Node<'t>,
    /// Local name -> the dotted name it was imported as.
    imports: HashMap<&'a str, String>,
    /// Modules whose names were all imported (`from sqlalchemy import *`).
    stars: Vec<String>,
    /// Names of the module that are assigned once, with what they are assigned.
    values: HashMap<&'a str, Node<'t>>,
    functions: HashMap<&'a str, Node<'t>>,
    /// Classes in the order they are written: a base comes before what extends it.
    classes: Vec<Class<'t, 'a>>,
    /// Flask's `db`: what has a `Model` and a `Column`.
    databases: HashSet<&'a str>,
    /// Names that a class of this file extends.
    extended: HashSet<String>,
    /// What the classes read so far turned out to be, and the variables that
    /// hold a `Table(...)`.
    known: HashMap<&'a str, Known>,
    /// The classes of a graph read so far, with what they give to the classes
    /// that extend them.
    graph_classes: HashMap<&'a str, neomodel::GraphClass>,
    /// The label of each class of the file, should it be one of nodes.
    graph_labels: HashMap<&'a str, String>,
    /// The relationship types that fields named, with their ends and the class
    /// of their properties.
    graph_edges: HashSet<(String, Vec<String>, String)>,
    /// Strings that something in this file runs as a statement, by node id, and
    /// as Cypher once that is asked ([`super::sql::cypher_runner`]).
    running: &'a HashMap<usize, By>,
    cypher_running: &'a OnceCell<HashMap<usize, By>>,
    /// Whether the file imports a package of a graph database, and one of SQL.
    imports_graph: bool,
    imports_database: bool,
    sites: Sites<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Alchemy,
    SqlModel,
    Django,
    /// neomodel and gqlalchemy.
    Graph,
}

/// A class that turned out to be a model or a part of one.
struct Known {
    family: Family,
    /// Its table; `None` for an abstract class.
    table: Option<String>,
    /// Field -> column.
    columns: HashMap<String, String>,
    has_key: bool,
    /// It names the tables of the classes that extend it after their class.
    names_tables: bool,
}

/// A class as it is written.
struct Class<'t, 'a> {
    node: Node<'t>,
    name: &'a str,
    /// Base classes as written, without type arguments.
    bases: Vec<String>,
    /// `class Hero(SQLModel, table=True)`
    keywords: Vec<(&'a str, Node<'t>)>,
    fields: Vec<Field<'t, 'a>>,
    /// Methods with the names of their decorators.
    methods: Vec<(&'a str, Node<'t>, Vec<String>)>,
    /// Classes in its body (Django's `class Meta`).
    inner: Vec<Node<'t>>,
    /// Behind a condition, or made inside a function.
    certain: bool,
}

/// `name: annotation = value` in the body of a class.
struct Field<'t, 'a> {
    name: &'a str,
    annotation: Option<Node<'t>>,
    value: Option<Node<'t>>,
    node: Node<'t>,
}

impl<'t> Class<'t, '_> {
    fn value(&self, name: &str) -> Option<Node<'t>> {
        self.fields.iter().find(|f| f.name == name).and_then(|f| f.value)
    }

    fn keyword(&self, name: &str) -> Option<Node<'t>> {
        self.keywords.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }
}

/// Where the walk over a file is.
#[derive(Clone, Copy, Default)]
struct Place<'a> {
    /// Behind a condition: what is found may not happen.
    conditional: bool,
    in_function: bool,
    /// The name the expression is assigned to.
    bound_to: &'a str,
}

fn is_true(node: Node, src: &[u8]) -> bool {
    text(node, src) == "True"
}

/// Functions that undo what a migration did.
fn takes_back(function: &str) -> bool {
    let name = function.trim_start_matches('_');
    ["downgrade", "down", "rollback", "revert"]
        .iter()
        .any(|w| name == *w || name.strip_prefix(w).is_some_and(|rest| rest.starts_with('_')))
}

/// The statements of an `else` or a `finally`.
fn child_block(clause: Node) -> Option<Node> {
    let mut c = clause.walk();
    let block = clause.named_children(&mut c).find(|n| n.kind() == "block");
    block
}

/// The last segment of a dotted name.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

impl<'t, 'a> Reader<'t, 'a> {
    fn new(root: Node<'t>, ctx: &'a Ctx) -> Self {
        let src = ctx.src;
        let mut imports = HashMap::new();
        for i in &ctx.out.imports {
            // `import a.b` binds `a`.
            let (local, full) = match (i.name.as_str(), i.alias.split_once('.')) {
                ("", Some((first, _))) => (first, first.to_string()),
                ("", None) => (i.alias.as_str(), i.module.clone()),
                (name, _) => (i.alias.as_str(), format!("{}.{name}", i.module)),
            };
            imports.insert(local, full);
        }
        let mut reader = Reader {
            src,
            path: ctx.path,
            root,
            imports,
            stars: Vec::new(),
            values: HashMap::new(),
            functions: HashMap::new(),
            classes: Vec::new(),
            databases: HashSet::new(),
            extended: HashSet::new(),
            known: HashMap::new(),
            graph_classes: HashMap::new(),
            graph_labels: HashMap::new(),
            graph_edges: HashSet::new(),
            running: &ctx.running,
            cypher_running: &ctx.cypher_running,
            imports_graph: ctx.imports_graph,
            imports_database: ctx.imports_database,
            sites: Sites::new(ctx.path, &ctx.out.symbols),
        };
        reader.bind_module();
        reader.find_classes();
        reader.graph_labels = neomodel::labels(&reader);
        reader.find_databases();
        let bases = reader.classes.iter().flat_map(|c| c.bases.iter().cloned());
        reader.extended = bases.collect();
        reader
    }

    /// Finds what the names of the module stand for. Walks its statements and
    /// stays out of functions and classes.
    fn bind_module(&mut self) {
        let mut times: HashMap<&'a str, usize> = HashMap::new();
        let mut stack = vec![self.root];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "function_definition" => {
                    if let Some(name) = n.child_by_field_name("name") {
                        self.functions.insert(text(name, self.src), n);
                    }
                    continue;
                }
                "class_definition" => continue,
                "import_from_statement" => {
                    let mut c = n.walk();
                    let star = n.named_children(&mut c).any(|i| i.kind() == "wildcard_import");
                    if let Some(module) = n.child_by_field_name("module_name").filter(|_| star) {
                        self.stars.push(text(module, self.src).to_string());
                    }
                    continue;
                }
                "assignment" | "augmented_assignment" | "for_statement" => {
                    if let Some(left) = n.child_by_field_name("left") {
                        let right = n.child_by_field_name("right").filter(|_| n.kind() == "assignment");
                        let mut c = left.walk();
                        let parts: Vec<Node> = if left.kind() == "identifier" {
                            vec![left]
                        } else {
                            left.named_children(&mut c).collect()
                        };
                        for name in parts.into_iter().filter(|p| p.kind() == "identifier") {
                            let name = text(name, self.src);
                            let count = times.entry(name).or_insert(0);
                            *count += 1;
                            match right {
                                Some(value) if *count == 1 && left.kind() == "identifier" => {
                                    self.values.insert(name, value);
                                }
                                _ => {
                                    self.values.remove(name);
                                }
                            }
                        }
                    }
                    if n.kind() != "for_statement" {
                        continue;
                    }
                }
                _ => {}
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
    }

    /// Reads every class of the file, in the order they are written.
    fn find_classes(&mut self) {
        let mut stack = vec![(self.root, true)];
        while let Some((n, certain)) = stack.pop() {
            let certain = certain && !matches!(n.kind(), "function_definition" | "if_statement" | "try_statement");
            if n.kind() == "class_definition" {
                self.classes.extend(self.class_of(n, certain));
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.named_children(&mut c).collect();
            stack.extend(children.into_iter().rev().map(|child| (child, certain)));
        }
    }

    fn class_of(&self, node: Node<'t>, certain: bool) -> Option<Class<'t, 'a>> {
        let mut class = Class {
            node,
            name: text(node.child_by_field_name("name")?, self.src),
            bases: Vec::new(),
            keywords: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner: Vec::new(),
            certain,
        };
        if let Some(bases) = node.child_by_field_name("superclasses") {
            let mut c = bases.walk();
            for base in bases.named_children(&mut c) {
                if base.kind() == "keyword_argument" {
                    let (name, value) = (base.child_by_field_name("name"), base.child_by_field_name("value"));
                    class
                        .keywords
                        .extend(name.zip(value).map(|(n, v)| (text(n, self.src), v)));
                    continue;
                }
                let named = match base.kind() {
                    "subscript" => base.child_by_field_name("value"),
                    _ => Some(base),
                };
                class.bases.extend(named.and_then(|n| dotted(n, self.src)));
            }
        }
        let body = node.child_by_field_name("body")?;
        let mut c = body.walk();
        for statement in body.named_children(&mut c) {
            match statement.kind() {
                "expression_statement" => {
                    let assignment = statement.named_child(0).filter(|a| a.kind() == "assignment");
                    let Some(assignment) = assignment else { continue };
                    let left = assignment
                        .child_by_field_name("left")
                        .filter(|l| l.kind() == "identifier");
                    let Some(left) = left else { continue };
                    class.fields.push(Field {
                        name: text(left, self.src),
                        annotation: assignment.child_by_field_name("type"),
                        value: assignment.child_by_field_name("right"),
                        node: assignment,
                    });
                }
                "class_definition" => class.inner.push(statement),
                "function_definition" => {
                    if let Some(name) = statement.child_by_field_name("name") {
                        class.methods.push((text(name, self.src), statement, Vec::new()));
                    }
                }
                "decorated_definition" => {
                    let definition = statement.child_by_field_name("definition");
                    let Some(definition) = definition.filter(|d| d.kind() == "function_definition") else {
                        continue;
                    };
                    let Some(name) = definition.child_by_field_name("name") else {
                        continue;
                    };
                    let mut c2 = statement.walk();
                    let decorators = statement
                        .named_children(&mut c2)
                        .filter(|d| d.kind() == "decorator")
                        .filter_map(|d| dotted(super::decorator_expr(d)?, self.src))
                        .collect();
                    class.methods.push((text(name, self.src), definition, decorators));
                }
                _ => {}
            }
        }
        Some(class)
    }

    /// `db` of `class Order(db.Model)` with a `db.Column(...)` in it: the object
    /// of Flask-SQLAlchemy, wherever it is made.
    fn find_databases(&mut self) {
        let mut found = HashSet::new();
        for class in &self.classes {
            for base in &class.bases {
                let Some(root) = base.strip_suffix(".Model").filter(|r| !r.contains('.')) else {
                    continue;
                };
                let from_django = self.imports.get(root).is_some_and(|m| m.contains("django"));
                let makes_columns = class.fields.iter().filter_map(|f| f.value).any(|v| {
                    let callee = v.child_by_field_name("function").and_then(|f| dotted(f, self.src));
                    callee.is_some_and(|c| c == format!("{root}.Column") || c == format!("{root}.mapped_column"))
                });
                if !from_django && (makes_columns || self.is_flask_database(root)) {
                    found.extend(self.local_name(root));
                }
            }
        }
        self.databases = found;
    }

    /// `db = SQLAlchemy()` in this file.
    fn is_flask_database(&self, name: &str) -> bool {
        self.values
            .get(name)
            .and_then(|v| v.child_by_field_name("function"))
            .and_then(|f| dotted(f, self.src))
            .is_some_and(|maker| last(&maker) == "SQLAlchemy")
    }

    /// The name as it stands in the source: an import or a variable.
    fn local_name(&self, name: &str) -> Option<&'a str> {
        let imported = self.imports.get_key_value(name).map(|(k, _)| *k);
        imported.or_else(|| self.values.get_key_value(name).map(|(k, _)| *k))
    }

    /// The whole dotted name of what is written: `sqlalchemy.Column` for `sa.Column`.
    fn full(&self, written: &str) -> String {
        let (root, rest) = match written.split_once('.') {
            Some((root, rest)) => (root, rest),
            None => (written, ""),
        };
        let join = |module: &str| match rest {
            "" => module.to_string(),
            rest => format!("{module}.{rest}"),
        };
        if self.databases.contains(root) {
            return join("flask_sqlalchemy");
        }
        if let Some(module) = self.imports.get(root) {
            return join(module);
        }
        let own = self.values.contains_key(root) || self.functions.contains_key(root);
        match self.stars.iter().find(|_| !own && rest.is_empty()) {
            Some(module) => format!("{module}.{written}"),
            None => written.to_string(),
        }
    }

    fn full_name(&self, node: Node) -> Option<String> {
        dotted(node, self.src).map(|written| self.full(&written))
    }

    /// The whole dotted name of what a call calls.
    fn callee(&self, call: Node) -> Option<String> {
        if call.kind() != "call" {
            return None;
        }
        self.full_name(call.child_by_field_name("function")?)
    }

    fn args(&self, call: Node<'t>) -> Args<'t, 'a> {
        Args::of(call, self.src)
    }

    /// Reads models and SQL in the order they are written.
    fn walk(&mut self, root: Node<'t>) {
        let classes = std::mem::take(&mut self.classes);
        let by_node: HashMap<usize, &Class<'t, 'a>> = classes.iter().map(|c| (c.node.id(), c)).collect();
        let mut stack = vec![(root, Place::default())];
        while let Some((n, place)) = stack.pop() {
            let mut inside = Place { bound_to: "", ..place };
            match n.kind() {
                "comment" | "import_statement" | "import_from_statement" | "type" => continue,
                "class_definition" => {
                    let is_model = by_node.get(&n.id()).is_some_and(|class| self.class(class));
                    if is_model {
                        // Its fields are read; its methods can hold SQL.
                        let body = n.child_by_field_name("body");
                        self.push_definitions(body, inside, &mut stack);
                        continue;
                    }
                }
                "function_definition" => {
                    let name = n.child_by_field_name("name").map_or("", |name| text(name, self.src));
                    if takes_back(name) {
                        continue;
                    }
                    inside.in_function = true;
                }
                "if_statement"
                | "while_statement"
                | "for_statement"
                | "match_statement"
                | "except_clause"
                | "conditional_expression" => inside.conditional = true,
                "expression_statement" => {
                    let alone = n.named_child(0).filter(|_| n.named_child_count() == 1);
                    // A string that stands alone is documentation.
                    if alone.is_some_and(|e| matches!(e.kind(), "string" | "concatenated_string")) {
                        continue;
                    }
                }
                "assignment" => {
                    let left = n.child_by_field_name("left").filter(|l| l.kind() == "identifier");
                    inside.bound_to = left.map_or("", |l| text(l, self.src));
                    stack.extend(n.child_by_field_name("right").map(|right| (right, inside)));
                    continue;
                }
                "call" if self.alchemy_call(n, place) => continue,
                "string" | "concatenated_string" | "binary_operator" | "call" if self.sql(n, place) => continue,
                _ => {}
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.named_children(&mut c).collect();
            stack.extend(children.into_iter().rev().map(|child| (child, inside)));
        }
    }

    fn push_definitions(&self, body: Option<Node<'t>>, place: Place<'a>, stack: &mut Vec<(Node<'t>, Place<'a>)>) {
        let Some(body) = body else { return };
        let mut c = body.walk();
        let definitions: Vec<Node> = body
            .named_children(&mut c)
            .filter(|n| {
                matches!(
                    n.kind(),
                    "function_definition" | "decorated_definition" | "class_definition"
                )
            })
            .collect();
        stack.extend(definitions.into_iter().rev().map(|d| (d, place)));
    }

    /// SQL or Cypher in a string outside of a migration. True when the node is
    /// a string: nothing in it is looked at again.
    fn sql(&mut self, node: Node<'t>, place: Place) -> bool {
        let Some(t) = text_of(node, self.src) else { return false };
        if let Some(cypher) = as_cypher(&t.pieces) {
            // The constraints, indexes and tables that a call runs.
            let by = t.nodes.iter().filter_map(|n| self.running.get(n)).min().copied();
            let by = super::sql::cypher_runner(self.cypher_running, self.root, self.src, &t.nodes, by);
            let runs = by == Some(By::Library) || by == Some(By::Word) && self.imports_graph;
            for s in cypher_statements(&cypher, lines(node)).into_iter().filter(|_| runs) {
                let certain = !place.conditional && !takes_away(&s.op);
                self.sites.add(s.lines, SchemaSource::Migration, certain, s.op);
            }
            return true;
        }
        let is_ddl = t.pieces.iter().any(|p| match p {
            crate::facts::Piece::Text(t) => may_be_ddl(t),
            crate::facts::Piece::Hole(_) => false,
        });
        // A file of a graph database that imports nothing of SQL sends it no SQL:
        // `ALTER TABLE User ADD age INT64` there is Kuzu's.
        let of_graph_only = self.imports_graph && !self.imports_database;
        if is_ddl && !of_graph_only && !is_only_data(node, self.src) {
            if let values::Value::Text(pieces, at) = self.value(node, &values::Names::default()) {
                self.add_code_sql(&pieces, at, !place.conditional);
            }
        }
        true
    }

    fn add_code_sql(&mut self, pieces: &[crate::facts::Piece], at: (i64, i64), certain: bool) {
        for s in crate::sites::statements(pieces, at) {
            let certain = certain && s.certain && !takes_away(&s.op);
            self.sites.add(s.lines, SchemaSource::Migration, certain, s.op);
        }
    }

    /// Reads a class. True when it is a model or a part of one.
    fn class(&mut self, class: &Class<'t, 'a>) -> bool {
        let known = self
            .sql_model(class)
            .or_else(|| self.graph_model(class))
            .or_else(|| self.django_model(class))
            .or_else(|| self.alchemy_model(class));
        let is_model = known.is_some();
        self.known.extend(known.map(|known| (class.name, known)));
        is_model
    }

    /// Adds what a class says.
    fn add_model(&mut self, class: &Class<'t, 'a>, certain: bool, op: SchemaOp) {
        self.sites
            .add(lines(class.node), SchemaSource::Model, certain && class.certain, op);
    }

    /// The bases of a class that give it columns this file cannot show: what is
    /// imported from the repository, or a class of this file that has some.
    fn includes(&self, class: &Class) -> Vec<String> {
        let frameworks = [
            "sqlalchemy",
            "sqlmodel",
            "flask_sqlalchemy",
            "django.db",
            "django.contrib.gis.db",
            "pydantic",
            "typing",
            "abc",
        ];
        class
            .bases
            .iter()
            .filter(|base| {
                if let Some(known) = self.known.get(base.as_str()) {
                    return known.table.is_none();
                }
                let root = base.split('.').next().unwrap_or("");
                let full = self.full(base);
                self.imports.contains_key(root)
                    && !self.databases.contains(root)
                    && !frameworks
                        .iter()
                        .any(|f| full.strip_prefix(f).is_some_and(|r| r.is_empty() || r.starts_with('.')))
            })
            .cloned()
            .collect()
    }

    /// The source text of an expression on one line.
    fn source(&self, node: Node) -> String {
        text(node, self.src).split_whitespace().collect::<Vec<_>>().join(" ")
    }
}
