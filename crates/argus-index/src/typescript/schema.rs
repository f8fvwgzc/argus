//! What a TypeScript or JavaScript file says about a database: Drizzle tables,
//! TypeORM and MikroORM entities, Sequelize models, migrations of Knex, TypeORM
//! and Sequelize, and SQL in strings. Mongoose has documents, not tables: its
//! schemas are left out.

mod decorated;
pub(super) mod drizzle;
mod knex;
mod sequelize;
mod typeorm_migration;

use super::strings::{dotted, text_of};
use super::{arguments, children_of_kind, collapse, is_function_value, lines, member_name, text, unwrap, Ctx};
use crate::facts::{plain_text, push_text, template_key, Piece};
use crate::run::is_only_data;
use crate::sites::{may_be_ddl, statements, takes_away, unread, with_characters, Sites};
use argus_core::schema::{Key, SchemaOp, SchemaSite, SchemaSource};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// Most constants that are written into other strings in one file: constants
/// that name each other several times would grow without an end.
const MAX_FILLED: usize = 20_000;

/// Words without which a file says nothing about a schema, apart from SQL.
const WORDS: &[&str] = &[
    "drizzle-orm",
    "pgTable",
    "mysqlTable",
    "sqliteTable",
    "createTable",
    "typeorm",
    "mikro-orm",
    "DataTypes",
    "equelize",
    ".schema",
    "queryRunner",
];

/// The entries of an object or an enum, by name.
type Entries<'t> = Rc<HashMap<String, Node<'t>>>;

/// The schema sites of one file, in the order they run.
pub(super) fn read(root: Node, ctx: &Ctx) -> Vec<SchemaSite> {
    if ctx.file_is_test {
        return Vec::new();
    }
    let written = text(root, ctx.src);
    if !WORDS.iter().any(|w| written.contains(w)) && !may_be_ddl(written) {
        return Vec::new();
    }
    let mut reader = Reader::new(root, ctx);
    let ups = reader.migration();
    if ups.is_empty() {
        reader.find_tables();
        reader.find_entities();
        reader.walk(root, Place::default());
        reader.sequelize_relations();
    } else {
        reader.in_migration = true;
        for up in ups {
            reader.note_parameters(up);
            if let Some(body) = up.child_by_field_name("body") {
                reader.walk(body, Place::default());
            }
        }
    }
    reader.sites.finish()
}

struct Reader<'t, 'a> {
    src: &'a [u8],
    root: Node<'t>,
    /// Local name -> (module, imported name).
    imports: &'a HashMap<String, (String, String)>,
    /// Names of the module that are bound once, with their values.
    constants: HashMap<&'a str, Node<'t>>,
    /// Names bound inside functions: with a value when they are bound once.
    locals: HashMap<&'a str, Option<Node<'t>>>,
    /// Functions declared with a name, wherever they are.
    functions: HashMap<&'a str, Node<'t>>,
    /// Bodies of the enums of the file.
    enums: HashMap<&'a str, Node<'t>>,
    /// Exported names of the module, with the name others import them by.
    exported: HashMap<&'a str, &'a str>,
    classes: Vec<Node<'t>>,
    class_names: HashSet<&'a str>,
    /// Functions bound to `up` and `down`.
    ups: Vec<Node<'t>>,
    has_down: bool,
    /// Decorators in front of `export`, by the class behind it.
    decorators: HashMap<usize, Vec<Node<'t>>>,
    filled: Cell<usize>,
    /// Objects that were looked into, by node: a list of table names is asked
    /// for every table.
    entries: RefCell<HashMap<usize, Entries<'t>>>,
    in_migration: bool,
    /// Functions already followed from `up`.
    followed: HashSet<usize>,
    /// What `up` calls the object that changes the schema.
    runners: HashSet<&'a str>,
    drizzle: drizzle::Objects<'a>,
    /// Entity classes of this file with their tables.
    entities: HashMap<&'a str, String>,
    /// Sequelize models of this file, by variable or class.
    models: HashMap<&'a str, sequelize::Model>,
    /// `Order.belongsTo(...)`: it often stands above the columns of its model.
    relations: Vec<sequelize::Relation<'t, 'a>>,
    sites: Sites<'a>,
}

/// Where the walk over a file is.
#[derive(Clone, Copy, Default)]
struct Place<'a> {
    /// Behind a condition: what is found may not happen.
    conditional: bool,
    in_function: bool,
    /// The variable or property the expression is the value of.
    bound_to: &'a str,
    /// The class around it.
    class: &'a str,
}

impl<'a> Place<'a> {
    fn maybe(self) -> Self {
        Place {
            conditional: true,
            ..self
        }
    }

    fn inside(self) -> Self {
        Place { bound_to: "", ..self }
    }
}

/// One call of a chain: `.notNull()`.
struct Link<'t, 'a> {
    node: Node<'t>,
    name: &'a str,
    args: Vec<Node<'t>>,
}

/// `d.varchar("name").notNull()` taken apart, the first call first.
struct Chain<'t, 'a> {
    /// What the first call is made on: `d`. `None` for `varchar("name")`.
    root: Option<Node<'t>>,
    links: Vec<Link<'t, 'a>>,
}

/// Functions that undo what a migration did.
fn takes_back(name: &str) -> bool {
    matches!(name, "down" | "downgrade" | "rollback" | "revert")
}

fn is_function(node: Node) -> bool {
    is_function_value(node)
        || matches!(
            node.kind(),
            "function_declaration" | "generator_function_declaration" | "method_definition"
        )
}

/// The names a function gives its parameters, `""` for one that is taken apart.
fn parameters<'a>(function: Node, src: &'a [u8]) -> Vec<&'a str> {
    let name = |n: Node| match n.kind() {
        "identifier" => text(n, src),
        _ => "",
    };
    if let Some(single) = function.child_by_field_name("parameter") {
        return vec![name(single)];
    }
    let Some(list) = function.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut c = list.walk();
    let found = list
        .named_children(&mut c)
        .filter(|p| p.kind() != "comment")
        .map(|p| name(p.child_by_field_name("pattern").unwrap_or(p)))
        .collect();
    found
}

impl<'t, 'a> Reader<'t, 'a> {
    fn new(root: Node<'t>, ctx: &'a Ctx) -> Self {
        let mut reader = Reader {
            src: ctx.src,
            root,
            imports: &ctx.import_sources,
            constants: HashMap::new(),
            locals: HashMap::new(),
            functions: HashMap::new(),
            enums: HashMap::new(),
            exported: HashMap::new(),
            classes: Vec::new(),
            class_names: HashSet::new(),
            ups: Vec::new(),
            has_down: false,
            decorators: HashMap::new(),
            filled: Cell::new(0),
            entries: RefCell::new(HashMap::new()),
            in_migration: false,
            followed: HashSet::new(),
            runners: HashSet::new(),
            drizzle: drizzle::Objects::default(),
            entities: HashMap::new(),
            models: HashMap::new(),
            relations: Vec::new(),
            sites: Sites::new(ctx.path, &ctx.out.symbols),
        };
        reader.bind();
        reader
    }

    /// Finds what the names of the file stand for, in one pass.
    fn bind(&mut self) {
        let mut twice: HashSet<&'a str> = HashSet::new();
        let mut stack = vec![(self.root, false)];
        while let Some((n, in_function)) = stack.pop() {
            let mut inside = in_function;
            match n.kind() {
                "comment"
                | "import_statement"
                | "string"
                | "type_annotation"
                | "type_arguments"
                | "interface_declaration"
                | "type_alias_declaration" => continue,
                "variable_declarator" => {
                    let (name, value) = (n.child_by_field_name("name"), n.child_by_field_name("value"));
                    let Some(name) = name else { continue };
                    if name.kind() == "identifier" {
                        let name = text(name, self.src);
                        self.note_function(name, value);
                        if in_function {
                            self.bind_local(name, value);
                        } else if let Some(value) = value.filter(|_| !twice.contains(name)) {
                            if self.constants.insert(name, value).is_some() {
                                self.constants.remove(name);
                                twice.insert(name);
                            }
                        }
                    } else if in_function {
                        self.bind_pattern(name);
                    }
                }
                "assignment_expression" | "augmented_assignment_expression" => {
                    let (left, right) = (n.child_by_field_name("left"), n.child_by_field_name("right"));
                    if let Some(left) = left {
                        let name = match left.kind() {
                            "member_expression" => left.child_by_field_name("property"),
                            _ => Some(left),
                        };
                        let name = name.map_or("", |name| text(name, self.src));
                        self.note_function(name, right);
                        if left.kind() == "identifier" {
                            self.constants.remove(name);
                            twice.insert(name);
                            self.locals.entry(name).and_modify(|v| *v = None);
                        }
                    }
                }
                "pair" | "public_field_definition" | "field_definition" => {
                    let name = n
                        .child_by_field_name("key")
                        .or_else(|| n.child_by_field_name("name"))
                        .or_else(|| n.child_by_field_name("property"));
                    let name = name.map_or("", |name| text(name, self.src));
                    self.note_function(name.trim_matches(['"', '\'']), n.child_by_field_name("value"));
                }
                "enum_declaration" => {
                    if let (Some(name), Some(body)) = (n.child_by_field_name("name"), n.child_by_field_name("body")) {
                        self.enums.insert(text(name, self.src), body);
                    }
                }
                "export_statement" => self.note_exports(n),
                "class_declaration" | "abstract_class_declaration" | "class" => {
                    self.classes.push(n);
                    let name = n.child_by_field_name("name").map(|name| text(name, self.src));
                    self.class_names.extend(name);
                }
                "catch_clause" => {
                    if let Some(p) = n.child_by_field_name("parameter") {
                        self.bind_pattern(p);
                    }
                }
                "for_in_statement" => {
                    if let Some(left) = n.child_by_field_name("left") {
                        self.bind_pattern(left);
                    }
                }
                _ => {}
            }
            if is_function(n) {
                inside = true;
                if let Some(name) = n.child_by_field_name("name") {
                    let name = text(name, self.src);
                    if n.kind() != "method_definition" {
                        self.functions.insert(name, n);
                    }
                    self.note_function(name, Some(n));
                }
                for list in ["parameters", "parameter"] {
                    if let Some(list) = n.child_by_field_name(list) {
                        self.bind_pattern(list);
                    }
                }
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.named_children(&mut c).collect();
            stack.extend(children.into_iter().rev().map(|child| (child, inside)));
        }
    }

    /// Remembers a function that is bound to `up` or `down`.
    fn note_function(&mut self, name: &str, value: Option<Node<'t>>) {
        let Some(function) = value.map(unwrap).filter(|v| is_function(*v)) else {
            return;
        };
        match name {
            "up" => self.ups.push(function),
            "down" => self.has_down = true,
            _ => {}
        }
    }

    fn bind_local(&mut self, name: &'a str, value: Option<Node<'t>>) {
        self.locals.entry(name).and_modify(|v| *v = None).or_insert(value);
    }

    /// Binds every name in a list of parameters or a pattern to an unknown value.
    fn bind_pattern(&mut self, pattern: Node<'t>) {
        let mut stack = vec![pattern];
        while let Some(n) = stack.pop() {
            match n.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => self.bind_local(text(n, self.src), None),
                "type_annotation" | "statement_block" => {}
                "pair_pattern" => stack.extend(n.child_by_field_name("value")),
                "assignment_pattern" | "object_assignment_pattern" => stack.extend(n.child_by_field_name("left")),
                "required_parameter" | "optional_parameter" => stack.extend(n.child_by_field_name("pattern")),
                "formal_parameters" | "object_pattern" | "array_pattern" | "rest_pattern" => {
                    let mut c = n.walk();
                    stack.extend(n.named_children(&mut c));
                }
                _ => {}
            }
        }
    }

    /// `export const x`, `export { x as y }`, and the decorators in front of
    /// `export class`.
    fn note_exports(&mut self, export: Node<'t>) {
        for clause in children_of_kind(export, "export_clause") {
            for item in children_of_kind(clause, "export_specifier") {
                let Some(name) = item.child_by_field_name("name") else {
                    continue;
                };
                let name = text(name, self.src);
                let public = item.child_by_field_name("alias").map_or(name, |a| text(a, self.src));
                self.exported.insert(name, public);
            }
        }
        let Some(declaration) = export.child_by_field_name("declaration") else {
            return;
        };
        match declaration.kind() {
            "lexical_declaration" | "variable_declaration" => {
                for declarator in children_of_kind(declaration, "variable_declarator") {
                    if let Some(name) = declarator.child_by_field_name("name") {
                        let name = text(name, self.src);
                        self.exported.insert(name, name);
                    }
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                self.decorators
                    .insert(declaration.id(), children_of_kind(export, "decorator"));
            }
            _ => {
                if let Some(name) = declaration.child_by_field_name("name") {
                    let name = text(name, self.src);
                    self.exported.insert(name, name);
                }
            }
        }
    }

    /// The functions that do what a migration does, when the file is one: it has
    /// an `up` and a `down`, or a class TypeORM or MikroORM runs.
    fn migration(&self) -> Vec<Node<'t>> {
        let written = text(self.root, self.src);
        let is_one = self.has_down
            || written.contains("MigrationInterface")
            || written.contains("extends Migration")
            || written.contains("queryInterface")
            || written.contains("exports.up")
            || self.exported.contains_key("up");
        if is_one {
            self.ups.clone()
        } else {
            Vec::new()
        }
    }

    // -----------------------------------------------------------------------
    // Values
    // -----------------------------------------------------------------------

    /// What a name stands for here: a variable bound once, or an import.
    fn bound(&self, name: &str) -> Option<Node<'t>> {
        if self.in_migration {
            if let Some(local) = self.locals.get(name) {
                return *local;
            }
        }
        self.constants.get(name).copied()
    }

    /// Looks through parentheses, `as const`, names of constants and members of
    /// constant objects and enums to the value itself.
    fn value(&self, node: Node<'t>) -> Node<'t> {
        let mut cur = unwrap(node);
        for _ in 0..8 {
            let next = match cur.kind() {
                "identifier" | "shorthand_property_identifier" => self.bound(text(cur, self.src)),
                "member_expression" => dotted(cur, self.src).and_then(|written| self.member(&written)),
                _ => None,
            };
            match next {
                Some(next) => cur = unwrap(next),
                None => break,
            }
        }
        cur
    }

    /// The entries of an object, or the members of an enum.
    fn entries(&self, object: Node<'t>) -> Entries<'t> {
        if let Some(known) = self.entries.borrow().get(&object.id()) {
            return known.clone();
        }
        let mut found = HashMap::new();
        let mut c = object.walk();
        for member in object.named_children(&mut c) {
            let (key, value) = match member.kind() {
                "pair" => (member.child_by_field_name("key"), member.child_by_field_name("value")),
                "enum_assignment" => (member.child_by_field_name("name"), member.child_by_field_name("value")),
                "shorthand_property_identifier" => {
                    found.insert(text(member, self.src).to_string(), member);
                    continue;
                }
                _ => continue,
            };
            if let (Some(key), Some(value)) = (member_name(key, self.src), value) {
                found.entry(key).or_insert(value);
            }
        }
        let found = Rc::new(found);
        self.entries.borrow_mut().insert(object.id(), found.clone());
        found
    }

    /// The value of `TABLES.orders`: an entry of a constant object or an enum.
    fn member(&self, written: &str) -> Option<Node<'t>> {
        let (root, path) = written.split_once('.')?;
        let mut path = path.split('.');
        if let Some(body) = self.enums.get(root) {
            return self.entries(*body).get(path.next()?).copied();
        }
        let mut cur = unwrap(self.bound(root)?);
        for name in path {
            // `Object.freeze({ ... })`
            if cur.kind() == "call_expression" {
                cur = arguments(cur).first().copied()?;
            }
            if cur.kind() != "object" {
                return None;
            }
            cur = unwrap(*self.entries(cur).get(name)?);
        }
        Some(cur)
    }

    /// A string taken apart, with the constants of this file filled in. The
    /// lines are those of the string itself.
    fn pieces(&self, node: Node<'t>) -> Option<(Vec<Piece>, (i64, i64))> {
        let node = self.value(node);
        Some((self.filled(node, 0)?, lines(node)))
    }

    fn filled(&self, node: Node<'t>, depth: usize) -> Option<Vec<Piece>> {
        let written = text_of(node, self.src)?;
        let mut out: Vec<Piece> = Vec::new();
        for piece in written.pieces {
            let expr = match piece {
                Piece::Text(t) => {
                    push_text(&mut out, &t);
                    continue;
                }
                Piece::Hole(expr) => expr,
            };
            let known = match expr.contains('.') {
                true => self.member(&expr),
                false => self.bound(&expr),
            };
            let known = known
                .map(unwrap)
                .filter(|_| depth < 4 && self.filled.get() < MAX_FILLED);
            self.filled.set(self.filled.get() + 1);
            let inner = known.and_then(|n| match n.kind() {
                "number" => Some(vec![Piece::Text(text(n, self.src).to_string())]),
                _ => self.filled(n, depth + 1),
            });
            match inner {
                Some(inner) => {
                    for piece in inner {
                        match piece {
                            Piece::Text(t) => push_text(&mut out, &t),
                            hole => out.push(hole),
                        }
                    }
                }
                None => out.push(Piece::Hole(expr)),
            }
        }
        Some(out)
    }

    /// The text of a string, and whether all of it is known. Unknown parts stand
    /// as `${...}`.
    fn word(&self, node: Node<'t>) -> Option<(String, bool)> {
        let (pieces, _) = self.pieces(node)?;
        match plain_text(&pieces) {
            Some(text) => Some((with_characters(text), true)),
            None if pieces.is_empty() => Some((String::new(), true)),
            None => Some((with_characters(template_key(&pieces)), false)),
        }
    }

    /// The text of a string that is known completely.
    fn plain(&self, node: Node<'t>) -> Option<String> {
        self.word(node).filter(|(_, whole)| *whole).map(|(word, _)| word)
    }

    /// The items of a list, with the constant lists spread into it. False when
    /// some of them are not known.
    fn items(&self, node: Node<'t>) -> Option<(Vec<Node<'t>>, bool)> {
        let list = self.value(node);
        if list.kind() != "array" {
            return None;
        }
        let mut items = Vec::new();
        let mut complete = true;
        let mut c = list.walk();
        for item in list.named_children(&mut c).filter(|n| n.kind() != "comment") {
            if item.kind() != "spread_element" {
                items.push(item);
                continue;
            }
            let spread = item
                .named_child(0)
                .map(|n| self.value(n))
                .filter(|n| n.kind() == "array");
            match spread {
                Some(inner) => {
                    let mut c2 = inner.walk();
                    items.extend(inner.named_children(&mut c2).filter(|n| n.kind() != "comment"));
                }
                None => complete = false,
            }
        }
        Some((items, complete))
    }

    /// A list of strings, or one string alone.
    fn words(&self, node: Node<'t>) -> Option<(Vec<String>, bool)> {
        if let Some((word, whole)) = self.word(node) {
            return Some((vec![word], whole));
        }
        let (items, mut whole) = self.items(node)?;
        let mut words = Vec::new();
        for item in items {
            match self.word(item) {
                Some((word, known)) => {
                    whole &= known;
                    words.push(word);
                }
                None => whole = false,
            }
        }
        Some((words, whole))
    }

    /// The value of an entry of an object. Names of constants are looked through.
    fn prop(&self, object: Node<'t>, name: &str) -> Option<Node<'t>> {
        let object = self.value(object);
        if object.kind() != "object" {
            return None;
        }
        self.entries(object).get(name).map(|v| self.value(*v))
    }

    fn is(&self, object: Option<Node<'t>>, name: &str) -> Option<bool> {
        match self.prop(object?, name)?.kind() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    /// The source text of an expression on one line.
    fn source(&self, node: Node) -> String {
        collapse(text(node, self.src))
    }

    /// What a function returns when it does nothing else before: `() => x`,
    /// `() => ({ ... })`, `() => { return x }`.
    fn returned(&self, function: Node<'t>) -> Option<Node<'t>> {
        let body = function.child_by_field_name("body")?;
        if body.kind() != "statement_block" {
            return Some(unwrap(body));
        }
        let result = children_of_kind(body, "return_statement").first()?.named_child(0)?;
        Some(unwrap(result))
    }

    /// The function a name stands for in this file.
    fn function(&self, name: &str) -> Option<Node<'t>> {
        let constant = self.bound(name).map(unwrap).filter(|v| is_function_value(*v));
        constant.or_else(|| self.functions.get(name).copied())
    }

    /// Takes a chain of calls apart. `None` when the node is no call.
    fn chain(&self, node: Node<'t>) -> Option<Chain<'t, 'a>> {
        let mut cur = unwrap(node);
        let mut links = Vec::new();
        let mut root = None;
        while cur.kind() == "call_expression" {
            let Some(function) = cur.child_by_field_name("function").map(unwrap) else {
                break;
            };
            let mut link = Link {
                node: cur,
                name: "",
                args: arguments(cur),
            };
            match function.kind() {
                "identifier" => link.name = text(function, self.src),
                "member_expression" => {
                    link.name = function
                        .child_by_field_name("property")
                        .map_or("", |p| text(p, self.src));
                    root = function.child_by_field_name("object").map(unwrap);
                }
                _ => root = Some(function),
            }
            links.push(link);
            let Some(object) = root else { break };
            let mut inner = object;
            while let Some(next) = inner
                .child_by_field_name("object")
                .filter(|_| inner.kind() == "member_expression")
            {
                inner = unwrap(next);
            }
            if inner.kind() != "call_expression" {
                break;
            }
            root = None;
            cur = inner;
        }
        links.reverse();
        (!links.is_empty()).then_some(Chain { root, links })
    }

    /// The module a name is imported from, and its name there.
    fn imported(&self, name: &str) -> Option<(&'a str, &'a str)> {
        self.imports
            .get(name)
            .map(|(module, name)| (module.as_str(), name.as_str()))
    }

    // -----------------------------------------------------------------------
    // Walk
    // -----------------------------------------------------------------------

    /// Reads what is written below a node, in the order it is written.
    fn walk(&mut self, root: Node<'t>, place: Place<'a>) {
        let mut stack = vec![(root, place)];
        while let Some((n, place)) = stack.pop() {
            let mut inside = place.inside();
            if is_function(n) {
                let name = n
                    .child_by_field_name("name")
                    .map_or(place.bound_to, |name| text(name, self.src));
                // What a migration calls is followed from there.
                if takes_back(name) || (self.in_migration && n.kind() == "function_declaration") {
                    continue;
                }
                if !place.in_function && n.kind() == "function_declaration" {
                    self.drizzle_group(name, n);
                }
                inside.in_function = true;
            }
            match n.kind() {
                "comment"
                | "import_statement"
                | "type_annotation"
                | "type_arguments"
                | "type_parameters"
                | "interface_declaration"
                | "type_alias_declaration"
                | "enum_declaration" => continue,
                "class_declaration" | "abstract_class_declaration" | "class" => {
                    inside.class = n.child_by_field_name("name").map_or("", |name| text(name, self.src));
                    self.entity(n, place);
                }
                "variable_declarator"
                | "pair"
                | "assignment_expression"
                | "public_field_definition"
                | "field_definition" => {
                    let name = ["name", "key", "property", "left"]
                        .iter()
                        .find_map(|field| n.child_by_field_name(field));
                    let name = match name.filter(|n| n.kind() == "member_expression") {
                        Some(member) => member.child_by_field_name("property"),
                        None => name,
                    };
                    inside.bound_to = name.map_or("", |name| text(name, self.src).trim_matches(['"', '\'']));
                    let value = n
                        .child_by_field_name("value")
                        .or_else(|| n.child_by_field_name("right"));
                    if let Some(value) = value.filter(|_| !place.in_function && n.kind() == "variable_declarator") {
                        self.drizzle_group(inside.bound_to, unwrap(value));
                    }
                    stack.extend(value.map(|value| (value, inside)));
                    continue;
                }
                "if_statement" | "ternary_expression" | "switch_case" | "for_statement" | "for_in_statement"
                | "while_statement" | "catch_clause" => inside.conditional = true,
                "statement_block" => {
                    self.push_statements(n, inside, &mut stack);
                    continue;
                }
                "parenthesized_expression"
                | "await_expression"
                | "as_expression"
                | "satisfies_expression"
                | "non_null_expression"
                | "lexical_declaration"
                | "export_statement" => {
                    inside.bound_to = place.bound_to;
                }
                "call_expression" => {
                    self.call(n, place, &mut stack);
                    continue;
                }
                "string" | "template_string" | "binary_expression" if self.sql(n, place) => continue,
                _ => {}
            }
            let mut c = n.walk();
            let children: Vec<Node> = n.named_children(&mut c).collect();
            stack.extend(children.into_iter().rev().map(|child| (child, inside)));
        }
    }

    /// The statements of a block. After an `if` that leaves the function nothing
    /// is certain any more.
    fn push_statements(&self, block: Node<'t>, place: Place<'a>, stack: &mut Vec<(Node<'t>, Place<'a>)>) {
        let mut place = place;
        let mut found = Vec::new();
        let mut c = block.walk();
        for statement in block.named_children(&mut c) {
            found.push((statement, place));
            if statement.kind() == "if_statement" {
                let body = statement.child_by_field_name("consequence");
                let leaves = body.is_some_and(|b| {
                    let last = b
                        .named_child_count()
                        .checked_sub(1)
                        .and_then(|i| b.named_child(i as u32));
                    b.kind() == "return_statement" || last.is_some_and(|s| s.kind() == "return_statement")
                });
                if leaves {
                    place = place.maybe();
                }
            }
        }
        stack.extend(found.into_iter().rev());
    }

    /// Reads a chain of calls, or leaves its parts to the walk.
    fn call(&mut self, node: Node<'t>, place: Place<'a>, stack: &mut Vec<(Node<'t>, Place<'a>)>) {
        let Some(chain) = self.chain(node) else { return };
        if !self.in_migration && (self.drizzle_call(&chain, place) || self.sequelize_call(&chain, place)) {
            return;
        }
        if self.knex_call(&chain, place, stack) {
            return;
        }
        let mut next: Vec<(Node<'t>, Place<'a>)> = Vec::new();
        next.extend(chain.root.map(|root| (root, place.inside())));
        for link in &chain.links {
            if self.in_migration && self.migration_call(&chain, link, place) {
                continue;
            }
            let mut inside = place.inside();
            inside.conditional |= matches!(link.name, "forEach" | "map" | "catch" | "reduce" | "filter");
            for arg in &link.args {
                if self.in_migration {
                    // `queryRunner.query(CREATE_ORDERS)`
                    let is_name = matches!(arg.kind(), "identifier" | "member_expression");
                    if let Some((pieces, at)) = is_name.then(|| self.pieces(*arg)).flatten() {
                        self.sites.add_sql(&pieces, at, !place.conditional);
                        continue;
                    }
                }
                next.push((*arg, inside));
            }
            // sql`CREATE TABLE ...`
            let template = link.node.child_by_field_name("arguments");
            next.extend(template.filter(|t| t.kind() == "template_string").map(|t| (t, inside)));
            if self.in_migration && chain.root.is_none() {
                next.extend(self.follow(link.name).map(|body| (body, inside)));
            }
        }
        stack.extend(next.into_iter().rev());
    }

    /// The body of a function of this file that a migration calls, once.
    fn follow(&mut self, name: &str) -> Option<Node<'t>> {
        let function = self.function(name)?;
        let is_new = self.followed.insert(function.id());
        function.child_by_field_name("body").filter(|_| is_new)
    }

    /// SQL in a string. True when the node is a string: nothing in it is looked
    /// at again.
    fn sql(&mut self, node: Node<'t>, place: Place) -> bool {
        let Some(written) = text_of(node, self.src) else {
            return false;
        };
        let is_ddl = written
            .pieces
            .iter()
            .any(|p| matches!(p, Piece::Text(t) if may_be_ddl(t)));
        if !is_ddl || (!self.in_migration && is_only_data(node, self.src)) {
            return true;
        }
        let Some((pieces, at)) = self.pieces(node) else {
            return true;
        };
        if self.in_migration {
            self.sites.add_sql(&pieces, at, !place.conditional);
            return true;
        }
        for s in statements(&pieces, at) {
            let certain = !place.conditional && s.certain && !takes_away(&s.op);
            self.sites.add(s.lines, SchemaSource::Migration, certain, s.op);
        }
        true
    }

    /// What the first parameters of `up` are: the runner of TypeORM, Sequelize
    /// or MikroORM.
    fn note_parameters(&mut self, up: Node<'t>) {
        if let Some(first) = parameters(up, self.src).first().filter(|p| !p.is_empty()) {
            self.runners.insert(first);
        }
    }

    /// An operation of TypeORM's query runner or Sequelize's query interface.
    fn migration_call(&mut self, chain: &Chain<'t, 'a>, link: &Link<'t, 'a>, place: Place<'a>) -> bool {
        let Some(root) = chain
            .root
            .filter(|_| chain.links.len() == 1 || chain.links[0].node == link.node)
        else {
            return false;
        };
        let written = dotted(root, self.src).unwrap_or_default();
        let name = written.rsplit('.').next().unwrap_or("");
        let is_runner = self.runners.contains(written.as_str()) || matches!(name, "queryRunner" | "queryInterface");
        if !is_runner {
            return false;
        }
        let found = match self.typeorm_operation(link) {
            Some(found) => found,
            None => match self
                .sequelize_operation(link)
                .or_else(|| self.extension_operation(link))
            {
                Some(found) => found,
                None => return false,
            },
        };
        for (op, certain) in found {
            self.sites.add(
                lines(link.node),
                SchemaSource::Migration,
                certain && !place.conditional,
                op,
            );
        }
        true
    }

    /// node-pg-migrate's `pgm.createExtension("vector", { schema: "extensions" })`,
    /// also with a list of names, and `pgm.dropExtension("vector")`, which neither
    /// TypeORM nor Sequelize has. `None` for any other operation.
    fn extension_operation(&self, link: &Link<'t, 'a>) -> Option<Vec<(SchemaOp, bool)>> {
        let creates = match link.name {
            "createExtension" | "addExtension" => true,
            "dropExtension" => false,
            _ => return None,
        };
        let names = match self.items(*link.args.first()?) {
            Some((items, _)) => items,
            None => vec![link.args[0]],
        };
        let schema = link.args.get(1).and_then(|o| self.prop(*o, "schema"));
        let schema = schema.and_then(|s| self.plain(s)).unwrap_or_default();
        let found = names.into_iter().map(|name| {
            let name = self
                .plain(name)
                .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace));
            match name {
                Some(name) if creates => {
                    let schema = schema.clone();
                    (SchemaOp::CreateExtension { name, schema }, true)
                }
                Some(name) => (SchemaOp::DropExtension { name }, true),
                None => (not_read("", link.name), false),
            }
        });
        Some(found.collect())
    }

    /// The table an argument names: a string, or what `getTable("orders")` gave.
    fn table_argument(&self, node: Node<'t>) -> Option<(String, bool)> {
        if let Some(word) = self.word(node) {
            return Some(word);
        }
        let node = self.value(node);
        if node.kind() == "object" {
            // Sequelize: `{ tableName: "orders", schema: "shop" }`
            let (name, whole) = self.word(self.prop(node, "tableName")?)?;
            let schema = self.prop(node, "schema").and_then(|s| self.plain(s));
            let name = schema.map(|s| format!("{s}.{name}")).unwrap_or(name);
            return Some((name, whole));
        }
        let chain = self.chain(node)?;
        let link = chain.links.last().filter(|l| l.name == "getTable")?;
        self.word(*link.args.first()?)
    }

    /// The default of a column as SQL: `'new'`, `0`, `true`. `None` when the
    /// program computes it.
    fn literal(&self, node: Node<'t>) -> Option<String> {
        let node = self.value(node);
        match node.kind() {
            "number" | "true" | "false" | "unary_expression" => Some(self.source(node)),
            "null" | "undefined" => None,
            "object" | "array" => Some(crate::sites::sql_literal(&self.json(node, 0)?)),
            _ => self.word(node).map(|(word, _)| crate::sites::sql_literal(&word)),
        }
    }

    /// An object or a list of literals as JSON.
    fn json(&self, node: Node<'t>, depth: usize) -> Option<String> {
        let node = self.value(node);
        self.filled.set(self.filled.get() + 1);
        if depth > 8 || self.filled.get() > MAX_FILLED {
            return None;
        }
        let quoted = |word: &str| format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\""));
        let mut c = node.walk();
        match node.kind() {
            "number" | "true" | "false" | "null" => Some(text(node, self.src).to_string()),
            "array" => {
                let items: Option<Vec<String>> = node.named_children(&mut c).map(|n| self.json(n, depth + 1)).collect();
                Some(format!("[{}]", items?.join(",")))
            }
            "object" => {
                let entries: Option<Vec<String>> = node
                    .named_children(&mut c)
                    .map(|n| {
                        let key = member_name(n.child_by_field_name("key"), self.src)?;
                        let value = self.json(n.child_by_field_name("value")?, depth + 1)?;
                        Some(format!("{}:{value}", quoted(&key)))
                    })
                    .collect();
                Some(format!("{{{}}}", entries?.join(",")))
            }
            _ => self.plain(node).map(|word| quoted(&word)),
        }
    }
}

/// Keys for one table, each as an operation of its own.
fn add_keys(table: &str, keys: Vec<Key>) -> impl Iterator<Item = SchemaOp> + '_ {
    keys.into_iter().map(|key| SchemaOp::AddKey {
        table: table.to_string(),
        key,
    })
}

/// An operation this reader does not understand.
fn not_read(table: &str, operation: &str) -> SchemaOp {
    unread(table, format!("the operation {operation}"))
}
