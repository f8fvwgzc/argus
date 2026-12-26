//! What the names of a Python file are given, as far as it is written, for the
//! names of tables that SQL leaves open: `FROM {books}` after
//! `books = table("books")`, `FROM {self.books}`, `DELETE FROM {name}` in a loop
//! over a written list.

use super::strings::{filled_text_of, Text};
use super::text;
use crate::facts::{is_in_front, plain_text, push_text, Piece};
use crate::names::python::captured;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::Node;

/// Most steps from a name to what it is given.
const MOST_STEPS: usize = 12;

/// Most things of a list that are read.
const MOST_THINGS: usize = 200;

/// Places of the file, so that this can be kept beside the tree.
type Bytes = Range<usize>;

/// The names of one file.
pub(super) struct Given {
    scopes: Vec<Scope>,
    /// What a name is given in each scope, by the place of the scope.
    names: HashMap<(usize, String), Vec<Gift>>,
    /// The same for what belongs to a class, by the name of the class: a constant
    /// in its body, and `self.books = ...` in its methods.
    members: HashMap<(String, String), Vec<Member>>,
    /// The classes that each class of the file extends, as written.
    bases: HashMap<String, Vec<String>>,
}

/// A function, a class or the whole file, the outer ones first.
struct Scope {
    bytes: Bytes,
    around: usize,
    /// "" for a function and the file.
    class: String,
    /// "" for a class, a `lambda` and the file.
    function: String,
}

enum Gift {
    Value(Bytes),
    /// The things of a list one after the other, or one place of each, while the
    /// loop at `within` runs.
    Each {
        list: Bytes,
        place: Option<usize>,
        within: Bytes,
    },
    /// A parameter, or something that is not written here.
    Unknown,
}

struct Member {
    value: Bytes,
    /// In the body of the class.
    is_constant: bool,
}

/// The words that an expression can stand for, and whether a constant or a
/// variable holds just that word. Of what a call is given, of a field and of a
/// thing of a list this file does not say that it is the name of a table.
pub(super) type Words = (Vec<String>, bool);

const NOTHING: Words = (Vec::new(), false);

impl Given {
    pub(super) fn of(root: Node, src: &[u8]) -> Given {
        let whole = Scope {
            bytes: root.byte_range(),
            around: 0,
            class: String::new(),
            function: String::new(),
        };
        let mut given = Given {
            scopes: vec![whole],
            names: HashMap::new(),
            members: HashMap::new(),
            bases: HashMap::new(),
        };
        let mut open = vec![(root, 0)];
        while let Some((node, mut scope)) = open.pop() {
            given.note(node, scope, src);
            if matches!(node.kind(), "function_definition" | "class_definition" | "lambda") {
                scope = given.enter(node, scope, src);
            }
            let mut c = node.walk();
            open.extend(node.named_children(&mut c).map(|child| (child, scope)));
        }
        given
    }

    /// Adds the scope of a definition, with its parameters or base classes.
    fn enter(&mut self, node: Node, around: usize, src: &[u8]) -> usize {
        let is_class = node.kind() == "class_definition";
        let name = node.child_by_field_name("name").map_or("", |n| text(n, src));
        let scope = self.scopes.len();
        let (class, function) = if is_class { (name, "") } else { ("", name) };
        self.scopes.push(Scope {
            bytes: node.byte_range(),
            around,
            class: class.to_string(),
            function: function.to_string(),
        });
        if is_class {
            // One without parentheses extends nothing, and is a class of this file.
            let bases = self.bases.entry(name.to_string()).or_default();
            if let Some(written) = node.child_by_field_name("superclasses") {
                let mut c = written.walk();
                *bases = written
                    .named_children(&mut c)
                    .map(|b| text(b, src).to_string())
                    .collect();
            }
        }
        if let Some(parameters) = node.child_by_field_name("parameters") {
            let mut c = parameters.walk();
            for parameter in parameters.named_children(&mut c) {
                let named = parameter.child_by_field_name("name");
                let name = named.or_else(|| parameter.named_child(0)).unwrap_or(parameter);
                self.give(scope, name, src, Gift::Unknown);
            }
        }
        scope
    }

    fn give(&mut self, scope: usize, name: Node, src: &[u8], gift: Gift) {
        if name.kind() == "identifier" {
            self.give_name(scope, name, src, gift);
        }
    }

    fn give_name(&mut self, scope: usize, name: Node, src: &[u8], gift: Gift) {
        let key = (scope, text(name, src).to_string());
        self.names.entry(key).or_default().push(gift);
    }

    /// Notes what a statement or a loop gives to a name.
    fn note(&mut self, node: Node, scope: usize, src: &[u8]) {
        let field = |name: &str| node.child_by_field_name(name);
        match node.kind() {
            "assignment" | "named_expression" => {
                let target = field("left").or_else(|| field("name"));
                let value = field("right").or_else(|| field("value"));
                if let (Some(target), Some(value)) = (target, value) {
                    self.assign(target, value, scope, src);
                }
            }
            "augmented_assignment" => {
                if let Some(target) = field("left") {
                    self.give(scope, target, src, Gift::Unknown);
                }
            }
            "for_statement" | "for_in_clause" => {
                let (Some(target), Some(list)) = (field("left"), field("right")) else {
                    return;
                };
                let within = match node.kind() {
                    "for_statement" => node.byte_range(),
                    // The expression stands in front of its `for`.
                    _ => node.parent().unwrap_or(node).byte_range(),
                };
                let mut each = |name: Node, place: Option<usize>| {
                    let (list, within) = (list.byte_range(), within.clone());
                    self.give(scope, name, src, Gift::Each { list, place, within });
                };
                if target.kind() == "identifier" {
                    return each(target, None);
                }
                let mut c = target.walk();
                for (place, name) in target.named_children(&mut c).enumerate() {
                    each(name, Some(place));
                }
            }
            // `with opened() as (books, loans):`, and a pattern of a `case`.
            "as_pattern_target" => {
                let mut open = vec![node];
                while let Some(target) = open.pop() {
                    self.give(scope, target, src, Gift::Unknown);
                    let is_group = target.id() == node.id()
                        || matches!(target.kind(), "tuple" | "list" | "parenthesized_expression");
                    let mut c = target.walk();
                    open.extend(target.named_children(&mut c).filter(|_| is_group));
                }
            }
            _ => {
                if let Some(name) = captured(node) {
                    self.give_name(scope, name, src, Gift::Unknown);
                }
            }
        }
    }

    fn assign(&mut self, target: Node, value: Node, scope: usize, src: &[u8]) {
        match target.kind() {
            "identifier" => {
                self.give(scope, target, src, Gift::Value(value.byte_range()));
                let class = self.scopes[scope].class.clone();
                if !class.is_empty() {
                    self.member(class, text(target, src), value, true);
                }
            }
            "attribute" => {
                let of = target.child_by_field_name("object").map_or("", |o| text(o, src));
                let name = target.child_by_field_name("attribute").map_or("", |a| text(a, src));
                if let Some(class) = self.class_around(scope).filter(|_| matches!(of, "self" | "cls")) {
                    self.member(class.to_string(), name, value, false);
                }
            }
            // `books, loans = table("books"), table("loans")`
            "pattern_list" | "tuple_pattern" => {
                let is_row = matches!(value.kind(), "expression_list" | "tuple");
                let fits = is_row && value.named_child_count() == target.named_child_count();
                let (mut c, mut v) = (target.walk(), value.walk());
                let mut values = value.named_children(&mut v);
                for name in target.named_children(&mut c) {
                    let value = values.next().filter(|_| fits);
                    let gift = value.map_or(Gift::Unknown, |v| Gift::Value(v.byte_range()));
                    self.give(scope, name, src, gift);
                }
            }
            _ => {}
        }
    }

    fn member(&mut self, class: String, name: &str, value: Node, is_constant: bool) {
        let value = value.byte_range();
        let key = (class, name.to_string());
        self.members.entry(key).or_default().push(Member { value, is_constant });
    }

    fn class_around(&self, scope: usize) -> Option<&str> {
        let mut scope = scope;
        while self.scopes[scope].class.is_empty() {
            if scope == 0 {
                return None;
            }
            scope = self.scopes[scope].around;
        }
        Some(&self.scopes[scope].class)
    }

    /// The innermost scope that holds a place.
    fn scope_at(&self, at: usize) -> usize {
        let holds = |scope: &Scope| scope.bytes.contains(&at);
        let innermost = (0..self.scopes.len()).filter(|s| holds(&self.scopes[*s]));
        innermost.min_by_key(|s| self.scopes[*s].bytes.len()).unwrap_or(0)
    }

    /// What `name` is given where it is used at `at`: by the loop around it, or
    /// by the one assignment of the nearest scope that has the name. In
    /// `text = text.format(...)` the name on the right is not yet what that gives it.
    fn gift(&self, name: &str, at: usize) -> Option<&Gift> {
        let innermost = self.scope_at(at);
        let mut scope = innermost;
        loop {
            // The names of a class are seen in its body alone.
            let is_seen = self.scopes[scope].class.is_empty() || scope == innermost;
            let gifts = self.names.get(&(scope, name.to_string())).filter(|_| is_seen);
            if let Some(gifts) = gifts {
                let around = |gift: &&Gift| matches!(gift, Gift::Each { within, .. } if within.contains(&at));
                let length = |gift: &&Gift| match gift {
                    Gift::Each { within, .. } => within.len(),
                    _ => 0,
                };
                let nearest = gifts.iter().filter(around).min_by_key(length);
                let is_before = |gift: &&Gift| !matches!(gift, Gift::Value(value) if value.contains(&at));
                let mut before = gifts.iter().filter(is_before);
                return nearest.or(match (before.next(), before.next()) {
                    (Some(Gift::Each { .. }), None) => None,
                    (only, None) => only,
                    _ => None,
                });
            }
            if scope == 0 {
                return None;
            }
            scope = self.scopes[scope].around;
        }
    }

    /// The place of the scope whose variable a name is, 0 for the file: that of
    /// `router`, of `books` in `books.router`, of the class in `self.router`.
    pub(super) fn place_of(&self, name: &str, at: usize) -> usize {
        let mut scope = self.scope_at(at);
        let first = name.split('.').next().unwrap_or(name);
        let is_member = matches!(first, "self" | "cls") && first.len() < name.len();
        while scope != 0 {
            let is_here = match is_member {
                true => !self.scopes[scope].class.is_empty(),
                false => self.names.contains_key(&(scope, first.to_string())),
            };
            if is_here {
                return scope;
            }
            scope = self.scopes[scope].around;
        }
        0
    }

    /// The class or the function of a scope.
    pub(super) fn class(&self, scope: usize) -> &str {
        &self.scopes[scope].class
    }

    pub(super) fn function(&self, scope: usize) -> &str {
        &self.scopes[scope].function
    }

    /// The outermost function around a scope, or of it.
    pub(super) fn outermost_function(&self, scope: usize) -> &str {
        let (mut scope, mut found) = (scope, "");
        while scope != 0 {
            let function = self.function(scope);
            if !function.is_empty() {
                found = function;
            }
            scope = self.scopes[scope].around;
        }
        found
    }

    /// Whether a name of a scope is a parameter, or something else that is not
    /// written here.
    pub(super) fn is_unknown(&self, scope: usize, name: &str) -> bool {
        let gifts = self.names.get(&(scope, name.to_string()));
        gifts.is_some_and(|gifts| gifts.iter().all(|gift| matches!(gift, Gift::Unknown)))
    }

    /// Whether something of this file gives the name a value: then it is not one
    /// that is imported or defined.
    pub(super) fn is_variable(&self, name: &str, at: usize) -> bool {
        let first = name.split('.').next().unwrap_or(name);
        let place = self.place_of(name, at);
        matches!(first, "self" | "cls") || self.names.contains_key(&(place, first.to_string()))
    }

    /// What `self.name` is given, when one place of the class says it, or of a
    /// class of the file that it extends.
    fn member_of(&self, class: &str, name: &str) -> Option<&Member> {
        let mut class = class;
        for _ in 0..MOST_STEPS {
            match self
                .members
                .get(&(class.to_string(), name.to_string()))
                .map(Vec::as_slice)
            {
                Some([only]) => return Some(only),
                Some(_) => return None,
                None => class = self.bases.get(class)?.iter().find(|b| self.bases.contains_key(*b))?,
            }
        }
        None
    }
}

/// Reads expressions with what the names of the file are given.
pub(super) struct Reader<'t, 's> {
    pub(super) root: Node<'t>,
    pub(super) src: &'s [u8],
    pub(super) given: &'s Given,
}

impl<'t> Reader<'t, '_> {
    fn node(&self, bytes: &Bytes) -> Option<Node<'t>> {
        self.root.named_descendant_for_byte_range(bytes.start, bytes.end)
    }

    /// What a name of the file is given where it is used at `at`.
    pub(super) fn held(&self, name: &str, at: usize) -> Option<Node<'t>> {
        match self.given.gift(name, at)? {
            Gift::Value(value) => self.node(value),
            _ => None,
        }
    }

    /// What the variable or the field at `node` is given.
    pub(super) fn value(&self, node: Node) -> Option<Node<'t>> {
        match node.kind() {
            "identifier" => self.held(text(node, self.src), node.start_byte()),
            "attribute" => self.node(&self.member(node)?.value),
            _ => None,
        }
    }

    /// The things that the variable of a loop stands for, or the list itself when
    /// it is not written out. `None` when it is no variable of a loop.
    pub(super) fn each(&self, node: Node) -> Option<Vec<Node<'t>>> {
        match self.given.gift(text(node, self.src), node.start_byte())? {
            Gift::Each { list, place, .. } => {
                let Some(list) = self.node(list) else {
                    return Some(Vec::new());
                };
                let things = self.things(list, *place, 0);
                let is_whole = things.is_empty() && place.is_none();
                Some(if is_whole { vec![list] } else { things })
            }
            _ => None,
        }
    }

    /// The names that an expression at the place of a table can stand for.
    pub(super) fn words(&self, expression: Node<'t>) -> Words {
        self.words_of(expression, 0)
    }

    fn words_of(&self, node: Node<'t>, steps: usize) -> Words {
        if steps > MOST_STEPS {
            return NOTHING;
        }
        if let Some(text) = filled_text_of(node, self.src) {
            return self.words_of_text(&text, steps);
        }
        let inner = |node: Option<Node<'t>>| node.map_or(NOTHING, |n| self.words_of(n, steps + 1));
        match node.kind() {
            "parenthesized_expression" | "await" => inner(node.named_child(0)),
            "identifier" => match self.given.gift(text(node, self.src), node.start_byte()) {
                Some(Gift::Value(value)) => inner(self.node(value)),
                Some(Gift::Each { list, place, .. }) => {
                    let list = self.node(list);
                    let things = list.map(|l| self.things(l, *place, steps + 1)).unwrap_or_default();
                    let words = things.into_iter().flat_map(|thing| self.words_of(thing, steps + 1).0);
                    (words.collect(), false)
                }
                Some(Gift::Unknown) | None => NOTHING,
            },
            "attribute" => {
                let Some(member) = self.member(node) else {
                    // `Names.BOOKS.value` of an enum
                    let of = node.child_by_field_name("attribute").map(|a| text(a, self.src));
                    let object = node.child_by_field_name("object").filter(|_| of == Some("value"));
                    return (inner(object.filter(|o| o.kind() == "attribute")).0, false);
                };
                let (words, is_held) = inner(self.node(&member.value));
                (words, is_held && member.is_constant)
            }
            // `TABLES["books"]`
            "subscript" => {
                let key = node
                    .child_by_field_name("subscript")
                    .map(|k| self.words_of(k, steps + 1).0);
                let of = node.child_by_field_name("value").and_then(|v| self.named(v, steps));
                let (Some(key), Some(of)) = (key, of.filter(|of| of.kind() == "dictionary")) else {
                    return NOTHING;
                };
                let mut c = of.walk();
                let mut pairs = of.named_children(&mut c).filter(|p| p.kind() == "pair");
                let wanted = pairs.find(|pair| {
                    let name = pair.child_by_field_name("key");
                    name.is_some_and(|n| key.len() == 1 && self.words_of(n, steps + 1).0 == key)
                });
                (
                    inner(wanted.and_then(|pair| pair.child_by_field_name("value"))).0,
                    false,
                )
            }
            "call" => (self.handed(node, steps), false),
            // `db.table("books") if is_new else db.own_table("books")`
            "conditional_expression" => {
                let mut words = inner(node.named_child(0)).0;
                for word in inner(node.named_child(2)).0 {
                    if !words.contains(&word) {
                        words.push(word);
                    }
                }
                (words, false)
            }
            _ => NOTHING,
        }
    }

    /// The word of a text: all of it, or what stands behind a schema that is put
    /// in (`f"{self.schema}.books"`).
    fn words_of_text(&self, text: &Text<'t>, steps: usize) -> Words {
        if let Some(word) = plain_text(&text.pieces) {
            return (vec![word], true);
        }
        // `f"{table('books')}"`
        if let [Piece::Hole(_)] = text.pieces.as_slice() {
            let only = text.holes.get(&0);
            return (only.map_or(NOTHING, |n| self.words_of(*n, steps + 1)).0, false);
        }
        // `"%s.%s" % (schema, "books")`
        let mut pieces = Vec::new();
        for (at, piece) in text.pieces.iter().enumerate() {
            let hole = text.holes.get(&at);
            let word = hole.and_then(|hole| plain_text(&filled_text_of(*hole, self.src)?.pieces));
            match (piece, word) {
                (Piece::Text(word), _) => push_text(&mut pieces, word),
                (Piece::Hole(_), Some(word)) => push_text(&mut pieces, &word),
                (hole, None) => pieces.push(hole.clone()),
            }
        }
        // Of a name behind a schema that is put in, the schema is left out.
        let schema = pieces.iter().position(|piece| matches!(piece, Piece::Hole(_)));
        let schema = schema.filter(|at| is_in_front(&pieces, *at));
        let (before, name) = pieces.split_at(schema.map_or(0, |at| at + 1));
        let is_whole = |piece: &Piece| !matches!(piece, Piece::Text(text) if !text.trim_matches(['"', '`']).is_empty());
        if !before.iter().all(is_whole) {
            return NOTHING;
        }
        let word = plain_text(name).map(|word| word.replace(['"', '`'], ""));
        let word = word.map(|word| word.trim_start_matches('.').to_string());
        (word.into_iter().collect(), false)
    }

    /// The one text that a call is given, `table("books")`, or what its only
    /// argument stands for, `quoted(self.books)`. Nothing when it is given
    /// several texts or none, but for `sql.Identifier("shop", "books")` of psycopg,
    /// which is a name with its schema.
    fn handed(&self, call: Node<'t>, steps: usize) -> Vec<String> {
        let Some(list) = call.child_by_field_name("arguments") else {
            return Vec::new();
        };
        let mut c = list.walk();
        let given = list.named_children(&mut c).filter(|n| n.kind() != "comment");
        let given: Vec<Node> = given
            .filter_map(|n| match n.kind() {
                "keyword_argument" => n.child_by_field_name("value"),
                _ => Some(n),
            })
            .collect();
        let callee = call.child_by_field_name("function");
        if given.is_empty() {
            // `table("books").lower()`
            let object = callee.and_then(|f| f.child_by_field_name("object"));
            let object = object.filter(|o| o.kind() == "call");
            return object.map_or_else(Vec::new, |o| self.words_of(o, steps + 1).0);
        }
        let is_text = |n: &&Node| matches!(n.kind(), "string" | "concatenated_string");
        let called = callee.and_then(|f| f.child_by_field_name("attribute").or(Some(f)));
        if called.is_some_and(|c| text(c, self.src) == "Identifier") && given.iter().all(|n| is_text(&n)) {
            let parts = given.iter().flat_map(|part| self.words_of(*part, steps + 1).0);
            return vec![parts.collect::<Vec<_>>().join(".")];
        }
        let mut texts = given.iter().filter(is_text);
        match (texts.next(), texts.next(), given.as_slice()) {
            (Some(one), None, _) | (None, _, [one]) => self.words_of(*one, steps + 1).0,
            _ => Vec::new(),
        }
    }

    /// `self.books`, `cls.BOOKS` and `Store.BOOKS`, for a class of this file.
    fn member(&self, node: Node) -> Option<&Member> {
        let of = node
            .child_by_field_name("object")
            .filter(|o| o.kind() == "identifier")?;
        let name = text(node.child_by_field_name("attribute")?, self.src);
        let class = match text(of, self.src) {
            "self" | "cls" => self.given.class_around(self.given.scope_at(node.start_byte()))?,
            other => other,
        };
        self.given.member_of(class, name)
    }

    /// What a name of the file holds, through other names: `TABLES`, `self.tables`.
    fn named(&self, node: Node<'t>, steps: usize) -> Option<Node<'t>> {
        let mut node = node;
        for _ in steps..MOST_STEPS {
            let value = match node.kind() {
                "identifier" => match self.given.gift(text(node, self.src), node.start_byte())? {
                    Gift::Value(value) => value,
                    _ => return None,
                },
                "attribute" => &self.member(node)?.value,
                _ => return Some(node),
            };
            node = self.node(value)?;
        }
        None
    }

    /// The things of a list that is written out, or one place of each:
    /// `["books", "loans"]`, `[("books", "id")]`, `TABLES.items()`.
    fn things(&self, list: Node<'t>, place: Option<usize>, steps: usize) -> Vec<Node<'t>> {
        let Some(list) = self.named(list, steps).filter(|_| steps <= MOST_STEPS) else {
            return Vec::new();
        };
        let mut c = list.walk();
        let of_kind = |kinds: &'static [&str]| move |n: &Node| kinds.contains(&n.kind());
        match list.kind() {
            "list" | "tuple" | "set" | "expression_list" => {
                let things = list.named_children(&mut c).filter(|n| n.kind() != "comment");
                let things = things.take(MOST_THINGS).filter_map(|thing| match place {
                    None => Some(thing),
                    Some(place) => {
                        let row = self.named(thing, steps).filter(of_kind(&["tuple", "list"]))?;
                        row.named_child(u32::try_from(place).ok()?)
                    }
                });
                things.collect()
            }
            "dictionary" if place.is_none() => self.sides(list, "key"),
            "call" => {
                let Some(callee) = list.child_by_field_name("function") else {
                    return Vec::new();
                };
                let first = list.child_by_field_name("arguments").and_then(|a| a.named_child(0));
                let object = callee.child_by_field_name("object").filter(|_| first.is_none());
                let object = object
                    .and_then(|o| self.named(o, steps))
                    .filter(of_kind(&["dictionary"]));
                let method = callee.child_by_field_name("attribute").unwrap_or(callee);
                match (text(method, self.src), object, first, place) {
                    ("items", Some(object), _, Some(0)) | ("keys", Some(object), _, None) => self.sides(object, "key"),
                    ("items", Some(object), _, Some(1)) | ("values", Some(object), _, None) => {
                        self.sides(object, "value")
                    }
                    ("enumerate", _, Some(first), Some(1)) => self.things(first, None, steps + 1),
                    ("list" | "reversed" | "set" | "sorted" | "tuple", _, Some(first), _) => {
                        self.things(first, place, steps + 1)
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The keys or the values of a dictionary.
    fn sides(&self, dictionary: Node<'t>, side: &str) -> Vec<Node<'t>> {
        let mut c = dictionary.walk();
        let pairs = dictionary.named_children(&mut c).take(MOST_THINGS);
        pairs.filter_map(|pair| pair.child_by_field_name(side)).collect()
    }
}
