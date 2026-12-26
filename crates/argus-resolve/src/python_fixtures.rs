//! Fixtures of pytest: which function makes what a test asks for by name.
//!
//! pytest looks in the class of the test and in its file, where an import counts too, and
//! then in the `conftest.py` of its folder and of each one above. The nearest is meant. It
//! calls that function for the test, so the edge is a call, and the parameter holds what
//! the function gives (`@order()`, see [`fact::TYPED`]).

use crate::edges::Prov;
use crate::facts::is_inside;
use crate::lookup::{At, Resolver};
use crate::symbols::{Index, Want};
use argus_core::{bound, fact, kind, FactSite, SymbolRec};
use std::collections::{HashMap, HashSet};

/// The fixtures of pytest itself, and of the packages that most add to it.
const OF_LIBRARIES: [&str; 25] = [
    "aiohttp_client",
    "benchmark",
    "cache",
    "capfd",
    "capfdbinary",
    "caplog",
    "capsys",
    "capsysbinary",
    "doctest_namespace",
    "event_loop",
    "freezer",
    "httpx_mock",
    "mocker",
    "monkeypatch",
    "pytestconfig",
    "pytester",
    "record_property",
    "recwarn",
    "request",
    "requests_mock",
    "respx_mock",
    "tmp_path",
    "tmp_path_factory",
    "tmpdir",
    "tmpdir_factory",
];

#[derive(Default)]
pub(crate) struct Fixtures<'a> {
    /// Each fixture by its id, with the function in it that it hands out or "".
    all: HashMap<&'a str, &'a str>,
    /// By the file, the qualified name of what it stands in, and the name it is asked by.
    by_place: HashMap<(&'a str, &'a str, &'a str), &'a SymbolRec>,
    /// Those that are not asked by the name of their function, by the name that they have.
    renamed: HashMap<&'a str, Vec<&'a SymbolRec>>,
    /// Who asks for which name.
    asked: HashSet<(&'a str, &'a str)>,
}

impl<'a> Fixtures<'a> {
    pub fn new(ix: &Index<'a>, facts: &'a [FactSite]) -> Fixtures<'a> {
        let mut fixtures = Fixtures::default();
        for f in facts {
            match f.kind.as_str() {
                fact::ASKS_FIXTURE => {
                    fixtures.asked.insert((&f.symbol_id, &f.key));
                }
                fact::FIXTURE => {
                    let Some(fixture) = ix.sym(&f.symbol_id) else { continue };
                    let (around, _) = fixture.qualified_name.rsplit_once('.').unwrap_or_default();
                    fixtures.all.insert(&fixture.id, &f.target);
                    fixtures.by_place.insert((&fixture.file_path, around, &f.key), fixture);
                    if f.key != fixture.name {
                        fixtures.renamed.entry(&f.key).or_default().push(fixture);
                    }
                }
                _ => {}
            }
        }
        fixtures
    }

    /// Whether pytest calls this function, and nobody else does by its name.
    pub fn is_one(&self, s: &SymbolRec) -> bool {
        self.all.contains_key(s.id.as_str())
    }

    /// The fixture that the code of `user` gets when it asks for `name`.
    pub fn of(&self, resolver: &Resolver<'_, 'a>, user: &SymbolRec, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        if self.all.is_empty() {
            return None;
        }
        // `def order(order)` changes what the next one gives.
        let is_other = |s: &&'a SymbolRec| s.id != user.id && !is_inside(user, s);
        let file = user.file_path.as_str();
        let module = resolver.ix.module_of(file)?;
        let mut around = user.qualified_name.as_str();
        while around.len() > module.qualified_name.len() {
            let own = self.by_place.get(&(file, around, name)).copied();
            if let Some(found) = own.filter(is_other) {
                return Some((found, Prov::SAME_FILE));
            }
            (around, _) = around.rsplit_once('.')?;
        }
        let inherited = resolver.inherited_member(user, name, Want::CallTarget);
        if let Some(found) = inherited.filter(|s| self.is_one(s)).filter(is_other) {
            return Some((found, Prov::IMPORTED));
        }
        let mut folder = file.rsplit_once('/').map(|(folder, _)| folder);
        let here = self.in_file(resolver, module, name).filter(|(s, _)| is_other(s));
        here.map(|(s, prov)| (s, if s.file_path == file { Prov::SAME_FILE } else { prov }))
            .or_else(|| loop {
                let above = match folder {
                    Some(folder) => format!("{folder}/conftest.py"),
                    None => "conftest.py".to_string(),
                };
                let module = resolver.ix.module_of(&above).filter(|_| above != file);
                let found = module.and_then(|module| self.in_file(resolver, module, name));
                if found.is_some() {
                    return found;
                }
                folder = folder?.rsplit_once('/').map(|(folder, _)| folder);
            })
    }

    /// The fixture that a file has at its top or imports: under the name that the import gives
    /// it, unless it has one of its own.
    fn in_file(&self, resolver: &Resolver<'_, 'a>, module: &SymbolRec, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        let (file, around) = (module.file_path.as_str(), module.qualified_name.as_str());
        if let Some(own) = self.by_place.get(&(file, around, name)) {
            return Some((own, Prov::IMPORTED));
        }
        let imported = |name: &str| {
            let (ix, imports) = (resolver.ix, resolver.imports);
            imports.exported(ix, file, name, name, Want::Function)
        };
        let named_so = |s: &SymbolRec| {
            let called = self.renamed.values().flatten();
            called.filter(|other| other.id == s.id).count() == 0
        };
        let found = imported(name).filter(|(s, _)| self.is_one(s) && named_so(s));
        found.or_else(|| {
            let mut others = self.renamed.get(name)?.iter();
            others.find_map(|s| imported(&s.name).filter(|(found, _)| found.id == s.id))
        })
    }

    /// The function in a fixture that it hands out: `make` with `return make`.
    pub fn handed_out(&self, ix: &Index<'a>, fixture: &SymbolRec) -> Option<&'a SymbolRec> {
        let name = self.all.get(fixture.id.as_str()).filter(|name| !name.is_empty())?;
        let inside = format!("{}.{name}", fixture.qualified_name);
        ix.member(&fixture.file_path, &inside, Want::Function)
    }
}

impl Resolver<'_, '_> {
    /// Whether `name` is a parameter for which a fixture is asked, at a place in the code of
    /// `user`: one of its own, or of a function around it.
    pub fn is_asked(&self, user: &SymbolRec, at: At, name: &str) -> bool {
        if self.meanings.of(at, name) != bound::VALUE {
            return false;
        }
        let mut around = Some(user);
        while let Some(function) = around {
            if self.fixtures.asked.contains(&(function.id.as_str(), name)) {
                return true;
            }
            around = function.qualified_name.rsplit_once('.').and_then(|(outer, _)| {
                let found = self.ix.in_scope(&function.file_path, outer);
                let mut functions = found
                    .into_iter()
                    .filter(|s| [kind::FUNCTION, kind::METHOD].contains(&s.kind.as_str()));
                functions.next()
            });
        }
        false
    }
}

/// Whether a fixture of this name is none of the repository, when that has none.
pub(crate) fn is_of_library(name: &str) -> bool {
    OF_LIBRARIES.contains(&name)
}
