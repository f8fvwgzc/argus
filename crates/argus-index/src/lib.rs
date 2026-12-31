//! Repository scanner, content hashing, git change detection and Tree-sitter
//! extraction of symbols, call sites, import sites and fact sites.
//!
//! Python, TypeScript and JavaScript have extractors of their own. Every other
//! language goes through [`parse_generic`]: a grammar and a tags query per language.
//!
//! This crate only reads source files. It never resolves anything: what it
//! returns is what is written in one file, and `argus-resolve` turns that into edges.

mod bulky;
mod cargo;
mod checkout;
mod cypher;
mod ddl;
mod definitions;
mod document;
pub mod facts;
mod generic;
pub mod git;
mod go;
mod go_head;
mod graph_calls;
mod jvm_types;
mod kept;
mod markup;
mod members;
mod names;
mod packages;
mod prisma;
mod prose;
mod python;
mod receivers;
pub mod role;
mod run;
mod sites;
mod stacks;
mod type_uses;
mod typescript;
mod walk;
mod withheld;
mod within;
pub mod wording;

pub use bulky::{bulky_dirs, bulky_dirs_with, BulkyDir, BulkyLimits, BULKY_NAMES};
pub use checkout::{is_checkout, is_in_other_checkout, is_submodule, main_checkout};
pub use cypher::{cypher_schema, cypher_uses, is_cypher};
pub use document::is_document;
pub use generic::parse_generic;
pub use python::parse_python;
pub use typescript::parse_typescript;
pub use withheld::{withhold, withhold_source, ABOUT_NOT_SHOWN, NOT_SHOWN};

use anyhow::{anyhow, Context, Result};
use argus_core::inside::read_inside;
use argus_core::secrets::leads_to_secret;
use argus_core::{content_hash, lang, ParsedFile};
use rayon::prelude::*;
use role::Role;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Counts the changes of what this crate takes out of a file. Raise it with every
/// one: an unchanged file is not read again, so a graph stored by an older Argus
/// keeps its old calls and facts until somebody sees that this number is another.
pub const RULES: u32 = 25;

/// A source file found by [`scan`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedFile {
    /// Path relative to the scanned root, with forward slashes.
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub service: String,
    /// One of `argus_core::lang`.
    pub lang: &'static str,
}

/// What [`scan_telling`] finds.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub files: Vec<ScannedFile>,
    /// The folders that could not be opened, as paths below the root that end with
    /// `/`, each with the reason. What is in them is not among the files.
    pub closed: Vec<(String, String)>,
    /// What the scan went by and git does not report when it changes: a link, whose file git
    /// may not know, each `.ignore`, and a `go.mod` or `go.work` that a `.gitignore` names.
    /// Those that count for all files are given when they are not there too.
    pub unreported: Vec<PathBuf>,
}

/// Language of a file, decided by its extension, or by its name for `go.mod` and
/// `go.work`, in any case: `go` takes `Go.mod` for one where the disk ignores case.
/// `None` means the file is not indexed.
pub fn lang_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.eq_ignore_ascii_case("go.mod") {
        return Some(document::GO_MOD);
    }
    if name.eq_ignore_ascii_case("go.work") {
        return Some(document::GO_WORK);
    }
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    match ext {
        "py" => Some(lang::PYTHON),
        "ts" | "tsx" | "mts" | "cts" => Some(lang::TYPESCRIPT),
        "js" | "jsx" | "mjs" | "cjs" => Some(lang::JAVASCRIPT),
        "vue" => Some(lang::VUE),
        "svelte" => Some(lang::SVELTE),
        "astro" => Some(lang::ASTRO),
        other => generic::lang_of_extension(other).or_else(|| document::lang_of_extension(other)),
    }
}

/// Directories that hold dependencies or build output, never source to index.
const SKIP_DIRS: &[&str] = &["node_modules", "dist", "build", ".venv", "venv", "__pycache__"];

/// Folders that hold nothing but code for the tests.
const TEST_DIRS: [&str; 4] = ["tests", "__tests__", "__mocks__", "__fixtures__"];

/// Whether one of these folders, from the top of the project down, is there for the
/// tests. `test` and `e2e` are words of a product as well, an exam and a way to encrypt,
/// or the address of a page (`app/test/page.tsx`): they do not count in the folders where
/// the source of a product is. A folder `fixtures` does not say it: it can hold the
/// matches of a league.
fn is_of_tests<'p>(folders: impl IntoIterator<Item = &'p str>) -> bool {
    let mut in_product = false;
    for folder in folders {
        match folder {
            _ if TEST_DIRS.contains(&folder) => return true,
            "test" | "e2e" if !in_product => return true,
            "src" | "lib" | "app" | "pages" | "routes" => in_product = true,
            _ => {}
        }
    }
    false
}

/// Generated files that share an extension with real source.
fn is_generated(file_name: &str) -> bool {
    file_name.ends_with(".d.ts")
        || file_name.ends_with(".min.js")
        || document::is_generated(file_name.rsplit('/').next().unwrap_or(file_name))
}

/// Directories where the other languages keep dependencies and build output
/// (Go and PHP `vendor`, Rust `target`, Elixir `deps` and `_build`, ...). They
/// are skipped only for files of those languages, so what Python, TypeScript
/// and JavaScript index stays the same.
const DEPENDENCY_DIRS: &[&str] = &[
    "vendor",
    "target",
    "_build",
    "deps",
    "Pods",
    ".build",
    ".gradle",
    ".dart_tool",
    ".stack-work",
    "dist-newstyle",
    "elm-stuff",
    "zig-cache",
    ".zig-cache",
    "zig-out",
    "_opam",
];

/// Generated source of the other languages: protobuf, Dart builders, designers.
const GENERATED_SUFFIXES: &[&str] = &[".pb.go", ".pb.cc", ".pb.h", ".g.dart", ".freezed.dart", ".Designer.cs"];

/// Largest file of the other languages that is read at all. Files over 2 MiB
/// are read for their definitions only (see `generic::CALLS_UP_TO_BYTES`):
/// they are almost always generated, and their calls would flood the graph.
const MAX_GENERIC_BYTES: u64 = 16 * 1024 * 1024;

/// True for a file of a language read through a tags query that is a
/// dependency, generated, or too big to be written by hand.
fn is_dependency_or_generated(rel: &str, lang: &str, bytes: u64) -> bool {
    if lang == lang::PYTHON || lang::is_script(lang) {
        return false;
    }
    let mut dirs = rel.split('/');
    dirs.next_back();
    bytes > MAX_GENERIC_BYTES
        || dirs.any(|d| DEPENDENCY_DIRS.contains(&d))
        || GENERATED_SUFFIXES.iter().any(|s| rel.ends_with(s))
}

/// Walk `root`, honouring .gitignore, and return the source files of every
/// supported language, sorted by path. A file that git tracks is one of them
/// whatever a .gitignore says.
///
/// `service_depth` 0 treats the whole root as one service; 1 uses the first
/// path component (a directory of sibling service repos).
///
/// When the root is a checkout, a worktree or a clone inside of it is left out:
/// it has files of another branch, and a graph of its own. A submodule is a part
/// of the root, and a root that only holds repositories is all of them.
///
/// The service of the root is called as the main checkout is: a worktree holds
/// the same service in a folder of any name.
///
/// A page that is a link to another page of the root is not given: many projects
/// have a `CLAUDE.md` that is their `AGENTS.md`, and its text is there already. Of
/// several links to a page that is not there itself, the first one is.
/// A link to code is given: the same file is another module in another folder. One to a file
/// that is likely to hold passwords or keys is not.
pub fn scan(root: &Path, service_depth: usize) -> Result<Vec<ScannedFile>> {
    Ok(scan_telling(root, service_depth)?.files)
}

/// [`scan`] that tells which folders it could not look into.
pub fn scan_telling(root: &Path, service_depth: usize) -> Result<Scan> {
    let root = root.canonicalize().context("root path")?;
    let root_name = main_checkout(&root)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let below_root = |path: &Path| path.strip_prefix(&root).map(|p| p.to_string_lossy().replace('\\', "/"));
    let mut out = Vec::new();
    let mut linked = Vec::new();
    let walked = walk::walk(&root)?;
    for walk::Found { path, bytes, is_link } in walked.files {
        let rel = below_root(&path)?;
        let Some(lang) = lang_of(&rel) else { continue };
        if is_generated(&rel) || is_dependency_or_generated(&rel, lang, bytes) {
            continue;
        }
        // Its text would be read as what the name of the link says, and be shown.
        if is_link && leads_to_secret(&root, &path) {
            continue;
        }
        let service = match (service_depth, rel.split_once('/')) {
            (1, Some((first, _))) => first.to_string(),
            _ => root_name.clone(),
        };
        let files = match is_link && document::is_page(lang) {
            true => &mut linked,
            false => &mut out,
        };
        files.push(ScannedFile {
            rel_path: rel,
            abs_path: path,
            service,
            lang,
        });
    }
    if !linked.is_empty() {
        linked.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let mut known: HashSet<PathBuf> = out.iter().map(|f| f.abs_path.clone()).collect();
        linked.retain(|f| f.abs_path.canonicalize().map_or(true, |to| known.insert(to)));
        out.extend(linked);
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let mut closed = Vec::new();
    for (path, why) in walked.closed {
        closed.push((below_root(&path)? + "/", why));
    }
    Ok(Scan {
        files: out,
        closed,
        unreported: walked.unreported.into_iter().collect(),
    })
}

/// True for a file that [`scan`] would not give for `root` whatever is in it:
/// one in another checkout inside of it, one in a hidden or skipped folder, and
/// one that an `.ignore` from the root down to it leaves out, or a `.gitignore`
/// when git does not track the file. For a file that is not in the graph yet, as
/// one that was just written.
pub fn is_left_out(root: &Path, rel_path: &str) -> bool {
    let parts: Vec<&str> = rel_path.split('/').collect();
    let (file, folders) = parts.split_last().unwrap_or((&"", &[]));
    if file.starts_with('.') || folders.iter().any(|f| f.starts_with('.') || SKIP_DIRS.contains(f)) {
        return true;
    }
    if is_in_other_checkout(root, &root.join(rel_path)) {
        return true;
    }
    // `go` reads its files whatever a `.gitignore` says.
    if file.eq_ignore_ascii_case("go.mod") || file.eq_ignore_ascii_case("go.work") {
        return false;
    }
    let named_in = |list: &str| {
        (0..=folders.len()).any(|depth| {
            let rules = root.join(folders[..depth].join("/")).join(list);
            rules.is_file() && {
                let (ignored, _) = ignore::gitignore::Gitignore::new(&rules);
                ignored
                    .matched_path_or_any_parents(root.join(rel_path), false)
                    .is_ignore()
            }
        })
    };
    named_in(".ignore") || (named_in(".gitignore") && !git::tracks(&root.join(rel_path)))
}

impl ScannedFile {
    /// The bytes of the file and their hash. A link that leads out of the folder and has taken
    /// the place of the file since the scan is not followed.
    pub fn read(&self) -> Result<(Vec<u8>, String)> {
        let depth = Path::new(&self.rel_path).components().count();
        let root = self.abs_path.ancestors().nth(depth).unwrap_or(&self.abs_path);
        let bytes = read_inside(root, &self.abs_path)?;
        let h = content_hash(&bytes);
        Ok((bytes, h))
    }
}

pub fn hash_file(path: &Path) -> Result<(Vec<u8>, String)> {
    let bytes = std::fs::read(path)?;
    let h = content_hash(&bytes);
    Ok((bytes, h))
}

/// Parse one file with the extractor for its language. `Ok(None)` means the
/// language is not supported.
pub fn parse_file(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<Option<ParsedFile>> {
    parse_file_within(within::LIMIT, rel_path, service, src, hash)
}

fn parse_file_within(
    limit: Duration,
    rel_path: &str,
    service: &str,
    src: &[u8],
    hash: &str,
) -> Result<Option<ParsedFile>> {
    let role = role::of(rel_path, src);
    let read = |src: &[u8]| parse_text(rel_path, service, src, hash, role);
    let found = match role {
        Role::Minified => None,
        _ => within::of_a_file(limit, || read(src)),
    };
    // Of code without line breaks only the file itself is kept: its names are single
    // letters. So it is with a file that cannot be parsed in this time. Both count as
    // read, and are not looked at again on every run.
    found.unwrap_or_else(|| read(b""))
}

/// [`parse_file`] for this much of the file's text.
fn parse_text(rel_path: &str, service: &str, src: &[u8], hash: &str, role: Role) -> Result<Option<ParsedFile>> {
    let (Some(lang), Some(comment)) = (lang_of(rel_path), comment_token(rel_path)) else {
        return Ok(None);
    };
    // No key that is written in code goes into the graph. Of a document more is left out, there.
    let code = match document::is_document(lang) {
        true => Cow::Borrowed(src),
        false => withhold_source(rel_path, src),
    };
    let mut parsed = match lang {
        lang::PYTHON => parse_python(rel_path, service, &code, hash)?,
        lang::TYPESCRIPT | lang::JAVASCRIPT => parse_typescript(rel_path, service, &code, hash)?,
        lang if lang::is_component(lang) => typescript::parse_component(rel_path, service, &code, hash)?,
        // `.cql` is Cypher or Cassandra's language; Cassandra's is not read.
        document::CYPHER if document::is_other_than_cypher(rel_path, src) => return Ok(None),
        doc if document::is_document(doc) => document::parse_document(rel_path, service, src, hash, doc)?,
        // `.m` is Objective-C or MATLAB; MATLAB read as Objective-C is garbage.
        lang::OBJC if rel_path.ends_with(".m") && !generic::is_objc_source(src) => return Ok(None),
        other => parse_generic(rel_path, service, &code, hash, other)?,
    };
    let other = match lang::is_component(lang) {
        true => Some(MARKUP_COMMENT),
        false => generic::alt_comment_token(lang),
    };
    let tokens: Vec<&str> = [Some(comment), other].into_iter().flatten().collect();
    add_rationale(&mut parsed, rel_path, src, &tokens);
    if let Some(module) = parsed.symbols.first().filter(|_| role != role::of_path(rel_path)) {
        let said = facts::fact_site(
            rel_path,
            &module.id,
            argus_core::fact::ROLE,
            role.as_str(),
            "",
            (1, 1),
            true,
        );
        parsed.facts.push(said);
    }
    Ok(Some(parsed))
}

/// The line comment token of a file's language (`#`, `//`, `--`, `%`, `(*`),
/// decided by its extension. `None` means the file is not indexed.
pub fn comment_token(path: &str) -> Option<&'static str> {
    match lang_of(path)? {
        lang::PYTHON => Some("#"),
        lang if lang::is_script(lang) => Some("//"),
        other => generic::comment_token(other).or_else(|| document::comment_token(other)),
    }
}

/// Most lines [`leading_start`] goes up.
pub const MAX_LEADING_LINES: usize = 40;

/// The first line (0-based) of the doc comments, attributes and annotations
/// written right above a definition that starts on line `start` (0-based) of
/// `lines`, the text of the file at `path`: `start` itself when there are
/// none. A blank line, a line of code or a line indented deeper than the
/// definition (the end of the block before it) ends them; an attribute over
/// several lines (`#[derive(` ... `)]`) counts whole. At most
/// [`MAX_LEADING_LINES`]. A document (Markdown, YAML, ...) has none: the
/// lines above a section are the end of the section before it.
pub fn leading_start(path: &str, lines: &[&str], start: usize) -> usize {
    let start = start.min(lines.len());
    let Some(lang) = lang_of(path) else {
        return start;
    };
    let Some(comment) = comment_token(path) else {
        return start;
    };
    if document::is_document(lang) {
        return start;
    }
    let alt = generic::alt_comment_token(lang);
    // Where `#` starts a comment, `#[` is a comment too, and block comments,
    // `*` lines and the like are code.
    let hash_comments = comment == "#";
    let openers: &[&str] = if hash_comments {
        &["@"]
    } else {
        &["/*", "(*", "{-", "-}", "#[", "@", "-spec"]
    };
    let indent = |line: &str| line.len() - line.trim_start().len();
    let def_indent = lines.get(start).map_or(usize::MAX, |l| indent(l));
    let leading = |line: &str| {
        let t = line.trim();
        // ` * text` and ` */` continue a block comment one column in.
        if !hash_comments && t.starts_with('*') {
            return true;
        }
        indent(line) <= def_indent
            && (t.starts_with(comment)
                || alt.is_some_and(|a| t.starts_with(a))
                || openers.iter().any(|o| t.starts_with(o)))
    };
    let floor = start.saturating_sub(MAX_LEADING_LINES);
    let mut first = start;
    while first > floor {
        let line = lines[first - 1];
        let t = line.trim();
        if t.is_empty() {
            break;
        }
        if leading(line) {
            first -= 1;
            continue;
        }
        // The last line of an attribute over several lines.
        let opener = (!hash_comments && t.ends_with(']') && indent(line) <= def_indent).then(|| {
            (floor..first - 1)
                .rev()
                .take_while(|&k| {
                    let t = lines[k].trim();
                    !t.is_empty() && !t.ends_with([';', '{', '}'])
                })
                .find(|&k| lines[k].trim_start().starts_with("#[") && indent(lines[k]) <= def_indent)
        });
        match opener.flatten() {
            Some(k) => first = k,
            None => break,
        }
    }
    first
}

/// Comment prefixes that say why code is the way it is. Such a comment is
/// worth more to a reader than the lines around it, so it is kept with the symbol.
const RATIONALE_MARKERS: [&str; 7] = ["NOTE:", "WHY:", "HACK:", "IMPORTANT:", "RATIONALE:", "TODO:", "FIXME:"];

/// What starts a comment in the markup of a component.
const MARKUP_COMMENT: &str = "<!--";

/// Attach every rationale comment to the innermost symbol that contains its
/// line, as a `rationale` fact. Works on source lines, so it is the same for
/// every language: a comment token (one of `comments`), optional spaces, then a marker.
fn add_rationale(parsed: &mut ParsedFile, rel_path: &str, src: &[u8], comments: &[&str]) {
    let text = String::from_utf8_lossy(src);
    let has_markup = lang_of(rel_path).is_some_and(lang::is_component);
    let without_end = |note: String| match note.strip_suffix("-->") {
        Some(note) if has_markup => note.trim_end().to_string(),
        _ => note,
    };
    let note_of = |line: &str| comments.iter().find_map(|c| rationale_in(line, c)).map(without_end);
    let with_note = text.lines().enumerate().filter(|(_, line)| note_of(line).is_some());
    let with_note: Vec<usize> = with_note.map(|(i, _)| i).collect();
    // A comment can have a value in it too.
    let shown = match with_note.is_empty() {
        true => Cow::Borrowed(""),
        false => withhold(rel_path, &text),
    };
    let shown: Vec<&str> = shown.lines().collect();
    let mut coming: Vec<usize> = (0..parsed.symbols.len()).collect();
    coming.sort_by_key(|&i| parsed.symbols[i].start_line);
    let mut coming = coming.into_iter().peekable();
    // The symbols that start above the line, the innermost first: the one with the
    // smallest range; a definition before the module when both span the whole file.
    let mut open = BTreeSet::new();
    for i in with_note {
        let Some(note) = shown.get(i).and_then(|line| note_of(line)) else {
            continue;
        };
        let line_no = i as i64 + 1;
        while let Some(next) = coming.next_if(|&s| parsed.symbols[s].start_line <= line_no) {
            let s = &parsed.symbols[next];
            let is_module = s.kind == argus_core::kind::MODULE;
            open.insert((s.end_line - s.start_line, is_module, s.start_line, next));
        }
        while open.first().is_some_and(|o| parsed.symbols[o.3].end_line < line_no) {
            open.pop_first();
        }
        let Some(&(.., owner)) = open.first() else { continue };
        parsed.facts.push(facts::fact_site(
            rel_path,
            &parsed.symbols[owner].id,
            argus_core::fact::RATIONALE,
            &note,
            "",
            (line_no, line_no),
            true,
        ));
    }
    unique_ids(parsed);
}

/// The rationale text of a line, when it has a comment that starts with a
/// marker: `# NOTE: ...`, `// WHY: ...`, ` * HACK: ...`, `-- TODO: ...`,
/// `%% FIXME: ...`, `(* NOTE: ... *)`. At most 200 chars.
fn rationale_in(line: &str, comment: &str) -> Option<String> {
    let trimmed = line.trim_start();
    // A block-comment line (`* NOTE:` or `/* NOTE:`), a whole-line comment, or
    // a trailing comment after code.
    let after = if let Some(rest) = trimmed.strip_prefix("/*").or_else(|| trimmed.strip_prefix('*')) {
        rest
    } else if let Some(rest) = trimmed.strip_prefix(comment) {
        rest
    } else {
        let at = line.find(&format!(" {comment}"))?;
        &line[at + 1 + comment.len()..]
    };
    // A repeated comment token (`%%`, `;;`, `---`) is still the comment token.
    let after = after
        .trim_start_matches(|c: char| matches!(c, '/' | '#' | '*' | '!') || comment.contains(c))
        .trim_start();
    let closer = if comment == "(*" { "*)" } else { "*/" };
    RATIONALE_MARKERS
        .iter()
        .any(|m| after.starts_with(m))
        .then(|| after.trim_end_matches(closer).trim().chars().take(200).collect())
}

/// The cores that the work on many files gets: all but two, for whoever works on this machine.
pub fn free_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(2).max(1))
}

/// The room on the stack of a thread that reads files: that of the first thread of a program.
/// A reader calls itself for each level of a file, up to 400 of them, and for functions in
/// functions that is more than half of the 2 MB of other threads. Only what is used is taken.
const STACK: usize = 8 << 20;

/// What `work` gives for each file, in the order of `files`, on `threads` threads.
fn on_each<T: Send>(files: &[ScannedFile], threads: usize, work: impl Fn(&ScannedFile) -> T + Send + Sync) -> Vec<T> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(STACK);
    match pool.build() {
        Ok(pool) => pool.install(|| files.par_iter().map(work).collect()),
        // The threads cannot be started: this one does it all.
        Err(_) => files.iter().map(work).collect(),
    }
}

/// The hash of each file, in the order of `files`, read on `threads` threads.
pub fn hash_many(files: &[ScannedFile], threads: usize) -> Vec<Result<String>> {
    on_each(files, threads, |f| f.read().map(|(_, hash)| hash))
}

/// Read, hash and parse `files` on the [`free_cores`]. The result keeps the order of
/// `files` and pairs each relative path with its outcome; a file that cannot be
/// read or parsed gives an `Err`, and a file in an unsupported language is left out.
pub fn parse_many(files: &[ScannedFile]) -> Vec<(String, Result<ParsedFile>)> {
    let parse = |f: &ScannedFile| {
        let parsed = f
            .read()
            .with_context(|| format!("read {}", f.rel_path))
            .and_then(|(bytes, hash)| {
                let read = || parse_file(&f.rel_path, &f.service, &bytes, &hash);
                // One file that breaks the reader does not cost all the others.
                catch_unwind(AssertUnwindSafe(read)).unwrap_or_else(|_| Err(anyhow!("Argus broke off reading it")))
            });
        Some((f.rel_path.clone(), parsed.transpose()?))
    };
    on_each(files, free_cores(), parse).into_iter().flatten().collect()
}

/// Longest definition body kept on a symbol, in bytes.
pub const BODY_CAP: usize = 4000;

/// The source text of a definition, cut at [`BODY_CAP`] bytes on a char boundary.
pub(crate) fn cap_body(src: &[u8]) -> String {
    // A few bytes of slack so a char that straddles the cap is seen whole.
    let window = &src[..src.len().min(BODY_CAP + 4)];
    let text = String::from_utf8_lossy(window);
    let mut end = text.len().min(BODY_CAP);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Keeps the first record for each id. Ids are primary keys in the store, and
/// one file can repeat an id: a property and its setter share a qualified name,
/// and the same import can be written twice.
pub(crate) fn unique_ids(parsed: &mut ParsedFile) {
    fn keep_first<T>(items: &mut Vec<T>, id: impl Fn(&T) -> &str) {
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(id(item).to_string()));
    }
    definitions::add(parsed);
    keep_first(&mut parsed.symbols, |s| &s.id);
    keep_first(&mut parsed.calls, |c| &c.id);
    keep_first(&mut parsed.imports, |i| &i.id);
    keep_first(&mut parsed.facts, |f| &f.id);
    keep_first(&mut parsed.schema, |s| &s.id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rationale_comments_belong_to_the_innermost_symbol() {
        let src = b"# NOTE: module-level reason\nclass Repo:\n    def save(self, row):\n        # WHY: the unique index makes a second insert fail loudly\n        x = 1  # HACK: until the driver is fixed\n        return \"# NOTE: not a comment\"\n\ndef other():\n    # just a comment\n    pass\n";
        let parsed = parse_file("svc/repo.py", "svc", src, "h").unwrap().unwrap();
        let notes: Vec<(String, &str, i64)> = parsed
            .facts
            .iter()
            .filter(|f| f.kind == argus_core::fact::RATIONALE)
            .map(|f| {
                (
                    parsed
                        .symbols
                        .iter()
                        .find(|s| s.id == f.symbol_id)
                        .unwrap()
                        .qualified_name
                        .clone(),
                    f.key.as_str(),
                    f.line,
                )
            })
            .collect();
        assert_eq!(
            notes,
            [
                ("svc.repo".to_string(), "NOTE: module-level reason", 1),
                (
                    "svc.repo.Repo.save".to_string(),
                    "WHY: the unique index makes a second insert fail loudly",
                    4
                ),
                ("svc.repo.Repo.save".to_string(), "HACK: until the driver is fixed", 5),
            ]
        );
        let ts = b"/**\n * IMPORTANT: callers rely on the order of the result.\n */\nexport function list() {\n  // TODO: paginate\n  return [];\n}\n";
        let parsed = parse_file("web/list.ts", "web", ts, "h").unwrap().unwrap();
        let keys: Vec<&str> = parsed
            .facts
            .iter()
            .filter(|f| f.kind == argus_core::fact::RATIONALE)
            .map(|f| f.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["IMPORTANT: callers rely on the order of the result.", "TODO: paginate"]
        );
        assert_eq!(rationale_in("x = 'NOTE: in a string'", "#"), None);
        assert_eq!(rationale_in("    #   note: lower case is prose", "#"), None);
    }

    #[test]
    fn notes_in_the_markup_of_a_component_are_kept_like_those_in_its_script() {
        let vue = b"<template>\n  <!-- TODO: show the tax -->\n  <a href=\"//shop.test/NOTE: a\">{{ total() }}</a>\n\
                    </template>\n<script setup>\n// WHY: cents are exact\nconst total = () => 1;\n</script>\n";
        let parsed = parse_file("web/Total.vue", "web", vue, "h").unwrap().unwrap();
        let notes = parsed.facts.iter().filter(|f| f.kind == argus_core::fact::RATIONALE);
        let notes: Vec<(&str, i64)> = notes.map(|f| (f.key.as_str(), f.line)).collect();
        assert_eq!(notes, [("TODO: show the tax", 2), ("WHY: cents are exact", 6)]);
    }

    #[test]
    fn languages_come_from_the_extension() {
        assert_eq!(lang_of("a/b.py"), Some(lang::PYTHON));
        assert_eq!(lang_of("a/b.ts"), Some(lang::TYPESCRIPT));
        assert_eq!(lang_of("a/b.tsx"), Some(lang::TYPESCRIPT));
        for js in ["x.js", "x.jsx", "x.mjs", "x.cjs"] {
            assert_eq!(lang_of(js), Some(lang::JAVASCRIPT), "{js}");
        }
        // Documents are indexed as outlines.
        assert_eq!(lang_of("README.md"), Some("markdown"));
        assert_eq!(lang_of("web/x.json"), Some("json"));
        assert_eq!(lang_of("index.html"), Some("html"));
        assert_eq!(lang_of("web/Card.vue"), Some(lang::VUE));
        assert_eq!(lang_of("web/Card.svelte"), Some(lang::SVELTE));
        assert_eq!(lang_of("web/card.astro"), Some(lang::ASTRO));
        for other in ["notes.txt", "Makefile", "a.py/readme", "x.pyc", "x.lock", ".py"] {
            assert_eq!(lang_of(other), None, "{other}");
        }
        for (path, lang) in [
            ("a/b.go", lang::GO),
            ("a/b.rs", lang::RUST),
            ("A.java", lang::JAVA),
            ("x.h", lang::C),
            ("x.hpp", lang::CPP),
            ("x.R", lang::R),
            ("x.r", lang::R),
            ("x.m", lang::OBJC),
            ("x.exs", lang::ELIXIR),
            ("x.ml", lang::OCAML),
            ("x.ps1", lang::POWERSHELL),
        ] {
            assert_eq!(lang_of(path), Some(lang), "{path}");
        }
        for other in ["x.mli", "x.fsi", "x.ini", "x.cfg", ".rs"] {
            assert_eq!(lang_of(other), None, "{other}");
        }
        for (path, token) in [
            ("a.py", "#"),
            ("a.ts", "//"),
            ("a.rb", "#"),
            ("a.lua", "--"),
            ("a.erl", "%"),
        ] {
            assert_eq!(comment_token(path), Some(token), "{path}");
        }
        assert_eq!(comment_token("README.md"), Some("<!--"));
        assert_eq!(comment_token("notes.txt"), None);
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn of_a_file_that_cannot_be_parsed_in_its_time_only_the_file_is_kept() {
        let text = within::tests::slow();
        let read = |limit| parse_file_within(limit, "app/a.lua", "app", text.as_bytes(), "h");
        let start = std::time::Instant::now();
        let file = read(Duration::from_millis(200)).unwrap().unwrap();
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
        // It counts as read: the next run does not begin with it again.
        assert_eq!(file.file.unwrap().content_hash, "h");
        let kept: Vec<_> = file.symbols.iter().map(|s| (&*s.name, &*s.kind)).collect();
        assert_eq!(kept, [("a", argus_core::kind::MODULE)]);
        assert!(file.calls.is_empty() && file.facts.is_empty());
    }

    #[test]
    fn scan_gives_the_go_mod_and_go_work_that_a_gitignore_leaves_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, ".gitignore", "go.work\ngo.mod\nbuild/\n");
        write(root, "go.work", "go 1.22\nuse ./app\n");
        write(root, "app/go.mod", "module example.com/app\n");
        write(root, "app/web/web.go", "package web\n");
        write(root, "app/plugins/Go.mod", "module example.com/plugins\n");
        write(root, "app/plugins/p.go", "package plugins\n");
        // Of a folder that is left out whole, nothing.
        write(root, "build/go.mod", "module example.com/build\n");
        let files = scan(root, 0).unwrap();
        let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(
            rels,
            [
                "app/go.mod",
                "app/plugins/Go.mod",
                "app/plugins/p.go",
                "app/web/web.go",
                "go.work"
            ]
        );
        assert!(!is_left_out(root, "go.work") && !is_left_out(root, "app/go.mod"));
    }

    #[test]
    fn scan_returns_supported_files_and_skips_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, ".gitignore", "generated/\n*.log.py\n");
        for kept in [
            "api/app.py",
            "api/pkg/__init__.py",
            "web/src/index.ts",
            "web/src/App.tsx",
            "web/src/legacy.js",
            "web/src/Button.jsx",
            "web/tools/run.mjs",
            "web/tools/conf.cjs",
            "top.py",
        ] {
            write(root, kept, "x = 1\n");
        }
        for skipped in [
            "api/generated/client.py",
            "api/debug.log.py",
            "api/README.txt",
            "api/__pycache__/app.py",
            "api/.venv/lib/site.py",
            "api/venv/lib/site.py",
            "api/build/lib/app.py",
            "web/node_modules/dep/index.js",
            "web/dist/bundle.js",
            "web/src/types.d.ts",
            "web/src/vendor.min.js",
            "web/package-lock.json",
        ] {
            write(root, skipped, "x = 1\n");
        }

        let files = scan(root, 1).unwrap();
        let got: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|f| (f.rel_path.as_str(), f.service.as_str(), f.lang))
            .collect();
        let root_name = root
            .canonicalize()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert_eq!(
            got,
            vec![
                ("api/app.py", "api", lang::PYTHON),
                ("api/pkg/__init__.py", "api", lang::PYTHON),
                ("top.py", root_name.as_str(), lang::PYTHON),
                ("web/src/App.tsx", "web", lang::TYPESCRIPT),
                ("web/src/Button.jsx", "web", lang::JAVASCRIPT),
                ("web/src/index.ts", "web", lang::TYPESCRIPT),
                ("web/src/legacy.js", "web", lang::JAVASCRIPT),
                ("web/tools/conf.cjs", "web", lang::JAVASCRIPT),
                ("web/tools/run.mjs", "web", lang::JAVASCRIPT),
            ]
        );
        assert!(files.iter().all(|f| f.abs_path.is_file()));

        // Depth 0: one service named after the root.
        let flat = scan(root, 0).unwrap();
        assert_eq!(flat.len(), files.len());
        assert!(flat.iter().all(|f| f.service == root_name));
    }

    #[test]
    fn scan_reads_the_other_languages_and_skips_their_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for kept in [
            "cmd/main.go",
            "src/lib.rs",
            "app/models/cart.rb",
            "include/cart.h",
            "web/vendor/legacy.js",
            "tools/target/run.py",
        ] {
            write(root, kept, "x\n");
        }
        for skipped in [
            "vendor/github.com/x/y.go",
            "target/debug/build/out.rs",
            "deps/plug/lib/plug.ex",
            "api/order.pb.go",
            "lib/cart.g.dart",
            "ios/Pods/Lib/Lib.m",
        ] {
            write(root, skipped, "x\n");
        }
        let table = format!("int t[] = {{{}}};\n", "1,".repeat(MAX_GENERIC_BYTES as usize / 2));
        write(root, "src/parser.c", &table);
        let got: Vec<(String, &str)> = scan(root, 0)
            .unwrap()
            .into_iter()
            .map(|f| (f.rel_path, f.lang))
            .collect();
        let want: Vec<(String, &str)> = [
            ("app/models/cart.rb", lang::RUBY),
            ("cmd/main.go", lang::GO),
            ("include/cart.h", lang::C),
            ("src/lib.rs", lang::RUST),
            // A dependency directory of another language does not hide these.
            ("tools/target/run.py", lang::PYTHON),
            ("web/vendor/legacy.js", lang::JAVASCRIPT),
        ]
        .into_iter()
        .map(|(p, l)| (p.to_string(), l))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn scan_leaves_out_a_checkout_inside_a_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = |root: &Path| -> Vec<String> { scan(root, 0).unwrap().into_iter().map(|f| f.rel_path).collect() };
        for file in [
            "shop.py",
            "trees/fast/shop.py",
            "clones/lib/lib.py",
            "modules/pay/pay.py",
        ] {
            write(root, file, "x = 1\n");
        }
        write(root, "trees/fast/.git", "gitdir: ../../.git/worktrees/fast\n");
        fs::create_dir(root.join("clones/lib/.git")).unwrap();
        write(root, "modules/pay/.git", "gitdir: ../../.git/modules/pay\n");
        let all = [
            "clones/lib/lib.py",
            "modules/pay/pay.py",
            "shop.py",
            "trees/fast/shop.py",
        ];
        assert_eq!(paths(root), all, "a folder that only holds repositories");

        fs::create_dir(root.join(".git")).unwrap();
        assert_eq!(paths(root), ["modules/pay/pay.py", "shop.py"]);
        // Each of them alone is whole, whatever the one around it ignores.
        write(root, ".gitignore", "trees/**\nlib.py\n");
        assert_eq!(paths(&root.join("trees/fast")), ["shop.py"]);
        assert_eq!(paths(&root.join("clones/lib")), ["lib.py"]);
        assert_eq!(paths(root), ["modules/pay/pay.py", "shop.py"]);
    }

    #[test]
    fn scan_fails_on_a_missing_root() {
        assert!(scan(Path::new("/definitely/not/a/real/root"), 0).is_err());
    }

    #[test]
    fn hash_file_returns_bytes_and_their_hash() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a.py", "x = 1\n");
        let (bytes, hash) = hash_file(&dir.path().join("a.py")).unwrap();
        assert_eq!(bytes, b"x = 1\n");
        assert_eq!(hash, content_hash(b"x = 1\n"));
        assert!(hash_file(&dir.path().join("missing.py")).is_err());
    }

    #[test]
    fn many_files_are_hashed_in_their_order() {
        let dir = tempfile::tempdir().unwrap();
        (0..30).for_each(|i| write(dir.path(), &format!("a{i}.py"), &format!("x = {i}\n")));
        let mut files = scan(dir.path(), 0).unwrap();
        assert_eq!(files.len(), 30);
        files[7].abs_path = dir.path().join("missing.py");
        let one_by_one: Vec<Option<String>> = files
            .iter()
            .map(|f| hash_file(&f.abs_path).ok().map(|(_, hash)| hash))
            .collect();
        assert_eq!(one_by_one.iter().filter(|hash| hash.is_none()).count(), 1);
        for threads in [1, 4] {
            let many: Vec<Option<String>> = hash_many(&files, threads).into_iter().map(Result::ok).collect();
            assert_eq!(many, one_by_one, "{threads} threads");
        }
    }

    #[test]
    fn as_many_threads_work_on_files_as_are_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        (0..9).for_each(|i| write(dir.path(), &format!("a{i}.py"), "x = 1\n"));
        let files = scan(dir.path(), 0).unwrap();
        for threads in [1, 3] {
            let seen = on_each(&files, threads, |_| rayon::current_num_threads());
            assert_eq!(seen, [threads; 9]);
        }
    }

    #[test]
    fn parse_file_dispatches_on_language() {
        let py = parse_file("svc/a.py", "svc", b"def f():\n    pass\n", "h")
            .unwrap()
            .unwrap();
        assert_eq!(py.file.as_ref().map(|f| f.lang.as_str()), Some(lang::PYTHON));
        assert!(py.symbols.iter().any(|s| s.qualified_name == "svc.a.f"));
        for (path, src, lang) in [
            ("svc/a.ts", "export function f(a: number): void {}\n", lang::TYPESCRIPT),
            ("svc/a.tsx", "export const f = () => <div />;\n", lang::TYPESCRIPT),
            ("svc/a.js", "function f() {}\n", lang::JAVASCRIPT),
            ("svc/a.jsx", "const f = () => <div />;\n", lang::JAVASCRIPT),
            ("svc/a.mjs", "export function f() {}\n", lang::JAVASCRIPT),
            ("svc/a.cjs", "exports.f = () => {};\n", lang::JAVASCRIPT),
        ] {
            let parsed = parse_file(path, "svc", src.as_bytes(), "h").unwrap().unwrap();
            assert_eq!(parsed.file.as_ref().map(|f| f.lang.as_str()), Some(lang), "{path}");
            assert!(parsed.symbols.iter().any(|s| s.qualified_name == "svc.a.f"), "{path}");
        }
        assert!(parse_file("svc/notes.txt", "svc", b"hi", "h").unwrap().is_none());
        let doc = parse_file("svc/notes.md", "svc", b"# hi", "h").unwrap().unwrap();
        assert!(doc
            .symbols
            .iter()
            .any(|s| s.kind == argus_core::kind::SECTION && s.name == "hi"));
    }

    /// What a file says of its role, as it is kept.
    fn said(path: &str, src: &str) -> (Vec<String>, Vec<String>) {
        let parsed = parse_file(path, "svc", src.as_bytes(), "h").unwrap().unwrap();
        let module = parsed.symbols[0].id.clone();
        let roles = parsed.facts.iter().filter(|f| f.kind == argus_core::fact::ROLE);
        let roles = roles.map(|f| {
            assert_eq!((&f.symbol_id, f.line), (&module, 1), "{path}");
            f.key.clone()
        });
        let names = parsed.symbols[1..].iter().map(|s| s.name.clone());
        (roles.collect(), names.collect())
    }

    #[test]
    fn a_file_keeps_what_its_text_says_of_its_role() {
        let text = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let made = "// Code generated by shopgen. DO NOT EDIT.\nexport function total() {}\n";
        assert_eq!(said("svc/api.ts", made), (text(&["generated"]), text(&["total"])));
        // Its path says so already.
        assert_eq!(said("svc/api.gen.ts", made), (vec![], text(&["total"])));
        let own = "// Adds up an order.\nexport function total() {}\n";
        assert_eq!(said("svc/api.ts", own), (vec![], text(&["total"])));
    }

    #[test]
    fn of_a_minified_file_only_the_file_is_kept() {
        let bundle = "function a(e,t){return e?b(t,e):t+1}function b(e,t){return a(e,t)}".repeat(60);
        let parsed = parse_file("web/app.js", "web", bundle.as_bytes(), "h")
            .unwrap()
            .unwrap();
        assert_eq!(parsed.file.as_ref().map(|f| f.content_hash.as_str()), Some("h"));
        assert!(parsed.calls.is_empty() && parsed.imports.is_empty());
        assert_eq!(said("web/app.js", &bundle), (vec!["minified".to_string()], vec![]));
        // With line breaks it is code like any other.
        let (roles, names) = said("web/app.js", &bundle.replace('}', "}\n"));
        assert!(roles.is_empty() && names.contains(&"a".to_string()));
    }

    #[test]
    fn parse_many_keeps_order_and_reports_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "svc/b.py", "def b():\n    pass\n");
        write(root, "svc/a.py", "def a():\n    pass\n");
        write(root, "svc/c.ts", "export const c = (): number => 1;\n");
        write(root, "svc/d.js", "function d() {}\n");
        write(root, "svc/notes.txt", "not source\n");
        let mut files = scan(root, 1).unwrap();
        let extra = |rel: &str| ScannedFile {
            rel_path: rel.into(),
            abs_path: root.join(rel),
            service: "svc".into(),
            lang: lang::PYTHON,
        };
        // A language no extractor knows is left out; a file that is gone is an error.
        files.push(extra("svc/notes.txt"));
        files.push(extra("svc/gone.py"));

        let parsed = parse_many(&files);
        let paths: Vec<&str> = parsed.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            vec!["svc/a.py", "svc/b.py", "svc/c.ts", "svc/d.js", "svc/gone.py"]
        );
        let a = parsed[0].1.as_ref().unwrap();
        let file = a.file.as_ref().unwrap();
        assert_eq!(file.content_hash, content_hash(b"def a():\n    pass\n"));
        assert_eq!(file.service, "svc");
        assert!(a.symbols.iter().any(|s| s.qualified_name == "svc.a.a"));
        let c = parsed[2].1.as_ref().unwrap();
        let file = c.file.as_ref().unwrap();
        assert_eq!(file.lang, lang::TYPESCRIPT);
        assert_eq!(file.content_hash, content_hash(b"export const c = (): number => 1;\n"));
        assert!(c.symbols.iter().any(|s| s.qualified_name == "svc.c.c"));
        let d = parsed[3].1.as_ref().unwrap();
        assert_eq!(d.file.as_ref().map(|f| f.lang.as_str()), Some(lang::JAVASCRIPT));
        assert!(d.symbols.iter().any(|s| s.qualified_name == "svc.d.d"));
        assert!(parsed[4].1.is_err());
    }

    #[test]
    fn functions_in_functions_have_room_on_the_threads_that_read_files() {
        let dir = tempfile::tempdir().unwrap();
        let (open, close) = ("const a = () => { ".repeat(3_000), " };".repeat(3_000));
        write(dir.path(), "svc/a.ts", &format!("{open}b();{close}"));
        let parsed = parse_many(&scan(dir.path(), 1).unwrap());
        assert!(matches!(&parsed[..], [(_, Ok(file))] if file.symbols.len() > 300));
    }

    #[test]
    fn bodies_are_cut_on_a_char_boundary() {
        assert_eq!(cap_body(b"def f(): pass"), "def f(): pass");
        let long = "x".repeat(BODY_CAP + 100);
        assert_eq!(cap_body(long.as_bytes()).len(), BODY_CAP);
        // 'é' is two bytes and straddles the cap: it is dropped, not split.
        let straddle = format!("{}é tail", "x".repeat(BODY_CAP - 1));
        let cut = cap_body(straddle.as_bytes());
        assert_eq!(cut.len(), BODY_CAP - 1);
        assert!(cut.chars().all(|c| c == 'x'));
        // Bytes that are not UTF-8 are replaced, never a panic.
        assert!(cap_body(&[0xff, b'a']).ends_with('a'));
    }

    #[test]
    fn leading_lines_are_the_comments_and_attributes_right_above() {
        let start = |path: &str, text: &str, line: usize| {
            let lines: Vec<&str> = text.lines().collect();
            leading_start(path, &lines, line)
        };
        let rust = "use x;\n\n/// Doc.\n///\n#[inline]\n#[cfg_attr(\n    test,\n    derive(Debug)\n)]\npub fn f() {}\n";
        assert_eq!(start("a.rs", rust, 9), 2, "doc, attribute, attribute over lines");
        // A blank line or code ends them.
        assert_eq!(start("a.rs", "/// Old.\n\nfn f() {}\n", 2), 2);
        assert_eq!(start("a.rs", "let v = [1];\nfn f() {}\n", 1), 1);
        assert_eq!(start("a.rs", "}\n// Note.\nfn f() {}\n", 2), 1);
        // The language's own comment token: `#` in Python, never in C.
        assert_eq!(start("a.py", "x = 1\n# Why.\n@app.get(\"/\")\ndef f():\n", 3), 1);
        assert_eq!(start("a.c", "#include <x.h>\nint f() {}\n", 1), 1);
        assert_eq!(start("a.c", "/**\n * Doc.\n */\nint f() {}\n", 3), 0);
        // At the top of a file, past its end, and in a file that is not indexed.
        assert_eq!(start("a.rs", "fn f() {}\n", 0), 0);
        assert_eq!(start("a.rs", "// a\n", 9), 0);
        assert_eq!(start("a.unknown", "// a\nf\n", 1), 1);
        // A long comment: only the lines nearest the definition.
        let long = format!("{}fn f() {{}}\n", "// x\n".repeat(100));
        assert_eq!(start("a.rs", &long, 100), 100 - MAX_LEADING_LINES);
        // The end of the block above (indented deeper) is not this one's doc.
        assert_eq!(start("a.py", "def g():\n    y = 1\n    # end of g\ndef f():\n", 3), 3);
        assert_eq!(start("a.py", "def g():\n    return (a\n        * b)\ndef f():\n", 3), 3);
        assert_eq!(
            start(
                "a.rs",
                "impl A {\n    fn g() {\n        // x\n    }\n    /// F.\n    fn f() {}\n",
                5
            ),
            4
        );
        // Where `#` is a comment, `#[` opens no attribute: the list stays out.
        assert_eq!(start("a.py", "#[x]\nL = [\n    1,\n]\ndef f():\n", 4), 4);
        // A document has no leading lines: they end the section before.
        assert_eq!(start("a.md", "## A\n* item\n## B\n", 2), 2);
        assert_eq!(start("a.yaml", "a: 1\n# about b\nb: 2\n", 2), 2);
    }
}
