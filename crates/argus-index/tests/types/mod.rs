//! What a file says of types, written out for the tests.

use argus_core::{fact, ParsedFile};

pub fn parse(path: &str, src: &str) -> ParsedFile {
    argus_index::parse_file(path, "shop", src.as_bytes(), "h")
        .expect("the file is read")
        .expect("the language is known")
}

/// The facts of one kind as `symbol:line key = detail`, in the order of the lines, and
/// behind it the path of what comes from another crate.
pub fn facts(path: &str, src: &str, kind: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id).expect("a symbol");
        symbol.name.clone()
    };
    let mut found: Vec<(i64, String)> = parsed
        .facts
        .iter()
        .filter(|f| f.kind == kind)
        .map(|f| {
            assert!(f.literal && f.end_line == f.line);
            let from = match f.target.as_str() {
                "" => String::new(),
                path => format!(" from {path}"),
            };
            let symbol = name(&f.symbol_id);
            (f.line, format!("{symbol}:{} {} = {}{from}", f.line, f.key, f.detail))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, said)| said).collect()
}

pub fn receivers(path: &str, src: &str) -> Vec<String> {
    facts(path, src, fact::TYPED)
}

pub fn fields(path: &str, src: &str) -> Vec<String> {
    facts(path, src, fact::FIELD)
}

/// `symbol:line type = what is around it`
pub fn returns(path: &str, src: &str) -> Vec<String> {
    facts(path, src, fact::RETURNS)
}
