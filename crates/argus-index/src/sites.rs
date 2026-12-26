//! What the schema readers of TypeScript and Python share: the list of sites of
//! one file, and the SQL that stands in a string of the code.

use crate::ddl::{self, Statement};
use crate::facts::Piece;
use crate::stacks::schema_site;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::SymbolRec;

/// What one file says about a schema, in the order it runs.
pub(crate) struct Sites<'a> {
    path: &'a str,
    symbols: &'a [SymbolRec],
    /// Index of the innermost symbol of each line, from line 1. Made with the
    /// first site: most files have none.
    innermost: Vec<usize>,
    /// For each symbol, whether it is a test or stands in one.
    in_test: Vec<bool>,
    /// What the migration calls itself, and the steps before it.
    pub(crate) step: String,
    pub(crate) after: Vec<String>,
    found: Vec<SchemaSite>,
}

impl<'a> Sites<'a> {
    pub(crate) fn new(path: &'a str, symbols: &'a [SymbolRec]) -> Self {
        Sites {
            path,
            symbols,
            innermost: Vec::new(),
            in_test: Vec::new(),
            step: String::new(),
            after: Vec::new(),
            found: Vec::new(),
        }
    }

    /// The innermost symbol that holds a line, and whether that is in a test.
    /// The first symbol is the module.
    fn owner(&mut self, line: i64) -> Option<(&'a SymbolRec, bool)> {
        if self.innermost.is_empty() {
            let last = self.symbols.iter().map(|s| s.end_line).max().unwrap_or(0).max(1);
            self.innermost = vec![0; last as usize];
            self.in_test = self.symbols.iter().map(|s| s.is_test).collect();
            let mut largest_first: Vec<usize> = (1..self.symbols.len()).collect();
            largest_first.sort_by_key(|i| std::cmp::Reverse(self.symbols[*i].end_line - self.symbols[*i].start_line));
            for i in largest_first {
                let symbol = &self.symbols[i];
                let first = (symbol.start_line.max(1) - 1) as usize;
                let end = (symbol.end_line.max(0) as usize).min(self.innermost.len());
                if first < end {
                    let around = self.innermost[first];
                    self.in_test[i] |= self.in_test[around];
                    self.innermost[first..end].fill(i);
                }
            }
        }
        let at = self.innermost.get((line.max(1) - 1) as usize).copied().unwrap_or(0);
        let is_test = self.in_test.get(at).copied().unwrap_or(false);
        self.symbols.get(at).map(|symbol| (symbol, is_test))
    }

    /// Adds what one place says. What a test says is no schema.
    pub(crate) fn add(&mut self, lines: (i64, i64), source: SchemaSource, certain: bool, op: SchemaOp) {
        let Some((owner, false)) = self.owner(lines.0) else {
            return;
        };
        let seq = self.found.len() as i64;
        let mut site = schema_site(self.path, &owner.id, lines, seq, source, certain, op);
        site.step = self.step.clone();
        site.after = self.after.clone();
        self.found.push(site);
    }

    /// Adds the statements of SQL text. Returns how many there were.
    pub(crate) fn add_sql(&mut self, pieces: &[Piece], lines: (i64, i64), certain: bool) -> usize {
        let statements = statements(pieces, lines);
        let count = statements.len();
        for s in statements {
            self.add(s.lines, SchemaSource::Migration, certain && s.certain, s.op);
        }
        count
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    pub(crate) fn finish(self) -> Vec<SchemaSite> {
        self.found
    }
}

/// A key over one or more columns, with nothing but its kind.
pub(crate) fn key(kind: KeyKind, name: &str, columns: Vec<String>) -> Key {
    Key {
        kind,
        name: name.to_string(),
        columns,
        ..Key::default()
    }
}

/// A foreign key.
pub(crate) fn foreign(columns: Vec<String>, to: Reference) -> Key {
    Key {
        kind: KeyKind::Foreign,
        columns,
        to: Some(to),
        ..Key::default()
    }
}

/// The table between the two sides of a many-to-many relation that a library
/// makes by itself. `sides`: the column of each, and what it points at.
pub(crate) fn join_table(name: String, line: i64, sides: Vec<(String, Reference)>) -> TableDef {
    let mut table = TableDef {
        name,
        ..TableDef::default()
    };
    for (column, to) in sides {
        table.columns.push(ColumnDef {
            name: column.clone(),
            nullable: Some(false),
            line,
            ..ColumnDef::default()
        });
        table.keys.push(Key {
            line,
            ..foreign(vec![column], to)
        });
    }
    table
}

/// A statement about `table` that was seen and not understood.
pub(crate) fn unread(table: &str, why: impl Into<String>) -> SchemaOp {
    SchemaOp::Unread {
        table: table.to_string(),
        why: why.into(),
    }
}

/// True for an operation that takes something away or gives it another name.
/// Outside a migration nobody can say when, or whether, it runs.
pub(crate) fn takes_away(op: &SchemaOp) -> bool {
    matches!(
        op,
        SchemaOp::DropTable { .. }
            | SchemaOp::RenameTable { .. }
            | SchemaOp::DropColumn { .. }
            | SchemaOp::RenameColumn { .. }
            | SchemaOp::DropKey { .. }
            | SchemaOp::DropEnum { .. }
    )
}

/// `CASCADE`, `SET_NULL`, `set null` as [`Reference::on_delete`] has them.
pub(crate) fn on_delete(written: &str) -> String {
    written
        .trim()
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// `CustomerOrder` as `customer_order`, the usual rule for a table named after a class.
pub(crate) fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        let after_lower = i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
        let starts_word = i > 0 && chars.get(i + 1).is_some_and(|n| n.is_lowercase()) && chars[i - 1].is_uppercase();
        if c.is_uppercase() && (after_lower || starts_word) {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// A string as an SQL literal.
pub(crate) fn sql_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

// ---------------------------------------------------------------------------
// SQL in strings
// ---------------------------------------------------------------------------

/// Cheap test that keeps ordinary strings away from the SQL reader. Takes the
/// text of a string or of a whole file.
pub(crate) fn may_be_ddl(text: &str) -> bool {
    if text.len() < 10 {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    let verb = ["create", "alter", "drop", "comment", "rename"];
    let object = ["table", "index", "type", "column", "schema", "view", "extension"];
    verb.iter().any(|w| lower.contains(w)) && object.iter().any(|w| lower.contains(w))
}

/// Stands for an interpolated expression in the text the SQL reader sees: a
/// word, so that `{schema}.orders` and `varchar({n})` keep their shape.
const HOLE: &str = "argus_hole_";

/// The schema statements of a string with interpolations. A name that an
/// interpolation is a part of keeps it as `${...}`, and its statement is not
/// certain; an interpolated schema in front of a name is left away. Cypher is
/// no SQL: a string of it gives nothing here ([`cypher_statements`]).
pub(crate) fn statements(pieces: &[Piece], lines: (i64, i64)) -> Vec<Statement> {
    let may_be = pieces.iter().any(|p| matches!(p, Piece::Text(t) if may_be_ddl(t)));
    if !may_be || as_cypher(pieces).is_some() {
        return Vec::new();
    }
    let mut sql = String::new();
    let mut holes: Vec<&str> = Vec::new();
    for p in pieces {
        match p {
            Piece::Text(t) => sql.push_str(t),
            Piece::Hole(expr) => {
                sql.push_str(&format!("{HOLE}{}_", holes.len()));
                holes.push(expr);
            }
        }
    }
    let found = ddl::statements(&sql, lines.0).into_iter();
    found
        .map(|statement| {
            let mut statement = statement.within(lines);
            settle(&mut statement, &holes);
            statement
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Cypher in strings
// ---------------------------------------------------------------------------

/// The text of a string as the reader of Cypher takes it, when it is Cypher
/// ([`crate::cypher::is_cypher`]). An interpolation stands as `{hole}`, as in a
/// format string, so that it is never taken for a label (`f"MATCH (n:{label})"`).
pub(crate) fn as_cypher(pieces: &[Piece]) -> Option<String> {
    let text: String = pieces
        .iter()
        .map(|p| match p {
            Piece::Text(text) => text.as_str(),
            Piece::Hole(_) => "{hole}",
        })
        .collect();
    crate::cypher::is_cypher(&text).then_some(text)
}

/// The statements about the schema in a string of Cypher that code runs: the
/// constraints and indexes of Neo4j and Memgraph (`CREATE CONSTRAINT ... FOR
/// (u:User) REQUIRE u.email IS UNIQUE`) and the tables of Kuzu and LadybugDB
/// (`CREATE NODE TABLE User(...)`). Data that a statement writes (`CREATE (u:User
/// {...})`) is what the code does, not a description of the schema, as `INSERT`
/// is none in SQL. `lines` are those of the string in the file.
pub(crate) fn cypher_statements(cypher: &str, lines: (i64, i64)) -> Vec<Statement> {
    let text: Vec<&str> = cypher.lines().collect();
    let found = crate::cypher::cypher_schema(cypher).into_iter();
    let about_schema = found.filter(|(_, line)| is_about_schema(text.get(*line).copied().unwrap_or("")));
    let statements = about_schema.map(|(mut op, line)| {
        let line = lines.0 + line as i64;
        ddl::for_each_line(&mut op, |own| *own += lines.0);
        Statement {
            op,
            lines: (line, line),
            certain: true,
        }
    });
    statements.map(|s| s.within(lines)).collect()
}

/// Whether the statement of Cypher that starts on `line` says what the schema is:
/// `CREATE CONSTRAINT`, `CREATE [RANGE] INDEX`, `DROP INDEX`, `CREATE NODE TABLE`,
/// `ALTER TABLE` and the like.
pub(crate) fn is_about_schema(line: &str) -> bool {
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix("/*") {
        rest = after.split_once("*/").map_or("", |(_, r)| r).trim_start();
    }
    let words: Vec<String> = rest
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|w| !w.is_empty())
        .take(4)
        .map(str::to_ascii_uppercase)
        .collect();
    let is = |at: usize, word: &str| words.get(at).is_some_and(|w| w == word);
    let changes = is(0, "CREATE") || is(0, "DROP") || is(0, "ALTER");
    let of_schema = (1..4).any(|at| is(at, "CONSTRAINT") || is(at, "INDEX") || is(at, "TABLE"));
    changes && of_schema
}

/// Puts the interpolations back into what the SQL reader returned.
fn settle(statement: &mut Statement, holes: &[&str]) {
    let mut holes = Holes { holes, sure: true };
    let known = match &mut statement.op {
        SchemaOp::CreateTable(t) => {
            holes.columns(&mut t.columns);
            holes.keys(&mut t.keys);
            holes.text(&mut t.comment);
            holes.table(&mut t.name)
        }
        SchemaOp::DropTable { table } => holes.table(table),
        SchemaOp::RenameTable { table, to } => holes.table(table) && holes.table(to),
        SchemaOp::AddColumn { table, column } => {
            let named = holes.column(column);
            holes.table(table) && named
        }
        SchemaOp::DropColumn { table, column } => holes.table(table) && holes.name(column),
        SchemaOp::RenameColumn { table, column, to } => holes.table(table) && holes.name(column) && holes.name(to),
        SchemaOp::ChangeColumn {
            table,
            column,
            data_type,
            default,
            ..
        } => {
            for text in [data_type, default].into_iter().flatten() {
                holes.text(text);
            }
            holes.table(table) && holes.name(column)
        }
        SchemaOp::AddKey { table, key } => {
            holes.keys(std::slice::from_mut(key));
            holes.table(table)
        }
        SchemaOp::DropKey { table, name } => (table.is_empty() || holes.table(table)) && holes.name(name),
        SchemaOp::CreateEnum { name, values } => {
            values.iter_mut().for_each(|v| holes.text(v));
            holes.table(name)
        }
        SchemaOp::AddEnumValue { name, value } => {
            holes.text(value);
            holes.table(name)
        }
        SchemaOp::DropEnum { name } => holes.table(name),
        SchemaOp::CreateExtension { name, schema } => {
            holes.text(schema);
            holes.name(name)
        }
        SchemaOp::DropExtension { name } => holes.name(name),
        SchemaOp::Comment { table, column, text } => {
            holes.text(column);
            holes.text(text);
            holes.table(table)
        }
        SchemaOp::View { name, reads } => {
            reads.retain_mut(|table| holes.table(table));
            holes.table(name)
        }
        SchemaOp::Mixin { columns, keys, .. } | SchemaOp::OfType { columns, keys, .. } => {
            holes.columns(columns);
            holes.keys(keys);
            true
        }
        SchemaOp::Unread { table, why } => {
            holes.text(why);
            table.is_empty() || holes.table(table) || {
                table.clear();
                true
            }
        }
    };
    if !known {
        statement.op = unread("", "SQL about a name that is put together when the program runs");
    }
    statement.certain &= holes.sure;
}

struct Holes<'h> {
    holes: &'h [&'h str],
    /// False once a hole was found.
    sure: bool,
}

impl Holes<'_> {
    /// Writes every hole in `text` as `${expr}`.
    fn text(&mut self, text: &mut String) {
        if !text.contains(HOLE) {
            return;
        }
        self.sure = false;
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(HOLE) {
            out.push_str(&rest[..at]);
            let number = &rest[at + HOLE.len()..];
            let digits = number.find(|c: char| !c.is_ascii_digit()).unwrap_or(number.len());
            let expr = number[..digits].parse::<usize>().ok().and_then(|i| self.holes.get(i));
            out.push_str(&format!("${{{}}}", expr.copied().unwrap_or("")));
            rest = number[digits..].strip_prefix('_').unwrap_or(&number[digits..]);
        }
        out.push_str(rest);
        *text = out;
    }

    /// A name; false when nothing of it is known.
    fn name(&mut self, name: &mut String) -> bool {
        self.text(name);
        !is_only_holes(name)
    }

    /// A table name. `{schema}.orders` and `{schema}orders` name `orders`.
    fn table(&mut self, name: &mut String) -> bool {
        if !self.name(name) {
            return false;
        }
        *name = without_unknown_schema(name);
        !is_only_holes(name)
    }

    /// False when the name of the column is not known.
    fn column(&mut self, column: &mut ColumnDef) -> bool {
        let before = std::mem::replace(&mut self.sure, true);
        let named = self.name(&mut column.name);
        self.text(&mut column.data_type);
        self.text(&mut column.comment);
        if let Some(default) = &mut column.default {
            self.text(default);
        }
        column.certain &= self.sure;
        self.sure &= before;
        named
    }

    fn columns(&mut self, columns: &mut Vec<ColumnDef>) {
        columns.retain_mut(|c| self.column(c));
    }

    fn keys(&mut self, keys: &mut [Key]) {
        for key in keys {
            self.text(&mut key.name);
            self.text(&mut key.condition);
            key.columns.iter_mut().for_each(|c| self.text(c));
            if let Some(to) = &mut key.to {
                self.table(&mut to.table);
                to.columns.iter_mut().for_each(|c| self.text(c));
            }
        }
    }
}

/// `${schema}.orders` and `${schema}orders` as `orders`. Any other name stays.
pub(crate) fn without_unknown_schema(name: &str) -> String {
    let start = name.rfind('.').map_or(0, |dot| dot + 1);
    if name[..start].contains("${") && !name[start..].contains('}') {
        return name[start..].to_string();
    }
    if let Some((_, after)) = name.strip_prefix("${").and_then(|r| r.split_once('}')) {
        if after.starts_with(char::is_alphabetic) && !after.contains("${") {
            return after.to_string();
        }
    }
    name.to_string()
}

/// The characters that `\u00e9`, `\u{e9}` and `\xe9` stand for: the readers of
/// strings keep them as written. What is no character stays.
pub(crate) fn with_characters(text: String) -> String {
    if !text.contains("\\u") && !text.contains("\\x") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = match rest.as_bytes().get(1) {
            Some(b'x') => rest.get(2..4).map(|code| (code, 4)),
            Some(b'u') if rest[2..].starts_with('{') => {
                let end = rest.bytes().take(10).position(|b| b == b'}');
                end.map(|end| (&rest[3..end], end + 1))
            }
            Some(b'u') => rest.get(2..6).map(|code| (code, 6)),
            _ => None,
        };
        let character = code.and_then(|(code, length)| {
            let number = u32::from_str_radix(code, 16).ok()?;
            Some((char::from_u32(number)?, length))
        });
        let (character, length) = character.unwrap_or(('\\', 1));
        out.push(character);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

/// Whether a name has nothing that is written: `${table}`, `${schema}.${table}`.
fn is_only_holes(name: &str) -> bool {
    let is_written = |text: &str| text.contains(char::is_alphanumeric);
    let mut rest = name;
    while let Some((before, hole)) = rest.split_once("${") {
        if is_written(before) {
            return false;
        }
        rest = hole.split_once('}').map_or("", |(_, behind)| behind);
    }
    !is_written(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::schema::TableDef;

    fn column(name: &str, data_type: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            certain: true,
            ..ColumnDef::default()
        }
    }

    fn settled(op: SchemaOp, holes: &[&str]) -> Statement {
        let mut s = Statement {
            op,
            lines: (1, 1),
            certain: true,
        };
        settle(&mut s, holes);
        s
    }

    fn drop_table(name: &str) -> SchemaOp {
        SchemaOp::DropTable { table: name.into() }
    }

    #[test]
    fn characters_written_by_their_number_are_the_characters() {
        for (written, read) in [
            (r"caf\u00e9", "café"),
            (r"caf\u{e9}_x", "café_x"),
            (r"caf\xe9", "café"),
            ("plain", "plain"),
            (r"a\b", r"a\b"),
            (r"\ud83d\u12", r"\ud83d\u12"),
            (r"\u{é}\u{", r"\u{é}\u{"),
            (r"\uéé \xé\", r"\uéé \xé\"),
        ] {
            assert_eq!(with_characters(written.to_string()), read);
        }
    }

    #[test]
    fn an_interpolated_schema_is_left_away_and_the_statement_is_not_certain() {
        for written in ["argus_hole_0_.orders", "argus_hole_0_orders"] {
            let s = settled(drop_table(written), &["schema"]);
            assert_eq!(s.op, drop_table("orders"));
            assert!(!s.certain);
        }
        let plain = settled(drop_table("auth.orders"), &["schema"]);
        assert_eq!(plain.op, drop_table("auth.orders"));
        assert!(plain.certain);
    }

    #[test]
    fn a_name_with_an_unknown_part_keeps_the_hole_and_a_name_that_is_one_is_unread() {
        assert_eq!(
            settled(drop_table("argus_hole_0__orders"), &["prefix"]).op,
            drop_table("${prefix}_orders")
        );
        assert_eq!(
            settled(drop_table("orders_argus_hole_0_"), &["year"]).op,
            drop_table("orders_${year}")
        );
        assert_eq!(
            settled(drop_table("argus_hole_0_.argus_hole_1__2024"), &["schema", "table"]).op,
            drop_table("${schema}.${table}_2024")
        );
        for name in [
            "argus_hole_0_",
            "argus_hole_0_.argus_hole_1_",
            "argus_hole_0_argus_hole_1_",
            "\"argus_hole_0_\"",
        ] {
            let unknown = settled(drop_table(name), &["schema", "spec.table"]);
            let is_unread = matches!(unknown.op, SchemaOp::Unread { ref table, .. } if table.is_empty());
            assert!(is_unread && !unknown.certain, "{name}: {unknown:?}");
        }
    }

    #[test]
    fn holes_in_columns_make_only_those_columns_uncertain_or_leave_them_out() {
        let table = SchemaOp::CreateTable(TableDef {
            name: "orders".into(),
            columns: vec![
                column("id", "uuid"),
                column("embedding", "vector(argus_hole_0_)"),
                column("argus_hole_1_", ""),
            ],
            ..TableDef::default()
        });
        let s = settled(table, &["DIMENSIONS", "extra_columns"]);
        let SchemaOp::CreateTable(t) = s.op else {
            panic!("no table")
        };
        let columns: Vec<(&str, &str, bool)> = t
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.data_type.as_str(), c.certain))
            .collect();
        assert_eq!(
            columns,
            [("id", "uuid", true), ("embedding", "vector(${DIMENSIONS})", false)]
        );
        assert!(!s.certain);
    }

    #[test]
    fn snake_case_splits_words_and_keeps_acronyms_together() {
        for (written, expected) in [
            ("Order", "order"),
            ("CustomerOrder", "customer_order"),
            ("HTTPServer", "http_server"),
            ("OrderV2Item", "order_v2_item"),
            ("already_snake", "already_snake"),
        ] {
            assert_eq!(snake_case(written), expected);
        }
    }
}
