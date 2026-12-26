//! The functions of a file that no other file can call by their names ([`fact::KEPT`]).
//!
//! `settle` in `def serve()` is in reach only there, and so is a function of a module of
//! TypeScript that the module does not export. A call `clock.settle()` in another file means
//! something else, though nothing else in the repository is called so. Unless the file hands
//! the function out under its name: `Hooks(on_save=on_save)`, `return { settle }`,
//! `api.settle = settle`. What a function returns has the name that its caller gives it,
//! which is often the same: `const load = makeLoad()`.
//!
//! In Rust it is a method without `pub`, which is for its module and those in it. The methods
//! of a trait have none either, and are for everybody who has the trait.

use crate::facts::{fact_about, fact_site};
use argus_core::{fact, kept, kind, lang, ParsedFile, SymbolRec};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node;

/// How many nodes of a value are looked at for a function in it.
const MOST_NODES: usize = 200;

/// How deep the parts of a value that is returned are looked at.
const MOST_LEVELS: usize = 20;

/// Adds what the file says of the functions in `out`. `is_module` when another file knows
/// what stands at the top of this one only through an import.
pub(crate) fn add(out: &mut ParsedFile, path: &str, language: &str, root: Node, src: &[u8], is_module: bool) {
    let Some(module) = out.symbols.iter().find(|s| s.kind == kind::MODULE) else {
        return;
    };
    let mut kept: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    if language == lang::RUST {
        let private = private_methods(root, src);
        let is_private = |s: &&SymbolRec| private.contains(&(s.name.as_str(), s.start_line));
        let methods = out.symbols.iter().filter(|s| s.kind == kind::METHOD);
        let names = methods.filter(is_private).filter_map(|s| below(module, s));
        kept.entry(kept::PRIVATE).or_default().extend(names);
    } else {
        let functions = enclosed(out, module, is_module);
        if functions.is_empty() {
            return;
        }
        let names: HashSet<&str> = functions.iter().map(|(s, _)| s.name.as_str()).collect();
        let handed = Handed::read(root, src, &names);
        for (s, lines) in functions {
            let is_in = |places: &HashMap<&str, Vec<usize>>| {
                let places = places.get(s.name.as_str()).into_iter().flatten();
                places.into_iter().any(|line| lines.0 <= *line && *line <= lines.1)
            };
            let why = match () {
                () if is_in(&handed.under_name) => continue,
                () if is_in(&handed.returned) => kept::RETURNED,
                () => kept::INSIDE,
            };
            kept.entry(why).or_default().extend(below(module, s));
        }
    }
    let mut facts = Vec::new();
    for (why, mut names) in kept {
        names.sort_unstable();
        names.dedup();
        if !names.is_empty() {
            let said = fact_site(path, &module.id, fact::KEPT, why, "", (1, 1), true);
            facts.push(fact_about(&names.join("\n"), said));
        }
    }
    out.facts.extend(facts);
}

/// The qualified name of a symbol without that of its file.
fn below<'s>(module: &SymbolRec, s: &'s SymbolRec) -> Option<&'s str> {
    let name = s.qualified_name.strip_prefix(module.qualified_name.as_str())?;
    name.strip_prefix('.')
}

/// The functions that stand in another one, or at the top of a module, each with the lines
/// in which it is known: those of the function around it, or all.
fn enclosed<'o>(out: &'o ParsedFile, module: &SymbolRec, is_module: bool) -> Vec<(&'o SymbolRec, (usize, usize))> {
    let lines_of = |s: &SymbolRec| (s.start_line.max(0) as usize, s.end_line.max(0) as usize);
    let mut around: HashMap<&str, (usize, usize)> = HashMap::new();
    for s in out
        .symbols
        .iter()
        .filter(|s| matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD))
    {
        let (start, end) = lines_of(s);
        let known = around.entry(&s.qualified_name).or_insert((start, end));
        *known = (known.0.min(start), known.1.max(end));
    }
    // What a file exports as its default, and the component that it is, have another name there.
    let is_known_outside = |kind: &str| kind == fact::DEFAULT_EXPORT || kind == fact::STORE;
    let outside = out.facts.iter().filter(|f| is_known_outside(&f.kind));
    let outside: HashSet<&str> = outside.map(|f| f.symbol_id.as_str()).collect();
    let place = |s: &SymbolRec| {
        let (scope, _) = s.qualified_name.rsplit_once('.')?;
        match around.get(scope) {
            Some(lines) => Some(*lines),
            None => (is_module && scope == module.qualified_name).then_some((0, usize::MAX)),
        }
    };
    let functions = out.symbols.iter().filter(|s| s.kind == kind::FUNCTION);
    functions
        // A test is called like a sentence, and nobody calls that.
        .filter(|s| {
            s.name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80)
        })
        .filter(|s| !outside.contains(s.id.as_str()))
        .filter_map(|s| Some((s, place(s)?)))
        .collect()
}

/// Where a file gives some of its functions to others.
struct Handed<'s, 'n> {
    src: &'s [u8],
    /// The functions that are asked for.
    names: &'n HashSet<&'n str>,
    /// Name -> the lines where something gets it that has the same name.
    under_name: HashMap<&'s str, Vec<usize>>,
    /// Name -> the lines where a function returns it.
    returned: HashMap<&'s str, Vec<usize>>,
}

impl<'s, 'n> Handed<'s, 'n> {
    fn read(root: Node, src: &'s [u8], names: &'n HashSet<&'n str>) -> Handed<'s, 'n> {
        let mut found = Handed {
            src,
            names,
            under_name: HashMap::new(),
            returned: HashMap::new(),
        };
        let mut cursor = root.walk();
        loop {
            found.look(cursor.node());
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return found;
                }
            }
        }
    }

    /// A name, or what stands in quotes.
    fn text(&self, node: Node) -> &'s str {
        let written = node.utf8_text(self.src).unwrap_or("");
        written.trim_matches(['"', '\'', '`'])
    }

    fn note(&mut self, name: Node) {
        let text = self.text(name);
        if self.names.contains(text) {
            let lines = self.under_name.entry(text).or_default();
            lines.push(name.start_position().row + 1);
        }
    }

    fn look(&mut self, node: Node) {
        let field = |name: &str| node.child_by_field_name(name);
        match node.kind() {
            // `Hooks(on_save=on_save)`, `{"save": save}`, `{ onSave: () => onSave(id) }`
            "keyword_argument" => self.pair(field("name"), field("value")),
            "pair" => self.pair(field("key"), field("value")),
            "public_field_definition" | "field_definition" => {
                self.pair(field("name").or(field("property")), field("value"));
            }
            // `onClick={onClick}`
            "jsx_attribute" => self.pair(node.named_child(0), node.named_child(1)),
            "assignment" | "assignment_expression" => self.assignment(field("left"), field("right")),
            "shorthand_property_identifier" => self.note(node),
            // `{ save() {} }`
            "object" => {
                let mut cursor = node.walk();
                let methods = node
                    .named_children(&mut cursor)
                    .filter(|n| n.kind() == "method_definition");
                methods
                    .filter_map(|n| n.child_by_field_name("name"))
                    .for_each(|name| self.note(name));
            }
            // `setattr(cart, "save", save)`, `app.decorate("save", save)`
            "argument_list" | "arguments" => {
                let mut cursor = node.walk();
                let given: Vec<Node> = node.named_children(&mut cursor).collect();
                let called = given.iter().filter(|n| n.kind() == "string").map(|n| self.text(*n));
                let called: HashSet<&str> = called.filter(|name| self.names.contains(name)).collect();
                let is_one = |n: &&Node| n.kind() == "identifier" && called.contains(self.text(**n));
                let found: Vec<Node> = given.iter().filter(is_one).copied().collect();
                found.into_iter().for_each(|name| self.note(name));
            }
            "global_statement" => {
                let mut cursor = node.walk();
                node.named_children(&mut cursor).for_each(|name| self.note(name));
            }
            "return_statement" | "yield" | "yield_expression" => {
                let mut cursor = node.walk();
                node.named_children(&mut cursor)
                    .for_each(|value| self.returns(value, MOST_LEVELS));
            }
            "arrow_function" => {
                let value = field("body").filter(|body| body.kind() != "statement_block");
                value.into_iter().for_each(|value| self.returns(value, MOST_LEVELS));
            }
            "export_statement" if field("source").is_none() => self.exports(node),
            _ => {}
        }
    }

    /// Something gets the name `key` and is `value`.
    fn pair(&mut self, key: Option<Node>, value: Option<Node>) {
        let (Some(key), Some(value)) = (key, value) else {
            return;
        };
        let name = self.text(key);
        if self.names.contains(name) && (is_function(value) || self.given(value).contains(&name)) {
            self.note(key);
        }
    }

    fn assignment(&mut self, left: Option<Node>, right: Option<Node>) {
        let Some(left) = left else { return };
        let name = match left.kind() {
            "attribute" => left.child_by_field_name("attribute"),
            "member_expression" => left.child_by_field_name("property"),
            "subscript" => left.child_by_field_name("subscript"),
            "subscript_expression" => left.child_by_field_name("index"),
            _ => Some(left),
        };
        match name {
            // `module.exports = save`
            Some(name) if self.text(name) == "exports" => right.into_iter().for_each(|value| self.all(value)),
            name => self.pair(name, right),
        }
    }

    fn exports(&mut self, node: Node) {
        let Some(declared) = node.child_by_field_name("declaration") else {
            // `export { save as store }`, `export default save`, `export = save`
            let mut cursor = node.walk();
            for part in node.named_children(&mut cursor) {
                match part.kind() {
                    "export_clause" => {
                        let mut cursor = part.walk();
                        let names = part.named_children(&mut cursor);
                        names
                            .filter_map(|n| n.child_by_field_name("name"))
                            .for_each(|name| self.note(name));
                    }
                    _ => self.all(part),
                }
            }
            return;
        };
        declared
            .child_by_field_name("name")
            .into_iter()
            .for_each(|name| self.note(name));
        let mut cursor = declared.walk();
        let variables = declared
            .named_children(&mut cursor)
            .filter(|n| n.kind() == "variable_declarator");
        variables
            .filter_map(|n| n.child_by_field_name("name"))
            .for_each(|name| self.note(name));
    }

    /// Notes every function that a value gives.
    fn all(&mut self, value: Node) {
        let line = value.start_position().row + 1;
        for name in self.given(value) {
            self.under_name.entry(name).or_default().push(line);
        }
        let own = value.child_by_field_name("name").filter(|_| is_function(value));
        own.into_iter().for_each(|name| self.note(name));
    }

    /// The functions that a value gives: `save` in `save`, `cached(save)` and `() => save(1)`,
    /// and none in `save(1)`, which is what the function made.
    fn given(&self, value: Node) -> Vec<&'s str> {
        let mut found = Vec::new();
        let mut open = vec![(value, false)];
        for _ in 0..MOST_NODES {
            let Some((node, is_later)) = open.pop() else { break };
            if node.kind() == "identifier" {
                let name = self.text(node);
                found.extend(Some(name).filter(|name| self.names.contains(name)));
                continue;
            }
            let is_later = is_later || is_function(node);
            // `cart.save` is a part of something else.
            let skipped = match node.kind() {
                "call" | "call_expression" if !is_later => node
                    .child_by_field_name("function")
                    .filter(|called| called.kind() == "identifier"),
                "attribute" => node.child_by_field_name("attribute"),
                "keyword_argument" => node.child_by_field_name("name"),
                _ => None,
            };
            let mut cursor = node.walk();
            let parts = node.named_children(&mut cursor).filter(|part| Some(*part) != skipped);
            open.extend(parts.map(|part| (part, is_later)));
        }
        found
    }

    /// `return save`, `return value, save`, `return [value, save]`
    fn returns(&mut self, value: Node, levels: usize) {
        match value.kind() {
            "identifier" => {
                let name = self.text(value);
                if self.names.contains(name) {
                    let lines = self.returned.entry(name).or_default();
                    lines.push(value.start_position().row + 1);
                }
            }
            "array"
            | "as_expression"
            | "await"
            | "await_expression"
            | "binary_expression"
            | "boolean_operator"
            | "conditional_expression"
            | "expression_list"
            | "list"
            | "non_null_expression"
            | "parenthesized_expression"
            | "satisfies_expression"
            | "ternary_expression"
            | "tuple"
                if levels > 0 =>
            {
                let mut cursor = value.walk();
                value
                    .named_children(&mut cursor)
                    .for_each(|part| self.returns(part, levels - 1));
            }
            _ => {}
        }
    }
}

fn is_function(value: Node) -> bool {
    matches!(
        value.kind(),
        "arrow_function"
            | "function"
            | "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "lambda"
    )
}

/// The methods without `pub` in the blocks `impl Store`, by name and line. None of a block
/// `impl Load for Store`, and none in a function.
fn private_methods<'s>(root: Node, src: &'s [u8]) -> HashSet<(&'s str, i64)> {
    let mut found = HashSet::new();
    let mut open = vec![root];
    while let Some(node) = open.pop() {
        let mut cursor = node.walk();
        for part in node.named_children(&mut cursor) {
            match part.kind() {
                "mod_item" => open.extend(part.child_by_field_name("body")),
                "impl_item" if part.child_by_field_name("trait").is_none() => {
                    let Some(body) = part.child_by_field_name("body") else {
                        continue;
                    };
                    let mut cursor = body.walk();
                    for function in body.named_children(&mut cursor).filter(|n| n.kind() == "function_item") {
                        let mut cursor = function.walk();
                        let first = function.named_children(&mut cursor).next();
                        let is_given = first.is_some_and(|n| n.kind() == "visibility_modifier");
                        let name = function.child_by_field_name("name").filter(|_| !is_given);
                        let name = name.and_then(|name| name.utf8_text(src).ok());
                        found.extend(name.map(|name| (name, function.start_position().row as i64 + 1)));
                    }
                }
                _ => {}
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use crate::parse_file;
    use argus_core::{fact, kept};

    /// The functions of a file that are kept, as `why: name name`.
    fn kept_in(path: &str, code: &str) -> Vec<String> {
        let parsed = parse_file(path, "shop", code.as_bytes(), "h").unwrap().unwrap();
        let facts = parsed.facts.iter().filter(|f| f.kind == fact::KEPT);
        let mut said: Vec<String> = facts
            .map(|f| format!("{}: {}", f.key, f.target.replace('\n', " ")))
            .collect();
        said.sort();
        said
    }

    fn inside(names: &str) -> Vec<String> {
        vec![format!("{}: {names}", kept::INSIDE)]
    }

    fn returned(names: &str) -> Vec<String> {
        vec![format!("{}: {names}", kept::RETURNED)]
    }

    #[test]
    fn a_function_in_a_function_of_python_is_kept() {
        let code = "def serve(jobs):\n    def settle(job):\n        return job.done\n\n    \
                    async def run():\n        settle(jobs[0])\n\n    asyncio.run(run())\n\n\n\
                    class Cart:\n    def total(self):\n        def add(a, b):\n            return a + b\n\n        \
                    return reduce(add, self.items)\n";
        assert_eq!(
            kept_in("shop/jobs.py", code),
            inside("Cart.total.add serve.run serve.settle")
        );
    }

    #[test]
    fn a_function_that_is_handed_out_under_its_name_is_not_kept() {
        for handed in [
            "Hooks(on_save=on_save)",
            "Hooks(on_save=partial(on_save, 1))",
            "Hooks(on_save=lambda cart: on_save(cart))",
            "hooks = {\"on_save\": on_save}",
            "hooks.on_save = on_save",
            "hooks[\"on_save\"] = on_save",
            "setattr(hooks, \"on_save\", on_save)",
        ] {
            let code = format!("def connect(hooks):\n    def on_save(cart):\n        pass\n\n    {handed}\n");
            assert_eq!(kept_in("shop/hooks.py", &code), [""; 0], "{handed}");
        }
        for not in [
            "run(on_save)",
            "Hooks(on_save=on_save(1))",
            "Hooks(on_save=self.on_save)",
            "Hooks(on_load=on_save)",
            "hooks.on_load = on_save",
        ] {
            let code = format!("def connect(hooks):\n    def on_save(cart):\n        pass\n\n    {not}\n");
            assert_eq!(kept_in("shop/hooks.py", &code), inside("connect.on_save"), "{not}");
        }
    }

    #[test]
    fn what_another_function_hands_out_under_a_name_is_something_else() {
        let code = "def one():\n    def edges(d):\n        return d\n\n    return edges(1)\n\n\n\
                    def two(edges):\n    return Graph(edges=edges)\n";
        assert_eq!(kept_in("shop/graph.py", code), inside("one.edges"));
    }

    #[test]
    fn a_function_that_is_returned_can_have_its_name_there() {
        for given in [
            "return load",
            "return load, 1",
            "return (load if fast else None)",
            "yield load",
        ] {
            let code = format!("def make(fast):\n    def load(id):\n        return id\n\n    {given}\n");
            assert_eq!(kept_in("shop/make.py", &code), returned("make.load"), "{given}");
        }
        let script = "export function make() {\n  const load = (id) => id;\n  return [load, 1] as const;\n}\n";
        assert_eq!(kept_in("src/make.ts", script), returned("make.load"));
    }

    #[test]
    fn a_function_that_a_module_does_not_export_is_kept() {
        let code = "import { db } from './db';\n\nfunction settle() {}\nconst wait = async () => {};\n\
                    function open() {}\nfunction close() {}\nfunction stop() {}\nfunction list() {}\n\
                    export function save() {}\nexport const load = () => {};\nexport { open, close as shut };\n\
                    export const api = { stop, list: () => list() };\nexport default function main() {}\n";
        assert_eq!(kept_in("src/orders.ts", code), inside("settle wait"));
        // Another script of the same page knows them all.
        assert_eq!(kept_in("web/orders.js", "function settle() {}\nsettle();\n"), [""; 0]);
    }

    #[test]
    fn a_module_of_node_exports_too() {
        let code = "const db = require('./db');\n\nfunction settle() {}\nfunction save() {}\nfunction load() {}\n\
                    function open() {}\nmodule.exports = { save };\nmodule.exports.load = load;\n\
                    exports.open = open;\n";
        assert_eq!(kept_in("src/orders.js", code), inside("settle"));
        let whole = "const db = require('./db');\nfunction save() {}\nfunction settle() {}\nmodule.exports = save;\n";
        assert_eq!(kept_in("src/save.js", whole), inside("settle"));
    }

    #[test]
    fn what_stands_in_a_component_is_kept_unless_it_is_handed_on() {
        let code = "import { List } from './list';\n\nexport function Cart({ items }) {\n  \
                    const clear = () => {};\n  const onPick = (id) => {};\n  function pay() {}\n  \
                    return <List onClick={() => clear()} onPick={onPick} store={{ pay }} />;\n}\n";
        assert_eq!(kept_in("src/Cart.tsx", code), inside("Cart.clear"));
    }

    #[test]
    fn a_function_in_an_object_that_is_made_is_not_kept() {
        let code = "export function connect() {\n  return {\n    async status(id) {\n      return id;\n    },\n    \
                    close: () => {},\n  };\n}\n";
        assert_eq!(kept_in("src/connect.ts", code), [""; 0]);
    }

    #[test]
    fn a_method_of_rust_without_pub_is_kept_unless_it_is_of_a_trait() {
        let code =
            "pub struct Cart;\n\nimpl Cart {\n    pub fn total(&self) -> u8 {\n        self.sum()\n    }\n\n    \
                    /// Adds all.\n    #[inline]\n    fn sum(&self) -> u8 {\n        1\n    }\n\n    \
                    pub(crate) fn clear(&self) {}\n}\n\nimpl Load for Cart {\n    fn load(&self) {}\n}\n\n\
                    mod inner {\n    use super::Cart;\n\n    impl Cart {\n        async fn wait(&self) {}\n    }\n}\n";
        let said = kept_in("src/cart.rs", code);
        assert_eq!(said, [format!("{}: Cart.sum inner.Cart.wait", kept::PRIVATE)]);
    }
}
