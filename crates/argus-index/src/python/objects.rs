//! Tables that a call on a class or an object reads or writes, in Django and
//! SQLAlchemy: `Order.objects.filter(...)`, `order.save()`, `session.add(order)`.
//! Which class has a table stands in another file, so each fact names the class.

use super::strings::dotted;
use super::{first_name, lines, text, Args, Ctx, Scope};
use crate::facts::{fact_about, fact_site};
use crate::names::{Ask, Use};
use argus_core::fact;
use tree_sitter::Node;

/// What Django calls the rows of a class.
const MANAGERS: &[&str] = &["objects", "_default_manager", "_base_manager"];

/// What a manager or a query of Django does besides reading. Each has a second
/// form for `await` with an `a` in front.
const DJANGO_WRITES: &[&str] = &["create", "bulk_create", "bulk_update", "update", "delete"];
const DJANGO_READS_AND_WRITES: &[&str] = &["get_or_create", "update_or_create"];

/// What a query of SQLAlchemy does besides reading.
const QUERY_WRITES: &[&str] = &["delete", "update"];

/// Most calls that are followed in a chain.
const MOST_CALLS: usize = 40;
/// Most nodes of a file that are read to find the classes of its objects: each
/// object is looked for in its whole function.
pub(super) const MOST_NODES: usize = 500_000;

/// The same method without the `a` of its form for `await`.
fn awaited(method: &str) -> &str {
    let known = |m: &str| DJANGO_WRITES.contains(&m) || DJANGO_READS_AND_WRITES.contains(&m) || m == "save";
    method.strip_prefix('a').filter(|m| known(m)).unwrap_or(method)
}

/// The methods that are called on the result of `call`, the nearest first:
/// `filter` and `delete` for `query(Order).filter(...).delete()`.
fn calls_after<'a>(call: Node, src: &'a [u8]) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut cur = call;
    while names.len() < MOST_CALLS {
        let Some(member) = cur.parent().filter(|p| p.kind() == "attribute") else {
            break;
        };
        let called = member.parent().filter(|p| {
            let function = p.child_by_field_name("function");
            p.kind() == "call" && function.is_some_and(|f| f.id() == member.id())
        });
        let (Some(called), Some(name)) = (called, member.child_by_field_name("attribute")) else {
            break;
        };
        names.push(text(name, src));
        cur = called;
    }
    names
}

/// The class that a call makes an object of: `Order` in `Order(total=1)` and in
/// `Order.objects.get(id=1)`.
fn class_made<'t>(value: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let mut cur = value;
    if cur.kind() == "await" {
        cur = cur.named_child(0)?;
    }
    // Down the chain, to the class or its manager.
    for _ in 0..MOST_CALLS {
        match cur.kind() {
            "call" => cur = cur.child_by_field_name("function")?,
            "attribute" => {
                let object = cur.child_by_field_name("object")?;
                let name = text(cur.child_by_field_name("attribute")?, src);
                if MANAGERS.contains(&name) {
                    return Some(object);
                }
                if object.kind() == "identifier" && name.starts_with(char::is_uppercase) {
                    // `models.Order(total=1)`
                    return Some(cur);
                }
                cur = object;
            }
            "identifier" => {
                let is_call = value.kind() == "call" || value.kind() == "await";
                return (is_call && text(cur, src).starts_with(char::is_uppercase)).then_some(cur);
            }
            _ => return None,
        }
    }
    None
}

/// The class of the object that `name` stands for at `name`: of every value
/// that the function around it gives to that name. `None` when there is another.
fn class_of<'t>(name: Node<'t>, ctx: &mut Ctx) -> Option<Node<'t>> {
    let src = ctx.src;
    if name.kind() != "identifier" {
        return class_made(name, src);
    }
    let wanted = text(name, src);
    let mut around = name.parent()?;
    while !matches!(around.kind(), "function_definition" | "module") {
        around = around.parent()?;
    }
    let mut found: Option<Node<'t>> = None;
    let mut open = vec![around];
    while let Some(node) = open.pop() {
        ctx.nodes_left = ctx.nodes_left.checked_sub(1)?;
        let said = match node.kind() {
            "assignment" | "named_expression" => {
                let left = node
                    .child_by_field_name("left")
                    .or_else(|| node.child_by_field_name("name"));
                let is_it = left.is_some_and(|l| l.kind() == "identifier" && text(l, src) == wanted);
                let value = node
                    .child_by_field_name("right")
                    .or_else(|| node.child_by_field_name("value"));
                is_it.then(|| value.and_then(|v| class_made(v, src)))
            }
            "for_statement" => {
                let is_it = node.child_by_field_name("left").is_some_and(|l| text(l, src) == wanted);
                let rows = node.child_by_field_name("right");
                is_it.then(|| rows.and_then(|v| class_made(v, src)))
            }
            // `def close(order: Order)`
            "typed_parameter" => {
                let is_it = node.named_child(0).is_some_and(|n| text(n, src) == wanted);
                let class = node.child_by_field_name("type").and_then(|t| t.named_child(0));
                is_it.then(|| class.filter(|c| matches!(c.kind(), "identifier" | "attribute")))
            }
            // A function inside has names of its own.
            "function_definition" | "class_definition" | "lambda" if node.id() != around.id() => continue,
            _ => None,
        };
        if let Some(class) = said {
            let class = class?;
            if found.is_some_and(|f| text(f, src) != text(class, src)) {
                return None;
            }
            found = Some(class);
        }
        let mut cursor = node.walk();
        open.extend(node.named_children(&mut cursor));
    }
    found
}

impl Ctx<'_> {
    /// Says that the owner of `scope` reads or writes the table of the class that
    /// is written at `class`. `sure` is false when only names speak for it.
    fn by_object(&mut self, class: Node, write: bool, at: (i64, i64), sure: bool, scope: &Scope) {
        let (Some(name), Some(written)) = (first_name(class), dotted(class, self.src)) else {
            return;
        };
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        let site = fact_site(self.path, scope.owner_id, kind, "", fact::BY_OBJECT, at, sure);
        let used = Use::Mentioned {
            said: fact_about(&written, site),
            place: self.out.facts.len(),
        };
        self.asks.push(Ask::new(name, self.src, scope.owner_id, at.0, used));
    }
}

/// True for a variable named like a session of SQLAlchemy.
fn is_session(object: Node, src: &[u8]) -> bool {
    let Some(name) = dotted(object, src) else { return false };
    let last = name.rsplit('.').next().unwrap_or(&name).to_ascii_lowercase();
    last.ends_with("session") || last == "db"
}

/// Facts from a call of a method: `object.method(args)`.
pub(super) fn call_facts(call: Node, object: Node, method: &str, args: &Args, ctx: &mut Ctx, scope: &Scope) {
    let src = ctx.src;
    let at = lines(call);
    // `Order.objects.filter(...).delete()`, met at `filter`.
    if object.kind() == "attribute" {
        let is_manager = object
            .child_by_field_name("attribute")
            .is_some_and(|a| MANAGERS.contains(&text(a, src)));
        if let Some(class) = object.child_by_field_name("object").filter(|_| is_manager) {
            let mut methods = vec![method];
            methods.extend(calls_after(call, src));
            let does = |what: &[&str]| methods.iter().any(|m| what.contains(&awaited(m)));
            let both = does(DJANGO_READS_AND_WRITES);
            let write = both || does(DJANGO_WRITES);
            if write {
                ctx.by_object(class, true, at, true, scope);
            }
            if both || !write {
                ctx.by_object(class, false, at, true, scope);
            }
            return;
        }
    }
    match method {
        "save" | "asave" | "delete" | "adelete" if !is_session(object, src) => {
            let object = Some(object).filter(|o| o.kind() == "identifier");
            if let Some(class) = object.and_then(|o| class_of(o, ctx)) {
                ctx.by_object(class, true, at, false, scope);
            }
        }
        "add" | "delete" | "merge" if is_session(object, src) => {
            if let Some(class) = args.positional.first().and_then(|o| class_of(*o, ctx)) {
                ctx.by_object(class, true, at, false, scope);
            }
        }
        "add_all" if is_session(object, src) => {
            let Some(all) = args.positional.first().filter(|a| a.kind() == "list") else {
                return;
            };
            let mut cursor = all.walk();
            let rows: Vec<Node> = all.named_children(&mut cursor).collect();
            let mut classes: Vec<Node> = rows.iter().filter_map(|r| class_of(*r, ctx)).collect();
            classes.dedup_by_key(|c| text(*c, src).to_string());
            for class in classes {
                ctx.by_object(class, true, at, false, scope);
            }
        }
        // `session.query(Order).filter(...).delete()`
        "query" if calls_after(call, src).iter().any(|m| QUERY_WRITES.contains(m)) => {
            let class = args.positional.first();
            if let Some(class) = class.filter(|c| matches!(c.kind(), "identifier" | "attribute")) {
                ctx.by_object(*class, true, at, false, scope);
            }
        }
        _ => {}
    }
}

/// `insert(Order).values(...)`, `update(Order)` and `delete(Order)` of SQLAlchemy.
pub(super) fn statement_facts(call: Node, function: &str, args: &Args, ctx: &mut Ctx, scope: &Scope) {
    if !matches!(function, "insert" | "update" | "delete") {
        return;
    }
    let imported = |i: &argus_core::ImportSite| {
        let local = if i.alias.is_empty() { &i.name } else { &i.alias };
        local == function && i.module.split('.').next() == Some("sqlalchemy")
    };
    if !ctx.out.imports.iter().any(imported) {
        return;
    }
    let class = args.positional.first();
    if let Some(class) = class.filter(|c| matches!(c.kind(), "identifier" | "attribute")) {
        ctx.by_object(*class, true, lines(call), true, scope);
    }
}
