//! Receivers that are a variable of which no type is written, where their name is
//! also that of a field of a base class in C#, which is elsewhere. A variable of Go
//! that hides a package (`store.Open()` behind `store := stores[0]`) is found with
//! the other uses of the package ([`crate::go::PackageUses`]).

use super::{innermost, text, Definition, File, Tag};
use crate::facts::fact_site;
use crate::names::blocks;
use argus_core::{bound, fact, lang, FactSite, ParsedFile};
use std::collections::{HashMap, HashSet};

/// A `bound` fact for each of them. What has a `typed` fact needs none.
pub(super) fn receivers(
    file: &File,
    calls: &[&Tag],
    defs: &[Definition],
    ids: &[String],
    module_id: &str,
    parsed: &ParsedFile,
) -> Vec<FactSite> {
    let lang = file.grammar.lang;
    if lang != lang::CSHARP || !parsed.facts.iter().any(|f| f.kind == fact::INHERITS) {
        return Vec::new();
    }
    let Ok(src) = std::str::from_utf8(file.src) else {
        return Vec::new();
    };
    let asked: HashMap<usize, &str> = calls
        .iter()
        .filter_map(|t| text::first_name_before(&file.chained, t.name_range.start, file.grammar.calls))
        .filter_map(|r| Some((r.start, src.get(r)?)))
        .collect();
    let names = blocks::Calls {
        at: asked,
        defined: defs.iter().map(|d| d.name_start).collect(),
    };
    if !names.may_be_local(src, 0) {
        return Vec::new();
    }
    let found = blocks::local_calls(lang, file.tree.root_node(), file.of_nodes, &names);
    let mut local: Vec<usize> = found
        .into_iter()
        .filter(|(_, meaning)| *meaning == bound::VALUE)
        .map(|(at, _)| at)
        .collect();
    local.sort_unstable();
    let typed: HashSet<(&str, &str, i64)> = parsed
        .facts
        .iter()
        .filter(|f| f.kind == fact::TYPED)
        .map(|f| (f.symbol_id.as_str(), f.key.as_str(), f.line))
        .collect();
    let owners = innermost(defs, local.iter().copied());
    let values = local.iter().zip(owners).map(|(at, owner)| {
        let owner = owner.map_or(module_id, |o| ids[o].as_str());
        (owner, names.at[at], file.lines.line(*at))
    });
    values
        .filter(|value| !typed.contains(value))
        .map(|(owner, name, line)| {
            let lines = (line, line);
            fact_site(file.path, owner, fact::BOUND, name, bound::VALUE, lines, true)
        })
        .collect()
}
