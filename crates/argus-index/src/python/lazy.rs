//! Names that a file gives only when they are asked for.
//!
//! For a name that a file does not bind, Python calls the `def __getattr__(name)` at its top.
//! A package loads there what is slow, or what needs something that not everybody has
//! installed: with an `import` for each name, or by a table of the names and their modules.

use super::strings::{dotted, text_of};
use super::{push_import, text, Args, Ctx};
use crate::facts::plain_text;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Adds an import for each name in the tables that `__getattr__` reads, and gives these names
/// and those that it hands out by an `import` of its own.
pub(super) fn exports(root: Node, ctx: &mut Ctx) -> HashSet<String> {
    let src = ctx.src;
    let statements = at_top(root);
    let named = |n: &&Node| {
        n.child_by_field_name("name")
            .is_some_and(|n| text(n, src) == "__getattr__")
    };
    let mut functions = statements.iter().filter(|n| n.kind() == "function_definition");
    let Some(asked) = functions.find(named).map(|function| Asked::of(*function, src)) else {
        return HashSet::new();
    };
    let folder = ctx
        .path
        .strip_suffix("__init__.py")
        .map(|folder| folder.trim_end_matches('/'));
    let package = folder.map(|folder| folder.replace('/', "."));
    // Who loads `shop.cart` gives the package a name `cart`, for the module. An import gets
    // that and not what `__getattr__` returned, unless it was put in its place.
    let is_module = |module: &str, name: &str| {
        let of = module.strip_suffix(name).and_then(|of| of.strip_suffix('.'));
        let is_own = |of: &str| package.as_deref().is_some_and(|package| is_end_of(of, package));
        !asked.keeps && of.is_some_and(is_own)
    };
    let handed_out = asked.imported.iter().filter(|(name, module)| {
        let is_one = asked.texts.contains(*name);
        is_one && !is_module(module, name)
    });
    let mut names: HashSet<String> = handed_out.map(|(name, _)| name.clone()).collect();
    let outside = statements.iter().filter_map(|n| asked.table(*n, src));
    let tables: Vec<Node> = outside.chain(asked.tables.iter().copied()).collect();
    for table in tables {
        let mut c = table.walk();
        for pair in table.named_children(&mut c).filter(|n| n.kind() == "pair") {
            let Some((name, module, own)) = asked.entry(pair, src) else {
                continue;
            };
            if own.is_empty() || !is_module(&module, &name) {
                push_import(ctx, &module, &own, &name);
                names.insert(name);
            }
        }
    }
    names
}

/// Whether `shop.api` can be the name of the package in the folder `src.shop.api`.
fn is_end_of(name: &str, folder: &str) -> bool {
    let before = folder.strip_suffix(name);
    name.is_empty() || before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
}

/// The statements at the top of a file, those in an `if` and in a `try` among them.
fn at_top(root: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let mut c = node.walk();
        for child in node.named_children(&mut c) {
            match child.kind() {
                "if_statement" | "elif_clause" | "else_clause" | "try_statement" | "except_clause" | "block" => {
                    stack.push(child);
                }
                _ => found.push(child),
            }
        }
    }
    found
}

/// What `__getattr__` does with a name.
#[derive(Default)]
struct Asked<'s, 't> {
    /// The names it uses: the tables outside of it are among them.
    uses: HashSet<&'s str>,
    /// The dictionaries that it makes itself.
    tables: Vec<Node<'t>>,
    texts: HashSet<String>,
    /// What its imports bind, and the module that each is from.
    imported: HashMap<String, String>,
    /// It gives the file the name: `globals()[name] = value`.
    keeps: bool,
    /// It loads a module by its name.
    loads: bool,
    /// It takes the name out of the module that it loads, and does not give the module.
    takes_name: bool,
    /// It puts the package in front of the module that a table says.
    adds_package: bool,
}

impl<'s, 't> Asked<'s, 't> {
    fn of(function: Node<'t>, src: &'s [u8]) -> Asked<'s, 't> {
        let mut asked = Asked::default();
        let mut stack: Vec<Node> = function.child_by_field_name("body").into_iter().collect();
        while let Some(node) = stack.pop() {
            match node.kind() {
                "identifier" => {
                    asked.uses.insert(text(node, src));
                }
                "string" => asked.texts.extend(plain(node, src)),
                "import_statement" | "import_from_statement" => {
                    let module = node.child_by_field_name("module_name").map_or("", |m| text(m, src));
                    let mut c = node.walk();
                    for name in node.children_by_field_name("name", &mut c) {
                        let bound = name.child_by_field_name("alias").unwrap_or(name);
                        asked.imported.insert(text(bound, src).to_string(), module.to_string());
                    }
                    continue;
                }
                "call" => asked.note_call(node, src),
                "assignment" => {
                    asked.tables.extend(dictionary(node));
                    let set = node.child_by_field_name("left").map_or("", |left| text(left, src));
                    asked.keeps |= set.starts_with("globals()");
                }
                _ => {}
            }
            let mut c = node.walk();
            stack.extend(node.named_children(&mut c));
        }
        asked
    }

    fn note_call(&mut self, call: Node, src: &[u8]) {
        let function = call.child_by_field_name("function").and_then(|f| dotted(f, src));
        match function.as_deref().and_then(|name| name.rsplit('.').next()) {
            Some("getattr") => self.takes_name = true,
            Some("setattr") => self.keeps = true,
            // langchain's: the name, the module and the package.
            Some("import_attr") => {
                self.loads = true;
                self.takes_name = true;
                self.adds_package = true;
            }
            Some("import_module" | "__import__") => {
                self.loads = true;
                let args = Args::of(call, src);
                let module = args.positional.first().map_or("", |module| text(*module, src));
                let module = module.trim_start_matches(['f', '"', '\'', '{']);
                self.adds_package |= ["__name__", "__package__", "."]
                    .iter()
                    .any(|own| module.starts_with(own));
            }
            _ => {}
        }
    }

    /// The dictionary of `_LAZY = {...}`, when `__getattr__` uses it.
    fn table(&self, statement: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
        let set = statement.named_child(0).filter(|n| n.kind() == "assignment")?;
        let name = set.child_by_field_name("left").filter(|n| n.kind() == "identifier")?;
        self.uses.contains(text(name, src)).then(|| dictionary(set))?
    }

    /// The name, the module and the name there, or "" for the module itself:
    /// `"Client": ("shop.client", "Client")`, `"Client": "shop.client"` and
    /// `"Client": "shop.client:Client"`.
    fn entry(&self, pair: Node, src: &[u8]) -> Option<(String, String, String)> {
        let name = plain(pair.child_by_field_name("key")?, src).filter(|name| is_name(name))?;
        let value = pair.child_by_field_name("value")?;
        let (module, own) = match value.kind() {
            "tuple" | "list" => {
                let mut c = value.walk();
                let parts: Vec<Node> = value.named_children(&mut c).filter(|n| !n.is_extra()).collect();
                let module = plain(*parts.first()?, src)?;
                // `"io": ["read", "write"]` says it the other way round.
                if value.kind() == "list" && !module.contains('.') {
                    return None;
                }
                let own = match parts.get(1) {
                    Some(none) if none.kind() == "none" => Some(String::new()),
                    Some(own) => Some(plain(*own, src)?),
                    None => None,
                };
                (module, own)
            }
            _ => {
                let place = plain(value, src)?;
                match place.split_once(':') {
                    Some((module, own)) => (module.to_string(), Some(own.to_string())),
                    None => (place, None),
                }
            }
        };
        let own = own.unwrap_or_else(|| if self.takes_name { name.clone() } else { String::new() });
        let is_module = !module.is_empty() && module.trim_start_matches('.').split('.').all(is_name);
        // `"OldClient": "Client"` can also say what the name is called now.
        let is_loaded = self.loads || module.contains('.');
        if !is_module || !is_loaded || !(own.is_empty() || is_name(&own)) {
            return None;
        }
        let is_whole = module.starts_with('.') || !self.adds_package;
        let module = if is_whole { module } else { format!(".{module}") };
        Some((name, module, own))
    }
}

fn dictionary<'t>(assignment: Node<'t>) -> Option<Node<'t>> {
    let right = assignment.child_by_field_name("right");
    right.filter(|n| n.kind() == "dictionary")
}

fn plain(node: Node, src: &[u8]) -> Option<String> {
    plain_text(&text_of(node, src)?.pieces)
}

fn is_name(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit()) && !text.is_empty() && {
        text.chars().all(|c| c.is_alphanumeric() || c == '_')
    }
}

#[cfg(test)]
mod tests {
    use crate::parse_python;

    /// The imports of a file, as they would be written.
    fn imports(src: &str) -> Vec<String> {
        let parsed = parse_python("shop/__init__.py", "shop", src.as_bytes(), "h").unwrap();
        let written = parsed.imports.iter().map(|i| match i.name.as_str() {
            "" => format!("import {} as {}", i.module, i.alias),
            name => format!("from {} import {name} as {}", i.module, i.alias),
        });
        let mut written: Vec<String> = written.collect();
        written.sort();
        written
    }

    /// The names that only a function of the package imports for itself.
    fn inside(src: &str) -> Vec<String> {
        let parsed = parse_python("shop/__init__.py", "shop", src.as_bytes(), "h").unwrap();
        let facts = parsed.facts.iter().filter(|f| f.detail == argus_core::at_top::INSIDE);
        facts.map(|f| f.key.clone()).collect()
    }

    #[test]
    fn a_table_that_getattr_reads_is_a_list_of_imports() {
        let table = r#"
_LAZY: dict[str, tuple[str, str]] = {
    # The client
    "Client": ("shop.client", "Client"),
    "Old": ("shop.client", "Client"),
    "orders": ("shop.orders", None),
    "Cart": ".cart",
    "Store": "shop.store:SqlStore",
    "Wide": ["shop.wide", "Wide"],
    "io": ["read", "write"],
    "not a name": "shop.x",
    "count": 3,
}
_OTHER = {"Hidden": "shop.hidden"}
"#;
        let getattr = r#"
def __getattr__(name):
    if name in _LAZY:
        module, attr = _LAZY[name]
        return getattr(import_module(module), attr)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
"#;
        let wanted = [
            "from .cart import Cart as Cart",
            "from shop.client import Client as Client",
            "from shop.client import Client as Old",
            "from shop.store import SqlStore as Store",
            "from shop.wide import Wide as Wide",
            "import shop.orders as orders",
        ];
        assert_eq!(imports(&format!("{table}{getattr}")), wanted);
        // Nobody reads it.
        assert_eq!(imports(table), [""; 0]);

        let own = r#"
def __getattr__(name):
    _map = {
        "Client": ("shop.client", "Client"),
        "basket": ("shop.cart", "open_cart"),
    }
    if name in _map:
        import importlib
        module, attr = _map[name]
        return getattr(importlib.import_module(module), attr)
    raise AttributeError(name)
"#;
        let wanted = [
            "from shop.cart import open_cart as basket",
            "from shop.client import Client as Client",
            "import importlib as importlib",
        ];
        assert_eq!(imports(own), wanted);
    }

    #[test]
    fn who_loads_a_module_of_the_package_gives_its_name_to_the_module() {
        let src = |keep: &str| {
            format!(
                "_LAZY = {{\n    \"cart\": (\"shop.cart\", \"cart\"),\n    \"tax\": (\"shop.rules.tax\", \"tax\"),\n}}\n\n\n\
                 def __getattr__(name):\n    if name == \"order\":\n        from .order import order\n        \
                 return order\n    module, attr = _LAZY[name]\n    value = getattr(import_module(module), attr)\n    \
                 {keep}\n    return value\n"
            )
        };
        let order = "from .order import order as order";
        let (cart, tax) = (
            "from shop.cart import cart as cart",
            "from shop.rules.tax import tax as tax",
        );
        assert_eq!(imports(&src("print(name)")), [order, tax]);
        assert_eq!(inside(&src("print(name)")), ["order"]);
        for keep in ["globals()[name] = value", "setattr(sys.modules[__name__], name, value)"] {
            assert_eq!(imports(&src(keep)), [order, cart, tax], "{keep}");
            assert_eq!(inside(&src(keep)), [""; 0], "{keep}");
        }
    }

    #[test]
    fn a_table_of_other_things_is_no_list_of_imports() {
        let renamed = r#"
_RENAMED = {"OldClient": "Client"}
_TEXTS = {"HELP": "help"}

def __getattr__(name):
    if name in _RENAMED:
        return globals()[_RENAMED[name]]
    return read(_TEXTS[name])
"#;
        assert_eq!(imports(renamed), [""; 0]);
    }

    #[test]
    fn a_table_can_leave_the_package_out() {
        let src = |loads: &str| {
            format!("_LAZY = {{\"Cart\": \"cart\", \"Tax\": \"rules.tax\"}}\n\n\ndef __getattr__(name):\n    {loads}\n")
        };
        let own = ["from .cart import Cart as Cart", "from .rules.tax import Tax as Tax"];
        for loads in [
            "return getattr(import_module(f\".{_LAZY[name]}\", __name__), name)",
            "return getattr(importlib.import_module('.' + _LAZY[name], __package__), name)",
            "return getattr(import_module(f\"{__name__}.{_LAZY[name]}\"), name)",
            "return import_attr(name, _LAZY.get(name), __spec__.parent)",
        ] {
            assert_eq!(imports(&src(loads)), own, "{loads}");
        }
        let whole = ["import cart as Cart", "import rules.tax as Tax"];
        assert_eq!(imports(&src("return import_module(_LAZY[name])")), whole);
    }

    #[test]
    fn what_getattr_imports_by_its_name_is_handed_out() {
        let src = r#"
def __getattr__(name):
    if name in ("Engine", "make_engine"):
        from .engine import Engine, make_engine, log
        return Engine if name == "Engine" else make_engine
    raise AttributeError(name)

def main():
    from .cli import run
    run()
"#;
        assert_eq!(inside(src), ["log", "run"]);
    }
}
