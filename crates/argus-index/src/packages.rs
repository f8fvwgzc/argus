//! The package a file is in and what it names of others: Java, Kotlin and C#. Those
//! of Go are read in [`crate::go`], with what `go.mod` says.
//!
//! An import of these languages loads nothing. It says which `Order` is meant, so
//! it is kept for the names of types; [`ImportSite`] says how it is written down.
//!
//! These lines have one form and stand in front of the code, so they are read as
//! lines, without a syntax tree.

use argus_core::{lang, stable_id, ImportSite};

/// The import sites of one file. None for another language.
pub(crate) fn imports(path: &str, lang: &str, text: &str) -> Vec<ImportSite> {
    let found = match lang {
        lang::JAVA | lang::KOTLIN => of_jvm(text),
        lang::CSHARP => of_csharp(text),
        _ => return Vec::new(),
    };
    let site = |(module, name, alias): (&str, &str, &str)| ImportSite {
        id: stable_id(&["import", path, module, name, alias]),
        file_path: path.to_string(),
        module: module.to_string(),
        name: name.to_string(),
        alias: alias.to_string(),
    };
    found.into_iter().map(site).collect()
}

/// The lines of a file without what stands in comments.
fn code(text: &str) -> impl Iterator<Item = &str> {
    let mut in_comment = false;
    // Visual Studio writes a byte order mark in front of the first line.
    text.trim_start_matches('\u{feff}').lines().filter_map(move |line| {
        let mut line = line.trim();
        if in_comment {
            line = line.split_once("*/")?.1.trim();
            in_comment = false;
        }
        if let Some(rest) = line.strip_prefix("/*") {
            match rest.split_once("*/") {
                Some((_, behind)) => line = behind.trim(),
                None => {
                    in_comment = true;
                    return None;
                }
            }
        }
        // A comment that starts behind the code goes on in the next lines.
        if let Some((before, comment)) = line.split_once(" /*") {
            in_comment = !comment.contains("*/");
            line = before.trim_end();
        }
        let line = match line.starts_with("//") {
            true => return None,
            false => line.split(" //").next().unwrap_or(line),
        };
        Some(line.trim_end_matches(';').trim_end())
    })
}

/// `name` without what `word` stands in front of it.
fn behind<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(word)?;
    rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
}

/// A name with points: `shop.model.Order`. Kotlin can write a part as `` `in` ``.
fn is_name(written: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '`');
    !written.is_empty() && written.chars().all(is_part)
}

/// The package comes first, "" for a file that names none.
fn of_jvm(text: &str) -> Vec<(&str, &str, &str)> {
    let mut package = "";
    let mut found = vec![("", "", "")];
    for line in code(text) {
        if let Some(written) = behind(line, "package").filter(|w| is_name(w)) {
            package = written;
        } else if let Some(written) = behind(line, "import") {
            let (written, all) = match behind(written, "static") {
                Some(written) => (written, "static"),
                None => (written, "*"),
            };
            let (written, renamed) = match written.split_once(" as ") {
                Some((written, renamed)) => (written.trim_end(), Some(renamed.trim())),
                None => (written, None),
            };
            let Some((module, name)) = written.rsplit_once('.').filter(|(m, _)| is_name(m)) else {
                continue;
            };
            match name {
                "*" => found.push((module, "*", all)),
                name if is_name(name) => found.push((module, name, renamed.unwrap_or(name))),
                _ => {}
            }
        }
    }
    found[0].0 = package;
    found
}

/// `using var file = open();` in a function is no `using` of a namespace.
fn of_csharp(text: &str) -> Vec<(&str, &str, &str)> {
    let mut found = Vec::new();
    // Whether the lines stand in a namespace, or below `namespace Shop.Web;`.
    let mut everything = "*";
    for whole in code(text) {
        if behind(whole, "namespace").is_some() {
            everything = "namespace";
        }
        let (line, alias) = match behind(whole, "global") {
            Some(rest) => (rest, "global"),
            None => (whole, everything),
        };
        let Some(written) = behind(line, "using") else { continue };
        let (written, alias) = match (behind(written, "static"), alias) {
            (Some(class), "global") => (class, "global static"),
            (Some(class), _) => (class, "static"),
            (None, alias) => (written, alias),
        };
        if let Some((name, stands_for)) = written.split_once('=') {
            let stands_for = stands_for.trim().trim_start_matches("global::");
            if let Some((namespace, last)) = stands_for.rsplit_once('.').filter(|_| is_name(stands_for)) {
                if is_name(name.trim()) {
                    // Every file of the project has the name of `global using Bought = ..`.
                    let written = whole.split('=').next().filter(|_| alias == "global");
                    found.push((namespace, last, written.unwrap_or(name).trim()));
                }
            }
        } else if let Some(namespace) = Some(written).filter(|w| is_name(w)) {
            found.push((namespace.trim_start_matches("global::"), "*", alias));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lang: &str, text: &str) -> Vec<(String, String, String)> {
        let sites = imports("a", lang, text).into_iter();
        sites.map(|s| (s.module, s.name, s.alias)).collect()
    }

    fn rows(rows: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        let text = |s: &str| s.to_string();
        rows.iter().map(|(a, b, c)| (text(a), text(b), text(c))).collect()
    }

    #[test]
    fn java_names_its_package_and_classes() {
        let text = "/* import old.Order; */\n/**\n * import older.Order;\n import oldest.Order;\n */\npackage shop.web; // the web\n\nimport java.util.*;\nimport shop.model.Order;\nimport static shop.Tools.make;\nimport static shop.Money.*;\n\nclass A { String importer = \"import a.B\"; }";
        assert_eq!(
            read(lang::JAVA, text),
            rows(&[
                ("shop.web", "", ""),
                ("java.util", "*", "*"),
                ("shop.model", "Order", "Order"),
                ("shop.Tools", "make", "make"),
                ("shop.Money", "*", "static"),
            ])
        );
        assert_eq!(read(lang::JAVA, "class A {}"), rows(&[("", "", "")]));
    }

    #[test]
    fn kotlin_renames_what_it_imports() {
        let text = "package shop\nimport shop.model.Order as Bought\nimport shop.web.*\nfun important() {}";
        assert_eq!(
            read(lang::KOTLIN, text),
            rows(&[
                ("shop", "", ""),
                ("shop.model", "Order", "Bought"),
                ("shop.web", "*", "*")
            ])
        );
    }

    #[test]
    fn csharp_names_namespaces_and_no_resource() {
        let text = "global using Shop.Core;\nglobal using static Shop.Checks;\nglobal using Sold = Shop.Models.Order;\nusing System;\nusing static Shop.Tools;\nusing Bought = Shop.Models.Order;\nclass A { void F() {\n using var file = Open();\n using (file) {}\n} }";
        assert_eq!(
            read(lang::CSHARP, text),
            rows(&[
                ("Shop.Core", "*", "global"),
                ("Shop.Checks", "*", "global static"),
                ("Shop.Models", "Order", "global using Sold"),
                ("System", "*", "*"),
                ("Shop.Tools", "*", "static"),
                ("Shop.Models", "Order", "Bought"),
            ])
        );
    }

    #[test]
    fn csharp_says_which_using_stands_in_a_namespace() {
        for text in [
            "using Shop.Core;\nnamespace Shop.Web\n{\n    using Shop.Models;\n    class A {}\n}",
            "using Shop.Core;\nnamespace Shop.Web;\nusing Shop.Models;\nclass A {}",
        ] {
            let found = rows(&[("Shop.Core", "*", "*"), ("Shop.Models", "*", "namespace")]);
            assert_eq!(read(lang::CSHARP, text), found, "{text}");
        }
    }

    #[test]
    fn a_byte_order_mark_hides_no_first_line() {
        let found = read(lang::CSHARP, "\u{feff}using Shop.Models;\nclass A {}");
        assert_eq!(found, rows(&[("Shop.Models", "*", "*")]));
    }
}
