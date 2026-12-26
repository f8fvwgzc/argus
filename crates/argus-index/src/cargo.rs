//! The crates that a `Cargo.toml` names in its lists of dependencies ([`fact::CRATES`]).

use crate::facts::{fact_about, fact_site};
use argus_core::{fact, FactSite};
use std::collections::BTreeMap;

const LISTS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Where a line stands.
enum At {
    /// `[dependencies]`: one crate in each line.
    List,
    /// `[dependencies.shop-core]`
    One(String),
    Elsewhere,
}

/// What the `Cargo.toml` at `path` with the symbol `module` says that its crate needs.
pub(crate) fn needs(path: &str, module: &str, text: &str) -> Option<FactSite> {
    let mut named: BTreeMap<String, String> = BTreeMap::new();
    let mut at = At::Elsewhere;
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            let header = header.rfind(']').map_or(header, |end| &header[..end]);
            at = match parts(header).as_slice() {
                [.., list] if LISTS.contains(list) => At::List,
                [.., list, one] if LISTS.contains(list) => {
                    named.entry(one.to_string()).or_default();
                    At::One(one.to_string())
                }
                _ => At::Elsewhere,
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else {
            continue;
        };
        match &at {
            At::List => {
                // `shop-core = { path = ".." }`, `shop-core.workspace = true`
                if let Some(name) = parts(key).first() {
                    let of_name = named.entry(name.to_string()).or_default();
                    if let Some(package) = package_in(value) {
                        *of_name = package.to_string();
                    }
                }
            }
            At::One(name) if key.trim() == "package" => {
                let package = value.split(['"', '\'']).nth(1).unwrap_or("");
                named.insert(name.clone(), package.to_string());
            }
            _ => {}
        }
    }
    if named.is_empty() {
        return None;
    }
    let said: Vec<String> = named
        .into_iter()
        .map(|(name, package)| match package.as_str() {
            "" => name,
            _ => format!("{name} = {package}"),
        })
        .collect();
    let site = fact_site(path, module, fact::CRATES, "", "", (1, 1), true);
    Some(fact_about(&said.join("\n"), site))
}

/// The names between the dots of a key: `target`, `cfg(unix)` and `dependencies`.
fn parts(key: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut quote = None;
    let mut start = 0;
    let mut take = |from: usize, to: usize| {
        let name = key[from..to].trim().trim_matches(['"', '\'', '[', ']']);
        found.extend(Some(name).filter(|name| !name.is_empty()));
    };
    for (i, c) in key.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '.') => {
                take(start, i);
                start = i + 1;
            }
            _ => {}
        }
    }
    take(start, key.len());
    found
}

/// The `shop-core` of `{ package = "shop-core", path = "../core" }`.
fn package_in(value: &str) -> Option<&str> {
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    value.match_indices("package").find_map(|(at, word)| {
        let behind = value[at + word.len()..].trim_start().strip_prefix('=')?.trim_start();
        let quote = behind.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let is_whole = !value[..at].ends_with(is_word);
        behind[1..].split(quote).next().filter(|_| is_whole)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Vec<String> {
        let fact = needs("core/Cargo.toml", "m", text);
        fact.map(|f| f.target.lines().map(str::to_string).collect())
            .unwrap_or_default()
    }

    #[test]
    fn the_crates_of_every_list_are_named_once() {
        let text = "[package]\nname = \"shop-core\"\nversion = \"1\"\n\n[dependencies]\nserde = \"1\"\n\
                    shop-db = { path = \"../db\" }\nshop-api.workspace = true\n# old = \"1\"\n\
                    tokio = { workspace = true, features = [\n    \"rt\",\n    \"macros\",\n] }\n\n\
                    [dev-dependencies]\nserde = \"1\"\n\"shop-tests\" = \"1\"\n\n\
                    [target.'cfg(target_os = \"macos\")'.dependencies]\nshop-mac = \"1\" # only there\n\n\
                    [features]\ndefault = [\"fast\"]\n";
        assert_eq!(
            said(text),
            ["serde", "shop-api", "shop-db", "shop-mac", "shop-tests", "tokio"]
        );
    }

    #[test]
    fn a_crate_can_be_called_differently_there() {
        let text = "[workspace.dependencies]\ncore = { version = \"1\", package = \"shop-core\" }\n\
                    [dependencies.db]\npath = \"../db\"\npackage = \"shop-db\"\n[dependencies.api]\npath = \"../api\"\n\
                    [build-dependencies]\nmy-package = { version = \"1\", default-package = \"x\" }\n";
        assert_eq!(said(text), ["api", "core = shop-core", "db = shop-db", "my-package"]);
    }

    #[test]
    fn settings_without_a_list_say_nothing() {
        assert_eq!(said("[package]\nname = \"shop\"\n"), [""; 0]);
        assert_eq!(said(""), [""; 0]);
        // Broken ones do no harm.
        said("[dependencies\nä = {package=\"\n[']\n=\n[[\"");
    }
}
