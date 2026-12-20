//! Languages read through a tags query in which a bare call can be a call of a
//! local value: a closure (`let fail = |..|`, `fail := func(..)`), a parameter
//! (`handler`) or a loop variable. Their blocks are scopes, and a name is bound
//! from its declaration on (`let load = load(x)` still calls the function).
//!
//! One walk serves all of them; [`LANGS`] says which syntax opens a scope and
//! which binds names. A language where a variable is called in another way than a
//! function (Ruby, PHP, Java, Elixir), or that skips values when it looks for a
//! function (R), is not in the table.

use super::{children, Bound, Frame, Given, Meaning, Scopes};
use argus_core::{bound, lang};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser};
use tree_sitter_language::LanguageFn;

/// A syntax node that binds names. A part is the name of a field, the kind of a
/// child, or `0` for the first child.
struct Binder {
    node: &'static str,
    /// The parts that hold the names.
    names: &'static [&'static str],
    /// The parts that are evaluated before the names are bound, in a node that is
    /// a scope of its own (`for x in load()`).
    first: &'static [&'static str],
}

struct Syntax {
    langs: &'static [&'static str],
    /// Nodes whose bindings end with them.
    scopes: &'static [&'static str],
    binders: &'static [Binder],
}

const fn binds(node: &'static str, names: &'static [&'static str]) -> Binder {
    Binder {
        node,
        names,
        first: &[],
    }
}

static LANGS: &[Syntax] = &[
    Syntax {
        langs: &[lang::RUST],
        scopes: &[
            "function_item",
            "closure_expression",
            "block",
            "declaration_list",
            "if_expression",
            "while_expression",
            "for_expression",
            "match_arm",
        ],
        binders: &[
            binds("parameter", &["pattern"]),
            binds(
                "closure_parameters",
                &["identifier", "tuple_pattern", "reference_pattern"],
            ),
            binds("let_declaration", &["pattern"]),
            binds("let_condition", &["pattern"]),
            binds("match_arm", &["pattern"]),
            Binder {
                node: "for_expression",
                names: &["pattern"],
                first: &["value"],
            },
        ],
    },
    Syntax {
        langs: &[lang::GO],
        scopes: &[
            "function_declaration",
            "method_declaration",
            "func_literal",
            // A function type names its parameters too.
            "function_type",
            "method_elem",
            "block",
            "if_statement",
            "for_statement",
            "expression_switch_statement",
            "type_switch_statement",
            "expression_case",
            "type_case",
            "default_case",
            "communication_case",
        ],
        binders: &[
            binds("parameter_declaration", &["name"]),
            binds("variadic_parameter_declaration", &["name"]),
            binds("short_var_declaration", &["left"]),
            binds("var_spec", &["name"]),
            binds("const_spec", &["name"]),
            binds("range_clause", &["left"]),
            binds("receive_statement", &["left"]),
            Binder {
                node: "type_switch_statement",
                names: &["alias"],
                first: &["value"],
            },
        ],
    },
    Syntax {
        langs: &[lang::C, lang::CPP, lang::CUDA, lang::OBJC],
        scopes: &[
            "function_definition",
            "method_definition",
            "lambda_expression",
            "block_literal",
            "field_declaration",
            "type_definition",
            "compound_statement",
            "for_statement",
            "for_range_loop",
            "if_statement",
            "while_statement",
            "switch_statement",
            "catch_clause",
        ],
        binders: &[
            binds("parameter_declaration", &["declarator"]),
            binds("optional_parameter_declaration", &["declarator"]),
            binds("method_parameter", &["identifier"]),
            binds("lambda_capture_initializer", &["left"]),
            binds("declaration", &["declarator"]),
            Binder {
                node: "for_range_loop",
                names: &["declarator"],
                first: &["right"],
            },
        ],
    },
    Syntax {
        langs: &[lang::CSHARP],
        scopes: &[
            "method_declaration",
            "constructor_declaration",
            "local_function_statement",
            "lambda_expression",
            "anonymous_method_expression",
            "delegate_declaration",
            "block",
            "for_statement",
            "foreach_statement",
            "using_statement",
            "switch_section",
            "switch_expression_arm",
            "declaration_list",
        ],
        binders: &[
            binds("parameter", &["name"]),
            binds("lambda_expression", &["implicit_parameter"]),
            binds("variable_declarator", &["name", "tuple_pattern"]),
            binds("declaration_pattern", &["name"]),
            binds("declaration_expression", &["name"]),
            Binder {
                node: "foreach_statement",
                names: &["left"],
                first: &["right"],
            },
        ],
    },
    Syntax {
        langs: &[lang::KOTLIN],
        scopes: &[
            "class_declaration",
            "class_body",
            "function_declaration",
            "secondary_constructor",
            "anonymous_function",
            "lambda_literal",
            "block",
            "for_statement",
            "when_expression",
            "catch_block",
        ],
        binders: &[
            binds("class_parameter", &["identifier"]),
            binds("parameter", &["identifier"]),
            binds(
                "lambda_parameters",
                &["variable_declaration", "multi_variable_declaration"],
            ),
            binds(
                "property_declaration",
                &["variable_declaration", "multi_variable_declaration"],
            ),
            binds("for_statement", &["variable_declaration", "multi_variable_declaration"]),
        ],
    },
    Syntax {
        langs: &[lang::SWIFT],
        scopes: &[
            "class_body",
            "function_declaration",
            "init_declaration",
            "lambda_literal",
            "function_body",
            "statements",
            "if_statement",
            "while_statement",
            "for_statement",
            "catch_block",
        ],
        binders: &[
            binds("parameter", &["name"]),
            binds("lambda_parameter", &["name"]),
            binds("property_declaration", &["name"]),
            binds("guard_statement", &["bound_identifier"]),
            Binder {
                node: "if_statement",
                names: &["bound_identifier"],
                first: &["condition"],
            },
            Binder {
                node: "while_statement",
                names: &["bound_identifier"],
                first: &["condition"],
            },
            Binder {
                node: "for_statement",
                names: &["item"],
                first: &["collection"],
            },
        ],
    },
    Syntax {
        langs: &[lang::SCALA],
        scopes: &[
            "class_definition",
            "template_body",
            "function_definition",
            "lambda_expression",
            "block",
            "case_clause",
            "for_expression",
        ],
        binders: &[
            binds("class_parameter", &["name"]),
            binds("parameter", &["name"]),
            binds("val_definition", &["pattern"]),
            binds("var_definition", &["pattern"]),
            binds("lambda_expression", &["parameters"]),
            binds("case_clause", &["pattern"]),
            binds("enumerator", &["0"]),
        ],
    },
    Syntax {
        langs: &[lang::DART],
        scopes: &[
            "class_body",
            "function_declaration",
            "local_function_declaration",
            "method_declaration",
            // A constructor or a method without a body.
            "declaration",
            "function_expression",
            "block",
            "for_statement",
        ],
        binders: &[
            binds("formal_parameter", &["name", "identifier"]),
            binds("initialized_variable_declaration", &["name", "initialized_identifier"]),
            Binder {
                node: "for_statement",
                names: &["name"],
                first: &["value"],
            },
        ],
    },
    Syntax {
        langs: &[lang::LUA, lang::LUAU],
        scopes: &["function_declaration", "function_definition", "block", "for_statement"],
        binders: &[
            binds("parameters", &["name"]),
            binds("parameter", &["identifier"]),
            binds("variable_declaration", &["assignment_statement", "variable_list"]),
            binds("for_generic_clause", &["variable_list"]),
            binds("for_numeric_clause", &["name"]),
        ],
    },
    // `const load = util.load;` is how Zig imports a name, so a constant is not
    // taken for a value of its own.
    Syntax {
        langs: &[lang::ZIG],
        scopes: &[
            "function_declaration",
            "block",
            "for_statement",
            "for_expression",
            "while_statement",
            "while_expression",
            "if_statement",
            "if_expression",
            "switch_case",
            "catch_expression",
        ],
        binders: &[binds("parameter", &["name"]), binds("payload", &["identifier"])],
    },
];

/// Whether a local value can be called like a function in this language.
pub(crate) fn reads(lang: &str) -> bool {
    LANGS.iter().any(|s| s.langs.contains(&lang))
}

/// The bare calls of a file: the byte offsets of their names, and the names.
/// `defined` holds the offsets at which definitions are named.
pub(crate) struct Calls<'s> {
    pub at: HashMap<usize, &'s str>,
    pub defined: HashSet<usize>,
}

impl Calls<'_> {
    /// Whether the file needs a closer look: a name that is called bare is also
    /// written where it is neither called nor defined, which a binding is.
    pub fn may_be_local(&self, src: &str) -> bool {
        let called: HashSet<&str> = self.at.values().copied().collect();
        let mut rest = src;
        while let Some(start) = rest.find(|c: char| c.is_alphabetic() || c == '_') {
            let word = &rest[start..];
            let len = word
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(word.len());
            let at = src.len() - word.len();
            if called.contains(&word[..len]) && !self.at.contains_key(&at) && !self.defined.contains(&at) {
                return true;
            }
            rest = &word[len..];
        }
        false
    }
}

/// The calls whose name is a value there ([`bound::VALUE`]), or is taken from
/// elsewhere under that name ([`bound::IMPORT`]), by the byte offset of the name.
pub(crate) fn local_calls(lang: &str, language: LanguageFn, src: &[u8], calls: &Calls) -> HashMap<usize, &'static str> {
    let Some(syntax) = LANGS.iter().find(|s| s.langs.contains(&lang)) else {
        return HashMap::new();
    };
    let mut parser = Parser::new();
    let tree = match parser.set_language(&language.into()) {
        Ok(()) => parser.parse(src, None),
        Err(_) => None,
    };
    let Some(tree) = tree else { return HashMap::new() };
    let mut walk = Walk {
        syntax,
        defined: &calls.defined,
        scopes: Scopes::new(src, calls.at.keys().copied(), no_origin),
    };
    let root = tree.root_node();
    walk.scopes.frames.push(Frame::default());
    walk.children(root);
    let found = walk.scopes.finish().found;
    let local = |(at, meaning): (usize, Meaning)| match meaning {
        Meaning::Value => Some((at, bound::VALUE)),
        Meaning::Import => Some((at, bound::IMPORT)),
        _ => None,
    };
    found.into_iter().filter_map(local).collect()
}

/// What a variable holds is not followed here.
fn no_origin<'s, 't>(_: &Scopes<'s, 't>, _: usize, _: Given<'s, 't>, _: &mut Vec<usize>) -> Option<Bound<'s, 't>> {
    None
}

struct Walk<'s, 't, 'c> {
    syntax: &'static Syntax,
    defined: &'c HashSet<usize>,
    scopes: Scopes<'s, 't>,
}

/// The children of `node` that are one of `parts`.
fn parts<'t>(node: Node<'t>, parts: &[&str]) -> Vec<Node<'t>> {
    let mut c = node.walk();
    let mut found = Vec::new();
    let mut first = true;
    let mut more = c.goto_first_child();
    while more {
        let child = c.node();
        if child.is_named() {
            let field = c.field_name().unwrap_or("");
            if parts.contains(&field) || parts.contains(&child.kind()) || (first && parts.contains(&"0")) {
                found.push(child);
            }
            first = false;
        }
        more = c.goto_next_sibling();
    }
    found
}

impl<'s, 't> Walk<'s, 't, '_> {
    fn children(&mut self, node: Node<'t>) {
        self.all(&children(node));
    }

    fn all(&mut self, nodes: &[Node<'t>]) {
        if self.scopes.depth >= super::MAX_DEPTH {
            return;
        }
        self.scopes.depth += 1;
        for n in nodes {
            self.visit(*n);
        }
        self.scopes.depth -= 1;
    }

    fn visit(&mut self, node: Node<'t>) {
        if node.named_child_count() == 0 {
            self.scopes.see(node);
            return;
        }
        let binders = || self.syntax.binders.iter().filter(|b| b.node == node.kind());
        if !self.syntax.scopes.contains(&node.kind()) {
            let names: Vec<Node> = binders().flat_map(|b| parts(node, b.names)).collect();
            if names.is_empty() {
                self.children(node);
                return;
            }
            // What is written inside the declaration does not see it yet, and the
            // parameters in a type end with it.
            self.scopes.frames.push(Frame::default());
            self.children(node);
            self.scopes.frames.pop();
            self.bind(node, &names);
            return;
        }
        let names: Vec<Node> = binders().flat_map(|b| parts(node, b.names)).collect();
        let first: Vec<Node> = binders().flat_map(|b| parts(node, b.first)).collect();
        // A function of Rust sees the items around it and none of their variables.
        let outer = match node.kind() {
            "function_item" => std::mem::take(&mut self.scopes.frames),
            _ => Vec::new(),
        };
        self.scopes.frames.push(Frame::default());
        self.items(node);
        self.all(&first);
        self.bind(node, &names);
        let rest: Vec<Node> = children(node).into_iter().filter(|n| !first.contains(n)).collect();
        self.all(&rest);
        self.scopes.frames.pop();
        self.scopes.frames.splice(0..0, outer);
    }

    /// The functions and the `use`s written directly in a block hold in all of it.
    fn items(&mut self, block: Node<'t>) {
        for n in children(block) {
            let name = n.child_by_field_name("name");
            if let Some(name) = name.filter(|name| self.defined.contains(&name.start_byte())) {
                let text = self.scopes.text(name);
                self.frame().names.insert(text, Bound::Function(name));
            }
            if n.kind() == "use_declaration" {
                let path = self.scopes.text(n);
                self.imports(path, n);
            }
        }
    }

    /// `use crate::other::load;` in a function or a module. What comes from
    /// `super` or `self` is what the file has.
    fn imports(&mut self, written: &'s str, node: Node<'t>) {
        let path = written
            .trim_start_matches("pub ")
            .trim_start_matches("use ")
            .trim_start();
        if path.starts_with("super::") || path.starts_with("self::") {
            return;
        }
        for item in path.trim_end_matches(';').split([',', '{', '}']) {
            let last = item.rsplit("::").next().unwrap_or(item);
            let name = last.rsplit(" as ").next().unwrap_or(last).trim();
            if !name.is_empty() {
                self.frame().names.insert(name, Bound::Import(node, name));
            }
        }
    }

    fn frame(&mut self) -> &mut Frame<'s, 't> {
        // There is always the frame of the file.
        if self.scopes.frames.is_empty() {
            self.scopes.frames.push(Frame::default());
        }
        let last = self.scopes.frames.len() - 1;
        &mut self.scopes.frames[last]
    }

    /// Binds the name written at `leaf`, which is a part of `binder`.
    fn bind_name(&mut self, binder: Node<'t>, leaf: Node<'t>) {
        if !leaf.kind().ends_with("identifier") {
            return;
        }
        let name = self.scopes.text(leaf);
        // A definition the tags query found (`local f = function`) is that definition.
        let defined = self.defined.contains(&leaf.start_byte());
        // Kotlin: in a class, `load()` is the method before it is the property.
        let member = binder.parent().is_some_and(|p| p.kind() == "class_body");
        let hidden = member && matches!(self.frame().names.get(name), Some(Bound::Function(_)));
        // `let load = other::load;` says where the function comes from, as an import does.
        let written = self.scopes.text(binder).trim_end_matches(';');
        let taken = written.strip_suffix(name).is_some_and(|w| w.ends_with(['.', ':']));
        let bound = match (defined, taken) {
            (true, _) => Bound::Function(leaf),
            (_, true) => Bound::Import(leaf, name),
            _ => Bound::Value,
        };
        if !hidden {
            self.frame().names.insert(name, bound);
        }
    }

    /// Binds every name in `names`, which are parts of `binder`.
    fn bind(&mut self, binder: Node<'t>, names: &[Node<'t>]) {
        let mut stack = names.to_vec();
        while let Some(n) = stack.pop() {
            // `int load(void);` declares a function; `int (*load)(void);` a variable.
            let prototype = binder.kind() == "declaration"
                && n.kind() == "function_declarator"
                && n.child_by_field_name("declarator")
                    .is_some_and(|d| d.kind() == "identifier");
            if prototype || OTHER_NAMES.contains(&n.kind()) || n.kind().contains("type") {
                continue;
            }
            if n.named_child_count() == 0 {
                self.bind_name(binder, n);
                continue;
            }
            let values = parts(n, NO_NAMES);
            stack.extend(children(n).into_iter().filter(|c| !values.contains(c)));
        }
    }
}

/// Syntax in the place of a name that binds nothing: `a.b, c[i] = ...`.
const OTHER_NAMES: &[&str] = &[
    "selector_expression",
    "index_expression",
    "scoped_identifier",
    "qualified_identifier",
];

/// The parts of a pattern that name something else: a type, a default value, the
/// parameters of a function type, the guard of a match arm.
const NO_NAMES: &[&str] = &[
    "type",
    "value",
    "default_value",
    "parameters",
    "condition",
    "field_identifier",
    "expression_list",
];
