//! Helpers shared by the language extractors: table names in SQL text, string
//! templates, URL shapes, route joining and fact records.

use argus_core::schema::last_part;
use argus_core::{stable_id, FactSite};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

/// Table names in `sql` and whether the statement writes them.
///
/// Understands `SELECT ... FROM t`, `JOIN t`, `INSERT INTO t`, `UPDATE t SET`,
/// `DELETE FROM t`, `MERGE INTO t USING u` and `TRUNCATE t`, in any letter case.
/// An alias stands for its table (`UPDATE o SET ... FROM orders o`). A name keeps
/// the schema that is written in front of it and loses its quotes, and names of
/// common table expressions are left out. Text counts as SQL only when it starts
/// with a statement (or with a command such as `BEGIN;` in front of one) and each
/// statement has the shape of one, so a sentence that merely contains "from" gives
/// nothing.
///
/// The result is in order of first appearance, without duplicates.
pub fn sql_tables(sql: &str) -> Vec<(String, bool)> {
    let whole = table_uses(sql).into_iter().filter(|u| !is_hole(&u.name));
    whole.map(|u| (u.name, u.write)).collect()
}

/// A table that SQL text names.
#[derive(Debug, Clone, PartialEq)]
struct TableUse {
    name: String,
    write: bool,
    /// False when a common table expression the text does not show may have this
    /// name: `WITH {cte} SELECT * FROM recent`; and when the schema in front of
    /// it is a variable: `FROM {schema}.orders`.
    known: bool,
}

fn table_uses(sql: &str) -> Vec<TableUse> {
    let mut out: Vec<TableUse> = Vec::new();
    if !may_be_sql(sql) {
        return out;
    }
    let toks = tokenize(sql);
    let mut statements = toks.split(|t| *t == Tok::Semi).peekable();
    // "To start again: DELETE FROM a; DELETE FROM b" is a text about SQL.
    if !statements.peek().is_some_and(|first| starts_like_sql(first)) {
        return out;
    }
    for found in statements.flat_map(scan_statement) {
        match out
            .iter_mut()
            .find(|u| (&u.name, u.write) == (&found.name, found.write))
        {
            Some(u) => u.known |= found.known,
            None => out.push(found),
        }
    }
    out
}

/// Cheap test that keeps ordinary strings away from the tokenizer.
pub(crate) fn may_be_sql(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let words = ["from", "into", "update", "delete", "insert", "truncate", "merge"];
    words.iter().any(|k| lower.contains(k))
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    /// An identifier written in double quotes, backticks or square brackets.
    Quoted(String),
    Dot,
    Comma,
    Open,
    Close,
    Semi,
    /// The end of a sentence: a `.` with a space and a capital letter after it.
    Stop,
    /// `*`
    Star,
    /// Operators, numbers, string literals and placeholders: never a name.
    Other,
}

fn tokenize(sql: &str) -> Vec<Tok> {
    let chars: Vec<char> = sql.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && next == Some('-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            i = skip_string_literal(&chars, i);
            toks.push(Tok::Other);
        } else if c == '"' || c == '`' {
            let (name, end) = read_until(&chars, i + 1, c);
            // `"{0}"` and `"%s"` are placeholders in quotes, not names.
            let placeholder = name.contains(['{', '}', '%', '?', '$']);
            toks.push(if placeholder { Tok::Other } else { Tok::Quoted(name) });
            i = end;
        } else if c == '[' {
            // `[dbo].[Orders]` is a quoted name; `arr[1]` is not.
            let is_in_name = |ch: &&char| ch.is_alphanumeric() || matches!(**ch, '_' | ' ');
            let name: String = chars[i + 1..].iter().take_while(is_in_name).collect();
            let end = i + 1 + name.chars().count();
            let is_whole = chars.get(end).is_none_or(|ch| *ch == ']');
            if is_whole && !name.is_empty() && !starts_with_digit(&name) {
                toks.push(Tok::Quoted(name));
                i = (end + 1).min(chars.len());
            } else {
                toks.push(Tok::Other);
                i += 1;
            }
        } else if c.is_alphabetic() || c == '_' {
            let (word, end) = read_word(&chars, i);
            toks.push(Tok::Word(word));
            i = end;
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '.' || chars[i] == '_') {
                i += 1;
            }
            toks.push(Tok::Other);
        } else {
            toks.push(match c {
                '.' if ends_sentence(&chars, i) => Tok::Stop,
                '.' => Tok::Dot,
                ',' => Tok::Comma,
                '(' => Tok::Open,
                ')' => Tok::Close,
                ';' => Tok::Semi,
                '*' => Tok::Star,
                _ => Tok::Other,
            });
            i += 1;
        }
    }
    toks
}

/// The word that starts at `start`, and the index after it. One with a
/// placeholder in it (`events_%s`, `events{}`) is only a part of a name: it gets
/// the mark of an interpolation, as `events_{year}` in an f-string has it.
fn read_word(chars: &[char], start: usize) -> (String, usize) {
    let mut end = start;
    let mut is_whole = true;
    loop {
        while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_' || chars[end] == '$') {
            end += 1;
        }
        let word: String = chars[start..end].iter().collect();
        match placeholder_end(chars, end) {
            Some(after) if !(is_whole && is_keyword(&word)) => (end, is_whole) = (after, false),
            _ if is_whole => return (word, end),
            _ => return (format!("{HOLE_PREFIX}{word}"), end),
        }
    }
}

/// The most characters of a placeholder: `%(customer_name)s`, `{part:04d}`.
const PLACEHOLDER_CHARS: usize = 80;

/// The index after the placeholder at `at`: `%s`, `%05d`, `%(name)s`, `{}`,
/// `{name}`. `a%2` and `a % b` have none.
fn placeholder_end(chars: &[char], at: usize) -> Option<usize> {
    let rest = &chars[at.min(chars.len())..];
    let rest = &rest[..rest.len().min(PLACEHOLDER_CHARS)];
    let length = match rest.first()? {
        '{' => rest.iter().position(|c| *c == '}')? + 1,
        '%' => {
            let name = match rest.get(1)? {
                '(' => rest.iter().position(|c| *c == ')')? + 1,
                _ => 1,
            };
            let kind = rest[name..].iter().position(|c| !"0123456789.-+#$".contains(*c))?;
            rest[name + kind].is_ascii_alphabetic().then_some(name + kind + 1)?
        }
        _ => return None,
    };
    Some(at + length)
}

fn ends_sentence(chars: &[char], dot: usize) -> bool {
    let mut after = chars[dot + 1..].iter();
    after.next().is_some_and(|c| c.is_whitespace())
        && after.find(|c| !c.is_whitespace()).is_some_and(|c| c.is_uppercase())
}

fn starts_with_digit(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// Index after the single-quoted literal that starts at `start`.
fn skip_string_literal(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '\'' if chars.get(i + 1) == Some(&'\'') => i += 2,
            '\'' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

/// Text up to `close` and the index after it.
fn read_until(chars: &[char], start: usize, close: char) -> (String, usize) {
    let mut i = start;
    while i < chars.len() && chars[i] != close {
        i += 1;
    }
    (chars[start..i].iter().collect(), (i + 1).min(chars.len()))
}

/// Words that cannot be an unquoted table name or a table alias.
const KEYWORDS: &[&str] = &[
    "ALL",
    "AND",
    "AS",
    "BY",
    "CASE",
    "CROSS",
    "DEFAULT",
    "DELETE",
    "DISTINCT",
    "DUAL",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "FETCH",
    "FOR",
    "FROM",
    "FULL",
    "GROUP",
    "HAVING",
    "IN",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "OF",
    "OFFSET",
    "ON",
    "ONLY",
    "OR",
    "ORDER",
    "OUTER",
    "PARTITION",
    "RETURNING",
    "RIGHT",
    "SELECT",
    "SET",
    "TABLESAMPLE",
    "THEN",
    "UNION",
    "UPDATE",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

/// A "table" with one of these names means the text is a sentence, not SQL
/// ("Select a plan from the list").
const PROSE: &[&str] = &[
    "the", "a", "an", "this", "that", "these", "those", "your", "my", "our", "their", "its", "it", "here", "there",
    "each", "which",
];

const STATEMENT_START: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "WITH", "REPLACE", "MERGE", "TRUNCATE",
];

/// What a script can start with before the first statement that names a table.
const COMMAND_START: &[&str] = &[
    "ALTER",
    "ANALYZE",
    "ATTACH",
    "BEGIN",
    "CALL",
    "COMMENT",
    "COMMIT",
    "COPY",
    "CREATE",
    "DECLARE",
    "DETACH",
    "DO",
    "DROP",
    "EXEC",
    "EXECUTE",
    "EXPLAIN",
    "GRANT",
    "LOAD",
    "LOCK",
    "PRAGMA",
    "REFRESH",
    "REINDEX",
    "RELEASE",
    "RESET",
    "REVOKE",
    "ROLLBACK",
    "SAVEPOINT",
    "SET",
    "SHOW",
    "START",
    "USE",
    "VACUUM",
    "VALUES",
];

/// Words that no table, column or alias is called in SQL written by hand, so a
/// text in lower case that has one is a sentence.
const SENTENCE_WORDS: &[&str] = &[
    "the", "this", "that", "these", "those", "your", "our", "their", "its", "you", "which",
];

fn is_word(tok: Option<&Tok>, word: &str) -> bool {
    matches!(tok, Some(Tok::Word(w)) if w.eq_ignore_ascii_case(word))
}

fn is_any_word(tok: Option<&Tok>, words: &[&str]) -> bool {
    matches!(tok, Some(Tok::Word(w)) if words.iter().any(|k| w.eq_ignore_ascii_case(k)))
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS.iter().any(|k| word.eq_ignore_ascii_case(k))
}

/// The parentheses of a statement, looked at once: what is asked about one of
/// them later costs nothing, however deep they stand in each other.
struct Parentheses {
    /// For each `(` the index of its `)`, or the last index when it is missing.
    closes: Vec<usize>,
    /// For each `(` the first `UNION` that stands in it and in none inside.
    unions: Vec<Option<usize>>,
    /// For each token the first one from there on that is no `(`.
    behind: Vec<usize>,
}

impl Parentheses {
    fn of(toks: &[Tok]) -> Parentheses {
        let last = toks.len().saturating_sub(1);
        let mut found = Parentheses {
            closes: vec![last; toks.len()],
            unions: vec![None; toks.len()],
            behind: (0..toks.len()).collect(),
        };
        let mut open: Vec<usize> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t {
                Tok::Open => open.push(i),
                Tok::Close => {
                    if let Some(at) = open.pop() {
                        found.closes[at] = i;
                    }
                }
                Tok::Word(_) if is_word(Some(t), "UNION") => {
                    if let Some(at) = open.last() {
                        found.unions[*at].get_or_insert(i);
                    }
                }
                _ => {}
            }
        }
        for i in (0..last).rev() {
            if toks[i] == Tok::Open {
                found.behind[i] = found.behind[i + 1];
            }
        }
        found
    }
}

/// One `name AS (...)` of a `WITH`.
struct Definition {
    /// In small letters.
    name: String,
    /// The parentheses of its body.
    open: usize,
    close: usize,
    /// Where the part that can read the name itself starts.
    union: Option<usize>,
    /// Written with `RECURSIVE`: every name of the `WITH` holds in every body.
    recursive: bool,
}

/// What the `WITH` clauses of a statement define.
#[derive(Default)]
struct With {
    definitions: Vec<Definition>,
    /// For the index of each `WITH` the places of its definitions.
    clauses: HashMap<usize, std::ops::Range<usize>>,
    /// A variable or a placeholder stands for one or more definitions, so a name
    /// that is read can be one of theirs.
    open: bool,
}

impl With {
    fn of(toks: &[Tok], parentheses: &Parentheses) -> With {
        let mut with = With::default();
        for (i, tok) in toks.iter().enumerate() {
            if is_word(Some(tok), "WITH") {
                let first = with.definitions.len();
                with.read(toks, parentheses, i + 1);
                with.clauses.insert(i, first..with.definitions.len());
            }
        }
        with
    }

    /// Reads `name [(columns)] AS [[NOT] MATERIALIZED] (...)`, separated by commas,
    /// from `j` on. Stops at what is none, which includes the other uses of the
    /// word (`WITH ORDINALITY`, `timestamp with time zone`).
    fn read(&mut self, toks: &[Tok], parentheses: &Parentheses, mut j: usize) {
        let recursive = is_word(toks.get(j), "RECURSIVE");
        if recursive {
            j += 1;
        }
        loop {
            let name = match toks.get(j) {
                Some(Tok::Word(w)) if !is_keyword(w) => w,
                Some(Tok::Quoted(q)) => q,
                // `WITH {cte}` as text for `str.format`, `WITH %s`.
                Some(Tok::Other) => return self.open = true,
                _ => return,
            };
            let Some(open) = definition_body(toks, parentheses, j + 1) else {
                self.open |= is_hole(name);
                return;
            };
            let close = parentheses.closes[open];
            self.definitions.push(Definition {
                name: name.to_lowercase(),
                open,
                close,
                union: parentheses.unions[open],
                recursive,
            });
            match toks.get(close + 1) {
                Some(Tok::Comma) => j = close + 2,
                // `WITH a AS (...) {more} SELECT`
                Some(Tok::Word(w)) if is_hole(w) => return self.open = true,
                Some(Tok::Other) => return self.open = true,
                _ => return,
            }
        }
    }
}

/// The index of the parenthesis around the body in `[(columns)] AS [[NOT]
/// MATERIALIZED] (...)` at `j`, or `None` when that is not what stands there.
fn definition_body(toks: &[Tok], parentheses: &Parentheses, mut j: usize) -> Option<usize> {
    if matches!(toks.get(j), Some(Tok::Open)) {
        j = parentheses.closes[j] + 1;
    }
    if !is_word(toks.get(j), "AS") {
        return None;
    }
    j += 1;
    if is_word(toks.get(j), "NOT") {
        j += 1;
    }
    if is_word(toks.get(j), "MATERIALIZED") {
        j += 1;
    }
    matches!(toks.get(j), Some(Tok::Open)).then_some(j)
}

/// One open parenthesis.
struct Frame {
    /// `FROM` and `JOIN` inside name tables: a subquery or a parenthesized join,
    /// not the argument list of `EXTRACT(year FROM d)`.
    query: bool,
    /// The parenthesis stands where a table is expected, so a comma after it
    /// continues the table list. Holds whether that list is written.
    list: Option<bool>,
    /// A statement of its own is inside.
    statement: bool,
    /// The scan is behind a `JOIN` or in its condition, so a comma is followed by
    /// one more table: `FROM a JOIN b ON a.id = b.id, c`.
    joined: bool,
    /// The definitions of `WITH` that hold until it closes.
    defined: Vec<usize>,
}

/// What an `UPDATE` or a `DELETE` changes, and the tables it names beside.
#[derive(Default)]
struct Statement {
    /// Names without a schema and without an alias, as places in [`Scan::found`]:
    /// each can be the alias of a table that is named later
    /// (`UPDATE o SET ... FROM orders o`).
    targets: Vec<Target>,
    /// What the tables of the statement are called in it, in small letters, with
    /// the place in [`Scan::found`]; `None` for a subquery.
    names: Vec<(String, Option<usize>)>,
    /// `UPDATE a JOIN b ... SET`: the assignments say which of them is changed.
    several: bool,
}

struct Target {
    found: usize,
    /// `DELETE o FROM ...`: it must be one of the tables behind `FROM`.
    listed: bool,
}

/// A table that was found, and whether it stays one.
struct Found {
    used: TableUse,
    /// The token of its name.
    at: usize,
    is_left_out: bool,
}

struct Scan<'t> {
    toks: &'t [Tok],
    parentheses: Parentheses,
    with: With,
    /// Name -> the definitions of it that hold where the scan is, the innermost
    /// last.
    defined: HashMap<String, Vec<usize>>,
    stack: Vec<Frame>,
    statements: Vec<Statement>,
    found: Vec<Found>,
    prose: bool,
}

/// What a name without a schema means where it stands.
enum Meaning {
    Table,
    /// The part of the query that this definition makes.
    Part(usize),
    /// The databases do not agree: `WITH a AS (SELECT * FROM b), b AS (...)`.
    Either,
}

/// True for a table in which a database product keeps what it knows about itself
/// (`sqlite_master`, `information_schema.columns`): no table of the repository.
/// `name` is in small letters.
fn is_of_product(name: &str) -> bool {
    const SCHEMAS: [&str; 5] = ["information_schema", "mysql", "performance_schema", "pg_catalog", "sys"];
    // Those of PostgreSQL that are mostly written without `pg_catalog`.
    const CATALOG: [&str; 18] = [
        "pg_attribute",
        "pg_class",
        "pg_constraint",
        "pg_database",
        "pg_enum",
        "pg_extension",
        "pg_index",
        "pg_indexes",
        "pg_locks",
        "pg_namespace",
        "pg_policies",
        "pg_proc",
        "pg_roles",
        "pg_settings",
        "pg_tables",
        "pg_trigger",
        "pg_type",
        "pg_views",
    ];
    match name.rsplit_once('.') {
        Some((schema, _)) if SCHEMAS.contains(&schema) => true,
        // `main.sqlite_schema`; SQLite lets nobody else use the start of the name.
        Some((_, table)) => table.starts_with("sqlite_"),
        None => name.starts_with("sqlite_") || name.starts_with("pg_stat_") || CATALOG.contains(&name),
    }
}

/// A name as written where a table stands.
struct TableName {
    /// With its schema, when one is written.
    name: String,
    quoted: bool,
    /// Written with its schema, which no common table expression has.
    qualified: bool,
    /// The schema is a variable, so `name` is without it.
    in_unknown_schema: bool,
}

fn scan_statement(toks: &[Tok]) -> Vec<TableUse> {
    let first = toks.iter().position(|t| *t != Tok::Open).unwrap_or(toks.len());
    let inside = &toks[first..];
    // A `TRUNCATE` is read to its end, so nothing in it can be a sentence.
    let is_truncate = is_word(inside.first(), "TRUNCATE");
    if !has_statement_shape(inside) || !is_truncate && (is_sentence(toks) || is_text(inside)) {
        return Vec::new();
    }
    let parentheses = Parentheses::of(toks);
    let mut scan = Scan {
        toks,
        with: With::of(toks, &parentheses),
        parentheses,
        defined: HashMap::new(),
        stack: Vec::new(),
        statements: Vec::new(),
        found: Vec::new(),
        prose: false,
    };
    scan.run();
    if scan.prose {
        return Vec::new();
    }
    let found = scan.found.into_iter().filter(|f| !f.is_left_out);
    found.map(|f| f.used).collect()
}

/// True when the first statement of a text starts with a word of SQL, or is
/// nothing but a variable (`{setup}; SELECT ...`).
fn starts_like_sql(toks: &[Tok]) -> bool {
    let first = toks.iter().position(|t| *t != Tok::Open);
    match first.map(|i| &toks[i]) {
        None => true,
        Some(Tok::Word(w)) if is_hole(w) => toks.len() == 1,
        word => is_any_word(word, STATEMENT_START) || is_any_word(word, COMMAND_START),
    }
}

/// Words between `INSERT` or `REPLACE` and the table.
const INSERT_MODIFIERS: &[&str] = &[
    "OR",
    "REPLACE",
    "IGNORE",
    "ABORT",
    "FAIL",
    "ROLLBACK",
    "LOW_PRIORITY",
    "DELAYED",
    "HIGH_PRIORITY",
];

/// Words between `UPDATE` and the table.
const UPDATE_MODIFIERS: &[&str] = &[
    "OR",
    "REPLACE",
    "IGNORE",
    "ABORT",
    "FAIL",
    "ROLLBACK",
    "LOW_PRIORITY",
    "ONLY",
];

/// Words between `DELETE` and `FROM` or the table.
const DELETE_MODIFIERS: &[&str] = &["LOW_PRIORITY", "QUICK", "IGNORE"];

/// What can follow the tables of `UPDATE` when there are several.
const JOIN_WORDS: &[&str] = &["JOIN", "INNER", "LEFT", "RIGHT", "CROSS", "NATURAL", "STRAIGHT_JOIN"];

/// The words that a list of joined tables ends with.
const ENDS_JOIN: &[&str] = &[
    "CONNECT",
    "EXCEPT",
    "FETCH",
    "FOR",
    "GROUP",
    "HAVING",
    "INTERSECT",
    "LIMIT",
    "OFFSET",
    "OPTION",
    "ORDER",
    "OUTPUT",
    "QUALIFY",
    "RETURNING",
    "SELECT",
    "SET",
    "SETTINGS",
    "START",
    "UNION",
    "VALUES",
    "WHEN",
    "WHERE",
    "WINDOW",
];

/// The index after the words of `modifiers` and a `TOP (10)` at `j`.
fn skip_modifiers(toks: &[Tok], mut j: usize, modifiers: &[&str]) -> usize {
    while is_any_word(toks.get(j), modifiers) {
        j += 1;
    }
    if is_word(toks.get(j), "TOP") {
        let close = || toks[j..].iter().position(|t| *t == Tok::Close);
        j = match toks.get(j + 1) {
            Some(Tok::Open) => j + close().map_or(0, |n| n + 1),
            Some(Tok::Other) => j + 2,
            _ => return j,
        };
        if is_word(toks.get(j), "PERCENT") {
            j += 1;
        }
    }
    j
}

/// The index after the name at `j`, with the schema in front of it.
fn name_end(toks: &[Tok], mut j: usize) -> Option<usize> {
    let is_name = |t: Option<&Tok>| match t {
        Some(Tok::Word(w)) => !is_keyword(w),
        Some(Tok::Quoted(q)) => !q.is_empty(),
        _ => false,
    };
    if !is_name(toks.get(j)) {
        return None;
    }
    while matches!(toks.get(j + 1), Some(Tok::Dot)) && matches!(toks.get(j + 2), Some(Tok::Word(_) | Tok::Quoted(_))) {
        j += 2;
    }
    Some(j + 1)
}

/// True for `orders (id) VALUES`, `orders SELECT` and their like at `j`, the
/// form of `INSERT` without `INTO`.
fn is_insert_without_into(toks: &[Tok], j: usize) -> bool {
    let Some(mut end) = name_end(toks, j) else {
        return false;
    };
    if matches!(toks.get(end), Some(Tok::Open)) {
        // Names of columns only, so there is no parenthesis in it.
        let length = toks[end..].iter().position(|t| *t == Tok::Close);
        end += length.map_or(0, |n| n + 1);
    }
    is_any_word(
        toks.get(end),
        &["VALUES", "SELECT", "DEFAULT", "OUTPUT", "EXEC", "EXECUTE"],
    )
}

/// True for `orders WHERE`, `orders o WHERE` and `orders OUTPUT` at `j`, the
/// form of `DELETE` without `FROM`.
fn is_delete_without_from(toks: &[Tok], j: usize) -> bool {
    let ends = |j: usize| is_any_word(toks.get(j), &["WHERE", "OUTPUT"]);
    name_end(toks, j).is_some_and(|end| ends(end) || matches!(toks.get(end), Some(Tok::Word(_))) && ends(end + 1))
}

/// True when what follows the first keyword is what follows it in SQL:
/// `INSERT INTO`, `UPDATE name SET`, `DELETE FROM`, `WITH name AS (`. A `SELECT`
/// needs nothing more, because a table is only read from its `FROM`.
fn has_statement_shape(toks: &[Tok]) -> bool {
    let Some(Tok::Word(keyword)) = toks.first() else {
        return false;
    };
    // "insert coins" and "delete orders" are read by people. A keyword in capitals,
    // or a value, a placeholder or an operator somewhere, tells SQL apart.
    let is_marked = || is_upper(keyword) || toks.contains(&Tok::Other);
    match keyword.to_ascii_uppercase().as_str() {
        "SELECT" => true,
        "INSERT" | "REPLACE" => {
            let j = skip_modifiers(toks, 1, INSERT_MODIFIERS);
            is_word(toks.get(j), "INTO") || is_marked() && is_insert_without_into(toks, j)
        }
        // The table can be a placeholder, have an alias, or be one of a join.
        "UPDATE" => toks[1..]
            .iter()
            .take(UPDATE_TARGET_TOKENS)
            .any(|t| is_word(Some(t), "SET") || is_any_word(Some(t), JOIN_WORDS)),
        // Some databases have `DELETE o FROM orders o`; "delete rows from orders" is
        // a sentence. A keyword in capitals tells the two apart.
        "DELETE" => {
            let j = skip_modifiers(toks, 1, DELETE_MODIFIERS);
            is_word(toks.get(j), "FROM") || is_upper(keyword) || is_marked() && is_delete_without_from(toks, j)
        }
        "MERGE" => ["USING", "ON", "WHEN", "MATCHED", "THEN"]
            .iter()
            .all(|word| toks.iter().any(|t| is_word(Some(t), word))),
        "TRUNCATE" => {
            let is_table = is_word(toks.get(1), "TABLE");
            (is_table || is_upper(keyword)) && truncated(toks, if is_table { 2 } else { 1 }).is_some()
        }
        "WITH" => {
            let name = if is_word(toks.get(1), "RECURSIVE") { 2 } else { 1 };
            let variable = match toks.get(name) {
                Some(Tok::Word(w)) => is_hole(w),
                other => matches!(other, Some(Tok::Other)),
            };
            variable || definition_body(toks, &Parentheses::of(toks), name + 1).is_some()
        }
        _ => false,
    }
}

/// Where the names of the tables of a `TRUNCATE` start, from `j` on. `None` when
/// anything follows them that is not a part of one.
fn truncated(toks: &[Tok], mut j: usize) -> Option<Vec<usize>> {
    const ENDS: &[&str] = &[
        "RESTART",
        "CONTINUE",
        "CASCADE",
        "RESTRICT",
        "WITH",
        "DROP",
        "REUSE",
        "PARTITION",
    ];
    let mut starts = Vec::new();
    loop {
        if is_word(toks.get(j), "ONLY") {
            j += 1;
        }
        starts.push(j);
        j = match toks.get(j) {
            Some(Tok::Other) => j + 1,
            _ => name_end(toks, j)?,
        };
        if matches!(toks.get(j), Some(Tok::Star)) {
            j += 1;
        }
        match toks.get(j) {
            Some(Tok::Comma) => j += 1,
            None => return Some(starts),
            end => return is_any_word(end, ENDS).then_some(starts),
        }
    }
}

/// The most tokens between `UPDATE` and `SET`: `only db.schema.orders as o`.
const UPDATE_TARGET_TOKENS: usize = 9;

fn is_upper(word: &str) -> bool {
    word.chars().all(char::is_uppercase)
}

/// A text of more than one sentence, or one in lower case with a word that SQL
/// does not have, or with three words in a row that are no SQL ("rows you want"):
/// a column and its alias are two.
fn is_text(toks: &[Tok]) -> bool {
    if toks.contains(&Tok::Stop) {
        return true;
    }
    if matches!(toks.first(), Some(Tok::Word(w)) if is_upper(w)) {
        return false;
    }
    let plain = |t: &Tok| match t {
        Tok::Word(w) => !is_keyword(w) && !is_hole(w) && !is_any_word(Some(t), &["AT", "TIME", "ZONE", "NULLS"]),
        _ => false,
    };
    toks.iter().any(|t| is_any_word(Some(t), SENTENCE_WORDS))
        || toks[1..].windows(3).any(|three| three.iter().all(plain))
}

/// "Delete from cart" on a button reads like SQL. A sentence is told apart by
/// its shape: nothing but words, the first one capitalized and the keywords
/// after it in lower case. SQL in that style almost always has a `*`, `=`,
/// comma, parenthesis or placeholder somewhere.
fn is_sentence(toks: &[Tok]) -> bool {
    let mut words = toks.iter().map(|t| match t {
        Tok::Word(w) => Some(w.as_str()),
        _ => None,
    });
    let Some(Some(first)) = words.next() else { return false };
    let mut chars = first.chars();
    let capitalized = chars.next().is_some_and(char::is_uppercase) && chars.all(char::is_lowercase);
    capitalized && words.all(|w| w.is_some_and(|w| !is_keyword(w) || w.chars().all(char::is_lowercase)))
}

impl Scan<'_> {
    fn run(&mut self) {
        let toks = self.toks;
        self.open(true, None, true);
        let mut i = 0;
        while i < toks.len() {
            i = match &toks[i] {
                Tok::Open => {
                    let query = self.opens_query(i + 1);
                    self.open(query, None, query);
                    i + 1
                }
                Tok::Close => self.close(i + 1),
                Tok::Comma if self.stack.last().is_some_and(|f| f.joined) => self.table_list(i + 1, false),
                // `JOIN b ON a.id = b.id {order}, b.name`: the list of tables can end in it.
                Tok::Word(w) if is_hole(w) => {
                    if let Some(frame) = self.stack.last_mut() {
                        frame.joined = false;
                    }
                    i + 1
                }
                Tok::Word(w) if self.in_query() => self.keyword(&w.to_ascii_uppercase(), i),
                _ => i + 1,
            };
        }
        while self.leave().is_some() {}
    }

    /// True when the token at `i`, the first one inside a parenthesis, begins a
    /// statement: `(SELECT`, `(WITH`, the body of a data-modifying CTE, with any
    /// number of parentheses around it.
    fn opens_query(&self, i: usize) -> bool {
        let first = self.parentheses.behind.get(i).and_then(|i| self.toks.get(*i));
        is_any_word(first, &["SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "MERGE"])
    }

    fn in_query(&self) -> bool {
        self.stack.last().is_some_and(|f| f.query)
    }

    fn open(&mut self, query: bool, list: Option<bool>, statement: bool) {
        if statement {
            self.statements.push(Statement::default());
        }
        self.stack.push(Frame {
            query,
            list,
            statement,
            joined: false,
            defined: Vec::new(),
        });
    }

    /// Ends what holds only inside the innermost parenthesis.
    fn leave(&mut self) -> Option<Frame> {
        let frame = self.stack.pop()?;
        for definition in &frame.defined {
            if let Some(of_name) = self.defined.get_mut(&self.with.definitions[*definition].name) {
                of_name.pop();
            }
        }
        if frame.statement {
            self.settle();
            self.statements.pop();
        }
        Some(frame)
    }

    /// Handles the keyword at `i` and returns the index to continue from.
    fn keyword(&mut self, kw: &str, i: usize) -> usize {
        let prev = i.checked_sub(1).and_then(|p| self.toks.get(p));
        if let Some(frame) = self.stack.last_mut() {
            match kw {
                "JOIN" => frame.joined = true,
                _ if ENDS_JOIN.contains(&kw) => frame.joined = false,
                _ => {}
            }
        }
        match kw {
            "WITH" => self.define(i),
            // `a IS DISTINCT FROM b` compares two values.
            "FROM" if !is_word(prev, "DISTINCT") => self.table_list(i + 1, false),
            "JOIN" | "STRAIGHT_JOIN" => self.table_ref(i + 1, false),
            "INSERT" | "REPLACE" => self.insert(i + 1),
            "UPDATE" => self.update(i + 1),
            "DELETE" => self.delete(i + 1),
            "MERGE" => self.merge(i + 1),
            "TRUNCATE" => self.truncate(i + 1),
            "SET" => self.assign(i + 1),
            _ => i + 1,
        }
    }

    /// Lets the names of the `WITH` at `i` hold from here to the end of the
    /// parenthesis around it.
    fn define(&mut self, i: usize) -> usize {
        for definition in self.with.clauses.get(&i).cloned().unwrap_or(0..0) {
            let name = self.with.definitions[definition].name.clone();
            self.defined.entry(name).or_default().push(definition);
            if let Some(frame) = self.stack.last_mut() {
                frame.defined.push(definition);
            }
        }
        i + 1
    }

    /// `INSERT INTO t`, `REPLACE INTO t`, `INSERT IGNORE INTO t`, `INSERT OR REPLACE
    /// INTO t`, and SQL Server's `INSERT t (columns) VALUES`; not `SELECT ... INTO`
    /// and not `replace(a, b, c)`.
    fn insert(&mut self, start: usize) -> usize {
        let mut j = skip_modifiers(self.toks, start, INSERT_MODIFIERS);
        if is_word(self.toks.get(j), "INTO") {
            j += 1;
        } else if !is_insert_without_into(self.toks, j) {
            return start;
        }
        let Some((table, end)) = self.qualified_name(j) else {
            return j;
        };
        let meaning = self.meaning(&table, j);
        if let Some(found) = self.add(table, j, true) {
            // SQL Server alone can insert through a part of a query.
            self.found[found].used.known &= matches!(meaning, Meaning::Table);
        }
        self.skip_alias(end)
    }

    /// `UPDATE t SET ...`. The `SET` is required: `ON CONFLICT DO UPDATE SET`,
    /// `SELECT ... FOR UPDATE` and "Update the docs" name no table.
    fn update(&mut self, start: usize) -> usize {
        let j = skip_modifiers(self.toks, start, UPDATE_MODIFIERS);
        let Some((table, end)) = self.qualified_name(j) else {
            return start;
        };
        let (alias, after) = self.alias(end);
        let after = self.behind_hole(after);
        let next = self.toks.get(after);
        let several = match next {
            Some(Tok::Comma) => self.sets_soon(after),
            _ => is_any_word(next, JOIN_WORDS),
        };
        if !several && !is_word(next, "SET") {
            return start;
        }
        self.target(table, j, alias, false);
        if let Some(statement) = self.statements.last_mut() {
            statement.several = several;
        }
        match next {
            Some(Tok::Comma) => self.table_list(after + 1, false),
            _ => after,
        }
    }

    /// `UPDATE orders o, customers c SET` and not "Update orders, then ...".
    fn sets_soon(&self, from: usize) -> bool {
        let rest = self.toks[from..].iter().take(4 * UPDATE_TARGET_TOKENS);
        rest.into_iter().any(|t| is_word(Some(t), "SET"))
    }

    /// `DELETE FROM t`, `DELETE FROM t USING u`, `DELETE o FROM orders o JOIN u`,
    /// `DELETE t WHERE`.
    fn delete(&mut self, start: usize) -> usize {
        let mut j = skip_modifiers(self.toks, start, DELETE_MODIFIERS);
        let has_from = is_word(self.toks.get(j), "FROM");
        if has_from {
            j += 1;
            if matches!(self.toks.get(j), Some(Tok::Open)) {
                return self.table_ref(j, true);
            }
        }
        let mut targets = Vec::new();
        loop {
            if is_word(self.toks.get(j), "ONLY") {
                j += 1;
            }
            let Some((table, mut end)) = self.qualified_name(j) else {
                break;
            };
            // MySQL: `DELETE o.* FROM orders o`.
            if matches!(self.toks.get(end), Some(Tok::Dot)) && matches!(self.toks.get(end + 1), Some(Tok::Star)) {
                end += 2;
            }
            let (alias, after) = self.alias(end);
            targets.push((table, j, alias));
            j = after;
            if !matches!(self.toks.get(j), Some(Tok::Comma)) {
                break;
            }
            j += 1;
        }
        let is_listed = !has_from && is_word(self.toks.get(j), "FROM");
        if targets.is_empty() || !has_from && !is_listed && !is_delete_without_from(self.toks, targets[0].1) {
            return if has_from { j } else { start };
        }
        for (table, at, alias) in targets {
            self.target(table, at, alias, is_listed);
        }
        match is_word(self.toks.get(j), "USING") {
            true => self.table_list(j + 1, false),
            false => j,
        }
    }

    /// `MERGE INTO t AS a USING u AS b ON ... WHEN MATCHED THEN UPDATE SET ...`.
    /// What it does to the table is a write, whatever follows.
    fn merge(&mut self, start: usize) -> usize {
        let mut j = skip_modifiers(self.toks, start, &["INTO", "ONLY"]);
        if is_word(self.toks.get(j), "INTO") {
            j += 1;
        }
        let Some((table, end)) = self.qualified_name(j) else {
            return start;
        };
        let (alias, after) = self.alias(end);
        let after = self.behind_hole(after);
        if !is_word(self.toks.get(after), "USING") {
            return start;
        }
        // Only a name that is a part of the query can stand for another table here.
        let alias = alias.or_else(|| Some(table.name.to_lowercase()));
        self.target(table, j, alias, false);
        self.table_ref(after + 1, false)
    }

    /// `TRUNCATE [TABLE] a, b`: it takes the rows away, which is a write.
    fn truncate(&mut self, start: usize) -> usize {
        let is_table = is_word(self.toks.get(start), "TABLE");
        let starts = truncated(self.toks, start + usize::from(is_table)).unwrap_or_default();
        for at in starts {
            if let Some((table, _)) = self.qualified_name(at) {
                self.add(table, at, true);
            }
        }
        start
    }

    /// Adds the table that a statement changes. `listed`: it is named once more
    /// behind `FROM`.
    fn target(&mut self, table: TableName, at: usize, alias: Option<String>, listed: bool) {
        if let Meaning::Part(definition) = self.meaning(&table, at) {
            return self.write_through(definition);
        }
        let can_be_alias = alias.is_none() && !table.qualified;
        let name = alias.unwrap_or_else(|| last_part(&table.name).to_lowercase());
        let Some(found) = self.add(table, at, true) else { return };
        let Some(statement) = self.statements.last_mut() else {
            return;
        };
        if can_be_alias {
            statement.targets.push(Target { found, listed });
        }
        // `DELETE o FROM orders o`: the list behind `FROM` says what `o` is.
        if !listed {
            statement.names.push((name, Some(found)));
        }
    }

    /// SQL Server changes a table through a part of the query that reads it
    /// (`WITH d AS (SELECT ... FROM orders) DELETE FROM d`). Others look for a table
    /// of that name, so this is never sure.
    fn write_through(&mut self, definition: usize) {
        let Definition { open, close, .. } = self.with.definitions[definition];
        let is_inside = |f: &&Found| open < f.at && f.at < close && !f.used.write;
        let mut inside = self.found.iter().filter(is_inside);
        let Some(only) = inside
            .next()
            .filter(|first| inside.all(|f| f.used.name == first.used.name))
        else {
            return;
        };
        let (used, at) = (
            TableUse {
                name: only.used.name.clone(),
                write: true,
                known: false,
            },
            only.at,
        );
        self.found.push(Found {
            used,
            at,
            is_left_out: false,
        });
    }

    /// Finds out which tables an `UPDATE` of several changes, from the `SET` in
    /// front of `start`: those in front of the columns.
    fn assign(&mut self, start: usize) -> usize {
        let Some(statement) = self.statements.last_mut().filter(|s| s.several) else {
            return start;
        };
        statement.several = false;
        let Some(first) = statement.names.first().and_then(|(_, found)| *found) else {
            return start;
        };
        let names = std::mem::take(&mut statement.names);
        let mut written: Vec<usize> = Vec::new();
        let mut is_open = false;
        for table in self.assigned(start) {
            let of = table.and_then(|t| names.iter().find(|(name, _)| *name == t)?.1);
            match of {
                Some(found) => written.push(found),
                None => is_open = true,
            }
        }
        for (_, found) in &names {
            if let Some(found) = found {
                self.found[*found].used.write = written.contains(found);
            }
        }
        // `UPDATE a JOIN b ... SET state = 1`: one of them has the column.
        if is_open && !written.contains(&first) {
            self.found[first].used.write = true;
            self.found[first].used.known = false;
        }
        if let Some(statement) = self.statements.last_mut() {
            statement.names = names;
        }
        start
    }

    /// The table in front of each column that is set from `j` on, in small
    /// letters; `None` where none is written.
    fn assigned(&self, mut j: usize) -> Vec<Option<String>> {
        let mut tables = Vec::new();
        let mut is_column = true;
        while let Some(tok) = self.toks.get(j) {
            match tok {
                Tok::Close => break,
                Tok::Open => j = self.parentheses.closes[j],
                Tok::Comma => is_column = true,
                Tok::Word(_) if is_any_word(Some(tok), &["WHERE", "ORDER", "LIMIT", "FROM", "RETURNING"]) => break,
                Tok::Word(_) | Tok::Quoted(_) if is_column => {
                    is_column = false;
                    let Some((column, end)) = self.qualified_name(j) else {
                        break;
                    };
                    let table = column.name.rsplit('.').nth(1);
                    tables.push(table.map(str::to_lowercase));
                    j = end;
                    continue;
                }
                _ => {}
            }
            j += 1;
        }
        tables
    }

    /// Gives each target of the statement that ends here the table it is the
    /// alias of.
    fn settle(&mut self) {
        let Some(statement) = self.statements.last_mut() else {
            return;
        };
        let targets = std::mem::take(&mut statement.targets);
        let names = std::mem::take(&mut statement.names);
        for Target { found: target, listed } in targets {
            let name = self.found[target].used.name.to_lowercase();
            let other = names.iter().find(|(n, found)| *n == name && *found != Some(target));
            match other {
                // The same table, named where its rows are chosen: no read of its own.
                Some((_, Some(table))) => {
                    let TableUse { name, known, .. } = self.found[*table].used.clone();
                    self.found[target].used = TableUse {
                        name,
                        write: true,
                        known,
                    };
                    self.found[*table].is_left_out = true;
                }
                // The alias of a subquery.
                Some((_, None)) => self.found[target].is_left_out = true,
                None => self.found[target].is_left_out |= listed,
            }
        }
    }

    /// After a `)`: a parenthesis in a table list may be followed by more tables.
    fn close(&mut self, after: usize) -> usize {
        // A `)` without a `(`: what is behind it still belongs to the statement.
        if self.stack.len() < 2 {
            return after;
        }
        let Some(Frame { list: Some(write), .. }) = self.leave() else {
            return after;
        };
        let (alias, j) = self.alias(after);
        if let (Some(alias), Some(statement)) = (alias, self.statements.last_mut()) {
            statement.names.push((alias, None));
        }
        if matches!(self.toks.get(j), Some(Tok::Comma)) {
            self.table_list(j + 1, write)
        } else {
            j
        }
    }

    /// Comma-separated table references starting at `j`.
    fn table_list(&mut self, mut j: usize, write: bool) -> usize {
        loop {
            j = self.table_ref(j, write);
            if !matches!(self.toks.get(j), Some(Tok::Comma)) {
                return j;
            }
            j += 1;
        }
    }

    /// One table reference at `j`: a name with an optional alias, a subquery, a
    /// parenthesized join or a table function. Returns the index to continue from.
    fn table_ref(&mut self, mut j: usize, write: bool) -> usize {
        loop {
            while is_any_word(self.toks.get(j), &["ONLY", "LATERAL"]) {
                j += 1;
            }
            if !matches!(self.toks.get(j), Some(Tok::Open)) {
                break;
            }
            let query = self.opens_query(j + 1);
            self.open(true, Some(write), query);
            j += 1;
            if query {
                return j;
            }
        }
        let Some((table, end)) = self.qualified_name(j) else {
            return j;
        };
        // A name with arguments is a table function such as `generate_series(1, 10)`.
        if matches!(self.toks.get(end), Some(Tok::Open)) {
            self.open(false, Some(write), false);
            return end + 1;
        }
        let name = last_part(&table.name).to_lowercase();
        let found = match self.is_of_row(&table) {
            true => None,
            false => self.add(table, j, write),
        };
        let (alias, after) = self.alias(end);
        if let Some(statement) = self.statements.last_mut() {
            statement.names.push((alias.unwrap_or(name), found));
        }
        after
    }

    /// `FROM orders o, o.items`: a list kept in each row of `orders` (BigQuery,
    /// Oracle), and no table `items` in a schema `o`.
    fn is_of_row(&self, table: &TableName) -> bool {
        let first = table.name.split_once('.').map(|(first, _)| first.to_lowercase());
        let mut names = self.statements.iter().flat_map(|s| &s.names);
        first.is_some_and(|first| names.any(|(name, _)| *name == first))
    }

    /// `schema.table` at `j`, and the index after it.
    fn qualified_name(&self, j: usize) -> Option<(TableName, usize)> {
        let (mut name, mut quoted) = match self.toks.get(j)? {
            Tok::Word(w) if !is_keyword(w) => (w.clone(), false),
            Tok::Quoted(q) if !q.is_empty() => (q.clone(), true),
            _ => return None,
        };
        let mut end = j + 1;
        let mut before: Vec<String> = Vec::new();
        while matches!(self.toks.get(end), Some(Tok::Dot)) {
            let schema = name.clone();
            match self.toks.get(end + 1) {
                Some(Tok::Word(w)) => (name, quoted) = (w.clone(), false),
                Some(Tok::Quoted(q)) if !q.is_empty() => (name, quoted) = (q.clone(), true),
                // `shop.%s`: the name itself is the placeholder.
                Some(Tok::Other) => (name, quoted) = (HOLE_PREFIX.to_string(), false),
                _ => break,
            }
            before.push(schema);
            end += 2;
        }
        let qualified = !before.is_empty();
        let in_unknown_schema = before.iter().any(|part| is_hole(part));
        // The whole name is a variable then, and its value says the schema.
        if qualified && !in_unknown_schema && !is_hole(&name) {
            before.push(name);
            name = before.join(".");
        }
        Some((
            TableName {
                name,
                quoted,
                qualified,
                in_unknown_schema,
            },
            end,
        ))
    }

    fn skip_alias(&self, j: usize) -> usize {
        self.alias(j).1
    }

    /// `AS alias` or a bare alias at `j` in small letters, when there is one, and
    /// the index after it, after the names it gives to columns (`v (id, state)`)
    /// and after the hint of SQL Server (`WITH (NOLOCK)`).
    fn alias(&self, mut j: usize) -> (Option<String>, usize) {
        let toks = self.toks;
        let mut alias = None;
        if is_word(toks.get(j), "AS") {
            j += 1;
        }
        match toks.get(j) {
            // `FROM orders {filter}`: as likely the rest of the statement as a name.
            Some(Tok::Word(w)) if is_hole(w) && !is_word(toks.get(j - 1), "AS") => {}
            Some(Tok::Word(w)) if !is_keyword(w) => alias = Some(w.to_lowercase()),
            Some(Tok::Quoted(q)) => alias = Some(q.to_lowercase()),
            _ => {}
        }
        if alias.is_some() {
            j += 1;
            if matches!(toks.get(j), Some(Tok::Open)) {
                j = self.parentheses.closes[j] + 1;
            }
        }
        if is_word(toks.get(j), "WITH") && matches!(toks.get(j + 1), Some(Tok::Open)) {
            j = self.parentheses.closes[j + 1] + 1;
        }
        (alias, j)
    }

    /// The index after the placeholder at `j`, or `j` when there is none.
    fn behind_hole(&self, j: usize) -> usize {
        match self.toks.get(j) {
            Some(Tok::Word(w)) if is_hole(w) => j + 1,
            _ => j,
        }
    }

    /// What `table`, named at the token `at`, is there.
    fn meaning(&self, table: &TableName, at: usize) -> Meaning {
        if table.qualified {
            return Meaning::Table;
        }
        let of_name = self.defined.get(&table.name.to_lowercase());
        for &definition in of_name.into_iter().flatten().rev() {
            let Definition {
                open,
                close,
                union,
                recursive,
                ..
            } = self.with.definitions[definition];
            if recursive || at > close {
                return Meaning::Part(definition);
            }
            // Behind it in the same `WITH`. SQLite lets the name hold here too.
            if at < open {
                return Meaning::Either;
            }
            // In its own body, where the part behind `UNION` reads what is there so
            // far, also where nobody writes `RECURSIVE` (SQL Server). In front of
            // it the name is that of the table, or of a part further out.
            if union.is_some_and(|union| at > union) {
                return Meaning::Part(definition);
            }
        }
        Meaning::Table
    }

    /// Adds a table. Returns its place in [`Scan::found`], or `None` for what is
    /// no table of the repository.
    fn add(&mut self, table: TableName, at: usize, write: bool) -> Option<usize> {
        let is_either = match self.meaning(&table, at) {
            Meaning::Part(_) if !write => return None,
            Meaning::Either => true,
            Meaning::Part(_) | Meaning::Table => false,
        };
        let TableName {
            name,
            quoted,
            qualified,
            in_unknown_schema,
        } = table;
        let lower = name.to_lowercase();
        if !quoted && PROSE.contains(&last_part(&lower)) {
            self.prose = true;
            return None;
        }
        if is_of_product(&lower) {
            return None;
        }
        self.found.push(Found {
            used: TableUse {
                name,
                write,
                known: !in_unknown_schema && !is_either && (qualified || !self.with.open),
            },
            at,
            is_left_out: false,
        });
        Some(self.found.len() - 1)
    }
}

// ---------------------------------------------------------------------------
// String templates
// ---------------------------------------------------------------------------

/// One piece of a string as written in the source: literal text, or an
/// interpolated expression (`{x}` in an f-string, `${x}` in a template string,
/// a non-string operand of `+`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Piece {
    Text(String),
    /// Source text of the expression.
    Hole(String),
}

/// Appends literal text, merging it into a preceding text piece.
pub(crate) fn push_text(pieces: &mut Vec<Piece>, text: &str) {
    if text.is_empty() {
        return;
    }
    match pieces.last_mut() {
        Some(Piece::Text(t)) => t.push_str(text),
        _ => pieces.push(Piece::Text(text.to_string())),
    }
}

/// The string with every interpolation written as a `${expr}` hole, which is the
/// form `argus_core::normalize_route` understands.
pub(crate) fn template_key(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Hole(e) => {
                out.push_str("${");
                out.push_str(e);
                out.push('}');
            }
        }
    }
    out
}

/// The text when the string has no interpolation.
pub(crate) fn plain_text(pieces: &[Piece]) -> Option<String> {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Hole(_) => return None,
        }
    }
    Some(out)
}

/// A table named by SQL text that may contain interpolations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SqlRef {
    /// The table name; empty when the name is an interpolation (see `hole`).
    pub table: String,
    pub write: bool,
    /// Index into the pieces of the interpolation that stands for the table name.
    pub hole: Option<usize>,
    /// False when the text does not say which table this is: a variable holds its
    /// schema, or a part of its `WITH`, which may define the name.
    pub known: bool,
}

const HOLE_PREFIX: &str = "__argus_hole_";

/// True for the word that stands for an interpolation, alone or with text around it.
/// Whether a hole has a `.` and a name behind it: `{schema}.books`.
pub(crate) fn is_in_front(pieces: &[Piece], hole: usize) -> bool {
    let Some(Piece::Text(after)) = pieces.get(hole + 1) else {
        return false;
    };
    let after = after.strip_prefix(['"', '`', ']']).unwrap_or(after);
    match after.strip_prefix('.').map(|rest| rest.chars().next()) {
        Some(Some(first)) => first.is_alphabetic() || matches!(first, '_' | '"' | '`' | '['),
        Some(None) => matches!(pieces.get(hole + 2), Some(Piece::Hole(_))),
        None => false,
    }
}

/// Whether the first word of a text is in capital letters: `SELECT`.
pub(crate) fn is_shouted(pieces: &[Piece]) -> bool {
    let Some(Piece::Text(text)) = pieces.first() else {
        return false;
    };
    let text = text.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
    let mut letters = text.chars().take_while(|c| c.is_alphabetic()).peekable();
    letters.peek().is_some() && letters.all(char::is_uppercase)
}

fn is_hole(word: &str) -> bool {
    word.contains(HOLE_PREFIX)
}

/// Runs [`sql_tables`] over a string with interpolations. An interpolated value
/// (`WHERE id = {order_id}`) does not matter; an interpolated table name is
/// reported through `hole` so the caller can decide whether it knows the value.
/// A name that is only partly interpolated (`orders_{year}`) is dropped.
pub(crate) fn sql_refs(pieces: &[Piece]) -> Vec<SqlRef> {
    let mut sql = String::new();
    for (i, p) in pieces.iter().enumerate() {
        match p {
            Piece::Text(t) => sql.push_str(t),
            Piece::Hole(_) => sql.push_str(&format!("{HOLE_PREFIX}{i}__")),
        }
    }
    let mut out = Vec::new();
    for TableUse {
        name: table,
        write,
        known,
    } in table_uses(&sql)
    {
        let hole = table
            .strip_prefix(HOLE_PREFIX)
            .and_then(|r| r.strip_suffix("__"))
            .and_then(|n| n.parse::<usize>().ok());
        if hole.is_some() {
            out.push(SqlRef {
                table: String::new(),
                write,
                hole,
                known,
            });
        } else if !is_hole(&table) {
            out.push(SqlRef {
                table,
                write,
                hole: None,
                known,
            });
        }
    }
    out
}

/// The table in a name held by a constant (`"orders"`, `"auth.users"`), with its
/// schema when one is written, or `None` when the text is not a plain table name.
pub(crate) fn table_name(text: &str) -> Option<String> {
    let parts = text.trim().split('.').map(|part| {
        let part = part.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'));
        let is_name = !part.is_empty()
            && !starts_with_digit(part)
            && part.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
        is_name.then_some(part)
    });
    Some(parts.collect::<Option<Vec<&str>>>()?.join("."))
}

// ---------------------------------------------------------------------------
// URLs and routes
// ---------------------------------------------------------------------------

/// How much a string looks like the target of an HTTP call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlShape {
    /// `http://host/path`: an HTTP call whatever the receiver is called.
    Absolute,
    /// `/path` or `${BASE}/path`: only convincing on an HTTP client object.
    Path,
}

/// Classifies a key built by [`template_key`]; `None` when it is neither a URL nor a path.
pub(crate) fn url_shape(key: &str) -> Option<UrlShape> {
    let k = key.trim();
    let lower = k.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(UrlShape::Absolute);
    }
    if k.starts_with('/') && !k.starts_with("//") {
        return Some(UrlShape::Path);
    }
    // A leading hole is a base URL when a path follows it.
    if k.starts_with("${") {
        let end = k.find('}')?;
        if k[end + 1..].starts_with('/') {
            return Some(UrlShape::Path);
        }
    }
    None
}

/// Joins a router or controller prefix and a route.
pub(crate) fn join_route(prefix: &str, route: &str) -> String {
    let p = prefix.trim_end_matches('/');
    if route.is_empty() {
        return if p.is_empty() { "/".to_string() } else { p.to_string() };
    }
    if p.is_empty() || route.starts_with('/') {
        format!("{p}{route}")
    } else {
        format!("{p}/{route}")
    }
}

// ---------------------------------------------------------------------------
// Fact records
// ---------------------------------------------------------------------------

/// Builds a fact with its stable id. `lines` is the first and last line of the evidence.
pub(crate) fn fact_site(
    path: &str,
    symbol_id: &str,
    kind: &str,
    key: &str,
    detail: &str,
    lines: (i64, i64),
    literal: bool,
) -> FactSite {
    FactSite {
        id: stable_id(&["fact", path, symbol_id, kind, key, detail, &lines.0.to_string()]),
        symbol_id: symbol_id.to_string(),
        file_path: path.to_string(),
        kind: kind.to_string(),
        key: key.to_string(),
        detail: detail.to_string(),
        line: lines.0,
        end_line: lines.1,
        literal,
        target: String::new(),
    }
}

/// [`fact_site`] about another symbol too (see `FactSite::target`).
pub(crate) fn fact_about(target: &str, mut fact: FactSite) -> FactSite {
    if !target.is_empty() {
        fact.id = stable_id(&[&fact.id, target]);
        fact.target = target.to_string();
    }
    fact
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(sql: &str) -> Vec<(String, bool)> {
        sql_tables(sql)
    }

    fn t(name: &str, write: bool) -> (String, bool) {
        (name.to_string(), write)
    }

    #[test]
    fn select_from_reads_the_table() {
        assert_eq!(
            tables("SELECT id, total FROM orders WHERE id = %s"),
            vec![t("orders", false)]
        );
        assert_eq!(
            tables("  \n  select * from orders o order by o.id limit 5"),
            vec![t("orders", false)]
        );
    }

    #[test]
    fn select_from_a_comma_list_reads_every_table() {
        assert_eq!(
            tables("SELECT * FROM orders o, customers AS c WHERE o.customer_id = c.id"),
            vec![t("orders", false), t("customers", false)]
        );
    }

    #[test]
    fn join_reads_the_joined_table() {
        assert_eq!(
            tables("SELECT o.id FROM orders o LEFT OUTER JOIN customers c ON c.id = o.customer_id INNER JOIN items i USING (order_id)"),
            vec![t("orders", false), t("customers", false), t("items", false)]
        );
    }

    #[test]
    fn insert_into_writes_the_table() {
        assert_eq!(
            tables("INSERT INTO orders (customer_id, total) VALUES (%s, %s) RETURNING id"),
            vec![t("orders", true)]
        );
        assert_eq!(
            tables("insert or replace into cache values (?, ?)"),
            vec![t("cache", true)]
        );
    }

    #[test]
    fn insert_select_writes_one_table_and_reads_the_other() {
        assert_eq!(
            tables("INSERT INTO archive (id) SELECT id FROM orders WHERE created < now()"),
            vec![t("archive", true), t("orders", false)]
        );
    }

    #[test]
    fn update_writes_the_table() {
        assert_eq!(
            tables("UPDATE orders SET status = 'paid' WHERE id = :id"),
            vec![t("orders", true)]
        );
        assert_eq!(tables("update orders as o set total = 0"), vec![t("orders", true)]);
    }

    #[test]
    fn update_without_a_target_is_not_a_table() {
        // Upsert and row locking use the word UPDATE without naming a table.
        assert_eq!(
            tables("INSERT INTO orders (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET total = excluded.total"),
            vec![t("orders", true)]
        );
        assert_eq!(
            tables("SELECT id FROM orders WHERE id = 1 FOR UPDATE"),
            vec![t("orders", false)]
        );
        assert_eq!(
            tables("SELECT id FROM orders FOR UPDATE OF orders SKIP LOCKED"),
            vec![t("orders", false)]
        );
    }

    #[test]
    fn delete_from_writes_the_table() {
        assert_eq!(tables("DELETE FROM orders WHERE id = ?"), vec![t("orders", true)]);
        assert_eq!(tables("Delete From sessions"), vec![t("sessions", true)]);
    }

    #[test]
    fn keywords_match_in_any_case() {
        assert_eq!(
            tables("sElEcT * fRoM Orders jOiN Customers on 1 = 1"),
            vec![t("Orders", false), t("Customers", false)]
        );
    }

    #[test]
    fn a_name_keeps_the_schema_that_is_written() {
        assert_eq!(tables("SELECT * FROM public.orders"), vec![t("public.orders", false)]);
        assert_eq!(
            tables("INSERT INTO shop.dbo.orders VALUES (1)"),
            vec![t("shop.dbo.orders", true)]
        );
        assert_eq!(
            tables("SELECT * FROM auth.users JOIN users ON true"),
            vec![t("auth.users", false), t("users", false)]
        );
    }

    #[test]
    fn quoted_identifiers_lose_their_quotes() {
        assert_eq!(tables("SELECT * FROM \"Orders\""), vec![t("Orders", false)]);
        assert_eq!(
            tables("SELECT * FROM `shop`.`order items`"),
            vec![t("shop.order items", false)]
        );
        assert_eq!(
            tables("UPDATE [dbo].[Orders] SET total = 0"),
            vec![t("dbo.Orders", true)]
        );
        assert_eq!(tables("DELETE FROM \"public\".\"the\""), vec![t("public.the", true)]);
        // Also a schema does not make a sentence a statement.
        assert_eq!(tables("SELECT one FROM app.the"), vec![]);
    }

    #[test]
    fn subqueries_are_searched_and_not_named() {
        assert_eq!(
            tables("SELECT * FROM (SELECT customer_id FROM orders) AS recent, customers c WHERE c.id IN (SELECT id FROM vips)"),
            vec![t("orders", false), t("customers", false), t("vips", false)]
        );
        assert_eq!(
            tables("DELETE FROM orders WHERE id IN (SELECT order_id FROM refunds)"),
            vec![t("orders", true), t("refunds", false)]
        );
    }

    #[test]
    fn cte_names_are_not_tables() {
        let sql = "WITH recent AS (SELECT * FROM orders), big (id) AS (SELECT id FROM recent) \
                   SELECT * FROM big JOIN customers ON customers.id = big.id";
        assert_eq!(tables(sql), vec![t("orders", false), t("customers", false)]);
        assert_eq!(
            tables("WITH gone AS (DELETE FROM orders RETURNING id) INSERT INTO audit SELECT id FROM gone"),
            vec![t("orders", true), t("audit", true)]
        );
    }

    #[test]
    fn from_inside_a_function_call_is_not_a_table() {
        assert_eq!(
            tables("SELECT EXTRACT(year FROM created_at), SUBSTRING(name FROM 1 FOR 3) FROM orders WHERE a IS DISTINCT FROM b"),
            vec![t("orders", false)]
        );
        assert_eq!(
            tables("SELECT n FROM generate_series(1, 3) AS n, orders"),
            vec![t("orders", false)]
        );
    }

    #[test]
    fn several_statements_are_split_at_semicolons() {
        assert_eq!(
            tables("SELECT 1 FROM t1; UPDATE t2 SET x = 1; nonsense from t3; DELETE FROM t4;"),
            vec![t("t1", false), t("t2", true), t("t4", true)]
        );
    }

    #[test]
    fn comments_and_string_literals_are_skipped() {
        let sql = "SELECT * -- not from here\n FROM orders /* nor from there */ WHERE note = 'copied from backup'";
        assert_eq!(tables(sql), vec![t("orders", false)]);
    }

    #[test]
    fn a_table_is_reported_once_per_access() {
        assert_eq!(
            tables("SELECT * FROM orders a JOIN orders b ON a.id = b.parent; UPDATE orders SET x = 1"),
            vec![t("orders", false), t("orders", true)]
        );
    }

    #[test]
    fn placeholders_are_not_tables() {
        assert_eq!(tables("SELECT * FROM %s WHERE id = %s"), vec![]);
        assert_eq!(tables("SELECT * FROM {table}"), vec![]);
        assert_eq!(tables("DELETE FROM ?"), vec![]);
        assert_eq!(tables("SELECT * FROM \"{0}\" WHERE id = \"%s\""), vec![]);
    }

    /// The tables of one statement as `w orders, r customers`; `?` behind one that
    /// the text leaves open.
    fn said(sql: &str) -> String {
        let used = table_uses(sql).into_iter().filter(|u| !is_hole(&u.name));
        let rows = used.map(|u| {
            let (how, open) = (if u.write { "w" } else { "r" }, if u.known { "" } else { "?" });
            format!("{how} {}{open}", u.name)
        });
        rows.collect::<Vec<_>>().join(", ")
    }

    #[test]
    fn an_update_or_delete_of_an_alias_changes_the_table_behind_it() {
        for (sql, wanted) in [
            (
                "UPDATE o SET o.state = 2 FROM orders o JOIN customers c ON c.id = o.id",
                "w orders, r customers",
            ),
            (
                "update o set state = 2 from customers as c, shop.orders as o where c.id = o.id",
                "w shop.orders, r customers",
            ),
            ("UPDATE TOP (10) o SET state = 2 FROM orders o", "w orders"),
            (
                "UPDATE o WITH (ROWLOCK) SET state = 2 FROM [dbo].[orders] AS o WITH (NOLOCK), customers c",
                "w dbo.orders, r customers",
            ),
            ("DELETE FROM o USING orders AS o WHERE o.id = 1", "w orders"),
            (
                "DELETE o FROM orders o JOIN customers c ON c.id = o.id",
                "w orders, r customers",
            ),
            (
                "DELETE FROM o FROM orders o JOIN customers c ON c.id = o.id",
                "w orders, r customers",
            ),
            (
                "DELETE o, c.* FROM orders o JOIN customers c ON c.id = o.id JOIN regions",
                "w orders, w customers, r regions",
            ),
            // The table itself, with an alias of its own or without one.
            ("UPDATE orders SET total = 1 FROM refunds r", "w orders, r refunds"),
            (
                "UPDATE orders AS o SET total = 1 FROM refunds o2",
                "w orders, r refunds",
            ),
            (
                "DELETE FROM orders o USING customers c WHERE c.id = o.id",
                "w orders, r customers",
            ),
            (
                "DELETE FROM orders WHERE id IN (SELECT o.id FROM archive orders)",
                "w orders, r archive",
            ),
            // A second use of the table is a read, its own row is none.
            (
                "UPDATE o SET n = p.n FROM orders o JOIN orders p ON p.id = o.parent",
                "w orders, r orders",
            ),
            ("UPDATE o SET n = 1 FROM (SELECT * FROM orders) o", "r orders"),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
        // What the alias stands for can be a variable.
        let pieces = [
            Piece::Text("UPDATE o SET state = 2 FROM ".into()),
            Piece::Hole("TABLE".into()),
            Piece::Text(" o".into()),
        ];
        let refs = sql_refs(&pieces);
        assert_eq!(refs.len(), 1);
        assert_eq!((refs[0].hole, refs[0].write), (Some(1), true));
    }

    #[test]
    fn the_columns_say_which_of_several_tables_an_update_changes() {
        for (sql, wanted) in [
            (
                "UPDATE orders o JOIN customers c ON c.id = o.id SET o.state = 1",
                "w orders, r customers",
            ),
            (
                "UPDATE orders o JOIN customers c ON c.id = o.id SET c.state = 1",
                "r orders, w customers",
            ),
            (
                "UPDATE orders, customers c SET orders.state = (SELECT max(id) FROM x), c.n = 2 WHERE c.id = 1",
                "w orders, w customers, r x",
            ),
            // One of the two has the column.
            (
                "UPDATE orders o INNER JOIN customers c ON c.id = o.id SET state = 1",
                "w orders?, r customers",
            ),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
    }

    #[test]
    fn every_statement_that_changes_rows_is_a_write() {
        for (sql, wanted) in [
            (
                "MERGE INTO orders AS t USING customers AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET state = 1 \
                 WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id) WHEN NOT MATCHED BY SOURCE THEN DELETE",
                "w orders, r customers",
            ),
            (
                "merge shop.orders with (holdlock) using (select id from customers) s on s.id = orders.id \
                 when matched then delete",
                "w shop.orders, r customers",
            ),
            ("TRUNCATE orders", "w orders"),
            (
                "truncate table only orders, shop.customers restart identity cascade",
                "w orders, w shop.customers",
            ),
            ("DELETE orders WHERE id = 1", "w orders"),
            ("delete shop.orders where id = @id", "w shop.orders"),
            ("INSERT orders (id) VALUES (1)", "w orders"),
            (
                "insert orders select id from customers where id > 3",
                "w orders, r customers",
            ),
            (
                "INSERT TOP (5) INTO orders SELECT id FROM customers",
                "w orders, r customers",
            ),
            ("UPDATE OR IGNORE orders SET id = 1", "w orders"),
            (
                "DELETE FROM orders USING customers, regions r WHERE customers.id = orders.id",
                "w orders, r customers, r regions",
            ),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
        for text in [
            "delete orders",
            "DELETE orders",
            "insert coins",
            "Truncate table rows that are too long",
            "truncate orders",
            "TRUNCATE the text",
            "merge orders using the new rule",
            "Merge into main using squash, on green, when matched",
            "SELECT replace(name, 'a', 'b'), truncate(total, 2) FROM orders",
        ] {
            let wanted = if text.contains("FROM orders") { "r orders" } else { "" };
            assert_eq!(said(text), wanted, "{text}");
        }
    }

    #[test]
    fn a_part_of_a_query_hides_a_table_only_where_its_name_holds() {
        for (sql, wanted) in [
            // SQLite says of this one that it reads both.
            (
                "SELECT * FROM orders WHERE id IN (WITH orders AS (SELECT id FROM raw_orders) SELECT id FROM orders)",
                "r orders, r raw_orders",
            ),
            (
                "SELECT * FROM (WITH orders AS (SELECT id FROM raw_orders) SELECT id FROM orders) x JOIN orders ON true",
                "r raw_orders, r orders",
            ),
            ("WITH orders AS (SELECT * FROM orders WHERE open) SELECT * FROM orders", "r orders"),
            (
                "WITH a AS (SELECT * FROM b), b AS (SELECT 1) SELECT * FROM a JOIN b ON true",
                "r b?",
            ),
            ("WITH RECURSIVE a AS (SELECT * FROM b), b AS (SELECT 1) SELECT * FROM a", ""),
            // SQL Server has no word `RECURSIVE`: what reads the name stands behind `UNION`.
            (
                "WITH tree AS (SELECT id FROM nodes UNION ALL SELECT n.id FROM nodes n JOIN tree t ON t.id = n.up) \
                 SELECT * FROM tree",
                "r nodes",
            ),
            (
                "WITH a AS (WITH a AS (SELECT 1 FROM t) SELECT * FROM a) SELECT * FROM a",
                "r t",
            ),
            // An `INSERT` and a name with a schema are about the table.
            ("WITH orders AS (SELECT 1) INSERT INTO orders SELECT * FROM orders", "w orders?"),
            // SQL Server deletes the rows of `orders` here.
            (
                "WITH d AS (SELECT id, row_number() OVER (PARTITION BY n ORDER BY id) AS at FROM orders) DELETE FROM d WHERE at > 1",
                "r orders, w orders?",
            ),
            (
                "WITH d AS (SELECT a.id FROM orders a JOIN customers c ON true) UPDATE d SET id = 1",
                "r orders, r customers",
            ),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
    }

    #[test]
    fn joins_in_parentheses_are_read_however_deep_they_stand() {
        assert_eq!(
            said("SELECT * FROM ((orders o JOIN customers c ON c.id = o.id) JOIN regions r ON true), vips"),
            "r orders, r customers, r regions, r vips"
        );
        assert_eq!(
            said("SELECT * FROM ((SELECT id FROM orders) UNION (SELECT id FROM customers)) x, vips v (id), regions"),
            "r orders, r customers, r vips, r regions"
        );
        let deep = format!("SELECT * FROM {}orders{}", "(".repeat(50_000), ")".repeat(50_000));
        assert_eq!(said(&deep), "r orders");
        let deep = format!(
            "{}SELECT * FROM orders",
            "SELECT * FROM (WITH orders AS (".repeat(20_000)
        );
        assert_eq!(said(&deep), "r orders");
    }

    #[test]
    fn a_comma_behind_the_condition_of_a_join_is_followed_by_a_table() {
        for (sql, wanted) in [
            (
                "SELECT a, b FROM orders o JOIN customers c ON c.id = o.id, regions r WHERE r.id IN (1, 2) ORDER BY a, b",
                "r orders, r customers, r regions",
            ),
            (
                "SELECT * FROM (orders o JOIN customers c ON f(c.id, 1) = o.id, regions) ORDER BY a, b",
                "r orders, r customers, r regions",
            ),
            (
                "SELECT a FROM orders JOIN customers ON true UNION SELECT b, c FROM regions GROUP BY b, c",
                "r orders, r customers, r regions",
            ),
            ("INSERT INTO orders SELECT * FROM vips ON CONFLICT (id) DO UPDATE SET a = 1, b = 2", "w orders, r vips"),
            ("SELECT 1 FROM orders JOIN customers, regions", "r orders, r customers, r regions"),
            ("SELECT 1 FROM orders) JOIN customers ON true, regions", "r orders, r customers, r regions"),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
    }

    #[test]
    fn a_name_behind_an_alias_is_no_table() {
        for (sql, wanted) in [
            ("SELECT * FROM orders o, o.items i, i.parts", "r orders"),
            ("SELECT * FROM shop.orders, orders.items", "r shop.orders"),
            ("SELECT * FROM orders o CROSS JOIN o.items", "r orders"),
            ("SELECT * FROM (SELECT * FROM orders) n, n.items", "r orders"),
            (
                "SELECT * FROM orders O WHERE EXISTS (SELECT 1 FROM o.items)",
                "r orders",
            ),
            (
                "SELECT * FROM orders o, shop.items i, s.o",
                "r orders, r shop.items, r s.o",
            ),
        ] {
            assert_eq!(said(sql), wanted, "{sql}");
        }
    }

    #[test]
    fn behind_a_placeholder_a_comma_is_not_followed_by_a_table_for_certain() {
        let names = |before: &str, behind: &str| {
            let pieces = [
                Piece::Text(before.to_string()),
                Piece::Hole(String::new()),
                Piece::Text(behind.to_string()),
            ];
            let found = sql_refs(&pieces).into_iter();
            let said = found.map(|r| format!("{} {}", if r.write { "w" } else { "r" }, r.table));
            said.collect::<Vec<String>>().join(", ")
        };
        assert_eq!(
            names("SELECT a FROM orders JOIN vips ON x = y ", ", name"),
            "r orders, r vips"
        );
        assert_eq!(names("SELECT a FROM orders JOIN vips ", ", name"), "r orders, r vips");
        assert_eq!(names("SELECT a FROM orders ", ", name"), "r orders");
        assert_eq!(names("SELECT a FROM orders AS ", ", vips"), "r orders, r vips");
        assert_eq!(
            names("SELECT a FROM orders ", " JOIN vips ON x = y"),
            "r orders, r vips"
        );
        assert_eq!(names("UPDATE orders ", " SET a = 1"), "w orders");
        assert_eq!(names("DELETE FROM orders ", ""), "w orders");
        assert_eq!(
            names("MERGE INTO orders ", " USING vips ON x = y WHEN MATCHED THEN DELETE"),
            "w orders, r vips"
        );
        assert_eq!(names("INSERT INTO orders ", " SELECT * FROM vips"), "w orders, r vips");
    }

    #[test]
    fn a_name_with_a_placeholder_in_it_is_no_table() {
        for sql in [
            "SELECT * FROM events%s",
            "SELECT * FROM events_%(part)s WHERE id = 1",
            "DELETE FROM events{}",
            "INSERT INTO events_{0}_old VALUES (1)",
            "UPDATE events_{part:04d} SET id = 1",
            "SELECT * FROM shop.events%05d",
            "SELECT * FROM shop.%s",
            "SELECT * FROM shop.{}",
            "TRUNCATE events%s",
        ] {
            assert_eq!(said(sql), "", "{sql}");
            assert_eq!(tables(sql), vec![], "{sql}");
        }
        assert_eq!(said("SELECT a%b, a%2 FROM events WHERE id=%s LIMIT%s"), "r events");
        assert_eq!(said("SELECT * FROM events {where} ORDER BY id"), "r events");
        assert_eq!(said("SELECT * FROM events, {a}, %s"), "r events");
    }

    #[test]
    fn prose_is_not_sql() {
        for text in [
            "The value comes from the orders table",
            "Could not load data from orders",
            "Insert a task row.",
            "Update the cache and return",
            "Select a plan from the list",
            "Delete from the queue when done",
            "Delete from cart",
            "Select from options",
            "Insert into document",
            "imported from orders into archive",
            "",
        ] {
            assert_eq!(tables(text), vec![], "{text}");
        }
    }

    #[test]
    fn capitalized_sql_with_sql_punctuation_is_still_sql() {
        // Same first words as the sentences above, but no sentence has these shapes.
        assert_eq!(tables("Delete from cart where id = %s"), vec![t("cart", true)]);
        assert_eq!(tables("Select * from options"), vec![t("options", false)]);
        assert_eq!(tables("Insert into document values (1)"), vec![t("document", true)]);
        assert_eq!(tables("Select Name From Options"), vec![t("Options", false)]);
        assert_eq!(tables("delete from cart"), vec![t("cart", true)]);
    }

    #[test]
    fn a_help_text_is_not_sql() {
        for text in [
            // The description of an HTTP route: "tags ... from other".
            "Update mutable fields on a document without re-processing its content.\n\n\
             **Tags** (`tags`): replaces the set. Use it to keep memories apart from other sessions.",
            "Update the status, then read it back from orders (or customers)",
            "Select the rows you want from orders, one per line",
            "select which plan to use from options (see below)",
            "Delete everything, or only the rows from orders",
            "Insert a row for each item (id, name) and read it from orders",
            "With tags set, results come only from documents (see below)",
            "Replace (or add) a value; it is read from settings",
            // Commands quoted in an error message.
            "Cannot change the extension: the tables hold data. You must either:\n\
             1. Re-embed all data: DELETE FROM public.units; DELETE FROM public.learnings; then restart",
            "SELECT reads rows. It takes them FROM orders",
        ] {
            assert_eq!(tables(text), vec![], "{text}");
        }
    }

    #[test]
    fn every_shape_of_a_statement_is_still_read() {
        for (sql, wanted) in [
            (
                "UPDATE shop.orders o SET total = 1 FROM refunds r",
                vec![t("shop.orders", true), t("refunds", false)],
            ),
            (
                "update only orders set total = 1 where id in (select id from vips)",
                vec![t("orders", true), t("vips", false)],
            ),
            (
                "UPDATE %s SET total = r.total FROM refunds r",
                vec![t("refunds", false)],
            ),
            (
                "UPDATE orders o JOIN refunds r ON r.id = o.id SET o.total = 0",
                vec![t("orders", true), t("refunds", false)],
            ),
            ("INSERT IGNORE INTO orders (id) VALUES (1)", vec![t("orders", true)]),
            ("insert or ignore into orders select 1", vec![t("orders", true)]),
            ("REPLACE INTO orders VALUES (1)", vec![t("orders", true)]),
            (
                "select created at time zone 'utc' as day from orders",
                vec![t("orders", false)],
            ),
            (
                "BEGIN; CREATE TEMP TABLE x (id int); INSERT INTO orders SELECT id FROM x; COMMIT",
                vec![t("orders", true), t("x", false)],
            ),
            (
                "WITH RECURSIVE tree (id) AS (SELECT id FROM nodes UNION ALL SELECT id FROM tree) SELECT * FROM tree",
                vec![t("nodes", false)],
            ),
            ("SELECT * FROM orders.", vec![t("orders", false)]),
            (
                "SELECT name FROM sqlite_master JOIN orders ON name = kind",
                vec![t("orders", false)],
            ),
            (
                "SELECT 1 FROM information_schema.columns, pg_class, main.sqlite_schema, pg_stat_activity, pg_notes",
                vec![t("pg_notes", false)],
            ),
        ] {
            assert_eq!(tables(sql), wanted, "{sql}");
        }
    }

    #[test]
    fn a_qualified_name_is_the_table_a_common_table_expression_is_called_after() {
        assert_eq!(
            tables("WITH orders AS (SELECT * FROM public.orders WHERE open) SELECT * FROM orders"),
            vec![t("public.orders", false)]
        );
    }

    /// The tables of a template written with `{x}` for a hole, and whether the
    /// text says by itself that they are tables.
    fn known(template: &str) -> Vec<(String, bool)> {
        let mut pieces = Vec::new();
        for (i, part) in template.split(['{', '}']).enumerate() {
            if i % 2 == 0 {
                push_text(&mut pieces, part);
            } else {
                pieces.push(Piece::Hole(part.to_string()));
            }
        }
        sql_refs(&pieces).into_iter().map(|r| (r.table, r.known)).collect()
    }

    #[test]
    fn a_table_is_not_known_when_a_variable_holds_common_table_expressions() {
        // `semantic_expanded` is defined in the variable, for all the text says.
        assert_eq!(
            known("WITH {cte}, {more} SELECT * FROM semantic_expanded UNION ALL SELECT * FROM orders"),
            [("semantic_expanded".to_string(), false), ("orders".to_string(), false)]
        );
        assert_eq!(
            known("WITH recent AS (SELECT 1), {more} SELECT * FROM recent JOIN orders ON true"),
            [("orders".to_string(), false)]
        );
        // A name with its schema is a table, whatever the variable holds.
        assert_eq!(
            known("WITH {cte} SELECT * FROM shop.orders"),
            [("shop.orders".to_string(), true)]
        );
        // No part of these is missing.
        assert_eq!(
            known("WITH {name} AS (SELECT * FROM orders) SELECT * FROM customers WHERE id = {id}"),
            [("orders".to_string(), true), ("customers".to_string(), true)]
        );
        assert_eq!(
            known("SELECT * FROM orders WHERE {where}"),
            [("orders".to_string(), true)]
        );
        // `ve` is defined here, though its body is a variable.
        assert_eq!(
            known("WITH ve AS ({mentions}), pairs AS (SELECT * FROM ve) SELECT * FROM pairs JOIN orders ON true"),
            [("orders".to_string(), true)]
        );
    }

    #[test]
    fn interpolated_sql_separates_values_from_table_names() {
        let value = [
            Piece::Text("SELECT * FROM orders WHERE id = ".into()),
            Piece::Hole("order_id".into()),
        ];
        assert_eq!(
            sql_refs(&value),
            vec![SqlRef {
                table: "orders".into(),
                write: false,
                hole: None,
                known: true
            }]
        );

        let table = [
            Piece::Text("DELETE FROM ".into()),
            Piece::Hole("TABLE".into()),
            Piece::Text(" WHERE id = 1".into()),
        ];
        assert_eq!(
            sql_refs(&table),
            vec![SqlRef {
                table: String::new(),
                write: true,
                hole: Some(1),
                known: true
            }]
        );

        let partial = [Piece::Text("SELECT * FROM orders_".into()), Piece::Hole("year".into())];
        assert_eq!(sql_refs(&partial), vec![]);

        let schema = [
            Piece::Text("SELECT * FROM ".into()),
            Piece::Hole("schema".into()),
            Piece::Text(".orders".into()),
        ];
        assert_eq!(
            sql_refs(&schema),
            vec![SqlRef {
                table: "orders".into(),
                write: false,
                hole: None,
                // Which of the tables called `orders` is not said.
                known: false
            }]
        );

        // The value can have a schema of its own, so the one here is left out.
        let table = [Piece::Text("SELECT * FROM shop.".into()), Piece::Hole("table".into())];
        assert_eq!(sql_refs(&table)[0].hole, Some(1));
    }

    #[test]
    fn template_keys_mark_holes() {
        let pieces = [
            Piece::Hole("BASE".into()),
            Piece::Text("/orders/".into()),
            Piece::Hole("order_id".into()),
        ];
        assert_eq!(template_key(&pieces), "${BASE}/orders/${order_id}");
        assert_eq!(plain_text(&pieces), None);
        assert_eq!(
            plain_text(&[Piece::Text("/orders".into())]),
            Some("/orders".to_string())
        );
        assert_eq!(argus_core::normalize_route(&template_key(&pieces)), "/orders/{}");
    }

    #[test]
    fn url_shapes() {
        assert_eq!(url_shape("http://orders-api/orders"), Some(UrlShape::Absolute));
        assert_eq!(url_shape("HTTPS://host"), Some(UrlShape::Absolute));
        assert_eq!(url_shape("/orders/${id}"), Some(UrlShape::Path));
        assert_eq!(url_shape("${BASE}/orders"), Some(UrlShape::Path));
        assert_eq!(url_shape("${url}"), None);
        assert_eq!(url_shape("user_id"), None);
        assert_eq!(url_shape("os.path.exists"), None);
    }

    #[test]
    fn routes_join_with_one_slash() {
        assert_eq!(join_route("/orders", ""), "/orders");
        assert_eq!(join_route("/orders", "/{order_id}"), "/orders/{order_id}");
        assert_eq!(join_route("/orders/", "/x"), "/orders/x");
        assert_eq!(join_route("", "/x"), "/x");
        assert_eq!(join_route("", ""), "/");
        assert_eq!(join_route("orders", ":id"), "orders/:id");
    }

    #[test]
    fn table_names_from_constants() {
        assert_eq!(table_name("orders"), Some("orders".to_string()));
        assert_eq!(table_name("public.orders"), Some("public.orders".to_string()));
        assert_eq!(table_name("\"auth\".\"users\""), Some("auth.users".to_string()));
        assert_eq!(table_name("[dbo].[Orders]"), Some("dbo.Orders".to_string()));
        assert_eq!(table_name("auth."), None);
        assert_eq!(table_name("orders WHERE 1=1"), None);
        assert_eq!(table_name(""), None);
    }

    #[test]
    fn fact_ids_are_stable() {
        let a = fact_site("a.py", "sym", "db_read", "orders", "", (3, 4), true);
        assert_eq!(a.id, stable_id(&["fact", "a.py", "sym", "db_read", "orders", "", "3"]));
        assert_eq!((a.line, a.end_line, a.literal), (3, 4, true));
        assert_eq!(
            (
                a.symbol_id.as_str(),
                a.file_path.as_str(),
                a.kind.as_str(),
                a.key.as_str()
            ),
            ("sym", "a.py", "db_read", "orders")
        );
        // The line is part of the id: the same fact further down is another fact.
        assert_ne!(a.id, fact_site("a.py", "sym", "db_read", "orders", "", (5, 5), true).id);
    }
}
