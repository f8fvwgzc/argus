//! What the constants at the top of a file hold when no function, class or object is
//! written there: a component that `memo` wraps, a hook that `create` makes, a part of
//! a library under a name of the project, a schema, a client.
//!
//! The reader asks this once for a file, because three walks over it have to agree: the
//! one that makes the symbols, the one that knows the variables, and the one that says
//! what a name means where it is used.

use super::imports::loads_module;
use super::{arguments, children_of_kind, function_of, is_class_value, is_function_value, text, unwrap};
use argus_core::{kind, store::is_hook};
use std::collections::HashSet;
use tree_sitter::Node;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    /// Something that is called or rendered: `memo(function Card() {})`.
    Function,
    /// Any other value, in a constant that other files can import.
    Constant,
}

impl Held {
    /// The kind of the symbol for it.
    pub(super) fn kind(self) -> &'static str {
        match self {
            Held::Function => kind::FUNCTION,
            Held::Constant => kind::CONSTANT,
        }
    }
}

/// One constant at the top of a file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Constant<'t> {
    /// Its name, where it is declared.
    pub name: Node<'t>,
    pub held: Held,
}

/// Calls that hand back what they are given with something around it.
const WRAPPERS: &[&str] = &[
    "asyncHandler",
    "cache",
    "catchAsync",
    "compose",
    "connect",
    "createAsyncThunk",
    "createSelector",
    "debounce",
    "expressAsyncHandler",
    "forwardRef",
    "inject",
    "memo",
    "memoize",
    "memoizeOne",
    "observer",
    "once",
    "promisify",
    "throttle",
    "unstable_cache",
    "wrapAsync",
];

/// Objects of the language with functions that wrap nothing: `Object.keys(Theme)`.
const OF_THE_LANGUAGE: &[&str] = &[
    "Array", "JSON", "Map", "Math", "Number", "Object", "Promise", "Reflect", "Set", "String", "Symbol",
];

/// What a page or a route of a framework says about itself. No file imports it.
const SETTINGS_OF_A_PAGE: &[&str] = &[
    "config",
    "dynamic",
    "dynamicParams",
    "fetchCache",
    "maxDuration",
    "metadata",
    "preferredRegion",
    "prerender",
    "revalidate",
    "runtime",
    "ssr",
    "viewport",
];

/// What the file says that decides what a constant holds.
struct File<'s> {
    src: &'s [u8],
    path: &'s str,
    /// It can have components in it.
    has_jsx: bool,
    /// Names from packages, and whole modules: `DialogPrimitive`.
    libraries: HashSet<&'s str>,
    /// Names that `export { ... }` hands out.
    exported: HashSet<&'s str>,
}

/// The constants at the top of a file that are worth a symbol, besides the functions,
/// classes and objects that are written there.
pub(crate) fn of_file<'t>(root: Node<'t>, path: &str, src: &[u8]) -> Vec<Constant<'t>> {
    let mut cursor = root.walk();
    let statements: Vec<Node> = root.named_children(&mut cursor).collect();
    let file = File::of(&statements, path, src);
    let mut found = Vec::new();
    for statement in statements {
        let is_handed_out = statement.kind() == "export_statement";
        for (target, value) in declared_in(statement, src) {
            let is_whole = target.kind() == "identifier";
            for name in names_in(target) {
                let is_exported = is_handed_out || file.exported.contains(text(name, src));
                let held = match is_whole {
                    true => file.held(text(name, src), value, is_exported),
                    false => file.held_part(text(name, src), value, is_exported),
                };
                found.extend(held.map(|held| Constant { name, held }));
            }
        }
    }
    found
}

/// What a statement at the top of a file declares with `const`: the left side of each
/// declarator, and its value.
pub(super) fn declared_in<'t>(statement: Node<'t>, src: &[u8]) -> Vec<(Node<'t>, Node<'t>)> {
    let declaration = match statement.kind() {
        "export_statement" => statement.child_by_field_name("declaration"),
        _ => Some(statement),
    };
    let declaration = declaration.filter(|d| is_const(*d, src));
    let declarators = declaration.map(|d| children_of_kind(d, "variable_declarator"));
    let parts = declarators.into_iter().flatten().filter_map(|d| {
        let value = d.child_by_field_name("value").map(unwrap)?;
        Some((d.child_by_field_name("name")?, value))
    });
    parts.collect()
}

/// The names that the left side of a declarator binds: `list` of `list = ...`, both of
/// `{ list, add: create } = ...` and of `[list, create] = ...`. What is taken apart
/// further is left out.
pub(super) fn names_in(target: Node) -> Vec<Node> {
    if target.kind() == "identifier" {
        return vec![target];
    }
    let mut cursor = target.walk();
    let parts = target.named_children(&mut cursor).filter_map(|part| match part.kind() {
        "shorthand_property_identifier_pattern" | "identifier" => Some(part),
        "pair_pattern" => part.child_by_field_name("value").filter(|v| v.kind() == "identifier"),
        _ => None,
    });
    parts.collect()
}

/// Whether a call gives a function because it is given one: `throttle(() => {})`.
pub(super) fn wraps_a_function(call: Node, src: &[u8]) -> bool {
    wrapped(call, src).is_some_and(is_function_value)
}

/// What a call has a wrapper around, when only wrappers that are known here are in
/// between: the function of `memo(forwardRef(() => {}))`, the name in
/// `connect(state)(Card)`.
pub(crate) fn wrapped<'t>(call: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let mut inner = unwrap(call);
    // As many as anybody writes around one component.
    for _ in 0..6 {
        let (_, name) = called(inner, src)?;
        if !WRAPPERS.contains(&name) && !is_with(name) {
            return None;
        }
        let given: Vec<Node> = arguments(inner).into_iter().map(unwrap).collect();
        let function = given.iter().find(|a| is_function_value(**a));
        let or_named = || {
            given
                .iter()
                .find(|a| matches!(a.kind(), "identifier" | "call_expression"))
        };
        inner = *function.or_else(or_named)?;
        if inner.kind() != "call_expression" {
            return Some(inner);
        }
    }
    None
}

impl<'s> File<'s> {
    fn of(statements: &[Node], path: &'s str, src: &'s [u8]) -> File<'s> {
        let written = || std::str::from_utf8(src).is_ok_and(|s| s.contains("/>") || s.contains("</"));
        let mut file = File {
            src,
            path,
            has_jsx: path.ends_with(".tsx") || path.ends_with(".jsx") || (path.ends_with(".js") && written()),
            libraries: HashSet::new(),
            exported: HashSet::new(),
        };
        for statement in statements {
            match statement.kind() {
                "import_statement" => file.note_import(*statement),
                "export_statement" if statement.child_by_field_name("source").is_none() => {
                    let clauses = children_of_kind(*statement, "export_clause").into_iter();
                    let specifiers = clauses.flat_map(|c| children_of_kind(c, "export_specifier"));
                    let names = specifiers.filter_map(|s| s.child_by_field_name("name"));
                    file.exported.extend(names.map(|n| text(n, src)));
                    let value = statement.child_by_field_name("value").map(unwrap);
                    file.exported
                        .extend(value.filter(|v| v.kind() == "identifier").map(|v| text(v, src)));
                }
                _ => {}
            }
        }
        file
    }

    fn note_import(&mut self, import: Node) {
        let source = import.child_by_field_name("source").map_or("", |s| text(s, self.src));
        let source = source.trim_matches(['"', '\'']);
        let is_own = source.starts_with(['.', '#', '~', '$']) || source.starts_with("@/");
        for clause in children_of_kind(import, "import_clause") {
            for whole in children_of_kind(clause, "namespace_import") {
                let names = children_of_kind(whole, "identifier");
                self.libraries.extend(names.into_iter().map(|n| text(n, self.src)));
            }
            if is_own {
                continue;
            }
            let default = children_of_kind(clause, "identifier");
            self.libraries.extend(default.into_iter().map(|n| text(n, self.src)));
            let named = children_of_kind(clause, "named_imports").into_iter();
            for specifier in named.flat_map(|n| children_of_kind(n, "import_specifier")) {
                let local = specifier
                    .child_by_field_name("alias")
                    .or_else(|| specifier.child_by_field_name("name"));
                self.libraries.extend(local.map(|n| text(n, self.src)));
            }
        }
    }

    fn held(&self, name: &str, value: Node, is_exported: bool) -> Option<Held> {
        if is_function_value(value) || is_class_value(value) || loads_module(name, value, self.src) {
            return None;
        }
        // Another name of something is no second one: `export const OPTIONS = current`.
        // Only what a library gives has no other name here: a component, or the hook in
        // `export const useAppSelector: TypedUseSelectorHook<State> = useSelector`.
        if value.kind() == "identifier" {
            let is_named = (self.has_jsx && is_component(name)) || (is_exported && is_hook(name));
            return (is_named && self.libraries.contains(text(value, self.src))).then_some(Held::Function);
        }
        if self.holds_function(name, value) {
            return Some(Held::Function);
        }
        (is_exported && !self.is_setting_of_a_page(name)).then_some(Held::Constant)
    }

    /// What a name holds that takes a part of a value, when other files can import it:
    /// `export const { addItem } = cart.actions`, `export const { useOrders } = api`.
    fn held_part(&self, name: &str, value: Node, is_exported: bool) -> Option<Held> {
        if !is_exported || loads_module(name, value, self.src) || self.is_setting_of_a_page(name) {
            return None;
        }
        let taken_from = value.child_by_field_name("property").map_or("", |p| text(p, self.src));
        let is_function = is_hook(name) || taken_from == "actions";
        Some(if is_function { Held::Function } else { Held::Constant })
    }

    fn holds_function(&self, name: &str, value: Node) -> bool {
        match value.kind() {
            "call_expression" => self.makes_function(name, value),
            // `const Dialog = DialogPrimitive.Root`. An enum of the project looks the
            // same (`OrderStatus.Open`), and is imported from the project.
            "member_expression" => {
                let object = value.child_by_field_name("object").filter(|o| o.kind() == "identifier");
                let part = value.child_by_field_name("property").map_or("", |p| text(p, self.src));
                let is_library = object.is_some_and(|o| self.libraries.contains(text(o, self.src)));
                self.has_jsx && is_library && is_component(name) && is_component(part)
            }
            _ => false,
        }
    }

    fn makes_function(&self, name: &str, call: Node) -> bool {
        let Some((object, by)) = called(call, self.src) else {
            return false;
        };
        // ``const Row = styled.tr`...` ``, `` styled(Button)`...` ``
        let is_template = |a: Node| a.kind() == "template_string";
        if call.child_by_field_name("arguments").is_some_and(is_template) {
            return is_component(name) && object.unwrap_or(by) == "styled";
        }
        // `const useCart = create<Cart>()((set) => ({ ... }))`
        if is_hook(name) {
            return true;
        }
        let given: Vec<Node> = arguments(call).into_iter().map(unwrap).collect();
        let is_given_function = given.iter().any(|a| is_function(*a, self.src));
        let is_given_component = given
            .iter()
            .any(|a| a.kind() == "identifier" && is_component(text(*a, self.src)));
        let is_given_one = is_given_function || is_given_component;
        if WRAPPERS.contains(&by) {
            return is_given_one || given.first().is_some_and(|a| a.kind() == "identifier");
        }
        if is_with(by) {
            return is_given_one;
        }
        if (object, by) == (Some("Object"), "assign") {
            return is_component(name) && is_given_component;
        }
        // A wrapper of the project or of a library that nobody knows here.
        let is_free = object.is_none_or(|o| is_component(o) && !OF_THE_LANGUAGE.contains(&o));
        let is_maker = by.starts_with("create") || by.starts_with("define") || !by.starts_with(char::is_alphabetic);
        self.has_jsx && is_component(name) && is_free && !is_maker && is_given_one
    }

    fn is_setting_of_a_page(&self, name: &str) -> bool {
        let file = self.path.rsplit('/').next().unwrap_or(self.path);
        // Each story is one, and there are hundreds of them.
        if file.contains(".stories.") {
            return true;
        }
        let stem = file.split('.').next().unwrap_or(file).trim_start_matches('+');
        let is_page = matches!(stem, "page" | "layout" | "route" | "template" | "middleware" | "server")
            || self.path.starts_with("pages/")
            || self.path.contains("/pages/");
        is_page && SETTINGS_OF_A_PAGE.contains(&name)
    }
}

/// True for a `const` declaration.
fn is_const(declaration: Node, src: &[u8]) -> bool {
    let kind = declaration.child_by_field_name("kind");
    declaration.kind() == "lexical_declaration" && kind.is_some_and(|k| text(k, src) == "const")
}

/// Something that is called: a function, or what a wrapper makes of one.
fn is_function(value: Node, src: &[u8]) -> bool {
    is_function_value(value) || (value.kind() == "call_expression" && wraps_a_function(value, src))
}

/// What a call calls, and the first name in front of it: (`React`, `memo`). For a call
/// of what a call gives (`connect(state)(Card)`) it is the first of them.
pub(super) fn called<'s>(call: Node, src: &'s [u8]) -> Option<(Option<&'s str>, &'s str)> {
    let mut callee = unwrap(function_of(call)?);
    while callee.kind() == "call_expression" {
        callee = unwrap(function_of(callee)?);
    }
    match callee.kind() {
        "identifier" => Some((None, text(callee, src))),
        "member_expression" => {
            let name = text(callee.child_by_field_name("property")?, src);
            let mut object = unwrap(callee.child_by_field_name("object")?);
            while let Some(inner) = object.child_by_field_name("object").or_else(|| function_of(object)) {
                object = unwrap(inner);
            }
            Some((Some(text(object, src)), name))
        }
        _ => None,
    }
}

/// `withAuth`: by habit a function that is given a component or a handler.
fn is_with(name: &str) -> bool {
    name.strip_prefix("with")
        .is_some_and(|rest| rest.starts_with(char::is_uppercase))
}

/// `Card`, `H1`, and not `MAX_ITEMS`.
pub(super) fn is_component(name: &str) -> bool {
    let is_short = name.len() <= 2 && !name.contains('_');
    name.starts_with(char::is_uppercase) && (is_short || name.contains(char::is_lowercase))
}
