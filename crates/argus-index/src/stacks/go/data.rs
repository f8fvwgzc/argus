//! Tables that are read and written: SQL text, GORM, bun, xorm, squirrel.

use super::imports::{Import, Library};
use super::syntax::{children, field};
use super::texts::{Key, Text, Use};
use super::types::{Home, Type};
use super::walk::{Call, Reader, Value};
use crate::facts::{fact_about, fact_site, push_text, sql_refs, table_name, Piece};
use crate::graph_calls::{graph_facts, graph_uses};
use argus_core::fact;
use tree_sitter::Node;

/// A query of GORM or xorm while its chain goes on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Query<'a> {
    library: Library,
    /// `Table("orders")`
    table: Option<Key>,
    /// `Model(&Order{})`
    model: Option<Type<'a>>,
    /// Its statement is SQL text, which was read where it is written.
    raw: bool,
    /// `Association("Roles")`: what follows is about the rows of the other struct.
    association: Option<Key>,
    /// `Preload("Items.Product")` and `Joins("Company")`: the fields of the model
    /// that are read with it, and whether they are part of the statement itself.
    with: Vec<(Key, bool)>,
    /// The type of the database is known, or nothing speaks against it.
    certain: bool,
}

impl<'a> Query<'a> {
    fn new(library: Library, certain: bool) -> Query<'a> {
        Query {
            library,
            table: None,
            model: None,
            raw: false,
            association: None,
            with: Vec::new(),
            certain,
        }
    }

    /// The query a variable of a type is.
    pub fn of_type(of: &Type<'a>) -> Option<Query<'a>> {
        match (of.home, of.name) {
            (Home::Package(Library::Gorm), "DB") => Some(Query::new(Library::Gorm, true)),
            (Home::Package(Library::Xorm), "Engine" | "Session" | "EngineInterface" | "Interface" | "EngineGroup") => {
                Some(Query::new(Library::Xorm, true))
            }
            _ => None,
        }
    }

    /// `if open { query = query.Where("open") }`: the same table, or none that is known.
    pub fn or(self, other: Query<'a>) -> Query<'a> {
        if (&self.table, &self.model) == (&other.table, &other.model) {
            let mut both = self;
            let more = other.with.into_iter().filter(|w| !both.with.contains(w));
            both.with.extend(more.collect::<Vec<_>>());
            return both;
        }
        let names_nothing = |q: &Query| q.table.is_none() && q.model.is_none();
        if names_nothing(&self) {
            return Query {
                certain: false,
                ..other
            };
        }
        if names_nothing(&other) {
            return Query { certain: false, ..self };
        }
        Query {
            table: None,
            model: None,
            raw: true,
            ..self
        }
    }
}

/// A statement that bun or squirrel builds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Builder {
    library: Library,
    statement: Statement,
    certain: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Statement {
    /// None yet.
    Open,
    Read,
    Write,
    /// `NewCreateTable`: names a class and reads nothing.
    Other,
}

impl Builder {
    pub fn squirrel() -> Builder {
        Builder {
            library: Library::Squirrel,
            statement: Statement::Open,
            certain: true,
        }
    }
}

/// Methods that take SQL text, of database/sql, sqlx, pgx, GORM and xorm.
fn takes_sql(method: &str) -> bool {
    let plain = method.strip_suffix("Context").unwrap_or(method);
    matches!(
        plain,
        "Query"
            | "QueryRow"
            | "Exec"
            | "Prepare"
            | "Get"
            | "Select"
            | "NamedExec"
            | "NamedQuery"
            | "Queryx"
            | "QueryRowx"
            | "MustExec"
            | "Preparex"
            | "PrepareNamed"
            | "QueryFunc"
            | "Queue"
            | "Raw"
            | "SQL"
            | "NewRaw"
            | "QueryString"
            | "QueryInterface"
    )
}

/// The methods of database/sql, which other libraries have too.
fn runs_sql(method: &str) -> bool {
    let plain = method.strip_suffix("Context").unwrap_or(method);
    matches!(plain, "Query" | "QueryRow" | "Exec" | "Prepare")
}

/// Methods that log or wrap an error: a statement given to them is not run.
fn shows_text(method: &str) -> bool {
    const STARTS: &[&str] = &[
        "Print", "Fprint", "Log", "Debug", "Info", "Warn", "Error", "Fatal", "Panic", "Trace", "Wrap", "Msg",
    ];
    STARTS.iter().any(|s| method.starts_with(s))
}

/// Methods of GORM that go on with a query.
fn goes_on(library: Library, method: &str) -> bool {
    let both = matches!(
        method,
        "Where" | "Or" | "Not" | "Having" | "Select" | "Omit" | "Limit" | "Distinct"
    );
    both || match library {
        Library::Gorm => matches!(
            method,
            "Preload"
                | "Joins"
                | "InnerJoins"
                | "Order"
                | "Offset"
                | "Group"
                | "Unscoped"
                | "WithContext"
                | "Session"
                | "Debug"
                | "Clauses"
                | "Scopes"
                | "Attrs"
                | "Assign"
                | "Set"
                | "Begin"
                | "New"
                | "LogMode"
                | "Model"
                | "Table"
                | "Raw"
        ),
        _ => matches!(
            method,
            "ID" | "Id"
                | "And"
                | "In"
                | "NotIn"
                | "Table"
                | "Alias"
                | "Join"
                | "Cols"
                | "AllCols"
                | "MustCols"
                | "Nullable"
                | "OrderBy"
                | "Asc"
                | "Desc"
                | "GroupBy"
                | "NoAutoCondition"
                | "NoAutoTime"
                | "ForUpdate"
                | "Context"
                | "NewSession"
                | "UseBool"
                | "Incr"
                | "Decr"
                | "SetExpr"
                | "SQL"
                | "Sql"
        ),
    }
}

/// Methods that others than a database hardly have: `repo.conn().Model(&user)`.
fn starts_query(method: &str) -> bool {
    matches!(
        method,
        "Model" | "Table" | "Where" | "Preload" | "Joins" | "InnerJoins" | "Unscoped" | "Clauses" | "Scopes"
    )
}

/// What a method that ends a query does: `(reads, writes)`, and whether its
/// first argument names the table when nothing else does.
fn ends(library: Library, method: &str) -> Option<(bool, bool, bool)> {
    let (read, write) = ((true, false), (false, true));
    let ((reads, writes), names) = match (library, method) {
        (Library::Gorm, "First" | "Take" | "Last" | "Find" | "FindInBatches" | "FirstOrInit" | "Related") => {
            (read, true)
        }
        (Library::Gorm, "Count" | "Pluck" | "Scan" | "Row" | "Rows") => (read, false),
        (Library::Gorm, "Create" | "CreateInBatches" | "Save" | "Delete" | "Updates" | "UpdateColumns") => {
            (write, true)
        }
        (Library::Gorm, "Update" | "UpdateColumn") => (write, false),
        (Library::Gorm, "FirstOrCreate") => ((true, true), true),
        (Library::Xorm, "Get" | "Find" | "Exist" | "Count" | "FindAndCount" | "Iterate" | "Rows") => (read, true),
        (Library::Xorm, "Sum" | "SumInt" | "Sums") => (read, true),
        (Library::Xorm, "Insert" | "InsertOne" | "InsertMulti" | "Update" | "Delete") => (write, true),
        _ => return None,
    };
    Some((reads, writes, names))
}

/// Whether a variable or a function is called like a database.
fn is_database_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "db" | "tx" | "orm" | "conn" | "database")
        || lower.ends_with("db")
        || lower.ends_with("_tx")
}

impl<'a> Reader<'a> {
    /// Adds what a call does to a table.
    fn table_fact(&mut self, write: bool, key: &str, target: &str, lines: (i64, i64), literal: bool) {
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        let site = fact_site(self.path, &self.owner().id, kind, key, "", lines, literal);
        self.facts.push(fact_about(target, site));
    }

    /// A string that is run as SQL. `certain` is false when only the name of the
    /// method says so.
    fn run(&mut self, text: &Text, lines: (i64, i64), certain: bool) -> bool {
        let mut is_sql = false;
        for id in text.ids.clone() {
            let refs = self.tables_of(id);
            for (r, sure) in refs.iter() {
                // A table named by a variable is none that is known.
                if r.hole.is_none() {
                    self.table_fact(r.write, &r.table, "", lines, *sure && text.certain && certain);
                }
            }
            if !refs.is_empty() || self.texts[id].starts_statement() {
                is_sql = true;
                self.texts[id].used = Use::Run;
            }
        }
        is_sql
    }

    /// The first argument that is SQL text, run.
    fn run_first(&mut self, call: &Call<'a>, certain: bool) -> bool {
        for value in &call.values {
            if let Value::Text(text) = value {
                if self.run(text, call.lines, certain) {
                    return true;
                }
            }
        }
        false
    }

    /// Tables named by a part of a statement: `users u` behind `SELECT * FROM`,
    /// `LEFT JOIN emails e ON ...` behind a table. `skip` is the name that was
    /// put in front to make it a statement.
    fn run_part(&mut self, call: &Call<'a>, front: &str, skip: &str, write: bool, certain: bool) {
        let Some((Value::Text(text), _)) = call.arg(0) else {
            return;
        };
        for id in &text.ids {
            let written = &self.texts[*id];
            let mut pieces: Vec<Piece> = Vec::new();
            push_text(&mut pieces, front);
            pieces.extend(written.pieces.iter().cloned());
            let certain = text.certain && certain && written.is_whole() && !written.may_change;
            for r in sql_refs(&pieces) {
                if r.hole.is_none() && r.table != skip {
                    self.table_fact(write, &r.table, "", call.lines, certain && r.known);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------------

    /// SQL given to a method that takes it. Gives the value of the call when it was one.
    pub fn sql_call(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        if !self.types.imports.has_sql() {
            return self.sql_without_import(call);
        }
        if call.method == "CopyFrom" && self.has(Library::Pgx) {
            return self.copy_from(call);
        }
        // `query = db.Rebind(query)` is the same statement.
        if matches!(call.method, "Rebind" | "In" | "Named") {
            let text = call.values.first().filter(|v| matches!(v, Value::Text(_)))?;
            return Some(Value::Results(std::rc::Rc::new(vec![text.clone()])));
        }
        if !takes_sql(call.method) {
            return None;
        }
        // A method of this file with such a name is a function of the project.
        let own =
            matches!(&call.receiver, Some(Value::Instance(of)) if self.methods.contains_key(&(of.name, call.method)));
        let found = self.run_first(call, !own);
        found.then_some(Value::Unknown)
    }

    /// Cypher given to the driver of Neo4j or to Kuzu: `neo4j.ExecuteQuery(ctx,
    /// driver, "MATCH ...", params, ...)`, `session.Run(ctx, "...", params)`,
    /// `tx.Run(...)` in the function given to `ExecuteRead` or `ExecuteWrite`, and
    /// `conn.Query("...")` of Kuzu. The first string among the arguments is the
    /// query. Gives the value of the call when it was Cypher.
    pub fn graph_call(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        let takes = |library: &Library| match library {
            Library::Neo4j => matches!(call.method, "Run" | "ExecuteQuery"),
            Library::Kuzu => matches!(call.method, "Query" | "Prepare"),
            _ => false,
        };
        let library = [Library::Neo4j, Library::Kuzu]
            .into_iter()
            .find(|l| self.has(*l) && takes(l))?;
        // `t.Run("...", ...)` of a test, or a type of the project: no driver.
        let is_driver = match &call.receiver {
            Some(Value::Package(import)) => import.library == library,
            Some(Value::Instance(of)) => of.home == Home::Package(library),
            Some(Value::Unknown | Value::Name(_) | Value::Made(_)) | None => true,
            Some(_) => false,
        };
        let text = call.values.iter().find_map(|value| match value {
            Value::Text(text) => Some(text.clone()),
            _ => None,
        });
        let text = text.filter(|_| is_driver)?;
        let mut found = false;
        for id in text.ids {
            let written = &self.texts[id];
            let Some(uses) = graph_uses(&written.pieces) else {
                continue;
            };
            // One of several strings, or one that changes, is not certain.
            let literal = text.certain && written.is_whole() && !written.may_change;
            let facts = graph_facts(self.path, &self.owner().id, &uses, call.lines, literal);
            self.facts.extend(facts);
            self.texts[id].used = Use::Run;
            found = true;
        }
        found.then_some(Value::Unknown)
    }

    /// `s.db.Exec("DELETE FROM carts")` in a file that imports no database: the
    /// field is declared in another file of the package. The statement says what
    /// it is, so it counts, but not as certain.
    fn sql_without_import(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        let opaque = matches!(&call.receiver, Some(Value::Unknown | Value::Name(_) | Value::Made(_)));
        let is_database = opaque && runs_sql(call.method) && is_database_name(self.receiver_label(call));
        (is_database && self.run_first(call, false)).then_some(Value::Unknown)
    }

    /// pgx `CopyFrom(ctx, pgx.Identifier{"public", "orders"}, ...)`.
    fn copy_from(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        let at = call.args.iter().position(|a| {
            a.kind() == "composite_literal"
                && field(*a, "type")
                    .and_then(|t| self.types.of(t))
                    .is_some_and(|t| t.is(Library::Pgx, "Identifier"))
        })?;
        let Value::Texts(ids) = &call.values[at] else {
            return None;
        };
        let table = crate::facts::plain_text(&self.texts[*ids.last()?].pieces)?;
        self.table_fact(true, &table, "", call.lines, true);
        Some(Value::Unknown)
    }

    /// Calls of GORM, xorm, bun and squirrel on something of no known type.
    pub fn unknown_data_call(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        for library in [Library::Gorm, Library::Xorm] {
            if !self.has(library) {
                continue;
            }
            let label = self.receiver_label(call);
            // Those are what xorm calls its own; a web framework has an engine too.
            let of_xorm = library == Library::Xorm && matches!(label, "engine" | "session" | "sess");
            let named = of_xorm || is_database_name(label);
            // A type of the project that wraps the database does what it likes.
            let typed = matches!(call.receiver, Some(Value::Instance(_)));
            let starts = goes_on(library, call.method) && (named || starts_query(call.method));
            if (starts && (named || !typed)) || (ends(library, call.method).is_some() && named) {
                let query = Query::new(library, named && !typed);
                return Some(self.query_call(call, query));
            }
        }
        if let Some(builder) = self.bun_call(call) {
            return Some(builder);
        }
        let all_text = !call.values.is_empty() && call.values.iter().all(|v| matches!(v, Value::Text(_)));
        if self.has(Library::Squirrel) && all_text && squirrel_statement(call.method).is_some() {
            let builder = Builder {
                certain: false,
                ..Builder::squirrel()
            };
            return Some(self.builder_call(call, builder));
        }
        None
    }

    /// `db.NewSelect()` of bun. The names are its own, so they are enough.
    pub fn bun_call(&self, call: &Call<'a>) -> Option<Value<'a>> {
        let statement = bun_statement(call.method).filter(|_| self.has(Library::Bun))?;
        Some(Value::Builder(Builder {
            library: Library::Bun,
            statement,
            certain: true,
        }))
    }

    /// A function of the package of a library that talks to a database.
    pub fn data_package_call(&mut self, call: &Call<'a>, import: Import<'a>) -> Option<Value<'a>> {
        match (import.library, call.method) {
            (Library::Gorm, "Open") => Some(Value::Query(Query::new(Library::Gorm, true))),
            // `gorm.G[User](db)`
            (Library::Gorm, "G") => {
                let of = field(call.node, "type_arguments").and_then(|a| children(a).into_iter().next());
                let mut query = Query::new(Library::Gorm, true);
                query.model = of.and_then(|t| self.types.of(t)).filter(Type::may_be_model);
                Some(Value::Query(query))
            }
            (Library::Xorm, "NewEngine") => Some(Value::Query(Query::new(Library::Xorm, true))),
            (Library::Bun, "NewDB") => Some(Value::Unknown),
            (Library::Squirrel, _) => Some(self.builder_call(call, Builder::squirrel())),
            (Library::Sql | Library::Sqlx | Library::Pgx, _) => self.sql_call(call),
            _ => None,
        }
    }

    /// One step of a query of GORM or xorm.
    pub fn query_call(&mut self, call: &Call<'a>, query: Query<'a>) -> Value<'a> {
        let (library, method) = (query.library, call.method);
        let mut query = query;
        match method {
            "Model" if library == Library::Gorm => {
                query.model = call.values.first().and_then(|v| self.class_of(v));
                query.raw |= query.model.is_none();
                return Value::Query(query);
            }
            "Table" => {
                match call.arg(0) {
                    Some((value @ Value::Text(_), node)) => {
                        query.table = Some(self.table_of_text(value, node));
                    }
                    Some((value, _)) => query.model = self.class_of(value),
                    None => {}
                }
                query.raw |= query.table.is_none() && query.model.is_none();
                return Value::Query(query);
            }
            "Association" if library == Library::Gorm => {
                let field = call.arg(0).map(|(value, node)| self.key(value, node));
                query.association = Some(field.unwrap_or_default());
                return Value::Query(query);
            }
            "Joins" | "InnerJoins" if library == Library::Gorm => {
                let is_sql = call.values.first().and_then(|v| self.plain_start(v));
                // `Joins("Company")` names a field.
                if is_sql.is_some_and(|text| text.to_ascii_lowercase().contains("join ")) {
                    self.run_part(call, "SELECT * FROM argus_first ", "argus_first", false, query.certain);
                } else {
                    query.with.extend(self.fields_named(call).map(|fields| (fields, true)));
                }
                return Value::Query(query);
            }
            "Preload" if library == Library::Gorm => {
                query.with.extend(self.fields_named(call).map(|fields| (fields, false)));
            }
            "Raw" | "SQL" | "Sql" | "Exec" | "Query" | "QueryString" | "QueryInterface" => {
                self.run_first(call, query.certain);
                query.raw = true;
                return if matches!(method, "Raw" | "SQL" | "Sql") {
                    Value::Query(query)
                } else {
                    Value::Unknown
                };
            }
            "AutoMigrate" | "Sync" | "Sync2" | "CreateTable" => {
                for value in &call.values {
                    if let Some(of) = self.class_of(value) {
                        self.is_stored(&of, library);
                    }
                }
                return Value::Unknown;
            }
            _ => {}
        }
        if let Some(field) = query.association.take() {
            return self.association_call(call, query, field);
        }
        if let Some((reads, writes, names)) = ends(library, method) {
            if !query.raw {
                let given = call.values.first().filter(|_| names).and_then(|v| self.class_of(v));
                // What is deleted or saved is what is given; what is read can be
                // a part of the model. `Related` is GORM 1.
                let prefers_given = matches!(method, "Delete" | "Save" | "Create" | "Insert" | "Related");
                let model = if prefers_given {
                    given.or(query.model)
                } else {
                    query.model.or(given)
                };
                for write in [false, true] {
                    if (write && writes) || (!write && reads) {
                        self.query_fact(write, &query.table, model, call.lines, query.certain);
                    }
                }
                if let (Some(of), None, true) = (&model, &query.table, query.certain) {
                    self.is_stored(of, library);
                }
                // `Count` and `Scan` leave out what is loaded by statements of its own.
                let with = query
                    .with
                    .iter()
                    .filter(|(_, is_joined)| reads && (names || *is_joined));
                if let Some(of) = model {
                    for (fields, _) in with {
                        self.fields_fact(false, &of, fields, call.lines, query.certain);
                    }
                }
            }
            let into = call.values.first().and_then(|v| self.class_of(v));
            if let Some(of) = into.filter(|of| of.home == Home::Here) {
                self.scanned.insert(of.name);
            }
            return Value::Unknown;
        }
        if goes_on(library, method) {
            // A query inside a condition is read too.
            for value in &call.values {
                self.query_goes_on(value, call.lines);
            }
            return Value::Query(query);
        }
        Value::Unknown
    }

    /// What ends `db.Model(&user).Association("Roles")`. Adding rows and taking
    /// them away changes the table that says which belong together.
    fn association_call(&mut self, call: &Call<'a>, mut query: Query<'a>, field: Key) -> Value<'a> {
        let write = match call.method {
            "Find" | "Count" => false,
            "Append" | "Replace" | "Delete" | "Clear" => true,
            _ => {
                query.association = Some(field);
                return Value::Query(query);
            }
        };
        let model = query.model.filter(|_| !query.raw);
        if let Some(of) = model {
            self.fields_fact(write, &of, &field, call.lines, query.certain);
            for (more, _) in query.with.iter().filter(|_| call.method == "Find") {
                let fields = Key {
                    text: format!("{}.{}", field.text, more.text),
                    literal: field.literal && more.literal,
                };
                self.fields_fact(false, &of, &fields, call.lines, query.certain);
            }
        }
        let into = call.values.first().and_then(|v| self.class_of(v));
        if let Some(of) = into.filter(|_| call.method == "Find") {
            self.query_fact(false, &None, Some(of), call.lines, query.certain);
            if query.certain {
                self.is_stored(&of, query.library);
            }
        }
        Value::Unknown
    }

    /// The fields that `Preload("Items.Product")` names, `*` for all of them.
    fn fields_named(&self, call: &Call<'a>) -> Option<Key> {
        const ALL: &str = "clause.Associations";
        let (value, node) = call.arg(0)?;
        if self.text(node) == ALL {
            return Some(Key {
                text: "*".to_string(),
                literal: true,
            });
        }
        let key = self.key(value, node);
        match key.text.strip_suffix(&format!("${{{ALL}}}")) {
            Some(before) => Some(Key {
                text: format!("{before}*"),
                literal: true,
            }),
            None => Some(key),
        }
    }

    /// A fact for the tables that fields of a model lead to.
    fn fields_fact(&mut self, write: bool, of: &Type<'a>, fields: &Key, lines: (i64, i64), certain: bool) {
        let is_name = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_');
        let path = fields.text.strip_suffix(".*").unwrap_or(&fields.text);
        if fields.literal && (path == "*" || path.split('.').all(is_name)) {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            let detail = format!("{}{}", fact::BY_FIELDS, fields.text);
            let site = fact_site(self.path, &self.owner().id, kind, "", &detail, lines, certain);
            self.facts.push(fact_about(of.written, site));
        }
    }

    /// A struct of this file that a library reads or writes has a table.
    fn is_stored(&mut self, of: &Type<'a>, library: Library) {
        if of.home == Home::Here {
            self.stored.entry(of.name).or_insert(library);
        }
    }

    /// A fact for the table a query names.
    fn query_fact(
        &mut self,
        write: bool,
        table: &Option<Key>,
        model: Option<Type<'a>>,
        lines: (i64, i64),
        certain: bool,
    ) {
        if let Some(key) = table {
            let is_name = !key.text.is_empty() && !key.text.contains("${");
            if is_name {
                self.table_fact(write, &key.text, "", lines, key.literal && certain);
            }
        } else if let Some(model) = model {
            self.table_fact(write, "", model.written, lines, certain);
        }
    }

    /// A query that is handed to other code, which ends it: at least read.
    pub fn query_goes_on(&mut self, value: &Value<'a>, lines: (i64, i64)) {
        if let Value::Query(query) = value {
            if !query.raw {
                self.query_fact(false, &query.table.clone(), query.model, lines, false);
            }
        }
    }

    /// `orders` of `Table("orders")`, `Table("orders AS o")`, `Table("shop.orders")`.
    fn table_of_text(&self, value: &Value<'a>, node: Node<'a>) -> Key {
        let key = self.key(value, node);
        let name = table_name(&key.text).or_else(|| {
            let mut refs = sql_refs(&[Piece::Text(format!("SELECT * FROM {}", key.text))]);
            (refs.len() == 1).then(|| refs.remove(0).table)
        });
        Key {
            text: name.unwrap_or_default(),
            literal: key.literal,
        }
    }

    /// The class of a value, when it can be one of a table.
    fn class_of(&self, value: &Value<'a>) -> Option<Type<'a>> {
        let Value::Instance(of) = value else { return None };
        let is_class = of.may_be_model() && !self.types.is_interface(of);
        is_class.then_some(*of)
    }

    fn plain_start(&self, value: &Value<'a>) -> Option<String> {
        let Value::Text(text) = value else { return None };
        match self.texts[*text.ids.first()?].pieces.first()? {
            Piece::Text(t) => Some(t.clone()),
            Piece::Hole(_) => None,
        }
    }

    /// One step of a statement that bun or squirrel builds.
    pub fn builder_call(&mut self, call: &Call<'a>, builder: Builder) -> Value<'a> {
        let mut builder = builder;
        let (certain, method) = (builder.certain, call.method);
        if builder.library == Library::Bun {
            let write = match builder.statement {
                Statement::Read => false,
                Statement::Write => true,
                _ => return Value::Builder(builder),
            };
            match method {
                "Model" => {
                    if let Some(of) = call.values.first().and_then(|v| self.class_of(v)) {
                        self.table_fact(write, "", of.written, call.lines, certain);
                    }
                }
                "Table" | "TableExpr" | "ModelTableExpr" => {
                    self.run_part(call, "SELECT * FROM ", "", write, certain);
                }
                "Join" => self.run_part(call, "SELECT * FROM argus_first ", "argus_first", false, certain),
                "Scan" | "Exec" | "Count" | "Exists" | "ScanAndCount" | "Rows" => return Value::Unknown,
                _ => {}
            }
            return Value::Builder(builder);
        }
        if builder.statement == Statement::Open {
            let Some(statement) = squirrel_statement(method) else {
                let is_builder = matches!(method, "PlaceholderFormat" | "RunWith");
                return if is_builder {
                    Value::Builder(builder)
                } else {
                    Value::Unknown
                };
            };
            builder.statement = statement;
            if statement == Statement::Write {
                self.run_part(call, "SELECT * FROM ", "", true, certain);
            }
            return Value::Builder(builder);
        }
        match method {
            "From" | "Into" | "Table" => {
                let write =
                    builder.statement == Statement::Write && method != "From" || is_delete(self.receiver_label(call));
                self.run_part(call, "SELECT * FROM ", "", write, certain);
            }
            "Join" | "LeftJoin" | "RightJoin" | "InnerJoin" | "CrossJoin" => {
                self.run_part(call, "SELECT * FROM argus_first JOIN ", "argus_first", false, certain);
            }
            "ToSql" | "MustSql" | "Exec" | "Query" | "QueryRow" | "Scan" | "ExecContext" | "QueryContext"
            | "QueryRowContext" => return Value::Unknown,
            _ => {}
        }
        Value::Builder(builder)
    }

    // -----------------------------------------------------------------------
    // At the end
    // -----------------------------------------------------------------------

    /// What a call does with the strings and routers it is given, whatever it is.
    pub fn after_call(&mut self, call: &Call<'a>) {
        let shown = match &call.receiver {
            Some(Value::Package(import)) => {
                matches!(
                    import.library,
                    Library::Fmt | Library::Standard | Library::Http | Library::Kafka | Library::Nats
                ) || shows_text(call.method)
            }
            Some(_) => shows_text(call.method),
            None => call.method == "panic" || shows_text(call.method),
        };
        if shown {
            for value in &call.values {
                if let Value::Text(text) = value {
                    for id in &text.ids {
                        if self.texts[*id].used == Use::Open {
                            self.texts[*id].used = Use::Shown;
                        }
                    }
                }
            }
        } else {
            let goes_on = matches!(call.receiver, Some(Value::Query(_)));
            for value in call.values.iter().filter(|_| !goes_on) {
                self.query_goes_on(value, call.lines);
            }
            self.given_away(call);
        }
        self.routers_given(call);
        self.note_migration(call);
    }

    /// Remembers where a string went that a function of the project may run.
    fn given_away(&mut self, call: &Call<'a>) {
        let owner = self.owner();
        for value in &call.values {
            if let Value::Text(text) = value {
                for id in &text.ids {
                    let written = &mut self.texts[*id];
                    if written.used == Use::Open {
                        written.given.get_or_insert((owner, call.lines));
                    }
                }
            }
        }
    }

    /// goose's `AddMigrationContext(up, down)`: the last one takes it back.
    fn note_migration(&mut self, call: &Call<'a>) {
        let is_goose = matches!(&call.receiver, Some(Value::Package(i)) if i.library == Library::Migrations);
        if !is_goose || call.args.len() < 2 || !call.method.starts_with("Add") {
            return;
        }
        if let Some(last) = call.args.last().filter(|a| a.kind() == "identifier") {
            self.down_functions.insert(self.text(*last));
        }
    }

    /// Statements that were never seen to run, in a file that works with a
    /// database: a function of the project gets them, a list, another file.
    pub fn open_statements(&mut self) {
        if !self.types.imports.has_sql() {
            return;
        }
        for id in 0..self.texts.len() {
            if self.texts[id].used != Use::Open {
                continue;
            }
            let written = &self.texts[id];
            let (owner, lines) = written.given.unwrap_or((written.owner, written.lines));
            for (r, _) in self.tables_of(id).iter() {
                if r.hole.is_none() {
                    let kind = if r.write { fact::DB_WRITE } else { fact::DB_READ };
                    self.facts
                        .push(fact_site(self.path, &owner.id, kind, &r.table, "", lines, false));
                }
            }
        }
    }
}

fn is_delete(label: &str) -> bool {
    label == "Delete"
}

fn bun_statement(method: &str) -> Option<Statement> {
    Some(match method {
        "NewSelect" => Statement::Read,
        "NewInsert" | "NewUpdate" | "NewDelete" | "NewMerge" | "NewTruncateTable" => Statement::Write,
        "NewCreateTable" | "NewDropTable" | "NewCreateIndex" | "NewDropIndex" | "NewAddColumn" | "NewDropColumn" => {
            Statement::Other
        }
        _ => return None,
    })
}

fn squirrel_statement(method: &str) -> Option<Statement> {
    match method {
        "Select" => Some(Statement::Read),
        "Insert" | "Replace" | "Update" | "Delete" => Some(Statement::Write),
        _ => None,
    }
}
