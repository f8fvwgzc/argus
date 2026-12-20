//! Routes that a framework makes from the names of a class and its method, and
//! which of their last parts the program lets a client leave out.

use crate::routes::has_hole;
use crate::symbols::Index;
use argus_core::{fact, FactSite, SymbolRec};
use std::collections::HashMap;

/// The parts that can be left out: the class and the method. What stands in front
/// of them is always written.
const NAMES: usize = 2;

pub(crate) struct Implied<'a> {
    /// Service -> the parts of each pattern it registers.
    by_service: HashMap<&'a str, Vec<Vec<&'a str>>>,
}

impl<'a> Implied<'a> {
    pub fn new(ix: &Index<'a>, facts: &[&'a FactSite]) -> Implied<'a> {
        let mut by_service: HashMap<&str, Vec<Vec<&str>>> = HashMap::new();
        for f in facts.iter().filter(|f| f.kind == fact::API_IMPLIED && f.literal) {
            let Some(file) = ix.file(&f.file_path) else { continue };
            let parts = f.key.split('/').filter(|part| !part.is_empty());
            by_service.entry(&file.service).or_default().push(parts.collect());
        }
        Implied { by_service }
    }

    /// The route without what can be left out, or `None` when that is nothing.
    /// Only a route that follows from names is asked for: it is not written
    /// (`literal` is false), though all of it is known, and it ends with the name
    /// of its method.
    pub fn shorter(&self, handler: &SymbolRec, f: &FactSite, route: &str) -> Option<String> {
        let patterns = self.by_service.get(handler.service.as_str())?;
        let parts: Vec<&str> = route.split('/').filter(|part| !part.is_empty()).collect();
        if f.literal || has_hole(&f.key) || parts.last() != Some(&handler.name.as_str()) {
            return None;
        }
        let same = |(part, wanted): &(&&str, &&str)| part.eq_ignore_ascii_case(wanted);
        let left = patterns.iter().filter_map(|pattern| {
            let names = pattern
                .len()
                .checked_sub(NAMES)
                .filter(|_| pattern.len() == parts.len())?;
            let pairs: Vec<(&&str, &&str)> = parts.iter().zip(pattern).collect();
            let fits = pairs[..names].iter().all(|pair| *pair.1 == "{}" || same(pair));
            let out = pairs[names..].iter().rev().take_while(|pair| same(pair)).count();
            fits.then(|| parts.len() - out)
        });
        let left = left.min().filter(|left| *left < parts.len())?;
        Some(format!("/{}", parts[..left].join("/")))
    }
}
