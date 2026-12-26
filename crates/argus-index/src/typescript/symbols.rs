//! Definitions: which syntax becomes a symbol, under which name, and which
//! scope its inside is visited in.

use super::comments::leading_doc;
use super::constants::{names_in, wrapped, wraps_a_function, Held};
use super::folders::declared;
use super::scope::{member_names, Bindings};
use super::strings::{dotted, plain_string};
use super::{
    after_decorators, arguments, callee_name, children_of_kind, collapse, data, decorator_expr, exports_target,
    is_class_value, is_function_value, lines, member_name, routers, text, unwrap, uses, visit, visit_children,
    visit_in, ClassInfo, Ctx, DefaultExport, ExportsTarget, Extent, Scope, MAX_DEPTH,
};
use crate::cap_body;
use crate::withheld::constants::Secrets;
use argus_core::{fact, kind, symbol_id, SymbolRec};
use tree_sitter::Node;

/// Longest signature kept on a symbol, in chars.
pub(super) const SIGNATURE_CHARS: usize = 240;
/// Longest one of a constant, whose value can be a whole table.
const CONSTANT_CHARS: usize = 100;

/// How a constant is shown: with as much of its value as fits on a line, and without its secrets.
struct Shown {
    signature: String,
    body: String,
}

impl Ctx<'_> {
    /// Records a symbol called `name` in `scope`. Returns its id and qualified name.
    fn symbol(
        &mut self,
        scope: &Scope,
        name: &str,
        kind: &'static str,
        extent: Extent,
        signature: String,
        is_test: bool,
    ) -> (String, String) {
        let qn = format!("{}.{name}", scope.qn);
        let id = symbol_id(self.path, &qn, kind);
        let start = extent.first.start_byte();
        let end = extent.last.end_byte().max(start);
        let doc = leading_doc(extent.first, self.src);
        self.out.symbols.push(SymbolRec {
            id: id.clone(),
            name: name.to_string(),
            qualified_name: qn.clone(),
            kind: kind.into(),
            signature,
            doc: doc.line,
            prose: doc.prose,
            body: cap_body(&self.shown[start..end]),
            file_path: self.path.to_string(),
            service: self.service.to_string(),
            start_line: extent.first.start_position().row as i64 + 1,
            end_line: extent.last.end_position().row as i64 + 1,
            is_test: self.file_is_test || scope.in_test || is_test,
        });
        (id, qn)
    }

    /// Records a constant.
    fn constant(&mut self, scope: &Scope, name: &str, shown: &Shown, extent: Extent) -> (String, String) {
        let made = self.symbol(scope, name, kind::CONSTANT, extent, shown.signature.clone(), false);
        if let Some(symbol) = self.out.symbols.last_mut() {
            symbol.body.clone_from(&shown.body);
        }
        made
    }

    /// How the constants are shown that share a value. The signature starts at `start`.
    fn shown(&self, names: &[&str], value: Node, extent: Extent, start: usize) -> Shown {
        let secrets = Secrets::of(names, value, self.src);
        let end = extent.last.end_byte();
        let mut signature = signature_of(&secrets.left_out(start, end, self.src));
        if signature.chars().count() > CONSTANT_CHARS {
            let cut: String = signature.chars().take(CONSTANT_CHARS).collect();
            signature = format!("{} ...", cut.trim_end());
        }
        Shown {
            signature,
            body: cap_body(&secrets.left_out(extent.first.start_byte(), end, self.src)),
        }
    }

    /// The source from `from` to `to` on one line: a declaration up to its body.
    fn signature(&self, from: usize, to: usize) -> String {
        signature_of(&self.shown[from..to.max(from)])
    }
}

fn signature_of(written: &[u8]) -> String {
    collapse(&String::from_utf8_lossy(written))
        .trim_end_matches([';', '{'])
        .trim_end()
        .chars()
        .take(SIGNATURE_CHARS)
        .collect()
}

/// A function-like node that becomes a symbol.
pub(super) struct FunctionDef<'t, 'n> {
    /// The node with the parameters and the body.
    pub(super) func: Node<'t>,
    pub(super) name: &'n str,
    pub(super) kind: &'static str,
    pub(super) extent: Extent<'t>,
    /// Where the signature starts: at `const` for `const f = () => {}`.
    pub(super) sig_start: usize,
    pub(super) is_test: bool,
}

/// Records the symbol for a function, arrow function or method and visits its
/// inside. Returns the symbol id.
pub(super) fn define_function(def: FunctionDef, ctx: &mut Ctx, scope: &Scope) -> String {
    let body = def.func.child_by_field_name("body");
    let sig_end = body.map_or(def.func.end_byte(), |b| b.start_byte());
    let signature = ctx.signature(def.sig_start, sig_end);
    let (id, qn) = ctx.symbol(scope, def.name, def.kind, def.extent, signature, def.is_test);
    ctx.defined.insert(def.func.id(), id.clone());
    let locals = Bindings::of(def.func, ctx.src, scope.locals);
    let inner = Scope {
        qn: &qn,
        owner_id: &id,
        caller_id: &id,
        class: scope.class,
        locals: Some(&locals),
        in_test: scope.in_test || def.is_test,
    };
    // Types, default values and parameter decorators, then the body.
    for part in ["type_parameters", "parameters", "return_type", "body"] {
        if let Some(part) = def.func.child_by_field_name(part) {
            visit_in(part, def.func, ctx, &inner);
        }
    }
    id
}

/// `function f() {}`. `outer` is the declaration with its `export`.
/// Returns the symbol id and name.
pub(super) fn function_declaration(decl: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<(String, String)> {
    let name = text(decl.child_by_field_name("name")?, ctx.src).to_string();
    let def = FunctionDef {
        func: decl,
        name: &name,
        kind: kind::FUNCTION,
        extent: Extent::of(outer),
        sig_start: decl.start_byte(),
        is_test: false,
    };
    let id = define_function(def, ctx, scope);
    Some((id, name))
}

/// `class C {}`. `outer` is the declaration with its `export`, and `decorators`
/// are the ones written before that `export`.
pub(super) fn class_declaration(
    decl: Node,
    outer: Node,
    decorators: &[Node],
    ctx: &mut Ctx,
    scope: &Scope,
) -> Option<(String, String)> {
    let name = text(decl.child_by_field_name("name")?, ctx.src).to_string();
    let id = define_class(
        decl,
        &name,
        Extent::of(outer),
        after_decorators(decl),
        decorators,
        ctx,
        scope,
    );
    Some((id, name))
}

/// Records the symbol for a class, its bases and its decorators, and visits its
/// members. Returns the symbol id.
fn define_class(
    class: Node,
    name: &str,
    extent: Extent,
    sig_start: usize,
    decorators: &[Node],
    ctx: &mut Ctx,
    scope: &Scope,
) -> String {
    let body = class.child_by_field_name("body");
    let sig_end = body.map_or(class.end_byte(), |b| b.start_byte());
    let signature = ctx.signature(sig_start, sig_end);
    let (id, qn) = ctx.symbol(scope, name, kind::CLASS, extent, signature, false);
    ctx.defined.insert(class.id(), id.clone());
    heritage(class, &id, ctx, scope);
    let mut decorators = decorators.to_vec();
    decorators.extend(children_of_kind(class, "decorator"));
    let named = Scope {
        owner_id: &id,
        ..*scope
    };
    if let Some(parameters) = class.child_by_field_name("type_parameters") {
        uses::note(parameters, class, ctx, &named);
        uses::types(parameters, ctx, &named);
    }
    let info = ClassInfo {
        id: id.clone(),
        methods: body.map(|b| member_names(b, ctx.src)).unwrap_or_default(),
        controller: routers::controller(&decorators, ctx, scope),
        method: kind::METHOD,
    };
    for decorator in &decorators {
        decorate(*decorator, &id, true, ctx, scope);
    }
    let Some(body) = body else { return id };
    let locals = Bindings::of_class(body, ctx.src, scope.locals);
    let inner = Scope {
        qn: &qn,
        owner_id: &id,
        caller_id: &id,
        class: Some(&info),
        locals: Some(&locals),
        in_test: scope.in_test,
    };
    class_body(body, ctx, &inner);
    id
}

/// `export default class OrderCard extends Vue {}` in a file that is the component: the
/// class has no symbol of its own, and its methods are those of the component.
pub(super) fn class_component(class: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) {
    ctx.defined.insert(class.id(), scope.owner_id.to_string());
    heritage(class, scope.owner_id, ctx, scope);
    let mut decorators = children_of_kind(outer, "decorator");
    decorators.extend(children_of_kind(class, "decorator"));
    for decorator in decorators {
        decorate(decorator, scope.owner_id, true, ctx, scope);
    }
    let Some(body) = class.child_by_field_name("body") else {
        return;
    };
    let info = ClassInfo {
        id: scope.owner_id.to_string(),
        methods: member_names(body, ctx.src),
        controller: None,
        method: kind::FUNCTION,
    };
    let locals = Bindings::of_class(body, ctx.src, scope.locals);
    let inner = Scope {
        class: Some(&info),
        locals: Some(&locals),
        ..*scope
    };
    class_body(body, ctx, &inner);
}

/// `extends Base` and `implements A, B` of a class.
fn heritage(class: Node, class_id: &str, ctx: &mut Ctx, scope: &Scope) {
    let named = Scope {
        owner_id: class_id,
        ..*scope
    };
    for clause in children_of_kind(class, "class_heritage").into_iter().flat_map(|h| {
        let mut c = h.walk();
        let clauses: Vec<Node> = h.named_children(&mut c).collect();
        clauses
    }) {
        match clause.kind() {
            "extends_clause" => {
                let mut c = clause.walk();
                let bases: Vec<Node> = clause.children_by_field_name("value", &mut c).collect();
                for base in bases {
                    ctx.base(class_id, fact::INHERITS, base, scope);
                }
                // `extends Repository<Order>`
                for given in children_of_kind(clause, "type_arguments") {
                    uses::types(given, ctx, &named);
                }
            }
            "implements_clause" => {
                let mut c = clause.walk();
                let interfaces: Vec<Node> = clause.named_children(&mut c).collect();
                for interface in interfaces {
                    ctx.base(class_id, fact::IMPLEMENTS, interface, scope);
                    for given in children_of_kind(interface, "type_arguments") {
                        uses::types(given, ctx, &named);
                    }
                }
            }
            "comment" => {}
            // JavaScript: the base expression follows `extends` directly.
            _ => ctx.base(class_id, fact::INHERITS, clause, scope),
        }
    }
}

/// The name a base class or an interface is written with, without type arguments.
pub(super) fn type_name(node: Node, src: &[u8]) -> Option<String> {
    match node.kind() {
        "generic_type" => dotted(node.child_by_field_name("name")?, src),
        _ => dotted(node, src),
    }
}

/// The members of a class. `scope` is the scope inside the class.
fn class_body(body: Node, ctx: &mut Ctx, scope: &Scope) {
    if ctx.depth >= MAX_DEPTH {
        return;
    }
    ctx.depth += 1;
    // TypeScript writes the decorators of a method as siblings in front of it.
    let mut before: Vec<Node> = Vec::new();
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        match member.kind() {
            "decorator" => {
                before.push(member);
                continue;
            }
            "comment" => continue,
            "method_definition" => method(member, &before, ctx, scope),
            "public_field_definition" | "field_definition" => field(member, &before, ctx, scope),
            "abstract_method_signature" => {
                if let Some(id) = declared_method(member, ctx, scope) {
                    let named = Scope {
                        owner_id: &id,
                        ..*scope
                    };
                    uses::types_of_signature(member, ctx, &named);
                }
            }
            // An overload: the implementation that follows is the symbol.
            "method_signature" => uses::types_of_signature(member, ctx, scope),
            _ => visit(member, ctx, scope),
        }
        before.clear();
    }
    ctx.depth -= 1;
}

/// A method, getter, setter or constructor of a class.
fn method(def: Node, before: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let mut decorators = before.to_vec();
    decorators.extend(children_of_kind(def, "decorator"));
    let Some(name) = member_name(def.child_by_field_name("name"), ctx.src) else {
        // `[Symbol.iterator]() {}` has no name to be found by: its code is the class's.
        for decorator in decorators {
            visit(decorator, ctx, scope);
        }
        for part in ["parameters", "body"] {
            if let Some(part) = def.child_by_field_name(part) {
                visit(part, ctx, scope);
            }
        }
        return;
    };
    let kind = scope.class.map_or(kind::METHOD, |class| class.method);
    let id = symbol_id(ctx.path, &format!("{}.{name}", scope.qn), kind);
    for decorator in &decorators {
        decorate(*decorator, &id, false, ctx, scope);
    }
    let def = FunctionDef {
        func: def,
        name: &name,
        kind,
        extent: Extent {
            first: decorators.first().copied().unwrap_or(def),
            last: def,
        },
        sig_start: after_decorators(def),
        is_test: false,
    };
    define_function(def, ctx, scope);
}

/// A class field. One that holds a function is a method: `handle = async () => {}`,
/// `save = throttle(() => {})`.
fn field(def: Node, before: &[Node], ctx: &mut Ctx, scope: &Scope) {
    let mut decorators = before.to_vec();
    decorators.extend(children_of_kind(def, "decorator"));
    let name = def
        .child_by_field_name("name")
        .or_else(|| def.child_by_field_name("property"));
    if let Some(written) = def.child_by_field_name("type") {
        uses::types(written, ctx, scope);
    }
    let value = def.child_by_field_name("value");
    let holds_function = |v: &Node| is_function_value(*v) || wraps_a_function(*v, ctx.src);
    let function = value.map(unwrap).filter(holds_function);
    let (Some(name), Some(function)) = (member_name(name, ctx.src), function) else {
        // A plain field: its decorators and its initializer run in the class.
        for decorator in decorators {
            visit(decorator, ctx, scope);
        }
        if let Some(value) = value {
            visit_in(value, def, ctx, scope);
        }
        return;
    };
    let kind = scope.class.map_or(kind::METHOD, |class| class.method);
    let id = symbol_id(ctx.path, &format!("{}.{name}", scope.qn), kind);
    for decorator in &decorators {
        decorate(*decorator, &id, false, ctx, scope);
    }
    let extent = Extent {
        first: decorators.first().copied().unwrap_or(def),
        last: def,
    };
    if !is_function_value(function) {
        define_constant(function, &name, kind, extent, after_decorators(def), ctx, scope);
        return;
    }
    let def = FunctionDef {
        func: function,
        name: &name,
        kind,
        extent,
        sig_start: after_decorators(def),
        is_test: false,
    };
    define_function(def, ctx, scope);
}

/// A method that is declared and not defined: `abstract run(): void` in a
/// class, `send(message: string): void` in an interface or a type.
fn declared_method(signature: Node, ctx: &mut Ctx, scope: &Scope) -> Option<String> {
    let name = member_name(signature.child_by_field_name("name"), ctx.src)?;
    let written = ctx.signature(signature.start_byte(), signature.end_byte());
    let (id, _) = ctx.symbol(scope, &name, kind::METHOD, Extent::of(signature), written, false);
    ctx.defined.insert(signature.id(), id.clone());
    Some(id)
}

/// The method signatures in the body of an interface or an object type, as
/// members of the symbol `qn`.
fn declared_methods(body: Node, qn: &str, ctx: &mut Ctx, scope: &Scope) {
    let inside = Scope { qn, ..*scope };
    for signature in children_of_kind(body, "method_signature") {
        declared_method(signature, ctx, &inside);
    }
}

/// A decorator on the symbol `def_id`. The enclosing scope makes the call; what
/// the decorator says (a route, a table, a guard class) is about the symbol it decorates.
fn decorate(decorator: Node, def_id: &str, on_class: bool, ctx: &mut Ctx, scope: &Scope) {
    let Some(expr) = decorator_expr(decorator) else { return };
    if expr.kind() != "call_expression" {
        // `@Injectable`: the decorated symbol references the decorator.
        if let Some(name) = dotted(expr, ctx.src) {
            ctx.reference(expr, &name, def_id, scope);
        }
        return;
    }
    let inside = Scope {
        owner_id: def_id,
        ..*scope
    };
    let (name, args) = (callee_name(expr, ctx.src), arguments(expr));
    let is_route = !on_class && name.is_some_and(|name| routers::is_route_of_library(name, ctx, scope));
    // `@Get(limit("x"))` makes a route and calls only `limit`.
    match expr.child_by_field_name("arguments").filter(|_| is_route) {
        Some(given) => {
            ctx.references(&args, &inside);
            visit(given, ctx, &inside);
        }
        None => visit(expr, ctx, &inside),
    }
    let Some(name) = name else { return };
    if on_class {
        data::class_decorator(expr, name, &args, def_id, ctx, scope);
    } else {
        routers::route_decorator(expr, name, &args, def_id, ctx, scope);
        data::pattern_decorator(expr, name, &args, def_id, ctx, scope);
    }
}

/// `interface I extends J { m(): void }`. Returns the symbol id and name.
pub(super) fn interface(decl: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<(String, String)> {
    let name = text(decl.child_by_field_name("name")?, ctx.src).to_string();
    let body = decl.child_by_field_name("body");
    let signature = ctx.signature(decl.start_byte(), body.map_or(decl.end_byte(), |b| b.start_byte()));
    let (id, qn) = ctx.symbol(scope, &name, kind::INTERFACE, Extent::of(outer), signature, false);
    ctx.defined.insert(decl.id(), id.clone());
    for clause in children_of_kind(decl, "extends_type_clause") {
        let mut c = clause.walk();
        let bases: Vec<Node> = clause.children_by_field_name("type", &mut c).collect();
        for base in bases {
            ctx.base(&id, fact::INHERITS, base, scope);
        }
    }
    if let Some(body) = body {
        declared_methods(body, &qn, ctx, scope);
    }
    let named = Scope {
        owner_id: &id,
        ..*scope
    };
    uses::types_of_declaration(decl, ctx, &named);
    Some((id, name))
}

/// `type T = ...`. Returns the symbol id and name.
pub(super) fn type_alias(decl: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<(String, String)> {
    let name = text(decl.child_by_field_name("name")?, ctx.src).to_string();
    let signature = ctx.signature(decl.start_byte(), decl.end_byte());
    let (id, qn) = ctx.symbol(scope, &name, kind::TYPE, Extent::of(outer), signature, false);
    ctx.defined.insert(decl.id(), id.clone());
    if let Some(shape) = decl.child_by_field_name("value").filter(|v| v.kind() == "object_type") {
        declared_methods(shape, &qn, ctx, scope);
    }
    let named = Scope {
        owner_id: &id,
        ..*scope
    };
    uses::types_of_declaration(decl, ctx, &named);
    Some((id, name))
}

/// `enum E { A, B }`. Returns the symbol id and name.
pub(super) fn enumeration(decl: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<(String, String)> {
    let name = text(decl.child_by_field_name("name")?, ctx.src).to_string();
    let body = decl.child_by_field_name("body");
    let signature = ctx.signature(decl.start_byte(), body.map_or(decl.end_byte(), |b| b.start_byte()));
    let (id, _) = ctx.symbol(scope, &name, kind::ENUM, Extent::of(outer), signature, false);
    ctx.defined.insert(decl.id(), id.clone());
    // Member values are expressions and can call.
    if let Some(body) = body {
        visit_children(body, ctx, scope);
    }
    Some((id, name))
}

/// `namespace NS { ... }`: no symbol of its own, but its name is part of the
/// qualified names inside it.
pub(super) fn namespace(node: Node, ctx: &mut Ctx, scope: &Scope) {
    let name = node.child_by_field_name("name").and_then(|n| dotted(n, ctx.src));
    match (name, node.child_by_field_name("body")) {
        (Some(name), Some(body)) => {
            let qn = format!("{}.{name}", scope.qn);
            let inside = Scope { qn: &qn, ..*scope };
            visit_children(body, ctx, &inside);
        }
        // `declare module "pkg" { ... }` describes another module.
        _ => visit_children(node, ctx, scope),
    }
}

/// `const a = ..., b = ...`. `outer` is the declaration with its `export`. A
/// variable bound to a function or a class is that symbol, and one at the top of the
/// file can be a constant ([`super::constants`]). An object literal gives its
/// functions the variable's name as a prefix.
pub(super) fn variables(decl: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) {
    let declarators = children_of_kind(decl, "variable_declarator");
    let alone = declarators.len() == 1;
    for declarator in declarators {
        let target = declarator.child_by_field_name("name");
        let held = target.and_then(|t| ctx.constants.get(&t.id()).copied());
        let name = target
            .filter(|n| n.kind() == "identifier")
            .map(|n| text(n, ctx.src).to_string());
        let written = declarator.child_by_field_name("type");
        let whole = declarator.child_by_field_name("value");
        let value = whole.map(unwrap);
        // One declarator stands for the whole statement, `const` and `export` included.
        let (extent, sig_start) = if alone {
            (Extent::of(outer), decl.start_byte())
        } else {
            (Extent::of(declarator), declarator.start_byte())
        };
        let id = match (name, value) {
            (Some(name), Some(value)) if is_function_value(value) => {
                let def = FunctionDef {
                    func: value,
                    name: &name,
                    kind: kind::FUNCTION,
                    extent,
                    sig_start,
                    is_test: false,
                };
                define_function(def, ctx, scope)
            }
            (Some(name), Some(value)) if is_class_value(value) => {
                define_class(value, &name, extent, sig_start, &[], ctx, scope)
            }
            (Some(name), Some(value)) if scope.locals.is_none() && ctx.answers_with(&name) => {
                define_constant(value, &name, kind::FUNCTION, extent, sig_start, ctx, scope)
            }
            (Some(name), Some(value)) if held.is_some() => {
                let kind = held.map_or(kind::CONSTANT, Held::kind);
                let id = define_constant(value, &name, kind, extent, sig_start, ctx, scope);
                ctx.defined.extend(target.map(|t| (t.id(), id.clone())));
                if let Some(library) = target.and_then(|t| ctx.stores.libraries.get(&t.id()).copied()) {
                    ctx.fact(&id, fact::STORE, library, "", lines(declarator), true);
                }
                id
            }
            (Some(name), Some(value)) if value.kind() == "object" => {
                if let Some(written) = written {
                    uses::types(written, ctx, scope);
                }
                whole.into_iter().for_each(|whole| uses::casts(whole, ctx, scope));
                object_members(value, &format!("{}.{name}", scope.qn), ctx, scope);
                continue;
            }
            (None, Some(value)) if scope.locals.is_none() => {
                // `const { GET, POST } = handlers`
                let names: Vec<String> = declared(declarator, ctx.src)
                    .into_iter()
                    .filter(|name| ctx.answers_with(name))
                    .map(str::to_string)
                    .collect();
                if let [only] = names.as_slice() {
                    define_constant(value, only, kind::FUNCTION, extent, sig_start, ctx, scope);
                    continue;
                }
                let signature = ctx.signature(sig_start, extent.last.end_byte());
                for name in &names {
                    ctx.symbol(scope, name, kind::FUNCTION, extent, signature.clone(), false);
                }
                // `export const { addItem, removeItem } = cart.actions`
                let parts = target.map(names_in).unwrap_or_default();
                let all: Vec<&str> = parts.iter().map(|part| text(*part, ctx.src)).collect();
                let shown = ctx.shown(&all, value, extent, sig_start);
                for part in parts {
                    let name = text(part, ctx.src).to_string();
                    let Some(held) = ctx.constants.get(&part.id()).filter(|_| !names.contains(&name)) else {
                        continue;
                    };
                    let (id, _) = match held.kind() {
                        kind::CONSTANT => ctx.constant(scope, &name, &shown, extent),
                        kind => ctx.symbol(scope, &name, kind, extent, signature.clone(), false),
                    };
                    ctx.made_of(part, &id);
                    ctx.defined.insert(part.id(), id);
                }
                visit_children(declarator, ctx, scope);
                continue;
            }
            _ => {
                visit_children(declarator, ctx, scope);
                continue;
            }
        };
        let named = Scope {
            owner_id: &id,
            ..*scope
        };
        let is_constant = held == Some(Held::Constant);
        if let Some(interface) = written_for(declarator).filter(|_| is_constant) {
            uses::implemented(interface, ctx, &named);
        }
        if let Some(written) = written {
            uses::types(written, ctx, &named);
        }
        whole.into_iter().for_each(|whole| uses::casts(whole, ctx, &named));
    }
}

/// The type that an object with functions says it is written for: `Provider` of
/// `const stripe: Provider = { charge() {} }`, also behind `satisfies` or `as`.
fn written_for(declarator: Node) -> Option<Node> {
    let value = declarator.child_by_field_name("value")?;
    let object = Some(unwrap(value)).filter(|n| n.kind() == "object")?;
    let mut cursor = object.walk();
    let has_a_function = object.named_children(&mut cursor).any(|member| {
        let value = member.child_by_field_name("value").map(unwrap);
        member.kind() == "method_definition" || value.is_some_and(is_function_value)
    });
    let annotation = declarator.child_by_field_name("type").and_then(|a| a.named_child(0));
    let written = annotation.or_else(|| type_behind(value))?;
    let is_one = matches!(
        written.kind(),
        "type_identifier" | "nested_type_identifier" | "generic_type"
    );
    (has_a_function && is_one).then_some(written)
}

/// `Provider` of `{ ... } satisfies Provider`.
fn type_behind(value: Node) -> Option<Node> {
    let mut said = value;
    while said.kind() == "parenthesized_expression" {
        said = said.named_child(0)?;
    }
    let is_one = matches!(said.kind(), "satisfies_expression" | "as_expression");
    said.named_child(1).filter(|_| is_one)
}

/// `const POST = withAuth(async (request) => { ... })`, `const Card = memo(...)`: what
/// a wrapper returns is a function too. Or a constant with any other value. The code
/// that makes the value is its own. Returns the symbol id.
fn define_constant(
    value: Node,
    name: &str,
    kind: &'static str,
    extent: Extent,
    start: usize,
    ctx: &mut Ctx,
    scope: &Scope,
) -> String {
    let (id, qn) = match kind {
        kind::CONSTANT => {
            let shown = ctx.shown(&[name], value, extent, start);
            ctx.constant(scope, name, &shown, extent)
        }
        _ => {
            let end = callback_body(value).unwrap_or(extent.last.end_byte());
            // `getOrder: build.query({ headers: { key: "..." } })` has no body of a function.
            let secrets = Secrets::of(&[name], value, ctx.src);
            let signature = signature_of(&secrets.left_out(start, end, ctx.src));
            ctx.symbol(scope, name, kind, extent, signature, false)
        }
    };
    let locals = Bindings::of(value, ctx.src, scope.locals);
    let inner = Scope {
        qn: &qn,
        owner_id: &id,
        caller_id: &id,
        locals: Some(&locals),
        ..*scope
    };
    if value.kind() == "object" && !ctx.stores.members.contains_key(&value.id()) {
        object_members(value, &qn, ctx, &inner);
        return id;
    }
    if kind != kind::CONSTANT {
        ctx.references(&[value], &inner);
    }
    uses::read(value, ctx, &inner);
    visit(value, ctx, &inner);
    id
}

/// A function that a store keeps is a symbol under the name of the constant, wherever it
/// stands in the call that makes the store: `useCart.addItem`, `appRouter.orders.list`.
pub(super) fn member_of_store(member: Node, ctx: &mut Ctx, scope: &Scope) {
    let place = ctx.stores.members.get(&member.id()).cloned().unwrap_or_default();
    let Some((around, name)) = place.rsplit_once('.') else {
        return;
    };
    let qn = format!("{}.{around}", ctx.module_qn);
    let inside = Scope { qn: &qn, ..*scope };
    let value = member.child_by_field_name("value").map_or(member, unwrap);
    let (extent, start) = (Extent::of(member), member.start_byte());
    let id = if is_function_value(value) || value.kind() == "method_definition" {
        let def = FunctionDef {
            func: value,
            name,
            kind: kind::FUNCTION,
            extent,
            sig_start: start,
            is_test: false,
        };
        define_function(def, ctx, &inside)
    } else {
        // `build.query({ ... })`, `publicProcedure.query(() => [])`
        define_constant(value, name, kind::FUNCTION, extent, start, ctx, &inside)
    };
    ctx.defined.insert(value.id(), id);
}

/// Where the body of the function starts that a call is given, or a call in it:
/// `memo(forwardRef((props, ref) => { ... }))`. For a template it is where that starts.
fn callback_body(call: Node) -> Option<usize> {
    let mut calls = vec![call];
    // As many as anybody writes around one function.
    for _ in 0..6 {
        let call = calls.pop()?;
        let given = call.child_by_field_name("arguments");
        if let Some(template) = given.filter(|a| a.kind() == "template_string") {
            return Some(template.start_byte());
        }
        let given: Vec<Node> = arguments(call).into_iter().map(unwrap).collect();
        if let Some(function) = given.iter().find(|a| is_function_value(**a)) {
            return Some(function.child_by_field_name("body")?.start_byte());
        }
        calls.extend(given.into_iter().rev().filter(|a| a.kind() == "call_expression"));
    }
    None
}

/// Members of an object literal bound to a name: its functions are symbols
/// under `qn`, and everything else is code of the enclosing scope. The object that a
/// module exports has the module's own name, and what the file defines is not used by
/// being handed out in it.
fn object_members(object: Node, qn: &str, ctx: &mut Ctx, scope: &Scope) {
    if ctx.depth >= MAX_DEPTH {
        return;
    }
    ctx.depth += 1;
    let inside = Scope { qn, ..*scope };
    let mut cursor = object.walk();
    for member in object.named_children(&mut cursor) {
        let whole = member.child_by_field_name("value");
        let (key, value) = match member.kind() {
            "method_definition" => (member_name(member.child_by_field_name("name"), ctx.src), Some(member)),
            "pair" => (
                member_name(member.child_by_field_name("key"), ctx.src),
                whole.map(unwrap),
            ),
            _ => (None, None),
        };
        whole.into_iter().for_each(|whole| uses::casts(whole, ctx, scope));
        match (key, value) {
            (Some(key), Some(value)) if is_function_value(value) || value.kind() == "method_definition" => {
                let def = FunctionDef {
                    func: value,
                    name: &key,
                    kind: kind::FUNCTION,
                    extent: Extent::of(member),
                    sig_start: member.start_byte(),
                    is_test: false,
                };
                define_function(def, ctx, &inside);
            }
            (Some(key), Some(value)) if value.kind() == "object" => {
                object_members(value, &format!("{qn}.{key}"), ctx, scope);
            }
            _ => {
                let name = Some(value.unwrap_or(member));
                let name = name.filter(|n| matches!(n.kind(), "identifier" | "shorthand_property_identifier"));
                let is_own = |n: Node| !ctx.import_sources.contains_key(text(n, ctx.src));
                if qn != scope.qn || !name.is_some_and(is_own) {
                    visit_in(member, object, ctx, scope);
                }
            }
        }
    }
    ctx.depth -= 1;
}

/// A function or class written without a declaration of its own:
/// `export default () => {}`, `module.exports = class {}`. Its own name is used
/// when it has one, `fallback` otherwise. Returns the symbol id and name.
fn define_value(value: Node, fallback: &str, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<(String, String)> {
    let own = value.child_by_field_name("name").map(|n| text(n, ctx.src));
    let name = own.unwrap_or(fallback).to_string();
    let id = if is_function_value(value) {
        let def = FunctionDef {
            func: value,
            name: &name,
            kind: kind::FUNCTION,
            extent: Extent::of(outer),
            sig_start: value.start_byte(),
            is_test: false,
        };
        define_function(def, ctx, scope)
    } else if is_class_value(value) {
        define_class(
            value,
            &name,
            Extent::of(outer),
            after_decorators(value),
            &[],
            ctx,
            scope,
        )
    } else if ctx.answers_with(fallback) || wraps_a_function(value, ctx.src) {
        // `export default memo(function Card() { ... })`
        let own = wrapped(value, ctx.src).and_then(|f| f.child_by_field_name("name"));
        let own = own.map_or(fallback, |n| text(n, ctx.src));
        let extent = Extent::of(outer);
        let id = define_constant(value, own, kind::FUNCTION, extent, outer.start_byte(), ctx, scope);
        return Some((id, own.to_string()));
    } else {
        return None;
    };
    Some((id, name))
}

/// `exports.name = ...` and `module.exports = ...` export like `export` does;
/// any other assignment is ordinary code.
pub(super) fn assignment(node: Node, ctx: &mut Ctx, scope: &Scope) {
    let target = node
        .child_by_field_name("left")
        .and_then(|left| exports_target(left, ctx.src));
    let (Some(target), Some(value)) = (target, node.child_by_field_name("right").map(unwrap)) else {
        visit_children(node, ctx, scope);
        return;
    };
    let line = lines(node).0;
    match target {
        ExportsTarget::Named(name) if is_function_value(value) || is_class_value(value) => {
            // The exported name is the one other files use, whatever the function calls itself.
            if is_function_value(value) {
                let def = FunctionDef {
                    func: value,
                    name: &name,
                    kind: kind::FUNCTION,
                    extent: Extent::of(node),
                    sig_start: node.start_byte(),
                    is_test: false,
                };
                define_function(def, ctx, scope);
            } else {
                define_class(value, &name, Extent::of(node), node.start_byte(), &[], ctx, scope);
            }
        }
        ExportsTarget::Named(name) if wraps_a_function(value, ctx.src) => {
            let extent = Extent::of(node);
            define_constant(value, &name, kind::FUNCTION, extent, node.start_byte(), ctx, scope);
        }
        ExportsTarget::Whole if value.kind() == "identifier" => {
            ctx.default_exports.push(DefaultExport {
                name: text(value, ctx.src).to_string(),
                scope_qn: scope.qn.to_string(),
                line,
                is_whole: true,
            });
        }
        ExportsTarget::Whole if value.kind() == "object" => object_members(value, scope.qn, ctx, scope),
        ExportsTarget::Whole => match define_value(value, "default", node, ctx, scope) {
            Some((id, name)) => ctx.fact(&id, fact::DEFAULT_EXPORT, &name, fact::WHOLE, (line, line), true),
            None => visit_children(node, ctx, scope),
        },
        ExportsTarget::Named(_) => visit_children(node, ctx, scope),
    }
}

/// `export ...`. A re-export (`export { a } from "./b"`) is an import site and
/// was read by the prescan.
pub(super) fn export(node: Node, ctx: &mut Ctx, scope: &Scope) {
    if let Some(source) = node.child_by_field_name("source") {
        // A file of the repository is followed to the function itself. What comes
        // from anywhere else has no other symbol than the name it is exported by.
        let is_followed = plain_string(source, ctx.src).is_none_or(|s| s.starts_with('.'));
        for name in ctx.handed_on(lines(node)).into_iter().filter(|_| !is_followed) {
            let signature = ctx.signature(node.start_byte(), node.end_byte());
            ctx.symbol(scope, &name, kind::FUNCTION, Extent::of(node), signature, false);
        }
        return;
    }
    let decorators = children_of_kind(node, "decorator");
    let mut c = node.walk();
    let is_default = node.children(&mut c).any(|n| n.kind() == "default");
    let line = lines(node).0;
    let mut exported = None;
    if let Some(decl) = node.child_by_field_name("declaration") {
        match decl.kind() {
            "function_declaration" | "generator_function_declaration" => {
                exported = function_declaration(decl, node, ctx, scope);
            }
            "class_declaration" | "abstract_class_declaration" => {
                exported = class_declaration(decl, node, &decorators, ctx, scope);
            }
            "interface_declaration" => exported = interface(decl, node, ctx, scope),
            "type_alias_declaration" => exported = type_alias(decl, node, ctx, scope),
            "enum_declaration" => exported = enumeration(decl, node, ctx, scope),
            "lexical_declaration" | "variable_declaration" => variables(decl, node, ctx, scope),
            _ => visit(decl, ctx, scope),
        }
    } else if let Some(written) = node.child_by_field_name("value") {
        let value = unwrap(written);
        uses::casts(written, ctx, scope);
        match value.kind() {
            // `export default handler;`
            "identifier" => ctx.default_exports.push(DefaultExport {
                name: text(value, ctx.src).to_string(),
                scope_qn: scope.qn.to_string(),
                line,
                is_whole: false,
            }),
            "object" => object_members(value, scope.qn, ctx, scope),
            _ => {
                exported = define_value(value, "default", node, ctx, scope);
                if exported.is_none() {
                    // `export default connect(state)(Card)`: who imports it gets `Card`.
                    let name = wrapped(value, ctx.src).filter(|w| w.kind() == "identifier");
                    ctx.default_exports.extend(name.map(|name| DefaultExport {
                        name: text(name, ctx.src).to_string(),
                        scope_qn: scope.qn.to_string(),
                        line,
                        is_whole: false,
                    }));
                    visit_in(written, node, ctx, scope);
                }
            }
        }
    } else {
        // `export { f as default };` and TypeScript's `export = f;`
        let mut c = node.walk();
        let assigned = node.children(&mut c).any(|n| n.kind() == "=");
        let mut names: Vec<String> = Vec::new();
        if assigned {
            names.extend(
                children_of_kind(node, "identifier")
                    .first()
                    .map(|n| text(*n, ctx.src).to_string()),
            );
        }
        for specifier in children_of_kind(node, "export_clause")
            .into_iter()
            .flat_map(|clause| children_of_kind(clause, "export_specifier"))
        {
            let alias = specifier.child_by_field_name("alias").map(|a| text(a, ctx.src));
            if let (Some("default"), Some(name)) = (alias, specifier.child_by_field_name("name")) {
                names.push(text(name, ctx.src).to_string());
            }
        }
        for name in names {
            ctx.default_exports.push(DefaultExport {
                name,
                scope_qn: scope.qn.to_string(),
                line,
                is_whole: assigned,
            });
        }
    }
    if let (true, Some((id, name))) = (is_default, exported) {
        ctx.fact(&id, fact::DEFAULT_EXPORT, &name, "", (line, line), true);
    }
}
