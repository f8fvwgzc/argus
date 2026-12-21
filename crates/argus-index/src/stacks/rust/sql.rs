//! SQL in strings: what sqlx, rusqlite, tokio-postgres and their like are given
//! to run, and the SQL a file keeps in constants.

use super::names::VarKind;
use super::text::{one_line, For, Text};
use super::tree::{has_only_words, last_segment, path_before, squeeze, At, Chain, Step, NONE};
use super::{File, Out, Site};
use crate::ddl;
use crate::facts::{self, Piece};
use crate::sites::takes_away;
use argus_core::schema::{SchemaOp, SchemaSource};
use argus_core::{described, fact};
use std::collections::{HashMap, HashSet};

/// Crates that run SQL text.
const SQL_CRATES: &[&str] = &[
    "bb8_postgres",
    "deadpool_postgres",
    "diesel",
    "diesel_async",
    "duckdb",
    "libsql",
    "mysql",
    "mysql_async",
    "postgres",
    "r2d2_sqlite",
    "rusqlite",
    "rusqlite_migration",
    "sea_orm",
    "sea_orm_migration",
    "sqlx",
    "tokio_postgres",
    "tokio_rusqlite",
];

/// Crates that hand out a connection of one of these.
const POOL_CRATES: &[&str] = &["bb8", "deadpool", "mobc", "r2d2"];

/// Crates whose types and functions are around a value of another one:
/// `std::sync::Arc::new(client)`.
const AROUND_CRATES: &[&str] = &[
    "alloc",
    "anyhow",
    "async_std",
    "core",
    "futures",
    "once_cell",
    "parking_lot",
    "std",
    "tokio",
];

/// Whether what a path names is of a crate for SQL, or of a part of one:
/// `sqlx_postgres`, `deadpool_sqlite`.
fn is_sql_crate(path: &str) -> bool {
    let first = path.split("::").next().unwrap_or(path);
    let is = |name: &&str| {
        first
            .strip_prefix(*name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
    };
    SQL_CRATES.iter().chain(POOL_CRATES).any(is)
}

/// Whether a path, as the `use` declarations spell it out, is of a crate that is
/// none of these. Of a name alone, or of a type, it is not known.
fn is_of_another_crate(path: &str) -> bool {
    let Some((first, _)) = path.split_once("::") else {
        return false;
    };
    first.starts_with(|c: char| c.is_lowercase()) && !AROUND_CRATES.contains(&first) && !is_sql_crate(path)
}

/// Functions and methods of these crates that take a statement.
fn runs_sql(name: &str) -> bool {
    matches!(
        name,
        "query"
            | "query_as"
            | "query_scalar"
            | "query_with"
            | "query_as_with"
            | "query_scalar_with"
            | "raw_sql"
            | "sql_query"
            | "execute"
            | "execute_batch"
            | "execute_unprepared"
            | "batch_execute"
            | "simple_query"
            | "query_one"
            | "query_one_raw"
            | "query_all"
            | "query_all_raw"
            | "query_opt"
            | "query_raw"
            | "query_typed"
            | "query_row"
            | "query_row_and_then"
            | "query_map"
            | "query_and_then"
            | "query_drop"
            | "query_first"
            | "query_iter"
            | "exec"
            | "exec_drop"
            | "exec_first"
            | "exec_map"
            | "exec_batch"
            | "exec_iter"
            | "prepare"
            | "prepare_cached"
            | "prepare_typed"
            | "prepare_with"
            | "fetch"
            | "fetch_all"
            | "fetch_one"
            | "fetch_optional"
            | "copy_in"
            | "copy_out"
            | "from_string"
            | "from_sql_and_values"
    )
}

/// Words of the name of a function that runs a statement, and words that can
/// stand beside them without saying anything else.
const RUNNING: &[&str] = &["batch", "exec", "execute", "fetch", "prepare", "query", "run"];
const BESIDE_RUNNING: &[&str] = &[
    "all",
    "and",
    "args",
    "as",
    "async",
    "blocking",
    "cached",
    "conn",
    "count",
    "db",
    "drop",
    "first",
    "in",
    "iter",
    "list",
    "many",
    "map",
    "named",
    "one",
    "opt",
    "optional",
    "params",
    "pool",
    "raw",
    "retry",
    "returning",
    "row",
    "rows",
    "scalar",
    "script",
    "simple",
    "single",
    "sql",
    "statement",
    "statements",
    "stmt",
    "stream",
    "then",
    "transaction",
    "try",
    "tx",
    "typed",
    "unprepared",
    "value",
    "values",
    "vec",
    "with",
];

/// Whether a function is called like one that runs the statement it is given:
/// `execute_sql`, `query_one`, `run`. Every word of the name must say so, because
/// `query_hash` and `run_parser` do something else with it. `with_query` tells
/// somebody what to expect.
pub(crate) fn is_called_to_run(name: &str) -> bool {
    has_only_words(name, RUNNING, BESIDE_RUNNING) && !name.starts_with("with_")
}

/// What is known of who runs a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// It is given to a function of one of the crates.
    Crate,
    /// It is given to a function that is called like one of these. Whether that
    /// one runs it, and in which database, nobody has seen.
    Named,
    /// Nobody is seen to run it.
    Unseen,
}

/// Macros that write down code, which nothing runs here.
fn makes_code(name: &str) -> bool {
    matches!(name, "quote" | "quote_spanned" | "parse_quote" | "stringify")
}

/// `sqlx::query!` and its brothers. `query_file!` names a file and no SQL.
fn is_query_macro(name: &str) -> bool {
    matches!(
        name.strip_suffix("_unchecked").unwrap_or(name),
        "query" | "query_as" | "query_scalar"
    )
}

/// A string given to one of these is read by a person, not by a database.
fn is_message(name: &str) -> bool {
    matches!(
        name,
        "expect"
            | "context"
            | "with_context"
            | "contains"
            | "starts_with"
            | "ends_with"
            | "replace"
            | "strip_prefix"
            | "split"
            | "find"
            | "eq"
            | "unwrap_or"
            | "wrap_err"
            | "other"
            | "msg"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "ensure"
    )
}

/// Reads the statements about the schema in a SQL text: [`ddl::statements`].
pub(super) type Ddl = fn(&str, i64) -> Vec<ddl::Statement>;

/// Reads every SQL text of the file.
pub(super) fn read(file: &File, statements: Ddl, out: &mut Out) {
    let runs = file.names.mentions(SQL_CRATES);
    let mut sql = Sql {
        file,
        runs,
        grown: HashMap::new(),
        read: HashSet::new(),
    };
    sql.note_growth();
    for chain in &file.chains {
        sql.chain(chain, out);
    }
    sql.macros(out);
    sql.rest(out);
    sql.schema(statements, out);
}

struct Sql<'f, 'a> {
    file: &'f File<'a>,
    /// Whether the file names one of the crates.
    runs: bool,
    /// What is added to a variable after it is made (`sql.push_str(" JOIN x")`),
    /// in order: the place and the string, or a hole for a value and for what
    /// another function adds (`push_order(&mut sql)`).
    grown: HashMap<usize, Vec<(At, Option<At>)>>,
    /// Literals whose tables are given already.
    read: HashSet<At>,
}

impl<'a> Sql<'_, 'a> {
    /// Finds the calls that add to a text held by a variable.
    fn note_growth(&mut self) {
        let file = self.file;
        let tree = &file.tree;
        for chain in &file.chains {
            if tree.kind(chain.base) != "identifier" {
                continue;
            }
            let Some(var) = file.names.vars.find(tree.text(chain.base), chain.base) else {
                continue;
            };
            for step in &chain.steps {
                if let Some(added) = added(file, step) {
                    self.grown.entry(var).or_default().push((step.call, added));
                }
            }
        }
        for at in 0..tree.len() {
            let (name, added) = match tree.kind(at) {
                "compound_assignment_expr" => (tree.child(at, "left"), tree.child(at, "right")),
                "reference_expression" if tree.kind(tree.parent(at)) == "arguments" => {
                    let is_changed = tree.children(at).any(|c| tree.kind(c) == "mutable_specifier");
                    (tree.child(at, "value").filter(|_| is_changed), None)
                }
                _ => continue,
            };
            if let Some(var) = name.and_then(|n| file.names.vars.find(tree.text(n), at)) {
                self.grown.entry(var).or_default().push((at, added));
            }
        }
        for row in self.grown.values_mut() {
            row.sort_by_key(|(at, _)| *at);
        }
    }

    /// The statement at `at`, with what is added to its variable before `at`.
    fn statement(&self, at: At) -> Option<Text> {
        let file = self.file;
        let mut text = file.strings.of(at, For::Sql)?;
        let name = file.tree.strip(at);
        if file.tree.kind(name) == "identifier" {
            if let Some(var) = file.names.vars.find(file.tree.text(name), name) {
                self.grow(var, at, &mut text);
            }
        }
        Some(text)
    }

    fn grow(&self, var: usize, before: At, text: &mut Text) {
        for (place, added) in self.grown.get(&var).into_iter().flatten() {
            if *place < before {
                self.add_part(*place, *added, text);
            }
        }
    }

    /// A string that is added at `place`, or a word for the value that is.
    fn add_part(&self, place: At, added: Option<At>, text: &mut Text) {
        match added.and_then(|a| self.file.strings.of(a, For::Sql)) {
            Some(more) => {
                for piece in more.pieces {
                    text.pieces.push(piece);
                }
                text.lines.extend(more.lines.iter().skip(1));
                text.literals.extend(more.literals);
            }
            // `q.push(table("books"))`: what it makes is asked where it is written.
            None => {
                // Another function adds whole words, and no end of the last one.
                if self.file.tree.kind(place) == "reference_expression" {
                    text.pieces.push(Piece::Text(" ".to_string()));
                }
                let made = added.map(|a| self.file.strings.guess(&one_line(self.file.tree.text(a)), a));
                text.pieces.push(Piece::Hole(made.unwrap_or_default()));
            }
        }
    }

    fn chain(&mut self, chain: &Chain<'a>, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        if let Some(path) = tree.called_path(chain.base) {
            let name = tree.text(path);
            let function = last_segment(name);
            if function == "new" || function == "with_arguments" {
                if self.runs && super::names::strip_type_arguments(name).contains("QueryBuilder") {
                    self.builder(chain, out);
                }
            } else if self.runs && function == "up" && name.starts_with("M::") {
                self.call(chain.base, Run::Crate, out);
            } else {
                self.call(chain.base, self.run_by_path(&squeeze(name), chain.base), out);
            }
        }
        for (i, step) in chain.steps.iter().enumerate() {
            // What the first one is called on is written; the others are called
            // on what the one before gives back.
            let receiver = (i == 0).then_some(chain.base);
            self.call(step.call, self.run_by_method(receiver, step.name, step.call), out);
        }
        if self.runs {
            self.parameter(chain, out);
        }
    }

    /// Who runs a statement that is given to a function of this name.
    fn run_by(&self, function: &str) -> Run {
        match function {
            _ if self.runs && runs_sql(function) => Run::Crate,
            _ if is_called_to_run(function) => Run::Named,
            _ => Run::Unseen,
        }
    }

    /// The same for a function that is called by its path at `at`.
    fn run_by_path(&self, path: &str, at: At) -> Run {
        let (file, run) = (self.file, self.run_by(last_segment(path)));
        // `DbError::query("SELECT ...")` tells what went wrong.
        if run == Run::Unseen || path_before(path).ends_with("Error") {
            return Run::Unseen;
        }
        if let Some(function) = file.names.function_called(file.tree, path, at) {
            return self.run_inside(function);
        }
        let path = file.names.expand(file.tree, path, at);
        match self.is_of_project(&path) || is_of_another_crate(&path) {
            true => Run::Named,
            false => run,
        }
    }

    /// The same for a method, and the value it is called on where that is written.
    fn run_by_method(&self, receiver: Option<At>, name: &str, at: At) -> Run {
        let (file, run) = (self.file, self.run_by(name));
        let Some(receiver) = receiver.filter(|_| run != Run::Unseen) else {
            return run;
        };
        if matches!(file.tree.kind(receiver), "self" | "identifier" | "field_expression") {
            let path = format!("{}.{name}", squeeze(file.tree.text(receiver)));
            if let Some(function) = file.names.function_called(file.tree, &path, at) {
                return self.run_inside(function);
            }
        }
        match self.is_made_elsewhere(receiver) {
            true => Run::Named,
            false => run,
        }
    }

    /// Whether a value is seen to be of a crate that is none of these:
    /// `client: &warehouse::Client`. A type of the project can be another name for
    /// one of theirs.
    fn is_made_elsewhere(&self, value: At) -> bool {
        let path = self.made_by(value);
        path.is_some_and(|path| !self.is_of_project(&path) && is_of_another_crate(&path))
    }

    /// The path of the type a value has, or of the function that makes it:
    /// `warehouse::Client` for `client: &warehouse::Client`. Not for a type with
    /// arguments, which can be around anything: `Arc<Mutex<Connection>>`.
    fn made_by(&self, value: At) -> Option<String> {
        let (tree, names) = (self.file.tree, self.file.names);
        let called = |call: At| Some(self.file.path(tree.called_path(tree.chain(call).base)?));
        if tree.kind(value) == "call_expression" {
            return called(value);
        }
        let written = tree.text(value);
        match names.declared(tree, written, value) {
            Some(of) if matches!(tree.kind(of), "type_identifier" | "scoped_type_identifier") => {
                Some(self.file.path(of))
            }
            Some(_) => None,
            None => called(names.vars.get(names.vars.find(written, value)?).value.value?),
        }
    }

    /// Whether a path, as the `use` declarations spell it out, starts in the project.
    fn is_of_project(&self, path: &str) -> bool {
        let Some((first, _)) = path.split_once("::") else {
            return false;
        };
        matches!(first, "crate" | "self" | "super") || self.file.names.has_module(first)
    }

    /// What a function of this file does with the statement it is given: it hands
    /// it to one of the crates, it runs something, or it runs nothing.
    fn run_inside(&self, function: At) -> Run {
        let tree = self.file.tree;
        let parameters = tree.child(function, "parameters");
        let parameters = parameters.map_or(Vec::new(), |list| tree.children(list).collect());
        let is_given = |argument: &At| {
            let name = tree.text(tree.strip(*argument));
            let names = parameters.iter().filter_map(|p| tree.child(*p, "pattern"));
            names.into_iter().any(|p| tree.text(p) == name)
        };
        let mut found = Run::Unseen;
        for at in function..tree.get(function).end {
            let name = match tree.kind(at) {
                "call_expression" => tree.callee(at),
                // `sqlx::query!(...)`
                "macro_invocation" => tree.child(at, "macro"),
                _ => None,
            };
            let Some(callee) = name else { continue };
            let name = tree.child(callee, "field").unwrap_or(callee);
            let is_elsewhere = || {
                let value = tree.child(callee, "value").map(|v| tree.strip(v));
                value.is_some_and(|v| self.is_made_elsewhere(v))
            };
            match self.run_by(last_segment(tree.text(name))) {
                Run::Crate if tree.arguments(at).first().is_some_and(is_given) && !is_elsewhere() => return Run::Crate,
                Run::Unseen => {}
                _ => found = Run::Named,
            }
        }
        found
    }

    /// The statement among the first arguments of a call.
    fn call(&mut self, call: At, run: Run, out: &mut Out) {
        if run == Run::Unseen {
            return;
        }
        for argument in self.file.tree.arguments(call).into_iter().take(3) {
            if let Some(text) = self.statement(argument) {
                self.tables(&text, argument, run, out);
            }
        }
    }

    /// `QueryBuilder::new("SELECT ...")` with what is pushed to it.
    fn builder(&mut self, chain: &Chain<'a>, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        let Some(first) = tree.arguments(chain.base).first().copied() else {
            return;
        };
        let mut parts = vec![(first, Some(first))];
        parts.extend(
            chain
                .steps
                .iter()
                .filter_map(|s| added(file, s).map(|added| (s.call, added))),
        );
        // The variable the builder is kept in.
        let top = chain.steps.last().map_or(chain.base, |s| s.call);
        let holder = tree.parent(top);
        if tree.kind(holder) == "let_declaration" {
            let pattern = tree.child(holder, "pattern");
            let var = pattern.and_then(|p| file.names.vars.find(tree.text(p), tree.get(holder).end));
            parts.extend(var.and_then(|v| self.grown.get(&v)).into_iter().flatten().copied());
        }
        let mut whole = Text::default();
        for (place, part) in &parts {
            self.add_part(*place, *part, &mut whole);
        }
        if !facts::sql_refs(&whole.pieces).is_empty() {
            self.tables(&whole, first, Run::Crate, out);
            return;
        }
        // Parts of a statement whose start, or another part, is made elsewhere.
        let defined = defined(&whole);
        for (place, part) in parts {
            if let Some(text) = part.and_then(|p| file.strings.of(p, For::Sql)) {
                self.tables(&fragment(text, &defined), place, Run::Unseen, out);
            }
        }
    }

    /// What a function pushes to a builder it is given is a part of a statement:
    /// the tables it names are read, unless the part before defines the name.
    fn parameter(&mut self, chain: &Chain<'a>, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        if tree.kind(chain.base) != "identifier" {
            return;
        }
        let var = file.names.vars.find(tree.text(chain.base), chain.base);
        let Some(var) = var.map(|v| &file.names.vars.get(v).value) else {
            return;
        };
        let is_builder =
            var.kind == VarKind::Parameter && var.declared.is_some_and(|d| tree.text(d).contains("QueryBuilder"));
        if !is_builder {
            return;
        }
        for step in &chain.steps {
            let Some(text) = added(file, step).flatten().and_then(|a| file.strings.of(a, For::Sql)) else {
                continue;
            };
            self.tables(&fragment(text, &[]), step.call, Run::Unseen, out);
        }
    }

    fn macros(&mut self, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        let run = if self.runs { Run::Crate } else { Run::Named };
        for at in 0..tree.len() {
            if tree.kind(at) == "token_tree" {
                self.call_in_macro(at, out);
            }
            if tree.kind(at) != "macro_invocation" {
                continue;
            }
            let Some(name) = tree.child(at, "macro") else { continue };
            if !is_query_macro(last_segment(tree.text(name))) {
                continue;
            }
            let Some(tokens) = tree.children(at).find(|c| tree.kind(*c) == "token_tree") else {
                continue;
            };
            // `query!("SELECT " + "1")`; `query_as!(Order, "SELECT ...")`.
            let groups = tree.groups(tokens);
            let Some(group) = groups.iter().find(|g| file.strings.is_literal(g[0])) else {
                continue;
            };
            let mut text = Text::default();
            for part in group.iter().filter(|p| file.strings.is_literal(**p)) {
                self.add_part(*part, Some(*part), &mut text);
            }
            let lines = (tree.get(group[0]).lines.0, tree.get(group[group.len() - 1]).lines.1);
            self.give(&text, at, lines, run, out);
        }
    }

    /// `println!("{}", db.query_one("SELECT ..."))`: the arguments of a macro are
    /// loose signs, where a name in front of a `(` is a function that is called.
    fn call_in_macro(&mut self, list: At, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        let holder = tree.parent(list);
        if tree.kind(holder) != "token_tree" || tree.kind(list - 1) != "identifier" {
            return;
        }
        let name = list - 1;
        if self.run_by(tree.text(name)) == Run::Unseen || !tree.text(list).starts_with('(') {
            return;
        }
        let mut around = holder;
        while tree.kind(around) == "token_tree" {
            around = tree.parent(around);
        }
        let called = tree.child(around, "macro").map_or("", |m| last_segment(tree.text(m)));
        if tree.kind(around) != "macro_invocation" || makes_code(called) {
            return;
        }
        // The path or the value in front: `crate::db::`, `self.db.`.
        let mut first = name;
        while first >= holder + 4 && matches!(tree.kind(first - 1), "::" | ".") {
            first -= 2;
        }
        let run = match tree.kind(name - 1) {
            "::" => self.run_by_path(&squeeze(tree.span(first, name)), name),
            "." => self.run_by_method((first == name - 2).then_some(first), tree.text(name), name),
            _ => self.run_by_path(tree.text(name), name),
        };
        if run == Run::Unseen {
            return;
        }
        for argument in tree.groups(list).iter().take(3) {
            self.tables(&file.strings.of_tokens(argument), argument[0], run, out);
        }
    }

    /// A fact for each table of a statement written or named at `at`.
    fn tables(&mut self, text: &Text, at: At, run: Run, out: &mut Out) {
        let file = self.file;
        let lines = file.tree.get(at).lines;
        self.give(text, at, lines, run, out);
    }

    fn give(&mut self, text: &Text, at: At, lines: (i64, i64), run: Run, out: &mut Out) {
        let file = self.file;
        let pieces = self.with_schemas(&text.pieces, at);
        // `index.query("select a book")`: English and SQL are told apart by what
        // the files describe, where nobody is seen to run it.
        let is_plain = run == Run::Named && !facts::is_shouted(&pieces);
        for found in facts::sql_refs(&pieces) {
            self.read.extend(&text.literals);
            let kind = if found.write { fact::DB_WRITE } else { fact::DB_READ };
            let Some(hole) = found.hole else {
                let detail = if is_plain { described::COUNTS } else { "" };
                let literal = run == Run::Crate && found.known;
                // What SQLite answers to a `PRAGMA`, as a table.
                if found.write || !found.table.starts_with("pragma_") {
                    out.fact(file, lines, kind, &found.table, detail, literal);
                }
                continue;
            };
            let Some(Piece::Hole(expression)) = text.pieces.get(hole) else {
                continue;
            };
            let (words, is_held) = file.strings.table_words(expression, at);
            let schema = schema_before(&pieces[..hole]);
            // A constant at that place, in a file that works with a database, is
            // the name of a table also when no file describes one.
            let detail = if is_held && self.runs { "" } else { described::COUNTS };
            for table in words.iter().filter_map(|w| facts::table_name(w)) {
                let table = match &schema {
                    Some(schema) if !table.contains('.') => format!("{schema}.{table}"),
                    _ => table,
                };
                out.fact(file, lines, kind, &table, detail, false);
            }
        }
    }

    /// The pieces with the schema in front of a table where the file says what it
    /// is (`{AUTH}.users`), each at its old place. One that it does not say stays
    /// a hole, and the table can then be one of any schema.
    fn with_schemas(&self, pieces: &[Piece], at: At) -> Vec<Piece> {
        let written = pieces.iter().enumerate().map(|(i, piece)| {
            let schema = match piece {
                Piece::Hole(expression) if facts::is_in_front(pieces, i) => self.file.strings.schema(expression, at),
                _ => None,
            };
            schema.map_or_else(|| piece.clone(), Piece::Text)
        });
        written.collect()
    }

    /// SQL that no call here is seen to run: constants, which other files may
    /// use, and, in a file that names one of the crates, what a function of the
    /// project is given.
    fn rest(&mut self, out: &mut Out) {
        let file = self.file;
        for (root, place) in &file.roots {
            let constant = *place == Place::Constant;
            if !(self.runs || constant) || *place == Place::Message {
                continue;
            }
            let Some(text) = file.strings.of(*root, For::Sql) else {
                continue;
            };
            if text.literals.iter().all(|l| self.read.contains(l)) {
                continue;
            }
            let run = if self.runs && constant { Run::Crate } else { Run::Unseen };
            self.tables(&text, *root, run, out);
        }
    }

    /// The statements about the schema, where they are written.
    fn schema(&mut self, statements: Ddl, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        let runs = self.runs;
        // What the file gives a crate of a graph database to run.
        let graph = file.names.mentions(super::graph::GRAPH_CRATES);
        let given = if graph { super::graph::given(file) } else { Vec::new() };
        let mut found = Vec::new();
        for (root, place) in &file.roots {
            let constant = *place == Place::Constant;
            let is_given = given.binary_search(root).is_ok();
            // Given to a function of the project: read, and never certain.
            let is_run = || called_with(file, *root).is_some_and(is_called_to_run);
            if *place == Place::Message || !(runs || constant || is_given || is_run()) || goes_back(file, *root) {
                continue;
            }
            let Some(text) = file.strings.of(*root, For::Key) else {
                continue;
            };
            let marked = text.marked();
            if !may_be_ddl(&marked) {
                continue;
            }
            // `CREATE NODE TABLE` of Kuzu, in a file that names a crate of it.
            let cypher = match graph {
                true => super::graph::statements(&marked),
                false => Vec::new(),
            };
            // Cypher is certain where the crate is given it, or a constant holds
            // it for one, as SQL is in a file that runs SQL.
            let sure = if cypher.is_empty() { runs } else { constant || is_given };
            let certain = sure && !tree.get(*root).conditional;
            let statements: Vec<ddl::Statement> = match cypher.is_empty() {
                true => statements(&marked, 0)
                    .into_iter()
                    .filter(|s| runs || !matches!(s.op, SchemaOp::Unread { .. }))
                    .collect(),
                false => cypher,
            };
            found.push((*root, constant, certain, text, statements));
        }
        // A file that only ever creates holds the schema as it is; one that also
        // changes tables holds the steps that lead there.
        let changes = found.iter().flat_map(|f| &f.4).any(|s| is_change(&s.op));
        for (root, constant, certain, text, statements) in found {
            let source = if constant && !changes && !is_step(file, root) {
                SchemaSource::Snapshot
            } else {
                SchemaSource::Migration
            };
            for statement in statements {
                let lines = (text.line(statement.lines.0), text.line(statement.lines.1));
                let mut op = statement.op;
                let guessed = unmark(&mut op, &text);
                let always_runs = !takes_away(&op) || is_step(file, root) || is_in_migration(file, root);
                out.sites.push(Site {
                    at: root,
                    lines,
                    source,
                    certain: certain && statement.certain && !guessed && always_runs,
                    op,
                });
            }
        }
    }
}

/// The schema that is written at the end of a text, in front of the name of a
/// table that is not: `SELECT id FROM "auth".`
fn schema_before(pieces: &[Piece]) -> Option<String> {
    let mut before = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => before.push_str(text),
            // Nothing of what is in front of it is of one name with the table.
            Piece::Hole(_) => before = " ".to_string(),
        }
    }
    let before = before.trim_end_matches(['"', '`', '[']).strip_suffix('.')?;
    let is_between = |c: char| c.is_whitespace() || matches!(c, '(' | ',');
    facts::table_name(before.rsplit(is_between).next()?)
}

/// A part of a statement as a statement, so that the tables it names are read.
/// `defined` are names that other parts give to their `WITH`.
fn fragment(text: Text, defined: &[String]) -> Text {
    if defined.is_empty() && !facts::sql_refs(&text.pieces).is_empty() {
        return text;
    }
    let names: Vec<String> = defined.iter().map(|name| format!("{name} AS (SELECT 0)")).collect();
    let with = if names.is_empty() {
        String::new()
    } else {
        format!("WITH {} ", names.join(", "))
    };
    let mut whole = Text {
        literals: text.literals,
        ..Text::default()
    };
    whole
        .pieces
        .push(Piece::Text(format!("{with}SELECT 0 FROM (SELECT 0) x WHERE 0 ")));
    whole.pieces.extend(text.pieces);
    whole
}

/// The names a text defines: `page AS MATERIALIZED (SELECT`.
fn defined(text: &Text) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    for piece in &text.pieces {
        let Piece::Text(text) = piece else {
            words.push("");
            continue;
        };
        let mut rest = text.as_str();
        while let Some(start) = rest.find(|c: char| c == '(' || c == '_' || c.is_alphanumeric()) {
            rest = &rest[start..];
            let end = rest
                .find(|c: char| c != '_' && !c.is_alphanumeric())
                .unwrap_or(rest.len())
                .max(1);
            words.push(&rest[..end]);
            rest = &rest[end..];
        }
    }
    for (i, word) in words.iter().enumerate() {
        if !word.eq_ignore_ascii_case("as") || i == 0 {
            continue;
        }
        let after = words[i + 1..]
            .iter()
            .take(3)
            .find(|w| !w.eq_ignore_ascii_case("not") && !w.eq_ignore_ascii_case("materialized"));
        if after == Some(&"(") && !names.iter().any(|n| n == words[i - 1]) {
            names.push(words[i - 1].to_string());
        }
    }
    names
}

/// What a call adds to a text: `Some(None)` is a value.
fn added(file: &File, step: &Step) -> Option<Option<At>> {
    match step.name {
        "push" | "push_str" => Some(file.tree.arguments(step.call).first().copied()),
        "push_bind" | "push_values" | "push_tuples" => Some(None),
        _ => None,
    }
}

/// Cheap test that keeps ordinary strings away from the reader of DDL.
fn may_be_ddl(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["create", "alter", "drop", "rename", "comment"]
        .iter()
        .any(|word| lower.contains(word))
}

fn is_change(op: &SchemaOp) -> bool {
    !matches!(
        op,
        SchemaOp::CreateTable(_)
            | SchemaOp::CreateEnum { .. }
            | SchemaOp::AddKey { .. }
            | SchemaOp::Comment { .. }
            | SchemaOp::Unread { .. }
    )
}

/// Whether a constant is called a step of a migration, or is in a list of them.
fn is_step(file: &File, root: At) -> bool {
    let mut at = root;
    for _ in 0..8 {
        if matches!(file.tree.kind(at), "const_item" | "static_item") {
            let name = file.tree.child(at, "name").map_or("", |n| file.tree.text(n));
            return name.contains("MIGRATION") || name.ends_with("_UP");
        }
        if file.tree.kind(at) == "array_expression" {
            return true;
        }
        at = file.tree.parent(at);
    }
    false
}

/// Whether the file or the function around a statement is a migration: refinery and
/// SeaORM keep them in a folder `migration`, with a function `up`.
fn is_in_migration(file: &File, root: At) -> bool {
    let tree = &file.tree;
    let function = tree.get(root).function;
    let name = || tree.child(function, "name").map_or("", |n| tree.text(n));
    let says = |text: &str| text.to_ascii_lowercase().contains("migrat");
    says(file.src.path) || (function != NONE && (says(name()) || name() == "up"))
}

/// Whether the statement undoes a step: it is in a function `down`, or the
/// argument of `.down(...)`.
fn goes_back(file: &File, root: At) -> bool {
    let tree = &file.tree;
    let function = tree.get(root).function;
    let in_down = function != NONE && tree.child(function, "name").is_some_and(|n| tree.text(n) == "down");
    in_down || called_with(file, root) == Some("down")
}

/// The name of the function or macro a string is an argument of.
pub(super) fn called_with<'a>(file: &File<'a>, root: At) -> Option<&'a str> {
    let tree = &file.tree;
    let mut list = tree.parent(root);
    if tree.kind(list) == "reference_expression" {
        list = tree.parent(list);
    }
    let call = tree.parent(list);
    match (tree.kind(list), tree.kind(call)) {
        ("arguments", "call_expression") => {
            let callee = tree.callee(call)?;
            let name = tree.child(callee, "field").map_or(tree.text(callee), |f| tree.text(f));
            Some(last_segment(name))
        }
        _ => None,
    }
}

/// Where a string stands that is not given to a function that runs SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Constant,
    Code,
    /// The text of an error or of a comparison.
    Message,
}

/// The outermost strings of the file: a literal, or the sum, `concat!` or
/// `format!` it is a part of.
pub(super) fn roots(tree: &super::tree::Tree) -> Vec<(At, Place)> {
    let mut roots: Vec<(At, Place)> = Vec::new();
    let mut inside: At = 0;
    let mut constant: At = 0;
    // Up to here every sum starts with the same operand, which is no string.
    let mut no_string: At = 0;
    for at in 0..tree.len() {
        let kind = tree.kind(at);
        if matches!(kind, "const_item" | "static_item") {
            constant = tree.get(at).end;
        }
        if at < inside {
            continue;
        }
        let whole = match kind {
            "string_literal" | "raw_string_literal" => true,
            "attribute_item" | "inner_attribute_item" => {
                inside = tree.get(at).end;
                false
            }
            "macro_invocation" => {
                let name = tree.child(at, "macro").map_or("", |m| last_segment(tree.text(m)));
                if matches!(name, "vec" | "matches") {
                    false
                } else {
                    // The strings of any other macro are its own.
                    inside = tree.get(at).end;
                    matches!(
                        name,
                        "format" | "concat" | "indoc" | "formatdoc" | "concatcp" | "formatcp"
                    )
                }
            }
            "binary_expression" => true,
            _ => false,
        };
        if !whole {
            continue;
        }
        let place = if at < constant { Place::Constant } else { Place::Code };
        if kind == "binary_expression" {
            if at < no_string {
                continue;
            }
            let first = first_operand(tree, at);
            if !matches!(tree.kind(first), "string_literal" | "raw_string_literal") {
                no_string = first;
                continue;
            }
        }
        inside = tree.get(at).end;
        roots.push((at, place));
    }
    roots
}

/// The first operand of a sum, looking through `"a".to_string() + ...`.
fn first_operand(tree: &super::tree::Tree, sum: At) -> At {
    let end = tree.get(sum).end;
    (sum + 1..end)
        .find(|at| {
            !matches!(
                tree.kind(*at),
                "binary_expression"
                    | "call_expression"
                    | "field_expression"
                    | "reference_expression"
                    | "parenthesized_expression"
            )
        })
        .unwrap_or(sum)
}

/// Marks the strings that are messages. Needs the calls around them.
pub(super) fn note_messages(file: &mut File) {
    let messages: Vec<bool> = file
        .roots
        .iter()
        .map(|(root, _)| called_with(file, *root).is_some_and(is_message))
        .collect();
    for (root, message) in file.roots.iter_mut().zip(messages) {
        if message {
            root.1 = Place::Message;
        }
    }
}

/// Puts `${...}` for the unknown parts into every name of a statement, and
/// moves its lines to those of the file. True when a part was unknown.
fn unmark(op: &mut SchemaOp, text: &Text) -> bool {
    let mut guessed = text.has_hole();
    let mut fix = |s: &mut String| {
        if let Some(name) = text.unmark(s) {
            *s = name;
            guessed = true;
        }
    };
    let column = |c: &mut argus_core::schema::ColumnDef, fix: &mut dyn FnMut(&mut String)| {
        fix(&mut c.name);
        fix(&mut c.data_type);
        fix(&mut c.comment);
        if let Some(default) = &mut c.default {
            fix(default);
        }
    };
    let key = |k: &mut argus_core::schema::Key, fix: &mut dyn FnMut(&mut String)| {
        fix(&mut k.name);
        fix(&mut k.condition);
        k.columns.iter_mut().for_each(&mut *fix);
        if let Some(to) = &mut k.to {
            fix(&mut to.table);
            to.columns.iter_mut().for_each(&mut *fix);
        }
    };
    ddl::for_each_line(op, |line| *line = text.line(*line));
    match op {
        SchemaOp::CreateTable(table) => {
            fix(&mut table.name);
            fix(&mut table.comment);
            table.columns.iter_mut().for_each(|c| column(c, &mut fix));
            table.keys.iter_mut().for_each(|k| key(k, &mut fix));
        }
        SchemaOp::Mixin { columns, keys, .. } | SchemaOp::OfType { columns, keys, .. } => {
            columns.iter_mut().for_each(|c| column(c, &mut fix));
            keys.iter_mut().for_each(|k| key(k, &mut fix));
        }
        SchemaOp::AddColumn { table, column: added } => {
            fix(table);
            column(added, &mut fix);
        }
        SchemaOp::AddKey { table, key: added } => {
            fix(table);
            key(added, &mut fix);
        }
        SchemaOp::DropTable { table } | SchemaOp::Unread { table, .. } => fix(table),
        SchemaOp::CreateExtension { name, schema } => {
            fix(name);
            fix(schema);
        }
        SchemaOp::DropExtension { name } => fix(name),
        SchemaOp::View { name, reads } => {
            fix(name);
            reads.iter_mut().for_each(&mut fix);
        }
        SchemaOp::RenameTable { table, to } => {
            fix(table);
            fix(to);
        }
        SchemaOp::DropColumn { table, column } => {
            fix(table);
            fix(column);
        }
        SchemaOp::RenameColumn { table, column, to } => {
            fix(table);
            fix(column);
            fix(to);
        }
        SchemaOp::ChangeColumn {
            table,
            column,
            data_type,
            default,
            ..
        } => {
            fix(table);
            fix(column);
            data_type.iter_mut().for_each(&mut fix);
            default.iter_mut().for_each(&mut fix);
        }
        SchemaOp::DropKey { table, name } => {
            fix(table);
            fix(name);
        }
        SchemaOp::CreateEnum { name, values } => {
            fix(name);
            values.iter_mut().for_each(&mut fix);
        }
        SchemaOp::AddEnumValue { name, value } => {
            fix(name);
            fix(value);
        }
        SchemaOp::DropEnum { name } => fix(name),
        SchemaOp::Comment { table, column, text } => {
            fix(table);
            fix(column);
            fix(text);
        }
    }
    guessed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_gets_the_holes_and_lines_of_the_file_back() {
        let text = Text {
            pieces: vec![
                Piece::Text("CREATE TABLE ".into()),
                Piece::Hole("self.table".into()),
                Piece::Text(" (\n id INT\n)".into()),
            ],
            lines: vec![10, 12, 13],
            ..Text::default()
        };
        assert_eq!(text.marked(), "CREATE TABLE argus_hole_1__ (\n id INT\n)");
        let mut op = SchemaOp::CreateTable(argus_core::schema::TableDef {
            name: "argus_hole_1__".into(),
            columns: vec![argus_core::schema::ColumnDef {
                name: "id".into(),
                line: 1,
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(unmark(&mut op, &text));
        let SchemaOp::CreateTable(table) = op else {
            unreachable!()
        };
        assert_eq!((table.name.as_str(), table.columns[0].line), ("${self.table}", 12));
    }
}
