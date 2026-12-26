//! C#: parameters, locals, patterns and loops in their scopes, and the fields,
//! properties and primary constructor parameters that a whole class sees.
//!
//! A name that is in no scope here is a class, a namespace, or a member that a
//! base class or the other half of a partial class declares. Nothing is said of it.

use super::{child_of_kind, children, is_too_long, line_of, operands, Found, Scopes, Source, Type, MAX_DEPTH};
use argus_core::fact;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Types of the class library that are one value, beside the keywords for them.
const VALUES: &[&str] = &[
    "Boolean",
    "Byte",
    "SByte",
    "Int16",
    "UInt16",
    "Int32",
    "UInt32",
    "Int64",
    "UInt64",
    "Int128",
    "UInt128",
    "Half",
    "Single",
    "Double",
    "Decimal",
    "Char",
    "String",
    "Object",
    "BigInteger",
    "Guid",
    "DateTime",
    "DateTimeOffset",
    "DateOnly",
    "TimeOnly",
    "TimeSpan",
    "dynamic",
    "nint",
    "nuint",
];

/// Types that hold many of their one type argument, and that a loop goes over.
const LISTS: &[&str] = &[
    "IEnumerable",
    "IAsyncEnumerable",
    "ICollection",
    "IList",
    "ISet",
    "IReadOnlyCollection",
    "IReadOnlyList",
    "IReadOnlySet",
    "IQueryable",
    "IOrderedQueryable",
    "IOrderedEnumerable",
    "List",
    "HashSet",
    "SortedSet",
    "LinkedList",
    "Queue",
    "Stack",
    "Collection",
    "ReadOnlyCollection",
    "ObservableCollection",
    "ConcurrentBag",
    "ConcurrentQueue",
    "ConcurrentStack",
    "ImmutableArray",
    "ImmutableList",
    "ImmutableHashSet",
    "Span",
    "ReadOnlySpan",
    "DbSet",
];

/// Lists by key.
const DICTIONARIES: &[&str] = &[
    "IDictionary",
    "IReadOnlyDictionary",
    "Dictionary",
    "ConcurrentDictionary",
    "SortedDictionary",
    "ImmutableDictionary",
    "KeyValuePair",
    "Tuple",
    "ValueTuple",
];

const TASKS: &[&str] = &["Task", "ValueTask"];

/// What a handler answers with, when nothing says of what type. Only the
/// framework calls handlers.
const ANSWERS: &[&str] = &["ActionResult", "IActionResult", "IResult", "Results"];

pub(super) fn is_of_language(name: &str) -> bool {
    name == "CancellationToken"
        || [VALUES, LISTS, DICTIONARIES, TASKS, ANSWERS]
            .iter()
            .any(|names| names.contains(&name))
}

/// Queries that give one of the things they are asked of, also with `Async` behind.
const ONE_OF: &[&str] = &[
    "First",
    "FirstOrDefault",
    "Single",
    "SingleOrDefault",
    "Last",
    "LastOrDefault",
    "ElementAt",
    "Find",
];

/// Queries that give some or all of the things they are asked of.
const SOME_OF: &[&str] = &[
    "Where",
    "OrderBy",
    "OrderByDescending",
    "ThenBy",
    "ThenByDescending",
    "Skip",
    "Take",
    "Distinct",
    "Reverse",
    "Include",
    "ThenInclude",
    "AsNoTracking",
    "AsQueryable",
    "AsEnumerable",
    "AsAsyncEnumerable",
    "ToList",
    "ToArray",
    "ToHashSet",
];

/// Methods of libraries that give what their type argument says.
const GIVE_THE_ARGUMENT: &[&str] = &[
    "GetService",
    "GetRequiredService",
    "GetKeyedService",
    "GetRequiredKeyedService",
    "CreateInstance",
    "Deserialize",
    "DeserializeAsync",
    "DeserializeObject",
    "GetFromJsonAsync",
    "ReadFromJsonAsync",
];

/// Steps that are followed in one expression: `a.Where(..).OrderBy(..).First()`.
const LONGEST: usize = 24;

struct Walk<'a> {
    src: Source<'a>,
    scopes: Scopes<'a>,
    /// Which scope is that of the class around the place.
    of_class: usize,
    /// What a class inside that one sees of it.
    statics: HashMap<&'a str, Type>,
    /// The type parameters around the place, with the one type they are bound to.
    parameters: Vec<HashMap<&'a str, Type>>,
    /// `using Orders = Shop.Data.OrderStore;`
    aliases: HashMap<&'a str, Type>,
    /// The name of the class around the place.
    class: &'a str,
    /// Methods of the file that give a task. A value that nobody waited for is one.
    tasks: HashSet<&'a str>,
    found: Found<'a>,
    depth: usize,
}

pub(super) fn read<'a>(src: Source<'a>, root: Node<'a>) -> Found<'a> {
    let mut walk = Walk {
        src,
        scopes: Scopes::default(),
        of_class: 0,
        statics: HashMap::new(),
        parameters: Vec::new(),
        aliases: HashMap::new(),
        class: "",
        tasks: HashSet::new(),
        found: Found::default(),
        depth: 0,
    };
    walk.scopes.frames.push(HashMap::new());
    walk.read_aliases(root);
    walk.children(root);
    walk.found
}

/// `T` of `Task<T>` and `ValueTask<T>` is there when the task is done.
fn is_task(ty: &Type) -> bool {
    TASKS.contains(&ty.name.as_str())
}

/// The name of a method without the `Async` that says it gives a task.
fn plain_name(name: &str) -> &str {
    name.strip_suffix("Async").unwrap_or(name)
}

impl<'a> Walk<'a> {
    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    fn read_aliases(&mut self, root: Node<'a>) {
        for node in children(root) {
            if node.kind() != "using_directive" {
                continue;
            }
            let name = node.child_by_field_name("name");
            let of = name.and_then(|name| children(node).into_iter().find(|n| *n != name));
            if let (Some(name), Some(of)) = (name, of) {
                let of = self.written(of);
                self.aliases.insert(self.src.text(name), of);
            }
        }
    }

    /// The type in a field of a node.
    fn type_in(&self, node: Node<'a>, field: &str) -> Type {
        let ty = node.child_by_field_name(field);
        ty.map_or_else(Type::default, |ty| self.written(ty))
    }

    fn written(&self, node: Node<'a>) -> Type {
        match node.kind() {
            _ if is_too_long(node) => Type::default(),
            "nullable_type" | "ref_type" | "scoped_type" => self.type_in(node, "type"),
            "array_type" => Type::many(self.type_in(node, "type")),
            "identifier" => {
                let name = self.src.text(node);
                let parameter = self.parameters.iter().rev().find_map(|p| p.get(name));
                match parameter.or_else(|| self.aliases.get(name)) {
                    Some(known) => known.clone(),
                    None => self.last_name(node),
                }
            }
            "generic_name" => self.last_name(node),
            "qualified_name" => {
                let (Some(before), Some(last)) =
                    (node.child_by_field_name("qualifier"), node.child_by_field_name("name"))
                else {
                    return Type::default();
                };
                self.behind(self.path(before), self.last_name(last))
            }
            "alias_qualified_name" => {
                let alias = node.child_by_field_name("alias").map_or("", |a| self.src.text(a));
                let last = node.child_by_field_name("name");
                let last = last.map_or_else(Type::default, |n| self.last_name(n));
                self.behind(self.alias(alias), last)
            }
            _ => Type::default(),
        }
    }

    /// A type with its namespace or the class around it in front.
    fn behind(&self, before: String, mut last: Type) -> Type {
        if !last.name.is_empty() && !before.is_empty() {
            last.name = format!("{before}.{}", last.name);
        }
        last
    }

    /// `global` in front of `::` is no name.
    fn alias(&self, name: &str) -> String {
        match self.aliases.get(name) {
            Some(of) => of.name.clone(),
            None if name == "global" => String::new(),
            None => name.to_string(),
        }
    }

    /// The names of a namespace or a class, without type arguments.
    fn path(&self, node: Node<'a>) -> String {
        match node.kind() {
            "identifier" => self.alias(self.src.text(node)),
            "generic_name" => child_of_kind(node, "identifier").map_or_else(String::new, |n| self.src.text(n).into()),
            "qualified_name" | "alias_qualified_name" => {
                let before = node.child_by_field_name("qualifier");
                let before = before.or_else(|| node.child_by_field_name("alias"));
                let before = before.map_or_else(String::new, |n| self.path(n));
                let last = node
                    .child_by_field_name("name")
                    .map_or_else(String::new, |n| self.path(n));
                if before.is_empty() {
                    last
                } else {
                    format!("{before}.{last}")
                }
            }
            _ => String::new(),
        }
    }

    /// The last name of a type, with what it holds.
    fn last_name(&self, node: Node<'a>) -> Type {
        if self.is_plain(node) {
            return Type::default();
        }
        if node.kind() != "generic_name" {
            return Type::named(self.src.text(node));
        }
        let name = child_of_kind(node, "identifier").map_or("", |n| self.src.text(n));
        let arguments = child_of_kind(node, "type_argument_list").map_or_else(Vec::new, children);
        match arguments[..] {
            [of] if name == "Nullable" => self.written(of),
            [of] if LISTS.contains(&name) || TASKS.contains(&name) => Type {
                name: name.to_string(),
                ..Type::many(self.written(of))
            },
            _ => Type::named(name),
        }
    }

    /// A number, a text, or a collection of those: no symbol of a repository.
    fn is_plain(&self, node: Node<'a>) -> bool {
        match node.kind() {
            "predefined_type" => true,
            "identifier" => VALUES.contains(&self.src.text(node)),
            "nullable_type" | "array_type" => node.child_by_field_name("type").is_some_and(|ty| self.is_plain(ty)),
            "qualified_name" => {
                let before = node.child_by_field_name("qualifier");
                before.is_some_and(|b| self.src.text(b).starts_with("System"))
                    && node.child_by_field_name("name").is_some_and(|ty| self.is_plain(ty))
            }
            "generic_name" => {
                let name = child_of_kind(node, "identifier").map_or("", |n| self.src.text(n));
                let arguments = child_of_kind(node, "type_argument_list").map_or_else(Vec::new, children);
                (LISTS.contains(&name) || DICTIONARIES.contains(&name) || name == "Nullable")
                    && !arguments.is_empty()
                    && arguments.iter().all(|a| self.is_plain(*a))
            }
            _ => false,
        }
    }

    /// The type parameters of a declaration. One that has to be of one type is
    /// used as that type: `where T : Order`.
    fn type_parameters(&self, node: Node<'a>) -> HashMap<&'a str, Type> {
        let list = child_of_kind(node, "type_parameter_list").map_or_else(Vec::new, children);
        let names = list.iter().filter_map(|p| p.child_by_field_name("name"));
        let mut found: HashMap<&str, Type> = names.map(|n| (self.src.text(n), Type::default())).collect();
        if found.is_empty() {
            return found;
        }
        let clauses = children(node)
            .into_iter()
            .filter(|c| c.kind() == "type_parameter_constraints_clause");
        for clause in clauses {
            let name = child_of_kind(clause, "identifier").map_or("", |n| self.src.text(n));
            let bounds = children(clause)
                .into_iter()
                .filter_map(|c| c.child_by_field_name("type"));
            let bounds: Vec<Node> = bounds
                .filter(|b| {
                    !matches!(
                        self.src.text(*b),
                        "notnull" | "unmanaged" | "class" | "struct" | "default"
                    )
                })
                .collect();
            if let ([only], Some(known)) = (&bounds[..], found.get_mut(name)) {
                // Bound to another type parameter, it stays open.
                let is_open = list.iter().any(|p| {
                    let parameter = p.child_by_field_name("name");
                    parameter.is_some_and(|n| self.src.text(n) == self.src.text(*only))
                });
                if !is_open {
                    *known = self.written(*only);
                }
            }
        }
        found
    }

    // -----------------------------------------------------------------------
    // Values
    // -----------------------------------------------------------------------

    /// The type of an expression, as far as the file writes it.
    fn value(&self, node: Node<'a>, steps: usize) -> Type {
        if steps == 0 {
            return Type::default();
        }
        let field = |name: &str| node.child_by_field_name(name);
        let part = |part: Option<Node<'a>>| part.map_or_else(Type::default, |n| self.value(n, steps - 1));
        match node.kind() {
            "identifier" => self.scopes.find(self.src.text(node)).cloned().unwrap_or_default(),
            // `order!`, `(order)`, `order with { ... }`
            "parenthesized_expression" | "postfix_unary_expression" | "with_expression" => {
                part(children(node).first().copied())
            }
            "await_expression" => match children(node).first() {
                Some(waited) => self.awaited(*waited, steps - 1),
                None => Type::default(),
            },
            "object_creation_expression" | "cast_expression" | "array_creation_expression" => {
                self.type_in(node, "type")
            }
            "as_expression" => self.type_in(node, "right"),
            "element_access_expression" => part(field("expression")).one(),
            "conditional_expression" => {
                let (one, other) = (part(field("consequence")), part(field("alternative")));
                if one == other {
                    one
                } else {
                    Type::default()
                }
            }
            "binary_expression" if field("operator").is_some_and(|o| self.src.text(o) == "??") => {
                let one = part(field("left"));
                let right = field("right");
                let stays = right.is_some_and(|r| r.kind() == "throw_expression") || one == part(right);
                if stays {
                    one
                } else {
                    Type::default()
                }
            }
            "invocation_expression" => self.result(node, false, steps - 1),
            "member_access_expression" => {
                let Some(on) = field("expression") else {
                    return Type::default();
                };
                match field("name").map_or("", |n| self.src.text(n)) {
                    "Result" => self.awaited(on, steps - 1),
                    name if self.src.text(on) == "this" => self.member(name),
                    _ => Type::default(),
                }
            }
            _ if self.src.text(node) == "this" => Type::named(self.class),
            _ => Type::default(),
        }
    }

    /// What `this.name` is.
    fn member(&self, name: &str) -> Type {
        let of_class = self.scopes.frames.get(self.of_class);
        of_class.and_then(|f| f.get(name)).cloned().unwrap_or_default()
    }

    /// What waiting for an expression gives.
    fn awaited(&self, node: Node<'a>, steps: usize) -> Type {
        if steps == 0 {
            return Type::default();
        }
        match node.kind() {
            "parenthesized_expression" => match children(node).first() {
                Some(inner) => self.awaited(*inner, steps - 1),
                None => Type::default(),
            },
            "invocation_expression" => self.result(node, true, steps - 1),
            _ => {
                let ty = self.value(node, steps);
                if is_task(&ty) {
                    ty.one()
                } else {
                    Type::default()
                }
            }
        }
    }

    /// What a call gives, or what it gives when it is waited for.
    fn result(&self, call: Node<'a>, awaited: bool, steps: usize) -> Type {
        let Some(function) = call.child_by_field_name("function") else {
            return Type::default();
        };
        let (on, name_node) = match function.kind() {
            "member_access_expression" => (
                function.child_by_field_name("expression"),
                function.child_by_field_name("name"),
            ),
            "identifier" | "generic_name" => (None, Some(function)),
            _ => return Type::default(),
        };
        let Some(name_node) = name_node else {
            return Type::default();
        };
        let name = match name_node.kind() {
            "generic_name" => child_of_kind(name_node, "identifier").map_or("", |n| self.src.text(n)),
            _ => self.src.text(name_node),
        };
        let arguments = child_of_kind(name_node, "type_argument_list").map_or_else(Vec::new, children);
        if let ([of], true) = (&arguments[..], GIVE_THE_ARGUMENT.contains(&name)) {
            return self.written(*of);
        }
        let is_waited_for = match (name, on) {
            ("ConfigureAwait", Some(on)) if awaited => return self.awaited(on, steps),
            ("GetResult", Some(on)) => {
                // `x.GetAwaiter().GetResult()`
                let awaiter = on.child_by_field_name("function");
                let before = awaiter.and_then(|f| f.child_by_field_name("expression"));
                let is_awaiter = awaiter.is_some_and(|f| self.src.text(f).ends_with(".GetAwaiter"));
                return match before.filter(|_| is_awaiter) {
                    Some(before) => self.awaited(before, steps),
                    None => Type::default(),
                };
            }
            _ => awaited,
        };
        // The task itself: what it will give is not there yet.
        let is_open = !is_waited_for && (name.ends_with("Async") || self.tasks.contains(name));
        let Some(on) = on else {
            let is_value = self.scopes.find(name).is_some();
            return if is_value || is_open {
                Type::default()
            } else {
                Type::named(format!("{name}()"))
            };
        };
        let before = self.receiver(on, steps);
        if before.holds.is_some() {
            return match plain_name(name) {
                _ if is_task(&before) || name.ends_with("Async") != is_waited_for => Type::default(),
                one if ONE_OF.contains(&one) => before.one(),
                some if SOME_OF.contains(&some) => Type::many(before.one()),
                _ => Type::default(),
            };
        }
        if is_open {
            return Type::default();
        }
        if self.src.text(on) == "this" {
            return Type::named(format!("{name}()"));
        }
        before.calls(name)
    }

    /// The type that a method is called on: that of a value, or a class. A small
    /// letter starts no class: that is a field of a base class.
    fn receiver(&self, on: Node<'a>, steps: usize) -> Type {
        let is_value = on.kind() != "generic_name" && self.scopes.find(self.src.text(on)).is_some();
        if is_value || !matches!(on.kind(), "identifier" | "generic_name") {
            return self.value(on, steps);
        }
        let class = self.path(on);
        if class.starts_with(char::is_uppercase) && !TASKS.contains(&class.as_str()) {
            Type::named(class)
        } else {
            Type::default()
        }
    }

    // -----------------------------------------------------------------------
    // The walk
    // -----------------------------------------------------------------------

    fn children(&mut self, node: Node<'a>) {
        self.all(children(node));
    }

    fn all(&mut self, nodes: Vec<Node<'a>>) {
        for node in nodes {
            self.visit(node);
        }
    }

    /// Reads what is inside a node with names of its own.
    fn within(&mut self, node: Node<'a>) {
        self.scopes.frames.push(HashMap::new());
        self.children(node);
        self.scopes.frames.pop();
    }

    fn visit(&mut self, node: Node<'a>) {
        if self.depth >= MAX_DEPTH {
            self.found.is_cut = true;
            return;
        }
        self.depth += 1;
        self.enter(node);
        self.depth -= 1;
    }

    fn enter(&mut self, node: Node<'a>) {
        match node.kind() {
            "attribute_list" | "using_directive" | "enum_declaration" | "delegate_declaration" => {}
            "class_declaration" | "record_declaration" | "struct_declaration" | "interface_declaration" => {
                self.class(node)
            }
            "method_declaration"
            | "constructor_declaration"
            | "destructor_declaration"
            | "operator_declaration"
            | "conversion_operator_declaration"
            | "indexer_declaration"
            | "local_function_statement" => self.method(node),
            "property_declaration" | "event_declaration" => self.property(node),
            "lambda_expression" | "anonymous_method_expression" => self.lambda(node),
            // What stands in the head of an `if` is there behind it too, what stands
            // in the head of a loop is not.
            "block"
            | "for_statement"
            | "while_statement"
            | "do_statement"
            | "using_statement"
            | "fixed_statement"
            | "switch_section"
            | "switch_expression_arm"
            | "catch_clause"
            | "query_expression" => self.within(node),
            "foreach_statement" => self.foreach(node),
            "variable_declaration" => self.variables(node),
            "declaration_pattern"
            | "recursive_pattern"
            | "declaration_expression"
            | "var_pattern"
            | "list_pattern"
            | "catch_declaration"
            | "parenthesized_variable_designation"
            | "tuple_pattern" => self.names(node),
            "from_clause" | "let_clause" | "join_clause" => self.query(node),
            "invocation_expression" => self.calls(node),
            "binary_expression" => self.all(operands(node)),
            _ => self.children(node),
        }
    }

    fn lambda(&mut self, node: Node<'a>) {
        self.scopes.frames.push(HashMap::new());
        match node.child_by_field_name("parameters") {
            Some(list) if list.kind() == "parameter_list" => self.bind_parameters(list),
            Some(only) => self.scopes.bind(self.src.text(only), Type::default()),
            None => {}
        }
        self.children(node);
        self.scopes.frames.pop();
    }

    /// The names that a pattern binds. More than one of them are parts of something.
    fn names(&mut self, node: Node<'a>) {
        self.children(node);
        let mut cursor = node.walk();
        let names: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
        let ty = if names.len() == 1 {
            self.type_in(node, "type")
        } else {
            Type::default()
        };
        for name in names.into_iter().filter(|n| n.kind() == "identifier") {
            self.scopes.bind(self.src.text(name), ty.clone());
        }
    }

    /// The calls of a chain (`store.Orders.Find(1).Cancel()`), down to the name
    /// it starts with.
    fn calls(&mut self, node: Node<'a>) {
        let mut lines = Vec::new();
        let mut cur = node;
        loop {
            let next = match cur.kind() {
                "invocation_expression" => {
                    if let Some(arguments) = cur.child_by_field_name("arguments") {
                        self.visit(arguments);
                    }
                    let function = cur.child_by_field_name("function");
                    let Some(function) = function.filter(|f| !matches!(f.kind(), "identifier" | "generic_name")) else {
                        return;
                    };
                    // `store?.Load()` has the name in the part behind the question mark.
                    let last = children(function).last().copied();
                    let name = function.child_by_field_name("name");
                    if let Some(name) = name.or(last.and_then(|l| l.child_by_field_name("name"))) {
                        lines.push(line_of(name));
                    }
                    Some(function)
                }
                "member_access_expression" => cur.child_by_field_name("expression"),
                "conditional_access_expression" => cur.child_by_field_name("condition"),
                "element_access_expression" => {
                    if let Some(subscript) = cur.child_by_field_name("subscript") {
                        self.visit(subscript);
                    }
                    cur.child_by_field_name("expression")
                }
                "postfix_unary_expression" => children(cur).first().copied(),
                "identifier" => {
                    let name = self.src.text(cur);
                    self.found.called_on(name, self.scopes.find(name), &lines);
                    return;
                }
                _ => {
                    self.visit(cur);
                    return;
                }
            };
            match next {
                Some(next) => cur = next,
                None => return,
            }
        }
    }

    // -----------------------------------------------------------------------
    // Classes and their members
    // -----------------------------------------------------------------------

    fn class(&mut self, node: Node<'a>) {
        let symbol = self.src.declared(node);
        self.parameters.push(self.type_parameters(node));
        let members = members(node);
        for member in members.iter().filter(|m| m.kind() == "method_declaration") {
            let gives = member.child_by_field_name("returns").map(|r| self.written(r));
            if let (true, Some(name)) = (gives.is_some_and(|ty| is_task(&ty)), member.child_by_field_name("name")) {
                self.tasks.insert(self.src.text(name));
            }
        }
        let mut statics = HashMap::new();
        let mut own = HashMap::new();
        if let Some(list) = child_of_kind(node, "parameter_list") {
            for (name, ty) in self.parameters_of(list) {
                let text = self.src.text(name);
                // The parameters of a record are its properties.
                if node.kind() == "record_declaration" {
                    self.field(symbol, text, &ty, line_of(name));
                }
                own.insert(text, ty);
            }
        }
        let in_interface = node.kind() == "interface_declaration";
        let is_partial = self.has_modifier(node, "partial");
        for member in &members {
            let (is_fixed, line) = (self.has_modifier(*member, "const"), line_of(*member));
            let is_static = is_fixed || self.has_modifier(*member, "static");
            for (name, ty) in self.declared_by(*member) {
                let is_open = in_interface
                    || ["public", "protected", "internal"]
                        .iter()
                        .any(|m| self.has_modifier(*member, m));
                // Inside its class a field is used by its name alone, so what nobody
                // else sees is asked for only where an object stands before it.
                let is_asked = is_open || is_partial || self.src.asked.contains(name);
                if is_asked && !is_fixed && member.kind() != "event_field_declaration" {
                    self.field(symbol, name, &ty, line);
                }
                if is_static {
                    statics.insert(name, ty.clone());
                }
                own.insert(name, ty);
            }
        }
        // A class inside another one sees no more than the static members of it.
        let hidden = self.scopes.frames.split_off(self.of_class);
        let seen = std::mem::replace(&mut self.statics, statics);
        let class = std::mem::replace(&mut self.class, name_of(&self.src, node));
        self.scopes.frames.extend([seen, own]);
        self.of_class += 1;
        for member in members {
            self.visit(member);
        }
        if let Some(bases) = child_of_kind(node, "base_list") {
            self.visit(bases);
        }
        self.scopes.frames.pop();
        self.statics = self.scopes.frames.pop().unwrap_or_default();
        self.scopes.frames.extend(hidden);
        self.of_class -= 1;
        self.class = class;
        self.parameters.pop();
    }

    fn field(&mut self, class: Option<&'a str>, name: &str, ty: &Type, line: i64) {
        if let Some(class) = class.filter(|_| !ty.name.is_empty()) {
            let fact = self.src.fact(class, fact::FIELD, name, &ty.name, line);
            self.found.facts.push(fact);
        }
    }

    /// The fields and properties that a member of a class declares.
    fn declared_by(&self, member: Node<'a>) -> Vec<(&'a str, Type)> {
        match member.kind() {
            "field_declaration" | "event_field_declaration" => {
                let Some(declaration) = child_of_kind(member, "variable_declaration") else {
                    return Vec::new();
                };
                let ty = self.type_in(declaration, "type");
                let declarators = children(declaration).into_iter();
                let names = declarators.filter_map(|d| d.child_by_field_name("name"));
                names.map(|n| (self.src.text(n), ty.clone())).collect()
            }
            "property_declaration" | "event_declaration" => {
                // `IOrders IShop.Orders => ...` is there for who has an `IShop`.
                let is_hidden = child_of_kind(member, "explicit_interface_specifier").is_some();
                match member.child_by_field_name("name").filter(|_| !is_hidden) {
                    Some(name) => vec![(self.src.text(name), self.type_in(member, "type"))],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn has_modifier(&self, node: Node<'a>, modifier: &str) -> bool {
        let mut cursor = node.walk();
        let found = node
            .named_children(&mut cursor)
            .any(|n| n.kind() == "modifier" && self.src.text(n) == modifier);
        found
    }

    fn method(&mut self, node: Node<'a>) {
        self.parameters.push(self.type_parameters(node));
        let gives = node.child_by_field_name("returns");
        let gives = gives.or_else(|| node.child_by_field_name("type"));
        let is_function = matches!(node.kind(), "method_declaration" | "local_function_statement");
        if let (true, Some(gives), Some(symbol)) = (is_function, gives, self.src.declared(node)) {
            self.gives(symbol, gives);
        }
        self.scopes.frames.push(HashMap::new());
        if let Some(list) = node.child_by_field_name("parameters") {
            self.bind_parameters(list);
        }
        self.children(node);
        self.scopes.frames.pop();
        self.parameters.pop();
    }

    /// Notes what a method gives its caller, who waits for a task at once.
    fn gives(&mut self, symbol: &str, written: Node<'a>) {
        let mut ty = self.written(written);
        let mut around = String::new();
        if is_task(&ty) {
            around = std::mem::take(&mut ty.name);
            ty = ty.one();
        }
        if let Some(of) = self.answer_of(written) {
            around = "ActionResult".to_string();
            ty = of;
        }
        let is_list =
            ty.holds.is_some() || LISTS.contains(&ty.name.as_str()) || DICTIONARIES.contains(&ty.name.as_str());
        let is_said = !ty.name.is_empty() && !is_list && !is_task(&ty) && !ANSWERS.contains(&ty.name.as_str());
        if is_said {
            let fact = self
                .src
                .fact(symbol, fact::RETURNS, &ty.name, &around, line_of(written));
            self.found.facts.push(fact);
        }
    }

    /// `Order` of `ActionResult<Order>`, also in a task.
    fn answer_of(&self, written: Node<'a>) -> Option<Type> {
        let mut node = written;
        for _ in 0..3 {
            if node.kind() != "generic_name" {
                return None;
            }
            let name = self.src.text(child_of_kind(node, "identifier")?);
            let of = *children(child_of_kind(node, "type_argument_list")?).first()?;
            match name {
                "ActionResult" => return Some(self.written(of)),
                name if TASKS.contains(&name) => node = of,
                _ => return None,
            }
        }
        None
    }

    /// The names of parameters and their types.
    fn parameters_of(&self, list: Node<'a>) -> Vec<(Node<'a>, Type)> {
        let parameters = children(list).into_iter().filter(|p| p.kind() == "parameter");
        // `params Order[] orders` has no node of its own: the list has its name.
        let all = parameters.chain([list]);
        all.filter_map(|p| Some((p.child_by_field_name("name")?, self.type_in(p, "type"))))
            .collect()
    }

    fn bind_parameters(&mut self, list: Node<'a>) {
        for (name, ty) in self.parameters_of(list) {
            self.scopes.bind(self.src.text(name), ty);
        }
    }

    fn property(&mut self, node: Node<'a>) {
        let accessors = node.child_by_field_name("accessors").map_or_else(Vec::new, children);
        for accessor in accessors {
            self.scopes.frames.push(HashMap::new());
            let ty = self.type_in(node, "type");
            self.scopes.bind("value", ty);
            self.children(accessor);
            self.scopes.frames.pop();
        }
        if let Some(value) = node.child_by_field_name("value") {
            self.visit(value);
        }
    }

    // -----------------------------------------------------------------------
    // Statements that bind names
    // -----------------------------------------------------------------------

    fn variables(&mut self, node: Node<'a>) {
        let Some(written) = node.child_by_field_name("type") else {
            return;
        };
        let ty = self.written(written);
        for declarator in children(node).into_iter().filter(|n| n.kind() == "variable_declarator") {
            let name = declarator.child_by_field_name("name");
            let parts = child_of_kind(declarator, "tuple_pattern");
            let value = children(declarator).into_iter().rfind(|v| {
                let is_value = !matches!(v.kind(), "bracketed_argument_list" | "tuple_pattern");
                is_value && Some(*v) != name
            });
            if let Some(value) = value {
                self.visit(value);
            }
            if let Some(parts) = parts {
                self.visit(parts);
            }
            if let Some(name) = name {
                let ty = match value {
                    Some(value) if written.kind() == "implicit_type" => self.value(value, LONGEST),
                    _ => ty.clone(),
                };
                self.scopes.bind(self.src.text(name), ty);
            }
        }
    }

    /// The type of what is taken one by one out of `of`.
    fn each(&self, of: Option<Node<'a>>) -> Type {
        let ty = of.map_or_else(Type::default, |n| self.value(n, LONGEST));
        if is_task(&ty) {
            return Type::default();
        }
        ty.one()
    }

    fn foreach(&mut self, node: Node<'a>) {
        let source = node.child_by_field_name("right");
        if let Some(source) = source {
            self.visit(source);
        }
        self.scopes.frames.push(HashMap::new());
        if let Some(left) = node.child_by_field_name("left") {
            let written = node.child_by_field_name("type");
            match (left.kind(), written) {
                ("identifier", Some(ty)) if ty.kind() != "implicit_type" => {
                    let ty = self.written(ty);
                    self.scopes.bind(self.src.text(left), ty);
                }
                ("identifier", _) => {
                    let ty = self.each(source);
                    self.scopes.bind(self.src.text(left), ty);
                }
                _ => self.visit(left),
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            self.visit(body);
        }
        self.scopes.frames.pop();
    }

    /// `from line in order.Lines`, `let total = line.Total()`, `join x in xs on ...`.
    fn query(&mut self, node: Node<'a>) {
        let parts = children(node);
        let written = node.child_by_field_name("type");
        let name = node.child_by_field_name("name");
        let name = name.or_else(|| parts.iter().copied().find(|p| p.kind() == "identifier"));
        let source = parts.iter().copied().find(|p| Some(*p) != name && Some(*p) != written);
        for part in parts.iter().filter(|p| Some(**p) != name) {
            self.visit(*part);
        }
        let ty = match (written, node.kind()) {
            (Some(ty), _) => self.written(ty),
            (None, "let_clause") => source.map_or_else(Type::default, |s| self.value(s, LONGEST)),
            _ => self.each(source),
        };
        if let Some(name) = name {
            self.scopes.bind(self.src.text(name), ty);
        }
    }
}

fn name_of<'a>(src: &Source<'a>, node: Node<'a>) -> &'a str {
    node.child_by_field_name("name").map_or("", |n| src.text(n))
}

/// What is declared in the body of a class, also behind `#if`.
fn members(class: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut open = class.child_by_field_name("body").map_or_else(Vec::new, children);
    open.reverse();
    while let Some(member) = open.pop() {
        if member.kind().starts_with("preproc_") {
            open.extend(children(member).into_iter().rev());
        } else {
            found.push(member);
        }
    }
    found
}
