//! Components under the names that a template has for them: `<base-button>` is `BaseButton`,
//! and in a project of Nuxt `<MediaCard>` is `components/media/Card.vue`.

use crate::members::hit;
use anyhow::Result;
use argus_core::{fact, lang, store, Hit, NodeRec};
use argus_index::lang_of;
use argus_resolve::NuxtNames;
use argus_store::GraphStore;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// Tags that are looked at, for all names together.
const MOST_TAGS: usize = 5000;

fn is_of_vue(path: &str) -> bool {
    lang_of(path) == Some(lang::VUE)
}

/// The components of a graph, for a search by their tags. What it needs is read once, and
/// only when something is asked for that can be a tag.
#[derive(Default)]
pub(crate) struct ByTag {
    read: OnceCell<Known>,
}

struct Known {
    /// The id and the file of each component of Vue.
    components: Vec<(String, String)>,
    names: NuxtNames,
}

impl Known {
    fn read(graph: &dyn GraphStore) -> Result<Known> {
        let stores = graph.facts_of_kind(fact::STORE)?.into_iter();
        let components = stores.filter(|f| f.key == store::COMPONENT && is_of_vue(&f.file_path));
        let components: Vec<(String, String)> = components.map(|f| (f.symbol_id, f.file_path)).collect();
        let modules = match components.is_empty() {
            true => Vec::new(),
            false => graph.facts_of_kind(fact::MODULES)?,
        };
        Ok(Known {
            components,
            names: NuxtNames::new(&modules),
        })
    }
}

impl ByTag {
    /// The components that a template can mean by `tag`. For a name that no symbol has.
    pub fn called(&self, graph: &dyn GraphStore, tag: &str) -> Result<Vec<NodeRec>> {
        let Some(name) = in_code(tag) else {
            return Ok(Vec::new());
        };
        let known = match self.read.get() {
            Some(known) => known,
            None => {
                let read = Known::read(graph)?;
                self.read.get_or_init(|| read)
            }
        };
        if known.components.is_empty() {
            return Ok(Vec::new());
        }
        let own_name: HashSet<String> = match name == tag {
            true => HashSet::new(),
            false => graph.find(&name)?.into_iter().map(|hit| hit.id).collect(),
        };
        // `<LazyMediaCard>` is loaded when it is first shown.
        let of_folders = |path: &str| {
            let of_file = known.names.of(path);
            of_file.is_some_and(|of_file| of_file == name || name.strip_prefix("Lazy") == Some(&of_file))
        };
        let meant = known.components.iter();
        let meant = meant.filter(|(id, path)| own_name.contains(id) || of_folders(path));
        let ids: Vec<String> = meant.map(|(id, _)| id.clone()).collect();
        graph.nodes(&ids)
    }
}

/// [`ByTag::called`] for one tag.
pub(crate) fn called(graph: &dyn GraphStore, tag: &str) -> Result<Vec<NodeRec>> {
    ByTag::default().called(graph, tag)
}

/// [`called`], as a search gives what it finds.
pub fn components_by_tag(graph: &dyn GraphStore, tag: &str) -> Result<Vec<Hit>> {
    Ok(called(graph, tag)?.into_iter().map(hit).collect())
}

/// `BaseButton` for `base-button`, and a name of two words or more as it is. `None` for what is
/// the name of no component, or only of one that is called like its file.
fn in_code(tag: &str) -> Option<String> {
    let is_word = |word: &str| !word.is_empty() && word.chars().all(char::is_alphanumeric);
    if tag.contains('-') {
        let is_tag = tag.split('-').all(is_word) && !tag.contains(char::is_uppercase);
        let words = tag.split('-').map(|word| {
            let mut letters = word.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(letters).collect::<String>()
        });
        return is_tag.then(|| words.collect());
    }
    let capitals = tag.chars().filter(|c| c.is_uppercase()).count();
    let is_name = is_word(tag) && tag.starts_with(char::is_uppercase) && tag.contains(char::is_lowercase);
    (is_name && capitals > 1).then(|| tag.to_string())
}

/// What the templates of a project of Nuxt call these components, by their ids: of each one
/// that has another name there than its file, and only when a template does call it so.
pub(crate) fn names_in_templates<'n>(
    graph: &dyn GraphStore,
    components: impl Iterator<Item = &'n NodeRec>,
) -> Result<HashMap<String, String>> {
    let mut components = components.filter(|n| is_of_vue(&n.file_path)).peekable();
    if components.peek().is_none() {
        return Ok(HashMap::new());
    }
    let names = NuxtNames::new(&graph.facts_of_kind(fact::MODULES)?);
    let of_folders = |n: &NodeRec| names.of(&n.file_path).filter(|name| *name != n.name);
    let mut found: HashMap<String, String> = components
        .filter_map(|n| Some((n.id.clone(), of_folders(n)?)))
        .collect();
    let mut tags: Vec<String> = found
        .values()
        .flat_map(|name| [name.clone(), format!("Lazy{name}")])
        .collect();
    tags.sort();
    tags.dedup();
    if tags.is_empty() {
        return Ok(found);
    }
    let written = graph.calls_named(&tags, MOST_TAGS)?;
    let written: HashSet<&str> = written
        .iter()
        .filter(|call| is_of_vue(&call.file_path))
        .map(|call| call.name.as_str())
        .collect();
    found.retain(|_, name| written.contains(name.as_str()) || written.contains(format!("Lazy{name}").as_str()));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_and_a_name_of_words_can_be_a_component() {
        let known = [
            ("base-button", "BaseButton"),
            ("order-3d-view", "Order3dView"),
            ("MediaCard", "MediaCard"),
            ("SvgXMLIcon", "SvgXMLIcon"),
        ];
        for (tag, name) in known {
            assert_eq!(in_code(tag).as_deref(), Some(name), "{tag}");
        }
        for other in [
            "",
            "Card",
            "card",
            "getOrder",
            "MAX_ITEMS",
            "HTML",
            "a--b",
            "Base-Button",
            "Cart.total",
        ] {
            assert_eq!(in_code(other), None, "{other}");
        }
    }
}
