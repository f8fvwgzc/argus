//! One name with several definitions: `refund` of three classes, `Button` of two packages,
//! the table `orders` beside a function `orders`. An answer that mixes them is about none of
//! them. A few are answered one by one, and of many each gets a line, so that the next
//! question can name one.

use anyhow::Result;
use argus_core::{kind, NodeLabel, NodeRec};
use argus_retrieve::names::{clean_target, display_name};
use argus_retrieve::roles::{Place, Roles};
use argus_retrieve::{resources, users, Users};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::BTreeMap;

/// Namesakes that get an answer each. Of more, each gets a line.
pub(crate) const ANSWERED: usize = 3;
/// Namesakes that get a line.
const LISTED: usize = 12;
/// Lines of a file up to which it is shown whole for the thing in it that is called like
/// it: beside `Button` of `Button.tsx` stand the props that it takes.
const SMALL_FILE: i64 = 60;

/// One thing that a name stands for.
pub(crate) struct Namesake {
    pub node: NodeRec,
    /// What else is the same thing: in its file the type of a schema or the file itself, and
    /// for a table those of its name in other schemas.
    also: Vec<NodeRec>,
    used: Used,
}

/// Who uses one of the things.
enum Used {
    Code(Users),
    /// Of a table, a queue or a service, in a few words.
    Other(String),
}

/// The things that a name stands for: tables, queues and services, and then the code, the
/// most used first.
pub(crate) struct Namesakes {
    pub all: Vec<Namesake>,
    /// How many of them are no code. They stand in front.
    resources: usize,
    /// How many more stand in tests.
    in_tests: usize,
    /// How many more are a heading, a key or another part of a document.
    in_documents: usize,
}

impl Namesake {
    /// The thing, or its whole file when that is called like it and small.
    pub fn whole(&self) -> &NodeRec {
        self.also.iter().find(|n| is_small_file(n)).unwrap_or(&self.node)
    }

    /// All that a change of it changes. A large file is more than the thing in it, and the
    /// constructor of a class goes with the class.
    pub fn ids(&self) -> Vec<String> {
        let also = self.also.iter().filter(|n| match n.kind.as_str() {
            kind::MODULE => is_small_file(n),
            other => other != kind::METHOD,
        });
        let nodes = std::iter::once(&self.node).chain(also);
        nodes.map(|n| n.id.clone()).collect()
    }
}

impl Namesakes {
    /// `None` when `typed` is no name (a path, an endpoint, a list), or the name of one
    /// thing. `nodes` is what was found for it.
    pub fn of(store: &dyn GraphStore, typed: &str, nodes: &[NodeRec]) -> Result<Option<Namesakes>> {
        let others = resources_called(store, typed, nodes)?;
        Self::among(store, typed, nodes, others)
    }

    /// The same for an answer that shows source, which a table, a queue and a service do not
    /// have.
    pub fn of_code(store: &dyn GraphStore, typed: &str, nodes: &[NodeRec]) -> Result<Option<Namesakes>> {
        Self::among(store, typed, nodes, Vec::new())
    }

    fn among(
        store: &dyn GraphStore,
        typed: &str,
        nodes: &[NodeRec],
        others: Vec<NodeRec>,
    ) -> Result<Option<Namesakes>> {
        let symbols = nodes.iter().filter(|n| n.label == NodeLabel::Symbol);
        let nodes: Vec<NodeRec> = symbols.cloned().collect();
        let is_named = |name: &str| nodes.iter().all(|n| n.name == name);
        if nodes.len() + others.len() < 2 || !name_in(typed).is_some_and(|name| is_named(&name)) {
            return Ok(None);
        }
        let roles = Roles::read(store)?;
        // Who asks for the name of a class or a table does not mean the headings that have it too.
        let only_documents = others.is_empty() && nodes.iter().all(is_of_a_document);
        let (documents, nodes): (Vec<NodeRec>, Vec<NodeRec>) =
            nodes.into_iter().partition(|n| !only_documents && is_of_a_document(n));
        let (tests, code): (Vec<NodeRec>, Vec<NodeRec>) =
            nodes.into_iter().partition(|n| roles.place(n) == Place::ForTests);
        let (things, in_tests) = match code.is_empty() && others.is_empty() {
            true => (same_things(tests), 0),
            false => (same_things(code), same_things(tests).len()),
        };
        let nodes: Vec<NodeRec> = things.iter().map(|(node, _)| node.clone()).collect();
        let others = resources::together(others);
        let users = if nodes.len() + others.len() > 1 {
            users(store, &nodes)?
        } else {
            vec![Users::default(); nodes.len()]
        };
        let mut code: Vec<((NodeRec, Vec<NodeRec>), Users)> = things.into_iter().zip(users).collect();
        code.sort_by_cached_key(|((node, _), users)| {
            let place = (node.file_path.clone(), node.start_line, node.id.clone());
            (roles.place(node), Reverse(users.weight()), place)
        });
        let used = resources::used(store, &others.iter().map(Vec::as_slice).collect::<Vec<_>>())?;
        let others = others.into_iter().map(|mut same| (same.remove(0), same));
        let first = others.zip(used.into_iter().map(Used::Other));
        let code = code.into_iter().map(|(thing, users)| (thing, Used::Code(users)));
        let resources = first.len();
        let all = first.chain(code);
        Ok(Some(Namesakes {
            all: all.map(|((node, also), used)| Namesake { node, also, used }).collect(),
            resources,
            in_tests,
            in_documents: documents.len(),
        }))
    }

    /// Without the services, at which no flow starts or ends. `None` when nothing else is there.
    pub fn without_services(mut self) -> Option<Namesakes> {
        self.all.retain(|d| d.node.label != NodeLabel::Service);
        let is_code = |d: &Namesake| d.node.label == NodeLabel::Symbol;
        self.resources = self.all.iter().take_while(|d| !is_code(d)).count();
        (!self.all.is_empty()).then_some(self)
    }

    /// True when each gets an answer.
    pub fn are_few(&self) -> bool {
        self.all.len() <= ANSWERED
    }

    /// What stands in front of the answers, or of the list.
    pub fn headline(&self, typed: &str) -> String {
        let mut left = match self.in_tests {
            0 => String::new(),
            n => format!(" {n} more in tests are left out."),
        };
        if self.in_documents > 0 {
            left.push_str(&format!(" {} this name too.", parts_of_documents(self.in_documents)));
        }
        match self.all.len() {
            1 if left.is_empty() => String::new(),
            1 if self.in_tests == 0 => format!("`{typed}` names one thing outside documents.{left}\n"),
            1 => format!("`{typed}` names one thing outside tests.{left}\n"),
            n if self.are_few() => format!("`{typed}` names {n} things, each is answered on its own.{left}\n"),
            n => format!("`{typed}` names {n} things. Ask again with one of them.{left}\n"),
        }
    }

    /// What has the name beside the first `shown`, which are answered.
    pub fn others(&self, typed: &str, shown: usize) -> String {
        let mut out = String::new();
        if self.all.len() > shown {
            let n = self.all.len();
            let which = match self.resources {
                0 => format!("the {shown} with the most users"),
                _ => format!("the first {shown}"),
            };
            out.push_str(&format!("`{typed}` names {n} things; {which} are shown. The others:\n"));
            out.push_str(&self.list(shown));
        }
        if self.in_tests > 0 {
            out.push_str(&format!(
                "{} more called `{typed}` in tests are left out.\n",
                self.in_tests
            ));
        }
        if self.in_documents > 0 {
            let parts = parts_of_documents(self.in_documents);
            out.push_str(&format!("{parts} the name `{typed}` too.\n"));
        }
        out
    }

    /// A line for each from the one at `first` on, the way it can be asked for.
    pub fn list(&self, first: usize) -> String {
        let mut out = String::new();
        let listed: Vec<&Namesake> = self.all.iter().skip(first).take(LISTED).collect();
        let users = listed.iter().map(|d| match &d.used {
            Used::Code(users) => Some(users),
            Used::Other(_) => None,
        });
        let (used, behind) = Users::in_a_list(&users.collect::<Vec<_>>());
        for (d, used) in listed.iter().zip(&used) {
            let used = match &d.used {
                Used::Code(_) => used,
                Used::Other(told) => told,
            };
            out.push_str(&format!("- {}\n", self.line(d, used)));
        }
        out.extend(behind.iter().map(|line| format!("{line}\n")));
        let more = self.all.len().saturating_sub(first + LISTED);
        if more > 0 {
            out.push_str(&format!("{more} more are not listed; search_symbols finds them.\n"));
        }
        out
    }

    fn line(&self, d: &Namesake, used: &str) -> String {
        let is_in_a_schema = |n: &&NodeRec| n.label == NodeLabel::DbTable && !n.file_path.is_empty();
        let schemas = d.also.iter().filter(is_in_a_schema).count();
        line(&self.asked_for(d), &d.node, schemas, used)
    }

    /// `Cart.total`, or `shop/cart.py::total` when that alone says which one, or `table orders`.
    fn asked_for(&self, d: &Namesake) -> String {
        if d.node.label != NodeLabel::Symbol {
            return resources::asked_for(&d.node);
        }
        let name = display_name(&d.node);
        if d.node.kind == kind::MODULE {
            return name;
        }
        let same = self.all.iter().filter(|other| display_name(&other.node) == name);
        match name.contains('.') && same.count() == 1 {
            true => name,
            false => format!("{}::{name}", d.node.file_path),
        }
    }
}

/// A heading of Markdown, a key of JSON, a selector of CSS, or such a file as a whole.
fn is_of_a_document(n: &NodeRec) -> bool {
    matches!(n.kind.as_str(), kind::DOCUMENT | kind::SECTION)
}

fn parts_of_documents(n: usize) -> String {
    match n {
        1 => "1 part of a document (a heading, a key) has".to_string(),
        n => format!("{n} parts of documents (a heading, a key) have"),
    }
}

/// How something is asked for, where it stands and who uses it. `schemas` is how many more have
/// a table of the name.
fn line(asked_for: &str, n: &NodeRec, schemas: usize, used: &str) -> String {
    let more = match schemas {
        0 => String::new(),
        1 => " and in 1 more schema".to_string(),
        n => format!(" and in {n} more schemas"),
    };
    format!("`{asked_for}`{}{more}  {used}", resources::place(n))
}

/// The tables, the queues and the services that are called `typed`, among whose `nodes` are
/// the symbols of that name.
fn resources_called(store: &dyn GraphStore, typed: &str, nodes: &[NodeRec]) -> Result<Vec<NodeRec>> {
    // `Stripe.orders` is no name of the table, and a path names files.
    let Some(name) = name_in(typed).filter(|name| clean_target(typed).text == *name) else {
        return Ok(Vec::new());
    };
    if nodes.iter().any(|n| n.label == NodeLabel::File) {
        return Ok(Vec::new());
    }
    // The label `:Person` is only meant when no class is called `Person`.
    let is_code = |n: &NodeRec| n.label == NodeLabel::Symbol && !is_of_a_document(n);
    let has_code = nodes.iter().any(is_code);
    let mut called = resources::called(store, &name)?;
    called.retain(|n| !has_code || n.name.eq_ignore_ascii_case(&name));
    Ok(called)
}

/// A line for each table, queue and service of the name, and for what else of `nodes` has no
/// source to show.
pub(crate) fn without_source(store: &dyn GraphStore, typed: &str, nodes: &[NodeRec]) -> Result<Vec<String>> {
    let mut things = resources_called(store, typed, nodes)?;
    let has_source = |n: &NodeRec| matches!(n.label, NodeLabel::Symbol | NodeLabel::File);
    for n in nodes.iter().filter(|n| !has_source(n)) {
        if things.iter().all(|thing| thing.id != n.id) {
            things.push(n.clone());
        }
    }
    let used = resources::used(store, &things.iter().map(std::slice::from_ref).collect::<Vec<_>>())?;
    let lines = things.iter().zip(used);
    Ok(lines
        .map(|(n, used)| line(&resources::asked_for(n), n, 0, &used))
        .collect())
}

fn is_small_file(n: &NodeRec) -> bool {
    n.kind == kind::MODULE && n.end_line <= SMALL_FILE
}

/// The name in what somebody typed: `refund` of `Stripe.refund()` and of `pay.ts::refund`.
fn name_in(typed: &str) -> Option<String> {
    let target = clean_target(typed);
    let said = target.symbol.unwrap_or(target.text);
    let is_name = !said.contains(['/', ',', ' ']);
    let last = said.rsplit(['.', ':']).next().unwrap_or_default();
    (is_name && !last.is_empty()).then(|| last.to_string())
}

/// These nodes by what they are, each with the others that are the same thing: a constant
/// and a type of one name, a class and its constructor, a file and the thing in it that is
/// called like it.
fn same_things(nodes: Vec<NodeRec>) -> Vec<(NodeRec, Vec<NodeRec>)> {
    let mut by_file: BTreeMap<String, Vec<NodeRec>> = BTreeMap::new();
    for n in nodes {
        by_file.entry(n.file_path.clone()).or_default().push(n);
    }
    by_file.into_values().flat_map(same_things_of_a_file).collect()
}

fn same_things_of_a_file(mut nodes: Vec<NodeRec>) -> Vec<(NodeRec, Vec<NodeRec>)> {
    // What runs is more than the type of the same name, and the file is said last.
    nodes.sort_by_key(|n| match n.kind.as_str() {
        kind::CLASS | kind::FUNCTION => 0,
        kind::METHOD => 1,
        kind::CONSTANT | kind::ENUM => 2,
        kind::MODULE => 4,
        _ => 3,
    });
    let mut things: Vec<(NodeRec, Vec<NodeRec>)> = Vec::new();
    for n in nodes {
        match things.iter_mut().find(|(thing, _)| is_the_same(thing, &n)) {
            Some((_, also)) => also.push(n),
            None => things.push((n, Vec::new())),
        }
    }
    things
}

/// True when `other`, which has the same name and stands in the same file, is no thing of
/// its own beside `thing`.
fn is_the_same(thing: &NodeRec, other: &NodeRec) -> bool {
    let is_type = matches!(
        thing.kind.as_str(),
        kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM
    );
    let is_in = |of: &str, name: &str| name.strip_prefix(of) == Some(&format!(".{}", thing.name));
    match other.kind.as_str() {
        // In C# a namespace can stand between the file and its class.
        kind::MODULE => is_type || is_in(&other.qualified_name, &thing.qualified_name),
        kind::METHOD => is_type && is_in(&thing.qualified_name, &other.qualified_name),
        _ => thing.qualified_name == other.qualified_name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_in_what_is_typed_and_a_path_or_a_list_is_none() {
        for typed in [
            "refund",
            "Stripe.refund",
            "Stripe::refund()",
            "src/pay.ts::refund",
            "`Stripe#refund`",
        ] {
            assert_eq!(name_in(typed).as_deref(), Some("refund"), "{typed}");
        }
        for typed in ["", "src/pay", "charge, refund", "POST /refund"] {
            assert_eq!(name_in(typed), None, "{typed}");
        }
        // The end of a file name is no name of a thing in it.
        assert_eq!(name_in("package.json").as_deref(), Some("json"));
    }

    /// The kinds of what is told for these, each with the kinds of what is the same.
    fn told(name: &str, file: &str, nodes: &[(&str, &str)]) -> Vec<String> {
        let node = |(qualified, kind): &(&str, &str)| NodeRec {
            file_path: file.to_string(),
            ..NodeRec::bare(&format!("{qualified} {kind}"), NodeLabel::Symbol, name, qualified, kind)
        };
        let things = same_things(nodes.iter().map(node).collect());
        let kinds = |(n, also): &(NodeRec, Vec<NodeRec>)| {
            let kinds: Vec<&str> = std::iter::once(n).chain(also).map(|n| n.kind.as_str()).collect();
            kinds.join(" ")
        };
        things.iter().map(kinds).collect()
    }

    #[test]
    fn a_file_and_the_thing_in_it_of_the_same_name_are_one() {
        let all = [
            ("ui.Button", kind::MODULE),
            ("ui.Button.Button", kind::TYPE),
            ("ui.Button.Button", kind::FUNCTION),
        ];
        assert_eq!(told("Button", "ui/Button.tsx", &all), ["function type module"]);
        assert_eq!(told("Button", "ui/Button.tsx", &all[..1]), ["module"]);
        // One inside another function is not what the file is about.
        let inner = [("ui.Button", kind::MODULE), ("ui.Button.story.Button", kind::FUNCTION)];
        assert_eq!(told("Button", "ui/Button.tsx", &inner), ["function", "module"]);
    }

    #[test]
    fn a_class_and_its_constructor_are_one_and_two_classes_are_two() {
        let of_one = [
            ("Orders.Cart", kind::MODULE),
            ("Orders.Cart.Shop.Orders.Cart", kind::CLASS),
            ("Orders.Cart.Shop.Orders.Cart.Cart", kind::METHOD),
        ];
        assert_eq!(told("Cart", "Orders/Cart.cs", &of_one), ["class method module"]);
        let of_two = [("shop.Web.total", kind::METHOD), ("shop.Till.total", kind::METHOD)];
        assert_eq!(told("total", "shop.py", &of_two), ["method", "method"]);
    }
}
