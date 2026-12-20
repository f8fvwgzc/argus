//! Where a word stands in the source text.
//!
//! The graph holds what could be read and resolved. A name in a macro, a
//! decorator, a table of callbacks or a string is not in it, and an answer that
//! keeps quiet about those is wrong. The text is the check: every line that
//! names the thing is either explained by the graph or shown as not known.

use super::forms::Access;
use std::path::Path;
use std::time::Instant;

/// Files over this size are data or generated.
const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Reading is mostly waiting for the disk and comparing bytes.
const THREADS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub path: String,
    pub line: i64,
    /// The line, trimmed.
    pub text: String,
    /// The line brings the word into the file and does not use it.
    pub import: bool,
    /// The line asks a table whose name is made when the program runs: how.
    pub late: Option<Access>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Read {
    /// By path and line; at most one per line.
    pub hits: Vec<Hit>,
    /// False when the time was up before every file was read.
    pub complete: bool,
}

/// Part of a name in any of the languages that are read.
pub(crate) fn in_a_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// True when `word` stands in `line` as a word of its own.
pub(crate) fn has_word(line: &str, word: &str) -> bool {
    word_at(line, word).is_some()
}

/// The first place in `line` where `word` is a word of its own.
pub(crate) fn word_at(line: &str, word: &str) -> Option<usize> {
    line.match_indices(word).map(|(at, _)| at).find(|at| {
        let before = line[..*at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        !before.is_some_and(in_a_name) && !after.is_some_and(in_a_name)
    })
}

/// Every line of `files` (paths under `root`) that holds `word` as a word of
/// its own, outside comments and Python's doc strings.
pub(crate) fn lines_with(root: &Path, files: &[String], word: &str, until: Instant) -> Read {
    read_lines(root, files, word, false, until)
}

/// [`lines_with`], and with them the lines that ask a table whose name is made
/// when the program runs. `word` can be empty: then only those.
pub(crate) fn lines_of_tables(root: &Path, files: &[String], word: &str, until: Instant) -> Read {
    read_lines(root, files, word, true, until)
}

fn read_lines(root: &Path, files: &[String], word: &str, tables: bool, until: Instant) -> Read {
    if (word.is_empty() && !tables) || files.is_empty() {
        return Read {
            hits: Vec::new(),
            complete: true,
        };
    }
    let share = files.len().div_ceil(THREADS);
    let parts: Vec<Read> = std::thread::scope(|scope| {
        let running: Vec<_> = files
            .chunks(share)
            .map(|part| scope.spawn(move || read_part(root, part, word, tables, until)))
            .collect();
        // A thread that fell over read nothing, and the answer says so.
        running.into_iter().map(|t| t.join().unwrap_or_default()).collect()
    });
    let mut hits: Vec<Hit> = Vec::new();
    let mut complete = true;
    for part in parts {
        complete &= part.complete;
        hits.extend(part.hits);
    }
    hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Read { hits, complete }
}

fn read_part(root: &Path, files: &[String], word: &str, tables: bool, until: Instant) -> Read {
    let mut hits = Vec::new();
    for path in files {
        if Instant::now() >= until {
            return Read { hits, complete: false };
        }
        let full = root.join(path);
        // Gone since it was indexed, or not a file to read: nothing to find.
        let readable = std::fs::metadata(&full).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
        let Some(bytes) = readable.then(|| std::fs::read(&full).ok()).flatten() else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let named = !word.is_empty() && text.contains(word);
        let late = tables && may_ask_a_table(&text);
        if !named && !late {
            continue;
        }
        let token = argus_index::comment_token(path);
        let lines: Vec<&str> = text.lines().collect();
        let docs = if path.ends_with(".py") {
            doc_strings(&lines)
        } else {
            Vec::new()
        };
        for (i, line) in lines.iter().enumerate() {
            if docs.get(i) == Some(&true) {
                continue;
            }
            let named = named && line.contains(word) && has_word(code_of(line, token), word);
            let late = late.then(|| late_table(code_of(line, token), &lines)).flatten();
            if named || late.is_some() {
                hits.push(Hit {
                    path: path.clone(),
                    line: i as i64 + 1,
                    text: line.trim().to_string(),
                    import: named && is_import(&lines, i, word),
                    late,
                });
            }
        }
    }
    Read { hits, complete: true }
}

/// A line without its comment: empty when it is only a comment. `token` starts
/// a comment in the language of the file (`#`, `//`, `--`).
pub(crate) fn code_of<'l>(line: &'l str, token: Option<&str>) -> &'l str {
    let Some(token) = token else { return line };
    let start = line.trim_start();
    let block = token == "//" && (["/*", "* ", "*/"].iter().any(|t| start.starts_with(t)) || start == "*");
    if start.starts_with(token) || block {
        return "";
    }
    // Behind code: after a blank, and not inside a string.
    for (at, _) in line.match_indices(token) {
        let before = &line[..at];
        let quotes = |q: char| before.matches(q).count() % 2;
        if before.ends_with([' ', '\t']) && quotes('"') == 0 && quotes('\'') == 0 && quotes('`') == 0 {
            return before;
        }
    }
    line
}

/// Which lines of a Python file belong to a string that stands alone: a doc
/// string. One that is given to something (SQL, a script) is not one.
pub(crate) fn doc_strings(lines: &[&str]) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    // The quotes that end the string, and whether it is a doc string.
    let mut open: Option<(&str, bool)> = None;
    for (i, line) in lines.iter().enumerate() {
        let mut rest = *line;
        if let Some((_, true)) = open {
            out[i] = true;
        }
        loop {
            match open {
                Some((end, _)) => match rest.find(end) {
                    Some(at) => {
                        rest = &rest[at + 3..];
                        open = None;
                    }
                    None => break,
                },
                None => {
                    let next = ["\"\"\"", "'''"].iter().filter_map(|q| Some((rest.find(q)?, *q))).min();
                    let Some((at, quote)) = next else { break };
                    if rest[..at].contains('#') {
                        break;
                    }
                    let alone = rest.len() == line.len() && matches!(rest[..at].trim(), "" | "r" | "R" | "u");
                    open = Some((quote, alone));
                    out[i] |= alone;
                    rest = &rest[at + 3..];
                }
            }
        }
    }
    out
}

/// What a table stands behind in SQL, and whether the statement then writes it.
const BEFORE_A_TABLE: [(&str, bool); 4] = [("from", false), ("join", false), ("into", true), ("update", true)];

fn may_ask_a_table(text: &str) -> bool {
    [
        "from ", "join ", "into ", "update ", "FROM ", "JOIN ", "INTO ", "UPDATE ",
    ]
    .iter()
    .any(|w| text.contains(w))
}

/// How a line of SQL uses a table whose name, or a part of it, is put in when
/// the program runs: `SELECT * FROM {table}`, `INSERT INTO ${name}`,
/// `"DELETE FROM " + table`. `None` when it has none: the name is written out,
/// is a constant of the file (`lines`), or stands in quotes inside the hole.
pub(crate) fn late_table(line: &str, lines: &[&str]) -> Option<Access> {
    if !line.contains(['{', '%', '+']) {
        return None;
    }
    let small = line.to_ascii_lowercase();
    let mut reads = false;
    let mut writes = false;
    for (word, write) in BEFORE_A_TABLE {
        let mut from = 0;
        while let Some(at) = word_at(&small[from..], word).map(|at| from + at) {
            from = at + word.len();
            let (before, after) = (small[..at].trim_end(), &line[from..]);
            let said = |w: &str| has_word(before, w) && before.ends_with(w);
            // Not about a table: `EXTRACT(day FROM x)`, `IS DISTINCT FROM x`, `FOR UPDATE`.
            let call = before.rfind('(').map_or("", |open| &before[..open]);
            let part = ["extract", "substring", "trim", "overlay"]
                .iter()
                .any(|f| call.ends_with(f));
            if said("distinct") || said("for") || (part && !before.contains(')')) || !is_sql(line, &small, at, word) {
                continue;
            }
            if late_name(after, lines) {
                let deletes = word == "from" && said("delete");
                if write || deletes {
                    writes = true;
                } else {
                    reads = true;
                }
            }
        }
    }
    match (reads, writes) {
        (true, true) => Some(Access::Any),
        (true, false) => Some(Access::Read),
        (false, true) => Some(Access::Write),
        (false, false) => None,
    }
}

/// Keywords in capital letters are SQL. In small letters they are English as
/// well, so the rest of a statement has to be there.
fn is_sql(line: &str, small: &str, at: usize, word: &str) -> bool {
    if line[at..].starts_with(&word.to_ascii_uppercase()) {
        return true;
    }
    let (before, after) = (&small[..at], &small[at..]);
    line.contains(['"', '\'', '`'])
        && match word {
            "from" => has_word(before, "select") || before.trim_end().ends_with("delete"),
            "into" => before.trim_end().ends_with("insert"),
            "join" => has_word(after, "on"),
            _ => has_word(after, "set"),
        }
}

/// True when the name that starts `rest` is made of a hole, or has one in its
/// last part: in `{schema}.orders` the name is `orders`.
fn late_name(rest: &str, lines: &[&str]) -> bool {
    if !rest.starts_with([' ', '\t']) {
        return false;
    }
    let mut rest = rest.trim_start();
    // `"... FROM " + table`
    if let Some(end) = rest.strip_prefix(['"', '\'', '`']) {
        if let Some(joined) = end.trim_start().strip_prefix('+') {
            let name = joined.trim_start();
            return name.starts_with(|c: char| c.is_alphabetic() || c == '_') && !is_constant(word_of(name), lines);
        }
        rest = end;
    }
    let mut late = false;
    loop {
        if let Some(hole) = rest.strip_prefix("${").or_else(|| rest.strip_prefix('{')) {
            let Some(end) = hole.find('}') else { return late };
            let inside = hole[..end].split([':', '!']).next().unwrap_or("").trim();
            // `{table_of("orders")}` names it all the same.
            late |= !inside.contains(['"', '\'', '`']) && !is_constant(inside, lines);
            rest = &hole[end + 1..];
        } else if let Some(after) = rest.strip_prefix("%s") {
            late = true;
            rest = after;
        } else if let Some(after) = rest.strip_prefix('.') {
            late = false;
            rest = after.trim_start_matches(['"', '`']);
        } else if let Some(after) = rest.strip_prefix(in_a_name) {
            rest = after;
        } else if rest.starts_with("\".") || rest.starts_with("`.") {
            rest = &rest[1..];
        } else {
            return late;
        }
    }
}

fn word_of(text: &str) -> &str {
    text.split(|c: char| !in_a_name(c) && c != '.').next().unwrap_or("")
}

/// True when the file gives `name` a string once: `TABLE = "orders"`,
/// `const TABLE: string = 'orders'`. The indexer reads the name through it.
fn is_constant(name: &str, lines: &[&str]) -> bool {
    !name.is_empty()
        && name.chars().all(in_a_name)
        && lines.iter().any(|l| {
            let start = l.trim_start();
            let start = start.strip_prefix("export ").unwrap_or(start);
            let start = ["const ", "let ", "var "]
                .iter()
                .find_map(|w| start.strip_prefix(w))
                .unwrap_or(start);
            start
                .strip_prefix(name)
                .filter(|rest| !rest.starts_with(in_a_name))
                .and_then(|rest| rest.split_once('='))
                .is_some_and(|(kind, value)| {
                    (kind.trim().is_empty() || kind.starts_with(':'))
                        && value.trim_start().starts_with(['"', '\'', '`'])
                })
        })
}

/// True when line `at` only brings `word` into the file: an import, or one name
/// of an import that goes over several lines.
fn is_import(lines: &[&str], at: usize, word: &str) -> bool {
    let opens = |text: &str| {
        let first = text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        matches!(first, "import" | "from" | "use" | "using" | "include")
            || text.starts_with("pub use ")
            || text.starts_with("export {")
            || text.starts_with("export *")
            || text.starts_with("export type {")
    };
    let text = lines[at].trim();
    if opens(text) {
        // `import(name)` and `from = name(...)` are code.
        return !text.contains(&format!("{word}("));
    }
    if text.contains("= require(") && word_at(text, word) < text.find("= require(") {
        return true;
    }
    // `    y,` or `    y as z,` between the brackets of an import above.
    let is_name = |text: &str| {
        let text = text.trim().trim_start_matches(['{', '(']);
        let mut words = text
            .trim_end_matches([',', ')', ';', '}'])
            .trim()
            .trim_start_matches("type ")
            .split(' ');
        let name = |w: &str| !w.is_empty() && w.chars().all(|c| in_a_name(c) || matches!(c, ':' | '{' | '}' | ','));
        match (words.next(), words.next(), words.next(), words.next()) {
            (Some(a), None, ..) => name(a),
            (Some(a), Some("as"), Some(b), None) => name(a) && name(b),
            // Several names on one line of the brackets.
            _ => text.split(',').all(|w| w.trim().is_empty() || name(w.trim())),
        }
    };
    if !is_name(text) && !(text.starts_with('}') && text.contains(" from ")) {
        return false;
    }
    lines[..at]
        .iter()
        .rev()
        .take(200)
        .map(|l| l.trim())
        .find(|l| !l.is_empty() && !l.starts_with(['#', '/', '*']) && (opens(l) || !is_name(l)))
        .is_some_and(|l| opens(l) && (l.ends_with(['(', '{', ',']) || !l.contains([')', '}', ';'])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_word_is_found_where_it_stands_alone() {
        assert!(has_word("x = render(y)", "render"));
        assert!(has_word("prerender; render", "render"));
        assert!(!has_word("prerender(render_all)", "render"));
        assert_eq!(word_at("renders render", "render"), Some(8));
    }

    #[test]
    fn files_are_read_once_per_line_and_in_order() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..9 {
            let text = format!("a\n  render(render)\n\nb{i}\nrendered\nlast render");
            std::fs::write(dir.path().join(format!("f{i}.py")), text).unwrap();
        }
        let files: Vec<String> = (0..9).map(|i| format!("f{i}.py")).chain(["gone.py".into()]).collect();
        let later = Instant::now() + Duration::from_secs(30);
        let read = lines_with(dir.path(), &files, "render", later);
        assert!(read.complete);
        assert_eq!(read.hits.len(), 18);
        assert_eq!(
            read.hits[0],
            Hit {
                path: "f0.py".into(),
                line: 2,
                text: "render(render)".into(),
                import: false,
                late: None
            }
        );
        assert_eq!((read.hits[1].line, read.hits[17].path.as_str()), (6, "f8.py"));
        assert!(!lines_with(dir.path(), &files, "render", Instant::now()).complete);
    }

    #[test]
    fn a_comment_and_a_doc_string_do_not_use_a_name() {
        for (line, token, code) in [
            ("  # render", "#", ""),
            ("x = 1  # render", "#", "x = 1  "),
            ("x = '# render'", "#", "x = '# render'"),
            (" * render", "//", ""),
            ("/// render", "//", ""),
            ("go(); // see render", "//", "go(); "),
            ("get(\"http://x/render\")", "//", "get(\"http://x/render\")"),
        ] {
            assert_eq!(code_of(line, Some(token)), code, "{line}");
        }
        let text = [
            "\"\"\"Doc of render.",
            "",
            "render too\"\"\"",
            "SQL = \"\"\"",
            "select render",
            "\"\"\"",
            "def f():",
            "    \"\"\"Calls render.\"\"\"",
            "    render()",
        ];
        assert_eq!(
            doc_strings(&text),
            [true, true, true, false, false, false, false, true, false]
        );
    }

    #[test]
    fn a_table_that_gets_its_name_at_run_time_is_seen() {
        use Access::{Any, Read, Write};
        let file = ["TABLE = \"orders\"", "const NAME: string = 'orders';", "other = pick()"];
        for (line, how) in [
            ("f\"SELECT * FROM {name}\"", Some(Read)),
            ("cur.execute(f\"select id from {name} where id = 1\")", Some(Read)),
            ("`INSERT INTO ${table} VALUES (1)`", Some(Write)),
            ("\"DELETE FROM \" + table", Some(Write)),
            ("\"DELETE FROM %s WHERE a = 1\" % table", Some(Write)),
            ("\"UPDATE {} SET a = 1\".format(t)", Some(Write)),
            ("f\"INSERT INTO {a} SELECT * FROM {b}\"", Some(Any)),
            ("SELECT 1 FROM orders o JOIN {other} x", Some(Read)),
            ("FROM orders_{year}", Some(Read)),
            ("FROM {schema}.{table}", Some(Read)),
            ("FROM \"{schema}\".\"{table}\"", Some(Read)),
            // The name is there.
            ("f\"SELECT * FROM orders WHERE id = {order}\"", None),
            ("f\"SELECT * FROM {TABLE}\"", None),
            ("`SELECT * FROM ${NAME}`", None),
            ("f\"SELECT * FROM {other}\"", Some(Read)),
            ("f\"SELECT * FROM {schema}.orders\"", None),
            ("f\"SELECT 1 FROM {fq_table('orders')}\"", None),
            // No table at all.
            ("f\"copied from {source}\"", None),
            ("f\"update {name} failed\"", None),
            ("from {x} import y", None),
            ("EXTRACT(EPOCH FROM %s)", None),
            ("a IS DISTINCT FROM {b}", None),
            ("SELECT id FROM orders FOR UPDATE {lock}", None),
            ("FROM ({query}) t", None),
        ] {
            assert_eq!(late_table(line, &file), how, "{line}");
        }
    }

    #[test]
    fn an_import_is_told_from_a_use() {
        for (text, at) in [
            ("from .views import render", 0),
            ("import { render } from \"./views\";", 0),
            ("pub use views::render;", 0),
            ("use crate::views::{page, render};", 0),
            ("const { render } = require(\"./views\");", 0),
            ("from .views import (\n    page,\n    # the one\n    render,\n)", 3),
            ("import {\n  page,\n  render as paint,\n} from \"./views\";", 2),
            ("import React, {\n  render,\n} from \"./views\";", 1),
            ("use crate::{\n    page, render,\n};", 1),
            ("export {\n  render,\n};", 1),
        ] {
            let lines: Vec<&str> = text.lines().collect();
            assert!(is_import(&lines, at, "render"), "{text}");
        }
        for (text, at) in [
            ("render(x)", 0),
            ("app.use(render)", 0),
            ("x = render", 0),
            ("useEffect(render)", 0),
            ("from . import page\nadd(\n    render,\n)", 2),
            ("import x from \"x\";\nrender", 1),
            ("const views = {\n  page,\n  render,\n};", 2),
        ] {
            let lines: Vec<&str> = text.lines().collect();
            assert!(!is_import(&lines, at, "render"), "{text}");
        }
    }
}
