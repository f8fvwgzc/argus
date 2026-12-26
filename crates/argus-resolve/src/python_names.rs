//! What a name is that a file takes from the top of another one, in Python, and which name
//! it has in that file, in TypeScript and JavaScript.
//!
//! `from shop import checkout` takes the name from the `__init__.py` of the package `shop`.
//! Only when nothing there is called so, Python looks for a module `shop.checkout`.

use crate::edges::Prov;
use crate::python_modules::PythonModules;
use crate::symbols::{Index, Lang, Want};
use crate::written::folder_of;
use argus_core::{at_top, fact, ResolveInput};
use std::collections::{HashMap, HashSet};

/// What the files say of the names at their top (see [`fact::AT_TOP`]).
#[derive(Default)]
pub(crate) struct TopNames<'a> {
    told: HashMap<(&'a str, &'a str), Told<'a>>,
    /// The names an `__init__.py` binds to something else than its module of that name.
    of_packages: HashSet<(&'a str, &'a str)>,
    /// (file, name for other files) -> the name in the file ([`at_top::HANDED_OUT`]).
    handed_out: HashMap<(&'a str, &'a str), &'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told<'a> {
    /// Another name of what is written so.
    Also(&'a str),
    Value,
    Inside,
    Several,
}

impl<'a> TopNames<'a> {
    pub fn new(ix: &Index<'a>, input: &'a ResolveInput, modules: &PythonModules<'a>) -> Self {
        let mut names = TopNames::default();
        for f in input.facts.iter().filter(|f| f.kind == fact::AT_TOP) {
            let told = match f.detail.as_str() {
                at_top::HANDED_OUT => {
                    let local = names.handed_out.entry((&f.file_path, &f.key)).or_insert(&f.target);
                    // The reader says one; the order of the facts means nothing.
                    *local = (*local).min(&f.target);
                    continue;
                }
                at_top::ALSO => Told::Also(&f.target),
                at_top::VALUE => Told::Value,
                at_top::INSIDE => Told::Inside,
                _ => Told::Several,
            };
            let of_name = names.told.entry((&f.file_path, &f.key));
            of_name
                .and_modify(|seen| {
                    if *seen != told {
                        *seen = Told::Several;
                    }
                })
                .or_insert(told);
        }
        let said = names.told.iter().filter(|(_, told)| **told != Told::Inside);
        names.of_packages = said.map(|(at, _)| *at).filter(|(file, _)| is_package(file)).collect();
        for site in input.imports.iter().filter(|site| is_package(&site.file_path)) {
            let at = (site.file_path.as_str(), site.alias.as_str());
            let is_inside = names.told.get(&at) == Some(&Told::Inside);
            if is_inside || ix.lang(at.0) != Lang::Python {
                continue;
            }
            // `from . import orders` binds the name to the module `orders` itself.
            let found = modules.find(ix, at.0, &submodule(&site.module, &site.name));
            if !found.is_some_and(|m| is_module_of(at.0, at.1, &m.file.path)) {
                names.of_packages.insert(at);
            }
        }
        names
    }

    /// Whether the `__init__.py` of a package says what the name is, so that no module of
    /// this name is meant.
    pub fn hides_module(&self, ix: &Index<'a>, package: &str, name: &str) -> bool {
        is_package(package)
            && (self.of_packages.contains(&(package, name)) || !ix.at_top(package, name, Want::Nameable).is_empty())
    }

    /// The name that a file itself has for what others get from it under `name`:
    /// `BaseButton` for `Button` with `export { BaseButton as Button }`.
    pub fn local_name<'n>(&self, file: &str, name: &'n str) -> &'n str
    where
        'a: 'n,
    {
        self.handed_out.get(&(file, name)).copied().unwrap_or(name)
    }

    /// Whether the name is bound in more than one way.
    pub fn is_several(&self, file: &str, name: &str) -> bool {
        self.told.get(&(file, name)) == Some(&Told::Several)
    }

    /// How sure it is that another file gets what an import of `file` binds to the name:
    /// not when only a function there imports it, or when there is something else too.
    pub fn handed_on(&self, file: &str, name: &str) -> Prov {
        match self.told.get(&(file, name)) {
            Some(Told::Inside | Told::Several) => Prov::INFERRED_BARE,
            _ => Prov::IMPORTED,
        }
    }

    /// The names that are only other names: the file, the name, and what it is another
    /// name of as it is written. In no particular order.
    pub fn other_names(&self) -> impl Iterator<Item = [&'a str; 3]> + '_ {
        self.told.iter().filter_map(|((file, name), told)| match told {
            Told::Also(written) => Some([*file, *name, *written]),
            _ => None,
        })
    }
}

/// The module that `from module import name` can mean.
pub(crate) fn submodule(module: &str, name: &str) -> String {
    match module {
        _ if name.is_empty() => module.to_string(),
        module if module.ends_with('.') => format!("{module}{name}"),
        module => format!("{module}.{name}"),
    }
}

fn is_package(file: &str) -> bool {
    file == "__init__.py" || file.ends_with("/__init__.py")
}

/// Whether `path` is the module `name` of the package that `package` is the `__init__.py` of.
fn is_module_of(package: &str, name: &str, path: &str) -> bool {
    let rest = match folder_of(package) {
        "" => Some(path),
        folder => path.strip_prefix(folder).and_then(|rest| rest.strip_prefix('/')),
    };
    let ending = rest.and_then(|rest| rest.strip_prefix(name));
    matches!(ending, Some(".py" | "/__init__.py"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_of_a_package_is_beside_its_init_file() {
        for (package, name, path, wanted) in [
            ("shop/__init__.py", "orders", "shop/orders.py", true),
            ("shop/__init__.py", "orders", "shop/orders/__init__.py", true),
            ("__init__.py", "orders", "orders.py", true),
            ("shop/__init__.py", "orders", "shop/api/orders.py", false),
            ("shop/__init__.py", "orders", "shop/orders_old.py", false),
            ("shop/__init__.py", "orders", "workshop/orders.py", false),
        ] {
            assert_eq!(is_module_of(package, name, path), wanted, "{path} of {package}");
        }
    }

    #[test]
    fn a_name_taken_from_a_module_can_be_a_module_in_it() {
        assert_eq!(submodule("shop", "orders"), "shop.orders");
        assert_eq!(submodule(".", "orders"), ".orders");
        assert_eq!(submodule("..api", "orders"), "..api.orders");
        assert_eq!(submodule("shop.orders", ""), "shop.orders");
    }
}
