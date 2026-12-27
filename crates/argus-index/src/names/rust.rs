//! The types that Rust writes: of parameters, of `let`, of fields, of what
//! functions return.
//!
//! A variable of Rust keeps its type and is bound from its `let` on, so one walk
//! in the order of the source knows at each call what a name stands for. Names of
//! types are written with the path that a `use` gives them, so that the resolver has
//! no need of the `use`s of types ([`super::rust_uses`]). The same walk tells what a
//! `use` in a function brings in for the calls there, and which types a declaration
//! names ([`crate::type_uses`]).

use super::rust_uses;
use super::types::{FileTypes, Type, Types, OPEN};
use super::{children, has_token, Ask, Use};
use crate::type_uses;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Types that give way to what they point to: `store.load()` is the same for a
/// `Store` and an `Arc<Store>`.
const POINTERS: &[&str] = &[
    "Arc",
    "Box",
    "Cow",
    "LazyCell",
    "LazyLock",
    "ManuallyDrop",
    "MappedMutexGuard",
    "MutexGuard",
    "OwnedMutexGuard",
    "OwnedRwLockReadGuard",
    "OwnedRwLockWriteGuard",
    "Pin",
    "Rc",
    "Ref",
    "RefMut",
    "RwLockReadGuard",
    "RwLockWriteGuard",
];

const LOCKS: &[&str] = &["Mutex", "RwLock", "RefCell", "OnceLock", "OnceCell"];

const LISTS: &[&str] = &[
    "BTreeSet",
    "BinaryHeap",
    "HashSet",
    "IndexSet",
    "LinkedList",
    "SmallVec",
    "Vec",
    "VecDeque",
];

/// Traits that stand for what goes through a list. What they give is a binding
/// (`Iterator<Item = Store>`) or an argument.
const GO_THROUGH: &[&str] = &[
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "IntoIterator",
    "Iterator",
    "Stream",
];

const MAPS: &[&str] = &["BTreeMap", "DashMap", "HashMap", "IndexMap"];

const LATER: &[&str] = &["BoxFuture", "Future", "JoinHandle", "LocalBoxFuture"];

/// Names that every file has, or that are traits of the language: no type of a
/// repository, unless the file defines or imports one of that name.
const PLAIN: &[&str] = &[
    "AsMut",
    "AsRef",
    "Borrow",
    "Debug",
    "Default",
    "Deref",
    "Display",
    "Drop",
    "Error",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "Into",
    "PhantomData",
    "String",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Weak",
];

/// Bounds that say nothing about the methods a value is used for.
const MARKERS: &[&str] = &[
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Deserialize",
    "DeserializeOwned",
    "Display",
    "Eq",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Send",
    "Serialize",
    "Sized",
    "Sync",
    "Unpin",
];

/// Libraries that most repositories use. Their types are written with their path,
/// so that none of the repository is taken for them, and what their functions give
/// is not asked for, since nothing of a library is read.
const LIBRARIES: &[&str] = &[
    "alloc",
    "anyhow",
    "axum",
    "bytes",
    "chrono",
    "clap",
    "core",
    "crossterm",
    "futures",
    "http",
    "hyper",
    "rand",
    "ratatui",
    "regex",
    "reqwest",
    "rusqlite",
    "serde",
    "serde_json",
    "serde_yaml",
    "sqlx",
    "std",
    "tempfile",
    "tokio",
    "tokio_util",
    "toml",
    "tracing",
    "tree_sitter",
    "url",
    "uuid",
    "wiremock",
];

/// Methods that a value has from the language, whatever its type, or that only an
/// `Option`, a `Result` or an iterator has. They call no function of a repository, so
/// the type of the value is not asked for. (The resolver takes none for them either.)
const OF_THE_LANGUAGE: &[&str] = &[
    "and_then",
    "as_deref",
    "as_deref_mut",
    "clone",
    "cloned",
    "collect",
    "copied",
    "expect",
    "filter_map",
    "flat_map",
    "into",
    "is_err",
    "is_none",
    "is_none_or",
    "is_ok",
    "is_ok_and",
    "is_some",
    "is_some_and",
    "map_err",
    "ok_or",
    "ok_or_else",
    "to_owned",
    "to_string",
    "try_into",
    "unwrap",
    "unwrap_err",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// Macros whose arguments are expressions and bind nothing.
const PLAIN_MACROS: &[&str] = &[
    "anyhow",
    "assert",
    "assert_eq",
    "assert_ne",
    "bail",
    "debug",
    "debug_assert",
    "debug_assert_eq",
    "ensure",
    "eprint",
    "eprintln",
    "error",
    "format",
    "info",
    "json",
    "panic",
    "print",
    "println",
    "trace",
    "unreachable",
    "vec",
    "warn",
    "write",
    "writeln",
];

/// Macros that never go on to what is behind them.
const ENDS: &[&str] = &["bail", "panic", "todo", "unimplemented", "unreachable"];

/// Deepest nesting that is followed.
const MAX_DEPTH: usize = 300;
/// Longest chain of calls whose first name is looked for.
const MAX_CHAIN: usize = 24;

/// A call on something that starts with a variable.
pub(crate) struct Receiver<'s> {
    /// Byte offset of the called name.
    pub call: usize,
    /// Byte offset of the variable, and its name.
    first: usize,
    pub name: &'s str,
}

/// A call whose first name a `use` brings in that the resolver is told of in no other
/// way: one in the function itself, or one of a type that is called (`OrderId(7)`).
pub(crate) struct Brought<'s> {
    /// Byte offset of the called name.
    pub call: usize,
    /// The first name: `store` of `store::open()`, `open` of `open()`.
    pub name: &'s str,
    /// The path that the `use` gives it. It ends with `::*` for a name that the function
    /// has from there or from the module around it, and is "" where two can have it.
    pub path: String,
}

/// A type that a declaration names.
pub(crate) struct NamedType {
    /// Byte offset of the name of the function or the type that names it.
    pub owner: usize,
    /// `Order` for one of the file, and `crate::model::Order` for one that is imported.
    pub path: String,
    pub line: i64,
}

/// What [`read`] finds.
pub(crate) struct Read<'s> {
    pub types: FileTypes,
    /// The calls on variables.
    pub receivers: Vec<Receiver<'s>>,
    pub brought: Vec<Brought<'s>>,
    pub named: Vec<NamedType>,
}

/// The types of one file, and what is known of the names that its `calls` start with,
/// which are byte offsets of called names. Definitions are told by the byte offsets of
/// their names.
pub(crate) fn read<'s>(src: &'s [u8], root: Node, calls: &HashSet<usize>) -> Read<'s> {
    let mut walk = Walk {
        src,
        calls,
        types: Types::with_methods(given),
        items: Vec::new(),
        generics: Vec::new(),
        variables: vec![HashMap::new()],
        this: Type::Unknown,
        elsewhere: HashMap::new(),
        variants: HashMap::new(),
        receivers: Vec::new(),
        brought: Vec::new(),
        named: Vec::new(),
        depth: 0,
        open: Vec::new(),
    };
    walk.enter(root, true);
    for n in children(root) {
        walk.node(n);
    }
    Read {
        types: walk.types.finish(),
        receivers: walk.receivers,
        brought: walk.brought,
        named: walk.named,
    }
}

/// The calls as the questions [`FileTypes::facts`] answers. `owner` gives the symbol
/// and the line of a call.
pub(crate) fn asks(types: &FileTypes, receivers: Vec<Receiver>, owner: impl Fn(usize) -> (String, i64)) -> Vec<Ask> {
    // `store.unwrap().load()` is two calls on one name, and only the second is one
    // on what the name holds.
    let known: HashSet<usize> = receivers
        .iter()
        .filter(|r| types.has_receiver(r.call))
        .map(|r| r.first)
        .collect();
    receivers
        .into_iter()
        .filter(|r| types.has_receiver(r.call) || !known.contains(&r.first))
        .map(|r| {
            let (owner, line) = owner(r.call);
            Ask {
                at: r.call,
                owner,
                name: r.name.to_string(),
                line,
                used: Use::Receiver { typed: true },
            }
        })
        .collect()
}

/// What a name of the file or of a module in it is defined as.
#[derive(Clone)]
enum Item<'t> {
    Type(Node<'t>),
    /// The byte offsets of the names: one for each `#[cfg]`.
    Function(Vec<usize>),
    /// A `static` or a `const`.
    Value(Node<'t>),
    Module,
    /// Two types of one name.
    Several,
}

/// The names that a file, a module or a block defines and imports.
#[derive(Default)]
struct Items<'s, 't> {
    defined: HashMap<&'s str, Item<'t>>,
    /// Name -> the path it is imported from.
    imported: HashMap<&'s str, String>,
    /// Those of them that `#[cfg]` imports from one path or another.
    several: HashSet<&'s str>,
    /// The modules of which everything is imported.
    globs: Vec<String>,
    is_module: bool,
    /// The resolver is told what is imported here ([`rust_uses::sites`]): a file or a
    /// `mod` in one, and nothing in a function.
    is_told: bool,
    /// A module that does not see what is around it.
    closed: bool,
}

impl Items<'_, '_> {
    /// Whether a path means something else in a module further in: `super::store::Order`,
    /// `store::Order` beside a `mod store;`.
    fn is_near(&self, path: &str) -> bool {
        let first = path.split("::").next().unwrap_or(path);
        matches!(first, "self" | "super") || self.defined.contains_key(first) || self.imported.contains_key(first)
    }
}

struct Walk<'s, 't, 'c> {
    src: &'s [u8],
    calls: &'c HashSet<usize>,
    types: Types<'s>,
    items: Vec<Items<'s, 't>>,
    generics: Vec<HashMap<&'s str, Type<'s>>>,
    variables: Vec<HashMap<&'s str, Type<'s>>>,
    /// `Self`
    this: Type<'s>,
    /// The types of other files that have an `impl` here.
    elsewhere: HashMap<&'s str, usize>,
    /// (enum, name) -> a variant, which is a class with the fields of it.
    variants: HashMap<(usize, &'s str), usize>,
    receivers: Vec<Receiver<'s>>,
    brought: Vec<Brought<'s>>,
    named: Vec<NamedType>,
    depth: usize,
    /// The aliases whose types are being read.
    open: Vec<usize>,
}

impl<'s, 't> Walk<'s, 't, '_> {
    fn text(&self, node: Node) -> &'s str {
        std::str::from_utf8(&self.src[node.byte_range()]).unwrap_or("")
    }

    fn name_of(&self, node: Node<'t>) -> Option<(usize, &'s str)> {
        let name = node.child_by_field_name("name")?;
        Some((name.start_byte(), self.text(name)))
    }

    // -----------------------------------------------------------------------
    // What the file defines
    // -----------------------------------------------------------------------

    /// Opens the scope of the items that are written directly in `list`.
    fn enter(&mut self, list: Node<'t>, is_module: bool) {
        let mut items = Items {
            is_module,
            is_told: is_module && self.items.iter().all(|around| around.is_told),
            closed: is_module && !self.items.is_empty(),
            ..Items::default()
        };
        let all = children(list);
        for n in &all {
            if n.kind() == "use_declaration" {
                if let Some(argument) = n.child_by_field_name("argument") {
                    self.import(argument, &mut items);
                }
                continue;
            }
            let Some((at, name)) = self.name_of(*n) else { continue };
            let item = match n.kind() {
                "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item" => Item::Type(*n),
                "function_item" => Item::Function(vec![at]),
                "static_item" | "const_item" => Item::Value(*n),
                "mod_item" => Item::Module,
                _ => continue,
            };
            let both = match (items.defined.remove(name), item) {
                (None, item) => item,
                (Some(Item::Function(mut seen)), Item::Function(more)) => {
                    seen.extend(more);
                    Item::Function(seen)
                }
                _ => Item::Several,
            };
            items.defined.insert(name, both);
        }
        self.items.push(items);
        for n in all {
            self.declare(n);
        }
    }

    /// Reads a `use`.
    fn import(&self, argument: Node<'t>, items: &mut Items<'s, 't>) {
        for (name, path) in rust_uses::names(argument, self.src) {
            match name {
                "*" => {
                    // `use super::*` in the tests of a file.
                    if path == "super" {
                        items.closed = false;
                    }
                    items.globs.push(path);
                }
                name if name != path => {
                    if items.imported.get(name).is_some_and(|other| *other != path) {
                        items.several.insert(name);
                    }
                    items.imported.insert(name, path);
                }
                _ => {}
            }
        }
    }

    /// Notes the fields and the methods of a type.
    fn declare(&mut self, node: Node<'t>) {
        match node.kind() {
            "struct_item" | "union_item" => {
                if let Some((id, name)) = self.name_of(node) {
                    self.types.class(id, name);
                    self.with_generics(node, |walk| {
                        walk.fields(node, id);
                        walk.note_types(id, node);
                    });
                }
            }
            "enum_item" => {
                let Some((id, name)) = self.name_of(node) else { return };
                self.types.class(id, name);
                let variants = node.child_by_field_name("body").map(children).unwrap_or_default();
                self.with_generics(node, |walk| {
                    walk.note_types(id, node);
                    for variant in variants.into_iter().filter(|v| v.kind() == "enum_variant") {
                        if let Some((at, name)) = walk.name_of(variant) {
                            walk.variants.insert((id, name), at);
                            walk.types.class(at, "");
                            walk.fields(variant, at);
                        }
                    }
                });
            }
            "type_item" => {
                if let Some((id, _)) = self.name_of(node) {
                    self.with_generics(node, |walk| walk.note_types(id, node));
                }
            }
            "trait_item" => {
                if let Some((id, name)) = self.name_of(node) {
                    self.types.class(id, name);
                    self.methods(node, id);
                }
            }
            "impl_item" => {
                if let Some(id) = self.with_generics(node, |walk| walk.implemented(node)) {
                    self.methods(node, id);
                }
            }
            _ => {}
        }
    }

    fn fields(&mut self, node: Node<'t>, class: usize) {
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        if body.kind() == "ordered_field_declaration_list" {
            let written: Vec<Node> = body.children_by_field_name("type", &mut body.walk()).collect();
            for (i, written) in written.into_iter().enumerate() {
                // More than a few are no wrapper of something.
                if let Some(place) = ["0", "1", "2", "3"].get(i) {
                    let of = self.written(written);
                    self.types.field(class, place, line(written), of, true);
                }
            }
            return;
        }
        for field in children(body) {
            if let (Some((_, name)), Some(written)) = (self.name_of(field), field.child_by_field_name("type")) {
                let of = self.written(written);
                self.types.field(class, name, line(field), of, true);
            }
        }
    }

    fn methods(&mut self, node: Node<'t>, class: usize) {
        for n in node.child_by_field_name("body").map(children).unwrap_or_default() {
            if matches!(n.kind(), "function_item" | "function_signature_item") {
                if let Some((at, name)) = self.name_of(n) {
                    self.types.method(class, name, at);
                }
            }
        }
    }

    /// The class that an `impl` is for. One of another file gets a class here too, so
    /// that the methods in the block are known.
    fn implemented(&mut self, node: Node<'t>) -> Option<usize> {
        let mut of = node.child_by_field_name("type")?;
        while let Some(inner) = of.child_by_field_name("type").filter(|_| of.kind() != "array_type") {
            of = inner;
        }
        let name = match of.kind() {
            "type_identifier" => self.text(of),
            "scoped_type_identifier" => self.name_of(of)?.1,
            _ => return None,
        };
        if of.kind() == "type_identifier" {
            if self.generic(name).is_some() {
                return None;
            }
            if let Some(Item::Type(defined)) = self.item(name) {
                return self.name_of(defined).map(|(id, _)| id);
            }
        }
        let id = *self.elsewhere.entry(name).or_insert(of.start_byte());
        self.types.class(id, name);
        Some(id)
    }

    /// Runs `inside` with the type parameters of `node`: each is the trait it is
    /// bound to.
    fn with_generics<T>(&mut self, node: Node<'t>, inside: impl FnOnce(&mut Self) -> T) -> T {
        let mut bounds: Vec<(&'s str, Vec<Node<'t>>)> = Vec::new();
        for p in node
            .child_by_field_name("type_parameters")
            .map(children)
            .unwrap_or_default()
        {
            if let Some((_, name)) = self.name_of(p).filter(|_| p.kind() == "type_parameter") {
                bounds.push((name, p.child_by_field_name("bounds").map(children).unwrap_or_default()));
            }
        }
        for clause in children(node).into_iter().filter(|n| n.kind() == "where_clause") {
            for p in children(clause) {
                let name = p.child_by_field_name("left").map_or("", |left| self.text(left));
                let more = p.child_by_field_name("bounds").map(children).unwrap_or_default();
                if let Some((_, seen)) = bounds.iter_mut().find(|(n, _)| *n == name) {
                    seen.extend(more);
                }
            }
        }
        // A bound can name another parameter: it is no type of that name.
        self.generics
            .push(bounds.iter().map(|(name, _)| (*name, Type::Unknown)).collect());
        for (name, bounds) in bounds {
            let of = self.bounded(&bounds);
            if let Some(known) = self.generics.last_mut() {
                known.insert(name, of);
            }
        }
        let result = inside(self);
        self.generics.pop();
        result
    }

    /// The one trait of several bounds that has the methods.
    fn bounded(&mut self, bounds: &[Node<'t>]) -> Type<'s> {
        let says = |n: &&Node<'t>| {
            !matches!(n.kind(), "lifetime" | "removed_trait_bound" | "use_bounds")
                && !MARKERS.contains(&last(without_arguments(self.text(**n))))
        };
        let mut traits = bounds.iter().filter(says);
        match (traits.next().copied(), traits.next()) {
            (Some(only), None) => self.written(only),
            _ => Type::Unknown,
        }
    }

    fn generic(&self, name: &str) -> Option<Type<'s>> {
        self.generics.iter().rev().find_map(|g| g.get(name)).cloned()
    }

    fn item(&self, name: &str) -> Option<Item<'t>> {
        for items in self.items.iter().rev() {
            if let Some(found) = items.defined.get(name) {
                return Some(found.clone());
            }
            if items.closed || items.imported.contains_key(name) {
                return None;
            }
        }
        None
    }

    /// The path that a `use` gives a name, as code at this place can write it.
    fn imported(&self, name: &str) -> Option<Cow<'_, str>> {
        let mut levels = 0;
        for items in self.items.iter().rev() {
            if let Some(path) = items.imported.get(name) {
                // What `use super::store::Order` brings into the file is `super::Order`
                // for its tests with their `use super::*`.
                return Some(match levels > 0 && items.is_near(path) {
                    true => Cow::Owned(format!("{}{name}", "super::".repeat(levels))),
                    false => Cow::Borrowed(path),
                });
            }
            if items.closed || items.defined.contains_key(name) {
                return None;
            }
            levels += usize::from(items.is_module);
        }
        None
    }

    /// Notes the types that a declaration names in its parameters, its result, its fields
    /// and its bounds.
    fn note_types(&mut self, owner: usize, declaration: Node<'t>) {
        for name in type_uses::names_of_rust(declaration) {
            if let Some(path) = self.type_path(name) {
                let line = line(name);
                self.named.push(NamedType { owner, path, line });
            }
        }
    }

    /// The path of a type that the repository can have. `None` where a `use store::*` in
    /// the function itself can bring in the name.
    fn type_path(&self, node: Node<'t>) -> Option<String> {
        if node.kind() == "scoped_type_identifier" {
            return self.path(node).filter(|path| !is_of_library(path));
        }
        let name = self.text(node);
        if matches!(name, "Self" | "_") || self.generic(name).is_some() {
            return None;
        }
        let has_name = |items: &Items| items.defined.contains_key(name) || items.imported.contains_key(name);
        let mut near = self.items.iter().rev().take_while(|items| !items.is_told);
        if near
            .find(|items| has_name(items) || !items.globs.is_empty())
            .is_some_and(|items| !has_name(items) || items.several.contains(name))
        {
            return None;
        }
        match (self.item(name), self.imported(name)) {
            (Some(Item::Type(_) | Item::Several), _) => Some(name.to_string()),
            (Some(_), _) => None,
            (None, Some(path)) => (!is_of_library(&path)).then(|| path.into_owned()),
            (None, None) => (!is_of_language(name)).then(|| name.to_string()),
        }
    }

    // -----------------------------------------------------------------------
    // Types as they are written
    // -----------------------------------------------------------------------

    fn written(&mut self, node: Node<'t>) -> Type<'s> {
        self.deeper(|walk| walk.written_at(node))
    }

    fn written_at(&mut self, node: Node<'t>) -> Type<'s> {
        match node.kind() {
            "reference_type" => match node.child_by_field_name("type") {
                Some(inner) => self.written(inner),
                None => Type::Unknown,
            },
            "type_identifier" | "scoped_type_identifier" | "identifier" | "scoped_identifier" => self.named(node),
            "generic_type" | "generic_type_with_turbofish" => self.applied(node),
            "dynamic_type" | "abstract_type" => match node.child_by_field_name("trait") {
                Some(bounds) => self.bounded(&[bounds]),
                None => Type::Unknown,
            },
            "bounded_type" => {
                let mut bounds = Vec::new();
                let mut stack = vec![node];
                while let Some(n) = stack.pop() {
                    match n.kind() {
                        "bounded_type" => stack.extend(children(n)),
                        "dynamic_type" | "abstract_type" => stack.extend(n.child_by_field_name("trait")),
                        _ => bounds.push(n),
                    }
                }
                self.bounded(&bounds)
            }
            "array_type" => match node.child_by_field_name("element") {
                Some(element) => Type::In("Vec", Box::new(self.written(element))),
                None => Type::Unknown,
            },
            "tuple_type" => Type::Tuple(children(node).into_iter().map(|n| self.written(n)).collect()),
            _ => Type::Unknown,
        }
    }

    /// A type with arguments: what it holds, when it is one of the language.
    fn applied(&mut self, node: Node<'t>) -> Type<'s> {
        let Some(of) = node.child_by_field_name("type").or(node.named_child(0)) else {
            return Type::Unknown;
        };
        let name = match self.imported(self.text(of)) {
            // `use crate::error::Result as ShopResult`
            Some(path) if last(&path) == "Result" => "Result",
            _ => last(self.text(of)),
        };
        if self.is_own(of, name) {
            return self.named(of);
        }
        let arguments = node
            .child_by_field_name("type_arguments")
            .map(children)
            .unwrap_or_default();
        let is_type = |n: &&Node| !matches!(n.kind(), "lifetime" | "type_binding" | "block");
        let mut types = arguments.iter().filter(is_type);
        let first = types.next().copied();
        let holds = |walk: &mut Self, name: &'static str, inner: Option<Node<'t>>| match inner {
            Some(inner) => Type::In(name, Box::new(walk.written(inner))),
            None => Type::Unknown,
        };
        if POINTERS.contains(&name) {
            return first.map_or(Type::Unknown, |first| self.written(first));
        }
        if let Some(lock) = LOCKS.iter().find(|l| **l == name) {
            return holds(self, lock, first);
        }
        if matches!(name, "Option" | "Result") {
            let wrapper = if name == "Option" { "Option" } else { "Result" };
            return holds(self, wrapper, first);
        }
        if LISTS.contains(&name) {
            return holds(self, "Vec", first);
        }
        if MAPS.contains(&name) {
            return holds(self, "Map", types.next().copied());
        }
        let binding = arguments
            .iter()
            .find(|n| n.kind() == "type_binding")
            .and_then(|n| n.child_by_field_name("type"));
        if GO_THROUGH.contains(&name) {
            return holds(self, "Vec", binding);
        }
        if LATER.contains(&name) {
            return holds(self, "Future", binding.or(first));
        }
        self.named(of)
    }

    /// Whether the name of a type is one that the repository has itself.
    fn is_own(&self, node: Node<'t>, name: &str) -> bool {
        if node.kind().starts_with("scoped") {
            return false;
        }
        match self.item(name) {
            Some(Item::Type(defined)) => defined.kind() != "type_item",
            Some(Item::Several) => true,
            _ => self.imported(name).is_some_and(|path| {
                let root = path.split("::").next().unwrap_or("");
                matches!(root, "crate" | "self" | "super") && name != "Result"
            }),
        }
    }

    /// The type of this name or path.
    fn named(&mut self, node: Node<'t>) -> Type<'s> {
        if node.kind().starts_with("scoped") {
            return match self.path(node) {
                Some(path) => self.at_path(path),
                None => Type::Unknown,
            };
        }
        let name = self.text(node);
        if name == "Self" {
            return self.this.clone();
        }
        // `Vec<_>`
        if name == "_" {
            return Type::Unknown;
        }
        if let Some(bound) = self.generic(name) {
            return bound;
        }
        match self.item(name) {
            Some(Item::Type(defined)) if defined.kind() == "type_item" => {
                let written = defined.child_by_field_name("type");
                match written.filter(|_| defined.child_by_field_name("type_parameters").is_none()) {
                    // One that is made of itself is no type: `type Tree = Vec<Tree>`.
                    Some(written) if !self.open.contains(&defined.id()) => {
                        self.open.push(defined.id());
                        let found = self.written(written);
                        self.open.pop();
                        found
                    }
                    _ => Type::Unknown,
                }
            }
            Some(Item::Type(defined)) => match self.name_of(defined) {
                Some((id, name)) => Type::Own(id, name),
                None => Type::Unknown,
            },
            Some(Item::Several) => Type::Named(name.to_string()),
            Some(_) => Type::Unknown,
            None => match self.imported(name) {
                Some(path) => {
                    let path = path.into_owned();
                    self.at_path(path)
                }
                None if is_of_language(name) => Type::Unknown,
                None => Type::Named(name.to_string()),
            },
        }
    }

    /// A path with what its first name is imported from.
    fn path(&self, node: Node<'t>) -> Option<String> {
        let written: String = self.text(node).split_whitespace().collect();
        let (first, rest) = written.split_once("::")?;
        if written.contains(['<', '[', '$']) || first == "Self" || self.generic(first).is_some() {
            return None;
        }
        Some(match (self.item(first), self.imported(first)) {
            (Some(Item::Module), _) => format!("self::{written}"),
            (_, Some(from)) => format!("{from}::{rest}"),
            _ => written,
        })
    }

    fn at_path(&mut self, path: String) -> Type<'s> {
        let name = last(&path);
        let of_library = is_of_language(name) && is_of_library(&path);
        // `crate::error::Result` without arguments does not say what is in it.
        match of_library || name == "Result" {
            true => Type::Unknown,
            false => Type::Named(path),
        }
    }

    // -----------------------------------------------------------------------
    // The types of values
    // -----------------------------------------------------------------------

    fn value(&mut self, node: Node<'t>) -> Type<'s> {
        self.deeper(|walk| walk.value_at(node))
    }

    fn value_at(&mut self, node: Node<'t>) -> Type<'s> {
        let first = |node: Node<'t>| children(node).into_iter().find(|n| !n.is_extra());
        match node.kind() {
            "identifier" => self.variable(self.text(node)),
            "self" => self.this.clone(),
            "reference_expression" => match node.child_by_field_name("value") {
                Some(inner) => self.value(inner),
                None => Type::Unknown,
            },
            "parenthesized_expression" => first(node).map_or(Type::Unknown, |n| self.value(n)),
            "unary_expression" if has_token(node, "*") => first(node).map_or(Type::Unknown, |n| self.value(n)),
            "try_expression" => first(node).map_or(Type::Unknown, |n| self.value(n).result("?")),
            "await_expression" => first(node).map_or(Type::Unknown, |n| self.value(n).result("await")),
            "type_cast_expression" => match node.child_by_field_name("type") {
                Some(written) => self.written(written),
                None => Type::Unknown,
            },
            "struct_expression" => match node.child_by_field_name("name") {
                Some(name) => self.made(name),
                None => Type::Unknown,
            },
            "field_expression" => match (node.child_by_field_name("value"), node.child_by_field_name("field")) {
                (Some(of), Some(field)) => {
                    let field = self.text(field);
                    self.value(of).field(field)
                }
                _ => Type::Unknown,
            },
            "index_expression" => match children(node)[..] {
                [list, place, ..] if place.kind() != "range_expression" => self.value(list).result("index"),
                [list, ..] => self.value(list),
                _ => Type::Unknown,
            },
            "tuple_expression" => Type::Tuple(children(node).into_iter().map(|n| self.value(n)).collect()),
            "call_expression" => self.called(node),
            "block" | "unsafe_block" => self.last_of(node),
            "if_expression" => {
                let mut both = Vec::new();
                self.within(|walk| {
                    if let Some(condition) = node.child_by_field_name("condition") {
                        walk.bind_conditions(condition);
                    }
                    let then = node.child_by_field_name("consequence");
                    both.push(then.map_or(Type::Unknown, |n| walk.value(n)));
                });
                let other = node.child_by_field_name("alternative").and_then(first);
                both.push(other.map_or(Type::Unknown, |n| self.value(n)));
                Type::OneOf(both)
            }
            "match_expression" => {
                let of = node
                    .child_by_field_name("value")
                    .map_or(Type::Unknown, |n| self.value(n));
                let of = self.types.kept(of);
                let arms = node.child_by_field_name("body").map(children).unwrap_or_default();
                let arms = arms.into_iter().filter(|a| a.kind() == "match_arm");
                Type::OneOf(
                    arms.map(|arm| {
                        self.within(|walk| {
                            walk.bind_arm(arm, &of);
                            let value = arm.child_by_field_name("value");
                            value.map_or(Type::Unknown, |n| walk.value(n))
                        })
                    })
                    .collect(),
                )
            }
            "return_expression" | "break_expression" | "continue_expression" => Type::Nothing,
            "macro_invocation" => {
                let name = node.child_by_field_name("macro").map_or("", |n| last(self.text(n)));
                match ENDS.contains(&name) {
                    true => Type::Nothing,
                    false => Type::Unknown,
                }
            }
            _ => Type::Unknown,
        }
    }

    fn variable(&self, name: &str) -> Type<'s> {
        self.variables
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .cloned()
            .unwrap_or(Type::Unknown)
    }

    /// What a block ends with.
    fn last_of(&mut self, block: Node<'t>) -> Type<'s> {
        let all = children(block);
        let Some(end) = all.last().copied() else {
            return Type::Unknown;
        };
        if matches!(end.kind(), "block" | "unsafe_block") && block.kind() != "block" {
            return self.last_of(end);
        }
        self.within(|walk| {
            for n in all.iter().filter(|n| n.kind() == "let_declaration") {
                walk.bind_let(*n);
            }
            match end.kind() {
                // `return x;`, `panic!()`
                "expression_statement" => {
                    let of = children(end).first().map_or(Type::Unknown, |n| walk.value(*n));
                    match of {
                        Type::Nothing => of,
                        _ if has_token(end, ";") => Type::Unknown,
                        _ => of,
                    }
                }
                _ => walk.value(end),
            }
        })
    }

    /// The type of `Store { .. }`: a struct, or the enum of `Shape::Circle { .. }`.
    fn made(&mut self, name: Node<'t>) -> Type<'s> {
        let of_enum = name
            .child_by_field_name("path")
            .filter(|path| is_type_name(last(without_arguments(self.text(*path)))));
        self.written(of_enum.unwrap_or(name))
    }

    /// The type of what a call gives.
    fn called(&mut self, call: Node<'t>) -> Type<'s> {
        let Some(mut function) = call.child_by_field_name("function") else {
            return Type::Unknown;
        };
        let argument = call.child_by_field_name("arguments").and_then(|a| a.named_child(0));
        let mut asked_for = None;
        if function.kind() == "generic_function" {
            asked_for = function
                .child_by_field_name("type_arguments")
                .and_then(|a| children(a).first().copied());
            let Some(inner) = function.child_by_field_name("function") else {
                return Type::Unknown;
            };
            function = inner;
        }
        match function.kind() {
            "field_expression" => {
                let (Some(of), Some(method)) = (
                    function.child_by_field_name("value"),
                    function.child_by_field_name("field"),
                ) else {
                    return Type::Unknown;
                };
                let method = self.text(method);
                match (method, asked_for) {
                    // `stores.collect::<Vec<Store>>()`
                    ("collect" | "into", Some(written)) => self.written(written),
                    ("parse" | "downcast", Some(written)) => Type::In("Result", Box::new(self.written(written))),
                    ("downcast_ref" | "downcast_mut", Some(written)) => {
                        Type::In("Option", Box::new(self.written(written)))
                    }
                    _ => self.value(of).result(method),
                }
            }
            "identifier" => {
                let name = self.text(function);
                let mut holds = |wrapper| match argument {
                    Some(argument) => Type::In(wrapper, Box::new(self.value(argument))),
                    None => Type::Unknown,
                };
                match name {
                    "Some" => return holds("Option"),
                    "Ok" => return holds("Result"),
                    "Err" => return Type::Nothing,
                    "Self" => return self.this.clone(),
                    _ => {}
                }
                if self.variables.iter().any(|scope| scope.contains_key(name)) {
                    return Type::Unknown;
                }
                match self.item(name) {
                    Some(Item::Function(nodes)) => Type::OneOf(nodes.into_iter().map(Type::Call).collect()),
                    // `struct Id(Store)`
                    Some(Item::Type(_)) => self.named(function),
                    Some(_) => Type::Unknown,
                    None if is_type_name(name) => Type::Unknown,
                    None => match self.imported(name) {
                        Some(path) if is_of_library(&path) => Type::Unknown,
                        Some(path) => Type::Returned(path.into_owned()),
                        None => Type::Returned(name.to_string()),
                    },
                }
            }
            "scoped_identifier" => self.called_at_path(function, argument),
            _ => Type::Unknown,
        }
    }

    /// `Store::open(path)`, `store::open(path)`, `Shape::Circle(radius)`
    fn called_at_path(&mut self, function: Node<'t>, argument: Option<Node<'t>>) -> Type<'s> {
        let (Some(path), Some((_, name))) = (function.child_by_field_name("path"), self.name_of(function)) else {
            return Type::Unknown;
        };
        let of = last(without_arguments(self.text(path)));
        if !is_type_name(of) {
            return match self.path(function) {
                Some(path) if !is_of_library(&path) => Type::Returned(path),
                _ => Type::Unknown,
            };
        }
        if is_type_name(name) {
            return self.written(path);
        }
        let of_argument = |walk: &mut Self| argument.map_or(Type::Unknown, |n| walk.value(n));
        let inner = path.child_by_field_name("type").unwrap_or(path);
        if !self.is_own(inner, of) {
            if POINTERS.contains(&of) {
                return match name {
                    "new" | "clone" | "from" | "pin" => of_argument(self),
                    _ => Type::Unknown,
                };
            }
            if let Some(lock) = LOCKS.iter().find(|l| **l == of).filter(|_| name == "new") {
                return Type::In(lock, Box::new(of_argument(self)));
            }
        }
        self.written(path).result(name)
    }

    // -----------------------------------------------------------------------
    // What names stand for
    // -----------------------------------------------------------------------

    fn bind_let(&mut self, node: Node<'t>) {
        let Some(pattern) = node.child_by_field_name("pattern") else {
            return;
        };
        let of = match (node.child_by_field_name("type"), node.child_by_field_name("value")) {
            (Some(written), _) => self.written(written),
            (None, Some(value)) => self.value(value),
            (None, None) => Type::Unknown,
        };
        self.bind(pattern, of);
    }

    /// `if let Some(store) = find() && store.is_open()`
    fn bind_conditions(&mut self, condition: Node<'t>) {
        match condition.kind() {
            "let_condition" => self.bind_let(condition),
            "let_chain" => children(condition).into_iter().for_each(|n| self.bind_conditions(n)),
            _ => {}
        }
    }

    fn bind_arm(&mut self, arm: Node<'t>, of: &Type<'s>) {
        let Some(pattern) = arm.child_by_field_name("pattern") else {
            return;
        };
        if let Some(inner) = children(pattern).first() {
            self.bind(*inner, of.clone());
        }
        if let Some(condition) = pattern.child_by_field_name("condition") {
            self.bind_conditions(condition);
        }
    }

    fn bind(&mut self, pattern: Node<'t>, of: Type<'s>) {
        let of = self.types.kept(of);
        let mut found: Vec<(&'s str, Type<'s>)> = Vec::new();
        self.pattern(pattern, of, &mut found);
        let mut names: HashMap<&'s str, Type<'s>> = HashMap::new();
        for (name, of) in found {
            // `A(x) | B(x)`
            let of = match names.remove(name) {
                Some(seen) => Type::OneOf(vec![seen, of]),
                None => of,
            };
            names.insert(name, of);
        }
        if let Some(scope) = self.variables.last_mut() {
            scope.extend(names);
        }
    }

    fn pattern(&mut self, node: Node<'t>, of: Type<'s>, found: &mut Vec<(&'s str, Type<'s>)>) {
        self.deeper(|walk| walk.pattern_at(node, of, found));
    }

    fn pattern_at(&mut self, node: Node<'t>, of: Type<'s>, found: &mut Vec<(&'s str, Type<'s>)>) {
        match node.kind() {
            "identifier" => {
                let name = self.text(node);
                // `None`, a constant
                if !name.starts_with(char::is_uppercase) {
                    found.push((name, of));
                }
            }
            "mut_pattern" | "ref_pattern" | "reference_pattern" | "or_pattern" => {
                for n in children(node).into_iter().filter(|n| n.kind() != "mutable_specifier") {
                    self.pattern(n, of.clone(), found);
                }
            }
            // `all @ Some(store)`
            "captured_pattern" => {
                for n in children(node) {
                    self.pattern(n, of.clone(), found);
                }
            }
            "tuple_pattern" => {
                for (i, n) in children(node).into_iter().enumerate() {
                    self.pattern(n, place_of(&of, i), found);
                }
            }
            "slice_pattern" => {
                let one = of.result("index");
                for n in children(node) {
                    let of = match n.kind() {
                        "captured_pattern" | "remaining_field_pattern" => Type::Unknown,
                        _ => one.clone(),
                    };
                    self.pattern(n, of, found);
                }
            }
            "tuple_struct_pattern" => {
                let Some(name) = node.child_by_field_name("type") else {
                    return;
                };
                let called = last(without_arguments(self.text(name)));
                let of = match called {
                    "Some" | "Ok" => of.result("some"),
                    "Err" => Type::Unknown,
                    _ => self.shape(name),
                };
                let inner = children(node).into_iter().filter(|n| n.id() != name.id());
                for (i, n) in inner.enumerate() {
                    let of = match called {
                        "Some" | "Ok" => of.clone(),
                        _ => place_of(&of, i),
                    };
                    self.pattern(n, of, found);
                }
            }
            "struct_pattern" => {
                let of = match node.child_by_field_name("type") {
                    Some(name) => self.shape(name),
                    None => return,
                };
                for field in children(node).into_iter().filter(|n| n.kind() == "field_pattern") {
                    let Some((_, name)) = self.name_of(field) else { continue };
                    let of = of.clone().field(name);
                    match field.child_by_field_name("pattern") {
                        Some(inner) => self.pattern(inner, of, found),
                        None => found.push((name, of)),
                    }
                }
            }
            _ => {}
        }
    }

    /// The struct, or the variant of an enum, that a pattern names.
    fn shape(&mut self, name: Node<'t>) -> Type<'s> {
        let variant = name.child_by_field_name("name").map(|n| self.text(n));
        let of_enum = name
            .child_by_field_name("path")
            .filter(|path| is_type_name(last(self.text(*path))));
        let (Some(variant), Some(path)) = (variant, of_enum) else {
            return self.written(name);
        };
        let Type::Own(id, _) = self.written(path) else {
            return Type::Unknown;
        };
        match self.variants.get(&(id, variant)) {
            Some(at) => Type::Own(*at, ""),
            None => Type::Unknown,
        }
    }

    // -----------------------------------------------------------------------
    // The walk
    // -----------------------------------------------------------------------

    fn deeper<T: Default>(&mut self, inside: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth >= MAX_DEPTH {
            return T::default();
        }
        self.depth += 1;
        let result = inside(self);
        self.depth -= 1;
        result
    }

    /// Runs `inside` with one more scope of variables.
    fn within<T>(&mut self, inside: impl FnOnce(&mut Self) -> T) -> T {
        self.variables.push(HashMap::new());
        let result = inside(self);
        self.variables.pop();
        result
    }

    fn node(&mut self, node: Node<'t>) {
        self.deeper(|walk| walk.node_at(node));
    }

    fn field(&mut self, node: Node<'t>, field: &str) {
        if let Some(n) = node.child_by_field_name(field) {
            self.node(n);
        }
    }

    fn all(&mut self, nodes: Vec<Node<'t>>) {
        for n in nodes {
            self.node(n);
        }
    }

    fn node_at(&mut self, node: Node<'t>) {
        match node.kind() {
            "function_item" | "function_signature_item" => self.function(node),
            "impl_item" => self.with_generics(node, |walk| {
                walk.note_trait(node);
                let this = match walk.implemented(node) {
                    Some(id) => walk.types.own(id),
                    None => node
                        .child_by_field_name("type")
                        .map_or(Type::Unknown, |n| walk.written(n)),
                };
                walk.members(node, this);
            }),
            "trait_item" => self.with_generics(node, |walk| {
                let this = walk
                    .name_of(node)
                    .map_or(Type::Unknown, |(id, name)| Type::Own(id, name));
                walk.members(node, this);
            }),
            "mod_item" => {
                if let Some(body) = node.child_by_field_name("body") {
                    self.enter(body, true);
                    self.all(children(body));
                    self.items.pop();
                }
            }
            "block" => self.block(node),
            "let_declaration" => {
                self.field(node, "value");
                self.field(node, "alternative");
                self.bind_let(node);
            }
            "let_condition" => {
                self.field(node, "value");
                self.bind_let(node);
            }
            "if_expression" => {
                self.within(|walk| {
                    walk.field(node, "condition");
                    walk.field(node, "consequence");
                });
                self.field(node, "alternative");
            }
            "while_expression" => self.within(|walk| {
                walk.field(node, "condition");
                walk.field(node, "body");
            }),
            "for_expression" => {
                self.field(node, "value");
                let each = node
                    .child_by_field_name("value")
                    .map_or(Type::Unknown, |n| self.value(n));
                self.within(|walk| {
                    if let Some(pattern) = node.child_by_field_name("pattern") {
                        walk.bind(pattern, each.result("each"));
                    }
                    walk.field(node, "body");
                });
            }
            "match_expression" => {
                self.field(node, "value");
                let of = node
                    .child_by_field_name("value")
                    .map_or(Type::Unknown, |n| self.value(n));
                let of = self.types.kept(of);
                for arm in node.child_by_field_name("body").map(children).unwrap_or_default() {
                    self.within(|walk| {
                        walk.bind_arm(arm, &of);
                        if let Some(pattern) = arm.child_by_field_name("pattern") {
                            walk.field(pattern, "condition");
                        }
                        walk.field(arm, "value");
                    });
                }
            }
            "closure_expression" => self.within(|walk| {
                for p in node.child_by_field_name("parameters").map(children).unwrap_or_default() {
                    walk.parameter(p);
                }
                walk.field(node, "body");
            }),
            "call_expression" => {
                let function = node.child_by_field_name("function");
                let function = function.map(|f| f.child_by_field_name("function").unwrap_or(f));
                match function.map(|f| (f.kind(), f)) {
                    Some(("field_expression", member)) => self.note(member),
                    Some(("identifier", name)) => self.note_brought(name, name),
                    Some(("scoped_identifier", path)) => {
                        if let (Some(first), Some(called)) = (first_of(path), path.child_by_field_name("name")) {
                            if path.child_by_field_name("path") == Some(first) {
                                self.note_imported(first, called);
                            }
                            self.note_brought(first, called);
                        }
                    }
                    _ => {}
                }
                self.all(children(node));
            }
            "macro_invocation" => {
                let name = node.child_by_field_name("macro").map_or("", |n| last(self.text(n)));
                for tree in children(node).into_iter().filter(|n| n.kind() == "token_tree") {
                    self.tokens(tree, PLAIN_MACROS.contains(&name));
                }
            }
            "use_declaration" | "struct_item" | "enum_item" | "union_item" | "type_item" | "macro_definition" => {}
            _ => self.all(children(node)),
        }
    }

    /// Notes that a trait is written for a type, or for every type (`impl<T> Load for T`).
    fn note_trait(&mut self, node: Node<'t>) {
        let Some(written) = node.child_by_field_name("trait") else {
            return;
        };
        let any = node
            .child_by_field_name("type")
            .filter(|of| of.kind() == "type_identifier");
        if let Some(of) = self.implemented(node).or(any.map(|of| of.start_byte())) {
            let written_for = self.written(written);
            self.types.implements(of, line(node), written_for);
        }
    }

    /// The functions of an `impl` or a trait.
    fn members(&mut self, node: Node<'t>, this: Type<'s>) {
        let around = std::mem::replace(&mut self.this, this);
        if let Some(body) = node.child_by_field_name("body") {
            self.all(children(body));
        }
        self.this = around;
    }

    fn function(&mut self, node: Node<'t>) {
        self.with_generics(node, |walk| {
            let owner = match (node.kind(), &walk.this) {
                // A function of a trait that has no body is no symbol.
                ("function_signature_item", Type::Own(id, _)) => Some(*id),
                ("function_signature_item", _) => None,
                _ => walk.name_of(node).map(|(at, _)| at),
            };
            if let Some(owner) = owner {
                walk.note_types(owner, node);
            }
            if let (Some((at, _)), Some(written)) = (walk.name_of(node), node.child_by_field_name("return_type")) {
                let mut of = walk.written(written);
                let modifiers = children(node).into_iter().find(|n| n.kind() == "function_modifiers");
                if modifiers.is_some_and(|m| has_token(m, "async")) {
                    of = Type::In("Future", Box::new(of));
                }
                let itself = walk.text(written).contains("Self");
                walk.types.returns(at, line(node), of, itself, false);
            }
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            // A function in a function does not see its variables.
            let around = std::mem::replace(&mut walk.variables, vec![HashMap::new()]);
            for p in node.child_by_field_name("parameters").map(children).unwrap_or_default() {
                walk.parameter(p);
            }
            walk.node(body);
            walk.variables = around;
        });
    }

    /// A parameter; one of a closure can be a pattern without a type.
    fn parameter(&mut self, node: Node<'t>) {
        let (Some(pattern), Some(written)) = (node.child_by_field_name("pattern"), node.child_by_field_name("type"))
        else {
            if !matches!(node.kind(), "parameter" | "self_parameter") {
                self.bind(node, Type::Unknown);
            }
            return;
        };
        // `State(shop): State<Shop>`
        let taken = pattern
            .child_by_field_name("type")
            .filter(|of| pattern.kind() == "tuple_struct_pattern" && self.item(self.text(*of)).is_none())
            .filter(|of| {
                let outer = written.child_by_field_name("type").map_or("", |n| last(self.text(n)));
                last(self.text(*of)) == outer
            })
            .and_then(|_| written.child_by_field_name("type_arguments")?.named_child(0));
        match (taken, children(pattern).last()) {
            (Some(inner), Some(name)) => {
                let of = self.written(inner);
                self.bind(*name, of);
            }
            _ => {
                let of = self.written(written);
                self.bind(pattern, of);
            }
        }
    }

    fn block(&mut self, node: Node<'t>) {
        let all = children(node);
        let has_items = all
            .iter()
            .any(|n| n.kind().ends_with("_item") || n.kind() == "use_declaration");
        if has_items {
            self.enter(node, false);
        }
        self.within(|walk| walk.all(all));
        if has_items {
            self.items.pop();
        }
    }

    /// Notes the type of the variable that a call on a member starts with.
    fn note(&mut self, member: Node<'t>) {
        let Some(called) = member.child_by_field_name("field") else {
            return;
        };
        if !self.calls.contains(&called.start_byte()) {
            return;
        }
        let Some(mut of) = member.child_by_field_name("value") else {
            return;
        };
        let mut then = Vec::new();
        let first = loop {
            if then.len() > MAX_CHAIN {
                return;
            }
            let inner = match of.kind() {
                "identifier" => break of,
                "field_expression" => {
                    then.push(of.child_by_field_name("field").map_or("", |n| self.text(n)));
                    of.child_by_field_name("value")
                }
                "call_expression" => {
                    let function = of.child_by_field_name("function");
                    let function = function.map(|f| f.child_by_field_name("function").unwrap_or(f));
                    match function.filter(|f| f.kind() == "field_expression") {
                        Some(member) => {
                            then.push(member.child_by_field_name("field").map_or("", |n| self.text(n)));
                            member.child_by_field_name("value")
                        }
                        None => None,
                    }
                }
                "try_expression" => {
                    then.push("?");
                    of.named_child(0)
                }
                "await_expression" => {
                    then.push("await");
                    of.named_child(0)
                }
                "parenthesized_expression" => of.named_child(0),
                "reference_expression" => of.child_by_field_name("value"),
                "unary_expression" if has_token(of, "*") => of.named_child(0),
                _ => None,
            };
            let Some(inner) = inner else {
                return self.note_made(of, called);
            };
            of = inner;
        };
        then.reverse();
        then.push(self.text(called));
        self.receiver(first, called, then);
    }

    /// Notes the type that a call starts with and that no variable has: `Step::First.name()`,
    /// `OrderId(7).show()`, `Store::open(path)` with the `.load()` on a line of its own.
    fn note_made(&mut self, of: Node<'t>, called: Node<'t>) {
        let made = match of.kind() {
            "call_expression" => of.child_by_field_name("function"),
            "struct_expression" => of.child_by_field_name("name"),
            _ => Some(of),
        };
        let made = made.map(|made| made.child_by_field_name("function").unwrap_or(made));
        let first = made.and_then(|made| match made.kind() {
            "type_identifier" => Some(made),
            _ => first_of(made),
        });
        if let Some(first) = first {
            self.note_type(first, called);
        }
    }

    /// Notes where such a type is imported from, but for those of a library.
    fn note_type(&mut self, first: Node<'t>, called: Node<'t>) {
        let path = self.imported(self.text(first));
        if path.is_some_and(|path| !is_of_library(&path)) {
            self.note_imported(first, called);
        }
    }

    /// Notes where the type of `Store::open()` is imported from: two modules can have
    /// a `Store`, and the resolver is not told every `use` of a type
    /// ([`rust_uses::sites`]). A variant (`Event::Opened(1)`) is no function.
    fn note_imported(&mut self, of: Node<'t>, called: Node<'t>) {
        let name = self.text(of);
        let is_asked = self.calls.contains(&called.start_byte()) && is_type_name(name);
        if !is_asked || is_type_name(self.text(called)) || self.generic(name).is_some() {
            return;
        }
        if let Some(path) = self.imported(name).map(Cow::into_owned) {
            let of_path = self.at_path(path);
            self.types.found(called.start_byte(), of_path, Vec::new());
            self.receivers.push(Receiver {
                call: called.start_byte(),
                first: of.start_byte(),
                name,
            });
        }
    }

    /// Notes that a `use` in the function itself brings in the `first` name of what is
    /// called, a function or a module. Also where a `use` anywhere brings in what
    /// `OrderId(7)` makes. For `Store::open()` [`Self::note_imported`] does it.
    fn note_brought(&mut self, first: Node<'t>, called: Node<'t>) {
        let name = self.text(first);
        let call = called.start_byte();
        if !self.calls.contains(&call) {
            return;
        }
        let is_bare = first == called;
        if is_type_name(name) {
            let path = match self.is_open(name) {
                true => Some(String::new()),
                false => self.imported(name).map(Cow::into_owned),
            };
            if let Some(path) = path.filter(|_| is_bare) {
                self.brought.push(Brought { call, name, path });
            }
            return;
        }
        // A variable hides a function, and no module.
        if is_bare && self.variables.iter().any(|scope| scope.contains_key(name)) {
            return;
        }
        for items in self.items.iter().rev().take_while(|items| !items.is_told) {
            if items.defined.contains_key(name) {
                return;
            }
            let of_modules = || items.globs.iter().filter(|path| !is_type_name(last(path)));
            let path = match (items.imported.get(name), of_modules().count()) {
                (Some(_), _) if items.several.contains(name) => String::new(),
                (Some(path), _) => path.clone(),
                (None, 1) if is_bare => of_modules().map(|path| format!("{path}::*")).collect(),
                (None, 2..) if is_bare => String::new(),
                _ if items.closed => return,
                _ => continue,
            };
            self.brought.push(Brought { call, name, path });
            return;
        }
    }

    /// Whether the function itself says that a type or a variant can be another one than
    /// its module has: `use Shape::*`, or two `use` of the name.
    fn is_open(&self, name: &str) -> bool {
        if matches!(name, "Some" | "Ok" | "Err") {
            return false;
        }
        for items in self.items.iter().rev().take_while(|items| !items.is_told) {
            if items.defined.contains_key(name) || items.imported.contains_key(name) {
                return items.several.contains(name);
            }
            if items.globs.iter().any(|path| is_type_name(last(path))) {
                return true;
            }
        }
        false
    }

    fn receiver(&mut self, first: Node<'t>, called: Node<'t>, then: Vec<&'s str>) {
        if OF_THE_LANGUAGE.contains(&self.text(called)) {
            return;
        }
        let call = called.start_byte();
        let name = self.text(first);
        let mut of = self.variable(name);
        if !self.variables.iter().any(|scope| scope.contains_key(name)) {
            // A `static` of the file.
            if let Some(Item::Value(item)) = self.item(name) {
                of = item
                    .child_by_field_name("type")
                    .map_or(Type::Unknown, |n| self.written(n));
            }
        }
        self.types.found(call, of, then);
        self.receivers.push(Receiver {
            call,
            first: first.start_byte(),
            name,
        });
    }

    /// The arguments of a macro are no syntax tree but the single signs. The types
    /// of variables are only asked for where `are_known`.
    fn tokens(&mut self, tree: Node<'t>, are_known: bool) {
        let mut cursor = tree.walk();
        let all: Vec<Node> = tree.children(&mut cursor).collect();
        // A closure or an arm binds names that are not seen here. None of them is a type.
        let are_known = are_known
            && !all
                .iter()
                .any(|n| matches!(n.kind(), "|" | "||" | "=>" | "let" | "for"));
        let kind = |i: usize| all.get(i).map_or("", |n| n.kind());
        for (i, n) in all.iter().enumerate() {
            if n.kind() == "token_tree" {
                self.deeper(|walk| walk.tokens(*n, are_known));
            }
            let starts = i == 0 || !matches!(kind(i - 1), "." | "::");
            if n.kind() != "identifier" || !starts {
                continue;
            }
            let mut end = i;
            while kind(end + 1) == "::" && kind(end + 2) == "identifier" {
                end += 2;
            }
            if end == i + 2 {
                self.note_imported(*n, all[end]);
            }
            self.note_brought(*n, all[end]);
            let mut then = Vec::new();
            let mut at = end + 1;
            // `Store::open(path)?.load()`, `Step::First.name()`
            let is_made = is_type_name(self.text(*n)) && (end > i || kind(at) == "token_tree");
            if is_made {
                at += usize::from(kind(at) == "token_tree");
                at += usize::from(kind(at) == "?");
            } else if end > i || !are_known {
                continue;
            }
            while kind(at) == "." && matches!(kind(at + 1), "identifier" | "integer_literal") {
                let called = all[at + 1];
                at += 2;
                then.push(self.text(called));
                if kind(at) == "token_tree" && self.text(all[at]).starts_with('(') {
                    if self.calls.contains(&called.start_byte()) {
                        match is_made {
                            true => self.note_type(*n, called),
                            false => self.receiver(*n, called, then.clone()),
                        }
                    }
                    at += 1;
                }
                while kind(at) == "?" {
                    then.push("?");
                    at += 1;
                }
            }
        }
    }
}

fn line(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

/// The part of a tuple, or of a struct without names.
fn place_of<'s>(of: &Type<'s>, i: usize) -> Type<'s> {
    match ["0", "1", "2", "3"].get(i) {
        Some(place) => of.clone().field(place),
        None => Type::Unknown,
    }
}

fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path).trim()
}

/// The first name of a path: `store` of `store::files::open`. None for one that starts
/// with `crate`, `self` or `super`.
fn first_of(path: Node) -> Option<Node> {
    let mut first = path;
    while first.kind() == "scoped_identifier" {
        first = first.child_by_field_name("path")?;
    }
    (first.kind() == "identifier").then_some(first)
}

/// `Vec` of `Vec::<Store>` and `Vec<Store>`.
fn without_arguments(path: &str) -> &str {
    let name = path.split('<').next().unwrap_or(path);
    name.strip_suffix("::").unwrap_or(name)
}

pub(super) fn is_type_name(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// Whether a path starts with one of [`LIBRARIES`].
pub(super) fn is_of_library(path: &str) -> bool {
    path.split("::").next().is_some_and(|root| LIBRARIES.contains(&root))
}

/// Types that no repository has: they hold others, or they are of the language.
fn is_of_language(name: &str) -> bool {
    matches!(name, "Option" | "Result")
        || [POINTERS, LOCKS, LISTS, GO_THROUGH, MAPS, LATER, PLAIN, MARKERS]
            .iter()
            .any(|names| names.contains(&name))
}

/// What the methods of the types of the language give. The names that are no methods
/// (`?`, `await`, `some`, `each`, `index`) stand for the syntax that does it.
fn given<'s>(of: &Type<'s>, method: &'s str) -> Option<Type<'s>> {
    let within = |name, inner: &Type<'s>| Type::In(name, Box::new(inner.clone()));
    Some(match of {
        Type::In(OPEN, inner) => match method {
            "?" | "await" | "expect" | "map_err" | "some" | "unwrap" | "unwrap_or_else" => of.clone(),
            _ => Type::Result(inner.clone(), method),
        },
        Type::In("Option" | "Result", inner) => match method {
            "?" | "expect" | "get_or_insert" | "get_or_insert_with" | "insert" | "some" | "unwrap" | "unwrap_or"
            | "unwrap_or_default" | "unwrap_or_else" => (**inner).clone(),
            "as_deref" | "as_deref_mut" | "as_mut" | "as_ref" | "await" | "clone" | "cloned" | "context" | "copied"
            | "filter" | "inspect" | "inspect_err" | "map_err" | "ok" | "ok_or" | "ok_or_else" | "or" | "or_else"
            | "take" | "with_context" => of.clone(),
            "each" | "into_iter" | "iter" => within("Vec", inner),
            _ => Type::Unknown,
        },
        Type::In("Future", inner) => match method {
            "await" => (**inner).clone(),
            _ => Type::Unknown,
        },
        Type::In("Vec", inner) => match method {
            "as_mut_slice" | "as_slice" | "by_ref" | "chain" | "clone" | "cloned" | "copied" | "drain" | "filter"
            | "into_iter" | "iter" | "iter_mut" | "peekable" | "rev" | "skip" | "skip_while" | "take"
            | "take_while" | "to_vec" => of.clone(),
            "each" | "index" | "swap_remove" => (**inner).clone(),
            "back" | "back_mut" | "find" | "first" | "first_mut" | "front" | "front_mut" | "get" | "get_mut"
            | "last" | "last_mut" | "max_by" | "max_by_key" | "min_by" | "min_by_key" | "next" | "next_back"
            | "nth" | "peek" | "pop" | "pop_back" | "pop_front" => within("Option", inner),
            "enumerate" => Type::In("Vec", Box::new(Type::Tuple(vec![Type::Unknown, (**inner).clone()]))),
            _ => Type::Unknown,
        },
        Type::In("Map", inner) => match method {
            "clone" => of.clone(),
            "get" | "get_mut" | "remove" => within("Option", inner),
            "index" => (**inner).clone(),
            "into_values" | "values" | "values_mut" => within("Vec", inner),
            "each" => Type::Tuple(vec![Type::Unknown, (**inner).clone()]),
            "into_iter" | "iter" | "iter_mut" => {
                Type::In("Vec", Box::new(Type::Tuple(vec![Type::Unknown, (**inner).clone()])))
            }
            "entry" => within("Entry", inner),
            _ => Type::Unknown,
        },
        Type::In("Entry", inner) => match method {
            "or_default" | "or_insert" | "or_insert_with" => (**inner).clone(),
            _ => Type::Unknown,
        },
        // A lock.
        Type::In(_, inner) => match method {
            "blocking_lock" | "borrow" | "borrow_mut" | "get_mut" | "into_inner" | "lock" | "read" | "write" => {
                within(OPEN, inner)
            }
            "clone" => of.clone(),
            "get" => within("Option", inner),
            "get_or_init" => (**inner).clone(),
            "try_borrow" | "try_borrow_mut" | "try_lock" | "try_read" | "try_write" => within("Result", inner),
            _ => Type::Unknown,
        },
        // Of the types of a library, only what makes one of itself.
        Type::Named(path) if is_of_library(path) => match method {
            "clone" | "default" | "from" | "new" | "now" | "with_capacity" => of.clone(),
            _ => Type::Unknown,
        },
        Type::Own(..) | Type::Named(_) => match method {
            "clone" | "to_owned" => of.clone(),
            "?" | "await" | "each" | "expect" | "index" | "some" | "unwrap" => Type::Unknown,
            _ => return None,
        },
        // Whether it is a `Result` is written where the function is.
        Type::Returned(_) | Type::Member(_) => match method {
            "?" | "as_deref" | "as_mut" | "as_ref" | "await" | "clone" | "cloned" | "context" | "expect"
            | "map_err" | "ok" | "ok_or" | "ok_or_else" | "some" | "to_owned" | "unwrap" | "unwrap_or_default"
            | "unwrap_or_else" | "with_context" => of.clone(),
            "each" | "index" | "into_iter" | "iter" | "iter_mut" | "lock" | "read" | "write" => Type::Unknown,
            _ => return None,
        },
        _ => Type::Unknown,
    })
}
