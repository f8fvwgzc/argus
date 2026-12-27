//! Cypher: which node labels and relationship types a query reads and writes,
//! and what a script says about them.
//!
//! Neo4j and Memgraph, and the Cypher of Kuzu and LadybugDB with their own
//! statements for tables (`CREATE NODE TABLE`, `COPY ... FROM`). A label is the
//! table `:User` and a relationship type the table `[:FOLLOWS]`
//! ([`graph_label`], [`graph_relation`]). What the text does not write out is
//! left out: a label in a string or a parameter, and one that the program puts
//! in (`:$($label)`, `:{label}` of a format string, `:%s`).
//!
//! The language readers ask [`is_cypher`] of a string in code, and then
//! [`cypher_uses`] for what the query reads and writes, or [`cypher_schema`] for
//! what it says about the schema. A file of Cypher is all schema script.

use crate::ddl::for_each_line;
use argus_core::schema::{graph_label, graph_relation, relation_end, ColumnDef, Key, KeyKind, SchemaOp, TableDef};
use std::collections::{HashMap, HashSet};

/// Whether a text is a Cypher statement and not SQL or a sentence: its first
/// clause, behind a byte order mark, comments, the commands of cypher-shell,
/// `:auto`, `EXPLAIN`, `PROFILE`, `USE db`, `CYPHER ...` and `USING PERIODIC
/// COMMIT`, is one that only Cypher has.
///
/// * `MATCH`, `OPTIONAL MATCH`, `MERGE (`, `CREATE (` and `INSERT (`, where a
///   pattern follows (`p = (`, `p = shortestPath((`, `ALL SHORTEST (`). `Match
///   the users` and `Match (users) where possible` are sentences: a node that is
///   a word in parentheses must be named again;
/// * `CREATE` and `DROP CONSTRAINT`, and the indexes of Neo4j
///   (`CREATE [RANGE] INDEX ... FOR (n:L)`, `CREATE INDEX ON :L(p)`);
/// * `UNWIND ... AS x`, `LOAD CSV ... FROM 'file' AS row`, `FOREACH (`, `CALL {
///   MATCH`, `CALL db.labels()`, `RETURN n.name`, `RETURN 1`, `DETACH DELETE`,
///   and `SHOW INDEXES`, `SHOW CONSTRAINTS`, ... alone or with `YIELD` or
///   `WHERE`;
/// * `WITH`, when a node pattern `(x:Label` or `[:TYPE]` follows and nothing of
///   SQL does (`SELECT`, `VALUES`, a common table expression);
/// * of Kuzu and LadybugDB: `CREATE NODE TABLE`, `CREATE REL TABLE [GROUP]`,
///   `COPY Name FROM` where it is not PostgreSQL's (`FROM STDIN`, a list of
///   columns), `COPY (MATCH ...) TO`, `LOAD FROM "file"` and `CALL f() RETURN`.
///
/// SQL is never Cypher: `SELECT`, `INSERT`, `UPDATE`, `DELETE FROM`, `CREATE
/// TABLE`, `CREATE INDEX i ON t (c)`, `MERGE INTO`, `WITH x AS (SELECT ...)`.
/// Nor are sentences and format strings: `Return 404 if ...`, `Call {method}
/// failed`.
pub fn is_cypher(text: &str) -> bool {
    if !starts_like_cypher(text) {
        return false;
    }
    let toks = lex(text);
    statements(&toks).first().is_some_and(|st| opening(st) != Opening::None)
}

/// The labels (`:User`) and relationship types (`[:FOLLOWS]`) a query uses, in
/// the order they first appear, each once; `true` when some use writes it.
///
/// * Read: what `MATCH`, `OPTIONAL MATCH`, a label in `WHERE n:Admin`, `EXISTS
///   { }`, `COUNT { }`, a pattern in a list and a subquery name. A label behind
///   `!` is read too.
/// * Written: the labels and types written in a pattern of `CREATE` or `MERGE`
///   (not those of a bare `(a)` that was matched before); those of a variable
///   that `SET`, `REMOVE` or `DELETE` changes, and the labels they name
///   (`SET n:Admin`); `COPY X FROM` of Kuzu, when the same text makes `X` with
///   `CREATE NODE TABLE` or `CREATE REL TABLE`. Without that it is not known
///   whether `X` holds nodes or relationships, and nothing is given.
/// * A variable has the labels and types its patterns of `MATCH`, `CREATE` and
///   `MERGE` gave it before, in its scope, and those that the `WHERE` of its
///   block asks of it with no `NOT` or `XOR` in front (`WHERE n:Entity OR
///   n:Community DETACH DELETE n` writes both). `WITH` and `RETURN` pass on only the
///   variables they name; each part of a `UNION` starts anew; `CALL (x) { }`
///   and `CALL { WITH x ... }` see only what they import, and what they return
///   is seen behind them; what a list, `EXISTS { }` or the body of `FOREACH`
///   binds stays inside. A pattern in a condition (`WHERE NOT (n:Admin)`) gives
///   its variable no label.
/// * Not a label: the keys of a map, parameters, strings, comments, the
///   properties of a map projection, names of functions, the `|` of a list
///   (`[x IN xs WHERE x:Admin | x.name]`), and a label that the program puts in.
///
/// Statements about the schema (`CREATE CONSTRAINT`, Kuzu's `CREATE NODE
/// TABLE`) give nothing here: [`cypher_schema`] reads them. Nor does a statement
/// that [`is_cypher`] would not take.
pub fn cypher_uses(text: &str) -> Vec<(String, bool)> {
    let toks = lex(text);
    let all = statements(&toks);
    let kinds = kuzu_kinds(&all);
    let mut uses = Uses::default();
    for st in all {
        match opening(st) {
            Opening::Query => {
                let mut walk = Walk::new(st);
                walk.run();
                for (name, write) in walk.uses.list {
                    uses.note(name, write);
                }
            }
            Opening::Copy(at) => {
                if let Some(name) = kuzu_name(&kinds, &st[at].name()) {
                    uses.note(name, true);
                }
            }
            Opening::None | Opening::Schema | Opening::Kuzu | Opening::Show => {}
        }
    }
    uses.list
}

/// What a script says about labels and relationship types, each statement with
/// its line in `text`, from 0. The columns and keys have the ones they stand on.
///
/// * `CREATE CONSTRAINT`: `IS [NODE|REL] UNIQUE` is a unique key, `IS [NODE|REL]
///   KEY` the primary key, `IS NOT NULL` and `exists(n.p)` a column that is never
///   null, `IS :: STRING` the type of a column. Also the forms of Neo4j 4 (`ON
///   (n:L) ASSERT ...`).
/// * `CREATE [RANGE|TEXT|POINT|FULLTEXT|VECTOR] INDEX`: an index of each label,
///   with its method and its `OPTIONS` (`dimensions = 1536, similarity =
///   cosine`). Also `CREATE INDEX ON :L(p)` of Neo4j 3.
/// * `DROP CONSTRAINT name`, `DROP INDEX name`: the key of that name.
/// * Data: the labels, types and properties that `CREATE` and `MERGE` write and
///   `SET n.p = <literal>` sets, the property with the kind of its literal
///   (`STRING`, `INTEGER`, `FLOAT`, `BOOLEAN`, `LIST`, or "" for no literal). A
///   type starts and ends at the labels of its nodes, where they are known
///   ([`relation_end`]). What the script said already is not said again.
/// * Kuzu and LadybugDB: `CREATE NODE TABLE`, `CREATE REL TABLE [GROUP]`, and in
///   a text that has one of these or Kuzu's `COPY`: `ALTER TABLE` and `DROP
///   TABLE`.
///
/// Statements are cut at `;` outside of strings and comments. What is not
/// understood is left out, or is [`SchemaOp::Unread`] where it surely changes
/// the schema.
pub fn cypher_schema(text: &str) -> Vec<(SchemaOp, usize)> {
    let toks = lex(text);
    let all = statements(&toks);
    let kinds = kuzu_kinds(&all);
    let of_kuzu = all
        .iter()
        .any(|st| matches!(opening(st), Opening::Kuzu | Opening::Copy(_)));
    let mut out = Vec::new();
    let mut said = Said::default();
    for st in all {
        let line = st[0].line;
        let first = head(st);
        let ops = match opening(st) {
            Opening::Schema if st[first].is("CREATE") && st.get(first + 1).is_some_and(|t| t.is("CONSTRAINT")) => {
                constraint(&st[first + 2..])
            }
            Opening::Schema if st[first].is("CREATE") => index(&st[first + 1..]),
            Opening::Schema => drop_key(&st[first + 1..]),
            Opening::Kuzu => kuzu_table(&st[first + 1..]),
            Opening::Query => {
                let mut walk = Walk::new(st);
                walk.run();
                said.keep_new(walk.described())
            }
            Opening::None if is_drop_by_name(st) => drop_key(&st[1..]),
            Opening::None if of_kuzu => kuzu_change(st, &kinds),
            Opening::None | Opening::Copy(_) | Opening::Show => Vec::new(),
        };
        out.extend(ops.into_iter().map(|mut op| {
            // What has no line of its own stands where its statement starts.
            for_each_line(&mut op, |own| *own = if *own == 0 { line as i64 } else { *own - 1 });
            (op, line)
        }));
    }
    out
}

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    /// A name in backticks.
    Name,
    /// A string literal.
    Text,
    Number,
    /// `$name`
    Param,
    Sign,
}

#[derive(Debug, Clone, Copy)]
struct Tok<'a> {
    kind: Kind,
    /// Without quotes or backticks; a sign as it is.
    text: &'a str,
    /// From 0.
    line: usize,
    /// Where it stands in the text, with its quotes.
    start: usize,
    end: usize,
    /// A string in double quotes.
    double: bool,
}

impl Tok<'_> {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    fn is_sign(&self, sign: &str) -> bool {
        self.kind == Kind::Sign && self.text == sign
    }

    /// Its line from 1: 0 is none in a column and a key.
    fn place(&self) -> i64 {
        self.line as i64 + 1
    }

    /// A word or a name in backticks.
    fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::Name)
    }

    /// A variable, a label or a property: a name that is no keyword.
    fn is_plain(&self) -> bool {
        self.kind == Kind::Name || self.kind == Kind::Word && !self.is_any(KEYWORDS)
    }

    /// The name as it is meant: a doubled backtick is one.
    fn name(&self) -> String {
        match self.kind {
            Kind::Name => self.text.replace("``", "`"),
            _ => self.text.to_string(),
        }
    }
}

/// Words that open a clause or join its parts: no variable, and no function
/// when a parenthesis follows.
const KEYWORDS: &[&str] = &[
    "AND", "AS", "BY", "CALL", "CASE", "CREATE", "CSV", "DELETE", "DETACH", "DISTINCT", "ELSE", "END", "EXISTS",
    "FALSE", "FILTER", "FINISH", "FOREACH", "FROM", "IN", "INSERT", "IS", "LET", "LIMIT", "LOAD", "MATCH", "MERGE",
    "NODETACH", "NOT", "NULL", "OFFSET", "ON", "OPTIONAL", "OR", "ORDER", "REMOVE", "RETURN", "SET", "SHORTEST",
    "SKIP", "THEN", "TRUE", "UNION", "UNWIND", "USE", "USING", "WHEN", "WHERE", "WITH", "XOR", "YIELD",
];

/// Words a statement of Cypher starts with. A text that starts with another
/// one is not read further.
const FIRST_WORDS: &[&str] = &[
    "CALL", "COPY", "CREATE", "CYPHER", "DETACH", "DROP", "EXPLAIN", "FOREACH", "INSERT", "LOAD", "MATCH", "MERGE",
    "NODETACH", "OPTIONAL", "PROFILE", "RETURN", "SHOW", "UNWIND", "USE", "USING", "WITH",
];

/// Space, and the byte order mark that an editor may put in front of a file.
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// A cheap look at the first word, so that ordinary strings are not cut into
/// tokens.
fn starts_like_cypher(text: &str) -> bool {
    let mut rest = text.trim_start_matches(is_space);
    loop {
        if let Some(after) = rest.strip_prefix("//") {
            rest = after.split_once('\n').map_or("", |(_, r)| r).trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, r)| r).trim_start();
        } else if let Some(after) = rest.strip_prefix(':') {
            rest = match browser_auto(after) {
                // `:auto` of Neo4j Browser runs the statement behind it.
                Some(behind) => behind.trim_start(),
                // A command of cypher-shell on a line of its own: `:begin`.
                None => rest.split_once('\n').map_or("", |(_, r)| r).trim_start(),
            };
        } else {
            break;
        }
    }
    let word: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    FIRST_WORDS.iter().any(|w| w.eq_ignore_ascii_case(&word))
}

/// The text behind `auto` and a space, after the `:` of a command.
fn browser_auto(after: &str) -> Option<&str> {
    let word = after.get(..4).filter(|w| w.eq_ignore_ascii_case("auto"))?;
    let behind = &after[word.len()..];
    behind.starts_with(char::is_whitespace).then_some(behind)
}

/// Signs of two characters.
const PAIRS: &[&str] = &["..", "::", "+=", "<>", "<=", ">=", "!=", "=~"];

/// The tokens of a text. Space and comments are left out; a string, a comment or
/// a name in backticks that is never closed goes to the end.
fn lex<'a>(text: &'a str) -> Vec<Tok<'a>> {
    let bytes = text.as_bytes();
    let mut toks = Vec::new();
    let (mut at, mut line) = (0, 0);
    let lines_in = |from: usize, to: usize| text[from..to].matches('\n').count();
    while at < bytes.len() {
        let start = at;
        let push = |toks: &mut Vec<Tok<'a>>, kind, inner: (usize, usize), end: usize, line| {
            toks.push(Tok {
                kind,
                text: &text[inner.0..inner.1],
                line,
                start,
                end,
                double: bytes[start] == b'"',
            });
        };
        match bytes[at] {
            b'\n' => {
                line += 1;
                at += 1;
            }
            b if b.is_ascii_whitespace() => at += 1,
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = text[at..].find('\n').map_or(bytes.len(), |end| at + end);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = text[at + 2..].find("*/").map_or(bytes.len(), |end| at + 2 + end + 2);
                line += lines_in(start, at);
            }
            quote @ (b'\'' | b'"') => {
                let mut j = at + 1;
                while j < bytes.len() && bytes[j] != quote {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                let inner = (at + 1, j.min(bytes.len()));
                at = (j + 1).min(bytes.len());
                push(&mut toks, Kind::Text, inner, at, line);
                line += lines_in(start, at);
            }
            b'`' => {
                let end = backticked(bytes, at);
                let is_closed = end > at + 1 && bytes[end - 1] == b'`';
                let inner = (at + 1, if is_closed { end - 1 } else { end });
                at = end;
                push(&mut toks, Kind::Name, inner, at, line);
                line += lines_in(start, at);
            }
            b'$' => {
                let rest = &text[at + 1..];
                let end = match rest.as_bytes().first() {
                    Some(b'`') => backticked(bytes, at + 1),
                    _ => {
                        at + 1
                            + rest
                                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                                .unwrap_or(rest.len())
                    }
                };
                let kind = if end > at + 1 { Kind::Param } else { Kind::Sign };
                at = end.max(at + 1);
                push(&mut toks, kind, (start, at), at, line);
            }
            b if b.is_ascii_digit() => {
                at = number_end(text, at);
                push(&mut toks, Kind::Number, (start, at), at, line);
            }
            _ => {
                let c = text[at..].chars().next().unwrap_or(' ');
                if is_space(c) {
                    at += c.len_utf8();
                } else if c.is_alphabetic() || c == '_' {
                    let rest = &text[at..];
                    at += rest
                        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .unwrap_or(rest.len());
                    push(&mut toks, Kind::Word, (start, at), at, line);
                } else {
                    let two = text.get(at..at + 2).filter(|two| PAIRS.contains(two));
                    at += two.map_or(c.len_utf8(), str::len);
                    push(&mut toks, Kind::Sign, (start, at), at, line);
                }
            }
        }
    }
    toks
}

/// Where a name in backticks that starts at `at` ends, behind its last backtick.
fn backticked(bytes: &[u8], at: usize) -> usize {
    let mut j = at + 1;
    loop {
        match bytes.get(j) {
            None => return bytes.len(),
            Some(b'`') if bytes.get(j + 1) == Some(&b'`') => j += 2,
            Some(b'`') => return j + 1,
            _ => j += 1,
        }
    }
}

/// Where a number that starts at `at` ends: `12`, `1.5`, `2e-3`, `0x1F`. The
/// `..` of a range is none of it (`1..3`).
fn number_end(text: &str, at: usize) -> usize {
    let bytes = text.as_bytes();
    let digits = |mut j: usize| {
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        j
    };
    let mut j = digits(at);
    if bytes.get(j) == Some(&b'.') && bytes.get(j + 1).is_some_and(u8::is_ascii_digit) {
        j = digits(j + 1);
    }
    let exponent = j > at && matches!(bytes[j - 1], b'e' | b'E') && !text[at..j].starts_with("0x");
    if exponent && matches!(bytes.get(j), Some(b'-' | b'+')) && bytes.get(j + 1).is_some_and(u8::is_ascii_digit) {
        j = digits(j + 1);
    }
    j
}

/// The statements of a text, cut at `;`, without the commands of cypher-shell
/// that stand on a line of their own (`:begin`, `:param x => 1`), and without
/// the `:auto` of Neo4j Browser in front of a statement.
fn statements<'t, 'a>(toks: &'t [Tok<'a>]) -> Vec<&'t [Tok<'a>]> {
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    while i < toks.len() {
        let command = toks[i].is_sign(":") && toks.get(i + 1).is_some_and(|t| t.kind == Kind::Word);
        if i == from && command && toks[i + 1].is("auto") && toks[i + 1].start == toks[i].end {
            i += 2;
            from = i;
            continue;
        }
        if i == from && command {
            let line = toks[i].line;
            while i < toks.len() && toks[i].line == line && !toks[i].is_sign(";") {
                i += 1;
            }
            from = i + usize::from(toks.get(i).is_some_and(|t| t.is_sign(";")));
            i = from;
            continue;
        }
        if toks[i].is_sign(";") {
            if i > from {
                out.push(&toks[from..i]);
            }
            from = i + 1;
        }
        i += 1;
    }
    if from < toks.len() {
        out.push(&toks[from..]);
    }
    out
}

/// Where each bracket that opens closes; the end of the statement for one that
/// does not close, and `usize::MAX` for all other tokens.
fn pairs(st: &[Tok]) -> Vec<usize> {
    let mut out = vec![usize::MAX; st.len()];
    let mut open: Vec<usize> = Vec::new();
    for (i, t) in st.iter().enumerate() {
        if t.kind != Kind::Sign {
            continue;
        }
        match t.text {
            "(" | "[" | "{" => open.push(i),
            ")" | "]" | "}" => {
                let closes = |o: &usize| matches!((st[*o].text, t.text), ("(", ")") | ("[", "]") | ("{", "}"));
                if let Some(at) = open.iter().rposition(closes) {
                    for o in open.drain(at..) {
                        out[o] = i;
                    }
                }
            }
            _ => {}
        }
    }
    for o in open {
        out[o] = st.len();
    }
    out
}

/// Where the bracket that the tokens begin with closes, as [`pairs`] has it, read no further than
/// that. `None` when they begin with none.
fn closing(st: &[Tok]) -> Option<usize> {
    let is_open = |t: &Tok| t.kind == Kind::Sign && matches!(t.text, "(" | "[" | "{");
    st.first().filter(|t| is_open(t))?;
    let mut open: Vec<&str> = Vec::new();
    for (i, t) in st.iter().enumerate().filter(|(_, t)| t.kind == Kind::Sign) {
        let opened_by = match t.text {
            "(" | "[" | "{" => {
                open.push(t.text);
                continue;
            }
            ")" => "(",
            "]" => "[",
            "}" => "{",
            _ => continue,
        };
        if let Some(at) = open.iter().rposition(|o| *o == opened_by) {
            open.truncate(at);
            if at == 0 {
                return Some(i);
            }
        }
    }
    Some(st.len())
}

/// The tokens between commas that stand in no bracket.
fn split_top<'t, 'a>(toks: &'t [Tok<'a>]) -> Vec<&'t [Tok<'a>]> {
    let mut out = Vec::new();
    let (mut depth, mut from) = (0usize, 0);
    for (i, t) in toks.iter().enumerate() {
        if t.kind != Kind::Sign {
            continue;
        }
        match t.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "," if depth == 0 => {
                out.push(&toks[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&toks[from..]);
    out.retain(|part| !part.is_empty());
    out
}

/// The tokens inside the bracket that opens at `at`, and the place behind it.
fn inside<'t, 'a>(st: &'t [Tok<'a>], at: usize) -> Option<(&'t [Tok<'a>], usize)> {
    let close = at + closing(&st[at..])?;
    Some((&st[at + 1..close.min(st.len())], (close + 1).min(st.len())))
}

// ---------------------------------------------------------------------------
// What a statement is
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// No Cypher, or none that is told apart from SQL.
    None,
    /// A query: it reads and writes data.
    Query,
    /// `CREATE CONSTRAINT`, an index of Neo4j, `DROP CONSTRAINT`.
    Schema,
    /// `SHOW INDEXES` and the like.
    Show,
    /// `CREATE NODE TABLE`, `CREATE REL TABLE` of Kuzu and LadybugDB.
    Kuzu,
    /// `COPY X FROM` of Kuzu: the place of `X`.
    Copy(usize),
}

/// Where the first clause starts, behind `EXPLAIN`, `PROFILE`, `USE db`,
/// `CYPHER 5 runtime=slotted` and the `USING PERIODIC COMMIT 500` of Neo4j 3
/// and 4.
fn head(st: &[Tok]) -> usize {
    let mut i = 0;
    let is = |k: usize, word: &str| st.get(k).is_some_and(|t| t.is(word));
    loop {
        match st.get(i) {
            Some(t) if t.is_any(&["EXPLAIN", "PROFILE"]) => i += 1,
            Some(t) if t.is("USING") && is(i + 1, "PERIODIC") && is(i + 2, "COMMIT") => {
                i += 3;
                if st.get(i).is_some_and(|t| t.kind == Kind::Number) {
                    i += 1;
                }
            }
            Some(t) if t.is("CYPHER") => {
                i += 1;
                while let Some(t) = st.get(i) {
                    if t.kind == Kind::Number {
                        i += 1;
                    } else if t.kind == Kind::Word && st.get(i + 1).is_some_and(|n| n.is_sign("=")) {
                        i += 3;
                    } else {
                        break;
                    }
                }
            }
            Some(t) if t.is("USE") && st.get(i + 1).is_some_and(Tok::is_name) => {
                i += 2;
                while st.get(i).is_some_and(|t| t.is_sign(".")) && st.get(i + 1).is_some_and(Tok::is_name) {
                    i += 2;
                }
                if st.get(i).is_some_and(|t| t.is_sign("(")) {
                    i = inside(st, i).map_or(st.len(), |(_, behind)| behind);
                }
            }
            _ => return i.min(st.len()),
        }
    }
}

/// Words that start a clause: what can stand behind a pattern.
const CLAUSES: &[&str] = &[
    "CALL", "CREATE", "DELETE", "DETACH", "FILTER", "FINISH", "FOREACH", "INSERT", "LET", "LIMIT", "LOAD", "MATCH",
    "MERGE", "NODETACH", "OFFSET", "ON", "OPTIONAL", "ORDER", "REMOVE", "RETURN", "SET", "SKIP", "UNION", "UNWIND",
    "USING", "WHERE", "WITH", "YIELD",
];

fn opening(st: &[Tok]) -> Opening {
    let i = head(st);
    let is = |k: usize, word: &str| st.get(i + k).is_some_and(|t| t.is(word));
    let Some(first) = st.get(i).filter(|t| t.kind == Kind::Word) else {
        return Opening::None;
    };
    let query = |yes: bool| if yes { Opening::Query } else { Opening::None };
    match first.text.to_ascii_uppercase().as_str() {
        "MATCH" => query(pattern_follows(st, i + 1)),
        "OPTIONAL" if is(1, "MATCH") => query(pattern_follows(st, i + 2)),
        // `INSERT` of GQL, which newer Neo4j takes as `CREATE`.
        "MERGE" | "INSERT" => query(pattern_follows(st, i + 1)),
        "CREATE" if is(1, "CONSTRAINT") => Opening::Schema,
        "CREATE" if is_index_of_neo4j(st, i + 1) => Opening::Schema,
        "CREATE" if (is(1, "NODE") || is(1, "REL")) && is(2, "TABLE") => Opening::Kuzu,
        "CREATE" => query(pattern_follows(st, i + 1)),
        "DROP" if is(1, "CONSTRAINT") => Opening::Schema,
        // `DROP INDEX name` is SQL too.
        "DROP" if is(1, "INDEX") && is(2, "ON") && st.get(i + 3).is_some_and(|t| t.is_sign(":")) => Opening::Schema,
        "UNWIND" => query(unwinds(st, i + 1)),
        "LOAD" => query(loads(st, i + 1)),
        "FOREACH" => query(st.get(i + 1).is_some_and(|t| t.is_sign("("))),
        "CALL" => query(is_call(st, i + 1)),
        "RETURN" => query(returns(st, i + 1)),
        "DETACH" | "NODETACH" => query(is(1, "DELETE")),
        "SHOW" if is_show(st, i + 1) => Opening::Show,
        "WITH" => query(is_with_of_cypher(st, i)),
        "COPY" if st.get(i + 1).is_some_and(|t| t.is_sign("(")) => query(kuzu_export(st, i + 1)),
        "COPY" => kuzu_copy(st, i).map_or(Opening::None, Opening::Copy),
        _ => Opening::None,
    }
}

/// `LOAD CSV [WITH HEADERS] FROM 'file' AS row`, and `LOAD [WITH HEADERS (...)]
/// FROM "file" [(settings)]` of Kuzu that a clause follows, behind `LOAD`; not
/// `Load CSV from the bucket`.
fn loads(st: &[Tok], mut j: usize) -> bool {
    let is = |k: usize, word: &str| st.get(k).is_some_and(|t| t.is(word));
    let csv = is(j, "CSV");
    if csv {
        j += 1;
    }
    if is(j, "WITH") && is(j + 1, "HEADERS") {
        j += 2;
        if !csv && st.get(j).is_some_and(|t| t.is_sign("(")) {
            j = inside(st, j).map_or(st.len(), |(_, behind)| behind);
        }
    }
    let Some(source) = st.get(j + 1).filter(|_| is(j, "FROM")) else {
        return false;
    };
    if !matches!(source.kind, Kind::Text | Kind::Param) {
        return false;
    }
    if csv {
        return (j + 2..st.len()).any(|k| st[k].is("AS") && st.get(k + 1).is_some_and(Tok::is_plain));
    }
    let mut k = j + 2;
    if st.get(k).is_some_and(|t| t.is_sign("(")) {
        k = inside(st, k).map_or(st.len(), |(_, behind)| behind);
    }
    st.get(k)
        .is_some_and(|t| t.is_any(&["MATCH", "MERGE", "CREATE", "RETURN", "UNWIND", "WHERE", "WITH"]))
}

/// `COPY (MATCH ...) TO "file"` of Kuzu, from its `(`; not `COPY (SELECT ...)`
/// of PostgreSQL.
fn kuzu_export(st: &[Tok], open: usize) -> bool {
    inside(st, open).is_some_and(|(inner, behind)| {
        let query = ["MATCH", "OPTIONAL", "RETURN", "UNWIND", "WITH", "CALL"];
        inner.first().is_some_and(|t| t.is_any(&query)) && st.get(behind).is_some_and(|t| t.is("TO"))
    })
}

/// Whether the word at `i` is a variable though it is a keyword: `order` in
/// `(order:Order)` and `order.total`, where a `:` or `.` touches it.
fn keyword_as_variable(st: &[Tok], i: usize) -> bool {
    let t = st[i];
    t.kind == Kind::Word
        && t.is_any(KEYWORDS)
        && st
            .get(i + 1)
            .is_some_and(|n| n.start == t.end && (n.is_sign(":") || n.is_sign(".")))
}

/// Whether the token at `i` names a variable.
fn is_var(st: &[Tok], i: usize) -> bool {
    st.get(i).is_some_and(|t| t.is_plain() || keyword_as_variable(st, i))
}

/// `UNWIND $rows AS row`, `UNWIND [1, 2] AS x`, `UNWIND range(1, 3) AS i`,
/// `UNWIND n.tags AS tag`, behind `UNWIND`; not `Unwind the stack as needed`.
fn unwinds(st: &[Tok], j: usize) -> bool {
    let Some(t) = st.get(j) else { return false };
    let touches = |k: usize| st.get(k).is_some_and(|n| n.start == st[k - 1].end);
    let behind = match t.kind {
        Kind::Param => j + 1,
        Kind::Sign if t.is_sign("[") => inside(st, j).map_or(st.len(), |(_, behind)| behind),
        Kind::Word | Kind::Name if t.is_plain() => {
            let mut k = j + 1;
            while st.get(k).is_some_and(|n| n.is_sign(".")) && touches(k) && touches(k + 1) {
                k += 2;
            }
            if st.get(k).is_some_and(|n| n.is_sign("(")) && touches(k) {
                k = inside(st, k).map_or(st.len(), |(_, behind)| behind);
            }
            k
        }
        _ => return false,
    };
    let clause = |k: usize| st.get(k).is_none_or(|t| t.is_any(CLAUSES));
    st.get(behind).is_some_and(|t| t.is("AS")) && st.get(behind + 1).is_some_and(Tok::is_plain) && clause(behind + 2)
}

/// Whether a pattern starts at `j`: `(`, `p = (`, `ALL SHORTEST (`, `p =
/// shortestPath((`. Behind its first node stands what can follow one, so that
/// `Match (optional) items` is a sentence; and a node that is a word in
/// parentheses, `(users)`, is named again, so that `Match (users) where
/// possible` is one too.
fn pattern_follows(st: &[Tok], mut j: usize) -> bool {
    if is_var(st, j) && st.get(j + 1).is_some_and(|t| t.is_sign("=")) {
        j += 2;
    }
    let shortest = st
        .get(j)
        .is_some_and(|t| t.is_any(&["shortestPath", "allShortestPaths"]));
    if shortest && st.get(j + 1).is_some_and(|t| t.is_sign("(")) {
        j += 1;
    }
    let selector = [
        "ALL",
        "ANY",
        "SHORTEST",
        "PATH",
        "PATHS",
        "GROUPS",
        "REPEATABLE",
        "DIFFERENT",
        "ELEMENTS",
        "RELATIONSHIPS",
    ];
    while st.get(j).is_some_and(|t| t.is_any(&selector) || t.kind == Kind::Number) {
        j += 1;
    }
    // A path in parentheses: `((a)-->(b)){1,3}`.
    while st.get(j).is_some_and(|t| t.is_sign("(")) && st.get(j + 1).is_some_and(|t| t.is_sign("(")) {
        j += 1;
    }
    let Some(behind) = node_end(st, j) else { return false };
    let bare = behind == j + 3 && st[j + 1].is_name();
    match st.get(behind) {
        None => !bare,
        // A path in parentheses right behind it: `(a)((x)-->(y)){1,3}`.
        Some(t) if t.is_sign("(") => st.get(behind + 1).is_some_and(|n| n.is_sign("(")),
        Some(t) if t.kind == Kind::Sign => matches!(t.text, "-" | "<" | "," | ")" | "{" | "*" | "+"),
        Some(t) => {
            let var = st[j + 1];
            let named_again = || st[behind..].iter().any(|n| n.is_name() && n.text == var.text);
            t.is_any(CLAUSES) && (!bare || named_again())
        }
    }
}

/// The place behind a node pattern that starts at `j`: `()`, `(n)`, `(n:L ...)`,
/// `(:L)`, `(n IS L)`, `(n {..})`, `(n $props)`, `(n WHERE ...)`.
fn node_end(st: &[Tok], j: usize) -> Option<usize> {
    if !st.get(j)?.is_sign("(") {
        return None;
    }
    let mut k = j + 1;
    if is_var(st, k) {
        k += 1;
    }
    let t = st.get(k)?;
    let fits = t.is_sign(":")
        || t.is_sign(")")
        || t.is_sign("{")
        || t.is_any(&["IS", "WHERE"])
        || t.kind == Kind::Param && k > j + 1;
    if !fits {
        return None;
    }
    inside(st, j).map(|(_, behind)| behind)
}

/// `CREATE [RANGE|TEXT|...] INDEX [name] [IF NOT EXISTS] FOR ...` and `CREATE
/// INDEX ON :L(p)`, behind `CREATE`.
fn is_index_of_neo4j(st: &[Tok], mut j: usize) -> bool {
    if st.get(j).is_some_and(|t| t.is_any(INDEX_KINDS)) {
        j += 1;
    }
    if !st.get(j).is_some_and(|t| t.is("INDEX")) {
        return false;
    }
    j += 1;
    if let Some(behind) = behind_put_in_name(st, j) {
        j = behind;
    } else if st
        .get(j)
        .is_some_and(|t| t.is_name() && !t.is_any(&["FOR", "ON", "IF"]))
        || st.get(j).is_some_and(|t| t.kind == Kind::Param)
    {
        j += 1;
    }
    if st.get(j).is_some_and(|t| t.is("IF")) {
        j += 3;
    }
    match st.get(j) {
        Some(t) if t.is("FOR") => true,
        Some(t) if t.is("ON") => st.get(j + 1).is_some_and(|t| t.is_sign(":")),
        _ => false,
    }
}

const INDEX_KINDS: &[&str] = &[
    "RANGE", "TEXT", "POINT", "LOOKUP", "FULLTEXT", "VECTOR", "BTREE", "EDGE",
];

/// `CALL {`, `CALL (x) {`, `CALL db.labels()`: a name with dots, which a
/// procedure of SQL rarely has; and `CALL show_tables() RETURN *` of Kuzu. A
/// subquery starts with a clause, so that `Call {method} failed` is a format
/// string.
fn is_call(st: &[Tok], j: usize) -> bool {
    let clause_at = |k: usize| st.get(k).is_some_and(|t| t.is_any(CLAUSES) || t.is("USE"));
    match st.get(j) {
        Some(t) if t.is_sign("{") => clause_at(j + 1),
        Some(t) if t.is_sign("(") => inside(st, j)
            .is_some_and(|(_, behind)| st.get(behind).is_some_and(|t| t.is_sign("{")) && clause_at(behind + 1)),
        Some(t) if t.is_name() => {
            let mut k = j + 1;
            let mut dots = 0;
            while st.get(k).is_some_and(|t| t.is_sign(".")) && st.get(k + 1).is_some_and(Tok::is_name) {
                k += 2;
                dots += 1;
            }
            let Some((_, behind)) = st.get(k).filter(|t| t.is_sign("(")).and_then(|_| inside(st, k)) else {
                return false;
            };
            // `CALL schema.procedure(1)` is SQL as well: Cypher has its own
            // places for procedures, and `YIELD`.
            let known = ["db", "dbms", "apoc", "gds", "algo", "n10s", "tx", "genai", "mg"];
            let yields = st[k..].iter().any(|t| t.is("YIELD"));
            let cypher =
                dots > 1 || yields || t.kind == Kind::Word && known.iter().any(|n| t.text.eq_ignore_ascii_case(n));
            dots > 0 && cypher || yields || st.get(behind).is_some_and(|t| t.is("RETURN"))
        }
        _ => false,
    }
}

/// `RETURN n.name AS name`, `RETURN count(*)`, `RETURN 1`, `RETURN $x`; not
/// `Return the value`, `Return it as soon as you can`, `Return 404 if ...`, and
/// not a word alone (`RETURN NEW` of PL/pgSQL), which no query has first.
fn returns(st: &[Tok], j: usize) -> bool {
    let Some(t) = st.get(j) else { return false };
    if t.is("DISTINCT") {
        return returns(st, j + 1);
    }
    let behind = match t.kind {
        Kind::Number | Kind::Text | Kind::Param => j + 1,
        Kind::Sign if t.is_sign("*") => j + 1,
        Kind::Sign if t.is_sign("[") || t.is_sign("{") => inside(st, j).map_or(st.len(), |(_, behind)| behind),
        Kind::Sign => return false,
        _ if t.is_any(&["true", "false", "null"]) => j + 1,
        _ if !t.is_plain() => return false,
        _ => {
            let touches = |k: usize| st.get(k).is_some_and(|n| n.start == st[k - 1].end);
            let mut k = j + 1;
            // `n.name`, `apoc.version()`, `count(n)`: written without space.
            while st.get(k).is_some_and(|n| n.is_sign(".")) && touches(k) && touches(k + 1) && st[k + 1].is_name() {
                k += 2;
            }
            if st.get(k).is_some_and(|n| n.is_sign("(")) && touches(k) {
                k = inside(st, k).map_or(st.len(), |(_, behind)| behind);
            }
            if k == j + 1 {
                // A word alone: a variable of a list, or one with a new name.
                return match st.get(k) {
                    Some(next) if next.is("AS") => alias_ends(st, k),
                    Some(next) => next.is_sign(",") || next.is_any(&["ORDER", "LIMIT", "SKIP", "UNION"]),
                    None => false,
                };
            }
            k
        }
    };
    let Some(next) = st.get(behind) else { return true };
    match next.kind {
        Kind::Sign => next.is_sign(",") || OPERATORS.contains(&next.text),
        _ if next.is("AS") => alias_ends(st, behind),
        _ => next.is_any(&[
            "ORDER", "LIMIT", "SKIP", "UNION", "AND", "OR", "XOR", "IS", "IN", "CONTAINS", "STARTS", "ENDS",
        ]),
    }
}

/// Signs that join a value to the next one.
const OPERATORS: &[&str] = &[
    "+", "-", "*", "/", "%", "^", "=", "<", ">", "<>", "<=", ">=", "!=", "=~", ".", "[",
];

/// Whether `AS name` at `k` ends an item of `RETURN`.
fn alias_ends(st: &[Tok], k: usize) -> bool {
    let ends = |k: usize| {
        st.get(k)
            .is_none_or(|t| t.is_sign(",") || t.is_any(&["ORDER", "LIMIT", "SKIP", "UNION"]))
    };
    st.get(k + 1).is_some_and(Tok::is_plain) && ends(k + 2)
}

/// `SHOW [RANGE] INDEXES`, `SHOW CONSTRAINTS`, `SHOW PROCEDURES`, ..., alone or
/// with `YIELD` or `WHERE`; not MySQL's `SHOW INDEX FROM t`, `SHOW TABLES`,
/// `SHOW DATABASES` or `SHOW PRIVILEGES`, nor `Show indexes for the table`.
fn is_show(st: &[Tok], mut j: usize) -> bool {
    let kinds = [
        "ALL",
        "RANGE",
        "TEXT",
        "POINT",
        "LOOKUP",
        "FULLTEXT",
        "VECTOR",
        "BTREE",
        "UNIQUE",
        "NODE",
        "REL",
        "RELATIONSHIP",
        "PROPERTY",
        "KEY",
        "EXIST",
        "EXISTENCE",
        "UNIQUENESS",
        "TYPE",
        "BUILT",
        "USER",
        "DEFINED",
    ];
    while st.get(j).is_some_and(|t| t.is_any(&kinds)) || st.get(j).is_some_and(|t| t.is("IN")) {
        j += 1;
    }
    let what = [
        "CONSTRAINT",
        "CONSTRAINTS",
        "INDEX",
        "INDEXES",
        "PROCEDURES",
        "FUNCTIONS",
        "TRANSACTION",
        "TRANSACTIONS",
        "SETTING",
        "SETTINGS",
        "SERVERS",
        "ALIASES",
    ];
    let then = |t: &Tok| t.is_any(&["YIELD", "WHERE", "EXECUTABLE"]) || matches!(t.kind, Kind::Text | Kind::Param);
    st.get(j).is_some_and(|t| t.is_any(&what)) && st.get(j + 1).is_none_or(then)
}

/// `WITH` of Cypher: a node pattern with a label, or a relationship type,
/// follows, and nothing of SQL does (`SELECT`, `VALUES`, `DELETE FROM`,
/// `INSERT INTO`, a common table expression `x [(a, b)] AS [NOT MATERIALIZED] (`).
fn is_with_of_cypher(st: &[Tok], i: usize) -> bool {
    let rest = &st[i + 1..];
    let pair = |k: usize, a: &str, b: &str| rest[k].is(a) && rest.get(k + 1).is_some_and(|t| t.is(b));
    let sql =
        |k: usize| rest[k].is_any(&["SELECT", "VALUES"]) || pair(k, "DELETE", "FROM") || pair(k, "INSERT", "INTO");
    if (0..rest.len()).any(sql) {
        return false;
    }
    let mut j = usize::from(rest.first().is_some_and(|t| t.is("RECURSIVE")));
    if rest.get(j).is_some_and(Tok::is_name) {
        j += 1;
        if rest.get(j).is_some_and(|t| t.is_sign("(")) {
            j = inside(rest, j).map_or(rest.len(), |(_, behind)| behind);
        }
        if rest.get(j).is_some_and(|t| t.is("AS")) {
            j += 1;
            while rest.get(j).is_some_and(|t| t.is_any(&["NOT", "MATERIALIZED"])) {
                j += 1;
            }
            if rest.get(j).is_some_and(|t| t.is_sign("(")) {
                return false;
            }
        }
    }
    let labelled = |k: usize| {
        let at = |n: usize| rest.get(k + n);
        let var = usize::from(at(1).is_some_and(Tok::is_plain));
        at(1 + var).is_some_and(|t| t.is_sign(":")) && at(2 + var).is_some_and(Tok::is_name)
    };
    (0..rest.len()).any(|k| (rest[k].is_sign("(") || rest[k].is_sign("[")) && labelled(k))
}

/// `COPY X FROM ...` of Kuzu: the place of `X`. Kuzu reads a file in double
/// quotes, a list of files, a query in parentheses, or a file with settings in
/// parentheses (`(HEADER = true)`). PostgreSQL's `COPY t FROM STDIN`, `FROM
/// 'file' WITH ...` and `COPY t (a, b)`, and a sentence, are not.
fn kuzu_copy(st: &[Tok], i: usize) -> Option<usize> {
    st.get(i + 1).filter(|t| t.is_name())?;
    if !st.get(i + 2)?.is("FROM") {
        return None;
    }
    let source = st.get(i + 3)?;
    let settings = |at: usize| {
        st.get(at).is_some_and(|t| t.is_sign("("))
            && inside(st, at).is_some_and(|(inner, _)| inner.iter().any(|t| t.is_sign("=")))
    };
    let yes = match source.kind {
        Kind::Text => (source.double || settings(i + 4)) && (st.len() == i + 4 || settings(i + 4)),
        Kind::Sign if source.is_sign("[") => {
            inside(st, i + 3).is_some_and(|(inner, _)| inner.first().is_some_and(|t| t.kind == Kind::Text))
        }
        Kind::Sign if source.is_sign("(") => st
            .get(i + 4)
            .is_some_and(|t| t.is_any(&["MATCH", "OPTIONAL", "UNWIND", "LOAD", "RETURN", "CALL", "WITH"])),
        _ => false,
    };
    yes.then_some(i + 1)
}

/// Whether a statement is `DROP CONSTRAINT name` or `DROP INDEX name`, which SQL
/// writes alike for an index, and which a script of Cypher has.
fn is_drop_by_name(st: &[Tok]) -> bool {
    st.len() >= 3
        && st[0].is("DROP")
        && st[1].is_any(&["CONSTRAINT", "INDEX"])
        && st[2].is_name()
        && st[3..].iter().all(|t| t.is_any(&["IF", "EXISTS"]))
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// The names a query uses, in order, each once.
#[derive(Default)]
struct Uses {
    list: Vec<(String, bool)>,
}

impl Uses {
    fn note(&mut self, name: String, write: bool) {
        match self.list.iter_mut().find(|(n, _)| *n == name) {
            Some((_, written)) => *written |= write,
            None => self.list.push((name, write)),
        }
    }
}

/// What a clause does with the patterns and names in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clause {
    Other,
    /// `MATCH`, `OPTIONAL MATCH`: its patterns give their variables labels.
    Match,
    /// `CREATE`, `MERGE`, `INSERT`.
    Creates,
    Set,
    Remove,
    Delete,
    /// `WHERE`, the word at `at`.
    Where {
        at: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    /// The query, a subquery or the body of `FOREACH`: clauses one after another.
    /// `item`: the next name starts an item of `SET`, `REMOVE` or `DELETE`.
    Block {
        clause: Clause,
        item: bool,
    },
    Node,
    Relation,
    /// `group`: patterns in parentheses (`((a)-->(b)){1,3}`, `shortestPath(...)`),
    /// which write and bind as the clause around them does. Otherwise an
    /// expression or the arguments of a function.
    Paren {
        group: bool,
        writes: bool,
        binds: bool,
    },
    List,
    /// `key`: a key comes next.
    Map {
        key: bool,
    },
}

/// A bracket that is open.
#[derive(Debug, Clone, Copy)]
struct Open {
    frame: Frame,
    /// Where the bracket is; `usize::MAX` for the query.
    at: usize,
    /// Whether it has a scope of its own.
    scoped: bool,
}

impl Open {
    fn new(frame: Frame, at: usize, scoped: bool) -> Self {
        Open { frame, at, scoped }
    }
}

/// A variable: the labels or types its patterns give it, and whether it is a
/// relationship.
#[derive(Debug, Clone, Default)]
struct Var {
    names: Vec<String>,
    relation: bool,
}

impl Var {
    fn add(&mut self, other: &Var) {
        self.relation |= other.relation;
        for name in &other.names {
            if !self.names.contains(name) {
                self.names.push(name.clone());
            }
        }
    }
}

type Vars = HashMap<String, Var>;

/// What a part of a query sees of the variables around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The query and `CALL { }`: only what it imports.
    Own,
    /// A list, an expression, `EXISTS { }`, `COUNT { }`, `COLLECT { }` and the body
    /// of `FOREACH`: all around it. What it binds stays inside.
    Inside,
}

/// The variables of a part of a query.
#[derive(Debug, Clone)]
struct Scope {
    reach: Reach,
    vars: Vars,
    /// What it starts with again behind `UNION`.
    base: Vars,
    /// `CALL {` imports what a `WITH` at its start names, and nothing without
    /// one. `importing`: no clause has come yet.
    imports: bool,
    importing: bool,
    /// What `WITH` passes on, from the next clause on.
    pending: Option<Vars>,
    /// What `RETURN` passes on. Behind `CALL { }` the query has it.
    returned: Vars,
    call: bool,
}

impl Scope {
    fn new(reach: Reach, vars: Vars) -> Self {
        Scope {
            reach,
            base: vars.clone(),
            vars,
            imports: false,
            importing: false,
            pending: None,
            returned: Vars::new(),
            call: false,
        }
    }
}

/// A node or relationship pattern that writes.
#[derive(Debug, Clone, Default)]
struct Element {
    relation: bool,
    /// The labels or types written in it, without those behind `!`.
    names: Vec<String>,
    /// Those, or those its variable has there when it has none written.
    known: Vec<String>,
    /// The properties of its map, with the kind of their value.
    props: Vec<(String, &'static str)>,
    open: usize,
    close: usize,
    /// The bracket it stands in: the elements of one path have the same.
    parent: usize,
}

/// One walk over the tokens of a query.
///
/// A variable has the labels and types that its patterns of `MATCH`, `CREATE`
/// and `MERGE` gave it before, in its scope: `WITH` and `RETURN` pass on only
/// what they name, each part of a `UNION` starts anew, `CALL { }` sees only what
/// it imports, and what a list, `EXISTS { }` or the body of `FOREACH` binds
/// stays inside.
struct Walk<'t, 'a> {
    st: &'t [Tok<'a>],
    pairs: Vec<usize>,
    /// The scopes that are open, the query's first. That one is never closed.
    scopes: Vec<Scope>,
    uses: Uses,
    elements: Vec<Element>,
    /// `SET v.p = value`: the labels or types of `v`, the property, the kind of
    /// the value.
    set: Vec<(Vec<String>, String, &'static str)>,
}

impl<'t, 'a> Walk<'t, 'a> {
    fn new(st: &'t [Tok<'a>]) -> Self {
        Walk {
            st,
            pairs: pairs(st),
            scopes: vec![Scope::new(Reach::Own, Vars::new())],
            uses: Uses::default(),
            elements: Vec::new(),
            set: Vec::new(),
        }
    }

    /// The scope the walk is in.
    fn top(&mut self) -> &mut Scope {
        let last = self.scopes.len() - 1;
        &mut self.scopes[last]
    }

    /// The variable of that name where the walk is.
    fn var(&self, name: &str) -> Option<&Var> {
        for scope in self.scopes.iter().rev() {
            if let Some(var) = scope.vars.get(name) {
                return Some(var);
            }
            if scope.reach == Reach::Own {
                break;
            }
        }
        None
    }

    /// All variables that can be seen where the walk is.
    fn visible(&self) -> Vars {
        let mut out = Vars::new();
        for scope in self.scopes.iter().rev() {
            for (name, var) in &scope.vars {
                out.entry(name.clone()).or_insert_with(|| var.clone());
            }
            if scope.reach == Reach::Own {
                break;
            }
        }
        out
    }

    fn names_of(&self, var: &str) -> Vec<String> {
        self.var(var).map(|v| v.names.clone()).unwrap_or_default()
    }

    fn graph_name(&self, var: &str, name: &str) -> String {
        match self.var(var).is_some_and(|v| v.relation) {
            true => graph_relation(name),
            false => graph_label(name),
        }
    }

    /// A variable that is brought in anew: `UNWIND ... AS x`, `[x IN ...]`.
    fn define(&mut self, name: &str, relation: bool) {
        if !name.is_empty() {
            let var = Var {
                names: Vec::new(),
                relation,
            };
            self.top().vars.insert(name.to_string(), var);
        }
    }

    /// `x IN ...` at `at`: `x` is brought in anew, as a relationship when the
    /// list is `relationships(p)`.
    fn define_first(&mut self, at: usize) {
        let st = self.st;
        if is_var(st, at) && st.get(at + 1).is_some_and(|t| t.is("IN")) {
            let relation =
                st.get(at + 2).is_some_and(|t| t.is("relationships")) && st.get(at + 3).is_some_and(|t| t.is_sign("("));
            self.define(&st[at].name(), relation);
        }
    }

    /// The labels or types a pattern gives its variable, in the scope the walk
    /// is in.
    fn bind(&mut self, name: &str, names: &[String], relation: bool) {
        if name.is_empty() {
            return;
        }
        let mut var = self.var(name).cloned().unwrap_or_default();
        var.add(&Var {
            names: names.to_vec(),
            relation,
        });
        self.top().vars.insert(name.to_string(), var);
    }

    /// Closes a scope. What a `CALL { }` returns is seen behind it.
    fn leave(&mut self) {
        if self.scopes.len() < 2 {
            return;
        }
        let Some(scope) = self.scopes.pop() else { return };
        if scope.call {
            self.top().vars.extend(scope.returned);
        }
    }

    /// Notes the uses of the query.
    fn run(&mut self) {
        let st = self.st;
        let query = Frame::Block {
            clause: Clause::Other,
            item: false,
        };
        let mut stack = vec![Open::new(query, usize::MAX, false)];
        let mut i = 0;
        while i < st.len() {
            let t = st[i];
            let (top, parent) = stack.last().map_or((Frame::List, usize::MAX), |o| (o.frame, o.at));
            let prev = i.checked_sub(1).map(|p| st[p]);
            match t.kind {
                Kind::Sign => match t.text {
                    "(" => {
                        let (open, next) = self.paren(i, top, parent, prev);
                        stack.push(open);
                        i = next;
                        continue;
                    }
                    "[" if prev.is_some_and(|p| p.is_sign("-")) => {
                        let next = self.element(i, true, top, parent);
                        stack.push(Open::new(Frame::Relation, i, false));
                        i = next;
                        continue;
                    }
                    "[" => {
                        self.scopes.push(Scope::new(Reach::Inside, Vars::new()));
                        self.define_first(i + 1);
                        stack.push(Open::new(Frame::List, i, true));
                    }
                    "{" => {
                        let open = self.brace(i, prev);
                        stack.push(open);
                    }
                    ")" | "]" | "}" => self.close(t.text, &mut stack),
                    "," => {
                        if let Some(open) = stack.last_mut() {
                            match &mut open.frame {
                                Frame::Map { key } => *key = true,
                                Frame::Block { clause, item } => {
                                    *item = matches!(clause, Clause::Set | Clause::Remove | Clause::Delete);
                                }
                                _ => {}
                            }
                        }
                    }
                    // `n.name`, `{.name}`: a property, never a variable.
                    "." if st.get(i + 1).is_some_and(Tok::is_name) => i += 1,
                    _ => {}
                },
                Kind::Word | Kind::Name => {
                    if let Frame::Map { key: true } = top {
                        if let Some(Open {
                            frame: Frame::Map { key },
                            ..
                        }) = stack.last_mut()
                        {
                            *key = false;
                        }
                        if st.get(i + 1).is_some_and(|n| n.is_sign(":")) {
                            i += 2;
                            continue;
                        }
                    }
                    if let Frame::Block { .. } = top {
                        if t.kind == Kind::Word && t.is_any(CLAUSES) && !keyword_as_variable(st, i) {
                            i = self.clause(i, &mut stack);
                            continue;
                        }
                        if let Some(next) = self.item(i, &mut stack) {
                            i = next;
                            continue;
                        }
                    }
                    if is_var(st, i) && st.get(i + 1).is_some_and(|n| n.is_sign(":")) {
                        let var = t.name();
                        // In `[x IN xs WHERE x:Admin | x.name]` the `|` ends the condition.
                        let (names, end) = label_expression(st, i + 1, top == Frame::List);
                        // `WHERE n:A OR n:B`: the labels `n` can have, which a
                        // `DELETE n` or `SET n.p` behind it writes.
                        let filters = filters_labels(st, &stack, i);
                        let mut kept = Vec::new();
                        for (name, yes) in names {
                            let name = self.graph_name(&var, &name);
                            self.uses.note(name.clone(), false);
                            if filters && yes {
                                kept.push(name);
                            }
                        }
                        if let Some(relation) = self.var(&var).map(|v| v.relation) {
                            if !kept.is_empty() {
                                self.bind(&var, &kept, relation);
                            }
                        }
                        i = end;
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// A closing bracket: the frames and scopes it closes.
    fn close(&mut self, closer: &str, stack: &mut Vec<Open>) {
        let st = self.st;
        let opener = match closer {
            ")" => "(",
            "]" => "[",
            _ => "{",
        };
        let Some(at) = stack
            .iter()
            .rposition(|o| o.at != usize::MAX && st[o.at].text == opener)
        else {
            return;
        };
        while stack.len() > at.max(1) {
            if let Some(open) = stack.pop() {
                if open.scoped {
                    self.leave();
                }
            }
        }
    }

    /// A `{` at `i`: a subquery or a map.
    fn brace(&mut self, i: usize, prev: Option<Tok>) -> Open {
        let block = |clause| Frame::Block { clause, item: false };
        if prev.is_some_and(|p| p.is_any(&["EXISTS", "COUNT", "COLLECT"])) {
            // Its patterns match, like those of `MATCH`.
            self.scopes.push(Scope::new(Reach::Inside, Vars::new()));
            return Open::new(block(Clause::Match), i, true);
        }
        let listed = match prev {
            Some(p) if p.is("CALL") => None,
            Some(p) if p.is_sign(")") => match self.call_import(i - 1) {
                Some(vars) => Some(vars),
                None => return Open::new(Frame::Map { key: true }, i, false),
            },
            _ => return Open::new(Frame::Map { key: true }, i, false),
        };
        let mut scope = match listed {
            // `CALL (a, b) { ... }`
            Some(vars) => Scope::new(Reach::Own, vars),
            // `CALL { WITH a ... }`
            None => {
                let mut scope = Scope::new(Reach::Own, self.visible());
                (scope.imports, scope.importing) = (true, true);
                scope
            }
        };
        scope.call = true;
        self.scopes.push(scope);
        Open::new(block(Clause::Other), i, true)
    }

    /// The variables `CALL (a, b) {` imports, for the `)` at `close`; `None` when
    /// that closes no such list.
    fn call_import(&self, close: usize) -> Option<Vars> {
        let open = (0..close).rev().find(|o| self.pairs[*o] == close)?;
        if open == 0 || !self.st[open - 1].is("CALL") {
            return None;
        }
        let mut vars = Vars::new();
        for t in &self.st[open + 1..close] {
            if t.is_sign("*") {
                vars.extend(self.visible());
            } else if let Some(var) = self.var(&t.name()).filter(|_| t.is_name()) {
                vars.insert(t.name(), var.clone());
            }
        }
        Some(vars)
    }

    /// A `(` at `i`: a node, a group of patterns, the arguments of a function, the
    /// body of `FOREACH`, or an expression. What opens, and where to go on.
    fn paren(&mut self, i: usize, top: Frame, parent: usize, prev: Option<Tok>) -> (Open, usize) {
        let st = self.st;
        let group = Frame::Paren {
            group: true,
            writes: writes_in(top),
            binds: binds_in(top),
        };
        let expression = Frame::Paren {
            group: false,
            writes: false,
            binds: false,
        };
        if prev.is_some_and(|p| p.is("FOREACH")) {
            self.scopes.push(Scope::new(Reach::Inside, Vars::new()));
            self.define_first(i + 1);
            let body = Frame::Block {
                clause: Clause::Other,
                item: false,
            };
            return (Open::new(body, i, true), i + 1);
        }
        let function = prev.filter(|p| p.kind == Kind::Name || p.kind == Kind::Word && !p.is_any(KEYWORDS));
        if let Some(f) = function {
            if f.is_any(&["shortestPath", "allShortestPaths"]) {
                return (Open::new(group, i, false), i + 1);
            }
            self.scopes.push(Scope::new(Reach::Inside, Vars::new()));
            if f.is_any(&["all", "any", "none", "single", "filter", "extract"]) {
                self.define_first(i + 1);
            } else if f.is("reduce") {
                // `reduce(total = 0, x IN xs | total + x)`
                if is_var(st, i + 1) && st.get(i + 2).is_some_and(|t| t.is_sign("=")) {
                    self.define(&st[i + 1].name(), false);
                }
                if let Some((inner, _)) = inside(st, i) {
                    let first = split_top(inner).first().map_or(0, |part| part.len());
                    self.define_first(i + 2 + first);
                }
            }
            return (Open::new(expression, i, true), i + 1);
        }
        if st.get(i + 1).is_some_and(|t| t.is_sign("(")) {
            return (Open::new(group, i, false), i + 1);
        }
        if node_end(st, i).is_some() {
            let next = self.element(i, false, top, parent);
            return (Open::new(Frame::Node, i, false), next);
        }
        self.scopes.push(Scope::new(Reach::Inside, Vars::new()));
        (Open::new(expression, i, true), i + 1)
    }

    /// A node or relationship pattern that opens at `i`: its variable, its labels
    /// or types and its properties. Where to go on: behind its labels.
    fn element(&mut self, i: usize, relation: bool, top: Frame, parent: usize) -> usize {
        let st = self.st;
        let mut j = i + 1;
        let mut var = String::new();
        if is_var(st, j) {
            var = st[j].name();
            j += 1;
        }
        let mut names: Vec<(String, bool)> = Vec::new();
        if st.get(j).is_some_and(|t| t.is_sign(":") || t.is("IS")) {
            let (found, end) = label_expression(st, j, false);
            names = found;
            j = end;
        }
        let writes = writes_in(top);
        let named = |name: &str| match relation {
            true => graph_relation(name),
            false => graph_label(name),
        };
        let positive: Vec<String> = names.iter().filter(|(_, yes)| *yes).map(|(n, _)| named(n)).collect();
        if binds_in(top) {
            self.bind(&var, &positive, relation);
        }
        for (name, yes) in &names {
            self.uses.note(named(name), writes && *yes);
        }
        if writes {
            let props = match st.get(j).filter(|t| t.is_sign("{")) {
                Some(_) => inside(st, j).map(|(inner, _)| properties(inner)).unwrap_or_default(),
                None => Vec::new(),
            };
            let known = match positive.is_empty() {
                true => self.names_of(&var),
                false => positive.clone(),
            };
            self.elements.push(Element {
                relation,
                names: positive,
                known,
                props,
                open: i,
                close: self.pairs[i],
                parent,
            });
        }
        j
    }

    /// A word that starts a clause, at `i`. Where to go on.
    fn clause(&mut self, i: usize, stack: &mut [Open]) -> usize {
        let st = self.st;
        let word = st[i].text.to_ascii_uppercase();
        let Some(Open {
            frame: Frame::Block { clause: before, .. },
            ..
        }) = stack.last().copied()
        else {
            return i + 1;
        };
        self.settle(&word);
        let next_is = |w: &str| st.get(i + 1).is_some_and(|n| n.is(w));
        let (now, next) = match word.as_str() {
            "MATCH" => (Clause::Match, i + 1),
            "OPTIONAL" if next_is("MATCH") => (Clause::Match, i + 2),
            "CREATE" | "MERGE" | "INSERT" => (Clause::Creates, i + 1),
            "SET" => (Clause::Set, i + 1),
            "REMOVE" => (Clause::Remove, i + 1),
            "DELETE" => (Clause::Delete, i + 1),
            "WHERE" => (Clause::Where { at: i }, i + 1),
            // `DETACH DELETE`
            "DETACH" | "NODETACH" => (before, i + 1),
            // `ON CREATE SET`, `ON MATCH SET`: the `SET` says it.
            "ON" if next_is("CREATE") || next_is("MATCH") => (before, i + 2),
            "WITH" | "RETURN" => {
                self.project(i + 1, word == "RETURN");
                (Clause::Other, i + 1)
            }
            "UNION" => {
                self.union();
                (Clause::Other, i + 1)
            }
            "UNWIND" | "LOAD" => {
                self.alias(i + 1);
                (Clause::Other, i + 1)
            }
            "YIELD" => {
                self.yielded(i + 1);
                (Clause::Other, i + 1)
            }
            _ => (Clause::Other, i + 1),
        };
        if let Some(Open {
            frame: Frame::Block { clause, item },
            ..
        }) = stack.last_mut()
        {
            *clause = now;
            *item = matches!(now, Clause::Set | Clause::Remove | Clause::Delete);
        }
        next
    }

    /// Before a clause: what `WITH` passed on counts from here, and a `CALL { }`
    /// that does not start with `WITH` imports nothing.
    fn settle(&mut self, word: &str) {
        let scope = self.top();
        if let Some(vars) = scope.pending.take() {
            scope.vars = vars;
        }
        if scope.importing {
            scope.importing = false;
            if word != "WITH" {
                scope.vars.clear();
            }
        }
    }

    /// The variables `WITH` or `RETURN` passes on, for its items at `from`: those
    /// it names, with what is known of them, and the new names it gives.
    fn project(&mut self, from: usize, returns: bool) {
        let st = self.st;
        let mut from = from.min(st.len());
        if st.get(from).is_some_and(|t| t.is("DISTINCT")) {
            from += 1;
        }
        let end = clause_end(st, from);
        let mut out = Vars::new();
        for item in split_top(&st[from.min(end)..end]) {
            match item {
                [star] if star.is_sign("*") => out.extend(self.visible()),
                [v] if v.is_name() => {
                    let var = self.var(&v.name()).cloned().unwrap_or_default();
                    out.insert(v.name(), var);
                }
                [expr @ .., word, alias] if word.is("AS") && alias.is_name() => {
                    let var = match expr {
                        [v] if v.is_name() => self.var(&v.name()).cloned().unwrap_or_default(),
                        _ => Var::default(),
                    };
                    out.insert(alias.name(), var);
                }
                _ => {}
            }
        }
        let scope = self.top();
        match returns {
            true => {
                for (name, var) in out {
                    scope.returned.entry(name).or_default().add(&var);
                }
            }
            false => scope.pending = Some(out),
        }
    }

    /// Behind `UNION` the next part of the query starts as the first one did.
    fn union(&mut self) {
        let scope = self.top();
        scope.vars = scope.base.clone();
        scope.pending = None;
        scope.importing = scope.imports;
    }

    /// `UNWIND list AS x`, `LOAD CSV ... AS row`, for what stands at `from`: `x`
    /// is brought in anew.
    fn alias(&mut self, from: usize) {
        let st = self.st;
        let mut from = from.min(st.len());
        // `LOAD CSV WITH HEADERS FROM`: this `WITH` starts no clause.
        while st.get(from).is_some_and(|t| t.is_any(&["CSV", "WITH", "HEADERS"])) {
            from += 1;
        }
        let end = clause_end(st, from);
        let Some(at) = (from..end).rev().find(|k| st[*k].is("AS")) else {
            return;
        };
        if is_var(st, at + 1) {
            let relation =
                st.get(from).is_some_and(|t| t.is("relationships")) && st.get(from + 1).is_some_and(|t| t.is_sign("("));
            self.define(&st[at + 1].name(), relation);
        }
    }

    /// `YIELD a, b AS c`, for its items at `from`: each is brought in anew.
    fn yielded(&mut self, from: usize) {
        let st = self.st;
        let from = from.min(st.len());
        let end = clause_end(st, from);
        for item in split_top(&st[from..end]) {
            if let Some(last) = item.last().filter(|t| t.is_name()) {
                self.define(&last.name(), false);
            }
        }
    }

    /// The first name of an item of `SET`, `REMOVE` or `DELETE`, at `i`: the
    /// variable that is changed. Where to go on, `None` when it is none.
    fn item(&mut self, i: usize, stack: &mut [Open]) -> Option<usize> {
        let st = self.st;
        let Some(Open {
            frame: Frame::Block { clause, item },
            ..
        }) = stack.last_mut()
        else {
            return None;
        };
        if !*item || !is_var(st, i) {
            return None;
        }
        *item = false;
        let clause = *clause;
        let names = self.names_of(&st[i].name());
        for name in &names {
            self.uses.note(name.clone(), true);
        }
        let next = st.get(i + 1);
        if clause != Clause::Delete && next.is_some_and(|n| n.is_sign(":")) {
            // `SET n:Admin`, `REMOVE n:Admin`
            let (labels, end) = label_expression(st, i + 1, false);
            for (name, _) in labels {
                self.uses.note(graph_label(&name), true);
            }
            return Some(end);
        }
        let assigns = next.is_some_and(|n| n.is_sign("."))
            && st.get(i + 2).is_some_and(Tok::is_name)
            && st.get(i + 3).is_some_and(|n| n.is_sign("="));
        if clause == Clause::Set && assigns {
            let value = value_at(st, i + 4);
            self.set.push((names, st[i + 2].name(), literal_kind(value)));
        }
        Some(i + 1)
    }

    /// What the patterns of `CREATE` and `MERGE` and the properties `SET` sets
    /// say about the labels and types, one table each.
    fn described(&self) -> Vec<TableDef> {
        let mut tables: Vec<TableDef> = Vec::new();
        let mut add = |name: &str, props: &[(String, &'static str)], keys: Vec<Key>| {
            let at = match tables.iter().position(|t| t.name == name) {
                Some(at) => at,
                None => {
                    tables.push(TableDef {
                        name: name.to_string(),
                        ..TableDef::default()
                    });
                    tables.len() - 1
                }
            };
            let table = &mut tables[at];
            for (prop, kind) in props {
                match table.columns.iter_mut().find(|c| c.name == *prop) {
                    Some(column) if column.data_type.is_empty() => column.data_type = kind.to_string(),
                    Some(_) => {}
                    None => table.columns.push(property(prop, kind)),
                }
            }
            for key in keys {
                if !table.keys.contains(&key) {
                    table.keys.push(key);
                }
            }
        };
        for e in self.elements.iter().filter(|e| !e.relation) {
            for name in &e.names {
                add(name, &e.props, Vec::new());
            }
        }
        for (k, e) in self.elements.iter().enumerate().filter(|(_, e)| e.relation) {
            let ends = self.ends(k);
            for name in &e.names {
                add(name, &e.props, ends.clone());
            }
        }
        for (names, prop, kind) in &self.set {
            for name in names {
                add(name, &[(prop.clone(), *kind)], Vec::new());
            }
        }
        tables
    }

    /// The keys to the labels the relationship pattern `k` of the elements that
    /// write starts and ends at, where its direction and the labels of its nodes
    /// are known.
    fn ends(&self, k: usize) -> Vec<Key> {
        let written = &self.elements;
        let e = &written[k];
        let before = k
            .checked_sub(1)
            .map(|b| &written[b])
            .filter(|n| !n.relation && n.parent == e.parent);
        let after = written.get(k + 1).filter(|n| !n.relation && n.parent == e.parent);
        let (Some(before), Some(after)) = (before, after) else {
            return Vec::new();
        };
        let between = |from: usize, to: usize, signs: &[&str]| {
            from < to && self.st[from..to].iter().all(|t| signs.iter().any(|s| t.is_sign(s)))
        };
        if !between(before.close + 1, e.open, &["<", "-"]) || !between(e.close + 1, after.open, &["-", ">"]) {
            return Vec::new();
        }
        let left = self.st[before.close + 1..e.open].iter().any(|t| t.is_sign("<"));
        let right = self.st[e.close + 1..after.open].iter().any(|t| t.is_sign(">"));
        let (start, end) = match (left, right) {
            (false, true) => (before, after),
            (true, false) => (after, before),
            _ => return Vec::new(),
        };
        let mut keys: Vec<Key> = start.known.iter().map(|l| relation_end(true, l)).collect();
        keys.extend(end.known.iter().map(|l| relation_end(false, l)));
        keys
    }
}

/// Where the items of a clause that start at `from` end: at the next clause
/// outside of brackets, or at the bracket that closes around them.
fn clause_end(st: &[Tok], from: usize) -> usize {
    let mut depth = 0usize;
    let mut k = from.min(st.len());
    while let Some(t) = st.get(k) {
        match t.kind {
            Kind::Sign if matches!(t.text, "(" | "[" | "{") => depth += 1,
            Kind::Sign if matches!(t.text, ")" | "]" | "}") => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            Kind::Word if depth == 0 && t.is_any(CLAUSES) && !keyword_as_variable(st, k) => break,
            _ => {}
        }
        k += 1;
    }
    k
}

/// Whether the patterns that open directly in a frame write.
fn writes_in(top: Frame) -> bool {
    matches!(
        top,
        Frame::Block {
            clause: Clause::Creates,
            ..
        } | Frame::Paren {
            group: true,
            writes: true,
            ..
        }
    )
}

/// Whether the patterns that open directly in a frame give their variables
/// labels: those of `MATCH`, `CREATE` and `MERGE`, and those of a list, whose
/// variables stay inside it. Not those of a condition (`WHERE NOT (n:Admin)`).
fn binds_in(top: Frame) -> bool {
    match top {
        Frame::Block { clause, .. } => matches!(clause, Clause::Match | Clause::Creates),
        Frame::Paren { group, binds, .. } => group && binds,
        Frame::List => true,
        Frame::Node | Frame::Relation | Frame::Map { .. } => false,
    }
}

/// Whether a label of a variable at `i` says which labels it can have: in the
/// `WHERE` of its block, with no `NOT` or `XOR` in front of it there
/// (`WHERE n:Entity OR n:Episodic`), not in a list or a call of a function.
fn filters_labels(st: &[Tok], stack: &[Open], i: usize) -> bool {
    let Some(Open {
        frame: Frame::Block {
            clause: Clause::Where { at },
            ..
        },
        ..
    }) = stack.last()
    else {
        return false;
    };
    !st[*at + 1..i].iter().any(|t| t.is_any(&["NOT", "XOR"]))
}

/// The names of a label expression that starts with the `:` or `IS` at `j`:
/// `:A:B`, `:A|B`, `:A&!B`, `:(A|B)&!C`, `IS A`, and of types `:T|:U`. Each with
/// false when it stands behind `!`. A name the program puts in (`:$(x)`,
/// `:A{x}`, `:{x}`, `:%s`) ends it and is not given. With `pipe_ends`, a `|`
/// ends it, as in a list (`[x IN xs WHERE x:Admin | x.name]`). Where the
/// expression ends.
fn label_expression(st: &[Tok], mut j: usize, pipe_ends: bool) -> (Vec<(String, bool)>, usize) {
    let mut names = Vec::new();
    let mut expect = false;
    let mut not = false;
    // Whether each group in parentheses that is open stands behind `!`.
    let mut groups: Vec<bool> = Vec::new();
    while let Some(t) = st.get(j) {
        if expect {
            if t.is_sign("!") {
                not = !not;
            } else if t.is_sign(":") && !names.is_empty() {
                // `:A|:B` of the older Cypher.
            } else if t.is_sign("(") {
                groups.push(not);
                not = false;
            } else if t.is_sign("%") {
                // Any label.
                (expect, not) = (false, false);
            } else if t.is_name() {
                if is_put_in(st, j) {
                    return (names, j + 1);
                }
                let negated = groups.iter().fold(not, |a, g| a ^ g);
                names.push((t.name(), !negated));
                (expect, not) = (false, false);
            } else {
                break;
            }
        } else if t.is_sign(")") && !groups.is_empty() {
            groups.pop();
        } else if t.is_sign(":")
            || t.is_sign("&")
            || t.is_sign("|") && !pipe_ends
            || t.is("IS") && names.is_empty() && groups.is_empty()
        {
            expect = true;
        } else {
            break;
        }
        j += 1;
    }
    (names, j)
}

/// Whether the program puts a part of the label at `j` in: `{x}` or `$` touches
/// it, or a `}` stands right in front of it.
fn is_put_in(st: &[Tok], j: usize) -> bool {
    let t = st[j];
    let next = st.get(j + 1).filter(|n| n.start == t.end);
    let before = j
        .checked_sub(1)
        .map(|p| st[p])
        .filter(|p| p.end == t.start && p.is_sign("}"));
    let hole = next.is_some_and(|n| {
        n.is_sign("$")
            || n.kind == Kind::Param
            || n.is_sign("%")
            || n.is_sign("{")
                && match st.get(j + 2) {
                    // `{}` and `{x}` of a format string; a map has `key: value`.
                    Some(inner) if inner.is_sign("}") => true,
                    Some(inner) => inner.is_name() && st.get(j + 3).is_some_and(|c| c.is_sign("}")),
                    None => true,
                }
    });
    hole || before.is_some()
}

/// The properties of a map, `{name: 'x', age: 3}`, with the kind of each value.
fn properties(inner: &[Tok]) -> Vec<(String, &'static str)> {
    let entry = |part: &[Tok]| match part {
        [key, colon, value @ ..] if key.is_name() && colon.is_sign(":") => Some((key.name(), literal_kind(value))),
        _ => None,
    };
    split_top(inner).into_iter().filter_map(entry).collect()
}

/// The tokens of a value that starts at `j`: up to a `,` or a clause outside of
/// brackets.
fn value_at<'t, 'a>(st: &'t [Tok<'a>], j: usize) -> &'t [Tok<'a>] {
    let mut depth = 0usize;
    let mut k = j;
    while let Some(t) = st.get(k) {
        match t.kind {
            Kind::Sign if matches!(t.text, "(" | "[" | "{") => depth += 1,
            Kind::Sign if matches!(t.text, ")" | "]" | "}") => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            Kind::Sign if t.text == "," && depth == 0 => break,
            Kind::Word if depth == 0 && t.is_any(CLAUSES) => break,
            _ => {}
        }
        k += 1;
    }
    &st[j.min(k)..k]
}

/// The kind of a literal: `STRING`, `INTEGER`, `FLOAT`, `BOOLEAN`, `LIST`, or ""
/// when the value is none (a parameter, an expression, `null`).
fn literal_kind(value: &[Tok]) -> &'static str {
    let value = match value {
        [sign, number] if (sign.is_sign("-") || sign.is_sign("+")) && number.kind == Kind::Number => &value[1..],
        _ => value,
    };
    match value {
        [t] if t.kind == Kind::Text => "STRING",
        [t] if t.kind == Kind::Number => {
            let hex = t.text.starts_with("0x") || t.text.starts_with("0X");
            match !hex && t.text.contains(['.', 'e', 'E']) {
                true => "FLOAT",
                false => "INTEGER",
            }
        }
        [t] if t.is_any(&["true", "false"]) => "BOOLEAN",
        [open, ..] if open.is_sign("[") && pairs(value).first() == Some(&(value.len() - 1)) => "LIST",
        _ => "",
    }
}

/// A property as a column.
fn property(name: &str, kind: &str) -> ColumnDef {
    ColumnDef {
        name: name.to_string(),
        data_type: kind.to_string(),
        certain: true,
        ..ColumnDef::default()
    }
}

/// What a script has said about each label and type: a description that says
/// nothing new is left out, so that a script of a thousand `CREATE` is one. A
/// column whose kind was not known before is new.
#[derive(Default)]
struct Said {
    /// Table -> its columns with their kind, and the names of its keys.
    known: HashMap<String, (HashMap<String, String>, HashSet<String>)>,
}

impl Said {
    fn keep_new(&mut self, tables: Vec<TableDef>) -> Vec<SchemaOp> {
        let mut out = Vec::new();
        for mut table in tables {
            let is_new = !self.known.contains_key(&table.name);
            let (columns, keys) = self.known.entry(table.name.clone()).or_default();
            table.columns.retain(|c| match columns.get_mut(&c.name) {
                None => {
                    columns.insert(c.name.clone(), c.data_type.clone());
                    true
                }
                Some(kind) if kind.is_empty() && !c.data_type.is_empty() => {
                    kind.clone_from(&c.data_type);
                    true
                }
                Some(_) => false,
            });
            table.keys.retain(|k| keys.insert(k.name.clone()));
            if is_new || !table.columns.is_empty() || !table.keys.is_empty() {
                out.push(SchemaOp::CreateTable(table));
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Constraints and indexes
// ---------------------------------------------------------------------------

/// `CREATE CONSTRAINT ...`, behind the word `CONSTRAINT`.
fn constraint(st: &[Tok]) -> Vec<SchemaOp> {
    let (name, mut j) = key_name(st, 0);
    if !st.get(j).is_some_and(|t| t.is_any(&["FOR", "ON"])) {
        return vec![unread("", "a constraint that is not understood")];
    }
    j += 1;
    let Some(rule) = (j..st.len()).find(|k| st[*k].is_any(&["REQUIRE", "ASSERT"])) else {
        return vec![unread("", "a constraint that is not understood")];
    };
    let tables = targets(&st[j..rule]);
    let mut k = rule + 1;
    // `exists(n.p)` of Neo4j 4.
    let exists = st.get(k).is_some_and(|t| t.is("exists")) && st.get(k + 1).is_some_and(|t| t.is_sign("("));
    if exists {
        k += 1;
    }
    let (props, behind) = property_list(st, k);
    // Without a label, as where the program puts it in, nothing is known.
    let Some(table) = tables.first() else { return Vec::new() };
    if props.is_empty() {
        return vec![unread(table, "a constraint that is not understood")];
    }
    let mut k = behind;
    let mut columns: Vec<ColumnDef> = props.iter().map(|p| property(p, "")).collect();
    let mut keys = Vec::new();
    let options_at = (k..st.len()).find(|o| st[*o].is("OPTIONS"));
    let options = options_at.map(|o| options(&st[o + 1..])).unwrap_or_default();
    if exists {
        columns.iter_mut().for_each(|c| c.nullable = Some(false));
    } else if st.get(k).is_some_and(|t| t.is("IS")) {
        k += 1;
        let rest = &st[k..options_at.unwrap_or(st.len())];
        let words: Vec<String> = rest.iter().map(|t| t.text.to_ascii_uppercase()).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let kind = match words.as_slice() {
            ["NOT", "NULL"] => None,
            [.., "UNIQUE"] => Some(KeyKind::Unique),
            [.., "KEY"] => Some(KeyKind::Primary),
            _ => {
                // `IS :: STRING`, `IS TYPED LIST<STRING NOT NULL>`
                let typed = match rest.first() {
                    Some(t) if t.is_sign("::") => &rest[1..],
                    Some(t) if t.is("TYPED") => &rest[1..],
                    _ => return vec![unread(table, "a constraint that is not understood")],
                };
                let data_type = type_text(typed);
                columns.iter_mut().for_each(|c| c.data_type.clone_from(&data_type));
                None
            }
        };
        match kind {
            Some(kind) => {
                if kind == KeyKind::Primary {
                    columns.iter_mut().for_each(|c| c.nullable = Some(false));
                }
                keys.push(Key {
                    kind,
                    name: name.clone(),
                    columns: props.clone(),
                    options,
                    ..Key::default()
                });
            }
            None if words == ["NOT", "NULL"] => columns.iter_mut().for_each(|c| c.nullable = Some(false)),
            None => {}
        }
    } else {
        return vec![unread(table, "a constraint that is not understood")];
    }
    vec![SchemaOp::CreateTable(TableDef {
        name: table.clone(),
        columns,
        keys,
        ..TableDef::default()
    })]
}

/// `CREATE [kind] INDEX ...`, behind the word `CREATE`: `FOR (n:L) ON (n.p)`
/// of Neo4j 4 and 5, and `ON :L(p)` of Neo4j 3 and Memgraph, whose `EDGE INDEX`
/// is of a relationship type and whose settings stand behind `WITH CONFIG`.
fn index(st: &[Tok]) -> Vec<SchemaOp> {
    let mut j = 0;
    let mut method = match st.first() {
        Some(t) if t.is_any(INDEX_KINDS) => {
            j += 1;
            t.text.to_ascii_lowercase()
        }
        _ => String::new(),
    };
    let edge = method == "edge";
    if edge {
        method.clear();
    }
    let (name, mut j) = key_name(st, j + 1);
    let settings = |from: usize| match (from..st.len()).find(|o| st[*o].is_any(&["OPTIONS", "CONFIG"])) {
        Some(o) => options(&st[o + 1..]),
        None => String::new(),
    };
    if st.get(j).is_some_and(|t| t.is("ON")) && st.get(j + 1).is_some_and(|t| t.is_sign(":")) {
        let Some(label) = st.get(j + 2).filter(|t| t.is_name()) else {
            return Vec::new();
        };
        let Some((inner, behind)) = st.get(j + 3).filter(|t| t.is_sign("(")).and_then(|_| inside(st, j + 3)) else {
            // An index of all nodes with a label says no property.
            return Vec::new();
        };
        let columns: Vec<String> = split_top(inner)
            .iter()
            .filter_map(|p| p.first().map(Tok::name))
            .collect();
        let table = match edge {
            true => graph_relation(&label.name()),
            false => graph_label(&label.name()),
        };
        return indexed(&[table], name, method, columns, settings(behind));
    }
    if !st.get(j).is_some_and(|t| t.is("FOR")) {
        return Vec::new();
    }
    j += 1;
    let Some(on) = (j..st.len()).find(|k| st[*k].is("ON")) else {
        return Vec::new();
    };
    let tables = targets(&st[j..on]);
    let mut k = on + 1;
    // `ON EACH [n.a, n.b]` of a full-text index; `ON EACH labels(n)` of a lookup.
    if st.get(k).is_some_and(|t| t.is("EACH")) {
        k += 1;
        if !st.get(k).is_some_and(|t| t.is_sign("[")) {
            return Vec::new();
        }
    }
    let (columns, behind) = property_list(st, k);
    if tables.is_empty() || columns.is_empty() {
        return Vec::new();
    }
    indexed(&tables, name, method, columns, settings(behind))
}

/// One index of each table, each with its columns.
fn indexed(tables: &[String], name: String, method: String, columns: Vec<String>, options: String) -> Vec<SchemaOp> {
    let key = Key {
        kind: KeyKind::Index,
        name,
        columns: columns.clone(),
        method,
        options,
        ..Key::default()
    };
    let of = |table: &String| {
        SchemaOp::CreateTable(TableDef {
            name: table.clone(),
            columns: columns.iter().map(|c| property(c, "")).collect(),
            keys: vec![key.clone()],
            ..TableDef::default()
        })
    };
    tables.iter().map(of).collect()
}

/// `DROP CONSTRAINT name`, `DROP INDEX name`, behind the word `DROP`; the forms
/// without a name of Neo4j 3 and 4 for their label or type (`DROP INDEX ON
/// :L(p)`, `DROP CONSTRAINT ON (n:L) ASSERT ...`, `ON ()-[r:T]-() ASSERT ...`).
fn drop_key(st: &[Tok]) -> Vec<SchemaOp> {
    let Some(name) = st.get(1) else { return Vec::new() };
    if name.is("ON") {
        let rest = &st[2..];
        let table = match rest.first() {
            Some(t) if t.is_sign(":") => rest
                .get(1)
                .filter(|t| t.is_name() && !is_put_in(rest, 1))
                .map(|l| graph_label(&l.name()))
                .unwrap_or_default(),
            Some(_) => {
                let rule = rest.iter().position(|t| t.is_any(&["ASSERT", "REQUIRE"]));
                let pattern = &rest[..rule.unwrap_or(rest.len())];
                targets(pattern).into_iter().next().unwrap_or_default()
            }
            None => String::new(),
        };
        // Without a label, as where the program puts it in, nothing is known.
        if table.is_empty() {
            return Vec::new();
        }
        return vec![SchemaOp::DropKey {
            table,
            name: String::new(),
        }];
    }
    if !name.is_name() {
        return Vec::new();
    }
    vec![SchemaOp::DropKey {
        table: String::new(),
        name: name.name(),
    }]
}

/// The name of a constraint or index at `j`, and the place behind it and behind
/// `IF NOT EXISTS`. "" when none is written.
fn key_name(st: &[Tok], mut j: usize) -> (String, usize) {
    let mut name = String::new();
    let t = st.get(j);
    if let Some(behind) = behind_put_in_name(st, j) {
        // `{name}`, `idx_{name}`: a name the program puts in is not known.
        j = behind;
    } else if t.is_some_and(|t| t.is_name() && !t.is_any(&["FOR", "ON", "IF"])) {
        name = st[j].name();
        j += 1;
    } else if t.is_some_and(|t| t.kind == Kind::Param) {
        j += 1;
    }
    if st.get(j).is_some_and(|t| t.is("IF")) {
        j += 3;
    }
    (name, j)
}

/// The place behind a name at `j` that the program puts a part of in: `{x}`,
/// `idx_{x}`, `{x}_idx`. None when the name at `j` has no such part.
fn behind_put_in_name(st: &[Tok], j: usize) -> Option<usize> {
    let mut k = j;
    let mut put_in = false;
    while let Some(t) = st.get(k) {
        if k > j && st[k - 1].end != t.start {
            break;
        }
        if t.is_sign("{") {
            let close = (k..st.len()).find(|c| st[*c].is_sign("}"))?;
            put_in = true;
            k = close + 1;
        } else if t.is_name() && !(k == j && t.is_any(&["FOR", "ON", "IF"])) {
            k += 1;
        } else {
            break;
        }
    }
    put_in.then_some(k)
}

/// The labels or types a pattern of a constraint or index is for: `(n:L)`,
/// `(n:A|B)`, `()-[r:T]-()`.
fn targets(pattern: &[Tok]) -> Vec<String> {
    let relation = pattern.iter().position(|t| t.is_sign("["));
    let from = match relation {
        Some(at) => at,
        None => match pattern.iter().position(|t| t.is_sign("(")) {
            Some(at) => at,
            None => return Vec::new(),
        },
    };
    let colon = (from + 1..pattern.len()).find(|k| pattern[*k].is_sign(":") || pattern[*k].is("IS"));
    let Some(colon) = colon else { return Vec::new() };
    let (names, _) = label_expression(pattern, colon, false);
    let named = |(name, _): (String, bool)| match relation {
        Some(_) => graph_relation(&name),
        None => graph_label(&name),
    };
    names.into_iter().filter(|(_, yes)| *yes).map(named).collect()
}

/// The properties at `j`: `n.p`, `(n.a, n.b)`, `[n.a, n.b]`, `n.a, n.b`. Where
/// they end.
fn property_list(st: &[Tok], j: usize) -> (Vec<String>, usize) {
    let one = |part: &[Tok]| match part {
        [var, dot, prop] if var.is_name() && dot.is_sign(".") && prop.is_name() => Some(prop.name()),
        _ => None,
    };
    match st.get(j) {
        Some(t) if t.is_sign("(") || t.is_sign("[") => {
            let Some((inner, behind)) = inside(st, j) else {
                return (Vec::new(), st.len());
            };
            let found: Vec<String> = split_top(inner).into_iter().filter_map(one).collect();
            (found, behind)
        }
        // `n.a, n.b` of Memgraph.
        Some(_) => {
            let mut found = Vec::new();
            let mut k = j;
            while let Some(prop) = st.get(k..k + 3).and_then(one) {
                found.push(prop);
                k += 3;
                if !(st.get(k).is_some_and(|t| t.is_sign(",")) && st.get(k + 1..k + 4).and_then(one).is_some()) {
                    break;
                }
                k += 1;
            }
            (found, k)
        }
        None => (Vec::new(), st.len()),
    }
}

/// The `OPTIONS {...}` that start at the brace in front of `st`, in one spelling:
/// `dimensions = 1536, similarity = cosine` for `indexConfig: {`vector.dimensions`:
/// 1536, `vector.similarity_function`: 'cosine'}`.
fn options(st: &[Tok]) -> String {
    let Some((inner, _)) = st.first().filter(|t| t.is_sign("{")).and_then(|_| inside(st, 0)) else {
        return String::new();
    };
    let mut out: Vec<String> = Vec::new();
    for part in split_top(inner) {
        let [key, colon, value @ ..] = part else { continue };
        if !colon.is_sign(":") {
            continue;
        }
        let key = key.name();
        let nested = value.first().is_some_and(|t| t.is_sign("{"));
        if key.eq_ignore_ascii_case("indexConfig") && nested {
            let Some((config, _)) = inside(value, 0) else { continue };
            for entry in split_top(config) {
                let [key, colon, value @ ..] = entry else { continue };
                if colon.is_sign(":") {
                    out.push(format!("{} = {}", setting(&key.name()), value_text(value)));
                }
            }
        } else {
            out.push(format!("{key} = {}", value_text(value)));
        }
    }
    out.join(", ")
}

/// A setting of an index without the name of its kind: `vector.dimensions` is
/// `dimensions`, `vector.similarity_function` is `similarity`.
fn setting(key: &str) -> String {
    let key = ["vector.", "fulltext."]
        .iter()
        .find_map(|kind| key.strip_prefix(kind))
        .unwrap_or(key);
    match key {
        "similarity_function" => "similarity".to_string(),
        key => key.to_string(),
    }
}

/// A value as it is meant: a string without its quotes, all else as written.
fn value_text(value: &[Tok]) -> String {
    match value {
        [t] if t.kind == Kind::Text => t.text.to_string(),
        _ => type_text(value),
    }
}

/// Tokens in one spelling: a space between words, none around brackets and in
/// front of a comma: `LIST<STRING NOT NULL>`, `STRUCT(a INT64, b STRING)`.
fn type_text(toks: &[Tok]) -> String {
    let mut out = String::new();
    for (i, t) in toks.iter().enumerate() {
        let before = i.checked_sub(1).map(|p| toks[p]);
        let joined = before.is_none_or(|b| {
            b.is_sign("(")
                || b.is_sign("[")
                || b.is_sign("<")
                || b.is_sign(".")
                || b.is_sign("-")
                || [")", "(", "]", "[", "<", ">", ",", "."].iter().any(|s| t.is_sign(s))
        });
        if !joined {
            out.push(' ');
        }
        match t.kind {
            Kind::Text => {
                out.push('\'');
                out.push_str(t.text);
                out.push('\'');
            }
            _ => out.push_str(&t.name()),
        }
    }
    out
}

fn unread(table: &str, why: &str) -> SchemaOp {
    SchemaOp::Unread {
        table: table.to_string(),
        why: why.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Kuzu and LadybugDB
// ---------------------------------------------------------------------------

/// The tables that `CREATE NODE TABLE` and `CREATE REL TABLE` of a text make, by
/// their name in small letters: whether each holds relationships, and the name
/// as it is written there. Kuzu does not tell names apart by case.
fn kuzu_kinds(all: &[&[Tok]]) -> HashMap<String, (bool, String)> {
    let mut kinds = HashMap::new();
    for st in all.iter().filter(|st| opening(st) == Opening::Kuzu) {
        let i = head(st);
        let relation = st[i + 1].is("REL");
        let mut j = i + 3;
        if st.get(j).is_some_and(|t| t.is("GROUP")) {
            j += 1;
        }
        if st.get(j).is_some_and(|t| t.is("IF")) {
            j += 3;
        }
        if let Some(name) = st.get(j).filter(|t| t.is_name()) {
            kinds.insert(name.name().to_lowercase(), (relation, name.name()));
        }
    }
    kinds
}

/// The graph name of a table of Kuzu, as the text makes it: a relationship type
/// when it makes it with `CREATE REL TABLE`, a label with `CREATE NODE TABLE`.
/// `None` when the text does not make it: then it is not known which it is.
fn kuzu_name(kinds: &HashMap<String, (bool, String)>, name: &str) -> Option<String> {
    kinds.get(&name.to_lowercase()).map(|(relation, made)| match relation {
        true => graph_relation(made),
        false => graph_label(made),
    })
}

/// `CREATE NODE TABLE ...` and `CREATE REL TABLE [GROUP] ...`, behind `CREATE`.
fn kuzu_table(st: &[Tok]) -> Vec<SchemaOp> {
    let relation = st[0].is("REL");
    let mut j = 2;
    if st.get(j).is_some_and(|t| t.is("GROUP")) {
        j += 1;
    }
    let if_missing = st.get(j).is_some_and(|t| t.is("IF"));
    if if_missing {
        j += 3;
    }
    let Some(name) = st.get(j).filter(|t| t.is_name()) else {
        return Vec::new();
    };
    let name = match relation {
        true => graph_relation(&name.name()),
        false => graph_label(&name.name()),
    };
    let mut table = TableDef {
        name: name.clone(),
        if_missing,
        ..TableDef::default()
    };
    let Some((body, _)) = st.get(j + 1).filter(|t| t.is_sign("(")).and_then(|_| inside(st, j + 1)) else {
        return vec![SchemaOp::CreateTable(table)];
    };
    for part in split_top(body) {
        let first = part[0];
        if first.is("FROM") {
            // `FROM User TO City`
            let to = part.iter().position(|t| t.is("TO"));
            let (Some(from), Some(to)) = (part.get(1), to.and_then(|t| part.get(t + 1))) else {
                continue;
            };
            for mut key in [relation_end(true, &from.name()), relation_end(false, &to.name())] {
                if !table.keys.iter().any(|known| known.name == key.name) {
                    key.line = first.place();
                    table.keys.push(key);
                }
            }
        } else if first.is("PRIMARY") && part.get(1).is_some_and(|t| t.is("KEY")) {
            let columns: Vec<String> = match inside(part, 2) {
                Some((inner, _)) => split_top(inner).iter().map(|p| p[0].name()).collect(),
                None => Vec::new(),
            };
            primary(&mut table, columns, first.place());
        } else if part.len() == 1
            && first.text.contains('_')
            && first.text.chars().all(|c| c.is_ascii_uppercase() || c == '_')
        {
            // `MANY_ONE` and the like: how many of them a node can have.
            table.comment = first.text.to_lowercase().replace('_', " to ");
        } else if let Some((column, is_primary)) = kuzu_column(part) {
            let (column_name, line) = (column.name.clone(), column.line);
            table.columns.push(column);
            if is_primary {
                primary(&mut table, vec![column_name], line);
            }
        }
    }
    vec![SchemaOp::CreateTable(table)]
}

/// The primary key of a table of Kuzu, whose columns are never null.
fn primary(table: &mut TableDef, columns: Vec<String>, line: i64) {
    for column in table.columns.iter_mut().filter(|c| columns.contains(&c.name)) {
        column.nullable = Some(false);
    }
    table.keys.push(Key {
        kind: KeyKind::Primary,
        columns,
        line,
        ..Key::default()
    });
}

/// `name TYPE [DEFAULT value] [PRIMARY KEY]` of Kuzu, and whether it is the
/// primary key; `None` when it is no column. The name may be a word like
/// `default`: what follows it is read from its type on.
fn kuzu_column(part: &[Tok]) -> Option<(ColumnDef, bool)> {
    let (name, rest) = part.split_first()?;
    if !name.is_name() || !rest.first().is_some_and(Tok::is_name) {
        return None;
    }
    let stop = |t: &Tok| t.is_any(&["DEFAULT", "PRIMARY"]);
    let type_end = rest.iter().position(stop).unwrap_or(rest.len());
    let data_type = type_text(&rest[..type_end]);
    let is_primary = rest.windows(2).any(|w| w[0].is("PRIMARY") && w[1].is("KEY"));
    let default = rest.iter().position(|t| t.is("DEFAULT")).map(|d| {
        let end = (d + 1..rest.len())
            .find(|k| rest[*k].is("PRIMARY"))
            .unwrap_or(rest.len());
        type_text(&rest[d + 1..end])
    });
    let column = ColumnDef {
        name: name.name(),
        generated: data_type.eq_ignore_ascii_case("SERIAL"),
        data_type,
        // Kuzu has no `NOT NULL`: only the primary key is never null.
        nullable: Some(!is_primary),
        default,
        certain: true,
        line: name.place(),
        ..ColumnDef::default()
    };
    Some((column, is_primary))
}

/// `ALTER TABLE` and `DROP TABLE` in a text of Kuzu.
fn kuzu_change(st: &[Tok], kinds: &HashMap<String, (bool, String)>) -> Vec<SchemaOp> {
    let is = |k: usize, word: &str| st.get(k).is_some_and(|t| t.is(word));
    let (alter, drop) = (is(0, "ALTER") && is(1, "TABLE"), is(0, "DROP") && is(1, "TABLE"));
    if !alter && !drop {
        return Vec::new();
    }
    let mut j = 2;
    if is(j, "IF") {
        j += 2;
    }
    let Some(name) = st.get(j).filter(|t| t.is_name()).map(Tok::name) else {
        return Vec::new();
    };
    let Some(table) = kuzu_name(kinds, &name) else {
        let why = format!("changes the table {name}, and nothing here says whether it holds nodes or relationships");
        return vec![unread("", &why)];
    };
    if drop {
        return vec![SchemaOp::DropTable { table }];
    }
    let rest = &st[j + 1..];
    let word = |k: usize, w: &str| rest.get(k).is_some_and(|t| t.is(w));
    let name_at = |k: usize| rest.get(k).filter(|t| t.is_name()).map(Tok::name);
    let op = if word(0, "ADD") {
        let from = if word(1, "IF") { 4 } else { 1 };
        // Kuzu adds no key to a table that is there.
        let key = word(from, "PRIMARY") && word(from + 1, "KEY");
        match rest.get(from..).and_then(kuzu_column).filter(|_| !key) {
            Some((column, _)) => SchemaOp::AddColumn { table, column },
            None => return vec![unread(&table, "ALTER TABLE that is not understood")],
        }
    } else if word(0, "DROP") {
        let from = if word(1, "IF") { 3 } else { 1 };
        let Some(column) = name_at(from) else { return Vec::new() };
        SchemaOp::DropColumn { table, column }
    } else if word(0, "RENAME") && word(1, "TO") {
        let Some(to) = name_at(2) else { return Vec::new() };
        let to = match table.starts_with('[') {
            true => graph_relation(&to),
            false => graph_label(&to),
        };
        SchemaOp::RenameTable { table, to }
    } else if word(0, "RENAME") && word(2, "TO") {
        let (Some(column), Some(to)) = (name_at(1), name_at(3)) else {
            return Vec::new();
        };
        SchemaOp::RenameColumn { table, column, to }
    } else {
        return vec![unread(&table, "ALTER TABLE that is not understood")];
    };
    vec![op]
}

#[cfg(test)]
#[path = "cypher_tests.rs"]
mod tests;
