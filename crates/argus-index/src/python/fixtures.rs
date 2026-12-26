//! Fixtures of pytest: functions that make something for the tests that ask for it by name.
//!
//! `def test_close(order)` gets what the fixture `order` gives: pytest calls that function
//! for the test. It can stand in the class, in the file or in a `conftest.py` above, so only
//! the resolver finds it. Here it is said which functions are fixtures ([`fact::FIXTURE`])
//! and who asks for which name ([`fact::ASKS_FIXTURE`]).

use super::strings::{dotted, text_of};
use super::{decorator_expr, lines, text, Args, Ctx, Scope};
use crate::facts::{fact_about, fact_site, plain_text};
use argus_core::fact;
use std::collections::HashSet;
use tree_sitter::Node;

/// The names of the decorators that make a fixture: of pytest, pytest-asyncio and pytest-trio.
const MAKERS: [&str; 3] = ["fixture", "yield_fixture", "trio_fixture"];

pub(crate) fn is_one(decorators: &[Node], src: &[u8]) -> bool {
    decorators.iter().any(|d| maker(*d, src).is_some())
}

/// What makes a fixture of the function below it: `pytest.fixture(name="order")`.
fn maker<'t>(decorator: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let made_by = decorator_expr(decorator).filter(|_| decorator.kind() == "decorator")?;
    let name = dotted(called(made_by), src)?;
    MAKERS
        .contains(&name.rsplit('.').next().unwrap_or(&name))
        .then_some(made_by)
}

/// `pytest.fixture` of `pytest.fixture()`, and of itself.
fn called(expr: Node) -> Node {
    let function = expr.child_by_field_name("function");
    function.filter(|_| expr.kind() == "call").unwrap_or(expr)
}

/// The parameters for which pytest looks for a fixture, by the nodes of their names. `in_tests`
/// says whether the function stands in a file of tests.
pub(crate) fn asked_by<'t>(function: Node<'t>, decorators: &[Node<'t>], in_tests: bool, src: &[u8]) -> Vec<Node<'t>> {
    let name = function.child_by_field_name("name").map_or("", |n| text(n, src));
    let is_test = in_tests && name.starts_with("test");
    let list = function.child_by_field_name("parameters");
    let Some(list) = list.filter(|_| is_test || is_one(decorators, src)) else {
        return Vec::new();
    };
    let mut c = list.walk();
    // One with a default value is not asked for, and neither are `*args`.
    let mut names: Vec<Node> = list
        .named_children(&mut c)
        .filter_map(|p| match p.kind() {
            "typed_parameter" => p.named_child(0),
            _ => Some(p),
        })
        .filter(|name| name.kind() == "identifier")
        .collect();
    if names.first().is_some_and(|n| matches!(text(*n, src), "self" | "cls")) {
        names.remove(0);
    }
    let filled = Filled::by(decorators, src);
    names.drain(..filled.mocks.min(names.len()));
    names.retain(|name| !filled.names.contains(text(*name, src)));
    names
}

/// The parameters that other decorators give a value.
#[derive(Default)]
struct Filled {
    names: HashSet<String>,
    /// How many of the first ones `@patch("shop.mail.send")` gives a double.
    mocks: usize,
}

impl Filled {
    fn by(decorators: &[Node], src: &[u8]) -> Filled {
        let mut filled = Filled::default();
        let calls = decorators.iter().filter_map(|d| decorator_expr(*d));
        for call in calls.filter(|expr| expr.kind() == "call") {
            let made_by = dotted(called(call), src).unwrap_or_default();
            let args = Args::of(call, src);
            match made_by.rsplit('.').next().unwrap_or("") {
                "parametrize" => filled.names.extend(given_in_turn(&args, src)),
                // `@given(count=integers())` of Hypothesis
                "given" => filled
                    .names
                    .extend(args.keyword.iter().map(|(name, _)| name.to_string())),
                "patch" => filled.mocks += usize::from(gives_a_double(&args, 1)),
                "object" if made_by.ends_with("patch.object") => {
                    filled.mocks += usize::from(gives_a_double(&args, 2));
                }
                _ => {}
            }
        }
        filled
    }
}

/// The names of `@pytest.mark.parametrize("count, price", [...])`, without those that a
/// fixture gets the value for (`indirect=True`).
fn given_in_turn(args: &Args, src: &[u8]) -> Vec<String> {
    let names = args.get(0, "argnames").map(|names| texts_of(names, src));
    let mut names = names.unwrap_or_default();
    match args.keyword("indirect") {
        Some(all) if all.kind() == "true" => names.clear(),
        Some(some) => {
            let some = texts_of(some, src);
            names.retain(|name| !some.contains(name));
        }
        None => {}
    }
    names
}

/// `a` and `b` of `"a, b"`, `["a", "b"]` and `("a", "b")`.
fn texts_of(node: Node, src: &[u8]) -> Vec<String> {
    let texts = match node.kind() {
        "list" | "tuple" => {
            let mut c = node.walk();
            let parts: Vec<Node> = node.named_children(&mut c).collect();
            parts.into_iter().filter_map(|part| plain(part, src)).collect()
        }
        _ => plain(node, src).into_iter().collect::<Vec<_>>(),
    };
    let names = texts.iter().flat_map(|text| text.split(','));
    names.map(|name| name.trim().to_string()).collect()
}

fn plain(node: Node, src: &[u8]) -> Option<String> {
    plain_text(&text_of(node, src)?.pieces)
}

/// Whether `patch` hands the function what it puts in the place of a thing: it does when it
/// is not told what that is. `own` arguments say which thing is meant.
fn gives_a_double(args: &Args, own: usize) -> bool {
    args.positional.len() <= own && args.keyword("new").is_none()
}

/// The function in a fixture that it hands out: `make` with `def make(id): ...` and
/// `return make`.
fn handed_out<'s>(fixture: Node, src: &'s [u8]) -> Option<&'s str> {
    let mut inside: HashSet<&str> = HashSet::new();
    let mut given: Vec<&'s str> = Vec::new();
    let mut stack: Vec<Node> = fixture.child_by_field_name("body").into_iter().collect();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "function_definition" => {
                inside.extend(node.child_by_field_name("name").map(|name| text(name, src)));
                continue;
            }
            "class_definition" | "lambda" => continue,
            "return_statement" | "yield" => {
                let value = node.named_child(0).filter(|value| value.kind() != "none");
                given.extend(value.map(|value| text(value, src)));
            }
            _ => {}
        }
        let mut c = node.walk();
        stack.extend(node.named_children(&mut c));
    }
    let (first, others) = given.split_first()?;
    let is_one = inside.contains(first) && others.iter().all(|other| other == first);
    is_one.then_some(first)
}

/// Says that a function is a fixture, and which ones it asks for. `outer` is the function
/// with its decorators.
pub(super) fn facts(function: Node, outer: Node, ctx: &mut Ctx, id: &str) {
    let src = ctx.src;
    let mut c = outer.walk();
    let decorators: Vec<Node> = outer
        .named_children(&mut c)
        .filter(|d| d.kind() == "decorator")
        .collect();
    if let Some(made_by) = decorators.iter().find_map(|d| maker(*d, src)) {
        let args = (made_by.kind() == "call").then(|| Args::of(made_by, src));
        let given = |name: &str| args.as_ref().and_then(|args| args.keyword(name));
        let own = function.child_by_field_name("name").map_or("", |name| text(name, src));
        let name = given("name").and_then(|name| plain(name, src));
        let name = name.unwrap_or_else(|| own.to_string());
        let for_all = given("autouse").is_some_and(|value| value.kind() == "true");
        let when = if for_all { fact::AUTOUSE } else { "" };
        let said = fact_site(ctx.path, id, fact::FIXTURE, &name, when, lines(made_by), true);
        let said = fact_about(handed_out(function, src).unwrap_or(""), said);
        ctx.out.facts.push(said);
    }
    for name in asked_by(function, &decorators, ctx.file_is_test, src) {
        ctx.fact(id, fact::ASKS_FIXTURE, text(name, src), "", lines(name), true);
    }
}

/// `@pytest.mark.usefixtures("order", "shop")` and `request.getfixturevalue("order")`.
pub(super) fn call_facts(call: Node, args: &Args, ctx: &mut Ctx, scope: &Scope) {
    for name in args.positional.iter().filter_map(|name| plain(*name, ctx.src)) {
        ctx.fact(scope.owner_id, fact::ASKS_FIXTURE, &name, "", lines(call), true);
    }
}

/// The name of the fixture that `request.getfixturevalue("order")` gives.
pub(crate) fn asked_for(call: Node, method: &str, src: &[u8]) -> Option<String> {
    let args = Args::of(call, src);
    let name = args.positional.first().filter(|_| method == "getfixturevalue")?;
    plain(*name, src)
}
