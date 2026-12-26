//! A definition is found by the words of its whole comment, in every language that
//! has comments. The line that is shown stays the first one.

use argus_core::{kind, SymbolRec};

fn named(path: &str, src: &str, name: &str) -> SymbolRec {
    let parsed = argus_index::parse_file(path, "library", src.as_bytes(), "h");
    let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
    let mut found = parsed
        .symbols
        .into_iter()
        .filter(|s| s.name == name && s.kind != kind::MODULE);
    let symbol = found.next().unwrap_or_else(|| panic!("no {name} in {path}"));
    assert!(found.next().is_none(), "{name} twice in {path}");
    symbol
}

/// The same comment in each language, and a function under it.
const COMMENTED: [(&str, &str, &str); 14] = [
    (
        "lib/overdue.ts",
        "overdueDays",
        "/**\n * The days a book is overdue.\n *\n * Nobody pays a late fee for the days that a renewal has covered.\n * @param loan what was borrowed\n */\nexport function overdueDays(loan: Loan) {\n  return 1;\n}\n",
    ),
    (
        "lib/overdue.js",
        "overdueDays",
        "// The days a book is overdue.\n// Nobody pays a late fee for the days\n// that a renewal has covered.\nconst overdueDays = (loan) => 1;\n",
    ),
    (
        "ui/Overdue.tsx",
        "Overdue",
        "/* The days a book is overdue.\n   Nobody pays a late fee for the days that a renewal has covered. */\nexport const Overdue = memo(function Overdue() {\n  return <p />;\n});\n",
    ),
    (
        "lib/overdue.py",
        "overdue_days",
        "def overdue_days(loan):\n    \"\"\"The days a book is overdue.\n\n    Nobody pays a late fee for the days that a renewal has covered.\n\n    Args:\n        loan: what was borrowed\n    \"\"\"\n    return 1\n",
    ),
    (
        "lib/overdue.go",
        "overdueDays",
        "package lib\n\n// The days a book is overdue.\n// Nobody pays a late fee for the days that a renewal has covered.\nfunc overdueDays(loan Loan) int {\n\treturn 1\n}\n",
    ),
    (
        "src/overdue.rs",
        "overdue_days",
        "/// The days a book is overdue.\n///\n/// Nobody pays a late fee for the days that a renewal has covered.\n///\n/// # Examples\n/// ```\n/// borrowed(loan);\n/// ```\n#[must_use]\npub fn overdue_days(loan: &Loan) -> u32 {\n    1\n}\n",
    ),
    (
        "src/Overdue.java",
        "overdueDays",
        "class Overdue {\n  /**\n   * The days a book is overdue.\n   *\n   * <p>Nobody pays a late fee for the days that a renewal has covered.\n   *\n   * @param loan what was borrowed\n   */\n  @Deprecated\n  int overdueDays(Loan loan) {\n    return 1;\n  }\n}\n",
    ),
    (
        "src/Overdue.kt",
        "overdueDays",
        "/**\n * The days a book is overdue.\n * Nobody pays a late fee for the days that a renewal has covered.\n */\nfun overdueDays(loan: Loan): Int {\n    return 1\n}\n",
    ),
    (
        "src/Overdue.cs",
        "OverdueDays",
        "class Overdue {\n    /// <summary>\n    /// The days a book is overdue.\n    /// Nobody pays a late fee for the days that a renewal has covered.\n    /// </summary>\n    int OverdueDays(Loan loan) {\n        return 1;\n    }\n}\n",
    ),
    (
        "lib/overdue.rb",
        "overdue_days",
        "# The days a book is overdue.\n# Nobody pays a late fee for the days that a renewal has covered.\ndef overdue_days(loan)\n  1\nend\n",
    ),
    (
        "src/overdue.php",
        "overdueDays",
        "<?php\n/**\n * The days a book is overdue.\n * Nobody pays a late fee for the days that a renewal has covered.\n */\nfunction overdueDays($loan) {\n    return 1;\n}\n",
    ),
    (
        "src/overdue.c",
        "overdue_days",
        "/* The days a book is overdue.\n * Nobody pays a late fee for the days that a renewal has covered.\n */\nint overdue_days(int loan) {\n    return 1;\n}\n",
    ),
    (
        "src/Overdue.swift",
        "overdueDays",
        "/// The days a book is overdue.\n/// Nobody pays a late fee for the days that a renewal has covered.\nfunc overdueDays(loan: Loan) -> Int {\n    return 1\n}\n",
    ),
    (
        "lib/overdue.sh",
        "overdue_days",
        "# The days a book is overdue.\n# Nobody pays a late fee for the days that a renewal has covered.\noverdue_days() {\n  echo 1\n}\n",
    ),
];

#[test]
fn the_words_of_the_whole_comment_are_kept_beside_its_first_line() {
    for (path, name, src) in COMMENTED {
        let symbol = named(path, src, name);
        assert_eq!(symbol.doc, "The days a book is overdue.", "{path}");
        assert_eq!(symbol.prose, "nobody pays late fee renewal covered", "{path}");
    }
}

#[test]
fn a_comment_of_one_line_and_no_comment_have_no_more_words() {
    for (path, src, name) in [
        ("a.ts", "/** Adds the tax. */\nfunction withTax() {}\n", "withTax"),
        ("a.ts", "function withTax() {}\n", "withTax"),
        ("a.py", "def with_tax():\n    \"\"\"Adds the tax.\"\"\"\n", "with_tax"),
        ("a.py", "def with_tax():\n    return 1\n", "with_tax"),
        ("a.go", "package a\n\n// Adds the tax.\nfunc withTax() {}\n", "withTax"),
        ("a.rs", "fn with_tax() {}\n", "with_tax"),
    ] {
        assert_eq!(named(path, src, name).prose, "", "{src}");
    }
}
