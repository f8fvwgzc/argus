//! Every language besides Python, TypeScript and JavaScript: a Tree-sitter
//! grammar and a tags query per language (the format GitHub code navigation
//! uses).
//!
//! A tags query names definitions (`@definition.function`, `@definition.class`,
//! ...) and call sites (`@reference.call`), each with its `@name`. That is
//! enough for symbols with line ranges, qualified names from how definitions
//! nest, and call sites with their receiver. Import sites are extracted for Go
//! ([`crate::go`]), for Rust ([`crate::names::rust_uses`]), and for Java, Kotlin
//! and C# ([`crate::packages`]), where they say which package or namespace a name
//! is of. Argus does not resolve the module systems of the others, so a call into
//! another file is matched by name and is at most `inferred` there.

mod chains;
mod grammars;
mod hidden;
mod tags;
mod text;

use crate::facts::{fact_about, fact_site};
use crate::names::{blocks, rust, rust_uses};
use crate::type_uses::{self, TypeUse};
use crate::{cap_body, go, unique_ids};
use anyhow::{anyhow, Context, Result};
use argus_core::{
    bound, fact, file_id, kind, lang, stable_id, symbol_id, CallSite, FactSite, FileRec, ParsedFile, SymbolRec,
};
use grammars::{by_extension, position, Grammar, Qualifier, Query, GRAMMARS};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::OnceLock;
use tags::{Tag, TagsQuery};
use text::{Lines, SourceLines};
use tree_sitter::{Language, Tree};

/// The language of a file extension (without the dot), when a grammar reads it.
pub(crate) fn lang_of_extension(ext: &str) -> Option<&'static str> {
    by_extension(ext).map(|g| g.lang)
}

/// The line comment token of a language read here.
pub(crate) fn comment_token(lang: &str) -> Option<&'static str> {
    position(lang).map(|i| GRAMMARS[i].comment)
}

/// A second line comment token of a language read here (PHP's `#`).
pub(crate) fn alt_comment_token(lang: &str) -> Option<&'static str> {
    position(lang).and_then(|i| GRAMMARS[i].alt_comment)
}

/// The grammar that reads a file of a language read here, and the text it reads:
/// the file itself, or the file with the `;` written out that the grammar needs.
/// Its lines are those of the file.
pub(crate) fn grammar_and_text<'s>(
    path: &str,
    src: &'s [u8],
    lang: &str,
) -> Option<(&'static str, Language, Cow<'s, [u8]>)> {
    let grammar = &GRAMMARS[position(grammar_lang(path, src, lang))?];
    let text = match grammar.semicolons {
        true => Cow::Owned(text::with_semicolons(src).0),
        false => readable(src, grammar.lang),
    };
    Some((grammar.lang, grammar.language.into(), text))
}

/// The text that a grammar is given. Three scanners in C cannot take every text, and nothing can
/// stop them. Kotlin's never ends when the file ends in an annotation without a line break, and
/// Perl's when it ends inside a here-document. Ruby's ends the whole program when more than 255
/// characters stand right behind `<<`, in quotes or as one name, which it takes for the name of
/// a here-document. Nothing in the text moves, but there can be more behind it. It is for the
/// parser alone: what is shown of a file is [`text_of_nodes`].
fn readable<'s>(src: &'s [u8], lang: &str) -> Cow<'s, [u8]> {
    match lang {
        lang::KOTLIN if !src.ends_with(b"\n") => Cow::Owned([src, b"\n"].concat()),
        lang::PERL if src.windows(2).any(|w| w == b"<<") => Cow::Owned([src, b"\n1;\n"].concat()),
        lang::RUBY => {
            let mut text = Cow::Borrowed(src);
            for at in (0..src.len().saturating_sub(2)).filter(|at| src[*at..].starts_with(b"<<")) {
                let behind = &src[at + 2..];
                let behind = behind
                    .strip_prefix(b"~")
                    .or(behind.strip_prefix(b"-"))
                    .unwrap_or(behind);
                let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || !b.is_ascii();
                let is_long = match behind.split_first() {
                    Some((quote @ (b'"' | b'\'' | b'`'), name)) => {
                        name.iter().take_while(|b| *b != quote).take(256).count()
                    }
                    _ => behind.iter().take_while(|b| is_name(b)).take(256).count(),
                } > 255;
                if is_long {
                    text.to_mut()[at..at + 2].copy_from_slice(b"+ ");
                }
            }
            text
        }
        _ => Cow::Borrowed(src),
    }
}

/// The text in which the nodes of a tree are looked up that was made of `read`, for the file `src`:
/// the file itself, unless `read` is longer and a node can reach behind its end.
pub(crate) fn text_of_nodes<'s>(src: &'s [u8], read: &'s [u8]) -> &'s [u8] {
    if read.len() == src.len() {
        src
    } else {
        read
    }
}

/// Compiled tags queries, built the first time a language is parsed.
/// A query that does not compile is an error for every file of its language.
static QUERIES: [OnceLock<Result<TagsQuery, String>>; GRAMMARS.len()] = [const { OnceLock::new() }; GRAMMARS.len()];

fn tags_query(i: usize) -> Result<&'static TagsQuery> {
    let g = &GRAMMARS[i];
    QUERIES[i]
        .get_or_init(|| {
            let query = match g.query {
                Query::Crate { ours, theirs } => format!("{ours}\n{theirs}"),
                Query::Own(q) => q.to_string(),
            };
            TagsQuery::new(g.language.into(), &query, g.locals).map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| anyhow!("{} tags query: {e}", g.lang))
}

/// What a definition tag declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Def {
    /// A function, method, macro or constructor: a method when a class-like
    /// definition directly encloses it or an owner is written before its name.
    Callable,
    Class,
    /// A block that adds members to a type named elsewhere (Rust `impl`, Swift
    /// `extension`, Objective-C `@implementation`). It is a class symbol only when
    /// the file has no other definition with its name.
    Impl,
    Interface,
    Module,
    Type,
    Enum,
    /// The body of an anonymous class (`new Runnable() { ... }`, Kotlin
    /// `object : Runnable { }`): its functions are methods, but it is no symbol
    /// and adds no name.
    Anonymous,
    /// A lambda (Kotlin): no symbol and no name. A bare call in it may be made
    /// on the lambda's receiver (`sb.apply { append(x) }`).
    Lambda,
    /// Code that runs nothing (a typespec: Elixir `@spec`, Erlang `-spec`):
    /// what reads as a call in it names a type.
    Skip,
}

impl Def {
    /// The definition kind a tags query names, when Argus keeps it. `test` is a
    /// test case (`TEST(Suite, Name)`, Zig `test "name"`), `declaration` a
    /// member declared without a body (a C++ method defined out of line), and
    /// `file_namespace` a namespace that runs to the end of the file (C#
    /// `namespace Shop;`).
    fn of(syntax_type: &str) -> Option<Def> {
        Some(match syntax_type {
            "function" | "method" | "macro" | "constructor" | "test" | "declaration" => Def::Callable,
            "class" | "struct" | "object" | "record" | "union" => Def::Class,
            "impl" => Def::Impl,
            "interface" | "trait" | "protocol" => Def::Interface,
            "module" | "namespace" | "package" | "file_namespace" => Def::Module,
            "type" => Def::Type,
            "enum" => Def::Enum,
            "anonymous" => Def::Anonymous,
            "lambda" => Def::Lambda,
            "skip" => Def::Skip,
            _ => return None,
        })
    }

    /// A definition directly inside one of these makes a callable a method.
    fn holds_methods(self) -> bool {
        matches!(
            self,
            Def::Class | Def::Impl | Def::Interface | Def::Enum | Def::Anonymous
        )
    }

    /// A scope that is no symbol and adds no name to what it holds.
    fn is_marker(self) -> bool {
        matches!(self, Def::Anonymous | Def::Lambda | Def::Skip)
    }

    fn is_type(self) -> bool {
        matches!(self, Def::Class | Def::Impl | Def::Interface | Def::Enum)
    }
}

/// One definition tag, read.
struct Definition {
    def: Def,
    name: String,
    /// Names written before the name and joined to it (`Cart` in `Cart::total`).
    owner: Vec<String>,
    range: Range<usize>,
    name_start: usize,
    docs: Option<String>,
    /// A variable that stands for the instance inside this method (a Go
    /// receiver, F#'s self identifier).
    self_var: Option<String>,
    /// Marked a test where it is written (`TEST(...)`, Zig `test`, Rust `#[test]`).
    test: bool,
    /// Declared without a body: no symbol when the file also defines it.
    declaration: bool,
    /// Filled once nesting is known.
    qualified_name: String,
    kind: &'static str,
    id: String,
    is_test: bool,
    /// The definition this one is written in.
    parent: Option<usize>,
}

/// One file being read: what its symbols and call sites share.
struct File<'a> {
    path: &'a str,
    service: &'a str,
    src: &'a [u8],
    /// The source as the receivers of calls are read from it ([`chains`]).
    chained: Cow<'a, [u8]>,
    lines: Lines,
    /// The text of each line, for doc comments.
    text: SourceLines<'a>,
    grammar: &'a Grammar,
    is_test: bool,
    tree: Tree,
    /// See [`text_of_nodes`].
    of_nodes: &'a [u8],
}

/// Parse one file of a language read through a grammar and a tags query.
pub fn parse_generic(rel_path: &str, service: &str, src: &[u8], hash: &str, lang: &str) -> Result<ParsedFile> {
    let lang = grammar_lang(rel_path, src, lang);
    let large = src.len() > CALLS_UP_TO_BYTES;
    let i = position(lang).with_context(|| format!("no grammar for language {lang:?}"))?;
    let read = readable(src, lang);
    let (tags, tree) =
        tags_for(tags_query(i)?, &GRAMMARS[i], src, &read).with_context(|| format!("tags of {rel_path}"))?;
    let text = String::from_utf8_lossy(src);
    let file = File {
        path: rel_path,
        service,
        src,
        chained: chains::with_points_below(src, GRAMMARS[i].lang, GRAMMARS[i].comment),
        lines: Lines::new(src),
        text: SourceLines::new(text.lines().collect()),
        grammar: &GRAMMARS[i],
        is_test: text::is_test_path(rel_path),
        tree,
        of_nodes: text_of_nodes(src, &read),
    };
    let module = module_name(rel_path);
    let module_id = symbol_id(rel_path, &module, kind::MODULE);

    let mut defs: Vec<Definition> = tags
        .iter()
        .filter(|t| t.is_definition)
        .filter_map(|t| definition(t, &file))
        .collect();
    defs.sort_by_key(|d| (d.range.start, Reverse(d.range.end)));
    if file.grammar.clauses {
        merge_clauses(&mut defs);
    }
    name_definitions(&mut defs, &file, &module, &module_id);
    let ids = symbol_ids(&defs);

    let mut out = ParsedFile {
        file: Some(FileRec {
            id: file_id(rel_path),
            path: rel_path.to_string(),
            service: service.to_string(),
            lang: file.grammar.lang.to_string(),
            content_hash: hash.to_string(),
        }),
        ..ParsedFile::default()
    };
    out.symbols.push(module_symbol(&file, &module, &module_id, &defs));
    out.symbols.extend(definition_symbols(&file, &defs, &ids));
    // A very large file is almost always generated (a parser table, a bundle):
    // its definitions are kept, its calls would flood the graph.
    let calls = call_tags(&tags, src, file.grammar.lang);
    let mut packages = go::PackageUses::default();
    if file.grammar.lang == lang::GO {
        let (imports, code) = go::imports(rel_path, &text, src);
        let names: Vec<&str> = imports.iter().map(|i| i.alias.as_str()).collect();
        if !large {
            packages = go::PackageUses::of(&text, code, &names);
        }
        out.imports = imports;
    } else if file.grammar.lang == lang::RUST {
        out.imports = rust_uses::sites(rel_path, file.tree.root_node(), file.of_nodes);
    } else {
        out.imports = crate::packages::imports(rel_path, file.grammar.lang, &text);
    }
    if !large {
        out.calls = call_sites(&file, &calls, &defs, &ids, &module_id);
        let bare = calls.iter().filter(|t| t.syntax == "call");
        out.facts = local_calls(&file, bare, &packages, &defs, &ids, &module_id);
    }
    if file.grammar.case_insensitive {
        same_case_as_definitions(&mut out);
    }
    let bases = tags.iter().filter(|t| !t.is_definition && t.syntax == "base");
    out.facts.extend(base_facts(&file, bases, &defs, &ids));
    if !large && file.grammar.lang == lang::RUST {
        out.facts.extend(rust_types(&file, &calls, &defs, &ids, &module_id));
    }
    if !large {
        crate::receivers::add(
            &mut out,
            rel_path,
            file.grammar.lang,
            file.grammar.language.into(),
            &read,
        );
        crate::jvm_types::add(
            &mut out,
            rel_path,
            file.grammar.lang,
            file.grammar.language.into(),
            &read,
        );
        let hidden = hidden::receivers(&file, &calls, &defs, &ids, &module_id, &out);
        out.facts.extend(hidden);
        crate::type_uses::add(
            &mut out,
            rel_path,
            file.grammar.lang,
            file.tree.root_node(),
            file.of_nodes,
        );
        crate::stacks::add(
            &mut out,
            rel_path,
            file.grammar.lang,
            file.grammar.language.into(),
            &read,
        );
    }
    crate::members::add(
        &mut out,
        rel_path,
        file.grammar.lang,
        file.tree.root_node(),
        file.of_nodes,
    );
    if file.grammar.lang == lang::RUST {
        crate::kept::add(
            &mut out,
            rel_path,
            lang::RUST,
            file.tree.root_node(),
            file.of_nodes,
            false,
        );
    }
    unique_ids(&mut out);
    Ok(out)
}

/// Every tag of a file, and the syntax tree of `read` ([`readable`]). A grammar that
/// needs `;` where a newline ends a statement reads the file with them written out; the
/// tags are then moved back to the offsets of `src`.
fn tags_for<'q>(query: &'q TagsQuery, grammar: &Grammar, src: &[u8], read: &[u8]) -> Result<(Vec<Tag<'q>>, Tree)> {
    let tree = query.parse(read)?;
    if !grammar.semicolons {
        let mut tags = query.tags(&tree, text_of_nodes(src, read));
        // What was put behind the file is no part of it.
        tags.retain(|t| t.name_range.end <= src.len());
        tags.iter_mut().for_each(|t| t.range.end = t.range.end.min(src.len()));
        return Ok((tags, tree));
    }
    let (parsed, inserted) = text::with_semicolons(src);
    let mut tags = query.tags(&query.parse(&parsed)?, &parsed);
    let back = |r: &Range<usize>| text::unshift(&inserted, r.start)..text::unshift(&inserted, r.end);
    for t in &mut tags {
        t.range = back(&t.range);
        t.name_range = back(&t.name_range);
    }
    Ok((tags, tree))
}

/// The symbols of a file's definitions. An impl block of a type the file
/// defines adds no symbol: its members are the type's. A marker is no symbol,
/// and a declaration the file also defines is that definition.
fn definition_symbols(file: &File, defs: &[Definition], ids: &[String]) -> Vec<SymbolRec> {
    let defined: HashSet<&str> = defs.iter().filter(|d| !d.declaration).map(|d| d.id.as_str()).collect();
    // The block can come first, and has the id that the type has.
    let of_itself = defs.iter().filter(|d| d.def != Def::Impl && !d.def.is_marker());
    let types: HashSet<&str> = of_itself.map(|d| d.id.as_str()).collect();
    defs.iter()
        .enumerate()
        .filter(|(k, d)| d.id == ids[*k] && !d.def.is_marker())
        .filter(|(_, d)| d.def != Def::Impl || !types.contains(d.id.as_str()))
        .filter(|(_, d)| !(d.declaration && defined.contains(d.id.as_str())))
        .map(|(k, d)| symbol(file, d, defs.get(k + 1)))
        .collect()
}

/// The reference tags that are calls. A macro lives in another namespace than
/// a function: `name!(...)` is a call only of a macro the file defines.
fn call_tags<'t, 'q>(tags: &'t [Tag<'q>], src: &[u8], lang: &str) -> Vec<&'t Tag<'q>> {
    let rust = lang == lang::RUST;
    let macros: HashSet<String> = tags
        .iter()
        .filter(|t| t.is_definition && t.syntax == "macro")
        .map(|t| text::name_text(src, &t.name_range))
        .collect();
    let of_own_macro = |t: &Tag| macros.contains(&text::name_text(src, &t.name_range));
    tags.iter()
        .filter(|t| {
            !t.is_definition
                && match t.syntax {
                    "call" | "new" | "cascade" if rust => match rust_use(src, t) {
                        RustUse::Call => true,
                        RustUse::Macro => of_own_macro(t),
                        RustUse::Neither => false,
                    },
                    "call" | "new" | "cascade" => true,
                    "macro" => of_own_macro(t),
                    _ => false,
                }
        })
        .collect()
}

/// What a name tagged as a Rust call is.
enum RustUse {
    Call,
    Macro,
    Neither,
}

/// The arguments of a Rust macro are a token tree, where the query sees a name
/// and a `(` but not the signs between and before them. A name after `fn`, `$` or
/// `#` is a function being defined (`quote! { fn f() {} }`), a macro variable or
/// an attribute; one before a `!` is a macro (`json!(1)`), and one before
/// anything else is an operand (`a != (b)`, `a, (b)`). Rust only: in Haskell
/// (`f $ x`), OCaml (`obj#m`) and R (`obj$m()`) those signs come before real calls.
fn rust_use(src: &[u8], t: &Tag) -> RustUse {
    let before = String::from_utf8_lossy(&src[t.name_range.start.saturating_sub(16)..t.name_range.start]);
    let before = before.trim_end();
    let declared = before.ends_with('$')
        || before.ends_with('#')
        || before.ends_with(" fn")
        || before.ends_with("\tfn")
        || before == "fn"
        || before.ends_with("{fn");
    let after = src[t.name_range.end.min(src.len())..].trim_ascii_start();
    match after {
        _ if declared => RustUse::Neither,
        [b'!', b'=', ..] => RustUse::Neither,
        [b'!', ..] => RustUse::Macro,
        // `f(x)`, `f::<T>(x)`, and a comment in between.
        [b'(' | b':' | b'/', ..] => RustUse::Call,
        _ => RustUse::Neither,
    }
}

/// True when a `.m` file is Objective-C, not MATLAB.
pub(crate) fn is_objc_source(src: &[u8]) -> bool {
    text::looks_like_objc(src) || !text::looks_like_matlab(src)
}

/// Files larger than this keep their definitions but not their calls.
pub(crate) const CALLS_UP_TO_BYTES: usize = 2 * 1024 * 1024;

/// The language whose grammar reads a file: a `.h` header written in C++
/// (most C++ projects name their headers `.h`) is read as C++.
fn grammar_lang<'l>(path: &str, src: &[u8], lang: &'l str) -> &'l str {
    if lang == lang::C && path.ends_with(".h") {
        // Objective-C first: an Objective-C++ header can hold C++ as well.
        if text::looks_like_objc(src) {
            return lang::OBJC;
        }
        if text::looks_like_cpp(src) {
            return lang::CPP;
        }
    }
    lang
}

fn module_symbol(file: &File, module: &str, id: &str, defs: &[Definition]) -> SymbolRec {
    let starts: Vec<i64> = defs.iter().map(|d| file.lines.line(d.range.start)).collect();
    SymbolRec {
        id: id.to_string(),
        name: module.rsplit('.').next().unwrap_or(module).to_string(),
        qualified_name: module.to_string(),
        kind: kind::MODULE.into(),
        signature: String::new(),
        doc: text::module_doc(&file.text.text, file.grammar.comment, &starts),
        prose: String::new(),
        body: String::new(),
        file_path: file.path.to_string(),
        service: file.service.to_string(),
        start_line: 1,
        end_line: file.lines.count(file.src).max(1),
        is_test: file.is_test,
    }
}

/// The symbol of a definition. `next` is the definition after it: when that is
/// written inside it, the header stops before the line it starts on.
fn symbol(file: &File, d: &Definition, next: Option<&Definition>) -> SymbolRec {
    let start_line = file.lines.line(d.range.start);
    let doc = match d.docs.as_deref() {
        Some(docs) => text::doc_of(docs.lines()),
        None => file
            .text
            .leading_doc((start_line - 1) as usize, file.grammar.comment, &d.name),
    };
    let header_end = next
        .filter(|n| !n.def.is_marker() && n.range.start < d.range.end)
        .filter(|n| file.lines.line(n.range.start) > file.lines.line(d.name_start))
        .map_or(d.range.end, |n| file.lines.start_of(n.range.start));
    SymbolRec {
        id: d.id.clone(),
        name: d.name.clone(),
        qualified_name: d.qualified_name.clone(),
        kind: d.kind.into(),
        signature: text::signature(file.src, &file.lines, d.range.start, d.name_start, header_end),
        doc: doc.line,
        prose: doc.prose,
        body: cap_body(&file.src[d.range.clone()]),
        file_path: file.path.to_string(),
        service: file.service.to_string(),
        start_line,
        end_line: file.lines.line(d.range.end.saturating_sub(1).max(d.range.start)),
        is_test: d.is_test,
    }
}

/// One call site per call tag, made by the innermost definition around it
/// (the module for top-level code). A call in a typespec is none.
fn call_sites(file: &File, calls: &[&Tag], defs: &[Definition], ids: &[String], module_id: &str) -> Vec<CallSite> {
    let owners = innermost(defs, calls.iter().map(|t| t.name_range.start));
    calls
        .iter()
        .zip(owners)
        .filter(|(_, owner)| !owner.is_some_and(|o| defs[o].def == Def::Skip))
        .filter_map(|(t, owner)| {
            let caller_id = owner.map_or(module_id, |o| ids[o].as_str());
            call_site(file, t, owner.map(|o| &defs[o]), caller_id)
        })
        .collect()
}

/// The call site of one call tag made by `owner`, when it is a call.
fn call_site(file: &File, t: &Tag, owner: Option<&Definition>, caller_id: &str) -> Option<CallSite> {
    let mut name = text::name_text(file.src, &t.name_range);
    if !text::is_name(&name) || file.grammar.not_calls.contains(&name.as_str()) {
        return None;
    }
    let self_var = owner.and_then(|o| o.self_var.as_deref());
    let mut receiver = match t.syntax {
        // `new ns::Cart(3)` constructs a `Cart`, as `new Cart(3)` does.
        "new" => String::new(),
        // A cascade (`sb..write(a)`) calls on what it starts with.
        "cascade" => text::cascade_target(file.src, t.range.start, t.name_range.start, self_var),
        _ => text::receiver_before(&file.chained, t.name_range.start, file.grammar.calls, self_var),
    };
    // One token that holds its package (Perl's `Shop::Money::fmt`).
    if file.grammar.lang == lang::PERL {
        if let Some((package, last)) = name.clone().rsplit_once("::") {
            receiver = package.to_string();
            name = last.to_string();
        }
    }
    // `store::open()` calls a function of a module, whatever a variable `store` holds.
    if file.grammar.lang == lang::RUST {
        if let Some(path) = text::module_before(file.src, t.name_range.start) {
            receiver = path.to_string();
        }
    }
    // Elixir's `user.email` on a variable, without parentheses, reads a field.
    if file.grammar.field_reads && text::reads_field(file.src, &receiver, t.name_range.end) {
        return None;
    }
    // A bare call in a lambda may be made on the lambda's receiver, whose type
    // is not known (`sb.apply { append(x) }` appends to `sb`). It is written as
    // Kotlin writes that receiver: `this@apply`.
    if let Some(lambda) = owner.filter(|o| o.def == Def::Lambda && receiver.is_empty()) {
        let label = text::lambda_label(file.src, lambda.range.start);
        // In a class `Row`, `this@Row` is the row itself and not what `Row { cell() }` gives.
        let is_around = lambda.qualified_name.split('.').any(|name| name == label);
        let is_taken = is_around && label.starts_with(char::is_uppercase);
        receiver = format!("this@{}", if is_taken { "lambda" } else { &label });
    }
    let line = file.lines.line(t.name_range.start);
    let col = t.column.to_string();
    Some(CallSite {
        id: stable_id(&["call", file.path, caller_id, &name, &line.to_string(), &col]),
        caller_id: caller_id.to_string(),
        file_path: file.path.to_string(),
        name,
        receiver,
        line,
    })
}

/// A `bound` fact for each bare call of a local value (a closure, a parameter).
/// One too where a variable has the name of one of the `packages` of a Go file. The
/// tags do not say it, so the file is walked a second time, but only when a called
/// name is also written somewhere as no call.
fn local_calls<'t, 'q: 't>(
    file: &File,
    calls: impl Iterator<Item = &'t &'t Tag<'q>>,
    packages: &go::PackageUses,
    defs: &[Definition],
    ids: &[String],
    module_id: &str,
) -> Vec<FactSite> {
    let lang = file.grammar.lang;
    let Some(src) = std::str::from_utf8(file.src).ok().filter(|_| blocks::reads(lang)) else {
        return Vec::new();
    };
    let bare = calls
        .map(|t| &t.name_range)
        .filter(|r| !is_member(lang, &file.chained[..r.start]))
        .filter_map(|r| Some((r.start, src.get(r.clone())?)));
    let calls = blocks::Calls {
        at: bare.chain(packages.at.iter().copied()).collect(),
        defined: defs.iter().map(|d| d.name_start).collect(),
    };
    if !calls.may_be_local(src, packages.code) {
        return Vec::new();
    }
    let mut local: Vec<(usize, &str)> = blocks::local_calls(lang, file.tree.root_node(), file.of_nodes, &calls)
        .into_iter()
        .collect();
    local.sort_by_key(|(at, _)| *at);
    let owners = innermost(defs, local.iter().map(|(at, _)| *at));
    local
        .iter()
        .zip(owners)
        .map(|((at, detail), owner)| {
            let owner = owner.map_or(module_id, |o| ids[o].as_str());
            let line = file.lines.line(*at);
            fact_site(file.path, owner, fact::BOUND, calls.at[at], detail, (line, line), true)
        })
        .collect()
}

/// Whether the text `before` a called name makes it a member of something: `sink.load`,
/// `util::load`, and `sink:load` in Lua. One colon is the end of a key, of a case or of a
/// label in the other languages (`Arm { with: load(1) }`), and two points make a range
/// (`0..load(3)`), join two texts or copy the rest of a value.
fn is_member(lang: &str, before: &[u8]) -> bool {
    let mut before = before;
    while let [rest @ .., b' ' | b'\t'] = before {
        before = rest;
    }
    let is_path = before.ends_with(b"::");
    let is_behind_sign = match lang {
        // `->` is the start of a lambda's body in Kotlin.
        lang::C | lang::CPP | lang::CUDA | lang::OBJC => is_path || before.ends_with(b"->"),
        // `::again::` is a label.
        lang::LUA | lang::LUAU => before.ends_with(b":") && !is_path,
        // `1 :: load(1)` is a list with one more in front.
        lang::SCALA => false,
        _ => is_path,
    };
    is_behind_sign || (before.ends_with(b".") && !before.ends_with(b".."))
}

/// What a Rust file says of the types of variables, fields and results, of the types that
/// its declarations name, and of what a `use` in a function brings in for the calls there.
fn rust_types(file: &File, calls: &[&Tag], defs: &[Definition], ids: &[String], module_id: &str) -> Vec<FactSite> {
    let called: HashSet<usize> = calls.iter().map(|t| t.name_range.start).collect();
    let read = rust::read(file.of_nodes, file.tree.root_node(), &called);
    let asked = read.receivers.iter().map(|r| r.call);
    let at: Vec<usize> = asked.chain(read.brought.iter().map(|b| b.call)).collect();
    let owners = innermost(defs, at.iter().copied());
    let owners: HashMap<usize, Option<usize>> = at.into_iter().zip(owners).collect();
    let owner = |call: usize| {
        let owner = owners.get(&call).copied().flatten();
        let id = owner.map_or(module_id, |o| ids[o].as_str());
        (id.to_string(), file.lines.line(call))
    };
    let asks = rust::asks(&read.types, read.receivers, owner);
    let defined = defs.iter().zip(ids).map(|(d, id)| (d.name_start, id.clone())).collect();
    let mut facts = read.types.facts(file.path, &asks, &defined);
    facts.extend(read.brought.iter().map(|brought| {
        let (owner, line) = owner(brought.call);
        let says = fact_site(
            file.path,
            &owner,
            fact::BOUND,
            brought.name,
            bound::IMPORT,
            (line, line),
            true,
        );
        fact_about(&brought.path, says)
    }));
    facts.extend(type_uses::facts(
        file.path,
        read.named.iter().filter_map(|named| {
            Some(TypeUse {
                owner: defined.get(&named.owner)?,
                name: &named.path,
                line: named.line,
            })
        }),
    ));
    facts
}

/// PowerShell command names are case-insensitive: a call written `get-tax`
/// runs `Get-Tax`, so it takes the name the file defines it with.
fn same_case_as_definitions(out: &mut ParsedFile) {
    let names: HashMap<String, String> = out
        .symbols
        .iter()
        .map(|s| (s.name.to_lowercase(), s.name.clone()))
        .collect();
    for c in &mut out.calls {
        if let Some(name) = names.get(&c.name.to_lowercase()) {
            c.name = name.clone();
        }
    }
}

/// An `inherits` fact per base a type names (`class Child : public Base`),
/// owned by the innermost definition around the base.
fn base_facts<'t, 'q: 't>(
    file: &File,
    bases: impl Iterator<Item = &'t Tag<'q>>,
    defs: &[Definition],
    ids: &[String],
) -> Vec<FactSite> {
    let bases: Vec<&Tag> = bases.collect();
    let owners = innermost(defs, bases.iter().map(|t| t.name_range.start));
    bases
        .iter()
        .zip(owners)
        .filter_map(|(t, owner)| {
            let owner = owner.filter(|&o| defs[o].def.is_type())?;
            let line = file.lines.line(t.name_range.start);
            let name = text::name_text(file.src, &t.name_range);
            Some(fact_site(
                file.path,
                &ids[owner],
                fact::INHERITS,
                &name,
                "",
                (line, line),
                true,
            ))
        })
        .collect()
}

/// The path without its extension, `/` replaced by `.`.
fn module_name(path: &str) -> String {
    let stem = match path.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem,
        _ => path,
    };
    stem.replace('/', ".")
}

fn definition(t: &Tag, file: &File) -> Option<Definition> {
    let (src, lines, g) = (file.src, &file.lines, file.grammar);
    let def = Def::of(t.syntax)?;
    let mut name_start = t.name_range.start;
    // A name written as a string (a Spock feature, `def "adds the items"()`).
    let mut name = text::name_text(src, &t.name_range).trim_matches('"').to_string();
    if g.lang == lang::GROOVY && name == "def" {
        (name_start, name) = text::string_name(src, t.name_range.end, t.range.end)?;
    }
    if g.lang == lang::POWERSHELL {
        // `function script:Write-Log` defines `Write-Log` in the script scope.
        if let Some((scope, rest)) = name.split_once(':') {
            name_start += scope.len() + 1;
            name = rest.to_string();
        }
    }
    if !def.is_marker() && !text::is_name(&name) {
        return None;
    }
    let floor = lines.start_of(t.name_range.start).max(t.range.start);
    let mut owner = text::qualifier_before(src, floor, t.name_range.start);
    let mut self_var = None;
    if owner.len() == 1 && (g.qualifier == Qualifier::SelfVariable || text::is_self_word(&owner[0])) {
        self_var = owner.pop();
    }
    if def == Def::Callable && g.lang == lang::GO {
        let header = String::from_utf8_lossy(&src[t.range.start..name_start]);
        if let Some((var, ty)) = text::go_receiver(&header) {
            owner = vec![ty];
            self_var = var;
        }
    }
    let end = if t.syntax == "file_namespace" {
        src.len()
    } else {
        text::trim_trailing_comments(src, lines, name_start, t.range.end, g.comment)
    };
    let start_line = (lines.line(t.range.start) - 1) as usize;
    let test = t.syntax == "test" || (g.lang == lang::RUST && text::has_test_attribute(&file.text.text, start_line));
    Some(Definition {
        def,
        name,
        owner,
        range: t.range.start..end.max(t.name_range.end),
        name_start,
        docs: t.docs.clone(),
        self_var,
        test,
        declaration: t.syntax == "declaration",
        qualified_name: String::new(),
        kind: "",
        id: String::new(),
        is_test: false,
        parent: None,
    })
}

/// A function written as several clauses or equations (Elixir `def f(0)` and
/// `def f(n)`, Haskell `f 0 = 1` and `f n = ...`) is one function: clauses of
/// one name that follow each other become one definition over all of them.
fn merge_clauses(defs: &mut Vec<Definition>) {
    let mut merged: Vec<Definition> = Vec::with_capacity(defs.len());
    for d in defs.drain(..) {
        if let Some(last) = merged.last_mut() {
            let follows = last.def == Def::Callable && d.def == Def::Callable && d.range.start >= last.range.end;
            if follows && last.name == d.name && last.owner == d.owner {
                last.range.end = last.range.end.max(d.range.end);
                continue;
            }
        }
        merged.push(d);
    }
    *defs = merged;
}

/// Qualified names, kinds, ids and test marks from how definitions nest.
/// `defs` is sorted by start, outer before inner. A type alias is no scope: a
/// struct written inside a C `typedef` keeps its own name. A marker (a lambda,
/// an anonymous class) is a scope but adds no name, and stands for the
/// definition around it.
fn name_definitions(defs: &mut [Definition], file: &File, module: &str, module_id: &str) {
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..defs.len() {
        while let Some(&top) = stack.last() {
            let (outer, inner) = (&defs[top].range, &defs[i].range);
            if outer.start <= inner.start && inner.end <= outer.end && outer != inner {
                break;
            }
            stack.pop();
        }
        let parent = stack.last().copied();
        let (mut qualified_name, parent_id, parent_test) = match parent {
            Some(p) => (defs[p].qualified_name.clone(), defs[p].id.clone(), defs[p].is_test),
            None => (module.to_string(), module_id.to_string(), file.is_test),
        };
        let in_class = parent.is_some_and(|p| defs[p].def.holds_methods());
        // `Cart.empty()` in class Cart (a Dart named constructor) names its own class.
        if parent.is_some_and(|p| defs[i].owner.len() == 1 && defs[i].owner[0] == defs[p].name) {
            defs[i].owner.clear();
        }
        let d = &mut defs[i];
        d.parent = parent;
        if !d.def.is_marker() {
            for part in d.owner.iter().chain([&d.name]) {
                qualified_name.push('.');
                qualified_name.push_str(part);
            }
        }
        d.kind = match d.def {
            Def::Callable if in_class || !d.owner.is_empty() => kind::METHOD,
            Def::Callable => kind::FUNCTION,
            Def::Class | Def::Impl => kind::CLASS,
            Def::Interface => kind::INTERFACE,
            Def::Module => kind::MODULE,
            Def::Type => kind::TYPE,
            Def::Enum => kind::ENUM,
            Def::Anonymous | Def::Lambda | Def::Skip => "",
        };
        d.is_test = parent_test
            || d.test
            || text::is_test_name(
                file.grammar.lang,
                &d.name,
                d.def != Def::Callable && d.def != Def::Module,
            );
        d.id = if d.def.is_marker() {
            parent_id
        } else {
            symbol_id(file.path, &qualified_name, d.kind)
        };
        d.qualified_name = qualified_name;
        if d.def != Def::Type {
            stack.push(i);
        }
    }
}

/// The symbol id each definition stands for. An impl block of a type the file
/// also defines stands for that definition, a marker for the definition it is
/// written in; every other definition is its own.
fn symbol_ids(defs: &[Definition]) -> Vec<String> {
    let mut named: HashMap<&str, &str> = HashMap::new();
    for d in defs.iter().filter(|d| d.def != Def::Impl && !d.def.is_marker()) {
        named.entry(d.qualified_name.as_str()).or_insert(d.id.as_str());
    }
    let mut ids: Vec<String> = Vec::with_capacity(defs.len());
    for d in defs {
        let id = match (d.def, d.parent) {
            (Def::Impl, _) => named
                .get(d.qualified_name.as_str())
                .map_or(d.id.clone(), |id| id.to_string()),
            (Def::Anonymous | Def::Lambda | Def::Skip, Some(p)) => ids[p].clone(),
            _ => d.id.clone(),
        };
        ids.push(id);
    }
    ids
}

/// For each byte position (in any order), the innermost definition whose range
/// holds it. `defs` is sorted by start, outer before inner.
fn innermost(defs: &[Definition], positions: impl Iterator<Item = usize>) -> Vec<Option<usize>> {
    let positions: Vec<usize> = positions.collect();
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by_key(|&k| positions[k]);
    let mut out = vec![None; positions.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut next = 0;
    for k in order {
        let at = positions[k];
        while next < defs.len() && defs[next].range.start <= at {
            while stack
                .last()
                .is_some_and(|&top| defs[top].range.end <= defs[next].range.start)
            {
                stack.pop();
            }
            stack.push(next);
            next += 1;
        }
        while stack.last().is_some_and(|&top| defs[top].range.end <= at) {
            stack.pop();
        }
        out[k] = stack.last().copied().filter(|&top| defs[top].range.contains(&at));
    }
    out
}

#[cfg(test)]
mod tests;
