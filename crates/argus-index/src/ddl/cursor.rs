//! Steps through the tokens of one statement: words, names, types, expressions.

use super::lex::{Kind, Token};

#[derive(Debug, Clone, Copy)]
pub(super) struct Cursor<'t, 'a> {
    pub sql: &'a str,
    pub toks: &'t [Token<'a>],
    pub at: usize,
}

/// A name as it is written.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Name {
    /// With its schema in front when one is written; "" when a part of it is
    /// made at run time.
    pub text: String,
    /// False when something unknown stands in front of it (`${prefix}orders`).
    pub certain: bool,
    /// Written in quotes: any word can be a name then.
    pub quoted: bool,
}

/// The type of a column.
#[derive(Debug, Default)]
pub(super) struct DataType {
    pub text: String,
    /// One every database knows, which prose does not have behind a word.
    pub known: bool,
    /// It is written that a type stands here: `vector(${size})` is one, while
    /// `${type}` can say more than a type.
    pub certain: bool,
}

/// Types of the databases, in lower case. They tell SQL from prose and the
/// column `key varchar(20)` from the index `key name (id)`.
const TYPES: &[&str] = &[
    "bigint",
    "bignumeric",
    "bigserial",
    "binary",
    "binary_double",
    "binary_float",
    "bit",
    "blob",
    "bool",
    "boolean",
    "box",
    "bytea",
    "char",
    "character",
    "cidr",
    "citext",
    "clob",
    "date",
    "daterange",
    "datetime",
    "datetime2",
    "datetime64",
    "datetimeoffset",
    "dec",
    "decimal",
    "double",
    "enum",
    "float",
    "float32",
    "float4",
    "float64",
    "float8",
    "geography",
    "geometry",
    "halfvec",
    "hierarchyid",
    "hstore",
    "image",
    "inet",
    "int",
    "int128",
    "int16",
    "int2",
    "int256",
    "int32",
    "int4",
    "int4range",
    "int64",
    "int8",
    "int8range",
    "integer",
    "interval",
    "json",
    "jsonb",
    "jsonpath",
    "long",
    "longblob",
    "longtext",
    "lowcardinality",
    "ltree",
    "macaddr",
    "mediumblob",
    "mediumint",
    "mediumtext",
    "money",
    "nchar",
    "nclob",
    "ntext",
    "nullable",
    "number",
    "numeric",
    "numrange",
    "nvarchar",
    "nvarchar2",
    "oid",
    "point",
    "raw",
    "real",
    "rowversion",
    "serial",
    "serial4",
    "serial8",
    "set",
    "smalldatetime",
    "smallint",
    "smallmoney",
    "smallserial",
    "sparsevec",
    "sql_variant",
    "string",
    "text",
    "time",
    "timestamp",
    "timestamp_ltz",
    "timestamp_ntz",
    "timestamp_tz",
    "timestamptz",
    "timetz",
    "timeuuid",
    "tinyblob",
    "tinyint",
    "tinytext",
    "tsquery",
    "tsrange",
    "tstzrange",
    "tsvector",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uniqueidentifier",
    "unsigned",
    "uuid",
    "varbinary",
    "varbit",
    "varchar",
    "varchar2",
    "vector",
    "xml",
    "year",
];

/// Words that go on with a type that has begun.
const TYPE_GOES_ON: &[&str] = &[
    "PRECISION",
    "VARYING",
    "UNSIGNED",
    "SIGNED",
    "ZEROFILL",
    "ARRAY",
    "LARGE",
    "OBJECT",
    "BIG",
    "INT",
    "INTEGER",
    "CHAR",
    "VARCHAR",
    "RAW",
];

/// The fields of an interval: `interval day to second`.
const INTERVAL: &[&str] = &["YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND", "TO"];

/// Words that start an option of a column. The type is over there.
pub(super) const OPTIONS: &[&str] = &[
    "AS",
    "AUTOINCREMENT",
    "AUTO_INCREMENT",
    "CHECK",
    "COLLATE",
    "CONSTRAINT",
    "DEFAULT",
    "GENERATED",
    "IDENTITY",
    "NOT",
    "NULL",
    "PRIMARY",
    "REFERENCES",
    "UNIQUE",
];

/// Words that are never the name of a table or column without quotes. Most are
/// reserved in every database, the others belong to sentences.
const NO_NAMES: &[&str] = &[
    "ALL", "AND", "AS", "BY", "CREATE", "DISTINCT", "DROP", "EACH", "FOR", "FROM", "GROUP", "HAVING", "IF", "IN",
    "INTO", "IS", "NOT", "NULL", "OF", "ON", "OR", "ORDER", "SELECT", "SET", "TABLE", "THAT", "THE", "THEIR", "THESE",
    "THIS", "THOSE", "TO", "UNION", "VALUES", "WHERE", "WHICH", "WITH", "YOUR",
];

/// Splits a name into what is written and what is filled in (`None`).
fn split_holes(text: &str) -> Vec<Option<&str>> {
    // No name is that long; a long text with many braces would take its time.
    if text.len() > 256 {
        return vec![Some(text)];
    }
    let mut parts = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let hole = &text[at..];
        let len = if hole.starts_with('{') || hole.starts_with("${") {
            hole.find('}')
                .map(|i| i + 1 + usize::from(hole[i + 1..].starts_with('}')))
        } else if hole.starts_with("%s") || hole.starts_with("%I") {
            Some(2)
        } else if c == '$' && at == 0 {
            Some(
                hole.find(|c: char| c != '$' && c != '_' && !c.is_alphanumeric())
                    .unwrap_or(hole.len()),
            )
        } else {
            None
        };
        let Some(len) = len else {
            at += c.len_utf8();
            continue;
        };
        if from < at {
            parts.push(Some(&text[from..at]));
        }
        parts.push(None);
        at += len;
        from = at;
    }
    if from < text.len() {
        parts.push(Some(&text[from..]));
    }
    parts
}

/// The tokens as they are written, with one space where space or a comment is.
pub(super) fn written(sql: &str, toks: &[Token]) -> String {
    let mut out = String::new();
    let mut end = None;
    for t in toks {
        if end.is_some_and(|e| e < t.start) {
            out.push(' ');
        }
        out.push_str(&sql[t.start..t.end]);
        end = Some(t.end);
    }
    out
}

/// A type in one spelling: one space between words and behind a comma, none
/// around parentheses; a name in quotes loses them.
fn type_text(sql: &str, toks: &[Token]) -> String {
    let mut out = String::new();
    for (i, t) in toks.iter().enumerate() {
        let before = i.checked_sub(1).map(|p| &toks[p]);
        let joined = before.is_none_or(|b| {
            b.is_sign("(")
                || b.is_sign("[")
                || b.is_sign(".")
                || (b.end == t.start && !b.is_sign(","))
                || [")", "(", "]", "[", ",", "."].iter().any(|s| t.is_sign(s))
        });
        if !joined {
            out.push(' ');
        }
        match t.kind {
            Kind::Name => out.push_str(&t.plain(sql)),
            _ => out.push_str(&sql[t.start..t.end]),
        }
    }
    out
}

/// Types with other types in `<...>`: `map<text, int>`, `ARRAY<STRUCT<...>>`.
const HOLD_TYPES: &[&str] = &[
    "ARRAY",
    "FROZEN",
    "LIST",
    "MAP",
    "ROW",
    "SET",
    "STRUCT",
    "TUPLE",
    "UNIONTYPE",
    "VECTOR",
];

/// The index behind the `<...>` of such a type that starts at `at`.
fn behind_held(toks: &[Token], at: usize) -> Option<usize> {
    let open = toks.get(at + 1)?;
    if !toks[at].is_any(HOLD_TYPES) || !open.is_sign("<") || toks[at].end != open.start {
        return None;
    }
    let mut depth = 0usize;
    // No type is longer than this; a text full of `<` stays cheap.
    for (i, t) in toks.iter().enumerate().skip(at + 1).take(400) {
        if t.is_sign("<") {
            depth += 1;
        } else if t.is_sign(">") {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

/// The parts between the commas that stand in no parenthesis.
pub(super) fn split<'t, 'a>(toks: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut out = Vec::new();
    let (mut depth, mut from, mut behind) = (0usize, 0, 0);
    for (i, t) in toks.iter().enumerate() {
        if i < behind {
            continue;
        }
        if t.kind != Kind::Sign {
            behind = behind_held(toks, i).unwrap_or(0);
            continue;
        }
        match t.text {
            "(" | "[" => depth += 1,
            ")" | "]" => depth = depth.saturating_sub(1),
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

impl<'t, 'a> Cursor<'t, 'a> {
    pub fn new(sql: &'a str, toks: &'t [Token<'a>]) -> Self {
        Cursor { sql, toks, at: 0 }
    }

    /// The same text, other tokens of it.
    pub fn over<'u>(&self, toks: &'u [Token<'a>]) -> Cursor<'u, 'a> {
        Cursor::new(self.sql, toks)
    }

    pub fn peek(&self, ahead: usize) -> Option<&'t Token<'a>> {
        self.toks.get(self.at + ahead)
    }

    pub fn rest(&self) -> &'t [Token<'a>] {
        &self.toks[self.at.min(self.toks.len())..]
    }

    pub fn done(&self) -> bool {
        self.at >= self.toks.len()
    }

    pub fn is(&self, word: &str) -> bool {
        self.peek(0).is_some_and(|t| t.is(word))
    }

    pub fn is_any(&self, words: &[&str]) -> bool {
        self.peek(0).is_some_and(|t| t.is_any(words))
    }

    pub fn is_sign(&self, sign: &str) -> bool {
        self.peek(0).is_some_and(|t| t.is_sign(sign))
    }

    /// Steps over these words (one space between them) when all stand here.
    pub fn eat(&mut self, words: &str) -> bool {
        let mut n = 0;
        for word in words.split(' ') {
            if !self.peek(n).is_some_and(|t| t.is(word)) {
                return false;
            }
            n += 1;
        }
        self.at += n;
        true
    }

    /// Steps over any of these words, in any order.
    pub fn eat_any(&mut self, words: &[&str]) {
        while self.is_any(words) {
            self.at += 1;
        }
    }

    pub fn eat_sign(&mut self, sign: &str) -> bool {
        let there = self.is_sign(sign);
        self.at += usize::from(there);
        there
    }

    /// The tokens inside the parenthesis that opens here; goes behind it.
    pub fn paren(&mut self) -> Option<&'t [Token<'a>]> {
        self.enclosed("(", ")")
    }

    /// Whether the parenthesis that opens here is closed. A text that is cut off
    /// is not.
    pub fn closes(&self) -> bool {
        let mut c = *self;
        c.paren().is_some() && c.toks[c.at - 1].is_sign(")")
    }

    fn enclosed(&mut self, open: &str, close: &str) -> Option<&'t [Token<'a>]> {
        if !self.is_sign(open) {
            return None;
        }
        let from = self.at + 1;
        let mut depth = 0usize;
        while let Some(t) = self.peek(0) {
            self.at += 1;
            if t.is_sign(open) {
                depth += 1;
            } else if t.is_sign(close) {
                depth -= 1;
                if depth == 0 {
                    return Some(&self.toks[from..self.at - 1]);
                }
            }
        }
        Some(&self.toks[from.min(self.toks.len())..])
    }

    /// The literal here, as its value.
    pub fn text(&mut self) -> Option<String> {
        let t = self.peek(0)?;
        // MySQL has strings in double quotes too.
        if !matches!(t.kind, Kind::Text | Kind::Name | Kind::Body) {
            return None;
        }
        self.at += 1;
        Some(t.plain(self.sql))
    }

    /// One part of a name: what is written of it, and whether that is all.
    /// `None` when no name stands here.
    fn name_part(&mut self) -> Option<(Option<String>, bool, bool)> {
        let first = self.peek(0)?;
        if !matches!(first.kind, Kind::Word | Kind::Name | Kind::Hole) {
            return None;
        }
        let mut parts: Vec<Option<String>> = Vec::new();
        let mut quoted = false;
        let mut end = first.start;
        let mut holes = false;
        while let Some(t) = self.peek(0).filter(|t| t.start == end) {
            match t.kind {
                Kind::Hole => parts.push(None),
                Kind::Name if parts.is_empty() => {
                    quoted = true;
                    let plain = t.plain(self.sql);
                    parts.extend(split_holes(&plain).into_iter().map(|p| p.map(str::to_string)));
                }
                Kind::Word | Kind::Number if parts.is_empty() || holes || parts.last() == Some(&None) => {
                    parts.push(Some(t.text.to_string()));
                }
                _ => break,
            }
            holes |= parts.contains(&None);
            end = t.end;
            self.at += 1;
            // `orders_${year}`: only a hole goes on with a word.
            if !holes && !self.peek(0).is_some_and(|n| n.kind == Kind::Hole) {
                break;
            }
        }
        if !holes {
            return Some((Some(parts.into_iter().flatten().collect()), true, quoted));
        }
        // `${prefix}orders` is a name; `${name}_log` and `orders_${year}` are not.
        let front = parts.iter().take_while(|p| p.is_none()).count();
        let tail: Option<String> = parts[front..].iter().cloned().collect();
        let named = tail.filter(|t| front > 0 && t.starts_with(char::is_alphabetic));
        Some((named, false, quoted))
    }

    /// `table`, `schema.table` or `database.schema.table` (which loses the
    /// database). An unknown schema is left away: the table is known.
    pub fn name(&mut self) -> Option<Name> {
        let mut parts = vec![self.name_part()?];
        while let Some(dot) = self.peek(0).filter(|t| t.is_sign(".")) {
            let mut after = *self;
            after.at += 1;
            // `database..table` of SQL Server.
            let skipped = after.is_sign(".");
            after.at += usize::from(skipped);
            let gap = if skipped { dot.end + 1 } else { dot.end };
            if after.peek(0).is_none_or(|t| t.start != gap) {
                break;
            }
            let Some(part) = after.name_part() else { break };
            *self = after;
            parts.push(part);
        }
        let (last, certain, quoted) = parts.pop()?;
        let schema = parts
            .pop()
            .filter(|(_, certain, _)| *certain)
            .and_then(|(text, ..)| text);
        Some(match (last, schema) {
            (None, _) => Name {
                text: String::new(),
                certain: false,
                quoted,
            },
            (Some(last), None) => Name {
                text: last,
                certain,
                quoted,
            },
            (Some(last), Some(schema)) => Name {
                text: format!("{schema}.{last}"),
                certain,
                quoted,
            },
        })
    }

    /// The name of a column, constraint or index: the last part of what is written.
    pub fn short_name(&mut self) -> Option<Name> {
        let mut parts = vec![self.name_part()?];
        while self.is_sign(".") {
            self.at += 1;
            parts.push(self.name_part()?);
        }
        let (text, certain, quoted) = parts.pop()?;
        Some(Name {
            text: text.unwrap_or_default(),
            certain,
            quoted,
        })
    }

    /// Whether a type that every database knows stands `ahead` of here.
    pub fn knows_type(&self, ahead: usize) -> bool {
        self.peek(ahead)
            .is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Name) && is_type(t.text))
    }

    /// The type that stands here; empty when there is none, which SQLite allows.
    pub fn data_type(&mut self) -> DataType {
        let from = self.at;
        let starts = |t: &&Token| match t.kind {
            Kind::Word => !t.is_any(OPTIONS),
            Kind::Name | Kind::Hole => true,
            _ => false,
        };
        let Some(first) = self.peek(0).filter(starts) else {
            return DataType {
                certain: true,
                ..DataType::default()
            };
        };
        let mut known = is_type(first.text);
        self.at += 1;
        while self.is_sign(".") && self.peek(1).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Name)) {
            known |= self.knows_type(1);
            self.at += 2;
        }
        loop {
            let goes_on = if self.is_sign("(") {
                self.paren();
                continue;
            } else if self.is_sign("[") {
                self.enclosed("[", "]");
                continue;
            } else if let Some(behind) = behind_held(self.toks, self.at - 1) {
                known = true;
                self.at = behind;
                continue;
            } else if self.is_any(&["WITH", "WITHOUT"]) && self.peek(1).is_some_and(|t| t.is_any(&["TIME", "LOCAL"])) {
                self.at += 1;
                self.eat_any(&["LOCAL", "TIME", "ZONE"]);
                continue;
            } else if self.is_any(TYPE_GOES_ON) {
                true
            } else if first.is("INTERVAL") {
                self.is_any(INTERVAL)
            } else if first.is_any(&["NATIONAL", "LONG"]) {
                self.is_any(&["CHARACTER", "VARBINARY"])
            } else {
                // `varchar${size}`
                self.peek(0)
                    .is_some_and(|t| t.kind == Kind::Hole && self.toks[self.at - 1].end == t.start)
            };
            if !goes_on {
                break;
            }
            self.at += 1;
        }
        let toks = &self.toks[from..self.at];
        DataType {
            text: type_text(self.sql, toks),
            known,
            certain: toks.iter().any(|t| matches!(t.kind, Kind::Word | Kind::Name)),
        }
    }

    /// The expression behind `DEFAULT`, as it is written. It ends where the next
    /// option of the column starts.
    pub fn expression(&mut self) -> String {
        let from = self.at;
        loop {
            while self.peek(0).is_some_and(|t| {
                t.kind == Kind::Sign && matches!(t.text, "+" | "-" | "~" | "!" | "@") || t.is("NOT") && self.at == from
            }) {
                self.at += 1;
            }
            let Some(t) = self.peek(0) else { break };
            match t.kind {
                Kind::Sign if t.text == "(" => {
                    self.paren();
                }
                Kind::Text | Kind::Body | Kind::Number | Kind::Hole => self.at += 1,
                Kind::Word if self.eat("NEXT VALUE FOR") => {
                    self.name();
                }
                Kind::Word if t.is("CASE") => self.case(),
                Kind::Word | Kind::Name => {
                    self.at += 1;
                    while self.is_sign(".") {
                        self.at += 2;
                    }
                    // `interval '1 day'`, `date '2026-01-01'`
                    if self.peek(0).is_some_and(|t| t.kind == Kind::Text) {
                        self.at += 1;
                        self.eat_any(INTERVAL);
                    } else {
                        self.paren();
                    }
                }
                _ => break,
            }
            loop {
                if self.eat_sign("::") {
                    self.data_type();
                } else if self.is_sign("[") {
                    self.enclosed("[", "]");
                } else if !self.eat("AT TIME ZONE") {
                    break;
                } else {
                    self.at += 1;
                }
            }
            let operator = self
                .rest()
                .iter()
                .take_while(|t| {
                    t.kind == Kind::Sign && t.text.bytes().all(|b| b"+-*/|%<>=&^#".contains(&b)) && !t.text.is_empty()
                })
                .count();
            if operator == 0 {
                break;
            }
            self.at += operator;
        }
        self.at = self.at.min(self.toks.len());
        written(self.sql, &self.toks[from..self.at])
    }

    fn case(&mut self) {
        let mut depth = 0usize;
        while let Some(t) = self.peek(0) {
            self.at += 1;
            if t.is("CASE") {
                depth += 1;
            } else if t.is("END") {
                depth -= 1;
                if depth == 0 {
                    return;
                }
            }
        }
    }
}

fn is_type(word: &str) -> bool {
    TYPES.iter().any(|t| t.eq_ignore_ascii_case(word))
}

/// Whether a word without quotes can name a table or a column.
pub(super) fn can_be_name(name: &Name) -> bool {
    match name.quoted {
        // `"CREATE TABLE \"" + name + "\" (..."`, read as one string.
        true => name.text.trim() == name.text,
        false => !NO_NAMES.iter().any(|w| name.text.eq_ignore_ascii_case(w)),
    }
}
