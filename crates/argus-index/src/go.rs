//! What a Go file imports, and what `go.mod` says about where the path of an
//! import starts. Both are import sites: the resolver finds the folder of a
//! package with the two of them together.
//!
//! | file     | `module`             | `name`    | `alias`                                |
//! |----------|----------------------|-----------|----------------------------------------|
//! | `*.go`   | the path             | `*`       | the name that is written, `.` or `_`   |
//! | `*.go`   | the path             |           | the name the path suggests             |
//! | `*.go`   | its own package      | `package` | `_`                                    |
//! | `go.mod` | the path it gives    | `module`  |                                        |
//! | `go.mod` | the path it replaces | `replace` | the folder, "" for another repository  |

use crate::stacks::go_package_name;
use argus_core::go::{MODULE, PACKAGE, REPLACE};
use argus_core::{stable_id, ImportSite};

fn site(file: &str, module: &str, name: &str, alias: &str) -> ImportSite {
    ImportSite {
        id: stable_id(&["import", file, module, name, alias]),
        file_path: file.to_string(),
        module: module.to_string(),
        name: name.to_string(),
        alias: alias.to_string(),
    }
}

/// A piece of the head of a file, where its imports are.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Piece<'s> {
    Word(&'s str),
    Text(&'s str),
    Sign(char),
}

/// The pieces of `src` from `at` on, without spaces and comments.
struct Pieces<'s> {
    src: &'s str,
    at: usize,
}

impl<'s> Iterator for Pieces<'s> {
    type Item = Piece<'s>;

    fn next(&mut self) -> Option<Piece<'s>> {
        loop {
            let rest = &self.src[self.at..];
            let skipped = match rest {
                _ if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
                _ if rest.starts_with("/*") => rest.find("*/").map_or(rest.len(), |end| end + 2),
                _ => {
                    rest.len()
                        - rest
                            .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                            .len()
                }
            };
            if skipped == 0 {
                break;
            }
            self.at += skipped;
        }
        let rest = &self.src[self.at..];
        let first = rest.chars().next()?;
        let in_word = |c: char| c.is_alphanumeric() || c == '_';
        let (piece, length) = match first {
            '"' | '`' => {
                let text = rest[1..].split(first).next().unwrap_or("");
                (Piece::Text(text), (text.len() + 2).min(rest.len()))
            }
            c if in_word(c) => {
                let word = rest.split(|c: char| !in_word(c)).next().unwrap_or(rest);
                (Piece::Word(word), word.len())
            }
            c => (Piece::Sign(c), c.len_utf8()),
        };
        self.at += length;
        Some(piece)
    }
}

/// The imports of a file, and the byte at which its own code starts.
pub(crate) fn imports(path: &str, src: &str) -> (Vec<ImportSite>, usize) {
    let mut pieces = Pieces { src, at: 0 };
    let mut found = Vec::new();
    loop {
        let start = pieces.at;
        match pieces.next() {
            Some(Piece::Word("package")) => {
                if let Some(Piece::Word(own)) = pieces.next() {
                    found.push(site(path, own, PACKAGE, "_"));
                }
            }
            Some(Piece::Word("import")) => {
                let mut open = false;
                let mut alias = None;
                for piece in pieces.by_ref() {
                    match piece {
                        Piece::Sign('(') => open = true,
                        Piece::Sign(')') => break,
                        Piece::Sign('.') => alias = Some("."),
                        Piece::Word(word) => alias = Some(word),
                        Piece::Sign(_) => {}
                        Piece::Text(package) => {
                            found.push(match alias.take() {
                                Some(written) => site(path, package, "*", written),
                                None => site(path, package, "", go_package_name(package)),
                            });
                            if !open {
                                break;
                            }
                        }
                    }
                }
            }
            Some(Piece::Sign(';')) => {}
            // Imports stand before everything else.
            _ => return (found, start),
        }
    }
}

/// What `go.mod` says: the path of the module, and what is taken from elsewhere.
pub(crate) fn module_sites(path: &str, text: &str) -> Vec<ImportSite> {
    let mut found = Vec::new();
    let mut block = "";
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or(line).trim();
        if line == ")" {
            block = "";
            continue;
        }
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if rest == "(" {
            block = word;
            continue;
        }
        let (directive, said) = if block.is_empty() { (word, rest) } else { (block, line) };
        let first = |said: &str| {
            let word = said.split_whitespace().next().unwrap_or("");
            word.trim_matches(['"', '`']).to_string()
        };
        match directive {
            "module" if !said.is_empty() => found.push(site(path, &first(said), MODULE, "")),
            "replace" => {
                let Some((old, new)) = said.split_once("=>") else {
                    continue;
                };
                let new = first(new);
                // Only a folder is written like this; anything else is a module path.
                let folder = new.starts_with("./") || new.starts_with("../") || new == "." || new == "..";
                found.push(site(path, &first(old), REPLACE, if folder { &new } else { "" }));
            }
            _ => {}
        }
    }
    found
}

/// Where a file uses the packages it imports.
#[derive(Default)]
pub(crate) struct PackageUses<'s> {
    /// The byte at which the code behind the imports starts.
    pub code: usize,
    /// The byte of each name that stands before a dot, and the name.
    pub at: Vec<(usize, &'s str)>,
}

impl<'s> PackageUses<'s> {
    /// Every word before a dot that is one of `names`. Whether a variable hides the
    /// package there is for the scopes to say.
    pub fn of(src: &'s str, code: usize, names: &[&str]) -> PackageUses<'s> {
        let mut found = Vec::new();
        let in_word = |c: char| c.is_alphanumeric() || c == '_';
        for (dot, _) in src[code..].match_indices('.') {
            let before = src[code..code + dot].trim_end();
            let word = before.rsplit(|c| !in_word(c)).next().unwrap_or("");
            let start = code + before.len() - word.len();
            let is_member = src[code..start].trim_end().ends_with('.');
            if names.contains(&word) && !is_member {
                found.push((start, word));
            }
        }
        PackageUses { code, at: found }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(sites: Vec<ImportSite>) -> Vec<(String, String, String)> {
        sites.into_iter().map(|s| (s.module, s.name, s.alias)).collect()
    }

    #[test]
    fn every_way_to_import_is_read_and_nothing_below() {
        let src = "// Copyright\n/* import \"no\" */\n//go:build linux\n\npackage cart // the cart\n\nimport \"fmt\"\n\
                   import (\n\tm \"example.com/shop/money\"\n\t. \"example.com/shop/tax\" // rates\n\t_ \"example.com/shop/seed\"\n\
                   \t\"example.com/shop/v2\"; \"gopkg.in/yaml.v3\"\n\t`example.com/raw`\n)\n\n\
                   var names = []string{\n\t\"example.com/no\",\n}\n\nfunc f() { import_(\"no\") }\n";
        let (sites, code) = imports("cart/cart.go", src);
        let want = [
            ("cart", "package", "_"),
            ("fmt", "", "fmt"),
            ("example.com/shop/money", "*", "m"),
            ("example.com/shop/tax", "*", "."),
            ("example.com/shop/seed", "*", "_"),
            ("example.com/shop/v2", "", "shop"),
            ("gopkg.in/yaml.v3", "", "yaml"),
            ("example.com/raw", "", "raw"),
        ];
        assert_eq!(
            read(sites),
            want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        );
        assert!(src[code..].trim_start().starts_with("var names"));
        for broken in [
            "",
            "package",
            "package a\nimport",
            "package a\nimport (\"x",
            "\u{feff}package a",
        ] {
            imports("a.go", broken);
        }
    }

    #[test]
    fn a_commented_import_is_none_and_a_version_is_no_name() {
        let text = "package web\n\nimport \"fmt\"\nimport (\n\t\"shop/store\"\n\t// \"shop/old\"\n\tdb \"shop/database\"\n\t. \"shop/dsl\"\n\t_ \"shop/driver\"\n\t\"gopkg.in/yaml.v3\"\n\t\"github.com/a/router/v5\"\n)\n\nvar a = \"import\"\n";
        let want = [
            ("web", "package", "_"),
            ("fmt", "", "fmt"),
            ("shop/store", "", "store"),
            ("shop/database", "*", "db"),
            ("shop/dsl", "*", "."),
            ("shop/driver", "*", "_"),
            ("gopkg.in/yaml.v3", "", "yaml"),
            ("github.com/a/router/v5", "", "router"),
        ];
        assert_eq!(
            read(imports("web/web.go", text).0),
            want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        );
    }

    #[test]
    fn a_go_mod_gives_its_path_and_its_replacements() {
        let text = "// the shop\nmodule example.com/shop // v1\n\ngo 1.22\n\nrequire (\n\texample.com/a v1.0.0\n)\n\n\
                    replace example.com/tax => ../tax\nreplace (\n\t\"example.com/b\" v1.2.0 => ./third/b\n\
                    \texample.com/c => example.com/fork v0.1.0\n)\n";
        let want = [
            ("example.com/shop", "module", ""),
            ("example.com/tax", "replace", "../tax"),
            ("example.com/b", "replace", "./third/b"),
            ("example.com/c", "replace", ""),
        ];
        assert_eq!(
            read(module_sites("go.mod", text)),
            want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        );
    }

    #[test]
    fn a_package_is_used_where_it_stands_before_a_dot() {
        let src = "package a\nfunc f() { tax.Rate(); s.tax.Rate(); tax .Zero(); syntax.Rate(); tax() }\n";
        let at = |found: Vec<(usize, &str)>| found.into_iter().map(|(at, _)| at).collect::<Vec<_>>();
        let first = src.find("tax").unwrap();
        let spaced = src.find("tax .").unwrap();
        assert_eq!(at(PackageUses::of(src, 10, &["tax"]).at), [first, spaced]);
    }
}
