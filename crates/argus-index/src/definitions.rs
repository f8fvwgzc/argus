//! Functions that are written more than once under one name, which the graph keeps
//! as one symbol ([`fact::DEFINITIONS`]): which of them a call runs is told by its
//! arguments, or by the system it is built for.

use crate::facts::fact_site;
use argus_core::{fact, kind, ParsedFile, SymbolRec};
use std::collections::HashMap;

/// Further definitions of one name whose lines are kept.
const MOST_LINES: usize = 20;

pub(crate) fn add(parsed: &mut ParsedFile) {
    let callable = parsed
        .symbols
        .iter()
        .filter(|s| s.kind == kind::FUNCTION || s.kind == kind::METHOD);
    let mut defined: HashMap<&str, Vec<&SymbolRec>> = HashMap::new();
    for s in callable {
        defined.entry(&s.id).or_default().push(s);
    }
    let lines = |s: &&SymbolRec| format!("{}-{}", s.start_line, s.end_line);
    let mut facts: Vec<_> = defined
        .into_iter()
        .filter(|(_, all)| all.len() > 1)
        .map(|(id, all)| {
            let (path, line) = (&all[0].file_path, all[0].start_line);
            let others: Vec<String> = all[1..].iter().take(MOST_LINES).map(lines).collect();
            let (times, others) = (all.len().to_string(), others.join(" "));
            fact_site(path, id, fact::DEFINITIONS, &times, &others, (line, line), true)
        })
        .collect();
    facts.sort_by(|a, b| (a.line, &a.id).cmp(&(b.line, &b.id)));
    parsed.facts.extend(facts);
}

#[cfg(test)]
mod tests {
    use argus_core::fact;

    fn definitions(path: &str, text: &str) -> Vec<String> {
        let parsed = crate::parse_file(path, "shop", text.as_bytes(), "h").unwrap().unwrap();
        let of_kind = parsed.facts.iter().filter(|f| f.kind == fact::DEFINITIONS);
        let name = |id: &str| {
            let symbol = parsed.symbols.iter().find(|s| s.id == id);
            symbol.map_or(String::new(), |s| s.qualified_name.clone())
        };
        of_kind
            .map(|f| format!("{} {} {}: {}", name(&f.symbol_id), f.line, f.key, f.detail))
            .collect()
    }

    #[test]
    fn an_overload_is_noted_once_with_the_lines_of_the_others() {
        let java = "package shop;\nclass Store {\n  void put(int x) {}\n  void put(String x) {}\n  void put(long x) {\n    take();\n  }\n  void take() {}\n}\n";
        assert_eq!(
            definitions("shop/Store.java", java),
            ["shop.Store.Store.put 3 3: 4-4 5-7"]
        );
        let one = "package shop;\nclass Store {\n  void put(int x) {}\n  void take() {}\n}\n";
        assert_eq!(definitions("shop/Store.java", one), Vec::<String>::new());
    }
}
