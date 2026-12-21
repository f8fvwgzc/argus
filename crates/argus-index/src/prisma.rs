//! Prisma schemas: the models and enums of a `.prisma` file as the tables they
//! stand for.
//!
//! A model without `@@map` is a table of exactly its name, and a field without
//! `@map` a column of exactly its name: Prisma changes no letter, so these names
//! are certain.
//!
//! Two lists that point at each other (`tags Tag[]` in `Post`, `posts Post[]` in
//! `Tag`) make a table nobody writes down ([`Between`]).

use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, TableDef};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

/// What one block of the file says.
pub(crate) struct Block {
    /// `model Order`, `enum Status`.
    pub title: String,
    pub lines: (i64, i64),
    /// What it says about the schema, and whether that is certain.
    pub ops: Vec<(SchemaOp, (i64, i64), bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Word,
    /// A string, with its quotes.
    Text,
    Sign,
    NewLine,
    /// `/// text`, the documentation of what it stands at.
    Doc,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    line: i64,
}

impl Token<'_> {
    fn is(&self, sign: &str) -> bool {
        self.kind == Kind::Sign && self.text == sign
    }
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut line = 1;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let (kind, len) = if c == '\n' {
            (Kind::NewLine, 1)
        } else if c.is_whitespace() || c == '\u{feff}' {
            at += c.len_utf8();
            continue;
        } else if rest.starts_with("/*") {
            let len = rest.find("*/").map_or(rest.len(), |end| end + 2);
            line += rest[..len].matches('\n').count() as i64;
            at += len;
            continue;
        } else if rest.starts_with("//") {
            let len = rest.find('\n').unwrap_or(rest.len());
            if rest.starts_with("///") {
                (Kind::Doc, len)
            } else {
                at += len;
                continue;
            }
        } else if c == '"' {
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' && bytes[end] != b'\n' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let mut end = (end + usize::from(bytes.get(end) == Some(&b'"'))).min(bytes.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            (Kind::Text, end - at)
        } else if c.is_alphanumeric() || c == '_' {
            let goes_on = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
            (Kind::Word, rest.find(|c| !goes_on(c)).unwrap_or(rest.len()))
        } else {
            (Kind::Sign, c.len_utf8())
        };
        out.push(Token {
            kind,
            text: &rest[..len],
            line,
        });
        line += i64::from(kind == Kind::NewLine);
        at += len;
    }
    out
}

/// The text inside the quotes of a string.
fn unquoted(text: &str) -> String {
    let inner = text.strip_prefix('"').unwrap_or(text);
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

/// An attribute: `@id`, `@db.VarChar(255)`, `@@unique([a, b], map: "x")`.
struct Attribute<'t, 'a> {
    name: String,
    /// Of the whole block (`@@`).
    of_block: bool,
    /// The arguments, with their names.
    arguments: Vec<(&'a str, &'t [Token<'a>])>,
}

impl<'t, 'a> Attribute<'t, 'a> {
    /// The argument of this name, or the one without a name.
    fn get(&self, name: &str) -> Option<&'t [Token<'a>]> {
        let of = |wanted: &str| self.arguments.iter().find(|(n, _)| *n == wanted).map(|(_, v)| *v);
        of(name).or_else(|| of("").filter(|_| matches!(name, "fields" | "value" | "name")))
    }

    fn text(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            [one] if one.kind == Kind::Text => Some(unquoted(one.text)),
            _ => None,
        }
    }

    /// The name the database gives to a key.
    fn key_name(&self) -> String {
        let named = self.arguments.iter().find(|(n, _)| *n == "map");
        named.map(|(_, v)| plain(v)).map(|t| unquoted(&t)).unwrap_or_default()
    }
}

/// A line of a block.
struct Entry<'t, 'a> {
    words: &'t [Token<'a>],
    attributes: Vec<Attribute<'t, 'a>>,
    doc: String,
}

impl<'t, 'a> Entry<'t, 'a> {
    fn attribute(&self, name: &str) -> Option<&Attribute<'t, 'a>> {
        self.attributes.iter().find(|a| a.name == name && !a.of_block)
    }

    fn name(&self) -> &'a str {
        self.words.first().map_or("", |t| t.text)
    }

    /// The name of its column, or its value in an enum.
    fn mapped(&self) -> String {
        self.attribute("map")
            .and_then(|a| a.text("name"))
            .unwrap_or_else(|| self.name().to_string())
    }

    /// The type without `?` and `[]`, and which of them it has.
    fn data_type(&self) -> (&'a str, bool, bool) {
        let name = self.words.get(1).map_or("", |t| t.text);
        let has = |sign: &str| self.words.iter().skip(2).any(|t| t.is(sign));
        (name, has("?"), has("["))
    }
}

/// The tokens as they are written, without the space between them.
fn plain(toks: &[Token]) -> String {
    let mut out = String::new();
    for t in toks.iter().filter(|t| !matches!(t.kind, Kind::NewLine | Kind::Doc)) {
        out.push_str(t.text);
        if t.is(",") || t.is(":") {
            out.push(' ');
        }
    }
    out
}

/// The parts between the commas that stand in no parenthesis.
fn split<'t, 'a>(toks: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut out = Vec::new();
    let (mut depth, mut from) = (0usize, 0);
    for (i, t) in toks.iter().enumerate() {
        if t.is("(") || t.is("[") || t.is("{") {
            depth += 1;
        } else if t.is(")") || t.is("]") || t.is("}") {
            depth = depth.saturating_sub(1);
        } else if t.is(",") && depth == 0 {
            out.push(&toks[from..i]);
            from = i + 1;
        }
    }
    out.push(&toks[from..]);
    out.into_iter()
        .map(|part| {
            let from = part.iter().position(|t| !matches!(t.kind, Kind::NewLine | Kind::Doc));
            let to = part.iter().rposition(|t| !matches!(t.kind, Kind::NewLine | Kind::Doc));
            match (from, to) {
                (Some(from), Some(to)) => &part[from..=to],
                _ => &part[..0],
            }
        })
        .filter(|part| !part.is_empty())
        .collect()
}

/// The index behind the parenthesis that opens at `open`.
fn behind(toks: &[Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if t.is("(") || t.is("[") || t.is("{") {
            depth += 1;
        } else if t.is(")") || t.is("]") || t.is("}") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
    }
    toks.len()
}

/// The lines of a block. One goes on over line ends inside a parenthesis.
fn entries<'t, 'a>(toks: &'t [Token<'a>]) -> Vec<Entry<'t, 'a>> {
    let mut out: Vec<Entry> = Vec::new();
    let mut doc: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < toks.len() {
        match toks[at].kind {
            Kind::NewLine => at += 1,
            Kind::Doc => {
                let text = toks[at].text.trim_start_matches('/').trim();
                // Behind a field on its line it is about that field.
                match out.last_mut() {
                    Some(last) if at > 0 && toks[at - 1].kind != Kind::NewLine => last.doc = text.to_string(),
                    _ => doc.push(text),
                }
                at += 1;
            }
            _ => {
                let from = at;
                let mut words = None;
                let mut attributes = Vec::new();
                while at < toks.len() && !matches!(toks[at].kind, Kind::NewLine | Kind::Doc) {
                    if !toks[at].is("@") {
                        at = match toks[at].is("(") || toks[at].is("[") {
                            true => behind(toks, at),
                            false => at + 1,
                        };
                        continue;
                    }
                    words = words.or(Some(at));
                    let of_block = toks.get(at + 1).is_some_and(|t| t.is("@"));
                    at += if of_block { 2 } else { 1 };
                    let Some(name) = toks.get(at).filter(|t| t.kind == Kind::Word) else {
                        continue;
                    };
                    at += 1;
                    let mut arguments = Vec::new();
                    if toks.get(at).is_some_and(|t| t.is("(")) {
                        let end = behind(toks, at);
                        arguments = split(&toks[at + 1..(end - 1).max(at + 1)])
                            .into_iter()
                            .map(|part| match part {
                                [name, colon, value @ ..] if colon.is(":") => (name.text, value),
                                value => ("", value),
                            })
                            .collect();
                        at = end;
                    }
                    attributes.push(Attribute {
                        name: name.text.to_string(),
                        of_block,
                        arguments,
                    });
                }
                out.push(Entry {
                    words: &toks[from..words.unwrap_or(at)],
                    attributes,
                    doc: std::mem::take(&mut doc).join(" "),
                });
            }
        }
    }
    out
}

/// A block with its lines, before anything is made of it.
struct Raw<'t, 'a> {
    word: &'a str,
    name: &'a str,
    lines: (i64, i64),
    entries: Vec<Entry<'t, 'a>>,
    doc: String,
}

impl Raw<'_, '_> {
    /// The name of the table or enum, with its schema when one is written.
    fn mapped(&self) -> String {
        let of = |name: &str| {
            self.entries
                .iter()
                .flat_map(|e| &e.attributes)
                .find(|a| a.of_block && a.name == name)
                .and_then(|a| a.text("name"))
        };
        let name = of("map").unwrap_or_else(|| self.name.to_string());
        match of("schema") {
            Some(schema) => format!("{schema}.{name}"),
            None => name,
        }
    }

    /// The column of every field.
    fn columns(&self) -> HashMap<&str, String> {
        self.entries.iter().map(|e| (e.name(), e.mapped())).collect()
    }
}

fn raw_blocks<'t, 'a>(toks: &'t [Token<'a>]) -> Vec<Raw<'t, 'a>> {
    let mut out = Vec::new();
    let mut doc: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < toks.len() {
        let opens = toks[at].kind == Kind::Word
            && toks.get(at + 1).is_some_and(|t| t.kind == Kind::Word)
            && toks.get(at + 2).is_some_and(|t| t.is("{"));
        if !opens {
            match toks[at].kind {
                Kind::Doc => doc.push(toks[at].text.trim_start_matches('/').trim()),
                Kind::NewLine => {}
                _ => doc.clear(),
            }
            at += 1;
            continue;
        }
        let end = behind(toks, at + 2);
        out.push(Raw {
            word: toks[at].text,
            name: toks[at + 1].text,
            lines: (toks[at].line, toks[end - 1].line),
            entries: entries(&toks[at + 3..(end - 1).max(at + 3)]),
            doc: std::mem::take(&mut doc).join(" "),
        });
        at = end;
    }
    out
}

/// The types every Prisma schema knows.
const SCALARS: &[&str] = &[
    "String",
    "Boolean",
    "Int",
    "BigInt",
    "Float",
    "Decimal",
    "DateTime",
    "Json",
    "Bytes",
    "Unsupported",
];

/// Defaults the client fills in: the database has none.
const BY_CLIENT: &[&str] = &["cuid", "uuid", "nanoid", "ulid", "auto", "sequence", "autoincrement"];

/// What the whole file knows.
struct Known<'a> {
    /// Models with the name of their table and the columns of their fields.
    models: HashMap<&'a str, (String, HashMap<&'a str, String>)>,
    /// Enums and composite types: a field of one is a column.
    values: HashSet<&'a str>,
    /// `relationMode = "prisma"`: the database has no foreign keys.
    no_foreign_keys: bool,
}

/// The models, enums, views and types of a schema, in order.
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    let toks = tokens(text);
    let raw = raw_blocks(&toks);
    let of = |word: &'static str| raw.iter().filter(move |b| b.word == word);
    let mut join_tables = join_tables(&raw);
    let known = Known {
        models: of("model")
            .chain(of("view"))
            .map(|b| (b.name, (b.mapped(), b.columns())))
            .collect(),
        values: of("enum").chain(of("type")).map(|b| b.name).collect(),
        no_foreign_keys: of("datasource").flat_map(|b| &b.entries).any(|e| {
            matches!(e.name(), "relationMode" | "referentialIntegrity")
                && e.words.last().is_some_and(|t| t.text == "\"prisma\"")
        }),
    };
    raw.iter()
        .filter_map(|block| {
            let ops = match block.word {
                "model" => {
                    let mut ops = model(block, &known);
                    ops.extend(
                        join_tables
                            .remove(block.name)
                            .into_iter()
                            .flatten()
                            .map(|(line, between)| {
                                let table = between.table(&known);
                                (SchemaOp::CreateTable(table), (line, line), true)
                            }),
                    );
                    ops
                }
                "enum" => {
                    let values = block.entries.iter().filter(|e| !e.words.is_empty());
                    let op = SchemaOp::CreateEnum {
                        name: block.mapped(),
                        values: values.map(Entry::mapped).collect(),
                    };
                    vec![(op, block.lines, true)]
                }
                "view" | "type" => Vec::new(),
                // Only a datasource that names extensions says something.
                "datasource" => match extensions(block) {
                    ops if ops.is_empty() => return None,
                    ops => ops,
                },
                _ => return None,
            };
            Some(Block {
                title: format!("{} {}", block.word, block.name),
                lines: block.lines,
                ops,
            })
        })
        .collect()
}

/// `extensions = [vector, pg_trgm(map: "pg_trgm", schema: "extensions")]` in a
/// datasource: the database has each of them. `map` is the extension's own name
/// when the one in the list is another, `schema` the schema it goes in.
fn extensions(block: &Raw) -> Vec<(SchemaOp, (i64, i64), bool)> {
    let mut out = Vec::new();
    for entry in &block.entries {
        let [name, equals, open, list @ ..] = entry.words else {
            continue;
        };
        if name.text != "extensions" || !equals.is("=") || !open.is("[") {
            continue;
        }
        let Some((_, list)) = list.split_last().filter(|(close, _)| close.is("]")) else {
            continue;
        };
        let line = name.line;
        for part in split(list) {
            let Some(first) = part.first().filter(|t| t.kind == Kind::Word) else {
                continue;
            };
            let arguments: Vec<(&str, &[Token])> = match part.get(1) {
                Some(paren) if paren.is("(") && part.last().is_some_and(|t| t.is(")")) => {
                    split(&part[2..part.len() - 1])
                        .into_iter()
                        .filter_map(|arg| match arg {
                            [name, colon, value] if colon.is(":") && value.kind == Kind::Text => Some((name.text, arg)),
                            _ => None,
                        })
                        .collect()
                }
                None => Vec::new(),
                // Not the way Prisma writes one.
                Some(_) => continue,
            };
            let text = |wanted: &str| {
                let found = arguments.iter().find(|(n, _)| *n == wanted);
                found.map(|(_, arg)| unquoted(arg[2].text)).unwrap_or_default()
            };
            let mapped = text("map");
            let name = match mapped.is_empty() {
                true => first.text.to_string(),
                false => mapped,
            };
            // No extension has a space in its name.
            if name.contains(char::is_whitespace) {
                continue;
            }
            let op = SchemaOp::CreateExtension {
                name,
                schema: text("schema"),
            };
            out.push((op, (line, line), true));
        }
    }
    out
}

/// A many-to-many relation that has no model of its own: Prisma keeps it in a
/// table `_PostToTag`, or `_` and the name of the relation, with the columns `A`
/// and `B` for the two models in the order of their names.
struct Between<'a> {
    name: String,
    models: [&'a str; 2],
    /// The field that is the key of each, and its type.
    keys: [(&'a str, &'a str); 2],
}

/// The relations where both models have a list of the other, by the model whose
/// name comes first, each with its line there.
fn join_tables<'a>(raw: &[Raw<'_, 'a>]) -> HashMap<&'a str, Vec<(i64, Between<'a>)>> {
    // (model, the model of the list, the name of the relation) -> its lines
    let mut lists: BTreeMap<(&str, &str, String), Vec<i64>> = BTreeMap::new();
    let models = || raw.iter().filter(|b| b.word == "model");
    for block in models() {
        for entry in &block.entries {
            let (of, _, is_list) = entry.data_type();
            let relation = entry.attribute("relation");
            if !is_list {
                continue;
            }
            let name = relation.and_then(|r| r.text("name")).unwrap_or_default();
            let line = entry.words.first().map_or(block.lines.0, |t| t.line);
            lists.entry((block.name, of, name)).or_default().push(line);
        }
    }
    let key_of = |model: &str| {
        let block = models().find(|b| b.name == model)?;
        let key = block.entries.iter().find(|e| e.attribute("id").is_some())?;
        Some((key.name(), key.data_type().0))
    };
    let mut found: HashMap<&str, Vec<(i64, Between)>> = HashMap::new();
    for ((first, second, relation), at) in &lists {
        let is_pair = match first.cmp(second) {
            Ordering::Less => lists.contains_key(&(*second, *first, relation.clone())),
            Ordering::Equal => at.len() == 2,
            Ordering::Greater => false,
        };
        let Some(keys) = key_of(first).zip(key_of(second)).filter(|_| is_pair) else {
            continue;
        };
        let between = Between {
            name: match relation.as_str() {
                "" => format!("_{first}To{second}"),
                relation => format!("_{relation}"),
            },
            models: [first, second],
            keys: [keys.0, keys.1],
        };
        found.entry(first).or_default().push((at[0], between));
    }
    found
}

impl Between<'_> {
    fn table(&self, known: &Known) -> TableDef {
        let side = |at: usize| {
            let (table, columns) = &known.models[self.models[at]];
            let key = self.keys[at].0;
            Reference {
                table: table.clone(),
                columns: vec![columns.get(key).cloned().unwrap_or_else(|| key.to_string())],
                on_delete: "cascade".to_string(),
                ..Reference::default()
            }
        };
        let sides = vec![("A".to_string(), side(0)), ("B".to_string(), side(1))];
        let mut table = crate::sites::join_table(self.name.clone(), 0, sides);
        for (column, (_, data_type)) in table.columns.iter_mut().zip(self.keys) {
            column.data_type = data_type.to_string();
            column.certain = true;
        }
        for key in &mut table.keys {
            key.guessed = known.no_foreign_keys;
        }
        // A primary key since version 6, a unique index before.
        table.keys.push(Key {
            kind: KeyKind::Unique,
            columns: vec!["A".to_string(), "B".to_string()],
            ..Key::default()
        });
        table
    }
}

fn model(block: &Raw, known: &Known) -> Vec<(SchemaOp, (i64, i64), bool)> {
    let mut table = TableDef {
        name: block.mapped(),
        type_name: block.name.to_string(),
        comment: block.doc.clone(),
        ..TableDef::default()
    };
    let mut more = Vec::new();
    let columns = block.columns();
    let column_of = |field: &str| columns.get(field).cloned().unwrap_or_else(|| field.to_string());
    for entry in &block.entries {
        let line = entry.words.first().map_or(block.lines.0, |t| t.line);
        for attribute in &entry.attributes {
            let key = match attribute.name == "relation" && !attribute.of_block {
                true => relation(entry, attribute, known, &column_of),
                false => key(entry, attribute, &column_of),
            };
            table.keys.extend(key.map(|key| Key { line, ..key }));
        }
        match column(entry, known) {
            Field::Column(column) => table.columns.push(column),
            Field::None => {}
            Field::Unknown(of) => more.push((
                SchemaOp::Unread {
                    table: table.name.clone(),
                    why: format!("{of}, the type of {}, is not in this file", entry.name()),
                },
                (line, line),
                true,
            )),
        }
    }
    let mut ops = vec![(SchemaOp::CreateTable(table), block.lines, true)];
    ops.extend(more);
    ops
}

enum Field {
    Column(ColumnDef),
    /// A relation, or no field at all.
    None,
    /// Its type is in another file: an enum makes a column, a model does not.
    Unknown(String),
}

fn column(entry: &Entry, known: &Known) -> Field {
    let (data_type, optional, list) = entry.data_type();
    let is_field = entry.words.len() > 1 && entry.words[..2].iter().all(|t| t.kind == Kind::Word);
    if !is_field || known.models.contains_key(data_type) || entry.attribute("relation").is_some() {
        return Field::None;
    }
    if !SCALARS.contains(&data_type) && !known.values.contains(data_type) {
        // Only a field with a value of its own can have these.
        let of_value = ["default", "map", "id", "unique"]
            .iter()
            .any(|a| entry.attribute(a).is_some())
            || entry.attributes.iter().any(|a| a.name.starts_with("db."));
        if !of_value {
            // A list of something from another file is the other side of a
            // relation; a list of enums looks the same and is missed.
            return match list {
                true => Field::None,
                false => Field::Unknown(data_type.to_string()),
            };
        }
    }
    let mut column = ColumnDef {
        name: entry.mapped(),
        data_type: data_type.to_string(),
        nullable: Some(optional),
        certain: true,
        line: entry.words[0].line,
        comment: entry.doc.clone(),
        ..ColumnDef::default()
    };
    if column.name != entry.name() {
        column.field = entry.name().to_string();
    }
    if data_type == "Unsupported" {
        // `Unsupported("circle")`
        let written = entry.words.iter().find(|t| t.kind == Kind::Text);
        column.data_type = written.map(|t| unquoted(t.text)).unwrap_or_default();
    }
    if let Some(native) = entry.attributes.iter().find(|a| a.name.starts_with("db.")) {
        let arguments: Vec<String> = native.arguments.iter().map(|(_, v)| plain(v)).collect();
        column.data_type = native.name["db.".len()..].to_string();
        if !arguments.is_empty() {
            column.data_type += &format!("({})", arguments.join(", "));
        }
    }
    if list {
        // Never null for Prisma; the column it makes allows it.
        column.data_type += "[]";
        column.nullable = None;
    }
    if let Some(value) = entry.attribute("default").and_then(|a| a.get("value")) {
        let function = value.first().map_or("", |t| t.text);
        if BY_CLIENT.contains(&function) && value.get(1).is_some_and(|t| t.is("(")) {
            column.generated = true;
        } else if function == "dbgenerated" {
            let sql = value.iter().find(|t| t.kind == Kind::Text);
            column.default = Some(sql.map_or_else(|| plain(value), |t| unquoted(t.text)));
        } else {
            column.default = Some(plain(value));
        }
    }
    Field::Column(column)
}

/// What stands for each field in `[a, b(sort: Desc)]`.
fn field_parts<'t, 'a>(value: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let inner = match value {
        [open, inner @ .., close] if open.is("[") && close.is("]") => inner,
        one => one,
    };
    split(inner)
}

/// The fields in `[a, b(sort: Desc)]`.
fn fields<'a>(value: &[Token<'a>]) -> Vec<&'a str> {
    field_parts(value)
        .iter()
        .map(|part| part[0].text)
        .filter(|name| !name.is_empty())
        .collect()
}

/// The operator class of each field in `[data(ops: JsonbPathOps), title]`, ""
/// for a field without one; empty when no field has one.
fn field_ops(value: &[Token]) -> Vec<String> {
    let one = |part: &[Token]| {
        let arguments = match part {
            [_, open, arguments @ .., close] if open.is("(") && close.is(")") => split(arguments),
            _ => return String::new(),
        };
        let ops = arguments.into_iter().find_map(|argument| match argument {
            [name, colon, value @ ..] if name.text == "ops" && colon.is(":") => Some(value),
            _ => None,
        });
        ops.map(operator_class).unwrap_or_default()
    };
    let ops: Vec<String> = field_parts(value).iter().map(|part| one(part)).collect();
    match ops.iter().all(String::is_empty) {
        true => Vec::new(),
        false => ops,
    }
}

/// The name PostgreSQL has for an operator class as Prisma writes it:
/// `raw("vector_cosine_ops")` as it is, `JsonbPathOps` as `jsonb_path_ops` and
/// `Int4MinMaxMultiOps` as `int4_minmax_multi_ops`. "" for anything else.
fn operator_class(value: &[Token]) -> String {
    match value {
        [raw, open, text, close] if raw.text == "raw" && open.is("(") && close.is(")") && text.kind == Kind::Text => {
            unquoted(text.text)
        }
        [word] if word.kind == Kind::Word && word.text.ends_with("Ops") => {
            // The words of its name, each from a capital letter on.
            let mut words: Vec<String> = Vec::new();
            for c in word.text.chars() {
                match words.last_mut() {
                    Some(last) if !c.is_ascii_uppercase() => last.push(c),
                    _ => words.push(c.to_string()),
                }
            }
            // Words that PostgreSQL writes as one.
            const ONE: [(&str, &str); 4] = [("Ts", "Vector"), ("Var", "Bit"), ("Min", "Max"), ("Mac", "Addr")];
            let mut out: Vec<String> = Vec::new();
            for word in words {
                let joins = |last: &String| {
                    ONE.iter().any(|(a, b)| last == a && word.starts_with(b))
                        || word == "Tz" && (last == "Time" || last == "Timestamp")
                };
                match out.last_mut() {
                    Some(last) if joins(last) => last.push_str(&word),
                    _ => out.push(word),
                }
            }
            out.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("_")
        }
        _ => String::new(),
    }
}

/// `@id`, `@unique`, `@@id`, `@@unique`, `@@index`.
fn key(entry: &Entry, attribute: &Attribute, column_of: &dyn Fn(&str) -> String) -> Option<Key> {
    let kind = match attribute.name.as_str() {
        "id" => KeyKind::Primary,
        "unique" => KeyKind::Unique,
        "index" | "fulltext" if attribute.of_block => KeyKind::Index,
        _ => return None,
    };
    let columns = match attribute.of_block {
        true => fields(attribute.get("fields")?).into_iter().map(column_of).collect(),
        false => vec![entry.mapped()],
    };
    // `type: Gin`, which only PostgreSQL has.
    let method = match kind {
        KeyKind::Index => attribute.get("type").map(plain).unwrap_or_default().to_lowercase(),
        _ => String::new(),
    };
    Some(Key {
        kind,
        name: attribute.key_name(),
        columns,
        method,
        ops: match attribute.of_block {
            true => field_ops(attribute.get("fields")?),
            false => Vec::new(),
        },
        ..Key::default()
    })
}

/// `@relation(fields: [userId], references: [id], onDelete: Cascade)`. The side
/// without `fields` has no key.
fn relation(entry: &Entry, attribute: &Attribute, known: &Known, column_of: &dyn Fn(&str) -> String) -> Option<Key> {
    let of = |name: &str| attribute.arguments.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let from = fields(of("fields")?);
    let to = of("references").map(fields).unwrap_or_default();
    let (target, ..) = entry.data_type();
    let on_delete = match of("onDelete").map(plain).unwrap_or_default().as_str() {
        "Cascade" => "cascade",
        "Restrict" => "restrict",
        "NoAction" => "no action",
        "SetNull" => "set null",
        "SetDefault" => "set default",
        _ => "",
    };
    let model = known.models.get(target);
    Some(Key {
        // With `relationMode = "prisma"` the database does not know it.
        guessed: known.no_foreign_keys,
        kind: KeyKind::Foreign,
        name: attribute.key_name(),
        columns: from.into_iter().map(column_of).collect(),
        to: Some(Reference {
            // The names of a model in another file are known by the resolver.
            by_type: model.is_none(),
            table: model.map_or_else(|| target.to_string(), |(table, _)| table.clone()),
            columns: to
                .into_iter()
                .map(|f| {
                    let column = model.and_then(|(_, columns)| columns.get(f));
                    column.cloned().unwrap_or_else(|| f.to_string())
                })
                .collect(),
            on_delete: on_delete.to_string(),
        }),
        ..Key::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = r#"
datasource db {
  provider = "postgresql"
  url      = env("DATABASE_URL")
}

/// Somebody who buys.
/// Never deleted.
model Customer {
  id        Int       @id @default(autoincrement())
  /// Where the bills go.
  email     String    @unique(map: "one_email") @db.VarChar(255)
  fullName  String?   @map("full_name") // no default
  role      Role      @default(USER)
  tags      String[]
  area      Unsupported("circle")?
  createdAt DateTime  @default(now()) @map("created_at") @db.Timestamptz(6) /// When.
  key       String    @default(cuid())
  code      String    @default(dbgenerated("gen_random_uuid()")) @db.Uuid
  orders    Order[]
  profile   Profile?

  @@index([fullName(sort: Desc), createdAt], map: "by_name")
  @@map("customers")
}

enum Role {
  USER
  ADMIN @map("admin")

  @@map("roles")
}

model Order {
  customerId Int
  number     Int
  customer   Customer @relation(
    fields: [customerId],
    references: [id],
    onDelete: Cascade,
    map: "to_customer"
  )

  @@id([customerId, number])
  @@unique([number], name: "byNumber")
  @@schema("shop")
}

model Profile {
  id   Int      @id
  user Customer @relation(fields: [id], references: [id])
}

view Active {
  id Int @unique
}
"#;

    fn tables(text: &str) -> Vec<TableDef> {
        blocks(text)
            .into_iter()
            .flat_map(|b| b.ops)
            .filter_map(|(op, ..)| match op {
                SchemaOp::CreateTable(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn column_line(c: &ColumnDef) -> String {
        let null = match c.nullable {
            Some(true) => "?",
            Some(false) => "!",
            None => "",
        };
        let auto = if c.generated { " auto" } else { "" };
        let default = c.default.as_ref().map(|d| format!(" ={d}")).unwrap_or_default();
        let field = if c.field.is_empty() {
            String::new()
        } else {
            format!(" ({})", c.field)
        };
        format!("{} {}{null}{auto}{default}{field}", c.name, c.data_type)
    }

    fn key_line(k: &Key) -> String {
        let to = k.to.as_ref().map(|r| {
            let by = if r.by_type { " by type" } else { "" };
            format!(" -> {}({}) {}{by}", r.table, r.columns.join(","), r.on_delete)
        });
        format!(
            "{:?} {}({}){}",
            k.kind,
            k.name,
            k.columns.join(","),
            to.unwrap_or_default()
        )
    }

    #[test]
    fn models_are_tables() {
        let tables = tables(SCHEMA);
        let names: Vec<(&str, &str)> = tables.iter().map(|t| (t.name.as_str(), t.type_name.as_str())).collect();
        assert_eq!(
            names,
            [
                ("customers", "Customer"),
                ("shop.Order", "Order"),
                ("Profile", "Profile")
            ]
        );
        let customer = &tables[0];
        assert_eq!(customer.comment, "Somebody who buys. Never deleted.");
        assert_eq!(
            customer.columns.iter().map(column_line).collect::<Vec<_>>(),
            [
                "id Int! auto",
                "email VarChar(255)!",
                "full_name String? (fullName)",
                "role Role! =USER",
                "tags String[]",
                "area circle?",
                "created_at Timestamptz(6)! =now() (createdAt)",
                "key String! auto",
                "code Uuid! =gen_random_uuid()",
            ]
        );
        assert!(customer.columns.iter().all(|c| c.certain));
        assert_eq!(customer.columns[1].comment, "Where the bills go.");
        assert_eq!(
            (customer.columns[1].line, customer.columns[6].comment.as_str()),
            (12, "When.")
        );
        assert_eq!(
            customer.keys.iter().map(key_line).collect::<Vec<_>>(),
            [
                "Primary (id)",
                "Unique one_email(email)",
                "Index by_name(full_name,created_at)"
            ]
        );
        assert_eq!(
            tables[1].keys.iter().map(key_line).collect::<Vec<_>>(),
            [
                "Foreign to_customer(customerId) -> customers(id) cascade",
                "Primary (customerId,number)",
                "Unique (number)",
            ]
        );
        assert_eq!(tables[1].columns.len(), 2);
    }

    #[test]
    fn blocks_have_a_title_and_lines() {
        let blocks = blocks(SCHEMA);
        let titles: Vec<(&str, (i64, i64))> = blocks.iter().map(|b| (b.title.as_str(), b.lines)).collect();
        assert_eq!(
            titles,
            [
                ("model Customer", (9, 25)),
                ("enum Role", (27, 32)),
                ("model Order", (34, 47)),
                ("model Profile", (49, 52)),
                ("view Active", (54, 56)),
            ]
        );
        assert_eq!(
            blocks[1].ops[0].0,
            SchemaOp::CreateEnum {
                name: "roles".into(),
                values: vec!["USER".into(), "admin".into()]
            }
        );
        assert!(blocks[4].ops.is_empty(), "a view is no table");
    }

    #[test]
    fn what_stands_in_another_file_is_said() {
        let text = "model Post {\n  id Int @id\n  author User @relation(fields: [authorId], references: [id])\n  authorId Int\n  tags Tag[]\n  state State @default(NEW)\n  kind Kind\n}\n";
        let blocks = blocks(text);
        let SchemaOp::CreateTable(table) = &blocks[0].ops[0].0 else {
            panic!()
        };
        let names: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "authorId", "state"]);
        assert_eq!(key_line(&table.keys[1]), "Foreign (authorId) -> User(id)  by type");
        assert_eq!(
            blocks[0].ops[1].0,
            SchemaOp::Unread {
                table: "Post".into(),
                why: "Kind, the type of kind, is not in this file".into()
            }
        );
    }

    #[test]
    fn two_lists_make_a_table_between_the_models() {
        let text = r#"
model Post {
  id     Int    @id
  tags   Tag[]
  liked  User[] @relation("likes")
  author User   @relation("writes", fields: [by], references: [id])
  by     String
  parts  Part[]
}
model Tag {
  code  String @id @map("tag_code")
  posts Post[]
  @@map("tags")
}
model User {
  id     String @id
  likes  Post[] @relation("likes")
  posts  Post[] @relation("writes")
  knows  User[] @relation("friends")
  known  User[] @relation("friends")
}
model Part {
  id   Int  @id
  post Post @relation(fields: [of], references: [id])
  of   Int
}
"#;
        let between: Vec<TableDef> = tables(text).into_iter().filter(|t| t.type_name.is_empty()).collect();
        let shown = |t: &TableDef| {
            let columns: Vec<String> = t.columns.iter().map(column_line).collect();
            let keys: Vec<String> = t.keys.iter().map(key_line).collect();
            format!("{}: {} | {}", t.name, columns.join(", "), keys.join(" | "))
        };
        assert_eq!(
            between.iter().map(shown).collect::<Vec<_>>(),
            [
                "_PostToTag: A Int!, B String! | Foreign (A) -> Post(id) cascade | \
                 Foreign (B) -> tags(tag_code) cascade | Unique (A,B)",
                "_likes: A Int!, B String! | Foreign (A) -> Post(id) cascade | \
                 Foreign (B) -> User(id) cascade | Unique (A,B)",
                "_friends: A String!, B String! | Foreign (A) -> User(id) cascade | \
                 Foreign (B) -> User(id) cascade | Unique (A,B)",
            ]
        );
    }

    #[test]
    fn keys_that_only_prisma_keeps_are_a_guess() {
        let text = "datasource db {\n  provider = \"mysql\"\n  relationMode = \"prisma\"\n}\nmodel A {\n  id Int @id\n  b B @relation(fields: [id], references: [id])\n}\nmodel B {\n  id Int @id\n  a A?\n}\n";
        let guessed = |text: &str| {
            let SchemaOp::CreateTable(table) = &blocks(text)[0].ops[0].0 else {
                panic!()
            };
            let keys = table.keys.iter().map(|k| (k.kind, k.guessed, k.line));
            keys.collect::<Vec<_>>()
        };
        assert_eq!(
            guessed(text),
            [(KeyKind::Primary, false, 6), (KeyKind::Foreign, true, 7)]
        );
        let kept = text.replace("\"prisma\"", "\"foreignKeys\"");
        assert_eq!(
            guessed(&kept),
            [(KeyKind::Primary, false, 6), (KeyKind::Foreign, false, 7)]
        );
    }

    #[test]
    fn extensions_and_index_methods_of_postgresql() {
        let text = r#"
datasource db {
  provider   = "postgresql"
  extensions = [vector, pg_trgm(map: "pg_trgm", schema: "extensions"),
    postgis(version: "3.4"), trgm(map: "pg_trgm2")]
}
model Item {
  id        Int    @id
  title     String
  data      Json
  range     Int
  embedding Unsupported("vector(1536)")?

  @@index([title(ops: raw("gin_trgm_ops")), data(ops: JsonbPathOps)], type: Gin)
  @@index([range(ops: Int4MinMaxMultiOps)], type: Brin, map: "by_range")
  @@index([title], type: Hash)
  @@index([title, range])
  @@map("items")
}
"#;
        let read = blocks(text);
        assert_eq!(read[0].title, "datasource db");
        let extension = |name: &str, schema: &str| SchemaOp::CreateExtension {
            name: name.into(),
            schema: schema.into(),
        };
        let ops: Vec<&SchemaOp> = read[0].ops.iter().map(|(op, ..)| op).collect();
        assert_eq!(
            ops,
            [
                &extension("vector", ""),
                &extension("pg_trgm", "extensions"),
                &extension("postgis", ""),
                &extension("pg_trgm2", ""),
            ]
        );
        assert_eq!(read[0].ops[0].1, (4, 4));
        let SchemaOp::CreateTable(table) = &read[1].ops[0].0 else {
            panic!()
        };
        assert_eq!(column_line(&table.columns[4]), "embedding vector(1536)?");
        let shown: Vec<String> = table
            .keys
            .iter()
            .map(|k| format!("{} {} {:?}", key_line(k), k.method, k.ops))
            .collect();
        assert_eq!(
            shown,
            [
                "Primary (id)  []",
                r#"Index (title,data) gin ["gin_trgm_ops", "jsonb_path_ops"]"#,
                r#"Index by_range(range) brin ["int4_minmax_multi_ops"]"#,
                "Index (title) hash []",
                "Index (title,range)  []",
            ]
        );
        let class = |name: &str| operator_class(&tokens(name));
        assert_eq!(
            [
                "TsVectorOps",
                "VarBitMinMaxOps",
                "TimestampTzBloomOps",
                "MacAddr8MinMaxOps",
                "ArrayOps",
                "Desc"
            ]
            .map(class),
            [
                "tsvector_ops",
                "varbit_minmax_ops",
                "timestamptz_bloom_ops",
                "macaddr8_minmax_ops",
                "array_ops",
                ""
            ]
        );
        // A datasource that names no extension says nothing.
        assert!(blocks("datasource db {\n  provider = \"postgresql\"\n}\n").is_empty());
        assert!(blocks("datasource db {\n  extensions = vector\n}\n").is_empty());
        // Nor does a name with a space, or what Prisma would not take.
        for odd in [
            "trgm(map: \"pg trgm\")",
            "vector(",
            "(x)",
            "\"vector\"",
            "vector(map: pg_trgm)x",
        ] {
            let text = format!("datasource db {{\n  extensions = [{odd}]\n}}\n");
            assert!(blocks(&text).is_empty(), "{odd}");
        }
    }

    #[test]
    fn comments_are_stepped_over_and_lines_stay_right() {
        let text = "/* model Old {\n  id Int @id\n} */\nmodel A { // the first\n  id Int @id // @map(\"x\")\n  // b Int\n  at DateTime @updatedAt @ignore\n}\n";
        let blocks = blocks(text);
        assert_eq!(
            (blocks.len(), blocks[0].title.as_str(), blocks[0].lines),
            (1, "model A", (4, 8))
        );
        let SchemaOp::CreateTable(table) = &blocks[0].ops[0].0 else {
            panic!()
        };
        assert_eq!(
            table.columns.iter().map(column_line).collect::<Vec<_>>(),
            ["id Int!", "at DateTime!"]
        );
    }

    #[test]
    fn a_broken_schema_never_panics() {
        for (i, _) in SCHEMA.char_indices() {
            blocks(&SCHEMA[..i]);
            blocks(&SCHEMA[i..]);
        }
        for piece in [
            "model A { ",
            "(",
            "[",
            "{",
            "@",
            "\"",
            "a b @x(",
            "///\n",
            "é",
            "@@map(\"",
            "\"\\é",
        ] {
            blocks(&format!("model B {{\n  a Int {}", piece.repeat(50_000)));
        }
        assert!(blocks("// model A {\n// id Int\n// }\n").is_empty());
        assert!(blocks("model is a word { of prose").is_empty());
    }
}
