//! The scopes of Python: a function binds a name for all of its body, a class
//! body only for itself, and a comprehension or a lambda for itself.

mod top;
mod types;
mod uses;

use super::types::{Event, Source};
use super::{children, has_token, Ask, Bindings, Bound, Frame, Given, Imported, Made, Meanings, Part, Scopes, This};
use crate::python::fixtures;
use argus_core::ImportSite;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// `constants` are the names of the variables that have a symbol, by their nodes, and
/// `imports` all of the file. `is_of_tests` when its tests are run by pytest.
pub(crate) fn meanings(
    root: Node,
    src: &[u8],
    asks: &[Ask],
    constants: HashSet<usize>,
    imports: &[ImportSite],
    is_of_tests: bool,
) -> Meanings {
    let mut scopes = Scopes::with_types(src, asks, origin, &types::READER, false);
    scopes.types.is_of_tests = is_of_tests;
    scopes.types.calls_objects = true;
    scopes.types.follow_called(asks);
    scopes.constants = constants;
    scopes.several_imports = several_imports(imports);
    let module = bindings(root, &scopes);
    let once = module.set_once();
    let mut module = module.frame();
    scopes.top = top::read(&mut module, &scopes);
    scopes.within(module, |s| {
        walk_children(root, s);
        types::fields_of_module(root, once, s)
    });
    scopes.finish()
}

/// The names that a file imports in more than one way, with all of the imports.
fn several_imports(imports: &[ImportSite]) -> Imported<'_> {
    let mut found = Imported::new();
    for site in imports
        .iter()
        .filter(|site| !site.alias.contains('.') && site.name != "*")
    {
        let import = as_import(&site.module, &site.name);
        found.entry(site.alias.as_str()).or_default().insert(import);
    }
    found.retain(|_, imports| imports.len() > 1);
    found
}

/// An import as a fact tells it: `from shop.things import load`, `import shop.things`.
fn as_import(module: &str, name: &str) -> String {
    match name {
        "" => format!("import {module}"),
        _ => format!("from {module} import {name}"),
    }
}

/// The variables at the top of a file that are given one value and no other, by the nodes of
/// their names, each with that value. One that is only another name of something
/// (`run = tasks.run`) is none of them.
pub(crate) fn given_once<'t>(root: Node<'t>, src: &[u8]) -> Vec<(Node<'t>, Node<'t>)> {
    let scopes = Scopes::new(src, std::iter::empty(), origin);
    let module = bindings(root, &scopes);
    let once: HashSet<&str> = module.set_once().into_iter().map(|(name, _)| name).collect();
    let mut module = module.frame();
    let top = top::read(&mut module, &scopes);
    let given = module.names.iter().filter_map(|(name, bound)| match bound {
        Bound::Given(given) if once.contains(name) && !top.is_other_name(name) => Some((given.name, given.value)),
        _ => None,
    });
    given.collect()
}

fn walk_children<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    scopes.deeper(|s| {
        for child in children(node) {
            walk(child, s);
        }
    });
}

fn walk_field<'t>(node: Node<'t>, field: &str, scopes: &mut Scopes<'_, 't>) {
    if let Some(part) = node.child_by_field_name(field) {
        scopes.deeper(|s| walk(part, s));
    }
}

fn walk<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    match node.kind() {
        "identifier" => scopes.see(node),
        "function_definition" | "lambda" => function(node, &[], scopes),
        "decorated_definition" => decorated(node, scopes),
        "assignment" => {
            types::field_of_self(node, scopes);
            uses::of_assignment(node, scopes);
            walk_children(node, scopes);
        }
        "return_statement" | "yield" => {
            types::given(node, scopes);
            walk_children(node, scopes);
        }
        "class_definition" => class(node, scopes),
        "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
            comprehension(node, scopes)
        }
        _ => walk_children(node, scopes),
    }
}

fn decorated<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut decorators = children(node);
    let Some(definition) = decorators.pop() else { return };
    for d in &decorators {
        scopes.deeper(|s| walk(*d, s));
    }
    scopes.deeper(|s| match definition.kind() {
        "function_definition" => function(definition, &decorators, s),
        _ => walk(definition, s),
    });
}

fn class<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    uses::of_class(node, scopes);
    walk_field(node, "superclasses", scopes);
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let has_parameters = enter_class(node, body, scopes);
    walk_children(body, scopes);
    scopes.leave();
    if has_parameters {
        scopes.leave();
    }
}

/// Adds the scope of a class, in the one that [`enter_type_parameters`] adds.
fn enter_class<'t>(node: Node<'t>, body: Node<'t>, scopes: &mut Scopes<'_, 't>) -> bool {
    let frame = Frame {
        class: true,
        this: This::Of(node.id()),
        ..bindings(body, scopes).frame().of(node)
    };
    let has_parameters = enter_type_parameters(node, scopes);
    scopes.enter(frame);
    types::class(node, body, scopes);
    has_parameters
}

/// `def` and `lambda`. Defaults and annotations are evaluated outside.
fn function<'t>(node: Node<'t>, decorators: &[Node<'t>], scopes: &mut Scopes<'_, 't>) {
    for field in ["parameters", "return_type"] {
        walk_field(node, field, scopes);
    }
    let method_of = scopes.frames.last().filter(|f| f.class).map(|f| f.this);
    let has_parameters = enter_function(node, decorators, method_of, scopes);
    walk_field(node, "body", scopes);
    scopes.leave();
    types::returns(node, decorators, method_of, scopes);
    if has_parameters {
        scopes.leave();
    }
}

/// Adds the scope of a function, in the one that [`enter_type_parameters`] adds.
fn enter_function<'t>(
    node: Node<'t>,
    decorators: &[Node<'t>],
    method_of: Option<This>,
    scopes: &mut Scopes<'_, 't>,
) -> bool {
    let itself = match method_of {
        Some(This::Of(class)) if !types::is_decorated(decorators, "staticmethod", scopes) => Source::Itself(class),
        _ => Source::Unknown,
    };
    let has_parameters = enter_type_parameters(node, scopes);
    uses::of_function(node, scopes);
    let mut found = inside_function(node, itself, scopes);
    let is_of_tests = scopes.types.is_of_tests;
    for name in fixtures::asked_by(node, decorators, is_of_tests, scopes.src) {
        let from = From::new(Source::Fixture(name));
        let event = from.event(name, Some(Part::Whole));
        found.is_given_by_fixture(scopes.text(name), event);
    }
    replaced_outside(&found, scopes);
    let outside = found.set_outside();
    scopes.types.begins(node.kind() == "function_definition");
    scopes.enter(found.frame().of(node));
    for (name, event) in outside {
        scopes.set_outside(name, event);
    }
    has_parameters
}

/// Adds a scope where the type parameters of a definition are known, and says whether it has
/// any. Without them that is the scope around it, and for a method the body of its class.
fn enter_type_parameters<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) -> bool {
    let frame = type_parameters(node, scopes);
    let has_some = !frame.names.is_empty();
    if has_some {
        scopes.enter(frame);
    }
    has_some
}

/// `def first[T](items: list[T])`: `T` is no class.
fn type_parameters<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>) -> Frame<'s, 't> {
    let mut frame = Frame::default();
    let mut stack: Vec<Node> = node.child_by_field_name("type_parameters").into_iter().collect();
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" => drop(frame.names.insert(scopes.text(n), Bound::Value)),
            _ => stack.extend(children(n)),
        }
    }
    frame
}

/// The targets of a comprehension are its own. What the first `for` goes over is
/// evaluated outside.
fn comprehension<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut found = Found::default();
    let parts = children(node);
    let mut first = None;
    for part in parts.iter().filter(|p| p.kind() == "for_in_clause") {
        let right = part.child_by_field_name("right");
        for (left, each) in types::gone_over(*part, scopes) {
            pattern(left, scopes, None, From::new(each), &mut found);
        }
        first = first.or(right);
    }
    if let Some(first) = first {
        scopes.deeper(|s| walk(first, s));
    }
    scopes.within(found.frame(), |s| {
        s.deeper(|s| {
            for part in parts {
                if part.kind() != "for_in_clause" {
                    walk(part, s);
                    continue;
                }
                for piece in children(part).into_iter().filter(|p| Some(*p) != first) {
                    walk(piece, s);
                }
            }
        })
    });
}

#[derive(Default)]
struct Found<'s, 't> {
    bindings: Bindings<'s, 't>,
    /// Names a `global` or `nonlocal` statement says are bound outside.
    outside: HashSet<&'s str>,
}

impl<'s, 't> Found<'s, 't> {
    fn names(self) -> HashMap<&'s str, Bound<'s, 't>> {
        self.frame().names
    }

    fn frame(self) -> Frame<'s, 't> {
        let outside = self.outside;
        let mut frame = self.bindings.frame();
        frame.names.retain(|name, _| !outside.contains(name));
        frame
    }

    /// The names that are given one value here, and the event that does it:
    /// `service = OrderService()`. Not one that is `None` at first.
    fn set_once(&self) -> Vec<(&'s str, Event<'s, 't>)> {
        let mut times: HashMap<&str, usize> = HashMap::new();
        for (name, _) in &self.bindings.all {
            *times.entry(name).or_default() += 1;
        }
        let kept: HashSet<&str> = self.bindings.keep.iter().copied().collect();
        let is_once = |name: &str, event: &Event| {
            let is_value = matches!(event.source, Source::Value(_) | Source::Written(_));
            is_value && event.part == Some(Part::Whole) && times.get(name) == Some(&1) && !kept.contains(name)
        };
        let events = self.bindings.events.iter();
        events.filter(|(name, event)| is_once(name, event)).copied().collect()
    }

    /// The parameter `name` gets what a fixture gives, when no type is written for it.
    fn is_given_by_fixture(&mut self, name: &str, event: Event<'s, 't>) {
        let of_parameter = |(n, e): &&mut (&str, Event)| *n == name && e.at == event.at;
        if let Some((_, known)) = self.bindings.events.iter_mut().find(of_parameter) {
            if known.source == Source::Unknown {
                *known = event;
            }
        }
    }

    /// Takes out where the names get their types that are bound outside.
    fn set_outside(&mut self) -> Vec<(&'s str, Event<'s, 't>)> {
        if self.outside.is_empty() {
            return Vec::new();
        }
        let events = std::mem::take(&mut self.bindings.events);
        let (outside, own) = events.into_iter().partition(|(name, _)| self.outside.contains(name));
        self.bindings.events = own;
        outside
    }
}

/// Where the names of a target get their types from, and how far that reaches.
#[derive(Clone, Copy)]
struct From<'t> {
    source: Source<'t>,
    reach: Option<(usize, usize)>,
}

impl<'t> From<'t> {
    fn new(source: Source<'t>) -> Self {
        From { source, reach: None }
    }

    /// For a name that stands for this in all of `body`.
    fn in_body(source: Source<'t>, body: Option<Node>) -> Self {
        From {
            source,
            reach: body.map(|b| (b.start_byte(), b.end_byte())),
        }
    }

    fn event<'s>(self, name: Node, part: Option<Part<'s>>) -> Event<'s, 't> {
        Event {
            source: self.source,
            part,
            at: name.start_byte(),
            reach: self.reach,
        }
    }
}

/// What the module or a class body binds.
fn bindings<'s, 't>(body: Node<'t>, scopes: &Scopes<'s, 't>) -> Found<'s, 't> {
    let mut found = Found::default();
    collect(body, scopes, &mut found);
    found
}

/// What a function or a lambda binds: its parameters, and everything in its body.
/// `first` says what its first parameter is, when nothing is written there.
fn inside_function<'s, 't>(node: Node<'t>, first: Source<'t>, scopes: &Scopes<'s, 't>) -> Found<'s, 't> {
    let mut found = Found::default();
    if let Some(list) = node.child_by_field_name("parameters") {
        parameters(list, first, scopes, &mut found);
    }
    if let Some(body) = node.child_by_field_name("body") {
        collect(body, scopes, &mut found);
    }
    found
}

/// `global load` and then `load = other`: the function `load` of the module is
/// not always the one that is called.
fn replaced_outside(found: &Found, scopes: &mut Scopes) {
    for (name, _) in found.bindings.all.iter().filter(|(n, _)| found.outside.contains(n)) {
        let outer = scopes.lookup(name, scopes.frames.len());
        if let Some(node) = outer.and_then(|(_, b)| b.node()) {
            scopes.replaced.insert(node.id());
        }
    }
}

/// Everything `body` binds, staying out of the functions, classes, lambdas and
/// comprehensions in it. Only `:=` binds through a comprehension.
fn collect<'s, 't>(body: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Found<'s, 't>) {
    let mut stack = vec![(body, false)];
    // What a `with` and an `except` bind is added where their body is known.
    let mut entered = HashSet::new();
    while let Some((n, inner)) = stack.pop() {
        let mut inside = inner;
        match n.kind() {
            "named_expression" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let value = n.child_by_field_name("value");
                    let from = From::new(value.map_or(Source::Unknown, Source::Value));
                    pattern(name, scopes, value, from, found);
                }
            }
            "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
                inside = true;
            }
            "lambda" => continue,
            "function_definition" | "class_definition" => {
                let bound = if n.kind() == "class_definition" {
                    Bound::Class(n)
                } else {
                    Bound::Function(n)
                };
                if let Some(name) = n.child_by_field_name("name").filter(|_| !inner) {
                    found.bindings.add(scopes.text(name), bound);
                }
                continue;
            }
            _ if inner => {}
            "assignment" => {
                // `a = b = make()` is an assignment in an assignment.
                let mut value = n.child_by_field_name("right");
                while let Some(v) = value.filter(|v| v.kind() == "assignment") {
                    value = v.child_by_field_name("right");
                }
                // `parse = None` after a failed import: `None` is never what is called.
                let none = value.is_some_and(|v| v.kind() == "none");
                let written = n.child_by_field_name("type").map(Source::Written);
                let from = From::new(written.or(value.map(Source::Value)).unwrap_or(Source::Unknown));
                match n.child_by_field_name("left") {
                    Some(left) if none && left.kind() == "identifier" => {
                        let name = scopes.text(left);
                        found.bindings.keep.push(name);
                        if written.is_some() {
                            found.bindings.events.push((name, from.event(left, Some(Part::Whole))));
                        }
                    }
                    Some(left) if !none => pattern(left, scopes, value, from, found),
                    _ => {}
                }
            }
            "augmented_assignment" => {
                if let Some(left) = n.child_by_field_name("left") {
                    pattern(left, scopes, None, From::new(Source::Unknown), found);
                }
            }
            "for_statement" => {
                for (left, each) in types::gone_over(n, scopes) {
                    let from = From::in_body(each, n.child_by_field_name("body"));
                    pattern(left, scopes, None, from, found);
                }
            }
            "with_statement" => {
                for (value, alias) in types::entered(n) {
                    let from = From::in_body(Source::Entered(value), n.child_by_field_name("body"));
                    pattern(alias, scopes, None, from, found);
                    entered.insert(alias.id());
                }
            }
            "except_clause" => {
                if let Some((class, alias)) = types::caught(n) {
                    let body = children(n).into_iter().find(|c| c.kind() == "block");
                    pattern(alias, scopes, None, From::in_body(Source::Written(class), body), found);
                    entered.insert(alias.id());
                }
            }
            "as_pattern" if n.child_by_field_name("alias").is_some() => {
                let alias = n.child_by_field_name("alias").filter(|a| !entered.contains(&a.id()));
                if let Some(alias) = alias {
                    pattern(alias, scopes, None, From::new(Source::Unknown), found);
                }
            }
            "case_pattern" | "keyword_pattern" | "splat_pattern" | "as_pattern" => {
                if let Some(name) = captured(n) {
                    let event = From::new(Source::Unknown).event(name, None);
                    found.bindings.events.push((scopes.text(name), event));
                    found.bindings.add(scopes.text(name), Bound::Value);
                }
            }
            "import_statement" | "import_from_statement" => {
                imports(n, scopes, found);
                continue;
            }
            "global_statement" | "nonlocal_statement" => {
                found
                    .outside
                    .extend(children(n).into_iter().map(|name| scopes.text(name)));
            }
            _ => {}
        }
        stack.extend(children(n).into_iter().map(|child| (child, inside)));
    }
}

/// The name that this pattern of a `case` binds itself: `load` of `case load:`,
/// `case [*load]:`, `case Order(run=load):` and `case [1] as load:`. `case shop.load:`
/// and `case Load():` name something that is there.
pub(crate) fn captured(pattern: Node) -> Option<Node> {
    let name = match pattern.kind() {
        "case_pattern" | "splat_pattern" => pattern.named_child(0),
        "keyword_pattern" => pattern.named_child(1),
        // The one of a `with` or an `except` has a target instead.
        "as_pattern" if pattern.child_by_field_name("alias").is_none() => pattern.named_child(1),
        _ => None,
    }?;
    let is_plain = name.kind() == "identifier" || (name.kind() == "dotted_name" && name.named_child_count() == 1);
    is_plain.then_some(name)
}

/// `import a.b` binds `a`, `from m import f as g` binds `g`.
fn imports<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Found<'s, 't>) {
    let mut c = node.walk();
    for n in node.children_by_field_name("name", &mut c) {
        let local = match n.kind() {
            "aliased_import" => n.child_by_field_name("alias"),
            _ => n.named_child(0),
        };
        let Some(local) = local else { continue };
        let local = scopes.text(local);
        found.bindings.add(local, Bound::Import(n, local));
        if scopes.several_imports.contains_key(local) {
            // `import a.b as c` is `a.b`, and `import a.b` is `a`.
            let written = n.child_by_field_name("name").map_or(local, |name| scopes.text(name));
            let import = match node.child_by_field_name("module_name") {
                Some(module) => as_import(scopes.text(module), written),
                None => as_import(written, ""),
            };
            let imports = found.bindings.imports.get_or_insert_default();
            imports.entry(local).or_default().insert(import);
        }
    }
}

fn parameters<'s, 't>(list: Node<'t>, first: Source<'t>, scopes: &Scopes<'s, 't>, found: &mut Found<'s, 't>) {
    for (i, p) in children(list).into_iter().enumerate() {
        let name = match p.kind() {
            "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name"),
            "typed_parameter" => p.named_child(0),
            _ => Some(p),
        };
        let source = match p.child_by_field_name("type") {
            Some(written) => Source::Written(written),
            None if i == 0 && p.kind() == "identifier" => first,
            None => Source::Unknown,
        };
        if let Some(name) = name {
            pattern(name, scopes, None, From::new(source), found);
        }
    }
}

/// Every plain name in a target. `self.x` and `a[0]` bind nothing. `value` is
/// what is assigned to the target.
fn pattern<'s, 't>(
    target: Node<'t>,
    scopes: &Scopes<'s, 't>,
    value: Option<Node<'t>>,
    from: From<'t>,
    found: &mut Found<'s, 't>,
) {
    // A target inside a target takes no part of the value that can be named here.
    let mut stack = vec![(target, Some(Part::Whole))];
    let mut names = Vec::new();
    while let Some((n, part)) = stack.pop() {
        match n.kind() {
            "identifier" => names.push((n, scopes.text(n), part)),
            // Behind an `as` a tuple and a list are written like values.
            "pattern_list" | "tuple_pattern" | "list_pattern" | "tuple" | "list" => {
                let parts = children(n);
                let starred = parts.iter().any(|p| p.kind() == "list_splat_pattern");
                let place = |i| (part == Some(Part::Whole) && !starred).then_some(Part::At(i));
                stack.extend(parts.into_iter().enumerate().map(|(i, p)| (p, place(i))));
            }
            "as_pattern_target" | "parenthesized_expression" => {
                stack.extend(children(n).into_iter().map(|p| (p, part)));
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                stack.extend(children(n).into_iter().map(|p| (p, None)));
            }
            _ => {}
        }
    }
    let wrapped = value.map(|v| mentioned(v, &names, scopes)).unwrap_or_default();
    for (n, name, part) in names {
        found.bindings.events.push((name, from.event(n, part)));
        if wrapped.contains(name) {
            found.bindings.keep.push(name);
            continue;
        }
        let bound = match (value, part) {
            (Some(value), Some(part)) => {
                let member = value.child_by_field_name("attribute");
                let from = value.child_by_field_name("function").unwrap_or(value);
                Bound::Given(Given {
                    name: n,
                    value,
                    from: scopes.text(from),
                    part,
                    taken: member.is_some_and(|m| scopes.text(m) == name),
                })
            }
            _ => Bound::Value,
        };
        found.bindings.add(name, bound);
    }
}

/// Those of `names` that the value is made from: `load` in `cached(load)`, not in
/// `json.load` or `pick(load=1)`.
fn mentioned<'s>(value: Node, names: &[(Node, &'s str, Option<Part>)], scopes: &Scopes<'s, '_>) -> HashSet<&'s str> {
    let names: HashSet<&str> = names.iter().map(|(_, name, _)| *name).collect();
    let mut found = HashSet::new();
    let mut stack = vec![value];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" => found.extend(names.get(scopes.text(n))),
            // It runs later, when the name already stands for this value.
            "lambda" => {}
            "attribute" => stack.extend(n.child_by_field_name("object")),
            "keyword_argument" => stack.extend(n.child_by_field_name("value")),
            _ => stack.extend(children(n)),
        }
    }
    found
}

/// The function a variable holds: `read = load`, or one that a function of the
/// file hands back (`_, load = make()`).
fn origin<'s, 't>(
    scopes: &Scopes<'s, 't>,
    frame: usize,
    given: Given<'s, 't>,
    trail: &mut Vec<usize>,
) -> Option<Bound<'s, 't>> {
    let awaited = given.value.kind() == "await";
    let value = if awaited {
        given.value.named_child(0)?
    } else {
        given.value
    };
    match value.kind() {
        "identifier" if given.part == Part::Whole => scopes.definition(scopes.text(value), frame, trail),
        "call" => {
            let maker = value
                .child_by_field_name("function")
                .filter(|f| f.kind() == "identifier")?;
            match scopes.definition(scopes.text(maker), frame, trail)? {
                Bound::Function(maker) if has_token(maker, "async") == awaited => {
                    scopes.returned(maker, given.part, trail, |maker| hands_back(maker, scopes))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// What the `return`s of a function hand back.
fn hands_back<'s, 't>(maker: Node<'t>, scopes: &Scopes<'s, 't>) -> Option<Made<'s, 't>> {
    // A decorator can make anything of the result.
    if maker.parent().is_some_and(|p| p.kind() == "decorated_definition") {
        return None;
    }
    let own = inside_function(maker, Source::Unknown, scopes).names();
    let mut made = Made::new();
    let mut stack = vec![maker.child_by_field_name("body")?];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "function_definition" | "class_definition" | "lambda" => continue,
            "yield" => return None,
            "return_statement" => {
                if let Some(value) = n.named_child(0).filter(|v| v.kind() != "none") {
                    made.push(parts_of(value, &own, scopes));
                }
            }
            _ => stack.extend(children(n)),
        }
    }
    Some(made)
}

/// What the names in a value that is written out (`load`, or `_, load`) are
/// bound to in `own`.
fn parts_of<'s, 't>(
    value: Node<'t>,
    own: &HashMap<&'s str, Bound<'s, 't>>,
    scopes: &Scopes<'s, 't>,
) -> HashMap<Part<'s>, Bound<'s, 't>> {
    let mut parts = vec![(Part::Whole, value)];
    if matches!(value.kind(), "expression_list" | "tuple") {
        parts.extend(children(value).into_iter().enumerate().map(|(i, p)| (Part::At(i), p)));
    }
    parts
        .into_iter()
        .filter(|(_, held)| held.kind() == "identifier")
        .filter_map(|(part, held)| Some((part, *own.get(scopes.text(held))?)))
        .collect()
}
