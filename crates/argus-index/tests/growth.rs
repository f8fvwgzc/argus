//! A file that is four times as long takes about four times as long to read.
//! Generated files (a client, a parser table, a bundle) have thousands of
//! functions, comments or chained calls, where four times can become sixteen.

use std::time::{Duration, Instant};

type Make = fn(usize) -> String;

fn each(n: usize, line: impl Fn(usize) -> String) -> String {
    (0..n).map(line).collect()
}

/// What grows, the extension, how many of it the short file has, and the file.
const SHAPES: &[(&str, &str, usize, Make)] = &[
    ("a chain of calls", "rs", 2000, |n| {
        format!("fn f() {{ a{}; }}\n", ".b(1)".repeat(n))
    }),
    ("a chain of calls", "rb", 2000, |n| {
        format!("def f\n a{}\nend\n", ".b(1)".repeat(n))
    }),
    ("blank lines", "groovy", 2000, |n| {
        format!("def a = 1\n{}def b = 2\n", "\n".repeat(n))
    }),
    ("statements without a semicolon", "groovy", 2000, |n| {
        each(n, |i| format!("def a{i} = b(1)\n"))
    }),
    ("attributes on the line of their function", "rs", 2000, |n| {
        each(n, |i| format!("#[a] fn f{i}() {{}}\n"))
    }),
    ("ends of comments that start nowhere", "rs", 2000, |n| {
        each(n, |i| format!("x */\nfn f{i}() {{}}\n"))
    }),
    ("comments that give a reason", "rs", 8000, |n| {
        each(n, |i| format!("// NOTE: why\nfn f{i}() {{}}\n"))
    }),
    ("functions in a function", "py", 2000, |n| {
        let inner = each(n, |i| format!("    v{i} = 1\n    def g{i}():\n        return v{i}\n"));
        format!("def f():\n{inner}")
    }),
    ("names in one assignment", "py", 1000, |n| {
        format!(
            "{} = g({})\n",
            each(n, |i| format!("a{i},")),
            each(n, |i| format!("b{i},"))
        )
    }),
    ("calls of what a long function hands back", "py", 250, |n| {
        let body = each(n, |i| format!("    x{i} = 1\n"));
        let calls = each(n, |i| format!("    y{i} = make()\n    y{i}()\n"));
        format!("def make():\n    def h(): pass\n{body}    return h\n\ndef f():\n{calls}")
    }),
    ("global names", "py", 4000, |n| {
        format!("def f():\n{}", each(n, |i| format!("    global a{i}\n    a{i} = 1\n")))
    }),
    ("functions in a function", "ts", 2000, |n| {
        let inner = each(n, |i| format!("const v{i} = g();\nfunction g{i}() {{ return v{i} }}\n"));
        format!("function f() {{\n{inner}}}\n")
    }),
    ("names in one pattern", "ts", 500, |n| {
        let names = each(n, |i| format!("a{i},"));
        let values = each(n, |i| format!("b{i},"));
        format!("const {{ {names} }} = g({values})\n")
    }),
    ("calls of what a long function hands back", "ts", 250, |n| {
        let body = each(n, |i| format!("const x{i} = 1;\n"));
        let calls = each(n, |i| format!("const y{i} = make(); y{i}();\n"));
        format!("function make() {{\nfunction h() {{}}\n{body}return h }}\nfunction f() {{\n{calls}}}\n")
    }),
    ("parts of what a function hands back", "ts", 500, |n| {
        let body = each(n, |i| format!("function h{i}() {{}}\n"));
        let keys = each(n, |i| format!("h{i},"));
        let calls = each(n, |i| format!("h{i}();\n"));
        format!("function make() {{\n{body}if (a) {{ return {{ {keys} }} }} }}\nfunction f() {{\nconst {{ {keys} }} = make();\n{calls}}}\n")
    }),
    ("names handed over", "py", 2000, |n| {
        let functions = each(n, |i| format!("def h{i}(): pass\n"));
        let uses = each(n, |i| format!("    v{i} = g()\n    app.add(v{i}, h{i})\n"));
        format!("{functions}def f():\n{uses}")
    }),
    ("routes and their handlers", "ts", 2000, |n| {
        let functions = each(n, |i| format!("function h{i}() {{}}\n"));
        let uses = each(n, |i| format!("app.get('/{i}', h{i});\n"));
        format!("{functions}function f() {{\n{uses}}}\n")
    }),
    ("imports and calls of clients", "ts", 4000, |n| {
        each(n, |i| {
            format!("import {{ a{i} }} from 'm{i}'\nclient.emit('x{i}', 1)\n")
        })
    }),
];

fn time(ext: &str, src: &str) -> Duration {
    let start = Instant::now();
    let parsed = argus_index::parse_file(&format!("a.{ext}"), "app", src.as_bytes(), "h");
    assert!(parsed.unwrap().is_some());
    start.elapsed()
}

#[test]
fn reading_time_grows_like_the_file() {
    let mut slow = Vec::new();
    for (what, ext, n, make) in SHAPES {
        let (short, long) = (make(*n), make(4 * n));
        // Other work on the machine can get in between, so a slow one is tried again.
        let times = || time(ext, &long).as_secs_f64() / time(ext, &short).as_secs_f64();
        let growth = (0..4).map(|_| times()).find(|growth| *growth < 7.0);
        if growth.is_none() {
            slow.push(format!("{ext}: {what}"));
        }
    }
    assert!(
        slow.is_empty(),
        "four times as long takes seven times or more: {slow:#?}"
    );
}
