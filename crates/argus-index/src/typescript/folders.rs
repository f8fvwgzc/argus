//! Routes that come from the folder a file is in: Next.js (`app/**/route.ts`,
//! `pages/api/**`) and SvelteKit (`src/routes/**/+server.ts`).
//!
//! A file says which methods it answers, and with what. Which path that is, and
//! whether there is such a project at all, stands in other files: the settings of
//! the framework and `package.json`, whose facts are read here too.
//! `argus-resolve` puts the three together.

use super::strings::{dotted, plain_string};
use super::{arguments, children_of_kind, exports_target, is_function_value, lines, text, unwrap, Ctx, ExportsTarget};
use crate::facts::{fact_about, fact_site};
use crate::{is_of_tests, TEST_DIRS};
use argus_core::{fact, folders, kind, project, FactSite};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser};

const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// How far a value is followed from name to name and from call to call.
const STEPS: usize = 8;

/// A method that the file answers.
#[derive(Debug, Default)]
pub(super) struct Answer {
    method: &'static str,
    /// The name that the export declares: `GET` of `export const GET = ...`, and
    /// `default` for a value without a name. "" when it declares none.
    declares: String,
    /// The function or constant that the export only names: `list` of
    /// `export { list as GET }` and of `export const GET = list`, `books.list` of
    /// `export const GET = books.list`.
    names: String,
    /// `export { GET } from "./list"`: `names` is no name of this file.
    from_elsewhere: bool,
    /// What is given to the wrapper: `list` and `ADMIN` of `withRole(list, ADMIN)`.
    wraps: Vec<String>,
    lines: (i64, i64),
}

impl Ctx<'_> {
    /// Whether `name` is a constant of the file that answers requests, so that
    /// what a wrapper returns has a symbol of its own. `GET` of
    /// `export const GET = list` is only another name, when `list` is in the file.
    pub(super) fn answers_with(&self, name: &str) -> bool {
        self.answers.iter().any(|a| {
            let has_own = a.names.is_empty() || self.is_import(&a.names);
            (a.declares == name && has_own) || (a.names == name && !a.from_elsewhere)
        })
    }

    /// Whether `books` of `books.list` is imported.
    fn is_import(&self, written: &str) -> bool {
        self.import_sources.contains_key(first_part(written))
    }

    /// The names by which an `export { GET } from "..."` in these lines answers requests.
    pub(super) fn handed_on(&self, (first, last): (i64, i64)) -> Vec<String> {
        let here = |a: &&Answer| a.from_elsewhere && first <= a.lines.0 && a.lines.1 <= last;
        self.answers.iter().filter(here).map(|a| a.declares.clone()).collect()
    }
}

fn first_part(written: &str) -> &str {
    written.split('.').next().unwrap_or(written)
}

/// How a framework goes by the folders of this file, if one does.
pub(super) fn way_of(path: &str) -> Option<&'static str> {
    let (folder, file) = path.rsplit_once('/')?;
    let folders: Vec<&str> = folder.split('/').collect();
    let is_left_out = |f: &&str| matches!(*f, "node_modules" | ".next" | "dist");
    if super::is_test_file(file) || file.contains(".stories.") || folders.iter().any(is_left_out) {
        return None;
    }
    let first = |wanted: [&str; 2]| folders.windows(2).position(|two| two == wanted);
    let (way, at) = match file.split('.').next()? {
        "+server" => (folders::SVELTEKIT, first(["src", "routes"])?),
        stem => {
            let api = first(["pages", "api"]).or_else(|| {
                let is_api = stem == "api" && folders.last() == Some(&"pages");
                is_api.then(|| folders.len() - 1)
            });
            let app = folders.iter().position(|f| *f == "app").filter(|_| stem == "route");
            match (app, api) {
                (Some(app), Some(api)) if api < app => (folders::NEXT_PAGES, api),
                (Some(app), _) => (folders::NEXT_APP, app),
                (None, api) => (folders::NEXT_PAGES, api?),
            }
        }
    };
    // A project in a folder `tests` is there for the tests. Below the project the
    // folder is a part of the path: `app/api/tests/route.ts`.
    let (above, below) = folders.split_at(at);
    let is_for_tests =
        is_of_tests(above.iter().copied()) || below.iter().any(|f| f.starts_with("__") && TEST_DIRS.contains(f));
    (!is_for_tests).then_some(way)
}

/// The method that a file answers with what it exports under `name`.
fn method_of(way: &str, name: &str) -> Option<&'static str> {
    match (way, name) {
        // The one function is asked for every method.
        (folders::NEXT_PAGES, "default") | (folders::SVELTEKIT, "fallback") => Some("ANY"),
        (folders::NEXT_PAGES, _) => None,
        _ => METHODS.into_iter().find(|m| *m == name),
    }
}

/// What the exports of the file answer.
pub(super) fn answers(root: Node, ctx: &Ctx) -> Vec<Answer> {
    let Some(way) = way_of(ctx.path) else {
        return Vec::new();
    };
    let src = ctx.src;
    let values = constants(root, src);
    let mut found = Vec::new();
    let mut add = |exported: &str, at: Node, mut answer: Answer, value: Option<Node>| {
        let Some(method) = method_of(way, exported) else { return };
        (answer.method, answer.lines) = (method, lines(at));
        if let Some(name) = value.and_then(|v| name_of(v, &values, ctx)) {
            answer.names = name;
        }
        let named = values.get(answer.names.as_str()).copied();
        let behind = named.filter(|_| !answer.from_elsewhere).or(value);
        // A text, a number or an object answers nothing.
        if !behind.is_none_or(|v| can_be_function(v, &values, src, 0)) {
            return;
        }
        answer.wraps = behind.and_then(|v| wrapped(v, &values, src, 0)).unwrap_or_default();
        found.push(answer);
    };
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        match statement.kind() {
            "export_statement" => exported(statement, src, &mut add),
            // `module.exports = handler`
            "expression_statement" => {
                let assigned = statement.named_child(0).filter(|e| e.kind() == "assignment_expression");
                let whole = assigned.filter(|e| {
                    let left = e.child_by_field_name("left");
                    left.is_some_and(|left| exports_target(left, src) == Some(ExportsTarget::Whole))
                });
                if let Some(value) = whole.and_then(|e| e.child_by_field_name("right")) {
                    default_value(value, src, statement, &mut add);
                }
            }
            _ => {}
        }
    }
    found
}

fn exported<'t>(statement: Node<'t>, src: &[u8], add: &mut impl FnMut(&str, Node<'t>, Answer, Option<Node<'t>>)) {
    let mut c = statement.walk();
    let words: Vec<&str> = statement.children(&mut c).map(|n| n.kind()).collect();
    if words.contains(&"type") {
        return;
    }
    let declares = |name: &str| Answer {
        declares: name.to_string(),
        ..Answer::default()
    };
    let from_elsewhere = statement.child_by_field_name("source").is_some();
    for clause in children_of_kind(statement, "export_clause") {
        for item in children_of_kind(clause, "export_specifier") {
            let Some(name) = item.child_by_field_name("name") else {
                continue;
            };
            let given = text(item.child_by_field_name("alias").unwrap_or(name), src);
            let names = if from_elsewhere { given } else { text(name, src) };
            let answer = Answer {
                names: names.to_string(),
                from_elsewhere,
                // Declared nowhere, and the only name it has when `names` is found nowhere.
                ..declares(given)
            };
            let is_type = item.child(0).is_some_and(|n| n.kind() == "type");
            if !is_type {
                add(given, item, answer, None);
            }
        }
    }
    if let Some(value) = statement.child_by_field_name("value") {
        return default_value(value, src, statement, add);
    }
    let Some(declaration) = statement.child_by_field_name("declaration") else {
        return;
    };
    match declaration.kind() {
        "function_declaration" | "generator_function_declaration" => {
            let name = declaration
                .child_by_field_name("name")
                .map_or("default", |n| text(n, src));
            let given = if words.contains(&"default") { "default" } else { name };
            add(given, statement, declares(name), None);
        }
        "lexical_declaration" | "variable_declaration" => {
            for declarator in children_of_kind(declaration, "variable_declarator") {
                let Some(value) = declarator.child_by_field_name("value").map(unwrap) else {
                    continue;
                };
                // What `{ GET, POST } = handlers` takes out of an object is not the object.
                let is_one = declarator.child_by_field_name("name").map(|n| n.kind()) == Some("identifier");
                for name in declared(declarator, src) {
                    add(name, statement, declares(name), is_one.then_some(value));
                }
            }
        }
        _ => {}
    }
}

/// `export default value`, where the value can be a function.
fn default_value<'t>(
    value: Node<'t>,
    src: &[u8],
    at: Node<'t>,
    add: &mut impl FnMut(&str, Node<'t>, Answer, Option<Node<'t>>),
) {
    let value = unwrap(value);
    let own = value.child_by_field_name("name").filter(|_| is_function_value(value));
    let answer = Answer {
        declares: match value.kind() {
            "identifier" => String::new(),
            _ => own.map_or("default", |n| text(n, src)).to_string(),
        },
        ..Answer::default()
    };
    add("default", at, answer, Some(value));
}

/// The name that a value is when it is only another one for a function: `list`, and
/// `books.list` when `books` is imported, or an object or a class of the file. What
/// any other object has under a name nobody can look up.
fn name_of(value: Node, values: &HashMap<&str, Node>, ctx: &Ctx) -> Option<String> {
    let written = dotted(value, ctx.src)?;
    let holds = values.get(first_part(&written)).map(|v| v.kind());
    let is_known = match holds {
        Some(kind) => matches!(kind, "object" | "class" | "class_declaration"),
        None => ctx.is_import(&written),
    };
    (value.kind() == "identifier" || is_known).then_some(written)
}

/// Whether a value can be a function when the program runs.
fn can_be_function(value: Node, values: &HashMap<&str, Node>, src: &[u8], depth: usize) -> bool {
    if depth > STEPS {
        return false;
    }
    let can_be = |value: Node| can_be_function(value, values, src, depth + 1);
    let one_of = |fields: [&str; 2]| {
        let parts = fields.iter().filter_map(|f| value.child_by_field_name(f));
        parts.map(unwrap).any(can_be)
    };
    match value.kind() {
        "call_expression" | "member_expression" | "subscript_expression" => true,
        "identifier" => values.get(text(value, src)).is_none_or(|v| can_be(*v)),
        // `isLive ? list : listOfTests`
        "ternary_expression" => one_of(["consequence", "alternative"]),
        "binary_expression" => {
            let operator = value.child_by_field_name("operator").map(|o| o.kind());
            matches!(operator, Some("||" | "&&" | "??")) && one_of(["left", "right"])
        }
        _ => is_function_value(value),
    }
}

/// The names a declarator binds: `GET` of `GET = ...`, both of `{ GET, POST } = ...`.
pub(super) fn declared<'s>(declarator: Node, src: &'s [u8]) -> Vec<&'s str> {
    let Some(name) = declarator.child_by_field_name("name") else {
        return Vec::new();
    };
    if name.kind() == "identifier" {
        return vec![text(name, src)];
    }
    let mut c = name.walk();
    let parts = name.named_children(&mut c).filter(|_| name.kind() == "object_pattern");
    let bound = parts.filter_map(|part| match part.kind() {
        "shorthand_property_identifier_pattern" => Some(part),
        "pair_pattern" => part.child_by_field_name("value").filter(|v| v.kind() == "identifier"),
        _ => None,
    });
    bound.map(|n| text(n, src)).collect()
}

/// The variables that the file declares outside of functions, with their values.
/// A class or an enum is its own value.
fn constants<'t, 's>(root: Node<'t>, src: &'s [u8]) -> HashMap<&'s str, Node<'t>> {
    let mut found = HashMap::new();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let declaration = statement.child_by_field_name("declaration").unwrap_or(statement);
        if matches!(
            declaration.kind(),
            "class_declaration" | "abstract_class_declaration" | "enum_declaration"
        ) {
            let name = declaration.child_by_field_name("name");
            found.extend(name.map(|name| (text(name, src), declaration)));
        }
        for declarator in children_of_kind(declaration, "variable_declarator") {
            let name = declarator
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier");
            if let (Some(name), Some(value)) = (name, declarator.child_by_field_name("value")) {
                found.insert(text(name, src), unwrap(value));
            }
        }
    }
    found
}

/// The names among what a wrapper is given, also through several wrappers: `list`
/// and `ADMIN` of `withRole(withLog(list), ADMIN, { strict: true })`. `None` when a
/// function is written right there.
fn wrapped(call: Node, values: &HashMap<&str, Node>, src: &[u8], depth: usize) -> Option<Vec<String>> {
    let mut found = Vec::new();
    if call.kind() != "call_expression" || depth > STEPS {
        return Some(found);
    }
    for argument in arguments(call).into_iter().map(unwrap) {
        if is_function_value(argument) {
            return None;
        }
        if argument.kind() == "call_expression" {
            found.extend(wrapped(argument, values, src, depth + 1)?);
            continue;
        }
        let Some(name) = dotted(argument, src) else { continue };
        match values.get(name.as_str()).filter(|v| v.kind() == "call_expression") {
            // `const logged = withLog(list)`
            Some(value) => found.extend(wrapped(*value, values, src, depth + 1).unwrap_or_default()),
            None => found.push(name),
        }
    }
    Some(found)
}

/// Writes down what the file answers, now that all its symbols are known.
pub(super) fn settle(ctx: &mut Ctx) {
    let Some(way) = way_of(ctx.path) else { return };
    let functions: HashMap<String, String> = ctx
        .out
        .symbols
        .iter()
        .filter(|s| s.kind == kind::FUNCTION || s.kind == kind::METHOD)
        .map(|s| (s.qualified_name.clone(), s.id.clone()))
        .collect();
    let module = ctx.out.symbols[0].id.clone();
    for answer in std::mem::take(&mut ctx.answers) {
        let own = |name: &str| functions.get(&format!("{}.{name}", ctx.module_qn)).cloned();
        let declared = own(&answer.declares).unwrap_or_else(|| module.clone());
        let named = own(&answer.names).filter(|_| !answer.from_elsewhere);
        let is_imported = answer.from_elsewhere || ctx.is_import(&answer.names);
        let mut found = vec![match named {
            Some(function) => (function, "", true),
            None if is_imported => (declared, answer.names.as_str(), true),
            None => (declared, "", true),
        }];
        // Whether a wrapper calls the function it is given is not written here. Which
        // of the imported names is a function is written in their files.
        for name in &answer.wraps {
            match own(name) {
                Some(function) if function == found[0].0 => {}
                Some(function) => found.push((function, "", false)),
                None if ctx.is_import(name) => found.push((module.clone(), name, false)),
                None => {}
            }
        }
        for (symbol, target, literal) in found {
            let (path, lines) = (ctx.path, answer.lines);
            let said = fact_site(path, &symbol, fact::API_BY_FOLDER, way, answer.method, lines, literal);
            ctx.out.facts.push(fact_about(target, said));
        }
    }
}

// ---------------------------------------------------------------------------
// The project around the folders
// ---------------------------------------------------------------------------

/// What `next.config.*` and `svelte.config.*` say about all routes.
pub(super) fn settings(root: Node, ctx: &mut Ctx) {
    let file = ctx.path.rsplit('/').next().unwrap_or(ctx.path);
    let framework = match file.split_once(".config.") {
        Some(("next", "js" | "mjs" | "cjs" | "ts" | "mts")) => project::NEXT,
        Some(("svelte", "js" | "mjs" | "ts")) => project::SVELTEKIT,
        _ => return,
    };
    let mut read = Settings::default();
    let values = constants(root, ctx.src);
    let own = own_functions(root, &values, ctx);
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        let value = match statement.kind() {
            "export_statement" => statement.child_by_field_name("value"),
            "expression_statement" => statement.named_child(0).and_then(|e| {
                let target = exports_target(e.child_by_field_name("left")?, ctx.src)?;
                e.child_by_field_name("right")
                    .filter(|_| target == ExportsTarget::Whole)
            }),
            _ => None,
        };
        // `export default async function config() { return { ... } }`
        let function = statement.child_by_field_name("declaration");
        if let Some(value) = value.or(function.filter(|f| f.kind() == "function_declaration")) {
            read.value(value, &values, ctx.src, 0);
            read.is_open |= calls_any(value, &own, ctx.src);
        }
    }
    let base = match framework {
        project::NEXT => inner(&read.objects, "basePath", ctx.src),
        _ => {
            let kits = inner(&read.objects, "kit", ctx.src);
            // Svelte alone has such a file too, and no routes.
            if kits.is_empty() {
                return;
            }
            inner(&inner(&kits, "paths", ctx.src), "base", ctx.src)
        }
    };
    let is_whole = !read.objects.is_empty() && !read.is_open;
    let known = match base.as_slice() {
        _ if read.is_either || is_set_later(root, "basePath", ctx.src) => None,
        [] => is_whole.then(String::new),
        // `{ basePath: "/library", ...shared }`
        [value] if !is_whole && comes_before_more(*value) => None,
        // `{ basePath }`
        [value] if value.kind() == "shorthand_property_identifier" => ctx.const_text(text(*value, ctx.src), None),
        [value] => ctx
            .key_of(*value, None)
            .map(|(key, _)| key)
            .filter(|key| !key.contains("${")),
        _ => None,
    };
    let mut said = vec![(project::SETTINGS, known, root)];
    said.extend(inner(&read.objects, "pageExtensions", ctx.src).into_iter().map(|list| {
        let mut c = list.walk();
        let items: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
        let written: Option<Vec<String>> = items.iter().map(|n| plain_string(*n, ctx.src)).collect();
        let written = written.filter(|_| list.kind() == "array");
        (project::ENDINGS, written.map(|w| w.join(" ")), list)
    }));
    let module = ctx.out.symbols[0].id.clone();
    for (detail, known, at) in said {
        let is_known = known.is_some();
        let said = fact_site(
            ctx.path,
            &module,
            fact::WEB_PROJECT,
            framework,
            detail,
            lines(at),
            is_known,
        );
        ctx.out.facts.push(fact_about(&known.unwrap_or_default(), said));
    }
}

/// The objects that a settings file can give to its framework.
#[derive(Default)]
struct Settings<'t> {
    objects: Vec<Node<'t>>,
    /// A part of the settings is not written in the file.
    is_open: bool,
    /// A function returns one object or another.
    is_either: bool,
}

impl<'t> Settings<'t> {
    /// Follows a value to its objects: through a constant, the calls that wrap it
    /// (`withMDX(config)`) and the function that returns it.
    fn value(&mut self, value: Node<'t>, values: &HashMap<&str, Node<'t>>, src: &[u8], depth: usize) {
        let value = unwrap(value);
        if depth > STEPS {
            self.is_open = true;
            return;
        }
        match value.kind() {
            "object" => {
                self.objects.push(value);
                for spread in children_of_kind(value, "spread_element") {
                    match spread.named_child(0) {
                        Some(inner) => self.value(inner, values, src, depth + 1),
                        None => self.is_open = true,
                    }
                }
            }
            "identifier" if values.contains_key(text(value, src)) => {
                self.value(values[text(value, src)], values, src, depth + 1);
            }
            "call_expression" => {
                // Beside the settings there can be options of the wrapper.
                let mut is_found = false;
                for argument in arguments(value) {
                    let mut one = Settings::default();
                    one.value(argument, values, src, depth + 1);
                    is_found |= !one.objects.is_empty() && !one.is_open;
                    self.is_either |= one.is_either;
                    self.objects.extend(one.objects);
                }
                self.is_open |= !is_found;
            }
            _ if is_function_value(value) || value.kind() == "function_declaration" => {
                let Some(body) = value.child_by_field_name("body") else {
                    return;
                };
                if body.kind() != "statement_block" {
                    return self.value(body, values, src, depth + 1);
                }
                let mut own = values.clone();
                let mut stack = vec![body];
                let mut returned = Vec::new();
                while let Some(node) = stack.pop() {
                    match node.kind() {
                        "return_statement" => returned.extend(node.named_child(0)),
                        "variable_declarator" => {
                            let name = node.child_by_field_name("name").map_or("", |n| text(n, src));
                            let value = node.child_by_field_name("value");
                            own.extend(value.map(|v| (name, unwrap(v))));
                        }
                        _ if is_function_value(node) => continue,
                        _ => {
                            let mut c = node.walk();
                            stack.extend(node.named_children(&mut c));
                        }
                    }
                }
                self.is_open |= returned.is_empty();
                self.is_either |= returned.len() > 1;
                for value in returned {
                    self.value(value, &own, src, depth + 1);
                }
            }
            _ => self.is_open = true,
        }
    }
}

/// The functions that the project itself wrote, here or in another file: a wrapper
/// among them can put anything into the settings. Those of packages leave the path
/// alone.
fn own_functions<'t>(root: Node<'t>, values: &HashMap<&'t str, Node<'t>>, ctx: &'t Ctx) -> HashSet<&'t str> {
    let functions = children_of_kind(root, "function_declaration").into_iter();
    let functions = functions.filter_map(|f| f.child_by_field_name("name"));
    let mut own: HashSet<&str> = functions.map(|n| text(n, ctx.src)).collect();
    own.extend(
        values
            .iter()
            .filter(|(_, v)| is_function_value(**v))
            .map(|(name, _)| *name),
    );
    let from_files = ctx
        .import_sources
        .iter()
        .filter(|(_, (module, _))| module.starts_with('.'));
    own.extend(from_files.map(|(name, _)| name.as_str()));
    own
}

/// Whether the value is what one of the functions returns: `withBase(config)`.
fn calls_any(value: Node, functions: &HashSet<&str>, src: &[u8]) -> bool {
    let mut open = vec![unwrap(value)];
    while let Some(call) = open.pop().filter(|v| v.kind() == "call_expression") {
        let function = call.child_by_field_name("function").map(unwrap);
        if function.is_some_and(|f| functions.contains(text(f, src))) {
            return true;
        }
        open.extend(function);
        open.extend(arguments(call).into_iter().map(unwrap));
    }
    false
}

/// Whether other settings are spread into the object behind this value.
fn comes_before_more(value: Node) -> bool {
    let pair = value.parent().filter(|p| p.kind() == "pair").unwrap_or(value);
    let mut next = pair.next_named_sibling();
    while let Some(sibling) = next {
        if sibling.kind() == "spread_element" {
            return true;
        }
        next = sibling.next_named_sibling();
    }
    false
}

/// What some objects have under a name.
fn inner<'t>(objects: &[Node<'t>], name: &str, src: &[u8]) -> Vec<Node<'t>> {
    let found = objects.iter().filter_map(|o| super::object_prop(*o, name, src));
    found.collect()
}

/// `config.basePath = ...` somewhere in the file.
fn is_set_later(root: Node, name: &str, src: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let target = node
            .child_by_field_name("left")
            .filter(|_| node.kind() == "assignment_expression");
        let property = target.and_then(|t| t.child_by_field_name("property"));
        if property.is_some_and(|p| text(p, src) == name) {
            return true;
        }
        let mut c = node.walk();
        stack.extend(node.named_children(&mut c));
    }
    false
}

/// The frameworks that a `package.json` has among its dependencies. Those that a
/// library only expects around it (`peerDependencies`) make no project.
pub(crate) fn dependencies(path: &str, module: &str, json: &str) -> Vec<FactSite> {
    let known = [("\"next\"", project::NEXT), ("\"@sveltejs/kit\"", project::SVELTEKIT)];
    if !known.iter().any(|(name, _)| json.contains(name)) {
        return Vec::new();
    }
    // JSON is an expression of JavaScript.
    let whole = format!("({})", json.trim_start_matches('\u{feff}'));
    let mut parser = Parser::new();
    let tree = match parser.set_language(&super::grammar("package.js")) {
        Ok(()) => crate::within::parse(&mut parser, whole.as_bytes()),
        Err(_) => None,
    };
    let Some(tree) = tree else { return Vec::new() };
    let src = whole.as_bytes();
    let statement = tree.root_node().named_child(0);
    let Some(object) = statement.and_then(|s| s.named_child(0)).map(unwrap) else {
        return Vec::new();
    };
    let mut found: Vec<FactSite> = Vec::new();
    for list in ["dependencies", "devDependencies"] {
        let Some(list) = super::object_prop(object, list, src) else {
            continue;
        };
        for pair in children_of_kind(list, "pair") {
            let key = pair.child_by_field_name("key").map_or("", |k| text(k, src));
            let Some((_, framework)) = known.iter().find(|(name, _)| *name == key) else {
                continue;
            };
            if !found.iter().any(|f| f.key == *framework) {
                found.push(fact_site(
                    path,
                    module,
                    fact::WEB_PROJECT,
                    framework,
                    project::DEPENDS,
                    lines(pair),
                    true,
                ));
            }
        }
    }
    found
}
