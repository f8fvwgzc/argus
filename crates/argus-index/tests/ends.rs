//! Texts with which the reading of a file once took for ever or ended the whole program.

use argus_core::{ParsedFile, SymbolRec};
use argus_index::parse_file;
use argus_index::wording::wording;
use std::sync::mpsc::channel;
use std::time::Duration;

/// The stack of the threads that read the files of a project.
const READER: usize = 8 << 20;
/// That of any other thread.
const OTHER: usize = 2 << 20;

/// What `work` gives on a thread of its own with this much stack, or `None` when it takes too
/// long. Such a thread cannot be stopped and goes on until the test program ends.
fn in_time<T: Send + 'static>(stack: usize, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tell, told) = channel();
    let work = move || {
        let _ = tell.send(work());
    };
    std::thread::Builder::new().stack_size(stack).spawn(work).unwrap();
    told.recv_timeout(Duration::from_secs(30)).ok()
}

fn read(path: &str, text: &str) -> ParsedFile {
    let (path, text) = (path.to_string(), text.to_string());
    let of = format!("{path}: {}", text.chars().take(80).collect::<String>());
    in_time(READER, move || parse_file(&path, "svc", text.as_bytes(), "h"))
        .unwrap_or_else(|| panic!("not read to its end: {of}"))
        .unwrap()
        .unwrap()
}

/// Each symbol with its lines, without the module.
fn symbols(file: &ParsedFile) -> Vec<(&str, i64, i64)> {
    let of = |s: &'_ SymbolRec| s.kind != argus_core::kind::MODULE;
    let found = file.symbols.iter().filter(|s| of(s));
    found.map(|s| (s.name.as_str(), s.start_line, s.end_line)).collect()
}

fn body<'a>(file: &'a ParsedFile, name: &str) -> &'a str {
    &file.symbols.iter().find(|s| s.name == name).unwrap().body
}

/// The wording of all functions of a file.
fn compare(stack: usize, path: &str, text: String) -> usize {
    let functions = read(path, &text).symbols;
    let path = path.to_string();
    in_time(stack, move || {
        let functions: Vec<&SymbolRec> = functions.iter().collect();
        wording(&path, text.as_bytes(), &functions)
            .into_iter()
            .flatten()
            .count()
    })
    .expect("the functions are compared")
}

#[test]
fn a_kotlin_file_that_ends_in_an_annotation_is_read() {
    let ends = [
        "class A\n@B",
        "interface A\n@B",
        "class A : C\n@B",
        "enum class A\n@B",
        "val a = 1\n@B",
        "val a: Int\n@B",
        "private val Padding = 16.dp\n\n@Composable",
        "val a = 1\n@B(1",
        "val a = 1\n@B(1)",
        "val a = 1\n@get:B",
        "var a = 1\n@file:B(\"x\")",
        "val a by lazy { 1 }\n@B  ",
    ];
    for end in ends {
        let text = format!("fun total(cents: Int): Int = cents * 2\n\n{end}");
        let file = read("app/Order.kt", &text);
        assert_eq!(symbols(&file)[0], ("total", 1, 1), "{end}");
        // The line break that is missing changes nothing.
        let whole = read("app/Order.kt", &format!("{text}\n"));
        assert_eq!(symbols(&file), symbols(&whole), "{end}");
        assert!(file.symbols.iter().all(|s| !s.body.ends_with('\n')), "{end}");
    }
}

#[test]
fn a_perl_file_that_ends_in_a_text_is_read() {
    let ends = [
        "<<A;\n$a",
        "print <<EOT;\nDear $name",
        "print <<EOT;\nDear friend\n  you owe @{[ total() ]}",
        "print <<\"EOT\";\nDear \\",
        "print <<~EOT;\n  Dear $name",
        "my $m = 1<<FLAG;\nprint \"$m\"",
        "my $m = 1<<FLAG;\nprint \"$m\\n\";",
        "print <<EOT;\nDear @\u{a0}\n",
    ];
    for end in ends {
        let file = read("lib/Mail.pm", &format!("sub total {{ return 1 }}\n{end}"));
        assert_eq!(symbols(&file)[0], ("total", 1, 1), "{end}");
    }
    // What the parser is given behind the file is shown nowhere.
    let file = read("lib/Mail.pm", "sub letter {\n  print <<EOT;\nDear $name");
    let shown = format!("{:?}", file.symbols);
    assert!(!shown.contains("1;"), "{shown}");
    assert_eq!(file.symbols[0].end_line, 3);
}

#[test]
fn a_long_text_right_behind_the_append_sign_of_ruby_is_read() {
    let long = "a long word ".repeat(40);
    let name = "word_".repeat(80);
    let all = [
        format!("<<\"{long}\""),
        format!("<<'{long}'"),
        format!("<<`{long}`"),
        format!("<<~\"{long}\""),
        format!("<<-'{long}'"),
        format!("<<{name}"),
        format!("<<~{name}"),
        // As long as this it stayed alive before.
        format!("<<\"{}\"", "a".repeat(1100)),
        format!("<<\"{}\"", "a".repeat(255)),
    ];
    for text in all {
        let file = read(
            "app/mail.rb",
            &format!("def total\n  1\nend\n\ndef letter(html)\n  html {text}\n  html\nend\n"),
        );
        assert_eq!(symbols(&file)[..2], [("total", 1, 3), ("letter", 5, 8)], "{text}");
        // It is shown as it is written.
        assert!(body(&file, "letter").contains(&text), "{}", body(&file, "letter"));
    }
}

#[test]
fn an_address_that_is_built_in_many_conditional_steps_is_read() {
    let file = |steps: usize| {
        let steps: String = (0..steps)
            .map(|i| format!("  if (q.a{i}) path += '/a{i}';\n"))
            .collect();
        let text = format!(
            "export async function list(q: any) {{\n  let path = '/orders';\n{steps}  return fetch(path);\n}}\n"
        );
        read("web/orders.ts", &text)
    };
    let addresses = |file: &ParsedFile| {
        let asked = file.facts.iter().filter(|f| f.kind == argus_core::fact::API_CALL);
        asked.map(|f| f.key.clone()).collect::<Vec<_>>()
    };
    // Of a few steps every address is known.
    for steps in 1..=6 {
        let found = addresses(&file(steps));
        assert_eq!(found.len(), 1 << steps, "{steps} steps: {found:?}");
    }
    for steps in [7, 14, 60] {
        assert_eq!(symbols(&file(steps)), [("list", 1, steps as i64 + 4)]);
        assert!(addresses(&file(steps)).len() <= 64, "{steps} steps");
    }
}

#[test]
fn types_of_rust_that_are_made_of_themselves_are_read() {
    for (text, functions) in [
        ("type A = (A, A);\nfn f(x: A) -> A { x }\n", 1),
        (
            "type Edge = (Node, Node);\ntype Node = (String, Vec<Edge>);\nfn f(x: Edge) -> Node { x.0 }\n",
            1,
        ),
        (
            "type A = (B, B);\ntype B = (C, C);\ntype C = (A, A);\nfn f(x: A) {}\nfn g(x: B) { x.0.run(); }\n",
            2,
        ),
    ] {
        let file = read("src/graph.rs", text);
        let found = symbols(&file).iter().filter(|s| ["f", "g"].contains(&s.0)).count();
        assert_eq!(found, functions, "{text}");
    }
}

#[test]
fn a_name_in_a_cypher_text_that_nobody_closes_is_read() {
    let file = read("db/seed.cypher", "MATCH (p:Person) RETURN p;\nMATCH (p:`Café");
    assert!(!file.symbols.is_empty());
    let file = read(
        "app/people.py",
        "def people(session):\n    return session.run('MATCH (p:`Café')\n",
    );
    assert_eq!(symbols(&file), [("people", 1, 2)]);
}

#[test]
fn a_text_of_python_that_doubles_with_each_line_is_read() {
    let doubled = "    s = f\"{s}{s}\"\n".repeat(40);
    let text = format!(
        "from alembic import op\n\ndef upgrade():\n    s = \"CREATE TABLE a (b int);\"\n{doubled}    op.execute(s)\n"
    );
    assert_eq!(
        symbols(&read("migrations/versions/1_a.py", &text)),
        [("upgrade", 3, 45)]
    );
}

#[test]
fn words_in_twenty_thousand_levels_are_read() {
    let many = 20_000;
    let concat = format!(
        "const Q: &str = {}\"a\"{};\nfn f() {{ sqlx::query(Q); }}\n",
        "concat!(".repeat(many),
        ")".repeat(many)
    );
    let declare = format!("{} const a: string;\nfunction f() {{}}\n", "declare ".repeat(many));
    let address = format!(
        "class A {{\n  void f() {{ rest.getForObject({}\"/a\"{}, String.class); }}\n}}\n",
        "UriComponentsBuilder.fromUriString(".repeat(many),
        ")".repeat(many)
    );
    for (path, text) in [
        ("src/q.rs", concat),
        ("web/a.d.ts", declare.clone()),
        ("web/a.ts", declare),
        ("src/A.java", address),
    ] {
        read(path, &text);
    }
}

#[test]
fn an_expression_of_many_parts_is_compared_on_a_small_stack() {
    let many = 20_000;
    let parts = "'<tr>' + ".repeat(many);
    for text in [
        format!("function f(a) {{ return a + 1; }}\nmodule.exports = {parts}'';\n"),
        format!("export function f(a) {{ return a + 1; }}\nexport default {parts}'';\n"),
    ] {
        assert_eq!(compare(OTHER, "web/letter.js", text), 1);
    }
}

#[test]
fn many_functions_in_one_line_are_compared_in_time() {
    let line = |n: usize| {
        (0..n)
            .map(|i| format!("function f{i}(a){{return a+{i}}}"))
            .collect::<String>()
            + "\n"
    };
    assert_eq!(compare(OTHER, "web/a.ts", line(2_000)), 2_000);
    let bundle = |n: usize| {
        (0..n).map(|i| {
            format!(
                "var a{i}=function(b){{return b+{i}}},{}",
                if i % 8 == 7 { "\n" } else { "" }
            )
        })
    };
    let bundle = format!("{}z=1;\n", bundle(1_600).collect::<String>())
        .replace(",\nz", ";\nvar z")
        .replace(",\nvar ", ",\n")
        .replace("},var ", "},");
    assert!(compare(OTHER, "web/b.js", bundle) > 1_000);
}
