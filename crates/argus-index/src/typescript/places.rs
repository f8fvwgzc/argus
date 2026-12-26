//! Which function, class or file has a name, and what the name is given there: `app`
//! in `function build() { const app = Fastify(); }` is not the `app` of the function
//! beside it.

use crate::typescript::imports::loaded_module;
use crate::typescript::strings::dotted;
use crate::typescript::{exports_target, is_class_value, is_function_value, member_name, text, unwrap, ExportsTarget};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// A name as it is used (`app`, `this.app`), and the place that has it: 0 is the file.
/// What has no name begins with a parenthesis, which no name does.
pub(super) type Name = (usize, String);

/// What a name stands for in the place that has it.
#[derive(Clone, Copy)]
enum Bound<'t> {
    /// `let app;`
    Nothing,
    Value(Node<'t>),
    /// A function or a class that is written there.
    Definition(Node<'t>),
    /// A parameter, or a variable that is given more than one thing.
    Unknown,
}

/// What a loop has a name for: each element of a list, or a member of each.
#[derive(Clone, Copy)]
pub(super) struct Each<'s, 't> {
    pub(super) list: Node<'t>,
    /// `route` in `routes.forEach(({ path, route }) => app.use(path, route))`
    pub(super) member: Option<&'s str>,
}

/// Where a function has a name from: which argument, and what of it.
pub(super) struct Taken<'t> {
    pub(super) at: usize,
    /// `url` in `({ url }) => fetch(url)` and in `(options) => fetch(options.url)`, "" for
    /// the argument itself.
    pub(super) member: String,
    /// What it is when nothing is given: `GET` in `({ method = "GET" }) => ...`.
    pub(super) or: Option<Node<'t>>,
}

/// What a variable takes out of an object: `const { url, method = "GET" } = options`.
#[derive(Clone)]
pub(super) struct Piece<'t> {
    pub(super) object: Node<'t>,
    pub(super) member: String,
    /// What it is when the object has none.
    pub(super) or: Option<Node<'t>>,
}

/// Most names that one pattern has, or the arguments of one function. Nobody writes more.
const MOST_PIECES: usize = 100;

/// Statements whose code runs only in some cases, or more than once.
const SOMETIMES: &[&str] = &[
    "catch_clause",
    "do_statement",
    "for_in_statement",
    "for_statement",
    "if_statement",
    "switch_case",
    "switch_default",
    "ternary_expression",
    "while_statement",
];

/// Whether the code in a node runs when something calls it.
fn opens_a_place(kind: &str) -> bool {
    matches!(
        kind,
        "arrow_function"
            | "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

struct Place<'s, 't> {
    node: Node<'t>,
    around: usize,
    is_class: bool,
    /// What other code calls it, `default` for a default export without a name; "" for
    /// a callback.
    name: &'s str,
    /// Of a class those that its constructor keeps under the same name.
    parameters: HashSet<&'s str>,
    /// The first parameter, when it is a plain name: what a plugin registers on.
    first: Option<&'s str>,
    names: HashMap<String, Bound<'t>>,
    /// The last name of the type that a name is declared with, and where that is written.
    types: HashMap<String, (&'s str, Option<Node<'t>>)>,
}

pub(super) struct Places<'s, 't> {
    src: &'s [u8],
    /// In the order in which they begin, one before those inside of it.
    all: Vec<Place<'s, 't>>,
    /// Those around the place where the walk is.
    open: Vec<usize>,
    /// The nodes around the one where the walk is.
    path: Vec<Node<'t>>,
    /// The names under which other files know a variable of the file.
    exported: HashMap<String, BTreeSet<String>>,
    /// The names at the top that other files can import, also under another one.
    shared: HashSet<String>,
    /// Functions whose variable is declared as a plugin of Fastify, by node id.
    plugins: HashSet<usize>,
    /// The names that loops have, nothing for a name of more than one.
    loops: HashMap<Name, Option<Each<'s, 't>>>,
    /// Every call and construction, one before those inside of it.
    pub(super) calls: Vec<Node<'t>>,
    /// What the variables, fields and exports of the file are given, in this order.
    pub(super) held: Vec<(Name, Node<'t>)>,
    /// What a parameter is when nothing is given for it: `(order, tx = db) => {}`.
    pub(super) defaults: Vec<(Name, Node<'t>)>,
    /// What is put behind the text of a name: `url += "/items"`.
    pub(super) added: Vec<(Name, Node<'t>)>,
    /// What a name is given by code that does not run each time, by node. Asking a node for
    /// what is around it takes long in a big file, and here that is known.
    sometimes: HashSet<usize>,
    /// The calls that are awaited, by node.
    awaited: HashSet<usize>,
    /// The names that are taken out of an object, nothing for one that is given more.
    pieces: HashMap<Name, Option<Piece<'t>>>,
    /// The methods of the classes by their names.
    methods: HashMap<(usize, &'s str), Node<'t>>,
    /// The types that the file gives a name: `type Tx = Prisma.TransactionClient`.
    aliases: HashMap<&'s str, Node<'t>>,
}

/// The names in a parameter or in a pattern: `{ app, db: { url } }`.
pub(crate) fn names_in<'s>(pattern: Node, src: &'s [u8]) -> Vec<&'s str> {
    let mut found = Vec::new();
    let mut left = vec![pattern];
    while let Some(node) = left.pop() {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => found.push(text(node, src)),
            "object_pattern" | "array_pattern" | "rest_pattern" => {
                let mut c = node.walk();
                left.extend(node.named_children(&mut c));
            }
            "pair_pattern" => left.extend(node.child_by_field_name("value")),
            "assignment_pattern" | "object_assignment_pattern" => left.extend(node.child_by_field_name("left")),
            "required_parameter" | "optional_parameter" => left.extend(node.child_by_field_name("pattern")),
            _ => {}
        }
    }
    found
}

/// The parameters of a function; `x => x` has one without parentheses.
fn parameters(function: Node) -> Vec<Node> {
    let Some(list) = function.child_by_field_name("parameters") else {
        return function.child_by_field_name("parameter").into_iter().collect();
    };
    let mut c = list.walk();
    let found: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
    found
}

/// What a parameter with a plain name is when nothing is given for it.
fn default_of(parameter: Node) -> Option<Node> {
    let of = |name: &str, value: &str| {
        let name = parameter.child_by_field_name(name).filter(|n| n.kind() == "identifier");
        parameter.child_by_field_name(value).filter(|_| name.is_some())
    };
    of("pattern", "value").or_else(|| of("left", "right"))
}

/// The member that stands for what is left of an object whose method has a name of its own:
/// `rest` in `({ method, ...rest }) => ...`. It says nothing about a request.
pub(super) const REST: &str = "...";

/// How far a pattern is looked into. Each `{ a: ... }` in it is two steps.
const MOST_INSIDE: usize = 100;

/// Which part of what a function is given has this name: its member, and what it is when
/// it is not given. `left` steps are still made into the pattern.
fn part_of<'t>(pattern: Node<'t>, name: &str, src: &[u8], left: usize) -> Option<(String, Option<Node<'t>>)> {
    let left = left.checked_sub(1)?;
    let inside = |node: Node<'t>| part_of(node, name, src, left);
    let part = |field: &str| pattern.child_by_field_name(field);
    // A default stands for the whole of what is on its left.
    let or = |(member, or): (String, Option<Node<'t>>), default: Option<Node<'t>>, whole: &str| {
        let is_whole = member == whole;
        (member, or.or(default.filter(|_| is_whole)))
    };
    match pattern.kind() {
        "identifier" => (text(pattern, src) == name).then(|| (String::new(), None)),
        "shorthand_property_identifier_pattern" => (text(pattern, src) == name).then(|| (name.to_string(), None)),
        "required_parameter" | "optional_parameter" => Some(or(inside(part("pattern")?)?, part("value"), "")),
        "assignment_pattern" => Some(or(inside(part("left")?)?, part("right"), "")),
        "object_assignment_pattern" => Some(or(inside(part("left")?)?, part("right"), name)),
        "object_pattern" => {
            let mut c = pattern.walk();
            let parts: Vec<Node> = pattern.named_children(&mut c).collect();
            let named = parts.iter().find_map(|part| inside(*part));
            named.or_else(|| {
                let rest = parts.last().filter(|last| last.kind() == "rest_pattern")?;
                rest.named_child(0).filter(|rest| text(*rest, src) == name)?;
                // Only for the one that is meant: asked at each level, it is twice the work of the last.
                let has_method = parts.iter().any(|part| part_of(*part, "method", src, left).is_some());
                Some((if has_method { REST } else { "" }.to_string(), None))
            })
        }
        "pair_pattern" => {
            let key = member_name(part("key"), src)?;
            let (member, or) = inside(part("value")?)?;
            let member = if member.is_empty() {
                key
            } else {
                format!("{key}.{member}")
            };
            Some((member, or))
        }
        _ => None,
    }
}

/// The list that a function is called for each element of: `routes` in
/// `routes.forEach((route) => ...)`.
fn list_of<'t>(function: Node<'t>, path: &[Node<'t>], src: &[u8]) -> Option<Node<'t>> {
    let [.., call, args] = path else { return None };
    let called = call
        .child_by_field_name("function")
        .filter(|_| args.kind() == "arguments")?;
    let method = text(called.child_by_field_name("property")?, src);
    let is_first = args.named_child(0).is_some_and(|first| first.id() == function.id());
    called
        .child_by_field_name("object")
        .filter(|_| is_first && matches!(method, "forEach" | "map"))
}

/// What is given to a variable in the end: `express()` in `module.exports = express()`.
fn assigned(value: Node) -> Node {
    let mut value = value;
    while let Some(right) = value
        .child_by_field_name("right")
        .filter(|_| value.kind() == "assignment_expression")
    {
        value = unwrap(right);
    }
    value
}

/// The type that is written at a name, and its last name.
fn type_at<'s, 't>(node: Node<'t>, src: &'s [u8]) -> Option<(&'s str, Option<Node<'t>>)> {
    let declared = node.child_by_field_name("type")?;
    Some((type_name(declared, src), Some(declared)))
}

/// The last name of a declared type: `Application` for `: express.Application | null`.
fn type_name<'s>(declared: Node, src: &'s [u8]) -> &'s str {
    let written = text(declared, src).trim_start_matches([':', '?', ' ']);
    let end = written.find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$' | '.'));
    let whole = &written[..end.unwrap_or(written.len())];
    whole.rsplit('.').next().unwrap_or(whole)
}

/// What an exported value is: `router` in `router.routes()` of Koa too.
fn exported_name<'s>(value: Node, src: &'s [u8]) -> Option<&'s str> {
    let mut value = unwrap(value);
    if value.kind() == "call_expression" {
        let function = value.child_by_field_name("function")?;
        let method = function.child_by_field_name("property").map(|p| text(p, src));
        if !matches!(method, Some("routes" | "middleware")) {
            return None;
        }
        value = function.child_by_field_name("object")?;
    }
    matches!(value.kind(), "identifier" | "shorthand_property_identifier").then(|| text(value, src))
}

impl<'s, 't> Places<'s, 't> {
    pub(super) fn of(root: Node<'t>, src: &'s [u8]) -> Places<'s, 't> {
        let mut places = Places {
            src,
            all: Vec::new(),
            open: Vec::new(),
            path: Vec::new(),
            exported: HashMap::new(),
            shared: HashSet::new(),
            plugins: HashSet::new(),
            loops: HashMap::new(),
            calls: Vec::new(),
            held: Vec::new(),
            defaults: Vec::new(),
            added: Vec::new(),
            sometimes: HashSet::new(),
            awaited: HashSet::new(),
            pieces: HashMap::new(),
            methods: HashMap::new(),
            aliases: HashMap::new(),
        };
        places.begin(root, "", false);
        let mut cursor = root.walk();
        'walk: loop {
            let node = cursor.node();
            if places.enter(node) && cursor.goto_first_child() {
                places.path.push(node);
                continue;
            }
            loop {
                if cursor.goto_next_sibling() {
                    continue 'walk;
                }
                if !cursor.goto_parent() {
                    break 'walk;
                }
                places.path.pop();
            }
        }
        places
    }

    /// Notes what a node binds, opens or calls. False for one that has no code in it.
    fn enter(&mut self, node: Node<'t>) -> bool {
        while self.open.len() > 1 && self.all[self.here()].node.end_byte() <= node.start_byte() {
            self.open.pop();
        }
        // The word `class` is of the same kind as a class without a name.
        if !node.is_named() {
            return false;
        }
        match node.kind() {
            "comment"
            | "string"
            | "regex"
            | "import_statement"
            | "interface_declaration"
            | "type_annotation"
            | "type_arguments"
            | "type_parameters" => return false,
            "type_alias_declaration" => {
                let name = node.child_by_field_name("name").map(|n| text(n, self.src));
                self.aliases.extend(name.zip(node.child_by_field_name("value")));
                return false;
            }
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration" => {
                let name = node.child_by_field_name("name").map_or("", |n| text(n, self.src));
                self.bind(self.here(), name, Bound::Definition(node));
                self.begin(node, name, node.kind().contains("class"));
            }
            "arrow_function" | "function_expression" | "generator_function" | "method_definition" | "class" => {
                let name = self.name_of(node);
                if node.kind() == "method_definition" && self.all[self.here()].is_class {
                    self.methods.entry((self.here(), name)).or_insert(node);
                }
                self.begin(node, name, is_class_value(node));
            }
            "enum_declaration" => {
                let name = node.child_by_field_name("name").map_or("", |n| text(n, self.src));
                if self
                    .path
                    .last()
                    .is_some_and(|around| around.kind() == "export_statement")
                {
                    self.shared.insert(name.to_string());
                }
                self.bind_to(self.here(), name, Some(node));
            }
            "variable_declarator" => self.declarator(node),
            "assignment_expression" => self.assignment(node),
            "augmented_assignment_expression" => {
                let is_sum = node.child_by_field_name("operator").is_some_and(|o| o.kind() == "+=");
                let name = node.child_by_field_name("left").and_then(|left| dotted(left, self.src));
                if let Some((name, value)) = name.zip(node.child_by_field_name("right")).filter(|_| is_sum) {
                    self.note_when(value);
                    self.added.push(((self.place_from(&name, self.here()), name), value));
                }
            }
            "public_field_definition" | "field_definition" => self.field(node),
            "for_in_statement" => {
                let Some(left) = node.child_by_field_name("left") else {
                    return true;
                };
                for name in names_in(left, self.src) {
                    self.bind(self.here(), name, Bound::Unknown);
                }
                let of = node.child_by_field_name("operator").map(|o| text(o, self.src));
                if let Some(list) = node.child_by_field_name("right").filter(|_| of == Some("of")) {
                    self.goes_over(self.here(), left, list);
                }
            }
            "export_statement" => self.export(node),
            "call_expression" | "new_expression" => {
                if self
                    .path
                    .last()
                    .is_some_and(|around| around.kind() == "await_expression")
                {
                    self.awaited.insert(node.id());
                }
                self.calls.push(node);
            }
            _ => {}
        }
        true
    }

    /// Notes a value that a name is given only in some cases: `if (page) url += "?page=" + page`.
    fn note_when(&mut self, value: Node) {
        let mut around = self.path.iter().rev().take_while(|at| !opens_a_place(at.kind()));
        if around.any(|at| SOMETIMES.contains(&at.kind())) {
            self.sometimes.insert(value.id());
        }
    }

    /// The innermost place around the walk.
    fn here(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    fn begin(&mut self, node: Node<'t>, name: &'s str, is_class: bool) {
        let mut place = Place {
            node,
            around: self.here(),
            is_class,
            name,
            parameters: HashSet::new(),
            first: None,
            names: HashMap::new(),
            types: HashMap::new(),
        };
        let mut fields = Vec::new();
        let given = if is_class { Vec::new() } else { parameters(node) };
        for (i, parameter) in given.into_iter().enumerate() {
            let names = names_in(parameter, self.src);
            let plain = parameter.child_by_field_name("pattern").unwrap_or(parameter).kind() == "identifier";
            let declared = type_at(parameter, self.src);
            if let ([name], true) = (names.as_slice(), plain) {
                if i == 0 {
                    place.first = Some(name);
                }
                let of_plugin = (i == 0 && self.plugins.contains(&node.id())).then_some(("FastifyInstance", None));
                if let Some(declared) = declared.or(of_plugin) {
                    place.types.insert(name.to_string(), declared);
                }
                // `constructor(private readonly app: Express)` makes a field too.
                let mut c = parameter.walk();
                let mut parts = parameter.children(&mut c);
                if parts.any(|n| matches!(n.kind(), "accessibility_modifier" | "readonly")) {
                    fields.push((*name, declared));
                }
            }
            if let ([name], Some(default)) = (names.as_slice(), default_of(parameter)) {
                self.defaults.push(((self.all.len(), name.to_string()), default));
            }
            for name in names {
                place.parameters.insert(name);
                place.names.insert(name.to_string(), Bound::Unknown);
            }
        }
        let class = self.class_around(place.around);
        self.all.push(place);
        self.open.push(self.all.len() - 1);
        if let Some(list) = list_of(node, &self.path, self.src) {
            if let Some(element) = parameters(node).first() {
                let pattern = element.child_by_field_name("pattern").unwrap_or(*element);
                self.goes_over(self.here(), pattern, list);
            }
        }
        for (name, declared) in fields {
            let field = format!("this.{name}");
            self.bind(class, &field, Bound::Unknown);
            self.all[class].parameters.insert(name);
            self.all[class].types.extend(declared.map(|declared| (field, declared)));
        }
    }

    /// Notes the names in `pattern` as those of each element of `list`.
    fn goes_over(&mut self, place: usize, pattern: Node<'t>, list: Node<'t>) {
        let mut c = pattern.walk();
        let of_member = |part: Node<'t>| match part.kind() {
            "shorthand_property_identifier_pattern" => Some((part, Some(part))),
            "pair_pattern" => Some((part.child_by_field_name("value")?, part.child_by_field_name("key"))),
            _ => None,
        };
        let names: Vec<(Node, Option<Node>)> = match pattern.kind() {
            "identifier" => vec![(pattern, None)],
            "object_pattern" => pattern.named_children(&mut c).filter_map(of_member).collect(),
            _ => Vec::new(),
        };
        for (name, member) in names {
            let member = member.map(|member| text(member, self.src));
            let known = self.loops.entry((place, text(name, self.src).to_string()));
            known
                .and_modify(|each| *each = None)
                .or_insert(Some(Each { list, member }));
        }
    }

    /// Binds a name to what it is given.
    fn bind_to(&mut self, place: usize, name: &str, value: Option<Node<'t>>) {
        let bound = match value {
            None => Bound::Nothing,
            Some(value) if is_function_value(value) || is_class_value(value) => Bound::Definition(value),
            Some(value) => Bound::Value(value),
        };
        self.bind(place, name, bound);
        if let Some(value) = value {
            self.note_when(value);
            self.held.push(((place, name.to_string()), value));
        }
    }

    fn bind(&mut self, place: usize, name: &str, bound: Bound<'t>) {
        if name.is_empty() {
            return;
        }
        let known = self.all[place].names.entry(name.to_string());
        let known = known.or_insert(Bound::Nothing);
        *known = match (*known, bound) {
            (known, Bound::Nothing) => known,
            (Bound::Nothing, bound) => bound,
            _ => Bound::Unknown,
        };
    }

    /// `const app = express()`, `const { app, db } = context`.
    fn declarator(&mut self, node: Node<'t>) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let value = node.child_by_field_name("value").map(unwrap);
        if value.is_some_and(|v| loaded_module(v, self.src).is_some()) {
            // An import, whose names are known as such.
            return;
        }
        let here = self.here();
        if name.kind() != "identifier" {
            return self.take_apart(here, name, value);
        }
        let name = text(name, self.src);
        if here == 0 && self.path.iter().any(|around| around.kind() == "export_statement") {
            self.shared.insert(name.to_string());
        }
        if let Some(declared) = type_at(node, self.src) {
            self.all[here].types.insert(name.to_string(), declared);
            if declared.0.starts_with("FastifyPlugin") {
                self.plugins.extend(value.map(|v| v.id()));
            }
        }
        self.bind_to(here, name, value.map(assigned));
    }

    /// `const { app, db } = context`
    fn take_apart(&mut self, place: usize, pattern: Node<'t>, object: Option<Node<'t>>) {
        let names = names_in(pattern, self.src);
        let object = object.filter(|_| names.len() <= MOST_PIECES);
        for name in names {
            self.bind(place, name, Bound::Unknown);
            let piece = object.and_then(|object| {
                let (member, or) = part_of(pattern, name, self.src, MOST_INSIDE)?;
                Some(Piece { object, member, or })
            });
            let known = self.pieces.entry((place, name.to_string()));
            known.and_modify(|known| *known = None).or_insert(piece);
        }
    }

    /// `this.app = express()`, `app = express()`, and what CommonJS exports.
    fn assignment(&mut self, node: Node<'t>) {
        let (Some(left), Some(value)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return;
        };
        if let Some(target) = exports_target(left, self.src).filter(|_| self.here() == 0) {
            let name = match &target {
                ExportsTarget::Named(name) => name.as_str(),
                ExportsTarget::Whole => "default",
            };
            // `const app = module.exports = express()`
            let around = self.path.last().filter(|a| a.kind() == "variable_declarator");
            if let Some(variable) = around.and_then(|a| a.child_by_field_name("name")) {
                self.export_name(text(variable, self.src), name);
            }
            self.export_as(value, name);
            self.shared.insert(name.to_string());
            self.held.push(((0, name.to_string()), assigned(unwrap(value))));
            if target == ExportsTarget::Whole {
                self.exported_members(unwrap(value));
            }
            return;
        }
        let Some(name) = dotted(left, self.src) else { return };
        let place = self.place_from(&name, self.here());
        let value = unwrap(value);
        self.bind_to(place, &name, Some(assigned(value)));
        // `constructor(app) { this.app = app }`
        let maker = &self.all[self.here()];
        let is_kept = maker.name == "constructor" && maker.parameters.contains(text(value, self.src));
        if let Some(field) = left
            .child_by_field_name("property")
            .filter(|_| is_kept && name.starts_with("this."))
        {
            self.all[place].parameters.insert(text(field, self.src));
        }
    }

    /// `private app = express()`: the methods of the class know it as `this.app`.
    fn field(&mut self, node: Node<'t>) {
        let name = node.child_by_field_name("name");
        let Some(name) = name.or_else(|| node.child_by_field_name("property")) else {
            return;
        };
        let name = format!("this.{}", text(name, self.src));
        let here = self.here();
        if let Some(declared) = type_at(node, self.src) {
            self.all[here].types.insert(name.clone(), declared);
        }
        self.bind_to(here, &name, node.child_by_field_name("value").map(unwrap));
    }

    /// `export default router`, `export { router as orders }`, `export = router`.
    fn export(&mut self, node: Node<'t>) {
        if node.child_by_field_name("source").is_some() || self.here() != 0 {
            return;
        }
        if let Some(value) = node.child_by_field_name("value") {
            self.shared.insert("default".to_string());
            self.held.push(((0, "default".to_string()), unwrap(value)));
            return self.export_as(value, "default");
        }
        let mut c = node.walk();
        let parts: Vec<Node> = node.named_children(&mut c).collect();
        for part in parts {
            match part.kind() {
                "identifier" => self.export_as(part, "default"),
                "export_clause" => {
                    let mut c = part.walk();
                    for specifier in part.named_children(&mut c) {
                        let name = specifier.child_by_field_name("name").map(|n| text(n, self.src));
                        let alias = specifier.child_by_field_name("alias").map(|n| text(n, self.src));
                        if let Some(name) = name {
                            self.export_name(name, alias.unwrap_or(name));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn export_as(&mut self, value: Node<'t>, name: &str) {
        if let Some(local) = exported_name(value, self.src) {
            self.export_name(local, name);
        }
    }

    fn export_name(&mut self, local: &str, name: &str) {
        self.shared.insert(local.to_string());
        if local != name {
            self.exported
                .entry(local.to_string())
                .or_default()
                .insert(name.to_string());
        }
    }

    /// `module.exports = { router, users: usersRouter, ORDERS: "/orders", client() { ... } }`:
    /// other files take each of them by its name.
    fn exported_members(&mut self, object: Node<'t>) {
        if object.kind() != "object" {
            return;
        }
        let mut c = object.walk();
        let members: Vec<Node> = object.named_children(&mut c).collect();
        for member in members {
            let (key, value) = match member.kind() {
                "shorthand_property_identifier" => {
                    self.export_as(member, text(member, self.src));
                    continue;
                }
                "method_definition" => ("name", Some(member)),
                _ => ("key", member.child_by_field_name("value")),
            };
            let name = member_name(member.child_by_field_name(key), self.src);
            let Some((name, value)) = name.zip(value) else { continue };
            self.export_as(value, &name);
            // In the file itself the name is that of the variable, when there is one.
            let is_named = exported_name(value, self.src).is_some() || self.all[0].names.contains_key(&name);
            if !is_named {
                self.shared.insert(name.clone());
                self.held.push(((0, name), unwrap(value)));
            }
        }
    }

    /// What other code calls a function or a class that is a value.
    fn name_of(&self, node: Node<'t>) -> &'s str {
        let own = || node.child_by_field_name("name").map_or("", |n| text(n, self.src));
        if node.kind() == "method_definition" {
            return own();
        }
        let is_wrapper = |a: &&Node| a.kind().ends_with("_expression") && unwrap(**a).id() == node.id();
        let Some(around) = self.path.iter().rev().find(|a| !is_wrapper(a)) else {
            return "";
        };
        let named = |field: &str| around.child_by_field_name(field).map_or("", |n| text(n, self.src));
        let or_default = || Some(own()).filter(|own| !own.is_empty()).unwrap_or("default");
        match around.kind() {
            "variable_declarator" => named("name"),
            "public_field_definition" => named("name"),
            "field_definition" => named("property"),
            "pair" => named("key"),
            "export_statement" => or_default(),
            "assignment_expression" => {
                let left = around.child_by_field_name("left");
                match left.and_then(|left| exports_target(left, self.src)) {
                    Some(ExportsTarget::Named(_)) => {
                        let property = left.and_then(|left| left.child_by_field_name("property"));
                        property.map_or("", |p| text(p, self.src))
                    }
                    Some(ExportsTarget::Whole) => or_default(),
                    None => "",
                }
            }
            _ => "",
        }
    }

    /// The class that a place is in, or the file.
    fn class_around(&self, place: usize) -> usize {
        let mut at = place;
        while at != 0 && !self.all[at].is_class {
            at = self.all[at].around;
        }
        at
    }

    /// The place that has a name for code in `place`.
    fn place_from(&self, name: &str, place: usize) -> usize {
        let first = name.split('.').next().unwrap_or(name);
        if first == "this" {
            return self.class_around(place);
        }
        let mut at = place;
        while at != 0 && !self.all[at].names.contains_key(first) {
            at = self.all[at].around;
        }
        at
    }

    /// The innermost place around a node.
    pub(super) fn around(&self, node: Node) -> usize {
        let start = node.start_byte();
        let before = self.all.partition_point(|p| p.node.start_byte() <= start);
        let mut at = before.saturating_sub(1);
        while at != 0 && self.all[at].node.end_byte() <= start {
            at = self.all[at].around;
        }
        at
    }

    /// `name` where `node` stands, with the place that has it.
    pub(super) fn at(&self, name: &str, node: Node) -> Name {
        (self.place_from(name, self.around(node)), name.to_string())
    }

    /// Whether a name is given this only in some cases, or more than once.
    pub(super) fn is_sometimes(&self, value: Node) -> bool {
        self.sometimes.contains(&value.id())
    }

    pub(super) fn is_awaited(&self, call: Node) -> bool {
        self.awaited.contains(&call.id())
    }

    /// The function or the class that is a place; the whole file for the first.
    pub(super) fn node_of(&self, place: usize) -> Node<'t> {
        self.all[place].node
    }

    /// The functions that have a name.
    pub(super) fn functions(&self) -> Vec<Node<'t>> {
        let named = self.all.iter().skip(1).filter(|p| !p.is_class && !p.name.is_empty());
        named.map(|place| place.node).collect()
    }

    /// The first function with a name from this one on, 0 for the file.
    pub(super) fn with_a_name(&self, place: usize) -> usize {
        let mut at = place;
        while at != 0 && (self.all[at].is_class || self.all[at].name.is_empty()) {
            at = self.all[at].around;
        }
        at
    }

    /// The place around one, 0 for that of the file.
    pub(super) fn outside(&self, place: usize) -> usize {
        self.all[place].around
    }

    /// The method `this.name` for code in `place`.
    pub(super) fn method(&self, name: &str, place: usize) -> Option<Node<'t>> {
        self.methods.get(&(self.class_around(place), name)).copied()
    }

    /// Whether something is given to the name in the place that has it.
    pub(super) fn holds(&self, (place, name): &Name) -> bool {
        self.all[*place].names.contains_key(name)
    }

    /// The class around a place, when there is one.
    pub(super) fn class_of(&self, place: usize) -> Option<Node<'t>> {
        let class = self.class_around(place);
        (class != 0).then(|| self.all[class].node)
    }

    /// What a function calls the argument with this number, "" when it takes it apart.
    pub(super) fn argument(&self, place: usize, at: usize) -> &'s str {
        let argument = parameters(self.all[place].node).into_iter().nth(at);
        let names = argument.map(|argument| names_in(argument, self.src));
        match names.as_deref() {
            Some([only]) => only,
            _ => "",
        }
    }

    /// Which argument a name stands for in the function that is given it.
    pub(super) fn taken(&self, (place, name): &Name) -> Option<Taken<'t>> {
        if self.all[*place].parameters.len() > MOST_PIECES {
            return None;
        }
        let (first, rest) = name.split_once('.').unwrap_or((name, ""));
        let given = parameters(self.all[*place].node);
        given.into_iter().enumerate().find_map(|(at, parameter)| {
            let (member, or) = part_of(parameter, first, self.src, MOST_INSIDE)?;
            let is_whole = rest.is_empty();
            let member = match (member.as_str(), is_whole) {
                (_, true) => member,
                ("" | REST, _) => rest.to_string(),
                _ => format!("{member}.{rest}"),
            };
            Some(Taken {
                at,
                member,
                or: or.filter(|_| is_whole),
            })
        })
    }

    /// The plain name that a plugin has for what it registers on.
    pub(super) fn first_parameter(&self, function: Node) -> Option<Name> {
        let place = self.around(function);
        let is_it = self.all[place].node.id() == function.id();
        let first = self.all[place].first.filter(|_| is_it)?;
        Some((place, first.to_string()))
    }

    /// What a name is given, when that is one thing.
    pub(super) fn value(&self, (place, name): &Name) -> Option<Node<'t>> {
        match self.all[*place].names.get(name)? {
            Bound::Value(node) => Some(*node),
            _ => None,
        }
    }

    /// What a name is taken out of, when it is given nothing else.
    pub(super) fn piece(&self, name: &Name) -> Option<Piece<'t>> {
        self.pieces.get(name).cloned().flatten()
    }

    /// What a name of a loop is there for each time.
    pub(super) fn each(&self, name: &Name) -> Option<Each<'s, 't>> {
        self.loops.get(name).copied().flatten()
    }

    pub(super) fn has_loops(&self) -> bool {
        !self.loops.is_empty()
    }

    /// Takes a function of the file for one without a name.
    pub(super) fn forget(&mut self, function: &str) {
        let of_file = self.all.iter_mut().filter(|p| p.around == 0 && p.name == function);
        of_file.for_each(|place| place.name = "");
    }

    pub(super) fn type_of(&self, (place, name): &Name) -> Option<&'s str> {
        self.all[*place].types.get(name).map(|(last, _)| *last)
    }

    /// The type that a name is declared with, where it is written.
    pub(super) fn declared(&self, (place, name): &Name) -> Option<Node<'t>> {
        self.all[*place].types.get(name).and_then(|(_, declared)| *declared)
    }

    /// The type that the file gives a name.
    pub(super) fn alias(&self, name: &str) -> Option<Node<'t>> {
        self.aliases.get(name).copied()
    }

    /// The function or the class of the file that a name stands for.
    pub(super) fn definition(&self, (place, name): &Name) -> Option<Node<'t>> {
        match self.all[*place].names.get(name)? {
            Bound::Definition(node) => Some(*node),
            _ => None,
        }
    }

    pub(super) fn is_definition(&self, name: &Name) -> bool {
        self.definition(name).is_some()
    }

    /// The names that the file has for other files, but for a second one of the same
    /// variable (see [`Places::written`]).
    pub(super) fn names_of_file(&self) -> BTreeSet<&str> {
        let names = &self.all[0].names;
        let is_second = |value: Node| exported_name(value, self.src).is_some_and(|local| names.contains_key(local));
        let exported = self
            .held
            .iter()
            .filter(|((place, _), value)| *place == 0 && !is_second(*value));
        let exported = exported.map(|((_, name), _)| name.as_str());
        let types = self.aliases.keys().copied();
        names.keys().map(String::as_str).chain(exported).chain(types).collect()
    }

    /// Whether other files can import a name of the file.
    pub(super) fn is_shared(&self, name: &str) -> bool {
        self.shared.contains(name)
    }

    /// Whether the file itself gives the name a meaning, so that no import does.
    pub(super) fn is_bound(&self, (place, name): &Name) -> bool {
        let first = name.split('.').next().unwrap_or(name);
        first == "this" || self.all[*place].names.contains_key(first)
    }

    /// A router as the key of a fact tells it ([`argus_core::fact::API_ROUTER`]).
    pub(super) fn written(&self, (place, name): &Name) -> String {
        let nameless = "()".to_string();
        if *place == 0 {
            if name.starts_with('(') {
                return nameless;
            }
            let mut names = vec![name.as_str()];
            names.extend(self.exported.get(name).into_iter().flatten().map(String::as_str));
            return names.join(",");
        }
        let at = &self.all[*place];
        // What makes an object is called by the name of the class.
        let is_maker = self.made_by(*place).is_some();
        let called = if is_maker { self.all[at.around].name } else { at.name };
        let member = name.strip_prefix("this.").unwrap_or(name);
        match (self.is_parameter(&(*place, name.clone())), at.is_class) {
            (true, _) | (_, true) if called.is_empty() => return nameless,
            (true, _) => return format!("{called}({member})"),
            (false, true) => return format!("{called}().{member}"),
            (false, false) => {}
        }
        // The function that gives what is made in it, or in a callback in it.
        let mut around = *place;
        while around != 0 {
            let at = &self.all[around];
            if !at.is_class && !at.name.is_empty() {
                return format!("{}()", at.name);
            }
            around = at.around;
        }
        nameless
    }

    /// The name that a function has for what it is given. A field that the constructor makes
    /// of an argument has that of the argument: `constructor(private url: string) {}`.
    pub(super) fn parameter(&self, at: &Name) -> Option<Name> {
        let Some(field) = at.1.strip_prefix("this.") else {
            return self.is_parameter(at).then(|| at.clone());
        };
        let is_made = matches!(self.all[at.0].names.get(&at.1), Some(Bound::Unknown)) && self.is_parameter(at);
        let constructor = self.methods.get(&(at.0, "constructor")).filter(|_| is_made)?;
        let of_constructor = (self.around(*constructor), field.to_string());
        self.is_parameter(&of_constructor).then_some(of_constructor)
    }

    /// The class that is made by the function of a place, when that is a constructor.
    pub(super) fn made_by(&self, place: usize) -> Option<Node<'t>> {
        let at = &self.all[place];
        (at.name == "constructor" && self.all[at.around].is_class).then(|| self.all[at.around].node)
    }

    /// Whether a function is given what has this name, or a class when it is made.
    pub(super) fn is_parameter(&self, (place, name): &Name) -> bool {
        let at = &self.all[*place];
        let name = name.strip_prefix("this.").filter(|_| at.is_class).unwrap_or(name);
        at.parameters.contains(name.split('.').next().unwrap_or(name))
    }
}
