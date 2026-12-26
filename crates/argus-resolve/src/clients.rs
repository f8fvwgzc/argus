//! What files say of a name at their top for the files that import it: that it is a client
//! of Prisma ([`argus_core::fact::MODEL_CLIENT`]), one that sends requests
//! ([`argus_core::fact::HTTP_CLIENT`]), or an address ([`argus_core::fact::ADDRESS`]). A
//! name is followed to the file that says it, also through those that hand it on.

use crate::edges::Prov;
use crate::imports::{Imports, Slot};
use crate::symbols::{Index, Want};
use crate::written::Written;
use argus_core::FactSite;
use std::collections::HashMap;

/// Most clients that are made of each other: `prisma.$extends(...)` in another file.
const MOST_STEPS: usize = 8;

/// What a file exports when another one takes the whole of it.
const DEFAULT: &str = "default";

/// What is told of the names of all files by facts of one kind.
pub(crate) struct Told<'a> {
    /// By file and name. A function has parentheses after its name.
    by_name: HashMap<(&'a str, &'a str), &'a FactSite>,
}

impl<'a> Told<'a> {
    /// `facts` are in a fixed order.
    pub fn new(facts: &[&'a FactSite], kind: &str) -> Told<'a> {
        let mut by_name = HashMap::new();
        for f in facts.iter().filter(|f| f.kind == kind) {
            for name in f.key.split(',') {
                by_name.entry((f.file_path.as_str(), name)).or_insert(*f);
            }
        }
        Told { by_name }
    }

    /// What is told of the name that `file` imports as `written`, and how sure the way to
    /// it is.
    pub fn of(&self, ix: &Index<'a>, imports: &Imports<'a>, file: &str, written: &str) -> Option<(&'a FactSite, Prov)> {
        let Written { prefix, name } = Written::of(written)?;
        let (from, original, prov): (&str, &str, Prov) = match prefix {
            "" => match imports.name(file, name) {
                Some(Slot::One((from, original))) => (from, original, imports.prov(file, name)),
                Some(Slot::Ambiguous) => return None,
                // `const db = require("./db")`
                None => of_module(imports, ix, file, name).map(|(from, prov)| (from, DEFAULT, prov))?,
            },
            _ => of_module(imports, ix, file, prefix).map(|(from, prov)| (from, name, prov))?,
        };
        let is_function = written.ends_with("()");
        let told = |file: &str, name: &str| match is_function {
            true => self.by_name.get(&(file, format!("{name}()").as_str())).copied(),
            false => self.by_name.get(&(file, name)).copied(),
        };
        let of_name = |file: &str, name: &str, prov: Prov| Some((told(file, name)?, prov));
        imports
            .origin_of(from, original, &|file, name| told(file, name).is_some())
            .and_then(|(file, name, of_way)| of_name(file, name, prov.weaker(of_way)))
            // `export default class PrismaService extends PrismaClient {}` has two names.
            .or_else(|| {
                let (symbol, of_way) = imports.exported(ix, from, original, name, Want::Nameable)?;
                of_name(&symbol.file_path, &symbol.name, prov.weaker(of_way))
            })
    }

    /// The file that makes the client which `file` imports as `written`, and how sure the
    /// way to it is. Nothing when it is no client.
    pub fn made_in(&self, ix: &Index<'a>, imports: &Imports<'a>, file: &str, written: &str) -> Option<(&'a str, Prov)> {
        let (mut found, mut prov) = self.of(ix, imports, file, written)?;
        for _ in 1..MOST_STEPS {
            if found.target.is_empty() {
                break;
            }
            let (next, of_way) = self.of(ix, imports, &found.file_path, &found.target)?;
            (found, prov) = (next, prov.weaker(of_way));
        }
        found.target.is_empty().then_some((found.file_path.as_str(), prov))
    }
}

fn of_module<'a>(imports: &Imports<'a>, ix: &Index<'a>, file: &str, name: &str) -> Option<(&'a str, Prov)> {
    match imports.module_path(ix, file, name)? {
        Slot::One(found) => Some(found),
        Slot::Ambiguous => None,
    }
}
