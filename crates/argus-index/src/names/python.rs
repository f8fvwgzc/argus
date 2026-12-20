//! The scopes of Python: a function binds a name for all of its body, a class
//! body only for itself, and a comprehension or a lambda for itself.

use super::{children, has_token, Bindings, Bound, Frame, Given, Made, Meanings, Part, Scopes};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

pub(crate) fn meanings(root: Node, src: &[u8], wanted: impl Iterator<Item = usize>) -> Meanings {
    let mut scopes = Scopes::new(src, wanted, origin);
    let module = Frame {
        names: bindings(root, &scopes).names(),
        ..Frame::default()
    };
    scopes.within(module, |s| walk_children(root, s));
    scopes.finish()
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
        "function_definition" | "lambda" => {
            // Defaults and annotations are evaluated outside.
            for field in ["parameters", "return_type"] {
                walk_field(node, field, scopes);
            }
            let found = inside_function(node, scopes);
            replaced_outside(&found, scopes);
            let frame = Frame {
                names: found.names(),
                ..Frame::default()
            };
            scopes.within(frame, |s| walk_field(node, "body", s));
        }
        "class_definition" => {
            walk_field(node, "superclasses", scopes);
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            let frame = Frame {
                names: bindings(body, scopes).names(),
                class: true,
            };
            scopes.within(frame, |s| walk_children(body, s));
        }
        "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
            comprehension(node, scopes)
        }
        _ => walk_children(node, scopes),
    }
}

/// The targets of a comprehension are its own. What the first `for` goes over is
/// evaluated outside.
fn comprehension<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut found = Found::default();
    let parts = children(node);
    let mut first = None;
    for part in parts.iter().filter(|p| p.kind() == "for_in_clause") {
        if let Some(left) = part.child_by_field_name("left") {
            pattern(left, scopes, None, &mut found);
        }
        first = first.or(part.child_by_field_name("right"));
    }
    if let Some(first) = first {
        scopes.deeper(|s| walk(first, s));
    }
    let frame = Frame {
        names: found.names(),
        ..Frame::default()
    };
    scopes.within(frame, |s| {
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
        let outside = self.outside;
        let mut names = self.bindings.settle();
        names.retain(|name, _| !outside.contains(name));
        names
    }
}

/// What the module or a class body binds.
fn bindings<'s, 't>(body: Node<'t>, scopes: &Scopes<'s, 't>) -> Found<'s, 't> {
    let mut found = Found::default();
    collect(body, scopes, &mut found);
    found
}

/// What a function or a lambda binds: its parameters, and everything in its body.
fn inside_function<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>) -> Found<'s, 't> {
    let mut found = Found::default();
    if let Some(list) = node.child_by_field_name("parameters") {
        parameters(list, scopes, &mut found);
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
    while let Some((n, inner)) = stack.pop() {
        let mut inside = inner;
        match n.kind() {
            "named_expression" => {
                if let Some(name) = n.child_by_field_name("name") {
                    pattern(name, scopes, n.child_by_field_name("value"), found);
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
                match n.child_by_field_name("left") {
                    Some(left) if none && left.kind() == "identifier" => {
                        found.bindings.keep.push(scopes.text(left));
                    }
                    Some(left) if !none => pattern(left, scopes, value, found),
                    _ => {}
                }
            }
            "augmented_assignment" | "for_statement" => {
                if let Some(left) = n.child_by_field_name("left") {
                    pattern(left, scopes, None, found);
                }
            }
            "as_pattern" | "except_clause" => {
                if let Some(alias) = n.child_by_field_name("alias") {
                    pattern(alias, scopes, None, found);
                }
            }
            // `case [load]:` binds it, `case shop.load:` and `case Load():` do not.
            "case_pattern" => {
                let name = n.named_child(0).filter(|p| p.kind() == "dotted_name");
                if let Some(name) = name.filter(|p| p.named_child_count() == 1) {
                    found.bindings.add(scopes.text(name), Bound::Value);
                }
            }
            "splat_pattern" => {
                if let Some(name) = n.named_child(0) {
                    pattern(name, scopes, None, found);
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

/// `import a.b` binds `a`, `from m import f as g` binds `g`.
fn imports<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Found<'s, 't>) {
    let mut c = node.walk();
    for n in node.children_by_field_name("name", &mut c) {
        let local = match n.kind() {
            "aliased_import" => n.child_by_field_name("alias"),
            _ => n.named_child(0),
        };
        if let Some(local) = local {
            let local = scopes.text(local);
            found.bindings.add(local, Bound::Import(n, local));
        }
    }
}

fn parameters<'s, 't>(list: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Found<'s, 't>) {
    for p in children(list) {
        let name = match p.kind() {
            "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name"),
            "typed_parameter" => p.named_child(0),
            _ => Some(p),
        };
        if let Some(name) = name {
            pattern(name, scopes, None, found);
        }
    }
}

/// Every plain name in a target. `self.x` and `a[0]` bind nothing. `value` is
/// what is assigned to the target.
fn pattern<'s, 't>(target: Node<'t>, scopes: &Scopes<'s, 't>, value: Option<Node<'t>>, found: &mut Found<'s, 't>) {
    // A target inside a target takes no part of the value that can be named here.
    let mut stack = vec![(target, Some(Part::Whole))];
    let mut names = Vec::new();
    while let Some((n, part)) = stack.pop() {
        match n.kind() {
            "identifier" => names.push((n, scopes.text(n), part)),
            "pattern_list" | "tuple_pattern" | "list_pattern" => {
                let parts = children(n);
                let starred = parts.iter().any(|p| p.kind() == "list_splat_pattern");
                let place = |i| (part == Some(Part::Whole) && !starred).then_some(Part::At(i));
                stack.extend(parts.into_iter().enumerate().map(|(i, p)| (p, place(i))));
            }
            "list_splat_pattern" | "dictionary_splat_pattern" | "as_pattern_target" => {
                stack.extend(children(n).into_iter().map(|p| (p, None)));
            }
            _ => {}
        }
    }
    let wrapped = value.map(|v| mentioned(v, &names, scopes)).unwrap_or_default();
    for (n, name, part) in names {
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
    let own = inside_function(maker, scopes).names();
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
