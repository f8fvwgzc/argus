//! Functions that are written more than once under one name, which the graph keeps
//! as one symbol ([`fact::DEFINITIONS`]): which of them a call runs is told by its
//! arguments, or by the system it is built for.

use crate::facts::fact_site;
use argus_core::{fact, kind, ParsedFile};
use std::collections::HashMap;

pub(crate) fn add(parsed: &mut ParsedFile) {
    let callable = parsed
        .symbols
        .iter()
        .filter(|s| s.kind == kind::FUNCTION || s.kind == kind::METHOD);
    let mut times: HashMap<&str, (usize, i64, &str)> = HashMap::new();
    for s in callable {
        let seen = times.entry(&s.id).or_insert((0, s.start_line, &s.file_path));
        seen.0 += 1;
    }
    let mut facts: Vec<_> = times
        .into_iter()
        .filter(|(_, (times, ..))| *times > 1)
        .map(|(id, (times, line, path))| {
            fact_site(path, id, fact::DEFINITIONS, &times.to_string(), "", (line, line), true)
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
            .map(|f| format!("{} {} {}", name(&f.symbol_id), f.line, f.key))
            .collect()
    }

    #[test]
    fn an_overload_is_noted_once_with_the_lines_of_the_first() {
        let java = "package shop;\nclass Store {\n  void put(int x) {}\n  void put(String x) {}\n  void put(long x) {}\n  void take() {}\n}\n";
        assert_eq!(definitions("shop/Store.java", java), ["shop.Store.Store.put 3 3"]);
        let one = "package shop;\nclass Store {\n  void put(int x) {}\n  void take() {}\n}\n";
        assert_eq!(definitions("shop/Store.java", one), Vec::<String>::new());
    }
}
