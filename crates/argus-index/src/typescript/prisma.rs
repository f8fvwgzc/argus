//! Prisma: a client of it has a property for each model of the schema, so
//! `db.orderItem.create(...)` writes the table of `model OrderItem`.
//!
//! Other libraries are called in the same way, and a client can have any name. So the
//! file is asked what `db` is: something that is made of the class `PrismaClient` or has
//! its type, or what a transaction gives (`db.$transaction(async (tx) => ...)`). A client
//! of another file is told by the name of the import, and that file tells which of its
//! names are clients ([`fact::MODEL_CLIENT`]); the resolver joins the two.

use super::addresses::results_of;
use super::data::{is_database, last_segment};
use super::places::{Name, Places};
use super::routers::{called, method_of};
use super::strings::dotted;
use super::{arguments, children_of_kind, is_class_value, is_function_value, lines, text, unwrap, Ctx, Scope};
use crate::facts::{fact_about, fact_site};
use argus_core::{described, fact};
use std::collections::HashMap;
use tree_sitter::Node;

/// Operations of a model that only read.
const READS: &[&str] = &[
    "aggregate",
    "count",
    "findFirst",
    "findFirstOrThrow",
    "findMany",
    "findUnique",
    "findUniqueOrThrow",
    "groupBy",
];

/// Operations of a model that write.
const WRITES: &[&str] = &[
    "create",
    "createMany",
    "createManyAndReturn",
    "delete",
    "deleteMany",
    "update",
    "updateMany",
    "updateManyAndReturn",
    "upsert",
];

/// The class that Prisma makes of a schema, and the type of what a transaction gives.
const CLASS: &str = "PrismaClient";
const TRANSACTION: &str = "TransactionClient";

/// The package that has them, when they are not made into a folder of the project.
const PACKAGE: &str = "@prisma/client";

/// Types that have the members of the one that they are given.
const SAME_MEMBERS: &[&str] = &[
    "Awaited",
    "NonNullable",
    "Omit",
    "Partial",
    "Pick",
    "Readonly",
    "Required",
];

/// Most steps from a name to what shows that it is a client.
const MOST_STEPS: usize = 32;

/// What is known of something that a call is made on.
#[derive(Clone, PartialEq)]
enum Client {
    /// The file shows that it is a client of Prisma.
    Shown,
    /// It is what another file has under this name, or something of that class:
    /// `db`, `PrismaService`, `connect()`.
    From(String),
}

/// The clients of a file.
#[derive(Default)]
pub(super) struct Clients {
    /// What a call on a model is made on, by the id of the call.
    calls: HashMap<usize, Client>,
    /// Names of the file that other files can import, each with the client of another file
    /// that it is made of, "" for one that is made here.
    told: Vec<(String, String)>,
}

/// `db`, `orderItem` and `create` for `db.orderItem.create(...)`.
fn on_a_model<'t, 's>(call: Node<'t>, src: &'s [u8]) -> Option<(Node<'t>, &'s str, &'s str)> {
    let (model, operation) = method_of(call, src)?;
    if !READS.contains(&operation) && !WRITES.contains(&operation) {
        return None;
    }
    let model = unwrap(model);
    let name = model
        .child_by_field_name("property")
        .filter(|_| model.kind() == "member_expression")?;
    let name = text(name, src);
    let client = model.child_by_field_name("object")?;
    (!name.starts_with(['$', '#'])).then_some((unwrap(client), name, operation))
}

/// Whether a file can have something of Prisma in it: only then it is read for it.
fn can_have_one(src: &[u8]) -> bool {
    let is_name = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || !c.is_ascii();
    let is_gap = |c: u8| c.is_ascii_whitespace() || matches!(c, b'?' | b'!');
    let before = |at: usize, skipped: &dyn Fn(u8) -> bool| (0..at).rev().find(|i| !skipped(src[*i]));
    // `db.order` in front of `.create(`
    let is_on_a_member = |at: usize| {
        let name = before(at, &is_gap).filter(|end| is_name(src[*end]));
        let front = name.and_then(|end| before(end, &is_name));
        let dot = front.and_then(|front| before(front + 1, &is_gap));
        dot.is_some_and(|dot| src[dot] == b'.')
    };
    (0..src.len()).any(|at| match src[at] {
        b'P' => src[at..].starts_with(CLASS.as_bytes()),
        b'T' => src[at..].starts_with(TRANSACTION.as_bytes()),
        b'.' => {
            let rest = &src[at + 1..];
            let is_it =
                |name: &&str| rest.starts_with(name.as_bytes()) && matches!(rest.get(name.len()), Some(b'(' | b'<'));
            READS.iter().chain(WRITES).any(is_it) && is_on_a_member(at)
        }
        _ => false,
    })
}

/// How the name of a variable or of its class speaks for a client: as one of Prisma, or
/// only as one of some database.
fn speaks(name: &str) -> Option<&'static str> {
    let name = name.trim_end_matches("()");
    if last_segment(name).contains("prisma") {
        return Some(fact::BY_CLIENT);
    }
    is_database(name).then_some(described::BY_CLIENT)
}

/// Reads the clients of a file.
pub(super) fn read(root: Node, ctx: &Ctx) -> Clients {
    if !can_have_one(ctx.src) {
        return Clients::default();
    }
    let places = Places::of(root, ctx.src);
    let names: Vec<String> = places.names_of_file().into_iter().map(str::to_string).collect();
    let mut reader = Reader {
        ctx,
        src: ctx.src,
        places,
        held: HashMap::new(),
        known: HashMap::new(),
        of_nodes: HashMap::new(),
    };
    let calls = std::mem::take(&mut reader.places.calls);
    reader.note_values(&calls);
    let mut clients = Clients::default();
    for call in &calls {
        let on = on_a_model(*call, ctx.src);
        if let Some(client) = on.and_then(|(client, ..)| reader.client(client, MOST_STEPS)) {
            clients.calls.insert(call.id(), client);
        }
    }
    clients.told = reader.told(names);
    clients
}

struct Reader<'c, 's, 't> {
    ctx: &'c Ctx<'s>,
    src: &'s [u8],
    places: Places<'s, 't>,
    /// All that a name is given in the file.
    held: HashMap<Name, Vec<Node<'t>>>,
    /// What was found for a name, and for what a function hands back or a type stands for,
    /// by its node. Both begin with nothing, which ends a circle.
    known: HashMap<Name, Option<Client>>,
    of_nodes: HashMap<usize, Option<Client>>,
}

impl<'t> Reader<'_, '_, 't> {
    fn note_values(&mut self, calls: &[Node<'t>]) {
        let mut given = std::mem::take(&mut self.places.held);
        given.append(&mut self.places.defaults);
        // `db.$transaction(async (tx) => ...)`: the function is given the same client.
        for call in calls {
            let on = method_of(*call, self.src).filter(|(_, method)| *method == "$transaction");
            let function = arguments(*call)
                .first()
                .map(|f| unwrap(*f))
                .filter(|f| is_function_value(*f));
            if let (Some((client, _)), Some(function)) = (on, function) {
                given.extend(self.places.first_parameter(function).map(|tx| (tx, client)));
            }
        }
        for (name, value) in given {
            self.held.entry(name).or_default().push(value);
        }
    }

    /// One of several things that a value can be: the one that is shown here, or the first
    /// of another file.
    fn one_of(&mut self, values: &[Node<'t>], left: usize) -> Option<Client> {
        let mut found: Vec<Client> = Vec::new();
        for value in values {
            found.extend(self.client(*value, left));
        }
        let shown = found.contains(&Client::Shown).then_some(Client::Shown);
        shown.or_else(|| found.into_iter().next())
    }

    /// What is known of the value of an expression, when it is a client or something of
    /// another file.
    fn client(&mut self, value: Node<'t>, left: usize) -> Option<Client> {
        let left = left.checked_sub(1)?;
        let value = unwrap(value);
        let part = |name: &str| value.child_by_field_name(name);
        match value.kind() {
            "new_expression" => self.class(part("constructor")?, left),
            "call_expression" => self.result(value, left),
            // `global.prisma ?? new PrismaClient()`
            "binary_expression" => {
                let is_either = part("operator").is_some_and(|o| matches!(o.kind(), "??" | "||"));
                let sides: Vec<Node> = [part("left"), part("right")].into_iter().flatten().collect();
                self.one_of(&sides, left).filter(|_| is_either)
            }
            "ternary_expression" => {
                let sides = [part("consequence"), part("alternative")];
                self.one_of(&sides.into_iter().flatten().collect::<Vec<_>>(), left)
            }
            "assignment_expression" => self.client(part("right")?, left),
            "identifier" | "member_expression" => self.named(value, left),
            _ => None,
        }
    }

    /// What a call gives: `db.$extends(...)` a client like `db`, `createClient()` what the
    /// function hands back.
    fn result(&mut self, call: Node<'t>, left: usize) -> Option<Client> {
        if let Some((client, method)) = method_of(call, self.src) {
            return self.client(client, left).filter(|_| method == "$extends");
        }
        self.returned(called(call)?, left)
    }

    /// What the function of this name hands back.
    fn returned(&mut self, function: Node<'t>, left: usize) -> Option<Client> {
        let name = dotted(function, self.src)?;
        let at = self.places.at(&name, function);
        match self.places.definition(&at) {
            Some(function) => self.returned_by(function, left),
            None => self.imported(&at, &name).map(|name| Client::From(format!("{name}()"))),
        }
    }

    fn returned_by(&mut self, function: Node<'t>, left: usize) -> Option<Client> {
        self.once(function, |reader| reader.one_of(&results_of(function), left))
    }

    /// Looks for the client of a node, but only the first time.
    fn once(&mut self, node: Node<'t>, find: impl FnOnce(&mut Self) -> Option<Client>) -> Option<Client> {
        if let Some(known) = self.of_nodes.get(&node.id()) {
            return known.clone();
        }
        self.of_nodes.insert(node.id(), None);
        let found = find(self);
        self.of_nodes.insert(node.id(), found.clone());
        found
    }

    /// Whether something of a class is a client: `PrismaClient`, or one that extends it.
    fn class(&mut self, class: Node<'t>, left: usize) -> Option<Client> {
        let left = left.checked_sub(1)?;
        let class = unwrap(class);
        if is_class_value(class) || class.kind().ends_with("class_declaration") {
            let heritage = children_of_kind(class, "class_heritage").into_iter().next()?;
            let clause = children_of_kind(heritage, "extends_clause").into_iter().next();
            // The grammar of JavaScript has no clause there.
            let base = clause.map_or(heritage.named_child(0), |c| c.child_by_field_name("value"));
            return self.class(base?, left);
        }
        let name = dotted(class, self.src)?;
        if self.is_generated(&name) {
            return Some(Client::Shown);
        }
        let at = self.places.at(&name, class);
        match self.places.definition(&at) {
            Some(class) => self.class(class, left),
            None => self.imported(&at, &name).map(Client::From),
        }
    }

    /// Whether a name is that of the class or of the type which Prisma makes: it is
    /// imported under that name, or as `Prisma.TransactionClient`.
    fn is_generated(&self, name: &str) -> bool {
        let (first, member) = name.split_once('.').unwrap_or((name, ""));
        let is_it = |name: &str| matches!(name, CLASS | TRANSACTION);
        match self.ctx.import_sources.get(first) {
            Some((_, original)) if member.is_empty() => is_it(original),
            Some(_) => is_it(member),
            // `const { PrismaClient } = client` after `import client from "@prisma/client"`
            None => name == CLASS && self.ctx.imports_from(PACKAGE),
        }
    }

    /// The name of something that the file imports: `db`, or `db.prisma` of a module `db`.
    fn imported(&self, at: &Name, name: &str) -> Option<String> {
        let (first, member) = name.split_once('.').unwrap_or((name, ""));
        let (_, original) = self
            .ctx
            .import_sources
            .get(first)
            .filter(|_| !self.places.is_bound(at))?;
        let is_whole = member.is_empty() || (original == "*" && !member.contains('.'));
        is_whole.then(|| name.to_string())
    }

    /// What a variable, a parameter or a field holds: `db`, `this.prisma`.
    fn named(&mut self, node: Node<'t>, left: usize) -> Option<Client> {
        let name = dotted(node, self.src)?;
        let at = self.places.at(&name, node);
        self.held_by(&at, left)
    }

    fn held_by(&mut self, at: &Name, left: usize) -> Option<Client> {
        if let Some(known) = self.known.get(at) {
            return known.clone();
        }
        self.known.insert(at.clone(), None);
        let of_type = self
            .places
            .declared(at)
            .and_then(|declared| self.of_type(declared, left));
        let values = self.held.get(at).cloned().unwrap_or_default();
        let mut found = of_type.or_else(|| self.one_of(&values, left));
        if found.is_none() {
            found = self.imported(at, &at.1).map(Client::From);
        }
        self.known.insert(at.clone(), found.clone());
        found
    }

    /// Whether what has a type is a client: `PrismaClient`, `Prisma.TransactionClient`,
    /// `Omit<PrismaClient, "$on">`, `typeof db`, or `PrismaService` of another file.
    fn of_type(&mut self, written: Node<'t>, left: usize) -> Option<Client> {
        let left = left.checked_sub(1)?;
        match written.kind() {
            "type_annotation" | "parenthesized_type" | "readonly_type" => self.of_type(written.named_child(0)?, left),
            "union_type" | "intersection_type" => {
                let mut c = written.walk();
                let parts: Vec<Node> = written.named_children(&mut c).collect();
                parts.into_iter().find_map(|part| self.of_type(part, left))
            }
            "generic_type" => {
                let name = written.child_by_field_name("name")?;
                let given = children_of_kind(written, "type_arguments").into_iter().next()?;
                let given = given.named_child(0)?;
                match text(name, self.src) {
                    "ReturnType" if given.kind() == "type_query" => self.returned(given.named_child(0)?, left),
                    wrapper if SAME_MEMBERS.contains(&wrapper) => self.of_type(given, left),
                    _ => self.of_type(name, left),
                }
            }
            "type_query" => self.client(written.named_child(0)?, left),
            "type_identifier" | "nested_type_identifier" => {
                let name = text(written, self.src);
                if self.is_generated(name) {
                    return Some(Client::Shown);
                }
                if let Some(alias) = self.places.alias(name) {
                    return self.once(alias, |reader| reader.of_type(alias, left));
                }
                let at = self.places.at(name, written);
                match self.places.definition(&at) {
                    Some(class) => self.class(class, left),
                    None => self.imported(&at, name).map(Client::From),
                }
            }
            _ => None,
        }
    }

    /// Those names of the file by which others can import a client, or what gives one.
    fn told(&mut self, names: Vec<String>) -> Vec<(String, String)> {
        let mut told = Vec::new();
        for name in names {
            let at: Name = (0, name);
            let definition = self.places.definition(&at);
            let alias = self.places.alias(&at.1);
            let gives = definition.filter(|d| !is_class_value(*d) && !d.kind().contains("class"));
            let client = match (gives, definition, alias) {
                (Some(function), ..) => self.returned_by(function, MOST_STEPS),
                (_, Some(class), _) => self.class(class, MOST_STEPS),
                (.., Some(alias)) => self.once(alias, |reader| reader.of_type(alias, MOST_STEPS)),
                _ => self.held_by(&at, MOST_STEPS),
            };
            let of = match client {
                Some(Client::Shown) => String::new(),
                Some(Client::From(name)) if speaks(&name).is_some() => name,
                _ => continue,
            };
            let written = self.places.written(&at);
            let key = match gives {
                Some(_) => written
                    .split(',')
                    .map(|name| format!("{name}()"))
                    .collect::<Vec<_>>()
                    .join(","),
                None => written,
            };
            told.push((key, of));
        }
        told
    }
}

/// A read or a write through a client of Prisma. The table is that of the model, which
/// the schema says.
pub(super) fn call_facts(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some((client, model, operation)) = on_a_model(call, ctx.src) else {
        return;
    };
    let by_name = || dotted(client, ctx.src).and_then(|name| speaks(&name));
    let known = ctx.clients.calls.get(&call.id());
    let (detail, target) = match known {
        Some(Client::Shown) => (Some(fact::BY_CLIENT), ""),
        Some(Client::From(name)) => {
            let said = speaks(name).or_else(by_name);
            (said.or(Some(described::IF_CLIENT)), name.as_str())
        }
        None => (by_name(), ""),
    };
    let Some(detail) = detail else { return };
    let kind = match READS.contains(&operation) {
        true => fact::DB_READ,
        false => fact::DB_WRITE,
    };
    let is_shown = known == Some(&Client::Shown);
    let site = fact_site(ctx.path, scope.owner_id, kind, model, detail, lines(call), is_shown);
    ctx.out.facts.push(fact_about(target, site));
}

/// Says which names of the file are clients, for the files that import them.
pub(super) fn tell_clients(module: &str, ctx: &mut Ctx) {
    for (key, of) in std::mem::take(&mut ctx.clients.told) {
        let site = fact_site(ctx.path, module, fact::MODEL_CLIENT, &key, "", (1, 1), true);
        ctx.out.facts.push(fact_about(&of, site));
    }
}
