//! A type that is written in several places: a struct of Rust with `impl` blocks in other
//! files, a `partial class` of C#. Each place is a symbol of its own in the graph, and who
//! asks about the type means all of them.

use crate::members::is_type;
use crate::names::display_name;
use crate::traverse::holds_members;
use anyhow::Result;
use argus_core::{file_id, lang, Hit, NodeRec};
use argus_index::lang_of;
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// More symbols of the names in question than one question reads.
const MOST_PLACES: usize = 5_000;
/// Places that are named in a sentence.
const NAMED: usize = 3;
/// Languages in which a type can be written in several places.
const PARTED: [&str; 2] = [lang::RUST, lang::CSHARP];
/// Folders of a crate in which each file is a program of its own.
const APART: [&str; 3] = ["tests", "examples", "benches"];

/// `found` with one node for each type: without the places that belong to a type among
/// them. What is only one of those places stays when its type is not there.
pub(crate) fn one_of_each(store: &dyn GraphStore, mut found: Vec<NodeRec>) -> Result<Vec<NodeRec>> {
    if found.len() > 1 {
        let of = places(store, &found)?;
        found.retain(|n| !of.contains_key(&n.id));
    }
    Ok(found)
}

/// The other places in which the types among `nodes` are written, each once and by file.
/// For a block of Rust that is asked for itself there are none.
pub(crate) fn other_places(store: &dyn GraphStore, nodes: &[NodeRec]) -> Result<Vec<NodeRec>> {
    let types: Vec<&NodeRec> = nodes.iter().filter(|n| can_have_more(n)).collect();
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let names: BTreeSet<String> = types.iter().map(|n| n.name.clone()).collect();
    let all = store.symbols_named(&names.into_iter().collect::<Vec<_>>(), MOST_PLACES)?;
    let of = places(store, &all)?;
    // The type itself for each of its places, also for the first one of a `partial class`.
    let main = |id: &str| of.get(id).cloned().unwrap_or_else(|| id.to_string());
    let asked: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let wanted: HashSet<String> = types.iter().map(|n| main(&n.id)).collect();
    let belongs = |n: &NodeRec| wanted.contains(&main(&n.id)) && !asked.contains(n.id.as_str());
    Ok(all.into_iter().filter(belongs).collect())
}

/// [`other_places`] of each of `nodes` by itself, with one read for all of a name.
pub(crate) fn other_places_of_each(store: &dyn GraphStore, nodes: &[NodeRec]) -> Result<Vec<Vec<NodeRec>>> {
    let mut found = vec![Vec::new(); nodes.len()];
    let mut of_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, n) in nodes.iter().enumerate().filter(|(_, n)| can_have_more(n)) {
        of_name.entry(&n.name).or_default().push(i);
    }
    for (name, nodes_of_name) in of_name {
        let all = store.symbols_named(&[name.to_string()], MOST_PLACES)?;
        let of = places(store, &all)?;
        let main = |id: &str| of.get(id).cloned().unwrap_or_else(|| id.to_string());
        let mut of_type: HashMap<String, Vec<&NodeRec>> = HashMap::new();
        for n in &all {
            of_type.entry(main(&n.id)).or_default().push(n);
        }
        for i in nodes_of_name {
            let places = of_type.get(&main(&nodes[i].id)).into_iter().flatten();
            found[i] = places.filter(|n| n.id != nodes[i].id).map(|n| (*n).clone()).collect();
        }
    }
    Ok(found)
}

/// "It is also written in 2 other files: a.rs:3 and b.rs:7." Nothing for a type that
/// stands in one place.
pub fn also_written_in(store: &dyn GraphStore, node: &NodeRec) -> Result<Option<String>> {
    let others = other_places(store, std::slice::from_ref(node))?;
    let others: Vec<&NodeRec> = others.iter().collect();
    Ok((!others.is_empty()).then(|| written_in(node, &others, NAMED)))
}

/// `types` are what a pack starts from. Says of each type that is written in several places
/// where the rest of it is, with `most` places by name.
pub(crate) fn where_the_rest_is(store: &dyn GraphStore, types: &[&NodeRec], most: usize) -> Result<Vec<String>> {
    let shown: HashSet<&str> = types.iter().map(|n| n.id.as_str()).collect();
    let types: Vec<&NodeRec> = types.iter().copied().filter(|n| can_be_a_place(n)).collect();
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let names: BTreeSet<String> = types.iter().map(|n| n.name.clone()).collect();
    let all = store.symbols_named(&names.into_iter().collect::<Vec<_>>(), MOST_PLACES)?;
    let of = places(store, &all)?;
    let itself = |n: &NodeRec| of.get(&n.id).unwrap_or(&n.id).clone();
    let mut told: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for n in types {
        let whole = itself(n);
        if !told.insert(whole.clone()) {
            continue;
        }
        let is_other = |o: &&NodeRec| itself(o) == whole && !shown.contains(o.id.as_str());
        let mut others: Vec<&NodeRec> = all.iter().filter(is_other).collect();
        match others.iter().position(|o| o.id == whole) {
            Some(at) => {
                let itself = others.remove(at);
                let files: BTreeSet<&str> = others.iter().map(|o| o.file_path.as_str()).collect();
                let more = match files.len() {
                    0 => String::new(),
                    1 => ", and 1 more file has code of it".to_string(),
                    n => format!(", and {n} more files have code of it"),
                };
                let place = format!("{}:{}", itself.file_path, itself.start_line);
                out.push(format!("`{}` is defined in {place}{more}.", display_name(n)));
            }
            None if !others.is_empty() => out.push(written_in(n, &others, most)),
            None => {}
        }
    }
    Ok(out)
}

/// "`Store` is also written in 2 other files: a.rs:3 and b.rs:7."
fn written_in(node: &NodeRec, others: &[&NodeRec], most: usize) -> String {
    let files: BTreeSet<&str> = others.iter().map(|n| n.file_path.as_str()).collect();
    let files = match files.len() {
        1 => "1 other file".to_string(),
        n => format!("{n} other files"),
    };
    let mut named: Vec<String> = others
        .iter()
        .take(most)
        .map(|n| format!("{}:{}", n.file_path, n.start_line))
        .collect();
    let more = others.len().saturating_sub(most);
    if more > 0 {
        named.push(format!("{more} more"));
    }
    let last = named.pop().unwrap_or_default();
    let list = match named.is_empty() {
        true => last,
        false => format!("{} and {last}", named.join(", ")),
    };
    format!("`{}` is also written in {files}: {list}.", display_name(node))
}

/// The id of a place -> the id of the type it belongs to, for those of `hits` that are such a
/// place of a type which is among them too.
pub(crate) fn places_among(store: &dyn GraphStore, hits: &[Hit]) -> Result<HashMap<String, String>> {
    let has_places = |h: &&Hit| is_type(&h.kind) && PARTED.contains(&lang_of(&h.file_path).unwrap_or(""));
    let ids: Vec<String> = hits.iter().filter(has_places).map(|h| h.id.clone()).collect();
    match ids.len() {
        0 | 1 => Ok(HashMap::new()),
        _ => places(store, &store.nodes(&ids)?),
    }
}

/// The id of a place -> the id of the type it belongs to, for all of `all` that are such a
/// place. The type itself is not in it.
fn places(store: &dyn GraphStore, all: &[NodeRec]) -> Result<HashMap<String, String>> {
    let mut of = HashMap::new();
    let of_language = |wanted: &str| -> Vec<&NodeRec> {
        let types = all.iter().filter(|n| holds_members(n));
        types.filter(|n| lang_of(&n.file_path) == Some(wanted)).collect()
    };
    let mut partial: BTreeMap<String, Vec<&NodeRec>> = BTreeMap::new();
    for n in of_language(lang::CSHARP).into_iter().filter(|n| is_partial(n)) {
        partial.entry(full_name(n)).or_default().push(n);
    }
    for parts in partial.values_mut() {
        // `Cart.cs` before `Cart.More.cs`.
        parts.sort_by_key(|n| (n.file_path.len(), &n.file_path, n.start_line));
        let (first, others) = parts.split_first().expect("no group is empty");
        of.extend(others.iter().map(|n| (n.id.clone(), first.id.clone())));
    }
    let of_rust = of_language(lang::RUST);
    if of_rust.iter().any(|n| is_block(n)) && of_rust.iter().any(|n| !is_block(n)) {
        let crates = crates_of(store, &of_rust)?;
        let mut types: BTreeMap<(&str, &str), Vec<&NodeRec>> = BTreeMap::new();
        for (n, of_crate) in of_rust.iter().zip(&crates) {
            types.entry((of_crate, &n.name)).or_default().push(n);
        }
        for same in types.values() {
            let mut whole = same.iter().filter(|n| !is_block(n));
            // Of two types of one name in a crate it is not known which one a block is for.
            if let (Some(only), None) = (whole.next(), whole.next()) {
                let blocks = same.iter().filter(|n| is_block(n) && !is_for_any(n));
                of.extend(blocks.map(|n| (n.id.clone(), only.id.clone())));
            }
        }
    }
    Ok(of)
}

/// Whether this can be one of several places of a type, or the type itself.
fn can_be_a_place(n: &NodeRec) -> bool {
    can_have_more(n) || holds_members(n) && lang_of(&n.file_path) == Some(lang::RUST) && !is_for_any(n)
}

/// Whether a type can be written in more than one place, and this is not a block of it.
fn can_have_more(n: &NodeRec) -> bool {
    holds_members(n)
        && match lang_of(&n.file_path) {
            Some(lang::RUST) => !is_block(n),
            Some(lang::CSHARP) => is_partial(n),
            _ => false,
        }
}

/// The crate that each of these files of Rust is in, by the nearest `Cargo.toml` above it.
fn crates_of(store: &dyn GraphStore, nodes: &[&NodeRec]) -> Result<Vec<String>> {
    let above = |path: &str| -> Vec<String> {
        let folders = path.match_indices('/').map(|(at, _)| path[..=at].to_string());
        std::iter::once(String::new()).chain(folders).collect()
    };
    let folders: BTreeSet<String> = nodes.iter().flat_map(|n| above(&n.file_path)).collect();
    let manifest = |folder: &str| file_id(&format!("{folder}Cargo.toml"));
    let asked: Vec<String> = folders.iter().map(|folder| manifest(folder)).collect();
    let there: HashSet<String> = store.nodes(&asked)?.into_iter().map(|n| n.id).collect();
    let of = |n: &&NodeRec| {
        let path = n.file_path.as_str();
        let mut folders = above(path).into_iter().rev();
        let folder = folders
            .find(|folder| there.contains(&manifest(folder)))
            .unwrap_or_default();
        let inside = path[folder.len()..].split('/').next().unwrap_or("");
        match APART.contains(&inside) {
            true => format!("{folder}{inside}"),
            false => folder,
        }
    };
    Ok(nodes.iter().map(of).collect())
}

/// A block of Rust that adds methods to a type which its file does not define.
fn is_block(n: &NodeRec) -> bool {
    n.signature.starts_with("impl") || n.signature.starts_with("unsafe impl")
}

/// `impl<T: Display> Label for T`: the name is that of no type, but stands for every one.
fn is_for_any(n: &NodeRec) -> bool {
    let list = n.signature.split_once("impl<").map_or("", |(_, list)| list);
    let given = list.split(['<', '>', ',', ':']).map(str::trim);
    n.signature.contains(" for ") && given.take_while(|g| !g.contains(" for ")).any(|given| given == n.name)
}

fn is_partial(n: &NodeRec) -> bool {
    n.signature.split_whitespace().any(|word| word == "partial")
}

/// `Shop.A.Cart` of a class in `A/Cart.More.cs`: its name with its namespace, which is the
/// same in every file.
fn full_name(n: &NodeRec) -> String {
    let file = n.file_path.trim_end_matches(".cs").replace('/', ".");
    let inside = n.qualified_name.strip_prefix(&file).unwrap_or(&n.qualified_name);
    format!("{} {}", n.kind, inside.trim_start_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::{kind, NodeLabel};

    fn node(path: &str, signature: &str, name: &str) -> NodeRec {
        NodeRec {
            file_path: path.to_string(),
            signature: signature.to_string(),
            ..NodeRec::bare("", NodeLabel::Symbol, name, name, kind::CLASS)
        }
    }

    #[test]
    fn a_block_for_every_type_belongs_to_none() {
        let is_for_any = |signature: &str, name: &str| is_for_any(&node("a.rs", signature, name));
        assert!(is_for_any("impl<T: Display> Label for T", "T"));
        assert!(is_for_any("impl<F, T> Run<T> for F where F: Fn() -> T", "F"));
        assert!(!is_for_any("impl<T> From<T> for Store", "Store"));
        assert!(!is_for_any("impl Display for Store", "Store"));
        assert!(!is_for_any("impl<S> Shelf<S>", "Shelf"));
    }

    #[test]
    fn a_class_of_csharp_has_the_same_name_in_each_file() {
        let of = |path: &str, qualified_name: &str| {
            full_name(&NodeRec {
                qualified_name: qualified_name.to_string(),
                ..node(path, "public partial class Cart", "Cart")
            })
        };
        assert_eq!(of("A/Cart.More.cs", "A.Cart.More.Shop.A.Cart"), "class Shop.A.Cart");
        assert_eq!(of("A/Cart.cs", "A.Cart.Shop.A.Cart"), "class Shop.A.Cart");
        assert_ne!(of("B/Cart.cs", "B.Cart.Shop.B.Cart"), "class Shop.A.Cart");
    }
}
