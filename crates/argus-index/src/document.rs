//! Files that are not code but that tasks touch: HTML pages, stylesheets,
//! Markdown, SQL and Prisma schemas, scripts of Cypher, `go.mod`, `go.work` and configuration. Each becomes a `document` symbol
//! with a short outline as its signature, plus one `section` symbol per
//! heading, element id, selector, table or top-level key, with its line range.
//! A task such as "make the checkout button blue" then finds `#checkout` in
//! `index.html` at its exact lines, and a change to the file is re-indexed
//! like any source file.
//!
//! The outline is read from the text with simple line rules, not a parser: it
//! only has to say where things are, and it never produces edges. What a SQL
//! file, a Prisma schema or a script of Cypher says about tables is read beside
//! it ([`crate::ddl`], [`crate::prisma`], [`crate::cypher`]) and given as schema
//! sites.

use crate::stacks::schema_site;
use crate::{cap_body, cypher, ddl, go, is_of_tests, prisma, sites, unique_ids, withhold};
use anyhow::Result;
use argus_core::schema::{SchemaOp, SchemaSite, SchemaSource};
use argus_core::{file_id, kind, symbol_id, FileRec, ParsedFile, SymbolRec};
use std::borrow::Cow;
use std::collections::HashMap;

pub const HTML: &str = "html";
pub const CSS: &str = "css";
pub const MARKDOWN: &str = "markdown";
pub const SQL: &str = "sql";
/// A script of Cypher: the schema, the migrations or the seed data of a graph
/// database (Neo4j, Memgraph, Kuzu, LadybugDB).
pub const CYPHER: &str = "cypher";
pub const PRISMA: &str = "prisma";
pub const YAML: &str = "yaml";
pub const TOML: &str = "toml";
pub const JSON: &str = "json";
pub const GO_MOD: &str = "go.mod";
pub const GO_WORK: &str = "go.work";

/// Larger documents keep only their file symbol: they are data, not text a
/// task edits by hand.
const MAX_OUTLINED_BYTES: usize = 512 * 1024;
/// Sections per file at most.
const MAX_SECTIONS: usize = 300;

/// The document type of an extension.
pub fn lang_of_extension(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "html" | "htm" => HTML,
        "css" | "scss" | "sass" | "less" => CSS,
        "md" | "markdown" | "mdx" => MARKDOWN,
        "sql" => SQL,
        // `.cql` is Cassandra's too: [`is_other_than_cypher`] leaves such a file out.
        "cypher" | "cyp" | "cql" => CYPHER,
        "prisma" => PRISMA,
        "yaml" | "yml" => YAML,
        "toml" => TOML,
        "json" => JSON,
        _ => return None,
    })
}

pub fn is_document(lang: &str) -> bool {
    matches!(
        lang,
        HTML | CSS | MARKDOWN | SQL | CYPHER | PRISMA | YAML | TOML | JSON | GO_MOD | GO_WORK
    )
}

/// Text for a reader or a browser. Nothing in the graph says that a file needs a page,
/// so it does not matter by which of two paths one is known.
pub(crate) fn is_page(lang: &str) -> bool {
    matches!(lang, HTML | CSS | MARKDOWN)
}

/// Whether a file that [`lang_of_extension`] takes for Cypher is something else:
/// a `.cql` file is Cypher only when its text is ([`cypher::is_cypher`]), and
/// otherwise most likely Cassandra's.
pub fn is_other_than_cypher(path: &str, src: &[u8]) -> bool {
    let is_cql = path
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cql"));
    is_cql && !cypher::is_cypher(&decode(src))
}

/// Lock files and minified files are generated: never indexed.
pub fn is_generated(file_name: &str) -> bool {
    matches!(
        file_name,
        "package-lock.json"
            | "composer.lock"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "Cargo.lock"
            | "poetry.lock"
            | "Gemfile.lock"
    ) || file_name.ends_with(".min.css")
        || file_name.ends_with(".map")
}

pub fn comment_token(lang: &str) -> Option<&'static str> {
    Some(match lang {
        HTML | MARKDOWN => "<!--",
        CSS => "/*",
        SQL => "--",
        YAML | TOML => "#",
        JSON | PRISMA | CYPHER | GO_MOD | GO_WORK => "//",
        _ => return None,
    })
}

/// A heading, id, selector, table or key found in the text.
struct Section {
    name: String,
    /// 1-based.
    line: usize,
    /// Markdown heading level; 0 for kinds without levels.
    level: usize,
}

/// The text of a document. SQL Server's tools write scripts in UTF-16.
fn decode(src: &[u8]) -> Cow<'_, str> {
    let units = |bytes: &[u8], read: fn([u8; 2]) -> u16| -> String {
        let (pairs, _) = bytes.as_chunks::<2>();
        char::decode_utf16(pairs.iter().map(|pair| read(*pair)))
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    match src {
        [0xff, 0xfe, rest @ ..] => Cow::Owned(units(rest, u16::from_le_bytes)),
        [0xfe, 0xff, rest @ ..] => Cow::Owned(units(rest, u16::from_be_bytes)),
        _ => String::from_utf8_lossy(src),
    }
}

/// Whether a path is a test's: its tables are not the project's.
fn is_test(path: &str) -> bool {
    const FOLDERS: &[&str] = &["test", "tests", "__tests__", "spec", "specs", "fixtures", "testdata"];
    let lower = path.to_ascii_lowercase();
    let (folders, file) = lower.rsplit_once('/').unwrap_or(("", &lower));
    let stem = file.split('.').next().unwrap_or(file);
    let mut each = folders.split('/');
    is_of_tests(each.clone())
        || each.any(|f| FOLDERS.contains(&f))
        || stem.starts_with("test_")
        || stem.ends_with("_test")
}

/// Whether a file of SQL or Cypher is the whole schema or one step of a chain,
/// by its name and, where the name leaves it open, by what its statements do.
fn source_of(path: &str, text: &str, ops: &[&SchemaOp]) -> SchemaSource {
    let lower = path.to_ascii_lowercase();
    let (folders, file) = lower.rsplit_once('/').unwrap_or(("", &lower));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let words: Vec<&str> = stem
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let digit = |w: &str| w.starts_with(|c: char| c.is_ascii_digit());
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return SchemaSource::Migration;
    };
    // `0001_schema.sql`, `V1__init.sql`, `migrations/orders.sql`: one of many,
    // whatever it is called.
    let steps = |f: &str| {
        matches!(
            f,
            "migrations" | "migration" | "migrate" | "versions" | "changelog" | "changelogs"
        )
    };
    if digit(first) || first.strip_prefix('v').is_some_and(digit) || folders.split('/').any(steps) {
        return SchemaSource::Migration;
    }
    let whole = |w: &str| matches!(w, "schema" | "schemas" | "structure" | "dump" | "dumps" | "ddl");
    let changes = ["add", "alter", "change", "drop", "fix", "migrate", "update", "upgrade"].contains(first);
    let dumped = text.lines().take(10).any(|l| {
        l.starts_with("--") && (l.contains("database dump") || l.contains("MySQL dump") || l.contains("MariaDB dump"))
    });
    if !changes && (whole(first) || whole(last)) || folders.split('/').any(whole) || dumped {
        return SchemaSource::Snapshot;
    }
    let begins = matches!(
        *first,
        "init" | "initdb" | "initial" | "setup" | "bootstrap" | "install" | "tables" | "database" | "create"
    );
    let creates = |op: &&SchemaOp| {
        matches!(
            op,
            SchemaOp::CreateTable(_)
                | SchemaOp::AddKey { .. }
                | SchemaOp::CreateEnum { .. }
                | SchemaOp::Comment { .. }
                | SchemaOp::View { .. }
                | SchemaOp::CreateExtension { .. }
        )
    };
    let has_table = ops.iter().any(|op| matches!(op, SchemaOp::CreateTable(_)));
    match begins && words.len() <= 2 && has_table && ops.iter().all(creates) {
        true => SchemaSource::Snapshot,
        false => SchemaSource::Migration,
    }
}

/// The table a statement is about, "" when it is about none.
fn table_of(op: &SchemaOp) -> &str {
    match op {
        SchemaOp::CreateTable(table) => &table.name,
        SchemaOp::DropTable { table }
        | SchemaOp::RenameTable { table, .. }
        | SchemaOp::AddColumn { table, .. }
        | SchemaOp::DropColumn { table, .. }
        | SchemaOp::RenameColumn { table, .. }
        | SchemaOp::ChangeColumn { table, .. }
        | SchemaOp::AddKey { table, .. }
        | SchemaOp::DropKey { table, .. }
        | SchemaOp::Comment { table, .. }
        | SchemaOp::Unread { table, .. } => table,
        SchemaOp::CreateEnum { .. }
        | SchemaOp::AddEnumValue { .. }
        | SchemaOp::DropEnum { .. }
        | SchemaOp::Mixin { .. }
        | SchemaOp::OfType { .. }
        | SchemaOp::View { .. }
        | SchemaOp::CreateExtension { .. }
        | SchemaOp::DropExtension { .. } => "",
    }
}

/// The schema sites of a SQL file. A statement belongs to the section of its
/// table when the file creates it, otherwise to the document.
fn sql_sites(path: &str, text: &str, document: &str, sections: &[SymbolRec]) -> Vec<SchemaSite> {
    if ddl::is_way_back(path) || is_test(path) {
        return Vec::new();
    }
    let statements = ddl::file_statements(text);
    let ops: Vec<&SchemaOp> = statements.iter().map(|s| &s.op).collect();
    let source = source_of(path, text, &ops);
    let of_table = |s: &&SymbolRec| s.name.starts_with("table ") || s.name.starts_with("view ");
    let by_line: HashMap<i64, &str> = sections
        .iter()
        .filter(of_table)
        .map(|s| (s.start_line, s.id.as_str()))
        .collect();
    let owners: HashMap<String, &str> = statements
        .iter()
        .filter(|s| matches!(s.op, SchemaOp::CreateTable(_)))
        .filter_map(|s| Some((table_of(&s.op).to_lowercase(), *by_line.get(&s.lines.0)?)))
        .collect();
    statements
        .into_iter()
        .enumerate()
        .map(|(seq, s)| {
            let owner = match s.op {
                SchemaOp::View { .. } => by_line.get(&s.lines.0),
                _ => owners.get(&table_of(&s.op).to_lowercase()),
            };
            let owner = owner.copied().unwrap_or(document);
            schema_site(path, owner, s.lines, seq as i64, source, s.certain, s.op)
        })
        .collect()
}

/// A statement of a script of Cypher that says something about the schema.
struct Script {
    /// Its first and last line, from 0.
    first: usize,
    last: usize,
    ops: Vec<SchemaOp>,
    /// A constraint, an index or a table, and not data that it writes.
    about_schema: bool,
}

/// The statements of a script of Cypher that say something about the schema, in
/// the order they run. A statement ends at its `;`, or else with the last line
/// of text before the next one.
///
/// Data that a statement writes with parameters (`MERGE (u:User {id: $id})`) is
/// a query that a program runs and gives the values of, not seed data, unless
/// the script gives them itself (`:param id => 1`).
fn scripts(text: &str, lines: &[&str]) -> Vec<Script> {
    let mut out: Vec<Script> = Vec::new();
    for (op, line) in cypher::cypher_schema(text) {
        match out.last_mut() {
            Some(last) if last.first == line => last.ops.push(op),
            _ => out.push(Script {
                first: line,
                last: line,
                ops: vec![op],
                about_schema: lines.get(line).is_some_and(|l| sites::is_about_schema(l)),
            }),
        }
    }
    let starts: Vec<usize> = out.iter().map(|s| s.first).collect();
    for (i, script) in out.iter_mut().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(lines.len());
        script.last = statement_end(lines, script.first, next);
    }
    let sets_parameters = lines.iter().any(|l| {
        l.trim_start()
            .get(..6)
            .is_some_and(|w| w.eq_ignore_ascii_case(":param"))
    });
    out.retain(|s| {
        s.about_schema || sets_parameters || !has_parameter(lines.get(s.first..=s.last).unwrap_or_default())
    });
    out
}

/// Whether Cypher has a parameter (`$id`, `$0`), outside of strings and comments.
fn has_parameter(lines: &[&str]) -> bool {
    let mut quote: Option<char> = None;
    let mut in_comment = false;
    for line in lines {
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_comment {
                in_comment = !(c == '*' && chars.next_if_eq(&'/').is_some());
                continue;
            }
            match quote {
                Some(_) if c == '\\' => {
                    chars.next();
                }
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '/' && chars.next_if_eq(&'/').is_some() => break,
                None if c == '/' && chars.next_if_eq(&'*').is_some() => in_comment = true,
                None if c == '$' => {
                    if chars
                        .peek()
                        .is_some_and(|n| n.is_alphanumeric() || matches!(n, '_' | '`'))
                    {
                        return true;
                    }
                }
                None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
                None => {}
            }
        }
    }
    false
}

/// The line, from 0, of the `;` that ends the statement of Cypher that starts on
/// line `first`, outside of strings and comments. Without one, the last line
/// before `next` that is not empty and no comment.
fn statement_end(lines: &[&str], first: usize, next: usize) -> usize {
    let mut quote: Option<char> = None;
    let mut in_comment = false;
    let mut last = first;
    for (at, line) in lines.iter().enumerate().take(next.max(first + 1)).skip(first) {
        let mut chars = line.chars().peekable();
        let mut is_text = false;
        while let Some(c) = chars.next() {
            if in_comment {
                in_comment = !(c == '*' && chars.next_if_eq(&'/').is_some());
                continue;
            }
            match quote {
                Some(_) if c == '\\' => {
                    chars.next();
                }
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '/' && chars.next_if_eq(&'/').is_some() => break,
                None if c == '/' && chars.next_if_eq(&'*').is_some() => {
                    in_comment = true;
                    continue;
                }
                None if c == ';' => return at,
                None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
                None => {}
            }
            is_text |= quote.is_some() || !c.is_whitespace();
        }
        if is_text {
            last = at;
        }
    }
    last
}

/// What the outline calls a statement of Cypher: `constraint user_email`,
/// `index :User`, `node table :User`, `create :User, [:FOLLOWS]`.
fn script_title(line: &str, ops: &[SchemaOp]) -> String {
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix("/*") {
        rest = after.split_once("*/").map_or("", |(_, r)| r).trim_start();
    }
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ';' | ':'))
        .filter(|w| !w.is_empty())
        .take(8)
        .collect();
    let upper: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
    let is = |at: usize, word: &str| upper.get(at).is_some_and(|w| w == word);
    let mut tables: Vec<&str> = Vec::new();
    for table in ops.iter().map(table_of).filter(|t| !t.is_empty()) {
        if !tables.contains(&table) {
            tables.push(table);
        }
    }
    let about = tables.join(", ");
    // `CREATE CONSTRAINT user_email FOR ...`, `CREATE RANGE INDEX IF NOT EXISTS FOR ...`.
    let named = |at: usize| {
        let is_name = upper
            .get(at)
            .is_some_and(|w| !matches!(w.as_str(), "FOR" | "ON" | "IF"));
        words.get(at).filter(|_| is_name).copied()
    };
    let drop = if is(0, "DROP") { "drop " } else { "" };
    let index = (1..4).find(|at| is(*at, "INDEX"));
    let title = if is(1, "CONSTRAINT") {
        format!("{drop}constraint {}", named(2).unwrap_or(&about))
    } else if let Some(at) = index.filter(|_| is(0, "CREATE") || is(0, "DROP")) {
        format!("{drop}index {}", named(at + 1).unwrap_or(&about))
    } else if (is(1, "NODE") || is(1, "REL")) && is(2, "TABLE") {
        format!("{} table {about}", upper[1].to_ascii_lowercase())
    } else {
        let first = words.first().map_or(String::new(), |w| w.to_ascii_lowercase());
        format!("{first} {about}")
    };
    title.trim().chars().take(120).collect()
}

/// The sections of a script of Cypher: one for each statement that says
/// something about the schema.
fn script_sections(lines: &[&str], scripts: &[Script]) -> Vec<Section> {
    let of = |s: &Script| Section {
        name: script_title(lines.get(s.first).copied().unwrap_or(""), &s.ops),
        line: s.first + 1,
        level: 0,
    };
    scripts.iter().map(of).collect()
}

/// The schema sites of a script of Cypher, each owned by the section of its
/// statement. Its file is the whole schema or a step, as a SQL file is.
fn script_sites(
    path: &str,
    text: &str,
    scripts: Vec<Script>,
    document: &str,
    sections: &[SymbolRec],
) -> Vec<SchemaSite> {
    if ddl::is_way_back(path) || is_test(path) {
        return Vec::new();
    }
    let ops: Vec<&SchemaOp> = scripts.iter().flat_map(|s| &s.ops).collect();
    let source = source_of(path, text, &ops);
    let by_line: HashMap<i64, &str> = sections.iter().map(|s| (s.start_line, s.id.as_str())).collect();
    let mut out: Vec<SchemaSite> = Vec::new();
    for script in scripts {
        let lines = (script.first as i64 + 1, script.last as i64 + 1);
        let owner = by_line.get(&lines.0).copied().unwrap_or(document);
        for mut op in script.ops {
            ddl::for_each_line(&mut op, |line| *line += 1);
            let seq = out.len() as i64;
            out.push(schema_site(path, owner, lines, seq, source, true, op));
        }
    }
    out
}

/// The schema sites of a Prisma schema; every block has its own section.
fn prisma_sites(path: &str, blocks: Vec<prisma::Block>, document: &str, sections: &[SymbolRec]) -> Vec<SchemaSite> {
    if is_test(path) {
        return Vec::new();
    }
    let by_line: HashMap<i64, &str> = sections.iter().map(|s| (s.start_line, s.id.as_str())).collect();
    let mut out: Vec<SchemaSite> = Vec::new();
    for block in blocks {
        let owner = by_line.get(&block.lines.0).copied().unwrap_or(document);
        for (op, lines, certain) in block.ops {
            let seq = out.len() as i64;
            out.push(schema_site(
                path,
                owner,
                lines,
                seq,
                SchemaSource::Snapshot,
                certain,
                op,
            ));
        }
    }
    out
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['"', '\''] {
        let open = format!("{name}={quote}");
        if let Some(i) = tag.find(&open) {
            let rest = &tag[i + open.len()..];
            return rest.find(quote).map(|j| &rest[..j]);
        }
    }
    None
}

/// Text between `<tag ...>` and `</tag>` on one line, tags stripped.
fn inner_text(line: &str, tag: &str) -> Option<String> {
    let start = line.find(&format!("<{tag}"))?;
    let open_end = line[start..].find('>')? + start + 1;
    let close = line[open_end..]
        .find(&format!("</{tag}"))
        .map(|i| i + open_end)
        .unwrap_or(line.len());
    let mut text = String::new();
    let mut in_tag = false;
    for c in line[open_end..close].chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

fn html(lines: &[&str]) -> (Vec<Section>, String, Vec<String>) {
    let mut sections = Vec::new();
    let mut title = String::new();
    let mut links = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        if title.is_empty() {
            if let Some(t) = inner_text(&lower, "title")
                .and_then(|_| inner_text(line, "title").or_else(|| inner_text(line, "TITLE")))
            {
                title = t;
            }
        }
        for level in 1..=3 {
            let tag = format!("h{level}");
            if lower.contains(&format!("<{tag}")) {
                if let Some(text) = inner_text(line, &tag) {
                    sections.push(Section {
                        name: text,
                        line: i + 1,
                        level: 0,
                    });
                }
            }
        }
        // Every element with an id on this line.
        let mut rest = *line;
        while let Some(at) = rest.find(" id=") {
            let value = &rest[at + 4..];
            // One without quotes can be of a script: `let id=5;`.
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            if let Some((id, _)) = quote.and_then(|quote| value[1..].split_once(quote)) {
                if !id.is_empty() && !id.contains("{{") {
                    sections.push(Section {
                        name: format!("#{id}"),
                        line: i + 1,
                        level: 0,
                    });
                }
            }
            rest = &rest[at + 4..];
        }
        for (tag, name) in [("<script", "src"), ("<link", "href")] {
            if lower.contains(tag) {
                if let Some(target) = attr(line, &format!(" {name}")) {
                    if !target.starts_with("http") && !target.starts_with("//") {
                        links.push(target.to_string());
                    }
                }
            }
        }
    }
    (sections, title, links)
}

fn markdown(lines: &[&str]) -> (Vec<Section>, String) {
    let mut sections = Vec::new();
    let mut in_code = false;
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            sections.push(Section {
                name: line[level..].trim().to_string(),
                line: i + 1,
                level,
            });
        }
    }
    let title = sections
        .iter()
        .find(|s| s.level == 1)
        .or(sections.first())
        .map(|s| s.name.clone())
        .unwrap_or_default();
    (sections, title)
}

fn css(lines: &[&str]) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut depth = 0usize;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if depth == 0 && t.ends_with('{') && !t.starts_with("/*") {
            let selector = t.trim_end_matches('{').trim();
            if !selector.is_empty() {
                sections.push(Section {
                    name: selector.chars().take(120).collect(),
                    line: i + 1,
                    level: 0,
                });
            }
        }
        depth += t.matches('{').count();
        depth = depth.saturating_sub(t.matches('}').count());
    }
    sections
}

fn sql(lines: &[&str]) -> Vec<Section> {
    let mut sections = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let upper: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
        if upper.first().map(String::as_str) != Some("CREATE") {
            continue;
        }
        // CREATE [OR REPLACE] [TEMP] TABLE|VIEW|FUNCTION|PROCEDURE|INDEX|TYPE [IF NOT EXISTS] name
        let Some(k) = upper.iter().position(|w| {
            matches!(
                w.as_str(),
                "TABLE" | "VIEW" | "FUNCTION" | "PROCEDURE" | "INDEX" | "TYPE" | "TRIGGER"
            )
        }) else {
            continue;
        };
        let mut j = k + 1;
        while upper
            .get(j)
            .is_some_and(|w| matches!(w.as_str(), "IF" | "NOT" | "EXISTS"))
        {
            j += 1;
        }
        if let Some(name) = words.get(j) {
            let name = name
                .trim_matches(|c: char| c == '(' || c == ';' || c == '"' || c == '`')
                .split('(')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                sections.push(Section {
                    name: format!("{} {name}", upper[k].to_lowercase()),
                    line: i + 1,
                    level: 0,
                });
            }
        }
    }
    sections
}

fn keys(lines: &[&str], lang: &str) -> Vec<Section> {
    let mut sections = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let name = match lang {
            // [table] and [[array.of.tables]], but not `["a", "b"],` of a list over many lines.
            TOML if line.starts_with('[') && !line.trim_end().ends_with(',') => {
                line.trim().trim_matches(['[', ']']).to_string()
            }
            TOML => continue,
            // Top-level keys only: no indentation.
            YAML if !line.starts_with([' ', '\t', '-', '#']) && line.contains(':') => {
                line.split(':').next().unwrap_or("").trim().to_string()
            }
            YAML => continue,
            // "key": at the first nesting level, two-space or tab indented.
            JSON => {
                let t = line.trim_start();
                let indent = line.len() - t.len();
                if !(1..=4).contains(&indent) || !t.starts_with('"') {
                    continue;
                }
                match t[1..].split_once('"') {
                    Some((k, rest)) if rest.trim_start().starts_with(':') => k.to_string(),
                    _ => continue,
                }
            }
            _ => continue,
        };
        if !name.is_empty() {
            sections.push(Section {
                name,
                line: i + 1,
                level: 0,
            });
        }
    }
    sections
}

/// Outline one document file.
pub fn parse_document(rel_path: &str, service: &str, src: &[u8], hash: &str, lang: &'static str) -> Result<ParsedFile> {
    let whole = decode(src);
    let total = whole.lines().count().max(1) as i64;
    // Of settings that are too many for an outline only the first lines are kept.
    let read = match lang {
        YAML | TOML | JSON => whole.floor_char_boundary(MAX_OUTLINED_BYTES),
        _ => whole.len(),
    };
    // No value of a setting goes into the graph.
    let text = withhold(rel_path, &whole[..read]);
    let lines: Vec<&str> = text.lines().collect();
    let module = rel_path
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(rel_path)
        .replace(['/', '\\'], ".");
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
    let mut out = ParsedFile {
        file: Some(FileRec {
            id: file_id(rel_path),
            path: rel_path.to_string(),
            service: service.to_string(),
            lang: lang.to_string(),
            content_hash: hash.to_string(),
        }),
        ..ParsedFile::default()
    };
    let symbol =
        |name: &str, qn: &str, k: &str, signature: String, doc: String, start: i64, end: i64, body: String| SymbolRec {
            id: symbol_id(rel_path, qn, k),
            name: name.to_string(),
            qualified_name: qn.to_string(),
            kind: k.to_string(),
            signature,
            doc,
            prose: String::new(),
            body,
            file_path: rel_path.to_string(),
            service: service.to_string(),
            start_line: start,
            end_line: end,
            is_test: false,
        };
    out.symbols.push(symbol(
        &file_name,
        &module,
        kind::MODULE,
        String::new(),
        String::new(),
        1,
        total,
        String::new(),
    ));

    let blocks = match lang {
        PRISMA => prisma::blocks(&text),
        _ => Vec::new(),
    };
    let scripts = match lang {
        CYPHER => scripts(&text, &lines),
        _ => Vec::new(),
    };
    // Where each section ends, when that is not before the next one: a block at
    // its brace, a statement at its `;`. From 1.
    let ends: Vec<usize> = match lang {
        PRISMA => blocks.iter().map(|b| b.lines.1 as usize).collect(),
        _ => scripts.iter().map(|s| s.last + 1).collect(),
    };
    let (mut sections, title, links) = if src.len() > MAX_OUTLINED_BYTES {
        (Vec::new(), String::new(), Vec::new())
    } else {
        match lang {
            HTML => html(&lines),
            MARKDOWN => {
                let (s, t) = markdown(&lines);
                (s, t, Vec::new())
            }
            CSS => (css(&lines), String::new(), Vec::new()),
            SQL => (sql(&lines), String::new(), Vec::new()),
            CYPHER => (script_sections(&lines, &scripts), String::new(), Vec::new()),
            PRISMA => {
                let of = |b: &prisma::Block| Section {
                    name: b.title.clone(),
                    line: b.lines.0 as usize,
                    level: 0,
                };
                (blocks.iter().map(of).collect(), String::new(), Vec::new())
            }
            GO_MOD | GO_WORK => Default::default(),
            _ => (keys(&lines, lang), String::new(), Vec::new()),
        }
    };
    sections.truncate(MAX_SECTIONS);

    // The document itself: what it is called and what is in it, at a glance.
    let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
    let mut outline = names.join(", ");
    if !links.is_empty() {
        outline = format!("{outline}; uses {}", links.join(", "));
    }
    let outline: String = outline.trim_start_matches("; ").chars().take(240).collect();
    let doc: String = title.chars().take(200).collect();
    let document_qn = format!("{module}.{file_name}");
    out.symbols.push(symbol(
        &file_name,
        &document_qn,
        kind::DOCUMENT,
        outline,
        doc,
        1,
        total,
        cap_body(text.as_bytes()),
    ));

    // Each section runs to the line before the next section of the same or a
    // higher level (Markdown), or before the next section (everything else).
    for (i, s) in sections.iter().enumerate() {
        let next = match ends.get(i) {
            Some(end) => Some(*end),
            None => sections[i + 1..]
                .iter()
                .find(|n| s.level == 0 || n.level <= s.level)
                .map(|n| n.line - 1),
        };
        let end = next.unwrap_or(lines.len()).max(s.line);
        let body = lines[s.line - 1..end].join("\n");
        let qn = format!("{document_qn}.{}", s.name);
        out.symbols.push(symbol(
            &s.name,
            &qn,
            kind::SECTION,
            String::new(),
            String::new(),
            s.line as i64,
            end as i64,
            cap_body(body.as_bytes()),
        ));
    }
    let document = symbol_id(rel_path, &document_qn, kind::DOCUMENT);
    out.schema = match lang {
        SQL => sql_sites(rel_path, &text, &document, &out.symbols),
        CYPHER => script_sites(rel_path, &text, scripts, &document, &out.symbols[2..]),
        PRISMA => prisma_sites(rel_path, blocks, &document, &out.symbols[2..]),
        _ => Vec::new(),
    };
    if lang == GO_MOD || lang == GO_WORK {
        out.imports = match src {
            // `go` reads them as bytes of UTF-8.
            [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => go::unreadable(rel_path),
            _ => go::module_sites(rel_path, &whole),
        };
    }
    let module = out.symbols[0].id.clone();
    if file_name == "Cargo.toml" {
        out.facts.extend(crate::cargo::needs(rel_path, &module, &whole));
    }
    if file_name == "package.json" {
        out.facts = crate::typescript::dependencies(rel_path, &module, &whole);
    }
    if lang == JSON {
        out.facts
            .extend(crate::typescript::module_names(rel_path, &module, &whole));
    }
    if file_name == "pnpm-workspace.yaml" {
        out.facts = crate::typescript::workspace_folders(rel_path, &module, &whole);
    }
    unique_ids(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(path: &str, src: &str) -> Vec<(String, String, i64, i64)> {
        let lang = lang_of_extension(path.rsplit('.').next().unwrap()).unwrap();
        let p = parse_document(path, "svc", src.as_bytes(), "h", lang).unwrap();
        p.symbols
            .into_iter()
            .map(|s| (s.kind, s.name, s.start_line, s.end_line))
            .collect()
    }

    #[test]
    fn an_html_page_has_its_title_ids_headings_and_links() {
        let src = "<!doctype html>\n<html><head><title>Demo shop</title>\n<link rel=\"stylesheet\" href=\"style.css\"></head>\n<body>\n<h1>Demo shop</h1>\n<button id=\"checkout\" class=\"big\">Checkout</button>\n<div id='cart'></div>\n<script src=\"app.js\"></script>\n</body></html>\n";
        let p = parse_document("web/index.html", "web", src.as_bytes(), "h", HTML).unwrap();
        let doc = p.symbols.iter().find(|s| s.kind == kind::DOCUMENT).unwrap();
        assert_eq!((doc.name.as_str(), doc.doc.as_str()), ("index.html", "Demo shop"));
        assert_eq!(doc.signature, "Demo shop, #checkout, #cart; uses style.css, app.js");
        assert_eq!(doc.qualified_name, "web.index.index.html");
        let checkout = p.symbols.iter().find(|s| s.name == "#checkout").unwrap();
        assert_eq!((checkout.kind.as_str(), checkout.start_line), (kind::SECTION, 6));
        assert!(checkout.body.contains("<button id=\"checkout\""));
    }

    #[test]
    fn markdown_sections_run_to_the_next_heading_of_their_level() {
        let src = "# Guide\nintro\n## Install\nsteps\n```\n# not a heading\n```\n## Use\nmore\n# Other\n";
        let o = outline("docs/guide.md", src);
        assert!(o.contains(&("section".into(), "Guide".into(), 1, 9)), "{o:?}");
        assert!(o.contains(&("section".into(), "Install".into(), 3, 7)), "{o:?}");
        assert!(o.contains(&("section".into(), "Use".into(), 8, 9)), "{o:?}");
        assert!(!o.iter().any(|s| s.1 == "not a heading"));
    }

    #[test]
    fn css_sql_and_config_files_list_what_they_define() {
        let css =
            ".btn {\n  color: red;\n}\n@media (max-width: 600px) {\n  .btn { color: blue; }\n}\n#checkout:hover {\n}\n";
        let names: Vec<String> = outline("web/style.css", css)
            .into_iter()
            .filter(|s| s.0 == "section")
            .map(|s| s.1)
            .collect();
        assert_eq!(names, [".btn", "@media (max-width: 600px)", "#checkout:hover"]);

        let sql = "CREATE TABLE IF NOT EXISTS orders (\n  id int\n);\ncreate view open_orders as select 1;\nCREATE OR REPLACE FUNCTION total(x int) returns int;\n";
        let names: Vec<String> = outline("db/schema.sql", sql)
            .into_iter()
            .filter(|s| s.0 == "section")
            .map(|s| s.1)
            .collect();
        assert_eq!(names, ["table orders", "view open_orders", "function total"]);

        let yaml = "name: shop\nservices:\n  web:\n    image: x\n# comment\nversion: 3\n";
        let names: Vec<String> = outline("docker-compose.yml", yaml)
            .into_iter()
            .filter(|s| s.0 == "section")
            .map(|s| s.1)
            .collect();
        assert_eq!(names, ["name", "services", "version"]);

        let toml = "[package]\nname = \"x\"\n[[bin]]\nname = \"y\"\n";
        let names: Vec<String> = outline("Cargo.toml", toml)
            .into_iter()
            .filter(|s| s.0 == "section")
            .map(|s| s.1)
            .collect();
        assert_eq!(names, ["package", "bin"]);

        let json = "{\n  \"name\": \"shop\",\n  \"scripts\": {\n    \"test\": \"jest\"\n  }\n}\n";
        let names: Vec<String> = outline("package.json", json)
            .into_iter()
            .filter(|s| s.0 == "section")
            .map(|s| s.1)
            .collect();
        assert_eq!(names, ["name", "scripts", "test"]);
    }

    /// The schema sites of a file: the owner, the line, the source and the kind
    /// of the statement with its table.
    fn sites(path: &str, src: &[u8]) -> Vec<String> {
        let lang = lang_of_extension(path.rsplit('.').next().unwrap()).unwrap();
        let p = parse_document(path, "svc", src, "h", lang).unwrap();
        let owner = |id: &str| p.symbols.iter().find(|s| s.id == id).unwrap().name.clone();
        for (i, s) in p.schema.iter().enumerate() {
            assert_eq!((s.seq, s.file_path.as_str()), (i as i64, path));
        }
        p.schema
            .iter()
            .map(|s| {
                let op = format!("{:?}", s.op);
                let op = op.split([' ', '(']).next().unwrap();
                let sure = if s.certain { "" } else { " ~" };
                format!(
                    "{} {}-{} {:?} {op} {}{sure}",
                    owner(&s.symbol_id),
                    s.line,
                    s.end_line,
                    s.source,
                    table_of(&s.op)
                )
            })
            .collect()
    }

    #[test]
    fn a_sql_file_says_what_it_does_to_the_schema() {
        let sql = b"-- orders\nCREATE TABLE orders (\n  id int\n);\nCREATE INDEX i ON orders (id);\nALTER TABLE users ADD COLUMN a int,\n  DROP COLUMN b;\nDO $$ BEGIN\n  ALTER TABLE orders ADD COLUMN c int;\nEND $$;\nCREATE TYPE mood AS ENUM ('ok');\n";
        assert_eq!(
            sites("db/migrations/0002_orders.sql", sql),
            [
                "table orders 2-4 Migration CreateTable orders",
                "table orders 5-5 Migration AddKey orders",
                "0002_orders.sql 6-6 Migration AddColumn users",
                "0002_orders.sql 7-7 Migration DropColumn users",
                "table orders 9-9 Migration AddColumn orders ~",
                "0002_orders.sql 11-11 Migration CreateEnum ",
            ]
        );
        // SQL Server's tools write UTF-16.
        let wide: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(
                "CREATE TABLE [a] ([id] int)\r\nGO\r\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        assert_eq!(sites("db/a.sql", &wide), ["table [a] 1-1 Migration CreateTable a"]);
        // Too large for an outline, not for its tables.
        let large = format!("{}CREATE TABLE a (id int);\n", "-- a comment\n".repeat(60_000));
        assert_eq!(
            sites("db/b.sql", large.as_bytes()),
            ["b.sql 60001-60001 Migration CreateTable a"]
        );
    }

    #[test]
    fn a_sql_file_is_the_whole_schema_or_a_step() {
        let create = b"CREATE TABLE a (id int);";
        let source = |path: &str, sql: &[u8]| {
            let p = parse_document(path, "svc", sql, "h", SQL).unwrap();
            p.schema[0].source
        };
        for path in [
            "schema.sql",
            "db/structure.sql",
            "db/app_schema.sql",
            "db/schema/orders.sql",
            "dump.sql",
            "docker/init.sql",
            "db/create_tables.sql",
        ] {
            assert_eq!(source(path, create), SchemaSource::Snapshot, "{path}");
        }
        for path in [
            "0001_schema.sql",
            "V1__init.sql",
            "db/schemas/10-orders.sql",
            "db/migrations/init.sql",
            "db/migrations/20260101_init/migration.sql",
            "schema/migrations/orders.sql",
            "db/update_schema.sql",
            "db/orders.sql",
            "db/create_orders_for_shops.sql",
        ] {
            assert_eq!(source(path, create), SchemaSource::Migration, "{path}");
        }
        let changes = b"CREATE TABLE a (id int); ALTER TABLE b DROP COLUMN c;";
        assert_eq!(source("docker/init.sql", changes), SchemaSource::Migration);
        let dump = b"--\n-- PostgreSQL database dump\n--\nCREATE TABLE a (id int);";
        assert_eq!(source("db/shop.sql", dump), SchemaSource::Snapshot);
    }

    #[test]
    fn ways_back_tests_and_queries_have_no_schema() {
        let sql = b"CREATE TABLE a (id int);";
        for path in [
            "db/0001_a.down.sql",
            "db/down.sql",
            "db/U1__a.sql",
            "db/undo/a.sql",
            "tests/fixtures/a.sql",
            "e2e/a.sql",
            "db/test_a.sql",
        ] {
            assert!(sites(path, sql).is_empty(), "{path}");
        }
        assert!(sites("db/a.sql", b"SELECT * FROM a; -- CREATE TABLE b (id int);\n").is_empty());
        let both = b"-- +goose Up\nCREATE TABLE a (id int);\n-- +goose Down\nDROP TABLE a;\n";
        assert_eq!(sites("db/1_a.sql", both), ["table a 2-2 Migration CreateTable a"]);
    }

    #[test]
    fn a_prisma_schema_has_its_models_as_sections_and_tables() {
        let src = "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Order {\n  id Int @id\n\n  @@map(\"orders\")\n}\n\n// the end\nenum Status {\n  OPEN\n}\n";
        assert_eq!(
            outline("prisma/schema.prisma", src),
            [
                ("module".to_string(), "schema.prisma".to_string(), 1, 14),
                ("document".to_string(), "schema.prisma".to_string(), 1, 14),
                ("section".to_string(), "model Order".to_string(), 5, 9),
                ("section".to_string(), "enum Status".to_string(), 12, 14),
            ]
        );
        assert_eq!(
            sites("prisma/schema.prisma", src.as_bytes()),
            [
                "model Order 5-9 Snapshot CreateTable orders",
                "enum Status 12-14 Snapshot CreateEnum ",
            ]
        );
        assert!(is_document(PRISMA) && comment_token(PRISMA) == Some("//"));
    }

    const GRAPH_SCHEMA: &str = "// The people and what they watch.\n\
CREATE CONSTRAINT person_email IF NOT EXISTS\n\
FOR (p:Person) REQUIRE p.email IS UNIQUE;\n\
\n\
CREATE INDEX FOR (m:Movie) ON (m.title);\n\
CREATE VECTOR INDEX movie_plots FOR (m:Movie) ON m.embedding\n\
OPTIONS {indexConfig: {`vector.dimensions`: 1536}};\n\
// Seed data\n\
MERGE (p:Person {email: 'ann@example.com', name: 'Ann'})\n\
MERGE (m:Movie {title: 'Up'})\n\
MERGE (p)-[:WATCHED {stars: 5}]->(m);\n\
MATCH (n) RETURN count(n);\n";

    #[test]
    fn a_cypher_script_has_a_section_for_each_statement_about_the_schema() {
        assert_eq!(
            outline("db/schema.cypher", GRAPH_SCHEMA),
            [
                ("module".to_string(), "schema.cypher".to_string(), 1, 12),
                ("document".to_string(), "schema.cypher".to_string(), 1, 12),
                ("section".to_string(), "constraint person_email".to_string(), 2, 3),
                ("section".to_string(), "index :Movie".to_string(), 5, 5),
                ("section".to_string(), "index movie_plots".to_string(), 6, 7),
                (
                    "section".to_string(),
                    "merge :Person, :Movie, [:WATCHED]".to_string(),
                    9,
                    11
                ),
            ]
        );
        assert_eq!(
            sites("db/schema.cypher", GRAPH_SCHEMA.as_bytes()),
            [
                "constraint person_email 2-3 Snapshot CreateTable :Person",
                "index :Movie 5-5 Snapshot CreateTable :Movie",
                "index movie_plots 6-7 Snapshot CreateTable :Movie",
                "merge :Person, :Movie, [:WATCHED] 9-11 Snapshot CreateTable :Person",
                "merge :Person, :Movie, [:WATCHED] 9-11 Snapshot CreateTable :Movie",
                "merge :Person, :Movie, [:WATCHED] 9-11 Snapshot CreateTable [:WATCHED]",
            ]
        );
        let p = parse_document("db/schema.cypher", "svc", GRAPH_SCHEMA.as_bytes(), "h", CYPHER).unwrap();
        let SchemaOp::CreateTable(watched) = &p.schema[5].op else {
            panic!("no relationship type")
        };
        assert_eq!(watched.columns[0].name, "stars");
        assert!(is_document(CYPHER) && comment_token(CYPHER) == Some("//"));
        for ext in ["cypher", "cyp", "CQL"] {
            assert_eq!(lang_of_extension(ext), Some(CYPHER));
        }
    }

    #[test]
    fn cypher_migrations_are_steps_and_a_seed_script_says_its_labels_once() {
        let step = "CREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE;\n";
        for path in [
            "neo4j/migrations/V001__create_users.cypher",
            "db/migrations/0002_users.cyp",
            "graph/seed.cypher",
        ] {
            assert_eq!(
                sites(path, step.as_bytes()),
                ["constraint :User 1-1 Migration CreateTable :User"],
                "{path}"
            );
        }
        assert_eq!(
            sites("graph/schema.cypher", step.as_bytes()),
            ["constraint :User 1-1 Snapshot CreateTable :User"]
        );
        // An undo of neo4j-migrations and the data of a test describe nothing.
        for path in [
            "neo4j/migrations/U001__create_users.cypher",
            "tests/fixtures/graph.cypher",
        ] {
            assert!(sites(path, step.as_bytes()).is_empty(), "{path}");
        }
        let seed =
            "CREATE (:User {name: 'Ann'});\nCREATE (:User {name: 'Bob'});\nCREATE (:User {name: 'Cy', age: 3});\n";
        assert_eq!(
            sites("graph/seed.cypher", seed.as_bytes()),
            [
                "create :User 1-1 Migration CreateTable :User",
                "create :User 3-3 Migration CreateTable :User",
            ]
        );
    }

    #[test]
    fn a_query_that_a_program_gives_parameters_is_no_schema() {
        // `queries/buy.cypher`, which the program reads and runs with its values.
        let query = "MATCH (u:User {email: $email}), (i:Item {id: $item})\n\
                     MERGE (u)-[b:BOUGHT]->(i)\n\
                     SET b.at = datetime()\n\
                     RETURN b;\n\
                     // A `$` in a string or a comment is no parameter.\n\
                     CREATE (:Price {sign: '$', note: \"$5\"}); // $id\n\
                     CREATE CONSTRAINT FOR (i:Item) REQUIRE i.id IS UNIQUE;\n";
        assert_eq!(
            outline("queries/buy.cypher", query)[2..],
            [
                ("section".to_string(), "create :Price".to_string(), 6, 6),
                ("section".to_string(), "constraint :Item".to_string(), 7, 7),
            ]
        );
        // A script of cypher-shell that gives its parameters itself is seed data.
        let seed = ":param email => 'ann@example.com';\nMERGE (u:User {email: $email});\n";
        assert_eq!(
            sites("graph/seed.cypher", seed.as_bytes()),
            ["merge :User 2-2 Migration CreateTable :User"]
        );
    }

    #[test]
    fn statements_of_kuzu_are_sections_and_tables() {
        let src = "CREATE NODE TABLE User(name STRING, PRIMARY KEY (name));\n\
                   CREATE REL TABLE Follows(FROM User TO User, since DATE);\n\
                   COPY User FROM 'users.csv';\n";
        assert_eq!(
            sites("graph/schema.cypher", src.as_bytes()),
            [
                "node table :User 1-1 Snapshot CreateTable :User",
                "rel table [:Follows] 2-2 Snapshot CreateTable [:Follows]",
            ]
        );
    }

    #[test]
    fn a_cql_file_is_read_only_when_it_is_cypher() {
        let cypher = "// users\nMATCH (n) DETACH DELETE n;\nCREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE;\n";
        let read = crate::parse_file("graph/reset.cql", "svc", cypher.as_bytes(), "h").unwrap();
        let read = read.expect("a script of Cypher");
        assert_eq!(read.file.unwrap().lang, CYPHER);
        assert_eq!(read.schema.len(), 1);
        for cassandra in [
            "CREATE KEYSPACE shop WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1};\n",
            "USE shop;\nCREATE TABLE users (id uuid PRIMARY KEY, name text);\n",
            "-- the users\nCREATE TABLE IF NOT EXISTS shop.users (id uuid PRIMARY KEY);\nCREATE INDEX ON shop.users (name);\n",
            "INSERT INTO users (id, name) VALUES (uuid(), 'Ann');\n",
            "",
        ] {
            let parsed = crate::parse_file("db/schema.cql", "svc", cassandra.as_bytes(), "h").unwrap();
            assert!(parsed.is_none(), "{cassandra}");
        }
        // The other extensions are Cypher whatever is in them.
        assert!(crate::parse_file("db/empty.cypher", "svc", b"", "h").unwrap().is_some());
    }

    #[test]
    fn large_and_generated_files_are_not_outlined() {
        let big = "x: 1\n".repeat(200_000);
        let p = parse_document("data.yaml", "s", big.as_bytes(), "h", YAML).unwrap();
        assert_eq!(p.symbols.iter().filter(|s| s.kind == kind::SECTION).count(), 0);
        assert!(is_generated("package-lock.json") && is_generated("app.min.css") && !is_generated("package.json"));
        assert_eq!(lang_of_extension("HTML"), Some(HTML));
        assert_eq!(lang_of_extension("rs"), None);
    }

    #[test]
    fn a_go_mod_in_utf16_is_one_that_go_cannot_read() {
        let text = "module example.com/m\n";
        let le: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let be: Vec<u8> = [0xfe, 0xff]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        for (path, lang, src) in [("go.mod", GO_MOD, le), ("a/go.work", GO_WORK, be)] {
            let read = parse_document(path, "svc", &src, "h", lang).unwrap();
            let unread = read
                .imports
                .iter()
                .filter(|s| s.name == "unread")
                .map(|s| s.alias.as_str());
            assert_eq!(unread.collect::<Vec<_>>(), [""], "{path}");
        }
        let plain = parse_document("go.mod", "svc", text.as_bytes(), "h", GO_MOD).unwrap();
        assert!(!plain.imports.iter().any(|s| s.name == "unread"));
    }
}
