//! What a file is for: what people write and change, a test, something that
//! stands in for the real thing, or a text that a program wrote or somebody
//! copied.
//!
//! One rule in one place, so that a search, an answer and the comparison of
//! functions say the same of a file. It goes by the path, by what the comment at
//! the head of the file says, and by the form of its lines. It orders what is
//! shown and is no fact about the code: a wrong role hides nothing that is asked
//! for by its name.

use crate::{document, lang_of};
use argus_core::lang;

/// What a file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// What people write and change: code, and also a document, an example or a migration.
    Code,
    Test,
    /// Stands in for the real thing: `__fixtures__/orders.json`, `__mocks__/clock.ts`.
    Fixture,
    /// Copied from another project.
    Vendored,
    /// Written by a program from something else, and that is what one changes.
    Generated,
    /// Code without line breaks, as a bundler writes it. No symbol is read out of it.
    Minified,
}

impl Role {
    pub const ALL: [Role; 6] = [
        Role::Code,
        Role::Test,
        Role::Fixture,
        Role::Vendored,
        Role::Generated,
        Role::Minified,
    ];

    /// As a fact and an answer write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Code => "code",
            Role::Test => "test",
            Role::Fixture => "fixture",
            Role::Vendored => "vendored",
            Role::Generated => "generated",
            Role::Minified => "minified",
        }
    }

    pub fn parse(word: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|role| role.as_str() == word)
    }
}

/// What a file is for, by its path and its text.
pub fn of(path: &str, src: &[u8]) -> Role {
    if is_minified(path, src) {
        return Role::Minified;
    }
    let by_path = of_path(path);
    // A step of a migration belongs to the people as soon as a program has written it.
    let is_open = matches!(by_path, Role::Code | Role::Test) && !is_step(path);
    match is_open && says_generated(src) {
        true => Role::Generated,
        false => by_path,
    }
}

/// What a file is for, as far as its path says it.
pub fn of_path(path: &str) -> Role {
    if is_fixture(path) {
        Role::Fixture
    } else if is_vendored(path) {
        Role::Vendored
    } else if has_generated_name(path) {
        Role::Generated
    } else if is_for_tests(path) {
        Role::Test
    } else {
        Role::Code
    }
}

/// The folders of a path, and the name of its file.
fn parts(path: &str) -> (Vec<&str>, &str) {
    let mut folders: Vec<&str> = path.split('/').collect();
    let file = folders.pop().unwrap_or(path);
    (folders, file)
}

/// The name of a file up to its first dot, and what stands between the dots
/// behind it: `cart` and `mock` of `cart.mock.ts`.
fn name_and_marks(file: &str) -> (&str, Vec<&str>) {
    let mut pieces = file.split('.');
    let name = pieces.next().unwrap_or(file);
    (name, pieces.collect())
}

/// Folders whose parts are called after what the program is about: `features/vendor`
/// has the pages of the sellers, and `api/fixtures.ts` asks for the next matches.
const PARTS_OF_A_PROGRAM: &[&str] = &[
    "api",
    "apis",
    "app",
    "components",
    "controllers",
    "domain",
    "domains",
    "features",
    "hooks",
    "models",
    "modules",
    "pages",
    "routers",
    "routes",
    "screens",
    "services",
    "stores",
    "views",
];

/// True when a folder has one of these names and is not a part of a program.
fn has_folder(folders: &[&str], names: &[&str]) -> bool {
    let is_part = |at: usize| at > 0 && PARTS_OF_A_PROGRAM.contains(&folders[at - 1]);
    (0..folders.len()).any(|at| names.contains(&folders[at]) && !is_part(at))
}

/// Folders that hold what stands in for something, whatever is around them.
const FOLDERS_OF_FIXTURES: &[&str] = &[
    "__fixtures__",
    "__mocks__",
    "__snapshots__",
    "cassettes",
    "goldens",
    "test-data",
    "test_data",
    "testdata",
];

/// True for JSON, YAML, Markdown and the like, and for what is not read at all.
fn is_data(path: &str) -> bool {
    lang_of(path).is_none_or(document::is_document)
}

fn is_fixture(path: &str) -> bool {
    let (folders, file) = parts(path);
    // Behind `src/main/` stand the names of packages: `com/fixture/shop` is code.
    let main = folders.windows(2).position(|w| w == ["src", "main"]);
    let folders = &folders[..main.unwrap_or(folders.len())];
    let (name, marks) = name_and_marks(file);
    let named = ["fixture", "fixtures", "mocks"];
    // Data is no part of a program: `app/fixtures/orders.json` is what it says.
    let in_folder = match is_data(path) {
        true => folders.iter().any(|f| named.contains(f)),
        false => has_folder(folders, &named),
    };
    // A part of a program and a document can be about them: `docs/how-we-write-fixtures.md`.
    let is_about =
        folders.last().is_some_and(|f| PARTS_OF_A_PROGRAM.contains(f)) || lang_of(path) == Some(document::MARKDOWN);
    in_folder
        || folders.iter().any(|f| FOLDERS_OF_FIXTURES.contains(f))
        || marks
            .iter()
            .any(|m| matches!(*m, "mock" | "mocks" | "fixture" | "fixtures"))
        || name.to_lowercase().ends_with("fixtures") && !is_about && !makes_fixtures(path, name)
}

/// True for the name of code that writes fixtures and stands in for nothing:
/// `record_fixtures.py`, `writeFixtures.ts`. In Rust a file that is called after them
/// outside of the tests has the code for them: `schema_fixtures.rs`.
fn makes_fixtures(path: &str, name: &str) -> bool {
    let makes = |verb: &&str| {
        let rest = name.strip_prefix(*verb);
        rest.is_some_and(|rest| !rest.starts_with(|c: char| c.is_lowercase()))
    };
    let is_for_them = path.ends_with(".rs") && !matches!(name, "fixtures" | "test_fixtures") && !is_for_tests(path);
    is_for_them || ["generate", "make", "record", "update", "write"].iter().any(makes)
}

fn is_vendored(path: &str) -> bool {
    let (folders, _) = parts(path);
    let always = ["vendored", "third_party", "third-party", "thirdparty", "node_modules"];
    folders.iter().any(|f| always.contains(f)) || has_folder(&folders, &["vendor"])
}

fn has_generated_name(path: &str) -> bool {
    let (folders, file) = parts(path);
    let (name, marks) = name_and_marks(file);
    let written = [
        "generated",
        "_generated",
        "__generated__",
        "gen",
        "lcov-report",
        "storybook-static",
    ];
    folders.iter().any(|f| written.contains(f))
        || marks
            .iter()
            .any(|m| matches!(*m, "generated" | "gen" | "pb" | "g" | "Designer"))
        || ["_pb2", "_pb2_grpc", "_pb", "_generated"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// True for a test, what tests are helped by (`test-utils/`, `testHelpers.ts`),
/// a mock and a story.
pub fn is_for_tests(path: &str) -> bool {
    let (folders, file) = parts(in_front_of_product(path).unwrap_or(path));
    let (name, marks) = name_and_marks(file);
    let squashed = |name: &str| name.to_lowercase().replace(['-', '_'], "");
    let helpers = [
        "testing",
        "testutils",
        "testutil",
        "testhelpers",
        "testhelper",
        "testsupport",
        "cypress",
    ];
    let of_tests = [
        "tests",
        "test",
        "__tests__",
        "e2e",
        "benches",
        "testdata",
        "mocks",
        "__mocks__",
        "Tests",
    ];
    let ends = [
        "_test",
        "_tests",
        "test_util",
        "test_utils",
        "test_support",
        "conftest",
        "tests",
    ];
    let short = squashed(name);
    folders
        .iter()
        .any(|f| of_tests.contains(f) || helpers.contains(&squashed(f).as_str()))
        // A document in `spec/` says what a program shall do.
        || folders.contains(&"spec") && !is_data(path)
        || helpers[1..].iter().any(|n| short.starts_with(n) || short.ends_with(n))
        || marks
            .iter()
            .any(|m| matches!(*m, "test" | "spec" | "stories" | "mock" | "mocks"))
        || begins_like_a_test(path, name)
        || name.starts_with("test-")
        || ends.iter().any(|end| name.ends_with(end))
}

/// What stands in front of `src/main/` in the path of a file of Java or its relatives.
/// Behind it is the product by the rules of their builds, however a package or a class is
/// called: `src/main/java/shop/AbTest.java`.
pub(crate) fn in_front_of_product(path: &str) -> Option<&str> {
    let is_of_java = [".java", ".kt", ".kts", ".scala", ".groovy"]
        .iter()
        .any(|end| path.ends_with(end));
    let mut found = path.match_indices("src/main/").map(|(at, _)| &path[..at]);
    found.find(|front| is_of_java && (front.is_empty() || front.ends_with('/')))
}

/// True for `test_cart.rb`. In Rust the folder or the module says what a test is, and
/// `test_output.rs` is about the output of tests: there only what is called after the help
/// that it gives is meant (`test_support.rs`), or after what it stands in for
/// (`test_server.rs`), and a program of its own.
pub(crate) fn begins_like_a_test(path: &str, stem: &str) -> bool {
    let help = [
        "backend", "client", "common", "context", "data", "env", "fixture", "fixtures", "harness", "helper", "helpers",
        "host", "mock", "mocks", "server", "support", "util", "utils",
    ];
    let is_program = path.rsplit('/').nth(1) == Some("bin");
    let rest = stem.strip_prefix("test_");
    rest.is_some_and(|rest| !path.ends_with(".rs") || is_program || help.contains(&rest))
}

/// One step of the history of a database.
fn is_step(path: &str) -> bool {
    let (folders, _) = parts(path);
    folders.iter().any(|f| matches!(*f, "migrations" | "migration")) || path.contains("alembic/versions/")
}

/// A line that people write is seldom longer.
const LONG_LINE: usize = 500;

/// What the long lines of a file have at least, before their form says something.
const LONG_LINES: usize = 2000;

/// True for the code of a web page as a bundler writes it: most of it stands in
/// lines that nobody reads, and these lines are code. A picture or a list of data
/// in one long line has few of the signs of code, and beside it people write.
pub(crate) fn is_minified(path: &str, src: &[u8]) -> bool {
    if src.len() < LONG_LINES || !matches!(lang_of(path), Some(lang::JAVASCRIPT | document::CSS)) {
        return false;
    }
    let (mut long, mut signs) = (0, 0);
    for line in src.split(|b| *b == b'\n').filter(|line| line.len() >= LONG_LINE) {
        long += line.len();
        signs += line.iter().filter(|b| b";{}()=".contains(b)).count();
    }
    long >= LONG_LINES && long * 2 > src.len() && signs * 20 >= long
}

/// True when the comment at the head of a file says that a program wrote it. Only
/// a sentence about the file itself counts: `Generated by protoc-gen-go`, and not
/// `Reads the files that are generated by protoc`.
fn says_generated(src: &[u8]) -> bool {
    let mut before = "";
    head_lines(src).iter().any(|line| {
        // Without the signs of the comment in front of the words.
        let is_sign = |c: char| !c.is_alphanumeric();
        let words = line.trim_start_matches(is_sign);
        let signs = line[..line.len() - words.len()]
            .replace("\"\"\"", "")
            .replace("'''", "");
        // `// Code generated by` in quotes is what another file says.
        let is_quote = signs.contains(['`', '"', '\'']);
        let is_tag = signs.ends_with('@') && words.starts_with("generated");
        let says = (is_tag || says_that_it_is_generated(words)) && !is_quote && !goes_on(before, words);
        before = words;
        says
    })
}

/// True for a line that ends the sentence of the line above it: `the tables that
/// are` and then `generated by the build`.
fn goes_on(before: &str, line: &str) -> bool {
    line.starts_with(|c: char| c.is_lowercase()) && before.ends_with(|c: char| c.is_alphanumeric() || c == ',')
}

fn says_that_it_is_generated(line: &str) -> bool {
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    // `DO NOT EDIT.`, `DO NOT MODIFY BY HAND!`, and not `DO NOT EDIT below this line`.
    let is_order = |at: usize, order: &str| {
        let rest = words[at + order.len()..].trim_start();
        !rest.starts_with(|c: char| c.is_alphanumeric())
            || [
                "BY HAND",
                "MANUALLY",
                "DIRECTLY",
                "THIS FILE",
                "by hand",
                "manually",
                "directly",
                "this file",
            ]
            .iter()
            .any(|end| rest.starts_with(end))
    };
    let orders = ["DO NOT EDIT", "DO NOT MODIFY"];
    if orders
        .iter()
        .any(|order| words.match_indices(order).any(|(at, _)| is_order(at, order)))
    {
        return true;
    }
    let mut words = words.to_lowercase();
    for made in [
        "@generated",
        "auto-generated",
        "autogenerated",
        "auto generated",
        "automatically generated",
        "automatically created",
    ] {
        words = words.replace(made, "generated");
    }
    let mut rest = words.as_str();
    for note in ["note: ", "note ", "warning: "] {
        rest = rest.strip_prefix(note).unwrap_or(rest);
    }
    let of_the_file = [
        "this file is a ",
        "this file is an ",
        "this file is ",
        "this file was ",
        "this file has been ",
        "this code is ",
        "this code was ",
        "this class is ",
        "this class was ",
        "this is a ",
        "this is an ",
        "this is ",
        "code ",
    ];
    let subject = of_the_file.iter().find_map(|start| rest.strip_prefix(start));
    let rest = subject.unwrap_or(rest);
    let made = ["code generated", "file generated", "generated"];
    let Some(rest) = made.iter().find_map(|made| rest.strip_prefix(made)) else {
        return false;
    };
    let is_word = |text: &str| text.starts_with(|c: char| c.is_alphanumeric());
    if is_word(rest) || rest.chars().nth(1).is_some_and(|c| c.is_alphanumeric()) && !rest.starts_with(' ') {
        // `generation`, `generated-client`.
        return false;
    }
    let rest = rest.trim_start();
    let end = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
    let (next, behind) = rest.split_at(end);
    match next {
        "by" | "from" | "with" | "using" | "automatically" => true,
        // `Generated code - do not modify`, and not `Generated code is kept in ...`.
        "" | "code" | "file" => {
            let words = behind.trim_start_matches(|c: char| !c.is_alphanumeric());
            subject.is_some() || words.is_empty() || words.starts_with("do not") || behind.starts_with(['.', '!', '>'])
        }
        _ => subject.is_some(),
    }
}

/// The comment a file starts with, before its first line of code, line by line.
pub fn head_lines(src: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(&src[..src.len().min(6000)]);
    let mut lines: Vec<String> = Vec::new();
    let mut open: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        if let Some(end) = open {
            lines.push(line.to_string());
            open = (!line.contains(end)).then_some(end);
            continue;
        }
        let block = [
            ("/*", "*/"),
            ("\"\"\"", "\"\"\""),
            ("'''", "'''"),
            ("<!--", "-->"),
            ("(*", "*)"),
        ]
        .into_iter()
        .find(|(start, _)| line.starts_with(start));
        if let Some((start, end)) = block {
            lines.push(line.to_string());
            open = (!line[start.len()..].contains(end)).then_some(end);
        } else if line.is_empty() || ["//", "#", "--", ";", "%", "<?php"].iter().any(|m| line.starts_with(m)) {
            lines.push(line.to_string());
        } else {
            break;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_says_what_its_file_is_for() {
        for (path, role) in [
            ("src/cart.ts", Role::Code),
            ("docs/orders.md", Role::Code),
            ("examples/shop/main.rs", Role::Code),
            ("db/migrations/0001_orders.sql", Role::Code),
            ("src/latest/cart.ts", Role::Code),
            ("src/contest.py", Role::Code),
            ("tools/compare_fixture.rs", Role::Code),
            ("docs/how-we-write-fixtures.md", Role::Code),
            ("scripts/record_fixtures.py", Role::Code),
            ("tools/writeFixtures.ts", Role::Code),
            ("src/schema_fixtures.rs", Role::Code),
            ("src/tools/cart_spec.rs", Role::Code),
            ("src/test_output.rs", Role::Code),
            ("shop/src/main/java/shop/AbTest.java", Role::Code),
            ("shop/src/main/java/shop/test/Exam.java", Role::Code),
            ("tests/cart.py", Role::Test),
            ("src/cart.test.ts", Role::Test),
            ("src/Cart.stories.tsx", Role::Test),
            ("test-utils/text.ts", Role::Test),
            ("shop/conftest.py", Role::Test),
            ("tests/orders.json", Role::Test),
            ("spec/cart_steps.rb", Role::Test),
            ("src/cart/tests.rs", Role::Test),
            ("src/test_support.rs", Role::Test),
            ("src/test_backend.rs", Role::Test),
            ("test_cart.py", Role::Test),
            ("shop/src/test/java/shop/AbTest.java", Role::Test),
            ("spec/orders.yaml", Role::Code),
            ("src/__fixtures__/orders.json", Role::Fixture),
            ("tests/fixtures/shop/src/cart.ts", Role::Fixture),
            ("fixtures/orders.yaml", Role::Fixture),
            ("shop/order_fixtures.py", Role::Fixture),
            ("shop/recorded_fixtures.py", Role::Fixture),
            ("src/cart/fixtures.rs", Role::Fixture),
            ("src/orderFixtures.ts", Role::Fixture),
            ("src/__mocks__/clock.ts", Role::Fixture),
            ("src/mocks/handlers.ts", Role::Fixture),
            ("src/clock.mock.ts", Role::Fixture),
            ("pkg/orders/testdata/orders.json", Role::Fixture),
            ("vendor/pay/pay.py", Role::Vendored),
            ("web/public/vendor/widget.js", Role::Vendored),
            ("third_party/pay/pay.c", Role::Vendored),
            ("api/generated/client.ts", Role::Generated),
            ("src/client.gen.ts", Role::Generated),
            ("shop/orders_pb2.py", Role::Generated),
            ("shop/orders_pb2_grpc.py", Role::Generated),
            ("shop/orders.pb.ts", Role::Generated),
            ("ui/storybook-static/assets/Badge-Bx1.js", Role::Generated),
        ] {
            assert_eq!(of_path(path), role, "{path}");
        }
    }

    #[test]
    fn a_part_of_a_program_is_called_after_what_it_is_about() {
        for path in [
            "src/features/vendor/VendorCard.tsx",
            "app/vendor/[id]/page.tsx",
            "src/api/fixtures.ts",
            "src/features/fixtures/NextMatch.tsx",
            "shop/src/main/java/com/fixture/Orders.java",
            "src/generation/plan.ts",
        ] {
            assert_eq!(of_path(path), Role::Code, "{path}");
        }
        // Data in such a folder is what the folder says.
        assert_eq!(of_path("shop/app/fixtures/orders.json"), Role::Fixture);
    }

    #[test]
    fn the_head_of_a_file_says_that_a_program_wrote_it() {
        for head in [
            "// Code generated by shopgen. DO NOT EDIT.\n",
            "// Code generated from the list of prices. DO NOT EDIT.\n",
            "// This file is auto-generated by @tools/openapi\n",
            "// This is an auto-generated file. Do not edit.\n",
            "// NOTE This file is auto-generated by a tool\n",
            "// File generated from our document by a tool. See CONTRIBUTING.md for details.\n",
            "/* eslint-disable */\n/**\n * This file was auto-generated by typegen.\n */\n",
            "# Generated by the protocol buffer compiler.  DO NOT EDIT!\n# source: orders.proto\n",
            "# generated by modelgen:\n#   filename:  shop.json\n",
            "/* automatically generated by bindgen 0.71.1 */\n",
            "/* Automatically @generated by a parser generator */\n",
            "// This file is @generated by protogen.\n",
            "/**\n * @generated SignedSource<<0123>>\n */\n",
            "// GENERATED CODE! DO NOT MODIFY BY HAND!\n",
            "// GENERATED CODE - DO NOT MODIFY BY HAND\n",
            "/*\n * Shop API\n *\n * The version of the document: 1.0\n * Generated by: https://example.com\n */\n",
            "\"\"\"\n    Shop API\n\n    Generated by a tool (https://example.com)\n\n    Do not edit the class manually.\n\"\"\"\n",
            "/**\n * NOTE: This class is auto generated by a tool.\n */\n",
            "// <auto-generated>\n//     This code was generated by a tool.\n// </auto-generated>\n",
            "// Pinned copy of the list of prices. DO NOT EDIT.\n",
            "<?php\n# Generated by a tool. DO NOT EDIT!\n",
        ] {
            let src = format!("{head}\nexport const a = 1;\n");
            assert_eq!(of("src/orders.ts", src.as_bytes()), Role::Generated, "{head}");
        }
    }

    #[test]
    fn a_file_that_speaks_of_generated_files_is_written_by_hand() {
        for head in [
            "// Reads what the build has generated.\n",
            "// This module is a thin layer around the auto-generated client.\n",
            "// This file is maintained by hand and NOT auto-generated.\n",
            "// NOTE: This file was previously auto-generated by a tool.\n",
            "// Generated files (a client, a bundle) are left out here.\n",
            "// Generated-client helpers.\n",
            "// This is an order that is generated by hand.\n",
            "// This is an example of an auto-generated file.\n",
            "// Note how the file is generated.\n",
            "// Generated code is kept in `api/generated`; this script makes it.\n",
            "// The clients of the shop, which are\n// generated by the build from its document.\n",
            "// Finds files that say `@generated` at their head.\n",
            "// Finds files that start with\n// `// Code generated by`, as Go has them.\n",
            "// Reads the code generated by the build.\n",
            "\"\"\"Two modes:\n\n- ``authored`` writes a text.\n- ``generated`` asks a model for it.\n- generated: the same.\n\"\"\"\n",
            "// Generated code (a client, a bundle) is left out here.\n",
            "// Do not edit an order while it is sent.\n",
            "// DO NOT EDIT the lines below by a script.\n",
            "",
        ] {
            let src = format!("{head}export const text = `// Code generated by shopgen. DO NOT EDIT.`;\n");
            assert_eq!(of("src/orders.ts", src.as_bytes()), Role::Code, "{head}");
        }
    }

    #[test]
    fn what_a_file_is_kept_for_comes_before_who_wrote_it() {
        let head = b"# Code generated by shopgen. DO NOT EDIT.\n";
        for (path, role) in [
            ("shop/orders.py", Role::Generated),
            ("tests/orders.py", Role::Generated),
            ("tests/fixtures/orders.py", Role::Fixture),
            ("vendor/shop/orders.py", Role::Vendored),
            // It is changed by hand as soon as it is written.
            ("shop/migrations/0001_orders.py", Role::Code),
        ] {
            assert_eq!(of(path, head), role, "{path}");
        }
    }

    #[test]
    fn code_without_line_breaks_is_minified() {
        let code = "function a(e,t){return e?b(t,e):t+1}function b(e,t){return a(e,t)}".repeat(60);
        let bundle = format!("/*! shop 1.0 */\n{code}\n");
        assert_eq!(of("web/assets/index-Bx1.js", bundle.as_bytes()), Role::Minified);
        assert_eq!(of("web/vendor/widget.js", bundle.as_bytes()), Role::Minified);
        let style = ".a{color:red}.b{margin:0;padding:0}".repeat(100);
        assert_eq!(of("web/assets/index.css", style.as_bytes()), Role::Minified);
    }

    #[test]
    fn a_file_with_a_long_line_of_data_is_none() {
        let picture = format!("export const logo = \"{}\";\n", "iVBORw0KGgoAAAANSUhEUg".repeat(400));
        let code = "function a(e,t){return e?b(t,e):t+1}".repeat(100);
        let written = "export function price(order) {\n  return order.total;\n}\n".repeat(200) + &code;
        for (path, text) in [
            // One picture, one long line below much that people wrote, and little code.
            ("src/logo.js", picture.as_str()),
            ("src/prices.js", written.as_str()),
            ("src/small.js", &code[..1500]),
            // Nobody commits other languages without line breaks.
            ("src/prices.ts", code.as_str()),
            ("shop/prices.py", code.as_str()),
        ] {
            assert_eq!(of(path, text.as_bytes()), Role::Code, "{path}");
        }
    }

    #[test]
    fn a_role_is_written_and_read_as_one_word() {
        for role in Role::ALL {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::parse("legacy"), None);
    }
}
