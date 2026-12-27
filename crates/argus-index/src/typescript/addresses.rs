//! What an expression gives when it is the address of a request or a part of one:
//! `"/orders"`, `API + "/orders"`, `orderUrl(id)`. What the file says is put together here.
//! What another file says stays in it as a name, what a function is given as the number of
//! the argument, and the rest as a hole ([`argus_core::request`]).

use super::http::is_route_verb;
use super::places::{Name, Places, Taken, REST};
use super::routers::method_of;
use super::scope::is_builtin;
use super::strings::{concat_operands, dotted, plain_string};
use super::{arguments, children_of_kind, function_of, is_class_value, is_function_value};
use super::{member_name, text, unwrap, Ctx};
use argus_core::request::{self, parts_of, Call, Expr, Given, Member, Part};
use argus_core::split_words;
use std::cell::RefCell;
use std::collections::HashMap;
use tree_sitter::Node;

/// Most expressions that are read for one address, and most for what other files can take
/// from a name: an object can have a few hundred addresses.
const MOST_STEPS: usize = 300;
const MOST_FOR_OTHERS: usize = 5_000;

/// Most expressions that stand in each other.
const MOST_DEPTH: usize = 40;

/// Most things that one address can be; with more of them nothing is known.
const MOST_VALUES: usize = 4;

/// Most texts that are put behind the one that a name has: `html += "<li>"` is written
/// hundreds of times, and is no address.
const MOST_ADDED: usize = 30;

/// Most texts that a name can have. Each one that is put behind it only sometimes doubles them, and
/// behind six such parts of a path nobody asks for all of them.
const MOST_TEXTS: usize = 64;

/// Most members of an object that are read.
const MOST_MEMBERS: usize = 300;

/// The page that the browser shows: a path behind it goes to the program that sent it.
const OWN_ORIGIN: &[&str] = &[
    "globalThis.location.origin",
    "location.origin",
    "self.location.origin",
    "window.location.origin",
    "window.origin",
];

/// Methods that give the same text, as far as an address is concerned: what
/// `ROUTE.replace(":id", id)` puts in is a part of the path in any case.
const SAME_TEXT: &[&str] = &[
    "replace",
    "replaceAll",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "trim",
    "valueOf",
];

/// Methods of texts and lists that are given addresses too: `path.startsWith("/login")`.
const OF_TEXTS: &[&str] = &[
    "concat",
    "endsWith",
    "includes",
    "indexOf",
    "join",
    "lastIndexOf",
    "localeCompare",
    "match",
    "matchAll",
    "push",
    "split",
    "startsWith",
    "test",
    "unshift",
];

/// Options of a request that do not say which one it is.
const BESIDE: &[&str] = &[
    "body",
    "cache",
    "credentials",
    "data",
    "headers",
    "json",
    "mode",
    "params",
    "signal",
    "timeout",
];

/// The function that a call runs.
#[derive(Clone)]
pub(super) struct Callee<'t> {
    /// As the resolver looks for it: `send`, `this.send`, `useApi().get`.
    pub(super) name: String,
    /// Where it is written, when that is in this file.
    pub(super) here: Option<Node<'t>>,
}

pub(super) struct Addresses<'c, 's, 't> {
    pub(super) ctx: &'c Ctx<'s>,
    pub(super) places: Places<'s, 't>,
    /// All that a name is given in the file, and what is put behind that.
    held: HashMap<Name, Vec<Node<'t>>>,
    added: HashMap<Name, Vec<Node<'t>>>,
    /// Where the file makes one of its classes or calls one of its functions, by the node of
    /// that.
    made: HashMap<usize, Vec<Node<'t>>>,
    /// The members of the objects that one was looked for in, by the node of each.
    members: RefCell<HashMap<usize, HashMap<String, Node<'t>>>>,
    /// What the functions give, by the node of each: nothing for one that gives no address.
    results: HashMap<usize, Vec<Expr>>,
    /// The function whose arguments stay open.
    inside: Option<usize>,
    /// The function with a name that has what is read.
    reading: usize,
    /// The names that are being read. One that needs itself says nothing new.
    open: Vec<Name>,
    left: usize,
    depth: usize,
    /// Whether all that was read stands in the expression itself.
    is_plain: bool,
    /// The calls that were read as a part of an address, by node.
    pub(super) giving: Vec<usize>,
}

/// `API`, `ROUTES.orders`, `ROUTES["orders"]`, `import.meta.env.API_URL`
pub(super) fn name_of(node: Node, src: &[u8]) -> Option<String> {
    let mut parts = Vec::new();
    let mut at = unwrap(node);
    loop {
        match at.kind() {
            "member_expression" => parts.push(text(at.child_by_field_name("property")?, src).to_string()),
            "subscript_expression" => {
                let member = plain_string(at.child_by_field_name("index")?, src)?;
                parts.push(member);
            }
            "identifier" | "shorthand_property_identifier" | "this" | "meta_property" => {
                parts.push(text(at, src).to_string());
                break;
            }
            _ => return None,
        }
        at = unwrap(at.child_by_field_name("object")?);
    }
    parts.reverse();
    let is_name = |part: &String| {
        part.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '#' | '.'))
    };
    (!parts.iter().any(|part| part.is_empty() || !is_name(part))).then(|| parts.join("."))
}

/// What an object with `...of` in it has of that.
fn members_of(of: Expr) -> Vec<Member> {
    match of {
        Expr::Object(members) => members,
        of => vec![Member::AllOf(of)],
    }
}

/// The values that a function hands back, in their order.
pub(super) fn results_of(function: Node) -> Vec<Node> {
    let Some(body) = function.child_by_field_name("body") else {
        return Vec::new();
    };
    if body.kind() != "statement_block" {
        return vec![body];
    }
    let mut found = Vec::new();
    let mut left = vec![body];
    while let Some(node) = left.pop() {
        let is_inner = is_function_value(node) || is_class_value(node) || node.kind().ends_with("_declaration");
        if node.kind() == "return_statement" {
            found.extend(node.named_child(0));
        } else if !is_inner && node.kind() != "expression_statement" {
            let mut c = node.walk();
            left.extend(node.named_children(&mut c));
        }
    }
    found.sort_by_key(|value| value.start_byte());
    found
}

/// Whether something is called like what stands behind the path: `${toQuery(filter)}`.
pub(super) fn is_query(name: &str) -> bool {
    let words = split_words(name.rsplit('.').next().unwrap_or(name));
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [.., "query", "string"] => true,
        [.., last] => matches!(*last, "params" | "qs" | "query" | "querystring" | "search"),
        [] => false,
    }
}

/// One of the texts that stand one after the other.
enum Operand<'t> {
    Text(String),
    Of(Node<'t>),
}

/// The texts of a template string.
fn operands_of<'t>(string: Node<'t>, src: &[u8]) -> Vec<Operand<'t>> {
    let mut c = string.walk();
    let mut operands = Vec::new();
    for part in string.named_children(&mut c) {
        match part.kind() {
            "template_substitution" => operands.extend(part.named_child(0).map(Operand::Of)),
            _ => operands.push(Operand::Text(text(part, src).to_string())),
        }
    }
    operands
}

/// What is put behind the text that a name has: `"/items"` in `url = url + "/items"` and
/// in ``url = `${url}/items` ``.
fn behind_itself<'t>(value: Node<'t>, name: &str, src: &[u8]) -> Option<Vec<Operand<'t>>> {
    let value = unwrap(value);
    let mut operands = match value.kind() {
        "template_string" => operands_of(value, src),
        "binary_expression" => concat_operands(value).0.into_iter().map(Operand::Of).collect(),
        _ => return None,
    };
    let is_itself = matches!(operands.first(), Some(Operand::Of(first)) if text(unwrap(*first), src) == name);
    is_itself.then(|| operands.split_off(1))
}

impl<'c, 's, 't> Addresses<'c, 's, 't> {
    pub(super) fn of(root: Node<'t>, ctx: &'c Ctx<'s>) -> Addresses<'c, 's, 't> {
        let places = Places::of(root, ctx.src);
        let by_name = |given: &[(Name, Node<'t>)]| {
            let mut found: HashMap<Name, Vec<Node<'t>>> = HashMap::new();
            for (name, value) in given {
                found.entry(name.clone()).or_default().push(*value);
            }
            found
        };
        Addresses {
            held: by_name(&places.held),
            added: by_name(&places.added),
            made: made_in(&places, ctx.src),
            ctx,
            places,
            members: RefCell::new(HashMap::new()),
            results: HashMap::new(),
            inside: None,
            reading: 0,
            open: Vec::new(),
            left: MOST_STEPS,
            depth: 0,
            is_plain: true,
            giving: Vec::new(),
        }
    }

    /// All that `node` can be, with the arguments of the function at `inside` left open,
    /// and whether it is written out there.
    pub(super) fn values(&mut self, node: Node<'t>, inside: Option<usize>) -> (Vec<Expr>, bool) {
        self.values_in(MOST_STEPS, node, inside)
    }

    fn values_in(&mut self, steps: usize, node: Node<'t>, inside: Option<usize>) -> (Vec<Expr>, bool) {
        let open = std::mem::take(&mut self.open);
        let around = (self.inside, self.reading, self.left, self.is_plain);
        let reading = self.places.with_a_name(self.places.around(node));
        (self.inside, self.reading, self.left, self.is_plain) = (inside, reading, steps, true);
        let found = self.value(node);
        let is_plain = self.is_plain;
        (self.inside, self.reading, self.left, self.is_plain) = around;
        self.open = open;
        (settled(found), is_plain)
    }

    /// The one expression that a name at the top is given, also `default` for what the file
    /// exports under no name.
    pub(super) fn given_once(&self, at: &Name) -> Option<Node<'t>> {
        let only = || match self.held.get(at)?.as_slice() {
            [only] => Some(*only),
            _ => None,
        };
        self.places.value(at).or_else(only)
    }

    /// What an argument is when nothing is given for it: `(http = api) => http.get("/orders")`.
    pub(super) fn default_at(&self, at: &Name) -> Option<Node<'t>> {
        let parameter = self.places.parameter(at)?;
        self.places.taken(&parameter)?.or
    }

    /// All that a name is given in the file, with what stands for an argument that is not
    /// given.
    pub(super) fn all_of(&self, at: &Name) -> Vec<Node<'t>> {
        let argument = self.default_at(at);
        let piece = self.places.piece(at).and_then(|piece| piece.or);
        let held = self.held.get(at).cloned().unwrap_or_default();
        let member = self.member_of(at);
        held.into_iter().chain(argument).chain(piece).chain(member).collect()
    }

    /// What a name of the file is given, when that is one thing.
    pub(super) fn held(&mut self, at: &Name) -> Option<Expr> {
        let values = self.held.get(at).cloned()?;
        let mut found = Vec::new();
        for value in values.into_iter().take(MOST_VALUES + 1) {
            found.extend(self.values_in(MOST_FOR_OTHERS, value, None).0);
        }
        let mut found = settled(found);
        (found.len() == 1).then(|| found.remove(0))
    }

    /// The one thing that `node` is, or something that is not known.
    pub(super) fn one(&mut self, node: Node<'t>, inside: Option<usize>) -> Expr {
        let (found, _) = self.values(node, inside);
        one_of(found)
    }

    fn value(&mut self, node: Node<'t>) -> Vec<Expr> {
        if self.left == 0 || self.depth == MOST_DEPTH {
            return vec![Expr::unknown()];
        }
        (self.left, self.depth) = (self.left - 1, self.depth + 1);
        let found = self.value_of(unwrap(node));
        self.depth -= 1;
        found
    }

    fn value_of(&mut self, node: Node<'t>) -> Vec<Expr> {
        let part = |name: &str| node.child_by_field_name(name).into_iter();
        match node.kind() {
            "string" | "template_string" => self.template(node),
            "number" => vec![Expr::text(text(node, self.ctx.src))],
            // Without an address nothing is asked: `id ? "/orders" : null`.
            "null" | "undefined" | "false" => Vec::new(),
            "object" | "enum_declaration" => vec![self.object(node)],
            "ternary_expression" => {
                let sides = part("consequence").chain(part("alternative"));
                self.is_plain = false;
                sides.flat_map(|side| self.value(side)).collect()
            }
            "binary_expression" => {
                let operator = part("operator").next().map_or("", |o| o.kind());
                match (operator, part("left").next(), part("right").next()) {
                    ("+", ..) => {
                        let (operands, _) = concat_operands(node);
                        self.joined(operands.into_iter().map(Operand::Of).collect())
                    }
                    ("&&", _, Some(right)) => self.value(right),
                    ("||" | "??", Some(left), Some(right)) => self.either(left, right),
                    _ => vec![Expr::unknown()],
                }
            }
            "assignment_expression" => part("right").flat_map(|right| self.value(right)).collect(),
            "call_expression" => self.called(node),
            "new_expression" => self.made(node),
            _ => match name_of(node, self.ctx.src) {
                Some(name) => self.named(&name, node),
                None => vec![Expr::unknown()],
            },
        }
    }

    fn template(&mut self, string: Node<'t>) -> Vec<Expr> {
        if let Some(text) = plain_string(string, self.ctx.src) {
            return vec![Expr::Text(parts_of(&text))];
        }
        self.joined(operands_of(string, self.ctx.src))
    }

    /// What texts are together.
    fn joined(&mut self, operands: Vec<Operand<'t>>) -> Vec<Expr> {
        let mut found: Vec<Vec<Part>> = vec![Vec::new()];
        for operand in operands {
            let mut values = match operand {
                Operand::Text(text) => vec![parts_of(&text)],
                Operand::Of(node) => {
                    let values = self.value(node);
                    let is_open = |value: &Expr| value.as_written().is_none();
                    let is_behind = match found[0].last() {
                        Some(Part::Written(text)) => !text.ends_with('/'),
                        last => last.is_some(),
                    };
                    let is_front = found[0].is_empty();
                    // `/orders/${label(order)}`: what it gives is a part of the path.
                    let is_part =
                        |value: &Expr| matches!(parts_in(value), [Part::Result(call)] if !gives_an_address(&call.name));
                    let part = |value: Expr| match !is_front && is_part(&value) {
                        true => vec![Part::Unknown],
                        false => value.into_parts(),
                    };
                    // `/orders${query}`
                    match is_behind && values.iter().all(is_open) && self.is_query(node) {
                        true => vec![vec![Part::Written("?".to_string())]],
                        false => values.into_iter().map(part).collect(),
                    }
                }
            };
            // `${null}` is a text too, and `${basePath}` in front of a path can be none.
            let is_maybe = found[0].is_empty() && values.iter().any(Vec::is_empty) && values.len() > 1;
            if is_maybe || values.is_empty() || found.len() * values.len() > MOST_VALUES {
                values = vec![vec![Part::Unknown]];
            }
            let with = |before: &Vec<Part>, value: &Vec<Part>| {
                let mut whole = before.clone();
                value.iter().for_each(|part| request::push(&mut whole, part.clone()));
                whole
            };
            found = found
                .iter()
                .flat_map(|before| values.iter().map(|value| with(before, value)).collect::<Vec<_>>())
                .collect();
        }
        found.into_iter().map(Expr::Text).collect()
    }

    fn is_query(&self, node: Node) -> bool {
        let mut node = unwrap(node);
        while let Some((object, _)) = method_of(node, self.ctx.src).filter(|(_, method)| *method == "toString") {
            node = unwrap(object);
        }
        let named = if node.kind() == "call_expression" {
            function_of(node)
        } else {
            Some(node)
        };
        named
            .and_then(|n| name_of(n, self.ctx.src))
            .is_some_and(|name| is_query(&name))
    }

    /// `first || second`
    fn either(&mut self, first: Node<'t>, second: Node<'t>) -> Vec<Expr> {
        let (first, second) = (self.value(first), self.value(second));
        let [only] = first.as_slice() else {
            return first.into_iter().chain(second).collect();
        };
        // `options ?? {}`
        if second.is_empty() || second == [Expr::Object(Vec::new())] {
            return first;
        }
        // `options.method ?? "GET"`, `options.method ?? (body ? "POST" : "GET")`
        let is_other = |value: &Expr| match value.as_written() {
            Some(text) => second.len() == 1 || !request::is_address(&parts_of(text)),
            None => *value == Expr::unknown(),
        };
        if matches!(parts_in(only), [Part::Given(_)]) && second.iter().all(is_other) {
            return vec![only.clone().or(Some(one_of(settled(second))))];
        }
        match parts_in(only) {
            // A text that has something in it is not left out.
            [Part::Written(_), ..] => first,
            // `process.env.API_URL || "http://localhost:3000/api"`: the address that is set
            // has the same path.
            [front @ Part::Unknown] => behind(front, &second),
            [front @ Part::Name(name)] if !self.is_imported(name) => behind(front, &second),
            // What another file gives it comes first.
            [Part::Name(_) | Part::Result(_)] => first,
            _ => first.into_iter().chain(second).collect(),
        }
    }

    /// `ORDERS`, `options.url`, `this.baseUrl`
    fn named(&mut self, name: &str, node: Node<'t>) -> Vec<Expr> {
        if OWN_ORIGIN.contains(&name) {
            return vec![Expr::text("")];
        }
        let at = self.places.at(name, node);
        if self.open.contains(&at) {
            return Vec::new();
        }
        self.open.push(at.clone());
        let found = self.held_by(&at, node);
        self.open.pop();
        found
    }

    fn held_by(&mut self, at: &Name, node: Node<'t>) -> Vec<Expr> {
        let given = match self.places.parameter(at) {
            Some(parameter) => Some(self.given(&parameter, at)),
            None => self.piece(at),
        };
        let is_given = given.is_some();
        let mut found = given.unwrap_or_default();
        let count = |of: &HashMap<Name, Vec<Node>>| of.get(at).map_or(0, Vec::len);
        if count(&self.held) > 2 * MOST_VALUES || count(&self.added) > MOST_ADDED {
            return vec![self.unnamed(at)];
        }
        let values = self.held.get(at).cloned().unwrap_or_default();
        let is_held = !values.is_empty();
        if is_held {
            self.is_plain = false;
        }
        let mut added = Vec::new();
        for value in values {
            match behind_itself(value, &at.1, self.ctx.src) {
                Some(behind) => added.push((value, behind)),
                None => found.extend(self.value(value)),
            }
        }
        if found.is_empty() && !is_held && !is_given {
            found = self.not_held(at, node);
        }
        let behind = self.added.get(at).cloned().unwrap_or_default();
        added.extend(behind.into_iter().map(|value| (value, vec![Operand::Of(value)])));
        for (value, behind) in added {
            self.is_plain = false;
            let added = self.joined(behind);
            let mut longer = Vec::new();
            for before in &found {
                longer.extend(
                    added
                        .iter()
                        .map(|behind| request::joined([before.clone(), behind.clone()])),
                );
            }
            if self.places.is_sometimes(value) {
                longer.extend(found);
            }
            found = settled(longer);
            if found.len() > MOST_TEXTS {
                return vec![self.unnamed(at)];
            }
        }
        found
    }

    /// A name that the file gives nothing: a member of an object, something of another
    /// file, or what is only known when the program runs.
    fn not_held(&mut self, at: &Name, node: Node<'t>) -> Vec<Expr> {
        self.is_plain = false;
        if let Some(value) = self.member_of(at) {
            return self.value(value);
        }
        // `url.href`
        let object = node.child_by_field_name("object").filter(|_| at.1.ends_with(".href"));
        if let Some(object) = object.filter(|o| o.kind() == "identifier" && self.places.is_bound(at)) {
            return self.value(object);
        }
        let is_elsewhere = self.is_imported(&at.1) && !self.places.is_bound(at);
        match is_elsewhere {
            true => vec![Expr::Text(vec![Part::Name(at.1.clone())])],
            false => vec![self.unnamed(at)],
        }
    }

    /// What a name is that is taken out of an object: `const { url } = options`,
    /// `const { orders } = ROUTES`. Nothing for any other name.
    fn piece(&mut self, at: &Name) -> Option<Vec<Expr>> {
        let (first, rest) = at.1.split_once('.').unwrap_or((&at.1, ""));
        let piece = self.places.piece(&(at.0, first.to_string()))?;
        let (is_plain, calls) = (self.is_plain, self.giving.len());
        let default = piece.or.and_then(|default| self.instead(default));
        let of = |object: Expr| {
            let found = match piece.member.as_str() {
                "" => object,
                REST if rest.is_empty() => Expr::Object(Vec::new()),
                REST => object,
                member => object.member(member)?.or(default.clone()),
            };
            if rest.is_empty() {
                Some(found)
            } else {
                found.member(rest)
            }
        };
        let mut found: Vec<Expr> = self.value(piece.object).into_iter().filter_map(of).collect();
        found.retain(|found| *found != Expr::unknown());
        // What a function is given is written out by its caller.
        let is_given = |value: &Expr| matches!(parts_in(value), [Part::Given(_)]);
        self.is_plain = is_plain && found.iter().all(is_given);
        if found.is_empty() {
            // `const { data } = await send("/orders")`
            self.giving.truncate(calls);
            found.push(self.unnamed(at));
        }
        Some(found)
    }

    /// Something that nobody says, under its name. One that hides an import has none.
    fn unnamed(&mut self, at: &Name) -> Expr {
        self.is_plain = false;
        match self.is_imported(&at.1) {
            true => Expr::unknown(),
            false => Expr::Text(vec![Part::Name(at.1.clone())]),
        }
    }

    pub(super) fn is_imported(&self, name: &str) -> bool {
        let first = name.split('.').next().unwrap_or(name);
        self.ctx.import_sources.contains_key(first)
    }

    /// An argument of the function around it, that is `called` so where it is read.
    fn given(&mut self, at: &Name, called: &Name) -> Vec<Expr> {
        let Some(taken) = self.places.taken(at) else {
            return vec![self.unnamed(called)];
        };
        if self.inside != Some(at.0) {
            // `createClient` in `createClient = (base) => ({ get: (path) => fetch(base + path) })`
            let maker = || (at.0 != self.reading).then(|| self.places.node_of(at.0));
            return match self.places.made_by(at.0).or_else(maker) {
                Some(maker) => self.made_with(maker, &taken, called),
                None => vec![self.unnamed(called)],
            };
        }
        if taken.member == REST {
            return vec![Expr::Object(Vec::new())];
        }
        vec![Expr::Text(vec![Part::Given(Given {
            at: taken.at,
            member: taken.member,
            or: taken.or.and_then(|default| self.instead(default)).map(Box::new),
        })])]
    }

    /// What stands for an argument that is not given, when it is written out: a text, or an
    /// object with something in it.
    fn instead(&mut self, default: Node<'t>) -> Option<Expr> {
        let is_one = |value: &Expr| match value {
            Expr::Text(_) => value.as_written().is_some(),
            Expr::Object(members) => !members.is_empty(),
        };
        let values = self.value(default);
        Some(one_of(values)).filter(is_one)
    }

    /// What the constructor of a class is given where the file makes one:
    /// `new Client("/api")`, or a function that makes other ones: `createClient("/api")`.
    /// When the file does not do so, all that is known is what stands for an argument that is
    /// not given.
    fn made_with(&mut self, maker: Node<'t>, taken: &Taken<'t>, called: &Name) -> Vec<Expr> {
        self.is_plain = false;
        let default = taken.or.map_or_else(Vec::new, |default| self.value(default));
        let made = self.made.get(&maker.id());
        let is_called_often = is_function(maker) && made.is_some_and(|made| made.len() > MOST_VALUES);
        let made = made.map(|made| made.iter().take(MOST_VALUES + 1).copied().collect::<Vec<_>>());
        let Some(made) = made.filter(|_| !is_called_often) else {
            let front = self.unnamed(called);
            return match (parts_in(&front), default.is_empty()) {
                ([front], false) => behind(front, &default),
                _ => vec![front],
            };
        };
        let mut found = Vec::new();
        for new in made {
            let given = arguments(new).get(taken.at).map(|given| self.value(*given));
            let of = |given: Expr| match taken.member.as_str() {
                "" => Some(given),
                member => given.member(member),
            };
            let given: Vec<Expr> = given.into_iter().flatten().filter_map(of).collect();
            found.extend(if given.is_empty() { default.clone() } else { given });
        }
        // `load("orders", "/open")` and `load("users", "/new")`: what goes with what?
        let found = settled(found);
        match is_function(maker) && found.len() > 1 {
            true => vec![self.unnamed(called)],
            false => found,
        }
    }

    /// The value of `ROUTES.orders.list` when the object is written in the file.
    fn member_of(&self, (place, name): &Name) -> Option<Node<'t>> {
        let mut end = name.len();
        while let Some(dot) = name[..end].rfind('.') {
            end = dot;
            if name[..end] == *"this" {
                break;
            }
            if let Some(object) = self.places.value(&(*place, name[..end].to_string())) {
                return self.inside_of(object, &name[end + 1..]);
            }
        }
        None
    }

    /// What `list.url` is in an object that is written out.
    pub(super) fn inside_of(&self, object: Node<'t>, members: &str) -> Option<Node<'t>> {
        let mut at = object;
        for member in members.split('.') {
            at = self.member_in(self.literal(at)?, member)?;
        }
        Some(at)
    }

    /// A member of an object that is written out. A file that a program has made can have
    /// one with thousands of them, and use each.
    fn member_in(&self, object: Node<'t>, name: &str) -> Option<Node<'t>> {
        let mut members = self.members.borrow_mut();
        let of_object = members
            .entry(object.id())
            .or_insert_with(|| named_members(object, self.ctx.src));
        of_object.get(name).copied()
    }

    /// The object that a value is, also `Object.freeze({ ... })` and one with another name.
    fn literal(&self, value: Node<'t>) -> Option<Node<'t>> {
        let mut at = unwrap(value);
        for _ in 0..8 {
            at = match at.kind() {
                "object" | "enum_declaration" => return Some(at),
                "call_expression" if self.is_frozen(at) => unwrap(*arguments(at).first()?),
                "identifier" => self.places.value(&self.places.at(text(at, self.ctx.src), at))?,
                _ => return None,
            };
        }
        None
    }

    fn is_frozen(&self, call: Node) -> bool {
        function_of(call).and_then(|f| dotted(f, self.ctx.src)).as_deref() == Some("Object.freeze")
    }

    /// An object with what is known of its members.
    fn object(&mut self, object: Node<'t>) -> Expr {
        let mut found = Vec::new();
        let is_enum = object.kind() == "enum_declaration";
        let body = if is_enum {
            object.child_by_field_name("body")
        } else {
            Some(object)
        };
        let mut c = object.walk();
        let members: Vec<Node> = body.map_or(Vec::new(), |b| b.named_children(&mut c).take(MOST_MEMBERS).collect());
        for member in members {
            let part = |name: &str| member.child_by_field_name(name);
            let (name, value) = match member.kind() {
                "pair" => (member_name(part("key"), self.ctx.src), part("value")),
                "enum_assignment" => (member_name(part("name"), self.ctx.src), part("value")),
                "shorthand_property_identifier" => (Some(text(member, self.ctx.src).to_string()), Some(member)),
                "spread_element" => {
                    found.extend(member.named_child(0).map_or(Vec::new(), |of| self.spread(of)));
                    continue;
                }
                _ => continue,
            };
            let (Some(name), Some(value)) = (name, value.filter(|v| !is_function_value(*v))) else {
                continue;
            };
            let is_plain = self.is_plain;
            let value = self.value(value);
            if !is_called_an_address(&name) {
                self.is_plain = is_plain;
            }
            // `method: undefined` is not given.
            if value.is_empty() {
                continue;
            }
            let value = one_of(settled(value));
            if !BESIDE.contains(&name.as_str()) || request::is_address(parts_in(&value)) {
                found.push(Member::Is(name, value));
            }
        }
        Expr::Object(found)
    }

    /// What an object has of another one. What it has only in some cases is not known:
    /// `...(body && { method: "POST", body })`.
    fn spread(&mut self, of: Node<'t>) -> Vec<Member> {
        let mut values = self.value(of);
        let of = unwrap(of);
        let operator = of.child_by_field_name("operator").map(|o| o.kind());
        if of.kind() == "ternary_expression" || operator == Some("&&") {
            values.push(Expr::Object(Vec::new()));
        }
        members_of(one_of(settled(values)))
    }

    /// `new URL(path, base)`: a path that begins with a slash is one of the host. And
    /// `new Request(url, options)`, which has all of a request.
    fn made(&mut self, new: Node<'t>) -> Vec<Expr> {
        let class = new
            .child_by_field_name("constructor")
            .map(|class| text(class, self.ctx.src));
        let args = arguments(new);
        let Some(first) = args.first().filter(|_| matches!(class, Some("Request" | "URL"))) else {
            return vec![Expr::unknown()];
        };
        let paths = self.value(*first);
        if class == Some("Request") {
            let options = args.get(1).map_or(Vec::new(), |options| self.spread(*options));
            let request = |given: Expr| {
                let url = Member::Is("url".to_string(), given.address().unwrap_or_else(Expr::unknown));
                // `new Request(request, { headers })` has the method of the other one.
                let is_whole = matches!(given, Expr::Object(_)) || matches!(parts_in(&given), [Part::Given(_)]);
                let whole = if is_whole { members_of(given) } else { Vec::new() };
                Expr::Object(whole.into_iter().chain(options.clone()).chain([url]).collect())
            };
            return paths.into_iter().map(request).collect();
        }
        let Some(base) = args.get(1) else { return paths };
        let base = one_of(settled(self.value(*base))).into_parts();
        let host = match base.as_slice() {
            [] => Vec::new(),
            [Part::Written(text), ..] if text.contains("://") => {
                let path = text
                    .find("://")
                    .and_then(|at| text[at + 3..].find('/').map(|end| at + 3 + end));
                vec![Part::Written(text[..path.unwrap_or(text.len())].to_string())]
            }
            _ => vec![Part::Unknown],
        };
        let is_whole = |path: &Expr| match parts_in(path) {
            parts @ [Part::Written(_), ..] => request::is_address(parts),
            [Part::Given(_) | Part::Name(_) | Part::Result(_), ..] => true,
            _ => false,
        };
        let behind = |path: Expr| {
            let mut whole = host.clone();
            path.into_parts()
                .into_iter()
                .for_each(|part| request::push(&mut whole, part));
            Expr::Text(whole)
        };
        let known = paths.into_iter().map(|path| match is_whole(&path) {
            true => behind(path),
            false => Expr::unknown(),
        });
        known.collect()
    }

    fn called(&mut self, call: Node<'t>) -> Vec<Expr> {
        let first = arguments(call).first().copied();
        if let Some((object, method)) = method_of(call, self.ctx.src) {
            if SAME_TEXT.contains(&method) {
                return self.value(object);
            }
        }
        let name = function_of(call).and_then(|f| dotted(f, self.ctx.src));
        if let (Some("Object.freeze" | "String" | "encodeURI"), Some(first)) = (name.as_deref(), first) {
            return self.value(first);
        }
        self.is_plain = false;
        let Some(callee) = self.callee(call) else {
            return vec![Expr::unknown()];
        };
        let results = callee.here.map(|function| self.results(function));
        if results.as_ref().is_some_and(Vec::is_empty) {
            return vec![Expr::unknown()];
        }
        let mut given = Vec::new();
        for arg in arguments(call) {
            let arg = one_of(settled(self.value(arg)));
            given.push(self.without_names(arg).bounded());
        }
        if self.only_gives(call) {
            self.giving.push(call.id());
        }
        let name = callee.name;
        match results {
            Some(results) => results.iter().map(|result| result.with(&given)).collect(),
            None => vec![Expr::Text(vec![Part::Result(Call { name, given })])],
        }
    }

    /// Whether a call that is read as a part of an address sends no request itself:
    /// `orderUrl(id)`. What `api.get("/next")` or `await start("/upload")` answers can be an
    /// address too, but then there are two requests.
    fn only_gives(&self, call: Node) -> bool {
        // `await start<Upload>("/upload")` is a call of `await start` (see `function_of`).
        let function = call.child_by_field_name("function");
        let is_awaited =
            self.places.is_awaited(call) || function.is_some_and(|function| function.kind() == "await_expression");
        let is_verb = method_of(call, self.ctx.src).is_some_and(|(_, method)| is_route_verb(method));
        !is_awaited && !is_verb
    }

    /// The same without the names that lead nowhere. The first one stays when something
    /// stands behind it: `${basePath}/orders`.
    pub(super) fn without_names(&self, value: Expr) -> Expr {
        let known = |name: &str| self.is_imported(name);
        match value {
            Expr::Text(parts) => {
                let is_front = |i: usize| i == 0 && parts.len() > 1;
                let quiet = |(i, part): (usize, &Part)| match part {
                    Part::Name(name) if !known(name) && !is_front(i) => Part::Unknown,
                    part => part.clone(),
                };
                Expr::Text(parts.iter().enumerate().map(quiet).collect())
            }
            Expr::Object(members) => {
                let quiet = |member| match member {
                    Member::Is(name, value) => Member::Is(name, self.without_names(value)),
                    Member::AllOf(value) => Member::AllOf(self.without_names(value)),
                };
                Expr::Object(members.into_iter().map(quiet).collect())
            }
        }
    }

    /// The addresses that a function of the file gives. Nothing for one that gives none.
    pub(super) fn results(&mut self, function: Node<'t>) -> Vec<Expr> {
        if let Some(known) = self.results.get(&function.id()) {
            return known.clone();
        }
        // Ends a circle.
        self.results.insert(function.id(), Vec::new());
        let calls = self.giving.len();
        let place = self.places.around(function);
        let mut texts = Vec::new();
        for value in results_of(function).into_iter().take(2 * MOST_VALUES) {
            texts.extend(self.values(value, Some(place)).0);
        }
        // `if (!path) return "/"` is there for nobody who asks for something.
        let is_top = |value: &Expr| value.as_written() == Some("/");
        if texts.iter().any(|value| !is_top(value)) {
            texts.retain(|value| !is_top(value));
        }
        let texts = settled(texts);
        let is_one = |value: &Expr| self.can_be_address(value, place);
        let found = match texts.len() <= MOST_VALUES && texts.iter().any(is_one) {
            true => texts
                .into_iter()
                .map(|value| self.without_names(value).bounded())
                .collect(),
            false => Vec::new(),
        };
        if found.is_empty() {
            // `return send("/orders")`
            self.giving.truncate(calls);
        }
        self.results.insert(function.id(), found.clone());
        found
    }

    /// Whether a function that gives this can be asked for an address: it is one, or it is
    /// one that the function was given.
    fn can_be_address(&self, value: &Expr, place: usize) -> bool {
        let parts = parts_in(value);
        let of_argument = |given: &Given| is_called_an_address(self.argument_name(place, given));
        match parts {
            _ if request::is_address(parts) => true,
            [Part::Name(name)] => self.is_imported(name) && is_called_an_address(name),
            [Part::Result(call)] => gives_an_address(&call.name),
            [.., Part::Given(given)] => of_argument(given),
            _ => false,
        }
    }

    /// What the function at `place` calls something that it is given.
    pub(super) fn argument_name<'g>(&'g self, place: usize, given: &'g Given) -> &'g str {
        match given.member.rsplit('.').next() {
            Some(member) if !member.is_empty() => member,
            _ => self.places.argument(place, given.at),
        }
    }

    /// The function that a call runs, when it can be one of the project.
    pub(super) fn callee(&self, call: Node<'t>) -> Option<Callee<'t>> {
        self.function_at(function_of(call)?)
    }

    /// The function that is named at a node.
    pub(super) fn function_at(&self, function: Node<'t>) -> Option<Callee<'t>> {
        match function.kind() {
            "identifier" => self.function_named(function, 0),
            "member_expression" => {
                let object = default_of(function.child_by_field_name("object")?);
                let method = text(function.child_by_field_name("property")?, self.ctx.src);
                let is_one = !OF_TEXTS.contains(&method);
                is_one.then(|| self.function_on(object, method, function, 0))?
            }
            _ => None,
        }
    }

    fn function_named(&self, name: Node<'t>, steps: usize) -> Option<Callee<'t>> {
        let written = text(name, self.ctx.src);
        let at = self.places.at(written, name);
        let of = |here| Callee {
            name: written.to_string(),
            here,
        };
        if let Some(function) = self.places.definition(&at) {
            return (!is_class(function)).then(|| of(Some(function)));
        }
        match self.places.value(&at) {
            // `const load = send`
            Some(value) if value.kind() == "identifier" && steps < 4 => self.function_named(value, steps + 1),
            // `const request = useRequest()`
            Some(value) => {
                let call = Some(value).filter(|value| value.kind() == "call_expression")?;
                let name = format!("{}()", text(self.maker_in(call)?, self.ctx.src));
                Some(Callee { name, here: None })
            }
            // `const { get } = useApi()`
            None if self.places.is_bound(&at) => {
                let piece = self.places.piece(&at).filter(|_| steps < 4)?;
                let is_member = !matches!(piece.member.as_str(), "" | REST);
                let is_only = is_member && piece.or.is_none() && !self.held.contains_key(&at);
                is_only.then(|| self.function_on(piece.object, &piece.member, piece.object, steps + 1))?
            }
            None => self.is_of_project(written).then(|| of(None)),
        }
    }

    /// The function `method` of what stands in front of it.
    fn function_on(&self, object: Node<'t>, method: &str, at: Node<'t>, steps: usize) -> Option<Callee<'t>> {
        let elsewhere = |on: String| Callee {
            name: format!("{on}.{method}"),
            here: None,
        };
        let place = self.places.around(at);
        let has_base = || {
            let class = self.places.class_of(place);
            class.is_some_and(|class| !children_of_kind(class, "class_heritage").is_empty())
        };
        if object.kind() == "super" {
            return has_base().then(|| elsewhere("super".to_string()));
        }
        if object.kind() == "this" {
            let field = self.places.at(&format!("this.{method}"), at);
            let here = self
                .places
                .method(method, place)
                .or_else(|| self.places.definition(&field));
            // Without one it can only be that of a base class.
            let is_there = here.is_some() || (!self.places.holds(&field) && has_base());
            return is_there.then(|| Callee {
                here,
                ..elsewhere("this".to_string())
            });
        }
        // `useApi().get(...)`, `new Api().get(...)`
        if maker_of(object).is_some() {
            let maker = self.maker_in(object)?;
            return Some(elsewhere(format!("{}()", text(maker, self.ctx.src))));
        }
        let written = name_of(object, self.ctx.src)?;
        let of = self.places.at(&written, object);
        // `Api.get(...)` of a class of this file
        if let Some(class) = self.places.definition(&of).filter(|class| is_class(*class)) {
            let here = self.places.method(method, self.places.around(class))?;
            return Some(Callee {
                here: Some(here),
                ..elsewhere(written)
            });
        }
        // `(http = api) => http.get("/orders")`
        if let Some(value) = self.places.value(&of).or_else(|| self.default_at(&of)) {
            if let Some(object) = self.literal(value) {
                let here = self.inside_of(object, method).filter(|f| is_function(*f))?;
                return Some(Callee {
                    here: Some(here),
                    ..elsewhere(written)
                });
            }
            // `const api = useApi()`, `const api = shared`
            let value = unwrap(value);
            let is_named = value.kind() == "identifier" || maker_of(value).is_some();
            return match is_named && steps < 4 {
                true => self.function_on(value, method, value, steps + 1),
                false => None,
            };
        }
        // `path.startsWith("/")` of a string asks for nothing.
        let is_own_type = |name: &str| name.starts_with(char::is_uppercase) && !is_builtin(name);
        let is_typed = self.places.type_of(&of).is_some_and(is_own_type);
        let is_elsewhere = !self.places.is_bound(&of) && self.is_of_project(&written);
        (is_typed || is_elsewhere).then(|| elsewhere(written))
    }

    /// The function or the class that makes something, when it can be one of the project:
    /// `useApi` in `useApi()`.
    fn maker_in(&self, made: Node<'t>) -> Option<Node<'t>> {
        let maker = maker_of(made)?;
        let name = dotted(maker, self.ctx.src)?;
        let at = self.places.at(&name, maker);
        let is_one = self.places.is_definition(&at) || (!self.places.is_bound(&at) && self.is_of_project(&name));
        is_one.then_some(maker)
    }

    /// Whether the file imports a name from a file of the project, or can do so.
    pub(super) fn is_of_project(&self, name: &str) -> bool {
        let first = name.split('.').next().unwrap_or(name);
        let source = self.ctx.import_sources.get(first);
        source.is_some_and(|(module, _)| !is_package(module) || speaks_of_requests(name))
    }
}

/// Whether a module is written like one that is installed: `react`, `node:path`. A name with
/// an owner (`@acme/client`) can be that of a package in the same repository.
pub(super) fn is_package(module: &str) -> bool {
    !module.starts_with(['.', '/', '~', '#', '@']) && !module.starts_with("src/")
}

/// Whether something of a package can be what other programs are asked with.
pub(super) fn speaks_of_requests(name: &str) -> bool {
    let words = split_words(name);
    let is_one = |word: &String| {
        matches!(
            word.as_str(),
            "api" | "axios" | "client" | "fetch" | "fetcher" | "http" | "request" | "requests" | "rest"
        )
    };
    words.iter().any(is_one)
}

fn is_word_for_an_address(word: &str) -> bool {
    matches!(
        word,
        "address" | "endpoint" | "href" | "path" | "pathname" | "resource" | "route" | "uri" | "url"
    )
}

/// Whether the last word of a name says that it is an address.
pub(super) fn is_called_an_address(name: &str) -> bool {
    let words = split_words(name.rsplit('.').next().unwrap_or(name));
    words.last().is_some_and(|word| is_word_for_an_address(word))
}

/// Whether the name of a function says that it gives an address: `orderUrl`, `bankApi`,
/// `routes.order`, but not `api.get`.
pub(super) fn gives_an_address(name: &str) -> bool {
    let (on, last) = name.rsplit_once('.').unwrap_or(("", name));
    let has = |name: &str, is_one: &dyn Fn(&str) -> bool| split_words(name).iter().any(|word| is_one(word));
    let words = split_words(last);
    let is_group =
        |word: &str| matches!(word, "endpoints" | "paths" | "routes" | "urls") || is_word_for_an_address(word);
    let is_sent = is_route_verb(last) || last == "request";
    has(last, &is_word_for_an_address)
        // `bankApi(id)`, while `api("/orders")` is a client.
        || (on.is_empty() && words.len() > 1 && words.last().is_some_and(|word| word == "api"))
        || (!is_sent && has(on, &is_group))
}

/// The places where a file makes its classes and calls its functions.
fn made_in<'t>(places: &Places<'_, 't>, src: &[u8]) -> HashMap<usize, Vec<Node<'t>>> {
    let mut made: HashMap<usize, Vec<Node<'t>>> = HashMap::new();
    for call in &places.calls {
        let named = call.child_by_field_name("constructor").or_else(|| function_of(*call));
        let named = named.filter(|named| named.kind() == "identifier");
        if let Some(maker) = named.and_then(|name| places.definition(&places.at(text(name, src), name))) {
            made.entry(maker.id()).or_default().push(*call);
        }
    }
    made
}

fn is_class(node: Node) -> bool {
    is_class_value(node) || node.kind().ends_with("class_declaration")
}

pub(super) fn is_function(node: Node) -> bool {
    is_function_value(node) || matches!(node.kind(), "method_definition" | "function_declaration")
}

/// `client` in `(options.client ?? client).get(...)`: what is used when nothing is given.
pub(super) fn default_of(object: Node) -> Node {
    let object = unwrap(object);
    let is_choice = |o: Node| object.kind() == "binary_expression" && matches!(o.kind(), "??" | "||");
    match object.child_by_field_name("operator") {
        Some(operator) if is_choice(operator) => object.child_by_field_name("right").map_or(object, unwrap),
        _ => object,
    }
}

/// `useApi` in `useApi()`, `Api` in `new Api()`.
fn maker_of(node: Node) -> Option<Node> {
    let maker = match node.kind() {
        "call_expression" => function_of(node),
        "new_expression" => node.child_by_field_name("constructor"),
        _ => None,
    };
    maker.filter(|maker| maker.kind() == "identifier")
}

/// The members of an object or of an enum by their names, each with its value. One like
/// `get(url) { ... }` is the function itself.
fn named_members<'t>(object: Node<'t>, src: &[u8]) -> HashMap<String, Node<'t>> {
    let mut found = HashMap::new();
    let body = object.child_by_field_name("body").unwrap_or(object);
    let mut c = body.walk();
    for member in body.named_children(&mut c) {
        let part = |name: &str| member.child_by_field_name(name);
        let (name, value) = match member.kind() {
            "pair" => (member_name(part("key"), src), part("value")),
            "enum_assignment" => (member_name(part("name"), src), part("value")),
            "method_definition" => (member_name(part("name"), src), Some(member)),
            "shorthand_property_identifier" => (Some(text(member, src).to_string()), Some(member)),
            _ => continue,
        };
        if let Some((name, value)) = name.zip(value) {
            found.entry(name).or_insert(value);
        }
    }
    found
}

fn parts_in(value: &Expr) -> &[Part] {
    match value {
        Expr::Text(parts) => parts,
        Expr::Object(_) => &[],
    }
}

/// `front` with the path of each address behind it.
fn behind(front: &Part, addresses: &[Expr]) -> Vec<Expr> {
    let whole = |address: &Expr| {
        let path = request::path_of(&address.clone().into_parts());
        Expr::Text(std::iter::once(front.clone()).chain(path).collect())
    };
    addresses.iter().map(whole).collect()
}

/// Each address once, without what stands behind its path.
fn settled(values: Vec<Expr>) -> Vec<Expr> {
    let (objects, texts): (Vec<Expr>, Vec<Expr>) = values.into_iter().partition(|v| matches!(v, Expr::Object(_)));
    let texts = texts.into_iter().map(|text| request::without_query(text.into_parts()));
    let texts = request::distinct(texts.collect()).into_iter().map(Expr::Text);
    objects.into_iter().chain(texts).collect()
}

/// The only one of several, or something that is not known. Of objects it is known what
/// none of them has: `...(dispatcher ? { dispatcher } : {})` says nothing of a `method`.
fn one_of(mut values: Vec<Expr>) -> Expr {
    if values.len() == 1 {
        return values.remove(0);
    }
    let mut members = Vec::new();
    for value in &values {
        let Expr::Object(of_value) = value else {
            return Expr::unknown();
        };
        members.extend(of_value.iter().map(|member| match member {
            Member::Is(name, _) => Member::Is(name.clone(), Expr::unknown()),
            Member::AllOf(_) => Member::AllOf(Expr::unknown()),
        }));
    }
    match values.is_empty() {
        true => Expr::unknown(),
        false => Expr::Object(members),
    }
}
