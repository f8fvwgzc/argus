//! What the frameworks of a language say: routes, HTTP calls, tables, queues.
//!
//! [`crate::generic`] gives every language its symbols and calls. A reader here
//! adds the facts of one stack, taken from the syntax tree of one file. The
//! facts are the same for all stacks (`argus_core::fact`, `argus_core::schema`),
//! so nothing behind them knows a language or a framework.
//!
//! The rules for a reader:
//! * Only what is written in this file. A name made from variables, a constant
//!   of another file or a prefix nobody can see here gives `literal: false`
//!   with a `${...}` hole where the unknown part stands.
//! * What is not understood is left out. A method is a route or a query because
//!   of the framework the file imports, never because of its name alone.
//! * No reader fails: a file it cannot read gives no facts.

mod csharp;
mod go;
mod jvm;
mod rust;

pub(crate) use go::name_in_code as go_package_name;

use argus_core::schema::{SchemaOp, SchemaSite, SchemaSource};
use argus_core::{lang, stable_id, FactSite, ParsedFile, SymbolRec};
pub(crate) use rust::is_called_to_run;
use tree_sitter::{Language, Node, Parser};

/// One file, as a reader sees it.
pub(crate) struct Source<'a> {
    pub path: &'a str,
    /// One of `argus_core::lang`.
    pub lang: &'a str,
    pub text: &'a str,
    pub root: Node<'a>,
    /// The symbols [`crate::generic`] found; the module symbol is the first.
    pub symbols: &'a [SymbolRec],
}

/// What a reader found.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub facts: Vec<FactSite>,
    pub schema: Vec<SchemaSite>,
}

impl<'a> Source<'a> {
    pub fn text(&self, node: Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or("")
    }

    /// First and last line of a node, from 1.
    pub fn lines(&self, node: Node) -> (i64, i64) {
        (node.start_position().row as i64 + 1, node.end_position().row as i64 + 1)
    }

    /// The innermost symbol that holds a line; the module symbol when no other does.
    pub fn symbol_at(&self, line: i64) -> Option<&'a SymbolRec> {
        self.symbols
            .iter()
            .filter(|s| s.start_line <= line && line <= s.end_line)
            .min_by_key(|s| (s.end_line - s.start_line, s.kind == argus_core::kind::MODULE))
    }

    /// The id of the innermost symbol that holds a node.
    pub fn owner(&self, node: Node) -> &'a str {
        self.symbol_at(self.lines(node).0).map_or("", |s| s.id.as_str())
    }
}

/// Builds a schema site with its stable id.
pub(crate) fn schema_site(
    path: &str,
    symbol_id: &str,
    lines: (i64, i64),
    seq: i64,
    source: SchemaSource,
    certain: bool,
    op: SchemaOp,
) -> SchemaSite {
    SchemaSite {
        id: stable_id(&["schema", path, &seq.to_string()]),
        symbol_id: symbol_id.to_string(),
        file_path: path.to_string(),
        line: lines.0,
        end_line: lines.1,
        seq,
        source,
        certain,
        step: String::new(),
        after: Vec::new(),
        op,
    }
}

/// The reader of a language: a cheap look at the text that says whether the
/// file can have anything for it, so that most files are not parsed twice, and
/// the reader itself.
type Reader = (fn(&str) -> bool, fn(&Source) -> Found);

fn reader(lang: &str) -> Option<Reader> {
    Some(match lang {
        lang::JAVA | lang::KOTLIN => (jvm::may_have, jvm::read),
        lang::GO => (go::may_have, go::read),
        lang::CSHARP => (csharp::may_have, csharp::read),
        lang::RUST => (rust::may_have, rust::read),
        _ => return None,
    })
}

/// Adds what the stack of `lang` says to a parsed file.
pub(crate) fn add(parsed: &mut ParsedFile, path: &str, lang: &str, language: Language, src: &[u8]) {
    let Some((may_have, read)) = reader(lang) else { return };
    let Ok(text) = std::str::from_utf8(src) else { return };
    if !may_have(text) {
        return;
    }
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return;
    }
    let Some(tree) = crate::within::parse(&mut parser, src) else {
        return;
    };
    let found = read(&Source {
        path,
        lang,
        text,
        root: tree.root_node(),
        symbols: &parsed.symbols,
    });
    parsed.facts.extend(found.facts);
    parsed.schema.extend(found.schema);
}
