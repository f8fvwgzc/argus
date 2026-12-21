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

/// What neomodel calls the nodes of a class: `User.nodes.filter(...)`.
const NEOMODEL_NODES: &str = "nodes";

/// What the class of a node of neomodel does besides reading:
/// `User.create(...)`, `User.get_or_create(...)`.
const NEOMODEL_WRITES: &[&str] = &["create"];
const NEOMODEL_READS_AND_WRITES: &[&str] = &["get_or_create", "create_or_update"];

/// What a manager or a query of Django does besides reading. Each has a second
/// form for `await` with an `a` in front.
const DJANGO_WRITES: &[&str] = &["create", "bulk_create", "bulk_update", "update", "delete"];
const DJANGO_READS_AND_WRITES: &[&str] = &["get_or_create", "update_or_create"];

/// What a query of SQLAlchemy does besides reading.
const QUERY_WRITES: &[&str] = &["delete", "update"];

/// Most calls that are followed in a chain.
const MOST_CALLS: usize = 40;
/// Most names that are followed from a row to the statement that asked for it.
const MOST_NAMES: usize = 4;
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

/// Whether a name is written like that of a class: `Order`, `models.Order`.
fn is_class(node: Node, src: &[u8]) -> bool {
    let name = match node.kind() {
        "identifier" => Some(node),
        "attribute" => node.child_by_field_name("attribute"),
        _ => None,
    };
    name.is_some_and(|n| text(n, src).starts_with(char::is_uppercase))
}

/// The class that a call makes an object of right there: `User` in
/// `User(name="Ann")` and `models.User` in `models.User()`.
fn class_called<'t>(call: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let class = call.child_by_field_name("function").filter(|_| call.kind() == "call")?;
    is_class(class, src).then_some(class)
}

/// The only argument of a call, when that is a class.
fn only_class<'t>(call: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let args = Args::of(call, src).positional;
    args.first().copied().filter(|a| args.len() == 1 && is_class(*a, src))
}

/// The class whose rows a session of SQLAlchemy loads: `Order` in
/// `await db.get(Order, 1)`, `(await db.scalars(select(Order))).all()` and
/// `session.query(Order).first()`.
fn class_loaded<'t>(value: Node<'t>, ctx: &mut Ctx, steps: usize) -> Option<Node<'t>> {
    let mut cur = value;
    for _ in 0..MOST_CALLS {
        match cur.kind() {
            "await" | "parenthesized_expression" => cur = cur.named_child(0)?,
            "subscript" => cur = cur.child_by_field_name("value")?,
            "call" => {
                let function = cur.child_by_field_name("function")?;
                let object = function.child_by_field_name("object")?;
                if !is_session(object, ctx.src) {
                    cur = object;
                    continue;
                }
                let method = text(function.child_by_field_name("attribute")?, ctx.src);
                let first = Args::of(cur, ctx.src).positional.first().copied();
                return match method {
                    "get" | "get_one" => first.filter(|f| is_class(*f, ctx.src)),
                    "query" => only_class(cur, ctx.src),
                    "scalar" | "scalars" | "execute" | "exec" => class_selected(first?, ctx, steps),
                    _ => None,
                };
            }
            _ => return None,
        }
    }
    None
}

/// The class whose rows a statement asks for: `Order` in
/// `select(Order).where(...)`, also when a variable holds the statement.
fn class_selected<'t>(statement: Node<'t>, ctx: &mut Ctx, steps: usize) -> Option<Node<'t>> {
    let mut cur = statement;
    for _ in 0..MOST_CALLS {
        match cur.kind() {
            "parenthesized_expression" => cur = cur.named_child(0)?,
            "identifier" if steps < MOST_NAMES => return Some(held(cur, true, ctx, steps + 1)?.class),
            "call" if is_of_sqlalchemy(cur, &["select"], ctx) => return only_class(cur, ctx.src),
            // `.where(...)`
            "call" => cur = cur.child_by_field_name("function")?.child_by_field_name("object")?,
            _ => return None,
        }
    }
    None
}

/// The class of the objects that a value is, or that a list of them holds.
fn class_in<'t>(value: Node<'t>, ctx: &mut Ctx, steps: usize) -> Option<Held<'t>> {
    if matches!(value.kind(), "list_comprehension" | "generator_expression") {
        return class_in(value.child_by_field_name("body")?, ctx, steps);
    }
    if let Some(class) = class_loaded(value, ctx, steps) {
        return Some(Held { class, is_loaded: true });
    }
    let class = class_made(value, ctx.src)?;
    Some(Held {
        class,
        is_loaded: false,
    })
}

/// What the function around a name gives to it.
struct Held<'t> {
    class: Node<'t>,
    /// Whether a session loaded one of the values, so that it knows the object.
    is_loaded: bool,
}

/// The class of the object that `name` stands for at `name`.
fn class_of<'t>(name: Node<'t>, ctx: &mut Ctx) -> Option<Node<'t>> {
    let held = match name.kind() {
        "identifier" => held(name, false, ctx, 0)?,
        _ => class_in(name, ctx, 0)?,
    };
    Some(held.class)
}

/// The class of every value that the function around `name` gives to that name:
/// of objects, or of the rows that a statement asks for. `None` when there is
/// another value.
fn held<'t>(name: Node<'t>, is_statement: bool, ctx: &mut Ctx, steps: usize) -> Option<Held<'t>> {
    let src = ctx.src;
    let wanted = text(name, src);
    let around = function_around(name)?;
    let mut found: Option<Held<'t>> = None;
    let mut open = vec![around];
    while let Some(node) = open.pop() {
        ctx.nodes_left = ctx.nodes_left.checked_sub(1)?;
        let is_it = |field: &str| node.child_by_field_name(field).is_some_and(|n| text(n, src) == wanted);
        let value = match node.kind() {
            "assignment" if is_it("left") => node.child_by_field_name("right"),
            "named_expression" if is_it("name") => node.child_by_field_name("value"),
            "for_statement" if is_it("left") && !is_statement => node.child_by_field_name("right"),
            // A function inside has names of its own.
            "function_definition" | "class_definition" | "lambda" if node.id() != around.id() => continue,
            _ => None,
        };
        let is_parameter = node.kind() == "typed_parameter" && !is_statement;
        let said = match value {
            Some(value) if value.kind() == "none" => None,
            // `query = query.where(...)`
            Some(value) if is_statement && starts_with(value, wanted, src) => None,
            Some(value) if is_statement => Some(class_selected(value, ctx, steps).map(|class| Held {
                class,
                is_loaded: false,
            })),
            Some(value) => Some(class_in(value, ctx, steps)),
            // `def close(order: Order)`
            None if is_parameter && node.named_child(0).is_some_and(|n| text(n, src) == wanted) => {
                let class = node.child_by_field_name("type").and_then(|t| t.named_child(0));
                let class = class.filter(|c| matches!(c.kind(), "identifier" | "attribute"));
                Some(class.map(|class| Held {
                    class,
                    is_loaded: false,
                }))
            }
            None => None,
        };
        if let Some(said) = said {
            let mut said = said?;
            if let Some(before) = &found {
                if text(before.class, src) != text(said.class, src) {
                    return None;
                }
                said.is_loaded |= before.is_loaded;
            }
            found = Some(said);
        }
        let mut cursor = node.walk();
        open.extend(node.named_children(&mut cursor));
    }
    found
}

/// The function that a node is in, or the module.
fn function_around(node: Node) -> Option<Node> {
    let mut around = node.parent()?;
    while !matches!(around.kind(), "function_definition" | "module") {
        around = around.parent()?;
    }
    Some(around)
}

/// Whether a value is a chain of calls on this name.
fn starts_with(value: Node, name: &str, src: &[u8]) -> bool {
    let mut cur = value;
    for _ in 0..MOST_CALLS {
        let object = cur
            .child_by_field_name("function")
            .and_then(|f| f.child_by_field_name("object"));
        match object {
            Some(object) => cur = object,
            None => break,
        }
    }
    cur.id() != value.id() && cur.kind() == "identifier" && text(cur, src) == name
}

/// Whether a call is one of these functions of SQLAlchemy or SQLModel: `select(...)`
/// after `from sqlalchemy import select`, `sa.select(...)` after `import sqlalchemy as sa`.
fn is_of_sqlalchemy(call: Node, functions: &[&str], ctx: &Ctx) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    let (module, name) = match function.kind() {
        "identifier" => (None, Some(function)),
        _ => (
            function.child_by_field_name("object"),
            function.child_by_field_name("attribute"),
        ),
    };
    if !name.is_some_and(|n| functions.contains(&text(n, ctx.src))) {
        return false;
    }
    let local = module.or(name).map_or("", |n| text(n, ctx.src));
    ctx.out.imports.iter().any(|i| {
        let bound = match (i.alias.as_str(), i.name.as_str()) {
            ("", "") => i.module.as_str(),
            ("", name) => name,
            (alias, _) => alias,
        };
        let is_module = i.name.is_empty();
        let library = i.module.split('.').next().unwrap_or("");
        bound == local && is_module == module.is_some() && matches!(library, "sqlalchemy" | "sqlmodel")
    })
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

/// Whether the classes of neomodel and gqlalchemy can be used in the file: it
/// imports a package of a graph database, or none of SQL, as a file of views does
/// that imports only the models. A class that stands for no label gives nothing
/// anyway.
fn may_use_graph_classes(ctx: &Ctx) -> bool {
    ctx.imports_graph || !ctx.imports_database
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
    // `Order.objects.filter(...).delete()`, met at `filter`, and
    // `User.nodes.get(...)` of neomodel.
    if object.kind() == "attribute" {
        let of_class = |o: Node| is_class(o, src) && text(o, src).contains(char::is_lowercase);
        let is_manager = object.child_by_field_name("attribute").is_some_and(|a| {
            let name = text(a, src);
            let nodes = name == NEOMODEL_NODES && object.child_by_field_name("object").is_some_and(of_class);
            MANAGERS.contains(&name) || nodes && may_use_graph_classes(ctx)
        });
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
        // `User.create(name="Ann")`, `await User.get_or_create({...})` of neomodel.
        _ if may_use_graph_classes(ctx)
            && is_class(object, src)
            && (NEOMODEL_WRITES.contains(&method) || NEOMODEL_READS_AND_WRITES.contains(&method)) =>
        {
            ctx.by_object(object, true, at, true, scope);
            if NEOMODEL_READS_AND_WRITES.contains(&method) {
                ctx.by_object(object, false, at, true, scope);
            }
        }
        // `User(name="Ann").save()` of neomodel, `User(id=1).load(db)` of gqlalchemy.
        "save" | "delete" | "load" if may_use_graph_classes(ctx) && object.kind() == "call" => {
            if let Some(class) = class_called(object, src) {
                ctx.by_object(class, method != "load", at, true, scope);
            }
        }
        // `memgraph.save_node(User(...))`, `memgraph.load_node(User(...))` of gqlalchemy.
        "save_node" | "load_node" | "save_relationship" | "load_relationship" if ctx.imports_graph => {
            if let Some(class) = args.positional.first().and_then(|a| class_called(*a, src)) {
                ctx.by_object(class, method.starts_with("save"), at, true, scope);
            }
        }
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
            let Some(all) = args.positional.first().copied() else {
                return;
            };
            let mut cursor = all.walk();
            let rows: Vec<Node> = match all.kind() {
                "list" => all.named_children(&mut cursor).collect(),
                // `labels = [Label(name=n) for n in names]`
                _ => vec![all],
            };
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

/// `select(Order.id)`, `insert(Order).values(...)`, `update(Order)` and
/// `delete(Order)` of SQLAlchemy, and `setattr(order, name, value)`.
pub(super) fn statement_facts(call: Node, args: &Args, ctx: &mut Ctx, scope: &Scope) {
    let function = call.child_by_field_name("function").map_or("", |f| text(f, ctx.src));
    if function == "setattr" {
        if let Some(row) = args.positional.first() {
            changed_row(*row, lines(call), ctx, scope);
        }
        return;
    }
    if is_of_sqlalchemy(call, &["select"], ctx) {
        let mut classes: Vec<Node> = Vec::new();
        for asked in &args.positional {
            classes_in(*asked, ctx, &mut classes);
        }
        for class in classes {
            ctx.by_object(class, false, lines(call), true, scope);
        }
        return;
    }
    if !is_of_sqlalchemy(call, &["insert", "update", "delete"], ctx) {
        return;
    }
    let class = args.positional.first();
    if let Some(class) = class.filter(|c| matches!(c.kind(), "identifier" | "attribute")) {
        ctx.by_object(*class, true, lines(call), true, scope);
    }
}

/// The classes in what a `select` asks for, each once: `Order` in `Order`,
/// `Order.id`, `Order.id.label("order")` and `func.max(Order.total)`.
fn classes_in<'t>(asked: Node<'t>, ctx: &Ctx, found: &mut Vec<Node<'t>>) {
    let mut open = vec![asked];
    while let Some(node) = open.pop() {
        if is_class(node, ctx.src) {
            if !found.iter().any(|f| text(*f, ctx.src) == text(node, ctx.src)) {
                found.push(node);
            }
            continue;
        }
        match node.kind() {
            // Another statement inside says it by itself.
            "call" if is_of_sqlalchemy(node, &["select"], ctx) => {}
            "attribute" => open.extend(node.child_by_field_name("object")),
            "call" => {
                open.extend(node.child_by_field_name("function").filter(|f| f.kind() == "attribute"));
                open.extend(Args::of(node, ctx.src).positional);
            }
            _ => {}
        }
        if found.len() >= MOST_CALLS || open.len() >= MOST_CALLS {
            return;
        }
    }
}

/// A row that a session loaded gets a new value, which the session writes when it
/// is committed: `order.state = "closed"`.
pub(super) fn field_facts(assignment: Node, ctx: &mut Ctx, scope: &Scope) {
    let left = assignment
        .child_by_field_name("left")
        .filter(|l| l.kind() == "attribute");
    if let Some(row) = left.and_then(|l| l.child_by_field_name("object")) {
        changed_row(row, lines(assignment), ctx, scope);
    }
}

fn changed_row(row: Node, at: (i64, i64), ctx: &mut Ctx, scope: &Scope) {
    let name = text(row, ctx.src);
    if row.kind() != "identifier" || matches!(name, "self" | "cls") {
        return;
    }
    let Some(around) = function_around(row) else { return };
    // Said once for each row of a function.
    if !ctx.changed_rows.insert((around.id(), name.to_string())) {
        return;
    }
    if let Some(held) = held(row, false, ctx, 0).filter(|h| h.is_loaded) {
        ctx.by_object(held.class, true, at, false, scope);
    }
}
