//! How Python writes types: annotations, also as text, and the calls that make an
//! object. What `isinstance` finds out is left out.

use super::super::types::{holds_others, is_iterator, is_later, of_fixture, Event, Reader, Source, Type, CALLED};
use super::super::{Bound, Scopes, This};
use super::{children, has_token};
use crate::python::fixtures;
use tree_sitter::Node;

pub(super) static READER: Reader = Reader { written, value };

/// Names of `builtins` and `typing` that say nothing of a class of the repository.
const PLAIN: &[&str] = &[
    "Any",
    "AnyStr",
    "Callable",
    "Counter",
    "DefaultDict",
    "Dict",
    "Generic",
    "Hashable",
    "Literal",
    "LiteralString",
    "Mapping",
    "MutableMapping",
    "Never",
    "NoReturn",
    "OrderedDict",
    "ParamSpec",
    "Protocol",
    "Self",
    "Sized",
    "Text",
    "TypeVar",
    "bool",
    "bytearray",
    "bytes",
    "complex",
    "defaultdict",
    "dict",
    "float",
    "int",
    "memoryview",
    "object",
    "range",
    "slice",
    "str",
    "type",
];

/// What is written around a type and changes nothing about the object.
const AROUND: &[&str] = &[
    "Annotated",
    "ClassVar",
    "Final",
    "InitVar",
    "Mapped",
    "NotRequired",
    "Optional",
    "ReadOnly",
    "Required",
    "Type",
    "type",
];

/// A type as it is written, in code or in a text.
#[derive(Debug, PartialEq)]
enum Expr<'s> {
    Name(&'s str),
    /// `list[Store]`. Without a name: `[Store]` in `Callable[[Store], None]`.
    Applied(&'s str, Vec<Expr<'s>>),
    /// `Store | None`
    Union(Vec<Expr<'s>>),
    None,
    /// `...` in `tuple[Store, ...]`
    More,
    Other,
}

/// Reads the text of a type up to what is none. `depth` ends brackets in brackets.
fn parse<'s>(text: &mut &'s str, depth: usize) -> Expr<'s> {
    let mut parts = vec![parse_one(text, depth)];
    loop {
        *text = text.trim_start();
        let Some(rest) = text.strip_prefix('|') else { break };
        *text = rest;
        parts.push(parse_one(text, depth));
    }
    if parts.len() == 1 {
        return parts.remove(0);
    }
    Expr::Union(parts)
}

fn parse_one<'s>(text: &mut &'s str, depth: usize) -> Expr<'s> {
    *text = text.trim_start();
    if depth > 16 {
        *text = "";
        return Expr::Other;
    }
    if let Some(quote) = text.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let inner = text.trim_start_matches(quote);
        let end = inner.find(quote).unwrap_or(inner.len());
        *text = inner[end..].trim_start_matches(quote);
        return whole(&inner[..end], depth + 1);
    }
    if let Some(rest) = text.strip_prefix("...") {
        *text = rest;
        return Expr::More;
    }
    // `(Order | Line)`, which can go over several lines. `(Order, Line)` is no type.
    if let Some(mut rest) = text.strip_prefix('(') {
        let inside = parse(&mut rest, depth + 1);
        let Some(rest) = rest.trim_start().strip_prefix(')') else {
            return Expr::Other;
        };
        *text = rest.trim_start();
        return inside;
    }
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
        .unwrap_or(text.len());
    let name = &text[..end];
    *text = text[end..].trim_start();
    let arguments = text.strip_prefix('[');
    if let Some(rest) = arguments {
        *text = rest;
        let mut inside = Vec::new();
        loop {
            inside.push(parse(text, depth + 1));
            *text = text.trim_start();
            let Some(rest) = text.strip_prefix(',') else { break };
            *text = rest;
        }
        // Something that is not read (a call in `Annotated`): the rest of the
        // brackets says nothing about the first argument.
        skip_brackets(text);
        return Expr::Applied(name, inside);
    }
    match name {
        "" => Expr::Other,
        "None" => Expr::None,
        name if name.starts_with(|c: char| c.is_ascii_digit()) => Expr::Other,
        name => Expr::Name(name),
    }
}

/// Goes past the `]` that ends the brackets `text` is in.
fn skip_brackets(text: &mut &str) {
    let mut open = 1;
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '(' | '{') => open += 1,
            (None, ']' | ')' | '}') => open -= 1,
            _ => {}
        }
        if open == 0 {
            *text = &text[i + c.len_utf8()..];
            return;
        }
    }
    *text = "";
}

/// A type that is all of `text`.
fn whole(text: &str, depth: usize) -> Expr<'_> {
    let mut rest = text;
    let read = parse(&mut rest, depth);
    if rest.trim().is_empty() {
        read
    } else {
        Expr::Other
    }
}

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

pub(super) fn first_name(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// Every name in a type as it is written, also inside of others and in quotes: `list`,
/// `Order` and `Line` in `list[Order | "Line"]`. A text that is a value is none.
pub(super) fn classes_in(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    whole(text, 0).classes(&mut found);
    found
}

/// The one class that is meant when a type says no more than that: `Session` of
/// `Annotated[Session, Depends(get_db)]` and of `Session | None`.
pub(super) fn only_class(text: &str) -> Option<&str> {
    let mut of = whole(text, 0);
    loop {
        let mut inside = match of {
            Expr::Name(name) => return Some(name),
            Expr::Applied(name, inside) if last(name) == "Annotated" => inside.into_iter().take(1).collect(),
            Expr::Applied(name, inside) if last(name) == "Optional" => inside,
            Expr::Union(parts) => parts,
            _ => return None,
        };
        inside.retain(|part| *part != Expr::None);
        if inside.len() != 1 {
            return None;
        }
        of = inside.remove(0);
    }
}

impl<'s> Expr<'s> {
    fn classes(self, found: &mut Vec<&'s str>) {
        let inside = match self {
            Expr::Name(name) => {
                found.push(name);
                return;
            }
            Expr::Applied(name, mut inside) => {
                found.extend(Some(name).filter(|name| !name.is_empty()));
                match last(name) {
                    "Literal" => inside.clear(),
                    // What follows the type is said about it.
                    "Annotated" => inside.truncate(1),
                    _ => {}
                }
                inside
            }
            Expr::Union(parts) => parts,
            Expr::None | Expr::More | Expr::Other => return,
        };
        for part in inside {
            part.classes(found);
        }
    }
}

/// Decorators that give back the function, or one that returns what it returns. Nobody
/// calls a fixture, and what it gives is noted for the tests that ask for it.
const KEEPS_RESULT: [&str; 13] = [
    "abstractmethod",
    "asynccontextmanager",
    "cache",
    "classmethod",
    "contextmanager",
    "final",
    "fixture",
    "lru_cache",
    "overload",
    "override",
    "staticmethod",
    "wraps",
    "yield_fixture",
];

/// Whether what a call of a function gives is what it is written to return. Any
/// other decorator, of the repository or of a library, can give back something else.
fn keeps_result(decorators: &[Node], scopes: &Scopes) -> bool {
    decorators.iter().all(|d| {
        let written = d.named_child(0);
        let called = match written.filter(|w| w.kind() == "call") {
            Some(call) => call.child_by_field_name("function"),
            None => written,
        };
        KEEPS_RESULT.contains(&last(called.map_or("", |c| scopes.text(c))))
    })
}

/// `__new__` of a class can give an object of another one.
fn makes_another(class: Node, scopes: &Scopes) -> bool {
    let class_name = class.child_by_field_name("name").map(|n| scopes.text(n));
    let body = class.child_by_field_name("body");
    let mut cursor = class.walk();
    let members = body
        .map(|b| b.named_children(&mut cursor).collect::<Vec<_>>())
        .unwrap_or_default();
    members.into_iter().any(|member| {
        let function = match member.kind() {
            "decorated_definition" => member.child_by_field_name("definition"),
            _ => Some(member),
        };
        let Some(function) = function.filter(|f| f.kind() == "function_definition") else {
            return false;
        };
        let is_new = function
            .child_by_field_name("name")
            .is_some_and(|n| scopes.text(n) == "__new__");
        // A `__new__` that says it gives the class itself (one object kept for all)
        // still makes an object of it.
        let gives = function
            .child_by_field_name("return_type")
            .map(|t| scopes.text(t).trim_matches(['"', '\'']));
        let gives_itself = gives.is_some_and(|t| t == "Self" || Some(t) == class_name);
        is_new && !gives_itself
    })
}

fn written<'s, 't>(scopes: &mut Scopes<'s, 't>, node: Node<'t>, frames: usize) -> Type<'s> {
    let expr = whole(scopes.text(node), 0);
    of_expr(scopes, expr, frames)
}

fn of_expr<'s>(scopes: &mut Scopes<'s, '_>, expr: Expr<'s>, frames: usize) -> Type<'s> {
    match expr {
        Expr::None => Type::Nothing,
        Expr::More | Expr::Other => Type::Unknown,
        Expr::Union(parts) => one_of(scopes, parts, frames),
        Expr::Name(name) => named(scopes, name, frames),
        Expr::Applied(name, mut inside) => {
            let called = last(name);
            match called {
                "" => Type::Unknown,
                "Optional" => of_expr(scopes, inside.remove(0), frames),
                _ if AROUND.contains(&called) => of_expr(scopes, inside.remove(0), frames),
                "Union" => one_of(scopes, inside, frames),
                // `tuple[Store, int]` has another type in each place.
                "tuple" | "Tuple" if inside.get(1) != Some(&Expr::More) => Type::Unknown,
                "Coroutine" => match inside.pop() {
                    Some(result) if inside.len() == 2 => {
                        Type::In("Coroutine", Box::new(of_expr(scopes, result, frames)))
                    }
                    _ => Type::Unknown,
                },
                _ if holds_others(called) => Type::In(called, Box::new(of_expr(scopes, inside.remove(0), frames))),
                _ => named(scopes, name, frames),
            }
        }
    }
}

fn one_of<'s>(scopes: &mut Scopes<'s, '_>, parts: Vec<Expr<'s>>, frames: usize) -> Type<'s> {
    Type::OneOf(parts.into_iter().map(|p| of_expr(scopes, p, frames)).collect())
}

/// The class of this name, or what the file says the name stands for.
fn named<'s>(scopes: &mut Scopes<'s, '_>, name: &'s str, frames: usize) -> Type<'s> {
    let root = name.split('.').next().unwrap_or(name);
    if last(name) == "Self" {
        return scopes.this_class(frames);
    }
    match scopes.lookup(root, frames) {
        Some((_, Bound::Class(node))) if root == name => Type::Own(node.id(), name),
        // `Db = Annotated[Session, ...]`, `T = TypeVar("T", bound=Store)`
        Some((scope, Bound::Given(given))) if root == name => match given.value.kind() {
            "identifier" | "attribute" | "subscript" | "binary_operator" => scopes.stands_for(given.value, scope + 1),
            "call" if last(given.from) == "TypeVar" => match keyword(given.value, "bound", scopes) {
                Some(bound) => scopes.stands_for(bound, scope + 1),
                None => Type::Unknown,
            },
            _ => Type::Unknown,
        },
        // The same for what is imported.
        Some((0, Bound::Import(..))) if scopes.top.is_other_name(name) => match scopes.top.meant(name) {
            name if is_plain(name) => Type::Unknown,
            name => Type::Named(name.to_string()),
        },
        None if ["Error", "Exception", "Warning"].iter().any(|end| name.ends_with(end)) => Type::Unknown,
        Some((_, Bound::Class(_) | Bound::Import(..))) | None if !is_plain(name) => {
            Type::Named(scopes.marked(name, frames))
        }
        _ => Type::Unknown,
    }
}

fn is_plain(name: &str) -> bool {
    PLAIN.contains(&last(name)) || holds_others(last(name)) || AROUND.contains(&last(name))
}

fn keyword<'t>(call: Node<'t>, name: &str, scopes: &Scopes<'_, 't>) -> Option<Node<'t>> {
    children(call.child_by_field_name("arguments")?)
        .into_iter()
        .filter(|a| a.kind() == "keyword_argument")
        .find(|a| a.child_by_field_name("name").is_some_and(|n| scopes.text(n) == name))?
        .child_by_field_name("value")
}

/// `Store`, not `open_store`: an imported name that is called makes an object of it.
fn is_class_name(name: &str) -> bool {
    let name = last(name).trim_start_matches('_');
    name.starts_with(char::is_uppercase) && (name.len() == 1 || name.contains(char::is_lowercase))
}

fn value<'s, 't>(scopes: &mut Scopes<'s, 't>, node: Node<'t>, frames: usize) -> Type<'s> {
    match node.kind() {
        "none" => Type::Nothing,
        "identifier" => match scopes.lookup(scopes.text(node), frames) {
            Some((scope, bound)) if bound.is_variable() => scopes.variable(scope, scopes.text(node), node.start_byte()),
            _ => Type::Unknown,
        },
        "parenthesized_expression" => match children(node).into_iter().find(|n| n.kind() != "comment") {
            Some(inner) => scopes.value(inner, frames),
            None => Type::Unknown,
        },
        "await" => match node.named_child(0) {
            Some(inner) => Type::Awaited(Box::new(scopes.value(inner, frames))),
            None => Type::Unknown,
        },
        "conditional_expression" => match children(node)[..] {
            [first, _, second] => either(scopes, first, second, frames),
            _ => Type::Unknown,
        },
        "boolean_operator" if has_token(node, "or") => {
            match (node.child_by_field_name("left"), node.child_by_field_name("right")) {
                (Some(left), Some(right)) => either(scopes, left, right, frames),
                _ => Type::Unknown,
            }
        }
        "attribute" => match (
            node.child_by_field_name("object"),
            node.child_by_field_name("attribute"),
        ) {
            (Some(object), Some(attribute)) => {
                let attribute = scopes.text(attribute);
                object_of(scopes, object, frames).field(attribute)
            }
            _ => Type::Unknown,
        },
        "subscript" => match (node.child_by_field_name("value"), node.child_by_field_name("subscript")) {
            (Some(list), Some(place)) if place.kind() != "slice" => Type::Each(Box::new(scopes.value(list, frames))),
            (Some(list), _) => scopes.value(list, frames),
            _ => Type::Unknown,
        },
        "call" => match node.child_by_field_name("function") {
            Some(function) => called(scopes, node, function, frames),
            None => Type::Unknown,
        },
        _ => Type::Unknown,
    }
}

fn either<'s, 't>(scopes: &mut Scopes<'s, 't>, a: Node<'t>, b: Node<'t>, frames: usize) -> Type<'s> {
    Type::OneOf(vec![scopes.value(a, frames), scopes.value(b, frames)])
}

/// What a member is asked of: an object, or the class itself (`Store.open()`).
fn object_of<'s, 't>(scopes: &mut Scopes<'s, 't>, object: Node<'t>, frames: usize) -> Type<'s> {
    if object.kind() == "identifier" {
        let name = scopes.text(object);
        if let Some((_, Bound::Class(node))) = scopes.lookup(name, frames) {
            return Type::Own(node.id(), name);
        }
    }
    scopes.value(object, frames)
}

/// The type of what a call gives.
fn called<'s, 't>(scopes: &mut Scopes<'s, 't>, call: Node<'t>, function: Node<'t>, frames: usize) -> Type<'s> {
    let first = || call.child_by_field_name("arguments").and_then(|a| a.named_child(0));
    if function.kind() == "identifier" {
        let name = scopes.text(function);
        return match scopes.lookup(name, frames) {
            Some((_, Bound::Class(class))) if makes_another(class, scopes) => Type::Unknown,
            Some((_, Bound::Class(class))) => Type::Own(class.id(), name),
            Some((_, Bound::Function(function))) => Type::Call(function.id()),
            Some((_, Bound::Import(..))) if name == "cast" => match first() {
                Some(class) => scopes.written(class, frames),
                None => Type::Unknown,
            },
            Some((_, Bound::Import(..))) => made(name, scopes, frames),
            // `cls()`
            Some((scope, bound)) if name == "cls" && bound.is_variable() => {
                scopes.variable(scope, name, function.start_byte())
            }
            // `make_order(7)` with a fixture `make_order`, `scorer(text)` with an object
            Some((scope, bound)) if bound.is_variable() => {
                scopes.variable(scope, name, function.start_byte()).result(CALLED)
            }
            Some(_) => Type::Unknown,
            // What gives the same things, in a list or one by one.
            None if matches!(name, "sorted" | "list" | "set" | "tuple" | "reversed" | "iter") => match first() {
                Some(list) => scopes.value(list, frames),
                None => Type::Unknown,
            },
            None if name == "next" => match first() {
                Some(list) => Type::Each(Box::new(scopes.value(list, frames))),
                None => Type::Unknown,
            },
            // From `from shop import *`; what is built in has a small letter.
            None if is_class_name(name) => Type::Named(name.to_string()),
            None => Type::Unknown,
        };
    }
    let (Some(object), Some(method)) = (
        function.child_by_field_name("object"),
        function.child_by_field_name("attribute"),
    ) else {
        return Type::Unknown;
    };
    if let Some((root, written)) = dotted(object, scopes) {
        if let Some((_, Bound::Import(..))) = scopes.lookup(root, frames) {
            let method = scopes.text(method);
            if method == "cast" && matches!(root, "typing" | "t") {
                return match first() {
                    Some(class) => scopes.written(class, frames),
                    None => Type::Unknown,
                };
            }
            return made(&format!("{written}.{method}"), scopes, frames);
        }
    }
    let method = scopes.text(method);
    if let Some(name) = fixtures::asked_for(call, method, scopes.src) {
        return of_fixture(&name);
    }
    object_of(scopes, object, frames).result(method)
}

/// What calling this name of another file gives.
fn made<'s>(name: &str, scopes: &mut Scopes<'s, '_>, frames: usize) -> Type<'s> {
    let written = scopes.marked(name, frames);
    if is_class_name(name) {
        Type::Named(written)
    } else {
        Type::Returned(written)
    }
}

/// `shop.money` as it is written, and the name it starts with.
pub(super) fn dotted<'s>(node: Node, scopes: &Scopes<'s, '_>) -> Option<(&'s str, &'s str)> {
    let mut root = node;
    while root.kind() == "attribute" {
        root = root.child_by_field_name("object")?;
    }
    (root.kind() == "identifier").then(|| (scopes.text(root), scopes.text(node)))
}

/// What a `for` binds, and what each is one of.
pub(super) fn gone_over<'t>(node: Node<'t>, scopes: &Scopes<'_, 't>) -> Vec<(Node<'t>, Source<'t>)> {
    let Some(left) = node.child_by_field_name("left") else {
        return Vec::new();
    };
    let Some(right) = node.child_by_field_name("right") else {
        return vec![(left, Source::Unknown)];
    };
    // `for i, store in enumerate(stores)`
    let counted = right
        .child_by_field_name("function")
        .filter(|f| scopes.text(*f) == "enumerate")
        .and_then(|_| right.child_by_field_name("arguments")?.named_child(0));
    match (counted, &children(left)[..]) {
        (Some(list), [count, one]) if left.kind() == "pattern_list" => {
            vec![(*count, Source::Unknown), (*one, Source::Each(list))]
        }
        _ => vec![(left, Source::Each(right))],
    }
}

/// The contexts of a `with`, and what each is bound to.
pub(super) fn entered<'t>(with: Node<'t>) -> Vec<(Node<'t>, Node<'t>)> {
    let clauses = children(with).into_iter().filter(|n| n.kind() == "with_clause");
    let items = clauses
        .flat_map(children)
        .filter_map(|i| i.child_by_field_name("value"));
    items.filter_map(aliased).collect()
}

/// The class of an `except`, and what the error is bound to.
pub(super) fn caught<'t>(except: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    children(except).into_iter().find_map(aliased)
}

fn aliased<'t>(node: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let alias = node
        .child_by_field_name("alias")
        .filter(|_| node.kind() == "as_pattern")?;
    Some((node.named_child(0)?, alias))
}

pub(super) fn is_decorated(decorators: &[Node], by: &str, scopes: &Scopes) -> bool {
    decorators.iter().any(|d| {
        let name = d.named_child(0).map_or("", |n| scopes.text(n));
        last(name) == by
    })
}

/// Notes what one `return` or `yield` gives.
pub(super) fn given<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    if !scopes.types.is_giving() {
        return;
    }
    let value = node.named_child(0);
    let of = match value {
        Some(value) => scopes.value(value, scopes.frames.len()),
        None => Type::Nothing,
    };
    if node.kind() == "yield" {
        // `yield from orders()` gives what that gives in its turn.
        let of = match has_token(node, "from") {
            true => Type::Each(Box::new(of)),
            false => of,
        };
        scopes.types.yields(of);
        return;
    }
    let itself = value.is_some_and(|value| is_first_parameter(value, scopes));
    scopes.types.gives(of, !itself);
}

/// `self` in a method, where that is the object it is called on, and `cls()` for another one
/// of its class.
fn is_first_parameter(value: Node, scopes: &Scopes) -> bool {
    let name = match value.kind() {
        "call" => value
            .child_by_field_name("function")
            .filter(|f| scopes.text(*f) == "cls"),
        _ => Some(value).filter(|value| scopes.text(*value) == "self"),
    };
    let known = name.and_then(|name| scopes.lookup(scopes.text(name), scopes.frames.len()));
    known.is_some_and(|(_, bound)| bound.is_variable())
}

/// Notes what a function returns: the type that is written, or what its `return`s give when
/// all of them give the same. A property is a field of its class.
pub(super) fn returns<'t>(
    node: Node<'t>,
    decorators: &[Node<'t>],
    method_of: Option<This>,
    scopes: &mut Scopes<'_, 't>,
) {
    let given = scopes.types.ends().unwrap_or_default();
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let class = match method_of {
        Some(This::Of(class)) => Some(class),
        _ => None,
    };
    let name = scopes.text(name);
    let frames = scopes.frames.len();
    let line = node.start_position().row as i64 + 1;
    let written = node.child_by_field_name("return_type");
    let (is_generator, is_async) = (given.is_generator, has_token(node, "async"));
    let itself = written.map_or(!given.is_other, |w| scopes.text(w).contains("Self"));
    let mut of = match written {
        Some(written) => scopes.written(written, frames),
        None if given.types.is_empty() => Type::Unknown,
        None => match (is_generator, is_async) {
            (false, _) => Type::OneOf(given.types),
            (true, false) => Type::In("Iterator", Box::new(Type::OneOf(given.types))),
            (true, true) => Type::In("AsyncIterator", Box::new(Type::OneOf(given.types))),
        },
    };
    let gives_later = match &of {
        // An async generator is there at once.
        Type::In(around, _) => !is_iterator(around) || is_later(around),
        _ => true,
    };
    if fixtures::is_one(decorators, scopes.src) {
        // pytest waits for it, and takes the one value out of a generator.
        of = match of {
            Type::In(around, inner) if is_generator && is_iterator(around) => *inner,
            of => of,
        };
    } else if is_async && gives_later && of != Type::Unknown {
        of = Type::In("Coroutine", Box::new(of));
    }
    let property = ["property", "cached_property"]
        .iter()
        .any(|by| is_decorated(decorators, by, scopes));
    match class.filter(|_| property) {
        Some(class) => scopes.types.field(class, name, line, of, written.is_some()),
        None => {
            if let Some(class) = class {
                scopes.types.method(class, name, node.id());
            }
            if of != Type::Unknown && keeps_result(decorators, scopes) {
                let is_context = ["contextmanager", "asynccontextmanager"]
                    .iter()
                    .any(|by| is_decorated(decorators, by, scopes));
                scopes.types.returns(node.id(), line, of, itself, is_context);
            }
        }
    }
}

/// Notes the fields that the body of a class sets.
pub(super) fn class<'t>(node: Node<'t>, body: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let name = node.child_by_field_name("name").map_or("", |n| scopes.text(n));
    scopes.types.class(node.id(), name);
    for statement in children(body) {
        let assignment = statement.named_child(0).filter(|a| a.kind() == "assignment");
        let Some(assignment) = assignment.filter(|_| statement.kind() == "expression_statement") else {
            continue;
        };
        if let Some(field) = assignment
            .child_by_field_name("left")
            .filter(|l| l.kind() == "identifier")
        {
            assigned(assignment, node.id(), field, None, scopes);
        }
    }
}

/// Notes what the names of the module are for the files that import them, when `once` is
/// all that sets them: `service = OrderService()`. A function can say `global service`.
pub(super) fn fields_of_module<'s, 't>(
    module: Node<'t>,
    once: Vec<(&'s str, Event<'s, 't>)>,
    scopes: &mut Scopes<'s, 't>,
) {
    scopes.types.module = module.id();
    for (name, event) in once {
        let (Source::Value(node) | Source::Written(node)) = event.source else {
            continue;
        };
        if let Some(of) = scopes.constant(name) {
            let line = node.start_position().row as i64 + 1;
            scopes.types.field(module.id(), name, line, of, false);
        }
    }
}

/// Notes `self.store = ...` in a method.
pub(super) fn field_of_self<'t>(assignment: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let Some(left) = assignment.child_by_field_name("left") else {
        return;
    };
    match left.kind() {
        "attribute" => field_in(assignment, left, None, scopes),
        // `self.store, self.log = store, log`
        "pattern_list" | "tuple_pattern" => {
            let targets = children(left);
            let values = assignment
                .child_by_field_name("right")
                .filter(|r| matches!(r.kind(), "expression_list" | "tuple"))
                .map(children)
                .filter(|v| v.len() == targets.len());
            for (i, target) in targets.into_iter().enumerate().filter(|(_, t)| t.kind() == "attribute") {
                let value = values.as_ref().map_or(Source::Unknown, |v| Source::Value(v[i]));
                field_in(assignment, target, Some(value), scopes);
            }
        }
        _ => {}
    }
}

fn field_in<'t>(assignment: Node<'t>, target: Node<'t>, value: Option<Source<'t>>, scopes: &mut Scopes<'_, 't>) {
    let object = target
        .child_by_field_name("object")
        .filter(|o| o.kind() == "identifier");
    let (Some(object), Some(field)) = (object, target.child_by_field_name("attribute")) else {
        return;
    };
    let name = scopes.text(object);
    let Some((scope, bound)) = scopes.lookup(name, scopes.frames.len()) else {
        return;
    };
    if !bound.is_variable() {
        return;
    }
    if let [only] = scopes.frames[scope].events.of(name) {
        if let Source::Itself(class) = only.source {
            assigned(assignment, class, field, value, scopes);
        }
    }
}

/// Notes what is assigned to a field: what is written there, else the type of the value.
fn assigned<'t>(
    assignment: Node<'t>,
    class: usize,
    field: Node<'t>,
    value: Option<Source<'t>>,
    scopes: &mut Scopes<'_, 't>,
) {
    let frames = scopes.frames.len();
    let line = field.start_position().row as i64 + 1;
    let name = scopes.text(field);
    if let Some(written) = assignment.child_by_field_name("type").filter(|_| value.is_none()) {
        let of = scopes.written(written, frames);
        scopes.types.field(class, name, line, of, true);
        return;
    }
    let mut right = assignment.child_by_field_name("right");
    while let Some(r) = right.filter(|r| r.kind() == "assignment") {
        right = r.child_by_field_name("right");
    }
    let value = value.or(right.map(Source::Value));
    let of = match value {
        Some(Source::Value(value)) => scopes.value(value, frames),
        _ => Type::Unknown,
    };
    scopes.types.field(class, name, line, of, false);
}
