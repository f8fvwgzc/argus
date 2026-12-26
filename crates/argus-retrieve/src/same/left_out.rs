//! What is not compared, and which pairs are not told although they look alike.
//! Every reason stands for pairs that a person read and found wrong.

use super::function::{FileKept, Function};
use argus_core::lang;
use argus_index::role::{self, Role};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Why a function or a pair is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    // A function.
    Test,
    Generated,
    Vendored,
    Example,
    BuildScript,
    Migration,
    Legacy,
    NamedByOthers,
    Nested,
    Conditional,
    // A pair.
    Mirrored,
    SameBase,
    SaysSo,
    OtherPackage,
    OwnObjects,
    OtherCalls,
    OtherTypes,
    OtherComponents,
}

impl Why {
    /// True for a reason that is about one function, false for one about a pair.
    pub fn is_of_one(self) -> bool {
        self <= Why::Conditional
    }

    /// Behind a number: `12 in tests`.
    pub fn words(self) -> &'static str {
        match self {
            Why::Test => "in tests",
            Why::Generated => "in generated files",
            Why::Vendored => "in copied libraries",
            Why::Example => "in examples and fixtures",
            Why::BuildScript => "in build scripts",
            Why::Migration => "in migrations",
            Why::Legacy => "in legacy code",
            Why::NamedByOthers => "whose name a framework, a trait or a base class gives",
            Why::Nested => "inside another function",
            Why::Conditional => "that are only there under a condition",
            Why::Mirrored => "in mirrored folders",
            Why::SameBase => "the same method of classes with one base",
            Why::SaysSo => "where a comment says that it is a copy",
            Why::OtherPackage => "in packages that do not depend on each other",
            Why::OwnObjects => "that each use an object of their own type",
            Why::OtherCalls => "that call different functions of one name",
            Why::OtherTypes => "that each have a type of their own in the signature",
            Why::OtherComponents => "that each render a component of their own",
        }
    }
}

/// Why no function of a file is compared. `src` is read for the line in which
/// a generator says that it wrote the file.
pub(super) fn place(path: &str, src: &[u8]) -> Option<Why> {
    match role::of(path, src) {
        Role::Test => Some(Why::Test),
        Role::Fixture if role::is_for_tests(path) => Some(Why::Test),
        Role::Fixture => Some(Why::Example),
        Role::Generated | Role::Minified => Some(Why::Generated),
        Role::Vendored => Some(Why::Vendored),
        Role::Code => place_of_code(path),
    }
}

/// Code that people write, and that is still kept for something else than to be used.
fn place_of_code(path: &str) -> Option<Why> {
    let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
    let has = |names: &[&str]| folders.split('/').any(|f| names.contains(&f));
    if has(&["dist", "_dist", "build", "target"]) {
        Some(Why::Vendored)
    } else if is_example(folders) {
        Some(Why::Example)
    } else if matches!(file, "build.rs" | "setup.py" | "conanfile.py") || file.ends_with(".gradle.kts") {
        Some(Why::BuildScript)
    } else if has(&["migrations", "migration"]) || path.contains("alembic/versions/") {
        Some(Why::Migration)
    } else if path
        .split('/')
        .any(|p| p.split(['.', '_', '-']).any(|w| w.eq_ignore_ascii_case("legacy")))
    {
        Some(Why::Legacy)
    } else {
        None
    }
}

/// The comment a file starts with, before its first line of code, in lower
/// case, without what a licence says: the licence of many projects speaks of
/// "a copy of" it.
pub(super) fn head_comment(src: &[u8]) -> String {
    // Paragraphs are parted by lines with nothing but the signs of a comment.
    let is_blank = |line: &&str| !line.contains(|c: char| c.is_alphanumeric());
    let text = role::head_lines(src).join("\n").to_lowercase();
    let paragraphs = text.split('\n').collect::<Vec<_>>();
    let mut kept = String::new();
    for paragraph in paragraphs.split(is_blank) {
        let words = paragraph.join(" ");
        if !words.is_empty()
            && !["licen", "copyright", "warrant", "software"]
                .iter()
                .any(|w| words.contains(w))
        {
            kept.push_str(&words);
            kept.push('\n');
        }
    }
    kept
}

fn is_example(folders: &str) -> bool {
    // Behind it stand the names of packages: `com/example/shop` is no example.
    let outside = folders.split("src/main/").next().unwrap_or(folders);
    let names = ["examples", "example", "samples", "worked"];
    outside.split('/').any(|f| names.contains(&f))
}

/// The same file in a copy of its folder: `plugins/a/src/lib/x.py` and
/// `plugins/b/src/lib/x.py`. Somebody keeps the two in step on purpose.
pub(super) fn is_mirrored(a: &str, b: &str) -> bool {
    let same = a.rsplit('/').zip(b.rsplit('/')).take_while(|(x, y)| x == y).count();
    let shorter = a.split('/').count().min(b.split('/').count());
    same >= 3 || same == 2 && shorter <= 3
}

/// The comment of a function that says that it repeats another one.
pub(super) fn says_copy(comments: &str) -> bool {
    let text = comments.to_lowercase();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_word_at = |at: usize| !text[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
    [
        "duplicat",
        "copy of",
        "copied of",
        "copied from",
        "kept in sync",
        "keep in sync",
    ]
    .iter()
    .any(|p| text.match_indices(p).any(|(at, _)| is_word_at(at)))
        || ["same escaping as", "same logic as", "same code as"]
            .iter()
            .any(|p| text.contains(p))
        || text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|w| matches!(w, "mirror" | "mirrors" | "mirrored"))
}

/// Why two functions that look alike are not told, as far as their files say it.
pub(super) fn pair(new: (&FileKept, &Function), old: (&FileKept, &Function)) -> Option<Why> {
    let ((nf, n), (of, o)) = (new, old);
    let each_has_more = |a: &BTreeSet<String>, b: &BTreeSet<String>| !a.is_subset(b) && !b.is_subset(a);
    let have_one_base = || match (nf.bases_of(n), of.bases_of(o)) {
        (Some(a), Some(b)) => !a.is_disjoint(b),
        _ => false,
    };
    if is_mirrored(&nf.path, &of.path) {
        Some(Why::Mirrored)
    } else if n.node.name == o.node.name && have_one_base() {
        Some(Why::SameBase)
    } else if n.says_copy || o.says_copy || nf.says_copy || of.says_copy || n.mentions(o) || o.mentions(n) {
        Some(Why::SaysSo)
    } else if n.uses_self && o.uses_self && !is_one_type(new, old) {
        Some(Why::OwnObjects)
    } else if each_has_more(&n.types, &o.types) {
        Some(Why::OtherTypes)
    } else {
        each_has_more(&n.tags, &o.tags).then_some(Why::OtherComponents)
    }
}

/// Two methods of one type, written in two files.
fn is_one_type(new: (&FileKept, &Function), old: (&FileKept, &Function)) -> bool {
    let name = |f: &Function| f.owner().and_then(|o| o.rsplit('.').next().map(str::to_string));
    let is_split = matches!(
        new.0.family,
        lang::RUST | lang::GO | lang::CSHARP | lang::SWIFT | lang::CPP | lang::OBJC | lang::RUBY
    );
    is_split && name(new.1) == name(old.1) && !(new.0.defines(new.1) && old.0.defines(old.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_says_why_its_code_is_not_compared() {
        for (path, why) in [
            ("src/pay/export.ts", None),
            ("src/pay/export.test.ts", Some(Why::Test)),
            ("tests/pay.py", Some(Why::Test)),
            ("shop/test_pay.py", Some(Why::Test)),
            ("scripts/test-pay.sh", Some(Why::Test)),
            ("src/latest/pay.ts", None),
            ("src/contest.py", None),
            ("api/generated/client.ts", Some(Why::Generated)),
            ("api/shop_pb2.py", Some(Why::Generated)),
            ("vendor/pay/a.py", Some(Why::Vendored)),
            ("examples/a/main.rs", Some(Why::Example)),
            ("shop/src/main/java/com/example/Pay.java", None),
            ("examples/shop/src/main/java/com/shop/Pay.java", Some(Why::Example)),
            ("crates/pay/build.rs", Some(Why::BuildScript)),
            ("db/migrations/0001_a.py", Some(Why::Migration)),
            ("src/legacy/pay.ts", Some(Why::Legacy)),
            ("src/pay_legacy.rs", Some(Why::Legacy)),
            ("src/testing/helpers.ts", Some(Why::Test)),
            ("test-utils/text.ts", Some(Why::Test)),
            ("src/lib/strings.mock.ts", Some(Why::Test)),
            ("cypress/support/text.ts", Some(Why::Test)),
            ("src/lib/testHelpers.ts", Some(Why::Test)),
            ("src/attesting/pay.ts", None),
            ("src/lib/mockingbird.ts", None),
        ] {
            assert_eq!(place(path, b""), why, "{path}");
        }
        let written = b"// Code generated by shopgen. DO NOT EDIT.\npackage a\n";
        assert_eq!(place("a/b.go", written), Some(Why::Generated));
        for head in [
            "// This file is generated by openapi-typescript. Any change will be lost.\n",
            "/* Auto generated file. Please do not modify. */\n",
            "/**\n * This file was generated\n * by the client maker.\n */\n",
        ] {
            let src = format!("{head}export const a = 1;\n");
            assert_eq!(
                place("src/api/client.ts", src.as_bytes()),
                Some(Why::Generated),
                "{head}"
            );
        }
        // Code below the head that speaks of generated files is not its head.
        let src = b"// Reads the client.\nexport function read() {\n  // this file is generated by the build\n}\n";
        assert_eq!(place("src/api/read.ts", src), None);
    }

    #[test]
    fn the_head_of_a_file_is_its_first_comment_without_the_licence() {
        let rust = b"//! Frozen copy of this module as it was in 1.2.\n//! Never edit to match new behaviour.\n\nuse std::fmt;\n// copy of something\n";
        assert_eq!(
            head_comment(rust),
            "//! frozen copy of this module as it was in 1.2. //! never edit to match new behaviour.\n"
        );
        assert!(says_copy(&head_comment(rust)));
        let licensed =
            b"/*\n * Licensed under the MIT License: permission to use a copy of this software.\n */\npackage a;\n";
        assert_eq!(head_comment(licensed), "");
        let python = b"#!/usr/bin/env python3\n\"\"\"Kept in sync with the\nserver's rules.\"\"\"\nimport os\n";
        assert!(says_copy(&head_comment(python)));
    }

    #[test]
    fn a_folder_that_is_there_twice_is_mirrored() {
        assert!(is_mirrored(
            "plugins/one/skills/pay/run.py",
            "plugins/two/skills/pay/run.py"
        ));
        assert!(is_mirrored("pay/run.py", "copy/pay/run.py"));
        assert!(!is_mirrored(
            "services/orders/src/util.ts",
            "services/stock/src/util.ts"
        ));
        assert!(!is_mirrored("src/pay/run.py", "src/stock/run.py"));
    }

    #[test]
    fn a_comment_that_says_copy_is_heard() {
        for said in [
            "// Duplicated here: no shared crate yet",
            "# a copy of slug()",
            "* mirrors the server's rule",
            "// Keep in\n// sync",
        ] {
            let plain = said.replace("\n//", "");
            assert!(says_copy(&plain), "{said}");
        }
        for other in [
            "// removes the copy",
            "# mirroring is off",
            "// undocumented",
            "// counts the same code twice",
        ] {
            assert!(!says_copy(other), "{other}");
        }
    }
}
