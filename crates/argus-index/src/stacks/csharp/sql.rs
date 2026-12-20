//! SQL text, where it runs (`connection.QueryAsync<Order>(Sql)`, `new
//! SqlCommand(sql, connection)`) and where it is only written.

use super::strings::{name_and_class, Text};
use super::syntax::{Args, Chain, Type};
use super::walk::Reader;
use crate::ddl;
use crate::facts::{fact_site, sql_refs, table_name};
use argus_core::schema::SchemaSource;
use argus_core::{fact, FactSite};
use std::rc::Rc;
use tree_sitter::Node;

/// Calls that run the text they are given: Dapper, ADO.NET and Entity
/// Framework. Each also has a form that ends in `Async`.
const RUNS: &[&str] = &[
    "Query",
    "QueryFirst",
    "QueryFirstOrDefault",
    "QuerySingle",
    "QuerySingleOrDefault",
    "QueryMultiple",
    "QueryUnbuffered",
    "Execute",
    "ExecuteDataset",
    "ExecuteNonQuery",
    "ExecuteReader",
    "ExecuteScalar",
    "ExecuteSql",
    "ExecuteSqlCommand",
    "ExecuteSqlInterpolated",
    "ExecuteSqlRaw",
    "FromSql",
    "FromSqlInterpolated",
    "FromSqlRaw",
    "SqlQuery",
    "SqlQueryRaw",
    "CreateCommand",
];

/// The most tables of a constant that count in every place that runs it.
const MOST_TABLES: usize = 200;

/// A table in a SQL text: its name, whether it is written, and whether it is
/// certain when the text runs.
pub(super) type TableUse = (String, bool, bool);

/// The facts of a text that was not seen to run, by their place in
/// `Found::facts`: the ones that are certain once it is.
#[derive(Default)]
pub(super) struct Idle {
    certain: Vec<usize>,
    any: bool,
}

impl<'a> Reader<'_, 'a> {
    /// SQL in the arguments of a call that runs it. True when a table was found.
    pub(super) fn sql_chain(&mut self, chain: &Chain<'a>) -> bool {
        let mut found = false;
        for link in &chain.links {
            let name = link.name.strip_suffix("Async").unwrap_or(link.name);
            let Some(args) = link.args.as_ref().filter(|_| RUNS.contains(&name)) else {
                continue;
            };
            found |= self.run_args(args, link.node);
        }
        found
    }

    fn run_args(&mut self, args: &Args<'a>, at: Node<'a>) -> bool {
        let mut found = false;
        for (_, value) in &args.0 {
            found |= self.run_sql(*value, at);
        }
        found
    }

    /// `new NpgsqlCommand(sql, connection)`, `new CommandDefinition(sql)`.
    pub(super) fn command_created(&mut self, node: Node<'a>) {
        let Some(ty) = node.child_by_field_name("type") else {
            return;
        };
        let name = Type::of(self.src, ty).name;
        let runs = name.ends_with("Command") || name.ends_with("DataAdapter") || name == "CommandDefinition";
        if let Some(args) = node.child_by_field_name("arguments").filter(|_| runs) {
            let args = Args::of(self.src, args);
            self.run_args(&args, node);
        }
    }

    /// Facts of the text in `value`, which is run by the symbol around. A text
    /// behind a name counts where it is run, at `at`.
    pub(super) fn run_sql(&mut self, value: Node<'a>, at: Node<'a>) -> bool {
        let Some((class, name)) = name_and_class(self.src, value) else {
            if !matches!(
                value.kind(),
                "string_literal"
                    | "verbatim_string_literal"
                    | "raw_string_literal"
                    | "interpolated_string_expression"
                    | "binary_expression"
                    | "parenthesized_expression"
            ) {
                return false;
            }
            let text = self.fixed_text_of(value);
            self.seen.extend(text.nodes.iter().copied());
            self.ddl_in(&text, value);
            let tables = self.tables_in(&text);
            self.table_facts(&tables, value, true);
            return !tables.is_empty();
        };
        let Some((text_node, _)) = self.value_of_name(class, name) else {
            return false;
        };
        // A variable of this method: its text gave the facts where it is written.
        if let Some(idle) = self.sql_facts.get_mut(&text_node.id()) {
            for i in std::mem::take(&mut idle.certain) {
                self.found.facts[i].literal = true;
            }
            return idle.any;
        }
        let known = self.constant_tables.get(&text_node.id()).cloned();
        let tables = known.or_else(|| {
            let text = self.constant_text(value, 0)?;
            let mut tables = self.tables_in(&text);
            tables.truncate(MOST_TABLES);
            Some(Rc::new(tables))
        });
        let Some(tables) = tables else { return false };
        self.constant_tables.insert(text_node.id(), Rc::clone(&tables));
        self.run.insert(text_node.id());
        self.table_facts(&tables, at, true);
        !tables.is_empty()
    }

    /// Adds one fact for each table.
    fn table_facts(&mut self, tables: &[TableUse], at: Node<'a>, runs: bool) {
        let facts: Vec<FactSite> = tables.iter().map(|t| self.table_fact(t, at, runs)).collect();
        self.found.facts.extend(facts);
    }

    fn table_fact(&self, (table, write, certain): &TableUse, at: Node<'a>, runs: bool) -> FactSite {
        let kind = if *write { fact::DB_WRITE } else { fact::DB_READ };
        let (owner, lines) = (self.frame().symbol, self.src.lines(at));
        fact_site(self.src.path, owner, kind, table, "", lines, runs && *certain)
    }

    /// A text nobody runs in this expression. Its tables are not certain: it may
    /// be run somewhere else, or be no more than a text.
    pub(super) fn idle_text(&mut self, node: Node<'a>) {
        let text = self.fixed_text_of(node);
        self.seen.extend(text.nodes.iter().copied());
        if !text.is_text {
            return;
        }
        self.ddl_in(&text, node);
        let tables = self.tables_in(&text);
        if tables.is_empty() {
            return;
        }
        if self.frame().in_class {
            // A field: it counts where it is run, if this file does it.
            let facts = tables.iter().map(|t| self.table_fact(t, node, false)).collect();
            self.idle_sql.push((node.id(), facts));
            return;
        }
        let first = self.found.facts.len();
        let certain = tables.iter().enumerate().filter(|(_, t)| t.2).map(|(i, _)| first + i);
        let idle = Idle {
            certain: certain.collect(),
            any: true,
        };
        self.sql_facts.insert(node.id(), idle);
        self.table_facts(&tables, node, false);
    }

    pub(super) fn idle_sql_facts(&mut self) {
        for (node, facts) in std::mem::take(&mut self.idle_sql) {
            if !self.run.contains(&node) {
                self.found.facts.extend(facts);
            }
        }
    }

    fn tables_in(&self, text: &Text<'a>) -> Vec<TableUse> {
        let mut found = Vec::new();
        for r in sql_refs(&text.pieces) {
            let (table, certain) = match r.hole {
                None => (r.table, r.known),
                // `FROM {table}`: known when the variable was given a text here.
                Some(i) => {
                    let value = text.hole(i).and_then(|e| self.constant_text(e, 0));
                    let Some(table) = value.and_then(|v| table_name(&v.whole()?)) else {
                        continue;
                    };
                    (table, false)
                }
            };
            found.push((table, r.write, certain));
        }
        found
    }

    /// Statements about the schema in a text of the program: whether and when
    /// they run is not known.
    fn ddl_in(&mut self, text: &Text<'a>, node: Node<'a>) {
        if self.in_migration() {
            return;
        }
        let Some(whole) = text.whole() else { return };
        let lines = self.src.lines(node);
        for statement in ddl::statements(&whole, lines.0 + text.line_offset) {
            let statement = statement.within(lines);
            self.site(statement.lines, SchemaSource::Migration, false, statement.op);
        }
    }

    /// In the `Up` of a migration, whose `Sql(...)` is read as a step of it.
    fn in_migration(&self) -> bool {
        let frame = self.frame();
        let class = frame.class.map(|c| &self.names.classes[c]);
        frame.method == "Up" && class.is_some_and(|c| c.is_migration)
    }
}
