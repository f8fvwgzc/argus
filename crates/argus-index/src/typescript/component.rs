//! The component that a file of Vue, Svelte or Astro is.
//!
//! Its script is read like that of any other file. Here stands what is different: the
//! component is one symbol from the first line to the last, and the markup and the code at
//! the top of its script belong to it. In the options API of Vue its functions stand in the
//! object that the script exports.

use super::blocks::sanitise;
use super::comments::opening_comment;
use super::constants::wraps_a_function;
use super::strings::{dotted, plain_string};
use super::symbols::class_component;
use super::{
    arguments, calls, children_of_kind, exports_target, function_of, imports, is_class_value, is_function_value, lines,
    member_name, text, unwrap, uses, visit_children, visit_in, Ctx, ExportsTarget, Scope,
};
use crate::facts::{fact_about, fact_site};
use crate::markup::{is_word, pascal_case, Notes, Top};
use crate::names::{Ask, Meanings};
use crate::{cap_body, lang_of};
use argus_core::{fact, kind, lang, store, symbol_id, SymbolRec};
use std::collections::HashMap;
use tree_sitter::Node;

/// Functions of the packages for tests of Vue and Svelte that run the component they are given.
const MOUNTS: [&str; 5] = ["mount", "mountSuspended", "render", "renderSuspended", "shallowMount"];

/// Parts of the options whose functions the component has under their own names.
const WITH_NAMES: [&str; 3] = ["computed", "filters", "methods"];

/// What the reader of a script has to know of a file that is a component.
pub(crate) struct Component<'t> {
    name: String,
    /// Where each statement at the top of the file starts, and whose it is.
    places: Vec<(usize, Place)>,
    /// Where the names of components stand in the markup.
    tags: Vec<usize>,
    pub options: Option<Options<'t>>,
    /// The statements that say what the component is given.
    given: Vec<Node<'t>>,
}

/// Whose a statement at the top of the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// Other files can import what it declares.
    Module,
    Component,
    /// That is of the component too.
    Markup,
}

/// What `export default { ... }` says.
pub(crate) struct Options<'t> {
    /// The statement that has it.
    statement: Node<'t>,
    /// The object, the call that is given it, or a class.
    value: Node<'t>,
    pub object: Option<Node<'t>>,
    /// The markup sees nothing of the script but what the options name.
    pub is_all: bool,
}

/// `Button` for the tag `AppButton` of `components: { AppButton: Button }`.
#[derive(Clone)]
pub(super) struct Renamed {
    name: String,
    /// The byte where it stands in the options.
    at: usize,
}

/// Reads what is a component in the file.
pub(super) fn read<'t>(root: Node<'t>, notes: &Notes, src: &[u8]) -> Option<Component<'t>> {
    let name = notes.component.clone()?;
    let mut cursor = root.walk();
    let statements: Vec<Node> = root
        .named_children(&mut cursor)
        .filter(|n| n.kind() != "comment")
        .collect();
    let mut found = Component {
        name,
        places: Vec::new(),
        tags: notes.tags.iter().copied().collect(),
        options: options(&statements, src),
        given: Vec::new(),
    };
    if let Some(options) = &mut found.options {
        options.is_all = !notes.scripts.iter().any(|part| part.top != Top::Module);
    }
    for statement in statements {
        let script = notes.script(statement.start_byte());
        let is_own = script.is_some_and(|part| match part.top {
            Top::Module => found.options.as_ref().is_some_and(|o| o.statement == statement),
            Top::Component => statement.kind() != "export_statement" && !is_type(statement),
            Top::Instance => !is_type(statement.child_by_field_name("declaration").unwrap_or(statement)),
        });
        let place = match (script, is_own) {
            (None, _) => Place::Markup,
            (Some(_), true) => Place::Component,
            (Some(_), false) => Place::Module,
        };
        found.places.push((statement.start_byte(), place));
        let is_given = match script.map(|part| part.top) {
            // `export let note;` of Svelte 4: each one says a part of it.
            Some(Top::Instance) if statement.kind() == "export_statement" => {
                let declared = statement.child_by_field_name("declaration");
                declared.is_some_and(|d| text(d, src).starts_with("let "))
            }
            Some(_) => found.given.is_empty() && says_what_is_given(statement, src),
            None => false,
        };
        if is_given {
            found.given.push(statement);
        }
    }
    Some(found)
}

fn is_type(declaration: Node) -> bool {
    matches!(
        declaration.kind(),
        "interface_declaration" | "type_alias_declaration" | "enum_declaration"
    )
}

/// `const props = defineProps<{ order: Order }>()`, `let { note } = $props()`,
/// `const { title } = Astro.props`.
fn says_what_is_given(statement: Node, src: &[u8]) -> bool {
    let written = text(statement, src);
    matches!(
        statement.kind(),
        "lexical_declaration" | "variable_declaration" | "expression_statement"
    ) && (written.contains("defineProps") || written.contains("$props(") || written.contains("Astro.props"))
}

/// The value of `export default` and of `module.exports =`. A name stands for the constant
/// that is called so.
fn options<'t>(statements: &[Node<'t>], src: &[u8]) -> Option<Options<'t>> {
    let (statement, value) = statements.iter().find_map(|s| Some((*s, unwrap(exported(*s, src)?))))?;
    let named = |statement: &Node<'t>| {
        let declarators = children_of_kind(*statement, "variable_declarator").into_iter();
        let is_it = |d: &Node| d.child_by_field_name("name").map(|n| text(n, src)) == Some(text(value, src));
        let value = declarators.filter(is_it).find_map(|d| d.child_by_field_name("value"))?;
        Some((*statement, unwrap(value)))
    };
    let (statement, value) = match value.kind() {
        "identifier" => statements.iter().find_map(named).unwrap_or((statement, value)),
        _ => (statement, value),
    };
    let object = match value.kind() {
        "object" => Some(value),
        // `defineComponent({ ... })`, `Vue.extend({ ... })`
        "call_expression" => arguments(value).into_iter().map(unwrap).find(|a| a.kind() == "object"),
        // `@Component({ ... }) export default class OrderCard extends Vue {}`
        _ if is_class(value) => {
            let mut decorators = children_of_kind(statement, "decorator");
            decorators.extend(children_of_kind(value, "decorator"));
            let calls = decorators.into_iter().filter_map(|d| d.named_child(0));
            calls.flat_map(arguments).find(|a| a.kind() == "object")
        }
        _ => None,
    };
    Some(Options {
        statement,
        value,
        object,
        is_all: true,
    })
}

fn exported<'t>(statement: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    match statement.kind() {
        "export_statement" => {
            let mut c = statement.walk();
            let is_default = statement.children(&mut c).any(|n| n.kind() == "default");
            let value = statement.child_by_field_name("value");
            value
                .or_else(|| statement.child_by_field_name("declaration"))
                .filter(|_| is_default)
        }
        "expression_statement" => {
            let set = statement
                .named_child(0)
                .filter(|n| n.kind() == "assignment_expression")?;
            let target = exports_target(set.child_by_field_name("left")?, src)?;
            set.child_by_field_name("right")
                .filter(|_| target == ExportsTarget::Whole)
        }
        _ => None,
    }
}

fn is_class(value: Node) -> bool {
    is_class_value(value) || matches!(value.kind(), "class_declaration" | "abstract_class_declaration")
}

/// A member of an object: its key as it is written, and its value. A method is its own.
fn members<'t>(object: Node<'t>, src: &[u8]) -> Vec<(String, Node<'t>, Node<'t>)> {
    let mut cursor = object.walk();
    let members = object.named_children(&mut cursor).filter_map(|member| {
        let (key, value) = match member.kind() {
            "method_definition" => (member.child_by_field_name("name")?, member),
            "pair" => (
                member.child_by_field_name("key")?,
                unwrap(member.child_by_field_name("value")?),
            ),
            _ => return None,
        };
        let name = member_name(Some(key), src).unwrap_or_else(|| sanitise(text(key, src)));
        Some((name, member, value))
    });
    members.collect()
}

fn is_function(value: Node, src: &[u8]) -> bool {
    is_function_value(value) || value.kind() == "method_definition" || wraps_a_function(value, src)
}

impl<'t> Options<'t> {
    /// The functions of the component, by the nodes of their members: `save` for one of
    /// `methods`, `created` for a hook, `watch.total` for what runs when `total` changes.
    fn functions(&self, src: &[u8]) -> Vec<(Node<'t>, String)> {
        let mut found = Vec::new();
        for (key, member, value) in self.object.map(|o| members(o, src)).unwrap_or_default() {
            if is_function(value, src) {
                found.push((member, key));
            } else if value.kind() == "object" && (WITH_NAMES.contains(&key.as_str()) || key == "watch") {
                let around = if key == "watch" { "watch." } else { "" };
                for (name, member, value) in members(value, src) {
                    if is_function(value, src) {
                        found.push((member, format!("{around}{name}")));
                    } else if value.kind() == "object" {
                        // `total: { get() {}, set(value) {} }`, `total: { handler() {} }`
                        let inside = members(value, src).into_iter();
                        let functions = inside.filter(|(_, _, value)| is_function(*value, src));
                        found.extend(functions.map(|(_, member, _)| (member, format!("{around}{name}"))));
                    }
                }
            }
        }
        found
    }

    /// The parts whose members the markup can name, by their keys: objects, lists of names,
    /// and what a class has, as `class`.
    pub fn parts_with_names(&self, src: &[u8]) -> Vec<(String, Node<'t>)> {
        let parts = self.object.map(|o| members(o, src)).unwrap_or_default().into_iter();
        let has_names = |key: &str| WITH_NAMES.contains(&key) || matches!(key, "components" | "inject" | "props");
        let parts = parts.filter(|(key, _, value)| has_names(key) && matches!(value.kind(), "object" | "array"));
        let class = Some(self.value).filter(|v| is_class(*v));
        let class = class.and_then(|c| c.child_by_field_name("body"));
        let parts = parts.map(|(key, _, value)| (key, value));
        parts.chain(class.map(|body| ("class".to_string(), body))).collect()
    }

    /// The tags of the components that have another name in the script.
    fn renamed(&self, src: &[u8]) -> HashMap<String, Renamed> {
        let all = self.object.map(|o| members(o, src)).unwrap_or_default().into_iter();
        let parts = all.filter(|(key, _, value)| key == "components" && value.kind() == "object");
        let pairs = parts.flat_map(|(_, _, object)| members(object, src));
        let names = pairs.filter(|(_, _, value)| value.kind() == "identifier");
        let renamed = names.map(|(key, _, value)| {
            let name = text(value, src).to_string();
            let at = value.start_byte();
            (pascal_case(&key), Renamed { name, at })
        });
        renamed.filter(|(tag, script)| *tag != script.name).collect()
    }

    /// The function `name` of the options themselves.
    pub fn function(&self, name: &str, src: &[u8]) -> Option<Node<'t>> {
        let all = self.object.map(|o| members(o, src)).unwrap_or_default().into_iter();
        let mut functions =
            all.filter(|(_, _, value)| is_function_value(*value) || value.kind() == "method_definition");
        functions.find(|(key, _, _)| key == name).map(|(_, _, value)| value)
    }
}

impl<'t> Component<'t> {
    /// Whether a name in the markup is one that nothing in the file binds and that nobody
    /// calls or renders: something that the component is given, or that its library has.
    pub fn is_property(&self, ask: &Ask, meanings: &Meanings) -> bool {
        ask.said().is_some() && self.place(ask.at) == Place::Markup && meanings.is_unbound(ask)
    }

    /// Whose the statement at the top of the file is that starts at `at` or goes over it.
    pub fn place(&self, at: usize) -> Place {
        let before = self.places.partition_point(|(start, _)| *start <= at);
        self.places[..before].last().map_or(Place::Module, |(_, place)| *place)
    }

    /// The names of the components in the markup, as the script knows them.
    pub fn tags<'s>(&self, src: &'s [u8]) -> Vec<&'s str> {
        let name = |at: &usize| {
            let length = src[*at..].iter().take_while(|b| is_word(**b)).count();
            std::str::from_utf8(&src[*at..at + length]).ok()
        };
        self.tags.iter().filter_map(name).collect()
    }

    /// The component, and what it is given, as the script writes that.
    fn signature(&self, src: &[u8]) -> String {
        let of_options = || {
            let object = self.options.as_ref()?.object?;
            let mut c = object.walk();
            let is_it = |n: &Node| n.child_by_field_name("key").is_some_and(|k| text(k, src) == "props");
            let props = object.named_children(&mut c).find(is_it);
            props
        };
        let mut given = self.given.clone();
        if given.is_empty() {
            given.extend(of_options());
        }
        let given = given.iter().flat_map(|n| text(*n, src).split_whitespace());
        let given = given.collect::<Vec<_>>().join(" ");
        let sign = if given.is_empty() { "" } else { ": " };
        let signature = format!("component {}{sign}{given}", self.name);
        signature
            .trim_end_matches(';')
            .chars()
            .take(super::symbols::SIGNATURE_CHARS)
            .collect()
    }

    /// The statement that takes `name` from what the component is given:
    /// `let { data } = $props()`, `export let data`.
    fn takes(&self, name: &str, src: &[u8]) -> Option<Node<'t>> {
        let names = |statement: &Node| {
            let written = text(*statement, src);
            let (names, value) = written.rsplit_once('=').unwrap_or((written, ""));
            // `let props = $props()`
            let is_whole = value.trim_start().starts_with("$props") && !names.contains('{');
            is_whole || has_word(names, name)
        };
        self.given.iter().copied().find(|statement| names(statement))
    }
}

/// Records the component, and visits the file with it.
pub(super) fn visit(root: Node, component: &Component, ctx: &mut Ctx, module: &Scope) {
    let qn = format!("{}.{}", module.qn, component.name);
    let id = symbol_id(ctx.path, &qn, kind::FUNCTION);
    let lines = ctx.shown.iter().filter(|b| **b == b'\n').count();
    ctx.out.symbols.push(SymbolRec {
        id: id.clone(),
        name: component.name.clone(),
        qualified_name: qn.clone(),
        kind: kind::FUNCTION.into(),
        signature: component.signature(ctx.src),
        doc: doc(root, ctx),
        prose: String::new(),
        body: cap_body(ctx.shown),
        file_path: ctx.path.to_string(),
        service: ctx.service.to_string(),
        start_line: 1,
        end_line: lines as i64 + i64::from(!ctx.shown.ends_with(b"\n")),
        is_test: ctx.file_is_test,
    });
    ctx.fact(&id, fact::DEFAULT_EXPORT, &component.name, "", (1, 1), true);
    ctx.fact(&id, fact::STORE, store::COMPONENT, "", (1, 1), true);
    if let Some(options) = &component.options {
        for (member, place) in options.functions(ctx.src) {
            ctx.stores
                .members
                .insert(member.id(), format!("{}.{place}", component.name));
            ctx.on_this.insert(place);
        }
        ctx.renamed = options.renamed(ctx.src);
        if !options.is_all {
            // What `<script setup>` knows by the name of the tag comes first.
            ctx.renamed.retain(|tag, _| !ctx.import_sources.contains_key(tag));
        }
    }
    let inside = Scope {
        qn: &qn,
        owner_id: &id,
        caller_id: &id,
        ..*module
    };
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let options = component.options.as_ref().filter(|o| o.statement == statement);
        match options {
            Some(options) if is_class(options.value) => class_component(options.value, statement, ctx, &inside),
            Some(options) if options.value.kind() == "identifier" => {}
            Some(options) => visit_in(options.value, statement, ctx, &inside),
            None if component.place(statement.start_byte()) == Place::Module => visit_in(statement, root, ctx, module),
            None => visit_in(statement, root, ctx, &inside),
        }
    }
    kit(component, &id, ctx);
}

fn has_word(written: &str, name: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    written.split(|c: char| !is_word(c)).any(|word| word == name)
}

/// What SvelteKit joins by the names of files: a page gets its data from `load` of
/// `+page.server.ts` and `+page.ts` beside it, and its forms go to the actions there.
fn kit(component: &Component, id: &str, ctx: &mut Ctx) {
    let file = ctx.path.rsplit('/').next().unwrap_or_default();
    let is_svelte = lang_of(ctx.path) == Some(lang::SVELTE);
    // `+page@(app).svelte`
    let stem = file.split(['.', '@']).next().unwrap_or_default();
    if !is_svelte || !matches!(stem, "+page" | "+layout") {
        return;
    }
    let data = takes_data(component, ctx);
    let mut tell = |module: String, key: &str, at: (i64, i64)| {
        let said = fact_site(ctx.path, id, fact::REFERENCE, key, fact::AS_EXPORT, at, true);
        ctx.out.facts.push(fact_about(&module, said));
    };
    if let Some(at) = data {
        for module in [format!("./{stem}.server"), format!("./{stem}")] {
            tell(module, "load", at);
        }
    }
    // A layout has no actions.
    let actions = ctx.markup.filter(|_| stem == "+page").map(|notes| &notes.actions);
    for (at, action) in actions.into_iter().flatten() {
        let line = line_at(ctx.src, *at);
        tell("./+page.server".to_string(), &format!("actions.{action}"), (line, line));
    }
}

/// Where a page of SvelteKit takes its data: `let { data } = $props()`, `export let data`,
/// and `page.data` of the library itself.
fn takes_data(component: &Component, ctx: &Ctx) -> Option<(i64, i64)> {
    if let Some(statement) = component.takes("data", ctx.src) {
        return Some(lines(statement));
    }
    let of_library = |module: &str| matches!(module, "$app/state" | "$app/stores");
    let is_page = |(_, (module, member)): &(&String, &(String, String))| of_library(module) && member == "page";
    let name = ctx.import_sources.iter().filter(is_page).map(|(name, _)| name).min()?;
    let written = format!("{name}.data");
    let is_free = |at: Option<usize>| at.and_then(|at| ctx.src.get(at)).is_none_or(|b| !is_word(*b));
    let mut places = ctx.src.windows(written.len()).enumerate();
    let found = places.find(|(at, part)| {
        *part == written.as_bytes() && is_free(at.checked_sub(1)) && is_free(Some(at + written.len()))
    });
    let line = line_at(ctx.src, found?.0);
    Some((line, line))
}

fn line_at(src: &[u8], at: usize) -> i64 {
    src[..at].iter().filter(|b| **b == b'\n').count() as i64 + 1
}

/// What the component is, as the comment says it that opens the file or one of its scripts.
fn doc(root: Node, ctx: &Ctx) -> String {
    let scripts = ctx.markup.map(|notes| notes.scripts.as_slice()).unwrap_or_default();
    let described = ctx.markup.and_then(|notes| notes.described);
    let starts = described.into_iter().chain([0]);
    let starts = starts.chain(scripts.iter().map(|part| part.range.start));
    let docs = starts.map(|start| {
        let mut cursor = root.walk();
        let from_there = root.named_children(&mut cursor).skip_while(|n| n.start_byte() < start);
        opening_comment(from_there, ctx.src)
    });
    docs.into_iter().find(|doc| !doc.is_empty()).unwrap_or_default()
}

/// `import("./Checkout.vue")` is there for the component of the file, whatever the code
/// does with it: the routes of Vue are written so.
pub(super) fn loaded_by(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let is_component = |module: &String| lang_of(module).is_some_and(lang::is_component);
    if let Some(module) = imports::loaded_by(call, ctx.src).filter(is_component) {
        let (owner, at) = (scope.owner_id, lines(call));
        let said = fact_site(ctx.path, owner, fact::REFERENCE, "default", fact::AS_EXPORT, at, true);
        ctx.out.facts.push(fact_about(&module, said));
    }
}

/// `app.component("BaseButton", BaseButton)` of Vue: every template knows it by that name.
/// It can also be loaded when it is first shown, or give its name itself.
pub(super) fn registered(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let [name, component] = args else { return };
    let method = function_of(call).filter(|f| f.kind() == "member_expression");
    let part = |field: &str| method.and_then(|m| m.child_by_field_name(field));
    if part("property").is_none_or(|p| text(p, ctx.src) != "component") {
        return;
    }
    let component = unwrap(*component);
    let written = dotted(component, ctx.src);
    // `app.component(BaseButton.name, BaseButton)`
    let own_name = || {
        let of = dotted(*name, ctx.src)?;
        let (of, "name" | "__name") = of.rsplit_once('.')? else {
            return None;
        };
        (written.as_deref() == Some(of)).then(|| of.to_string())
    };
    let Some(name) = plain_string(*name, ctx.src).or_else(own_name) else {
        return;
    };
    let object = part("object").map_or("", |o| text(o, ctx.src));
    let is_app = matches!(object.rsplit('.').next(), Some("app" | "Vue" | "vueApp"));
    let is_vue = |name: &str| {
        ctx.import_sources
            .get(name)
            .is_some_and(|(module, _)| module.ends_with(".vue"))
    };
    let (detail, target) = match (written, imports::loaded_later("", component, ctx.src)) {
        (Some(written), _) if is_app || is_vue(&written) || ctx.imports_from("vue") => ("", written),
        (None, Some((module, member))) if member == "default" => (fact::AS_EXPORT, module),
        _ => return,
    };
    let (kind, key) = (fact::COMPONENT, pascal_case(&name));
    let said = fact_site(ctx.path, scope.owner_id, kind, &key, detail, lines(call), true);
    ctx.out.facts.push(fact_about(&target, said));
}

/// `mount(OrderCard, { props })` in a test runs the component, as its tag does.
pub(super) fn mounted(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let Some(component) = args.first().filter(|a| ctx.file_is_test && a.kind() == "identifier") else {
        return;
    };
    let Some(written) = function_of(call).and_then(|f| dotted(f, ctx.src)) else {
        return;
    };
    let is_of_package = |module: &str| !module.starts_with(['.', '/', '~', '#']) && !module.starts_with("@/");
    let source = ctx.import_sources.get(&written);
    let mounts = source.is_some_and(|(module, name)| is_of_package(module) && MOUNTS.contains(&name.as_str()));
    if (mounts || written == "cy.mount") && text(*component, ctx.src).starts_with(char::is_uppercase) {
        calls::record_element(*component, ctx, scope.caller_id);
    }
}

/// `$cart.filter(is_open)` of Svelte calls a function of what the store holds, which is
/// none of the store. True when it is such a call: it uses `cart`.
pub(super) fn is_on_a_store(call: Node, ctx: &mut Ctx, scope: &Scope) -> bool {
    let method = function_of(call).filter(|f| f.kind() == "member_expression");
    let Some(object) = method.and_then(|m| m.child_by_field_name("object")) else {
        return false;
    };
    let is_it = ctx.markup.is_some_and(|notes| notes.is_store(object));
    if is_it {
        uses::read(object, ctx, scope);
    }
    is_it
}

/// Reads a name in the markup, which says more there than in a script: what is rendered,
/// and what is handed to an element. True when nothing else is to be read there.
pub(super) fn of_markup(node: Node, around: Node, notes: &Notes, ctx: &mut Ctx, scope: &Scope) -> bool {
    let at = node.start_byte();
    if node.kind() == "assignment_expression" {
        // `$cart = []` of Svelte uses the store `cart`.
        let left = node.child_by_field_name("left");
        if let Some(left) = left.filter(|left| notes.is_store(*left)) {
            uses::read(left, ctx, scope);
        }
        return false;
    }
    if notes.script(at).is_some() || around.kind() == "formal_parameters" {
        return false;
    }
    if node.kind() == "function_declaration" {
        // `{#snippet row(note)}` is a part of the markup, and no function of the script.
        let parts = ["parameters", "body"].map(|part| node.child_by_field_name(part));
        parts
            .into_iter()
            .flatten()
            .for_each(|part| visit_children(part, ctx, scope));
        return true;
    }
    if !matches!(node.kind(), "identifier" | "member_expression") {
        return false;
    }
    if notes.tags.contains(&at) && matches!(around.kind(), "expression_statement" | "array") {
        let Some(written) = dotted(node, ctx.src) else {
            return true;
        };
        // The options say that the component uses it, by the name that the script has for it.
        if let Some(Renamed { name, at }) = ctx.renamed.get(&written).cloned() {
            calls::record_renamed_element(node, &name, at, ctx, scope.caller_id);
            return true;
        }
        ctx.reference(node, &written, scope.owner_id, scope);
        calls::record_element(node, ctx, scope.caller_id);
        return true;
    }
    if uses::is_read(node, around) {
        ctx.references(&[node], scope);
    }
    false
}
