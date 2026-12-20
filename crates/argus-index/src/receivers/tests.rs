//! Each rule with what a small file gives, and next to it the case in which
//! nothing may be said.

mod csharp;
mod go;

use argus_core::{fact, ParsedFile};

fn parse(path: &str, src: &str) -> ParsedFile {
    crate::parse_file(path, "shop", src.as_bytes(), "h").unwrap().unwrap()
}

/// `owner line: key = detail` for the facts of a kind, the owner without the
/// name of the file.
fn facts(path: &str, src: &str, kind: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let module = &parsed.symbols[0].qualified_name;
    let owner = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id).unwrap();
        let name = symbol.qualified_name.strip_prefix(module.as_str()).unwrap();
        name.trim_start_matches('.').to_string()
    };
    let of_kind = parsed.facts.iter().filter(|f| f.kind == kind);
    let mut found: Vec<(i64, String)> = of_kind
        .map(|f| {
            let said = format!("{} {}: {} = {}", owner(&f.symbol_id), f.line, f.key, f.detail);
            (f.line, said)
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, said)| said).collect()
}

/// `line: key = detail` of every `typed` fact.
fn typed(path: &str, src: &str) -> Vec<String> {
    let all = facts(path, src, fact::TYPED);
    all.iter()
        .map(|said| said.split_once(' ').unwrap().1.to_string())
        .collect()
}
