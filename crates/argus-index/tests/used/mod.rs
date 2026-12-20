//! Which function uses which table, over several files.

use argus_core::{EdgeType, ResolveInput};

/// `r table symbol` for every table a function uses, `?` in front of a guess.
pub fn used(files: &[(&str, &str)]) -> Vec<String> {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let parsed = argus_index::parse_file(path, "svc", src.as_bytes(), "h")
            .unwrap()
            .unwrap();
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let found = argus_resolve::resolve(&input);
    let mut out = Vec::new();
    for e in &found.edges {
        let how = match e.edge_type {
            EdgeType::ReadsFrom => "r",
            EdgeType::WritesTo => "w",
            _ => continue,
        };
        let by = input.symbols.iter().find(|s| s.id == e.from).expect("a symbol");
        let table = found.nodes.iter().find(|n| n.id == e.to).expect("a table");
        if by.kind == "function" || by.kind == "method" {
            let guess = if e.method == "static" { "" } else { "?" };
            out.push(format!("{guess}{how} {} {}", table.name, by.name));
        }
    }
    out.sort();
    out
}
