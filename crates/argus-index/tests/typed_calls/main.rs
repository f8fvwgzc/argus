//! Calls on a value whose type is written, from the source to the edge: several
//! classes have the method, and the one that is meant is told by its type.

mod components;
mod csharp;
mod fixtures;
mod given_back;
mod go;
mod handed_back;
mod imported_functions;
mod jvm;
mod kept;
mod objects;
mod outside;
mod python;
mod python_imports;
mod rust;
mod rust_paths;
mod script;
mod stores;
mod what_runs;
mod written_types;

use argus_core::{kind, EdgeType, ResolveInput, SymbolRec};

/// What the calls of one function lead to: `static Order.ship`, sorted.
fn calls(files: &[(&str, &str)], caller: &str) -> Vec<String> {
    links(files, caller, EdgeType::Calls)
}

/// The same for another kind of link.
fn links(files: &[(&str, &str)], caller: &str, kind: EdgeType) -> Vec<String> {
    let mut input = ResolveInput::default();
    for (path, text) in files {
        let parsed = argus_index::parse_file(path, "shop", text.as_bytes(), "h").unwrap();
        let parsed = parsed.unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols.into_iter().map(as_stored));
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
    }
    let last_names = |id: &str| {
        let symbol = input.symbols.iter().find(|s| s.id == id);
        let name = symbol.map_or(id, |s| s.qualified_name.as_str());
        let from = name.rmatch_indices('.').nth(1).map_or(0, |(at, _)| at + 1);
        name[from..].to_string()
    };
    let res = argus_resolve::resolve(&input);
    let edges = res.edges.iter().filter(|e| e.edge_type == kind);
    let mut found: Vec<String> = edges
        .filter(|e| last_names(&e.from) == caller)
        .map(|e| format!("{} {}", e.method, last_names(&e.to)))
        .collect();
    found.sort();
    found
}

/// The store gives the resolver the bodies of interfaces, of names for types and of
/// what names a crate only.
fn as_stored(mut s: SymbolRec) -> SymbolRec {
    let names_a_crate = s.file_path.ends_with("Cargo.toml") && matches!(s.name.as_str(), "package" | "lib");
    if s.kind != kind::INTERFACE && s.kind != kind::TYPE && !names_a_crate {
        s.body.clear();
    }
    s
}

/// The facts of a kind in one file, as `line name detail`.
fn facts(path: &str, text: &str, kind: &str) -> Vec<String> {
    let parsed = argus_index::parse_file(path, "shop", text.as_bytes(), "h")
        .unwrap()
        .unwrap();
    let of_kind = parsed.facts.iter().filter(|f| f.kind == kind);
    let mut found: Vec<String> = of_kind.map(|f| format!("{} {} {}", f.line, f.key, f.detail)).collect();
    found.sort();
    found
}
