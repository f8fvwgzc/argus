//! SQL in strings: what sqlx, rusqlite, tokio-postgres and their like are given
//! to run, and the SQL a file keeps in constants.

use super::names::VarKind;
use super::text::{For, Text};
use super::tree::{last_segment, At, Chain, Step, NONE};
use super::{File, Out, Site};
use crate::ddl;
use crate::facts::{self, Piece};
use crate::sites::takes_away;
use argus_core::fact;
use argus_core::schema::{SchemaOp, SchemaSource};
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
        grown: HashMap::new(),
        read: HashSet::new(),
    };
    if runs {
        sql.note_growth();
        for chain in &file.chains {
            sql.chain(chain, out);
        }
        sql.macros(out);
    }
    sql.rest(runs, out);
    sql.schema(runs, statements, out);
}

struct Sql<'f, 'a> {
    file: &'f File<'a>,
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
            None => {
                // Another function adds whole words, and no end of the last one.
                if self.file.tree.kind(place) == "reference_expression" {
                    text.pieces.push(Piece::Text(" ".to_string()));
                }
                text.pieces.push(Piece::Hole(String::new()));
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
                if super::names::strip_type_arguments(name).contains("QueryBuilder") {
                    self.builder(chain, out);
                }
            } else if runs_sql(function) || (function == "up" && name.starts_with("M::")) {
                self.call(chain.base, out);
            }
        }
        for step in chain.steps.iter().filter(|s| runs_sql(s.name)) {
            self.call(step.call, out);
        }
        self.parameter(chain, out);
    }

    /// The statement among the first arguments of a call.
    fn call(&mut self, call: At, out: &mut Out) {
        for argument in self.file.tree.arguments(call).into_iter().take(3) {
            if let Some(text) = self.statement(argument) {
                self.tables(&text, argument, true, out);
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
            self.tables(&whole, first, true, out);
            return;
        }
        // Parts of a statement whose start, or another part, is made elsewhere.
        let defined = defined(&whole);
        for (place, part) in parts {
            if let Some(text) = part.and_then(|p| file.strings.of(p, For::Sql)) {
                self.tables(&fragment(text, &defined), place, false, out);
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
            self.tables(&fragment(text, &[]), step.call, false, out);
        }
    }

    fn macros(&mut self, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        for at in 0..tree.len() {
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
            self.give(&text, at, lines, true, out);
        }
    }

    /// A fact for each table of a statement written or named at `at`.
    fn tables(&mut self, text: &Text, at: At, sure: bool, out: &mut Out) {
        let file = self.file;
        let lines = file.tree.get(at).lines;
        self.give(text, at, lines, sure, out);
    }

    fn give(&mut self, text: &Text, at: At, lines: (i64, i64), sure: bool, out: &mut Out) {
        let file = self.file;
        for found in facts::sql_refs(&text.pieces) {
            self.read.extend(&text.literals);
            let (table, literal) = match found.hole {
                None => (found.table, sure && found.known),
                // The name is held by a constant of this file, or is not known.
                Some(hole) => {
                    let Some(Piece::Hole(expression)) = text.pieces.get(hole) else {
                        continue;
                    };
                    let word = file.strings.word(expression, at);
                    let Some(table) = word.and_then(|w| facts::table_name(&w)) else {
                        continue;
                    };
                    (table, false)
                }
            };
            // What SQLite answers to a `PRAGMA`, as a table.
            if !found.write && table.starts_with("pragma_") {
                continue;
            }
            let kind = if found.write { fact::DB_WRITE } else { fact::DB_READ };
            out.fact(file, lines, kind, &table, "", literal);
        }
    }

    /// SQL that no call here is seen to run: constants, which other files may
    /// use, and, in a file that names one of the crates, what a function of the
    /// project is given.
    fn rest(&mut self, runs: bool, out: &mut Out) {
        let file = self.file;
        for (root, place) in &file.roots {
            let constant = *place == Place::Constant;
            if !(runs || constant) || *place == Place::Message {
                continue;
            }
            let Some(text) = file.strings.of(*root, For::Sql) else {
                continue;
            };
            if text.literals.iter().all(|l| self.read.contains(l)) {
                continue;
            }
            self.tables(&text, *root, runs && constant, out);
        }
    }

    /// The statements about the schema, where they are written.
    fn schema(&mut self, runs: bool, statements: Ddl, out: &mut Out) {
        let file = self.file;
        let tree = &file.tree;
        let mut found = Vec::new();
        for (root, place) in &file.roots {
            let constant = *place == Place::Constant;
            if !(runs || constant) || *place == Place::Message || goes_back(file, *root) {
                continue;
            }
            let Some(text) = file.strings.of(*root, For::Key) else {
                continue;
            };
            let marked = text.marked();
            if !may_be_ddl(&marked) {
                continue;
            }
            let certain = runs && !tree.get(*root).conditional;
            let statements: Vec<ddl::Statement> = statements(&marked, 0)
                .into_iter()
                .filter(|s| runs || !matches!(s.op, SchemaOp::Unread { .. }))
                .collect();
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
    let list = tree.parent(root);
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
