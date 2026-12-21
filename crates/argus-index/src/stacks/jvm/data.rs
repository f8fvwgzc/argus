//! What reads and writes a database: Spring Data repositories, SQL and JPQL in
//! strings (JDBC and its templates, `EntityManager`, MyBatis, Jdbi), jOOQ with
//! the table as text, and Exposed's table objects.

use super::scope::{is_stringlike, Value};
use super::syntax::{self, Class, ClassKind, Method, Type};
use super::{exposed, Call, Ctx, Place, Reader};
use super::{graph, jpql};
use crate::ddl::Statement;
use crate::facts::{sql_refs, table_name, Piece};
use argus_core::fact;
use argus_core::schema::{SchemaOp, SchemaSource};
use tree_sitter::Node;

/// Packages whose calls take SQL as text.
pub(super) const SQL_PACKAGES: &[&str] = &[
    "java.sql",
    "javax.sql",
    "org.springframework.jdbc",
    "org.springframework.r2dbc",
    "org.springframework.batch.item.database",
    "org.springframework.orm",
    "org.springframework.data.jpa",
    "io.r2dbc",
    "jakarta.persistence",
    "javax.persistence",
    "org.hibernate",
    "org.jdbi",
    "org.jooq",
    "org.flywaydb",
    "io.vertx.sqlclient",
    "io.vertx.mutiny.sqlclient",
    "org.apache.commons.dbutils",
];

pub(super) const JPA_PACKAGES: &[&str] = &["jakarta.persistence", "javax.persistence", "org.hibernate"];

/// The methods of those packages that run or prepare SQL.
const SQL_CALLS: &[&str] = &[
    "query",
    "queryForObject",
    "queryForList",
    "queryForMap",
    "queryForRowSet",
    "queryForStream",
    "update",
    "batchUpdate",
    "execute",
    "sql",
    "prepareStatement",
    "prepareCall",
    "executeQuery",
    "executeUpdate",
    "executeLargeUpdate",
    "addBatch",
    "createStatement",
    "createNativeQuery",
    "createNativeMutationQuery",
    "createSQLQuery",
    "createUpdate",
    "createQuery",
    "createScript",
    "createCall",
    "prepareBatch",
    "preparedQuery",
    "select",
    "fetch",
    "fetchOne",
    "fetchMany",
    "fetchValue",
    "resultQuery",
];

/// Calls whose text is JPQL when the file works with JPA.
const JPQL_CALLS: &[&str] = &["createQuery", "createSelectionQuery", "createMutationQuery"];

/// Methods of `EntityManager` and Hibernate's `Session` on one object or class.
const ENTITY_READS: &[&str] = &["find", "getReference", "get", "load"];
const ENTITY_WRITES: &[&str] = &["persist", "merge", "remove", "save", "saveOrUpdate", "update", "delete"];

const JOOQ_READS: &[&str] = &[
    "from",
    "selectFrom",
    "join",
    "innerJoin",
    "leftJoin",
    "leftOuterJoin",
    "rightJoin",
    "rightOuterJoin",
    "fullJoin",
    "crossJoin",
    "fetchCount",
];
const JOOQ_WRITES: &[&str] = &["insertInto", "update", "deleteFrom", "delete", "mergeInto", "truncate"];

/// What the methods a repository inherits do with its table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inherits {
    Nothing,
    /// Reads. Until version 3 of Spring Data these also wrote.
    Reads,
    ReadsAndWrites,
}

/// The interfaces a repository extends.
const REPOSITORIES: &[(&str, Inherits)] = &[
    ("Repository", Inherits::Nothing),
    ("CrudRepository", Inherits::ReadsAndWrites),
    ("ListCrudRepository", Inherits::ReadsAndWrites),
    ("PagingAndSortingRepository", Inherits::Reads),
    ("ListPagingAndSortingRepository", Inherits::Reads),
    ("JpaRepository", Inherits::ReadsAndWrites),
    ("JpaRepositoryImplementation", Inherits::ReadsAndWrites),
    ("ReactiveCrudRepository", Inherits::ReadsAndWrites),
    ("ReactiveSortingRepository", Inherits::Reads),
    ("RxJava3CrudRepository", Inherits::ReadsAndWrites),
    ("RxJava3SortingRepository", Inherits::Reads),
    ("CoroutineCrudRepository", Inherits::ReadsAndWrites),
    ("CoroutineSortingRepository", Inherits::Reads),
    ("R2dbcRepository", Inherits::ReadsAndWrites),
    ("Neo4jRepository", Inherits::ReadsAndWrites),
    ("ReactiveNeo4jRepository", Inherits::ReadsAndWrites),
];

/// What a repository of Spring Data, Micronaut Data or Quarkus can do without
/// declaring it.
pub(super) const INHERITED_READS: &[&str] = &[
    "findAll",
    "findAllById",
    "findById",
    "findByIdOptional",
    "findBy",
    "findOne",
    "getById",
    "getOne",
    "getReferenceById",
    "existsById",
    "exists",
    "count",
    "listAll",
    "streamAll",
];
pub(super) const INHERITED_WRITES: &[&str] = &[
    "save",
    "saveAll",
    "saveAndFlush",
    "saveAllAndFlush",
    "insert",
    "insertAll",
    "update",
    "updateAll",
    "persist",
    "persistAndFlush",
    "delete",
    "deleteAll",
    "deleteAllById",
    "deleteAllByIdInBatch",
    "deleteAllInBatch",
    "deleteById",
    "deleteInBatch",
];

const REPOSITORY_PACKAGES: &[&str] = &[
    "org.springframework.data.repository",
    "org.springframework.data.repository.reactive",
    "org.springframework.data.repository.kotlin",
    "org.springframework.data.jpa.repository",
    "org.springframework.data.jpa.repository.support",
    "org.springframework.data.r2dbc.repository",
    "org.springframework.data.jdbc.repository",
    "org.springframework.data.neo4j.repository",
    "io.micronaut.data.repository",
    "io.micronaut.data.repository.reactive",
    "io.micronaut.data.repository.kotlin",
    "io.micronaut.data.jpa.repository",
];

/// Stores that keep no tables. Neo4j keeps its nodes under labels, which are
/// tables here.
const OTHER_STORES: &[&str] = &[
    "org.springframework.data.mongodb",
    "org.springframework.data.elasticsearch",
    "org.springframework.data.redis",
    "org.springframework.data.keyvalue",
    "org.springframework.data.cassandra",
    "org.springframework.data.couchbase",
    "io.micronaut.data.mongodb",
];

const JPA_QUERY: &[&str] = &["org.springframework.data.jpa.repository"];
const SQL_QUERY: &[&str] = &[
    "org.springframework.data.jdbc.repository.query",
    "org.springframework.data.r2dbc.repository",
    "org.springframework.data.r2dbc.repository.query",
];
const MYBATIS: &[&str] = &["org.apache.ibatis.annotations"];
const FLYWAY: &str = "org.flywaydb.core.api.migration";

/// The class whose objects a repository keeps.
struct Domain {
    class: String,
    /// The interface is one of the framework for certain.
    sure: bool,
    inherits: Inherits,
}

impl<'a> Reader<'a> {
    // -----------------------------------------------------------------------
    // Repositories
    // -----------------------------------------------------------------------

    /// `interface OwnerRepository extends JpaRepository<Owner, Integer>`: what
    /// it inherits and declares reads or writes the table of `Owner`.
    pub(super) fn repository(&mut self, class: &Class<'a>, at: &Place<'a>) {
        self.panache(class, at);
        if class.kind != ClassKind::Interface || self.imports.uses_any(OTHER_STORES) {
            return;
        }
        let Some(domain) = self.domain(class) else {
            return;
        };
        let lines = self.src.lines(class.node);
        let line = (lines.0, lines.0);
        if domain.inherits != Inherits::Nothing {
            let writes = domain.sure && domain.inherits == Inherits::ReadsAndWrites;
            self.fact((at.id, line), fact::DB_READ, "", "", domain.sure, &domain.class);
            self.fact((at.id, line), fact::DB_WRITE, "", "", writes, &domain.class);
        }
        for m in class.methods.iter().filter(|m| !m.has_body && !m.is_static) {
            self.repository_method(m, &domain, at);
        }
    }

    /// Quarkus: `class OrderRepository implements PanacheRepository<Order>`.
    fn panache(&mut self, class: &Class<'a>, at: &Place<'a>) {
        const PACKAGES: &[&str] = &[
            "io.quarkus.hibernate.orm.panache",
            "io.quarkus.hibernate.orm.panache.kotlin",
            "io.quarkus.hibernate.reactive.panache",
        ];
        let base = class.bases.iter().find(|b| {
            matches!(
                self.imports.from(&b.ty.name, PACKAGES),
                Some("PanacheRepository" | "PanacheRepositoryBase")
            )
        });
        let Some(of) = base.and_then(|b| self.class_argument(class, &b.ty)) else {
            return;
        };
        let line = self.src.lines(class.node).0;
        for kind in [fact::DB_READ, fact::DB_WRITE] {
            self.fact((at.id, (line, line)), kind, "", "", true, &of);
        }
    }

    /// `Order` in `JpaRepository<Order, Long>`. `None` in
    /// `interface Base<T> extends JpaRepository<T, Long>`, which is of no class.
    fn class_argument(&self, class: &Class<'a>, ty: &Type<'a>) -> Option<String> {
        let first = syntax::type_of(*ty.args.first()?, self.text)?;
        (!class.type_parameters.contains(&first.name.as_str())).then_some(first.name)
    }

    fn domain(&self, class: &Class<'a>) -> Option<Domain> {
        for base in &class.bases {
            let known = self.imports.from(&base.ty.name, REPOSITORY_PACKAGES);
            let Some((_, inherits)) = known.and_then(|n| REPOSITORIES.iter().find(|(r, _)| *r == n)) else {
                continue;
            };
            return Some(Domain {
                class: self.class_argument(class, &base.ty)?,
                sure: true,
                inherits: *inherits,
            });
        }
        let definition = class.annotations.iter().find(|a| {
            self.imports.from(a.name, &["org.springframework.data.repository"]) == Some("RepositoryDefinition")
        });
        if let Some(of) = definition.and_then(|a| a.arg(&["domainClass"])) {
            return Some(Domain {
                class: syntax::class_literal(of, self.text)?.to_string(),
                sure: true,
                inherits: Inherits::Nothing,
            });
        }
        // A base of the project itself (`BaseRepository<Owner, Long>`), which is
        // most likely a repository when the file works with Spring Data.
        let spring = self
            .imports
            .uses_any(&["org.springframework.data", "org.springframework.stereotype"]);
        let base = class
            .bases
            .iter()
            .find(|b| spring && b.ty.simple().ends_with("Repository") && b.ty.args.len() > 1)?;
        Some(Domain {
            class: self.class_argument(class, &base.ty)?,
            sure: false,
            inherits: Inherits::ReadsAndWrites,
        })
    }

    fn repository_method(&mut self, m: &Method<'a>, domain: &Domain, at: &Place<'a>) {
        let owner = self.method_id(m, at);
        let mut sure = domain.sure;
        for a in &m.annotations {
            // Spring Data Neo4j's `@Query("MATCH (p:Person) ...")`.
            if self.imports.from(a.name, graph::QUERY) == Some("Query") {
                let Some(text) = a.arg(&["value"]) else { break };
                let query = self.annotation_text(text, at.frame);
                let lines = self.src.lines(a.node);
                if !self.cypher(&query, owner, lines) {
                    self.fact((owner, lines), fact::DB_READ, "", "", false, &domain.class);
                }
                return;
            }
            let jpa = self.imports.from(a.name, JPA_QUERY);
            let sql = self.imports.from(a.name, SQL_QUERY) == Some("Query") || jpa == Some("NativeQuery");
            if !sql && jpa != Some("Query") {
                // The query of another framework, which is not read.
                sure &= syntax::last_segment(a.name) != "Query";
                continue;
            }
            // Without a text it only sets options of the derived query.
            let Some(text) = a.arg(&["value"]) else { break };
            let query = self.annotation_text(text, at.frame);
            let native = sql || a.flag("nativeQuery", self.text) == Some(true);
            let lines = self.src.lines(a.node);
            if !query.has_text() {
                self.fact((owner, lines), fact::DB_READ, "", "", false, &domain.class);
            } else if native {
                self.sql(&query, owner, lines, Some(domain));
            } else {
                self.jpql(&query, owner, lines, Some(domain));
            }
            return;
        }
        let (write, derived) = method_use(m.name);
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        let lines = self.src.lines(m.node);
        self.fact((owner, lines), kind, "", "", sure && derived, &domain.class);
    }

    // -----------------------------------------------------------------------
    // Texts
    // -----------------------------------------------------------------------

    /// The tables a SQL text names. `domain` is the class of the repository,
    /// which `#{#entityName}` stands for.
    fn sql(&mut self, sql: &Value, owner: &str, lines: (i64, i64), domain: Option<&Domain>) {
        for r in sql_refs(&sql.pieces) {
            let kind = if r.write { fact::DB_WRITE } else { fact::DB_READ };
            let sure = sql.certain && r.known;
            match r.hole.and_then(|h| sql.pieces.get(h)) {
                None => self.fact((owner, lines), kind, &r.table, "", sure, ""),
                Some(Piece::Hole(e)) if e == "#entityName" => {
                    if let Some(d) = domain {
                        self.fact((owner, lines), kind, "", "", sure && d.sure, &d.class);
                    }
                }
                // A table whose name is not known here.
                Some(_) => {}
            }
        }
    }

    fn jpql(&mut self, query: &Value, owner: &str, lines: (i64, i64), domain: Option<&Domain>) {
        let mut text = String::new();
        for p in &query.pieces {
            match p {
                Piece::Text(t) => text.push_str(t),
                Piece::Hole(e) if e == "#entityName" => text.push(jpql::OWN_ENTITY),
                Piece::Hole(_) => text.push(jpql::UNKNOWN),
            }
        }
        for (class, write) in jpql::entities(&text).unwrap_or_default() {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            let own = class.starts_with(jpql::OWN_ENTITY);
            match domain {
                Some(d) if own => self.fact((owner, lines), kind, "", "", query.certain && d.sure, &d.class),
                _ if own => {}
                _ => self.fact((owner, lines), kind, "", "", query.certain, &class),
            }
        }
    }

    /// The statements about the schema in a SQL text.
    fn ddl(&mut self, sql: &Value, lines: (i64, i64), ctx: &Ctx<'a>) {
        // Only a migration is run once and in order. Elsewhere the statement
        // may be for a test database, or may never run.
        let sure = sql.certain && ctx.migration && !ctx.conditional;
        let Some(text) = sql.plain() else {
            let upper = text_of(sql).to_uppercase();
            if upper.trim_start().starts_with("CREATE TABLE") || upper.trim_start().starts_with("ALTER TABLE") {
                let op = SchemaOp::Unread {
                    table: String::new(),
                    why: "the statement is put together from variables".to_string(),
                };
                self.site(ctx.owner, lines, SchemaSource::Migration, false, op);
            }
            return;
        };
        let lines = if sql.lines == (0, 0) { lines } else { sql.lines };
        self.statements(crate::ddl::statements(&text, lines.0), ctx.owner, lines, sure);
    }

    /// Adds statements of a text that stands on these lines.
    fn statements(&mut self, statements: Vec<Statement>, owner: &str, lines: (i64, i64), sure: bool) {
        for s in statements {
            let s = s.within(lines);
            self.site(owner, s.lines, SchemaSource::Migration, sure && s.certain, s.op);
        }
    }

    /// Whether a class is a migration of Flyway written in Java.
    pub(super) fn is_migration(&self, class: &Class<'a>) -> bool {
        class.bases.iter().any(|b| {
            matches!(
                self.imports.from(&b.ty.name, &[FLYWAY]),
                Some("BaseJavaMigration" | "JavaMigration")
            )
        })
    }

    // -----------------------------------------------------------------------
    // MyBatis
    // -----------------------------------------------------------------------

    /// `@Select("SELECT * FROM orders WHERE id = #{id}")` on the method of a mapper.
    pub(super) fn mapper(&mut self, class: &Class<'a>, at: &Place<'a>) {
        for m in &class.methods {
            for a in &m.annotations {
                let name = self.imports.from(a.name, MYBATIS);
                if !matches!(name, Some("Select" | "Insert" | "Update" | "Delete")) {
                    continue;
                }
                // Several strings are lines of one statement.
                let mut sql = Value {
                    certain: true,
                    ..Value::default()
                };
                for part in a.values(&["value"], self.text) {
                    sql.append(&self.scope.eval(part, at.frame));
                    sql.push_str(" ");
                }
                let sql = without_tags(sql).with_placeholders();
                let owner = self.method_id(m, at);
                self.sql(&sql, owner, self.src.lines(a.node), None);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------------

    pub(super) fn data_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        // Exposed runs a text with `exec("...")`.
        let is_exec = self.uses.exposed && link.name == "exec";
        if self.uses.sql || is_exec {
            let is_jpql = self.uses.jpa && JPQL_CALLS.contains(&link.name) && !self.imports.uses("org.jdbi");
            if is_jpql || is_exec || SQL_CALLS.contains(&link.name) {
                let texts: Vec<Node<'a>> = link
                    .args
                    .iter()
                    .map(|a| a.value)
                    .filter(|v| is_stringlike(*v))
                    .collect();
                for node in texts {
                    for mut text in self.scope.texts(node, ctx.frame) {
                        // Cypher is never SQL; the file may work with both.
                        if !text.has_text() || graph::is_cypher_value(&text) {
                            continue;
                        }
                        // A function of the class itself, or of the object a
                        // block in Kotlin is about.
                        text.certain &= !call.is_bare() || is_exec;
                        if is_jpql {
                            self.jpql(&text, ctx.owner, link.lines, None);
                        } else {
                            self.sql(&text, ctx.owner, link.lines, None);
                            self.ddl(&text, link.lines, ctx);
                        }
                    }
                }
            }
        }
        // `new SimpleJdbcInsert(source).withTableName("orders")`
        if link.name == "withTableName" && self.imports.uses("org.springframework.jdbc.core.simple") {
            if let Some(name) = link.arg(0, &[]) {
                self.table_text(name, true, link.lines, ctx);
            }
        }
        if self.uses.jpa {
            self.entity_call(call, ctx);
        }
        if self.uses.jooq {
            self.jooq_call(call, ctx);
        }
        self.repository_call(call, ctx);
        if self.uses.exposed {
            self.exposed_call(call, ctx);
        }
        if self.uses.graph {
            self.graph_call(call, ctx);
        }
    }

    /// A fact about a table whose name stands in a text of its own.
    fn table_text(&mut self, node: Node<'a>, write: bool, lines: (i64, i64), ctx: &Ctx<'a>) {
        let name = self.scope.eval(node, ctx.frame);
        if let Some(table) = name.plain().and_then(|n| table_name(&n)) {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact((ctx.owner, lines), kind, &table, "", name.literal(), "");
        }
    }

    /// `this.owners.save(owner)`: a method that a repository has without
    /// declaring it. That `Owners` is one stands in its own file.
    fn repository_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let write = INHERITED_WRITES.contains(&link.name);
        if !write && !INHERITED_READS.contains(&link.name) {
            return;
        }
        let Some(class) = self.receiver_type(call, ctx) else {
            return;
        };
        let is_library =
            self.imports.is_of_library(&class) || self.is_manager(&class) || self.is_graph_template(&class);
        if class.starts_with(char::is_uppercase) && !is_library {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact((ctx.owner, link.lines), kind, "", fact::BY_OBJECT, true, &class);
        }
    }

    /// The object of JPA or Hibernate that has all entities.
    fn is_manager(&self, class: &str) -> bool {
        matches!(
            self.imports.from(class, JPA_PACKAGES),
            Some("EntityManager" | "Session" | "StatelessSession")
        )
    }

    /// `em.find(Owner.class, id)`, `em.persist(owner)`, `query.from(Owner.class)`.
    fn entity_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let class = |at: usize| {
            let arg = link.arg(at, &[])?;
            syntax::class_literal(arg, self.text).map(str::to_string)
        };
        // The criteria API names the class and no table.
        let by_criteria = || {
            let packages = ["jakarta.persistence.criteria", "javax.persistence.criteria"];
            let before = &call.chain.links[..call.at];
            self.imports.uses_any(&packages) || before.iter().any(|l| l.name == "createQuery")
        };
        let criteria = match link.name {
            "from" if !call.is_bare() && by_criteria() => Some(false),
            "createCriteriaUpdate" | "createCriteriaDelete" => Some(true),
            _ => None,
        };
        let (write, class) = if let Some(write) = criteria {
            (write, class(0))
        } else {
            let write = ENTITY_WRITES.contains(&link.name);
            if !write && !ENTITY_READS.contains(&link.name) {
                return;
            }
            let Some(ty) = self.receiver_type(call, ctx) else {
                return;
            };
            if !self.is_manager(&ty) {
                return;
            }
            let of_types = || {
                let ty = syntax::type_of(*link.types.first()?, self.text)?;
                Some(ty.name)
            };
            let class = if write {
                link.arg(0, &[]).and_then(|a| self.type_of_object(a, ctx))
            } else {
                class(0).or_else(of_types)
            };
            (write, class)
        };
        if let Some(class) = class {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            self.fact((ctx.owner, link.lines), kind, "", "", true, &class);
        }
    }

    /// The class of an object: `new Owner()`, or a variable with its type.
    pub(super) fn type_of_object(&self, node: Node<'a>, ctx: &Ctx<'a>) -> Option<String> {
        let class = match node.kind() {
            "identifier" => self
                .scope
                .type_of(syntax::slice(node, self.text), ctx.frame)?
                .to_string(),
            _ => super::scope::made_type(node, self.text)?,
        };
        let of_language = matches!(class.as_str(), "Object" | "Any" | "T" | "E");
        (class.starts_with(char::is_uppercase) && !of_language).then_some(class)
    }

    /// `dsl.selectFrom("orders")`, `.from(table("orders"))`. The classes jOOQ
    /// generates from a database are not read.
    fn jooq_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let write = JOOQ_WRITES.contains(&link.name);
        if !write && !JOOQ_READS.contains(&link.name) {
            return;
        }
        let tables: Vec<Node<'a>> = link.args.iter().map(|a| a.value).collect();
        for node in tables {
            let name = if matches!(node.kind(), "method_invocation" | "call_expression") {
                // `table("orders")`, `DSL.table(name("shop", "orders")).as("o")`
                let chain = syntax::chain(node, self.text);
                let table = chain.links.iter().find(|l| l.name == "table");
                let Some(mut name) = table.and_then(|t| t.arg(0, &[])) else {
                    continue;
                };
                if let Some(last) = syntax::chain(name, self.text).links.last() {
                    if last.name == "name" {
                        let Some(part) = last.args.last() else { continue };
                        name = part.value;
                    }
                }
                name
            } else {
                node
            };
            if is_stringlike(name) {
                self.table_text(name, write, link.lines, ctx);
            }
        }
    }

    /// `Orders.insert { }`, `(Orders innerJoin Customers).selectAll()`.
    fn exposed_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let Some(write) = exposed::operation(link.name) else {
            return;
        };
        let mut tables: Vec<&str> = Vec::new();
        for before in &call.chain.links[..call.at] {
            if !before.is_call {
                tables.push(before.name);
            } else if before.name.ends_with("oin") {
                let joined = before.arg(0, &[]).filter(|a| a.kind() == "identifier");
                tables.extend(joined.map(|a| syntax::slice(a, self.text)));
            }
        }
        let mut joins: Vec<Node<'a>> = call.chain.root.into_iter().collect();
        for _ in 0..32 {
            let Some(node) = joins.pop() else { break };
            match node.kind() {
                "infix_expression" => {
                    let parts = syntax::children(node);
                    if let [left, word, right] = parts.as_slice() {
                        if syntax::slice(*word, self.text).ends_with("oin") {
                            joins.extend([*right, *left]);
                        }
                    }
                }
                "identifier" => tables.push(syntax::slice(node, self.text)),
                _ => {}
            }
        }
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        for table in tables.iter().filter(|t| t.starts_with(char::is_uppercase)) {
            self.fact((ctx.owner, link.lines), kind, "", "", true, table);
        }
    }

    /// `new ProducerRecord<>(...)`, `new Query("MATCH ...")`: what else an
    /// object says when it is made.
    pub(super) fn creation(&mut self, node: Node<'a>, ctx: &Ctx<'a>) {
        let ty = node
            .child_by_field_name("type")
            .and_then(|t| syntax::type_of(t, self.text));
        let Some(ty) = ty.filter(|t| matches!(t.simple(), "ProducerRecord" | "Query")) else {
            return;
        };
        let args = node
            .child_by_field_name("arguments")
            .map_or(Vec::new(), syntax::children);
        let lines = self.src.lines(node);
        match ty.simple() {
            "Query" if self.uses.graph => self.driver_query(&ty.name, args.first().copied(), lines, ctx),
            "Query" => {}
            _ => self.producer_record(&ty.name, args.first().copied(), lines, ctx),
        }
    }
}

/// The written parts of a text.
fn text_of(value: &Value) -> String {
    value
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Text(t) => Some(t.as_str()),
            Piece::Hole(_) => None,
        })
        .collect()
}

/// What Spring Data makes of the name of a method: whether it writes, and
/// whether the name alone says so. Every other name belongs to a query that is
/// written somewhere else (a named query).
fn method_use(name: &str) -> (bool, bool) {
    let starts = |words: &[&str]| {
        words.iter().any(|w| {
            name.strip_prefix(w)
                .is_some_and(|rest| rest.is_empty() || !rest.starts_with(char::is_lowercase))
        })
    };
    if starts(&[
        "save", "insert", "update", "delete", "remove", "persist", "merge", "upsert", "flush",
    ]) {
        return (true, true);
    }
    let read = starts(&["find", "read", "get", "query", "search", "stream", "count", "exists"]);
    (false, read)
}

/// The SQL in a `<script>` of MyBatis, without its tags.
fn without_tags(sql: Value) -> Value {
    let is_script = matches!(sql.pieces.first(), Some(Piece::Text(t)) if t.trim_start().starts_with("<script>"));
    if !is_script {
        return sql;
    }
    let mut out = Value {
        pieces: Vec::new(),
        ..sql
    };
    for piece in sql.pieces {
        let Piece::Text(text) = piece else {
            out.pieces.push(piece);
            continue;
        };
        let mut rest = text.as_str();
        while let Some((before, tag)) = rest.split_once('<') {
            out.push_str(before);
            let is_tag = tag.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
            match tag.split_once('>') {
                Some((_, after)) if is_tag => {
                    out.push_str(" ");
                    rest = after;
                }
                _ => {
                    out.push_str("<");
                    rest = tag;
                }
            }
        }
        out.push_str(rest);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stacks::Source;

    #[test]
    fn statements_stay_on_the_lines_of_their_text() {
        let text = "class V1 {}";
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
        let tree = parser.parse(text, None).unwrap();
        let source = Source {
            path: "V1.java",
            lang: argus_core::lang::JAVA,
            text,
            root: tree.root_node(),
            symbols: &[],
        };
        let mut reader = Reader::new(&source);
        let drop = |line: i64, certain: bool| Statement {
            op: SchemaOp::DropTable {
                table: "orders".to_string(),
            },
            lines: (line, line + 1),
            certain,
        };
        reader.statements(vec![drop(4, true), drop(5, false)], "owner", (3, 4), true);
        reader.statements(vec![drop(3, true)], "owner", (3, 4), false);
        let found: Vec<_> = reader
            .found
            .schema
            .iter()
            .map(|s| (s.line, s.end_line, s.seq, s.certain, s.source))
            .collect();
        let migration = SchemaSource::Migration;
        assert_eq!(
            found,
            [
                (4, 4, 0, true, migration),
                (4, 4, 1, false, migration),
                (3, 4, 2, false, migration)
            ]
        );
    }

    #[test]
    fn the_name_of_a_repository_method_says_what_it_does() {
        assert_eq!(method_use("findByLastName"), (false, true));
        assert_eq!(method_use("count"), (false, true));
        assert_eq!(method_use("deleteById"), (true, true));
        assert_eq!(method_use("saveAll"), (true, true));
        assert_eq!(method_use("ordersOfToday"), (false, false));
        // Not `find` and not `get`.
        assert_eq!(method_use("finder"), (false, false));
        assert_eq!(method_use("getaways"), (false, false));
    }
}
