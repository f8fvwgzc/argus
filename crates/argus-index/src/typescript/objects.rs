//! Tables that a call on an object reads or writes: the repositories of TypeORM
//! (`this.orders.save(order)`), the model classes of TypeORM and Sequelize
//! (`Order.findAll()`) and the tables of Knex (`knex("orders").insert(row)`).

use super::strings::{dotted, plain_string};
use super::{lines, text, unwrap, Ctx, Scope};
use crate::facts::{fact_about, fact_site, table_name};
use argus_core::fact;
use std::collections::hash_map::Entry;
use tree_sitter::Node;

/// What TypeORM calls the rows of a class.
const REPOSITORIES: &[&str] = &["Repository", "TreeRepository"];

/// What a repository, an entity manager or a class of TypeORM can do.
const TYPEORM_READS: &[&str] = &[
    "find",
    "findBy",
    "findAndCount",
    "findAndCountBy",
    "findOne",
    "findOneBy",
    "findOneOrFail",
    "findOneByOrFail",
    "findTrees",
    "count",
    "countBy",
    "exist",
    "exists",
    "existsBy",
    "sum",
    "average",
    "minimum",
    "maximum",
    "createQueryBuilder",
];
const TYPEORM_WRITES: &[&str] = &[
    "save",
    "insert",
    "update",
    "updateAll",
    "upsert",
    "delete",
    "deleteAll",
    "remove",
    "softDelete",
    "softRemove",
    "restore",
    "recover",
    "increment",
    "decrement",
    "clear",
];

/// What a model class of Sequelize can do, where TypeORM has no such name.
const SEQUELIZE_READS: &[&str] = &["findAll", "findByPk", "findAndCountAll"];
const SEQUELIZE_WRITES: &[&str] = &["create", "bulkCreate", "findOrCreate", "findCreateFind", "destroy"];

/// What a query of Knex or of the query builder of TypeORM does besides reading.
const QUERY_WRITES: &[&str] = &[
    "insert",
    "update",
    "upsert",
    "del",
    "delete",
    "truncate",
    "increment",
    "decrement",
];
/// The methods of Knex that name one more table to read.
const KNEX_JOINS: &[&str] = &[
    "join",
    "innerJoin",
    "leftJoin",
    "leftOuterJoin",
    "rightJoin",
    "rightOuterJoin",
    "fullOuterJoin",
    "crossJoin",
];

/// Most calls that are followed in a chain.
const MOST_CALLS: usize = 40;

/// The calls behind `call` in its chain, the nearest first.
fn calls_after<'t, 'a>(call: Node<'t>, src: &'a [u8]) -> Vec<(&'a str, Node<'t>)> {
    let mut found = Vec::new();
    let mut cur = call;
    while found.len() < MOST_CALLS {
        let Some(member) = cur.parent().filter(|p| p.kind() == "member_expression") else {
            break;
        };
        let called = member.parent().filter(|p| {
            let function = p.child_by_field_name("function");
            p.kind() == "call_expression" && function.is_some_and(|f| f.id() == member.id())
        });
        let (Some(called), Some(name)) = (called, member.child_by_field_name("property")) else {
            break;
        };
        found.push((text(name, src), called));
        cur = called;
    }
    found
}

/// What the first call of a chain is made on: `knex` for
/// `knex.select("id").from("orders")`.
fn root_of(object: Node, src: &[u8]) -> Option<String> {
    let mut cur = unwrap(object);
    for _ in 0..MOST_CALLS {
        match cur.kind() {
            "call_expression" => cur = unwrap(cur.child_by_field_name("function")?),
            "member_expression" if cur.child_by_field_name("object")?.kind() == "call_expression" => {
                cur = cur.child_by_field_name("object")?;
            }
            // `knex` of `knex.select`
            "member_expression" => return dotted(cur.child_by_field_name("object")?, src),
            _ => return dotted(cur, src),
        }
    }
    None
}

impl Ctx<'_> {
    /// Remembers that `name` holds the rows of the class `of`. When two places
    /// of the file say different classes it is not known which one is meant.
    fn holds_rows(&mut self, name: &str, of: &str) {
        match self.repositories.entry(name.to_string()) {
            Entry::Occupied(mut known) if known.get() != of => {
                known.insert(String::new());
            }
            Entry::Occupied(_) => {}
            Entry::Vacant(free) => {
                free.insert(of.to_string());
            }
        }
    }

    /// Remembers a variable that is declared as a repository:
    /// `private readonly orders: Repository<Order>`. One of the same name that
    /// is declared as something else leaves open which is meant.
    pub(super) fn note_repository(&mut self, name: &str, declared: Option<Node>) {
        let Some(declared) = declared else { return };
        let declared = text(declared, self.src).trim_start_matches(':').trim();
        let (class, of) = declared.split_once('<').unwrap_or((declared, ""));
        let of = of.trim_end_matches('>').trim();
        let is_name = !of.is_empty() && of.chars().all(|c| c.is_alphanumeric() || "_$.".contains(c));
        let from_typeorm = self
            .import_sources
            .get(class.trim())
            .is_some_and(|(module, name)| module == "typeorm" && REPOSITORIES.contains(&name.as_str()));
        self.holds_rows(name, if is_name && from_typeorm { of } else { "" });
    }

    /// Remembers a variable that is given a repository or a connection of Knex:
    /// `const orders = source.getRepository(Order)`, `const db = knex(config)`.
    pub(super) fn note_rows(&mut self, name: &str, value: Node) {
        if let Some(of) = self.repository_made(value) {
            self.holds_rows(name, &of);
        }
        if value.kind() != "call_expression" {
            return;
        }
        let Some(maker) = value.child_by_field_name("function").map(unwrap) else {
            return;
        };
        let is_knex = match maker.kind() {
            "identifier" => self
                .import_sources
                .get(text(maker, self.src))
                .is_some_and(|(module, _)| module == "knex"),
            // `require("knex")(config)`
            "call_expression" => {
                let function = maker.child_by_field_name("function").map(|f| text(f, self.src));
                let module = super::arguments(maker).first().and_then(|m| plain_string(*m, self.src));
                function == Some("require") && module.as_deref() == Some("knex")
            }
            _ => false,
        };
        if is_knex {
            self.knex.insert(name.to_string());
        }
    }

    /// `Order` in `source.getRepository(Order)`.
    fn repository_made(&self, value: Node) -> Option<String> {
        if value.kind() != "call_expression" {
            return None;
        }
        let function = dotted(value.child_by_field_name("function")?, self.src)?;
        let last = function.rsplit('.').next()?;
        if !matches!(last, "getRepository" | "getTreeRepository") {
            return None;
        }
        let class = *super::arguments(value).first()?;
        dotted(class, self.src).filter(|_| class.kind() == "identifier")
    }

    fn by_object(&mut self, class: &str, write: bool, at: (i64, i64), sure: bool, scope: &Scope) {
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        let site = fact_site(self.path, scope.owner_id, kind, "", fact::BY_OBJECT, at, sure);
        self.out.facts.push(fact_about(class, site));
    }

    fn knex_table(&mut self, name: Node, write: bool, sure: bool, scope: &Scope) {
        let Some(written) = plain_string(name, self.src) else {
            return;
        };
        // `knex("orders as o")`
        let written = written.split_whitespace().next().unwrap_or("");
        if let Some(table) = table_name(written) {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact(scope.owner_id, kind, &table, "", lines(name), sure);
        }
    }
}

/// Whether the method reads or writes, `None` when it does something else. A
/// query that is built does what the calls behind it say.
fn use_of(method: &str, call: Node, src: &[u8]) -> Option<bool> {
    if method == "createQueryBuilder" {
        let behind = calls_after(call, src);
        return Some(behind.iter().any(|(name, _)| QUERY_WRITES.contains(name)));
    }
    if TYPEORM_WRITES.contains(&method) {
        return Some(true);
    }
    TYPEORM_READS.contains(&method).then_some(false)
}

/// Facts from one call.
pub(super) fn call_facts(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let src = ctx.src;
    let Some(function) = call.child_by_field_name("function").map(unwrap) else {
        return;
    };
    if function.kind() == "identifier" {
        knex_call(call, text(function, src), args, ctx, scope);
        return;
    }
    if function.kind() != "member_expression" {
        return;
    }
    let (Some(object), Some(method)) = (
        function.child_by_field_name("object").map(unwrap),
        function.child_by_field_name("property").map(|p| text(p, src)),
    ) else {
        return;
    };
    let at = lines(call);
    // `knex.select("id").from("orders")`, `knex.insert(row).into("orders")`
    if let ("from" | "into", Some(table)) = (method, args.first()) {
        if root_of(object, src).is_some_and(|root| ctx.knex.contains(&root)) {
            let before = text(object, src);
            let write = method == "into" || before.contains(".del(") || before.contains(".delete(");
            ctx.knex_table(*table, write, true, scope);
        }
        return;
    }
    if object.kind() == "call_expression" {
        if let (Some(class), Some(write)) = (ctx.repository_made(object), use_of(method, call, src)) {
            ctx.by_object(&class, write, at, true, scope);
        }
        return;
    }
    let Some(name) = dotted(object, src) else { return };
    if let Some(class) = ctx.repositories.get(&name).filter(|class| !class.is_empty()).cloned() {
        if let Some(write) = use_of(method, call, src) {
            // A field of the class has one type; a variable can be hidden.
            let sure = name.starts_with("this.");
            ctx.by_object(&class, write, at, sure, scope);
        }
        return;
    }
    let is_local = |name: &str| scope.locals.is_some_and(|l| l.holds(name));
    let class_like = |name: &str| name.starts_with(char::is_uppercase) && !is_local(name);
    // `manager.save(Order, row)`
    if name.to_ascii_lowercase().ends_with("manager") {
        let class = args.first().filter(|a| a.kind() == "identifier").map(|a| text(*a, src));
        if let (Some(class), Some(write)) = (class.filter(|c| class_like(c)), use_of(method, call, src)) {
            ctx.by_object(class, write, at, false, scope);
        }
        return;
    }
    // `Order.findAll()`
    if object.kind() == "identifier" && class_like(&name) {
        let write = match method {
            m if SEQUELIZE_READS.contains(&m) => Some(false),
            m if SEQUELIZE_WRITES.contains(&m) => Some(true),
            m => use_of(m, call, src),
        };
        if let Some(write) = write {
            ctx.by_object(&name, write, at, false, scope);
        }
    }
}

/// `knex("orders").where(...)`. Of a variable that is only called `knex`, or of
/// a transaction, the name speaks and nothing else.
fn knex_call(call: Node, name: &str, args: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let is_known = ctx.knex.contains(name);
    if !is_known && !matches!(name, "knex" | "trx") {
        return;
    }
    let Some(table) = args.first().filter(|a| a.kind() == "string") else {
        return;
    };
    let after = calls_after(call, ctx.src);
    if after.is_empty() && !is_known {
        return;
    }
    let write = after.iter().any(|(name, _)| QUERY_WRITES.contains(name));
    let sure = is_known && !after.is_empty() && !scope.locals.is_some_and(|l| l.holds(name));
    ctx.knex_table(*table, write, sure, scope);
    for (method, joined) in after {
        if KNEX_JOINS.contains(&method) {
            if let Some(table) = super::arguments(joined).first() {
                ctx.knex_table(*table, false, sure, scope);
            }
        }
    }
}
