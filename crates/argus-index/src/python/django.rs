//! The routes of Django: `urlpatterns` with `path`, `re_path` and `include`, and the
//! routers of the REST framework.
//!
//! What a file puts under a prefix itself has it right here. Of a list in another file a
//! fact says that it is put under a prefix, and the resolver joins the two. Which methods
//! a view answers stands at the view, often in another file too, so that is told there.

mod patterns;

use super::strings::dotted;
use super::{is_http_verb, lines, text, Args, Ctx, MAX_DEPTH};
use crate::facts::{fact_about, fact_site};
use argus_core::fact::{self, URL_PATTERNS};
use argus_core::{CallSite, FactSite};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Most lists and views that are followed from one to the next.
const MOST_STEPS: usize = 12;

/// Most lists and routes that are read in one file, where a list can stand in many others.
const MOST_READ: usize = 20_000;

/// What makes a view of a class: `OrderList.as_view()`.
const AS_VIEW: &str = "as_view";

/// What hands a request on to the view that it is given.
const HANDS_ON: [&str; 14] = [
    "cache_control",
    "cache_page",
    "csrf_exempt",
    "csrf_protect",
    "ensure_csrf_cookie",
    "gzip_page",
    "login_not_required",
    "login_required",
    "never_cache",
    "non_atomic_requests",
    "permission_required",
    "staff_member_required",
    "user_passes_test",
    "xframe_options_exempt",
];

/// A path, and whether the source says all of it.
#[derive(Clone)]
struct Path {
    text: String,
    is_sure: bool,
}

impl Path {
    fn new(text: impl Into<String>, is_sure: bool) -> Path {
        Path {
            text: text.into(),
            is_sure,
        }
    }

    fn joined(&self, next: &Path) -> Path {
        let (front, behind) = (self.text.trim_end_matches('/'), next.text.trim_start_matches('/'));
        Path::new(format!("{front}/{behind}"), self.is_sure && next.is_sure)
    }

    fn unsure(&self) -> Path {
        Path::new(self.text.clone(), false)
    }
}

/// What the file gives to a variable at its top.
#[derive(Clone, Copy)]
enum Given<'t> {
    /// `urlpatterns = [...]`, `urlpatterns += [...]`
    List(Node<'t>),
    /// `urlpatterns.append(path(...))`
    Item(Node<'t>),
    /// `router.register("orders", OrderViewSet)`
    Registered(Node<'t>),
}

/// What answers a request.
struct View {
    /// The detail of its fact, one of [`fact::OF_VIEW`].
    detail: String,
    /// The view as it is written, and the line of that.
    name: String,
    line: i64,
}

impl View {
    fn new(detail: &str, name: String, at: Node) -> View {
        let line = lines(at).0;
        View {
            detail: detail.to_string(),
            name,
            line,
        }
    }
}

struct Reader<'c, 'a, 't> {
    ctx: &'c mut Ctx<'a>,
    /// The symbol of the file.
    module: &'c str,
    /// The variables of the file, in the order they are written.
    names: Vec<String>,
    given: HashMap<String, Vec<Given<'t>>>,
    /// The lists and routers that were read, alone or as a part of another one.
    used: HashSet<String>,
    /// Those that are read right now.
    open: Vec<String>,
    /// How many lists and routes were read.
    read: usize,
    /// The variable that all of them are a part of, and the lines that it was told for.
    on: String,
    told: HashSet<i64>,
    /// The views of the routes that are sure, with the lines that name them.
    views: HashSet<(String, i64)>,
}

/// Reads the routes at the top of a file, once its imports are known.
pub(super) fn read(root: Node, module: &str, ctx: &mut Ctx) {
    let mut reader = Reader {
        ctx,
        module,
        names: Vec::new(),
        given: HashMap::new(),
        used: HashSet::new(),
        open: Vec::new(),
        read: 0,
        on: String::new(),
        told: HashSet::new(),
        views: HashSet::new(),
    };
    reader.learn(root);
    reader.settings();
    if !reader.knows("django") && !reader.knows("rest_framework") {
        return;
    }
    // A list stands above the one that it is a part of.
    let mut seen = HashSet::new();
    let others = std::mem::take(&mut reader.names).into_iter().rev();
    let others: Vec<String> = others.filter(|name| seen.insert(name.clone())).collect();
    for name in std::iter::once(URL_PATTERNS.to_string()).chain(others) {
        if !reader.used.contains(&name) && (name == URL_PATTERNS || reader.holds_routes(&name)) {
            reader.on.clone_from(&name);
            reader.told.clear();
            reader.variable(&name, &Path::new("", true));
        }
    }
    // A route says which view it has. That the file uses the view as well would only make all
    // else that is in the file depend on it.
    let views = std::mem::take(&mut reader.views);
    let is_told = |user: &str, name: &str, line: i64| user == module && views.contains(&(name.to_string(), line));
    let is_view = |f: &FactSite| f.kind == fact::REFERENCE && is_told(&f.symbol_id, &f.key, f.line);
    ctx.asks.retain(|ask| !ask.said().is_some_and(is_view));
    let is_made = |c: &CallSite| c.name == AS_VIEW && is_told(&c.caller_id, &c.receiver, c.line);
    ctx.out.calls.retain(|c| !is_made(c));
}

impl<'t> Reader<'_, '_, 't> {
    fn text(&self, node: Node) -> &str {
        text(node, self.ctx.src)
    }

    /// Whether the file imports something of a library.
    fn knows(&self, library: &str) -> bool {
        self.ctx.out.imports.iter().any(|i| is_part_of(&i.module, library))
    }

    /// What `name` is called in the library that it is imported from.
    fn is_of(&self, name: &str, library: &str) -> Option<&str> {
        let import = self.ctx.out.imports.iter().find(|i| i.alias == name)?;
        is_part_of(&import.module, library).then_some(import.name.as_str())
    }

    /// Notes what the variables at the top are given, also below an `if`.
    fn learn(&mut self, around: Node<'t>) {
        let mut c = around.walk();
        for node in around.named_children(&mut c) {
            match node.kind() {
                "assignment" | "augmented_assignment" => {
                    let (left, right) = (node.child_by_field_name("left"), node.child_by_field_name("right"));
                    if let (Some(left), Some(right)) = (left.filter(|n| n.kind() == "identifier"), right) {
                        let name = self.text(left).to_string();
                        self.give(name, Given::List(right));
                    }
                }
                "call" => self.learn_call(node),
                "expression_statement"
                | "if_statement"
                | "elif_clause"
                | "else_clause"
                | "try_statement"
                | "except_clause"
                | "with_statement"
                | "block" => self.deeper(|r| r.learn(node)),
                _ => {}
            }
        }
    }

    fn learn_call(&mut self, call: Node<'t>) {
        let function = call
            .child_by_field_name("function")
            .and_then(|f| dotted(f, self.ctx.src));
        let args = Args::of(call, self.ctx.src).positional;
        let Some((name, given)) = function
            .as_deref()
            .and_then(|f| f.split_once('.'))
            .and_then(|(name, method)| {
                let given = match method {
                    "register" => Given::Registered(call),
                    "append" | "insert" => Given::Item(*args.last()?),
                    // `router.registry.extend(orders.registry)`: all that is on another router.
                    "extend" | "registry.extend" => Given::List(*args.first()?),
                    _ => return None,
                };
                Some((name, given))
            })
        else {
            return;
        };
        self.give(name.to_string(), given);
    }

    fn give(&mut self, name: String, given: Given<'t>) {
        self.names.push(name.clone());
        self.given.entry(name).or_default().push(given);
    }

    fn lists(&self, name: &str) -> impl Iterator<Item = Node<'t>> + '_ {
        let given = self.given.get(name).into_iter().flatten();
        given.filter_map(|given| match given {
            Given::List(list) => Some(*list),
            _ => None,
        })
    }

    /// `ROOT_URLCONF = "shop.urls"`: in that file everything begins.
    fn settings(&mut self) {
        let files: Vec<Node> = self.lists("ROOT_URLCONF").collect();
        for file in files {
            if let Some((path, is_sure)) = self.ctx.key_of(file, None) {
                self.mount(file, &Path::new("", is_sure), &path);
            }
        }
    }

    /// The function of Django that a call calls: `path` of `path("orders/", views.orders)`.
    fn function(&self, call: Node) -> Option<&str> {
        let function = call
            .child_by_field_name("function")
            .filter(|f| f.kind() == "identifier")?;
        self.is_of(self.text(function), "django")
    }

    /// Whether a variable holds routes that another file can take from here.
    fn holds_routes(&self, name: &str) -> bool {
        let is_route = |item: Node| matches!(self.function(item), Some("path" | "re_path" | "url"));
        let has_routes = |given: &Given| match given {
            Given::List(list) if matches!(list.kind(), "list" | "tuple") => {
                let mut c = list.walk();
                let has = list.named_children(&mut c).any(is_route);
                has
            }
            Given::Item(item) => is_route(*item),
            _ => false,
        };
        let mut given = self.given.get(name).into_iter().flatten();
        self.is_router(name).is_some() || given.any(has_routes)
    }

    /// Whether a variable holds a router of the REST framework, and how sure that is: the
    /// file makes it one, or it is called so and comes from another file.
    fn is_router(&self, name: &str) -> Option<bool> {
        if self.lists(name).next().is_none() {
            let is_imported = self.ctx.out.imports.iter().any(|i| i.alias == name);
            let is_registered = self.given.contains_key(name);
            return (is_imported && is_registered && is_called_a_router(name)).then_some(false);
        }
        let (_, class) = self.made(name)?;
        let first = class.split('.').next().unwrap_or(&class);
        class
            .ends_with("Router")
            .then(|| self.is_of(first, "rest_framework").is_some())
    }

    /// The call that makes what a variable holds, and the class: `DefaultRouter()`, or the
    /// first of two.
    fn made(&self, name: &str) -> Option<(Node<'t>, String)> {
        let mut value = self.lists(name).next()?;
        while matches!(value.kind(), "conditional_expression" | "parenthesized_expression") {
            value = value.named_child(0)?;
        }
        let class = value
            .child_by_field_name("function")
            .filter(|_| value.kind() == "call")?;
        Some((value, dotted(class, self.ctx.src)?))
    }

    /// What all routes of a router have in front: `/books/{pk}` when it is made by
    /// `NestedSimpleRouter(router, "books", lookup="book")`.
    fn front_of(&self, router: &str, steps: usize) -> Path {
        let Some((call, _)) = self.made(router).filter(|(_, class)| class.contains("Nested")) else {
            return Path::new("", true);
        };
        let args = Args::of(call, self.ctx.src);
        let parent = args.get(0, "parent_router").map_or("", |n| self.text(n));
        let prefix = args.get(1, "parent_prefix").and_then(|n| self.path(n, true));
        let front = match self.is_router(parent) {
            Some(true) if steps < MOST_STEPS => self.front_of(parent, steps + 1),
            _ => Path::new("", false),
        };
        front
            .joined(&prefix.unwrap_or(Path::new("${}", false)))
            .joined(&Path::new("{pk}", true))
    }

    /// Runs `inside` one level deeper in the tree, as far as code is read.
    fn deeper(&mut self, inside: impl FnOnce(&mut Self)) {
        if self.ctx.depth < MAX_DEPTH {
            self.ctx.depth += 1;
            inside(self);
            self.ctx.depth -= 1;
        }
    }

    fn goes_on(&mut self) -> bool {
        self.read += 1;
        self.read <= MOST_READ
    }

    /// Reads all that a variable of the file holds.
    fn variable(&mut self, name: &str, front: &Path) {
        if self.open.len() >= MOST_STEPS || self.open.iter().any(|open| open == name) || !self.goes_on() {
            return;
        }
        self.used.insert(name.to_string());
        self.open.push(name.to_string());
        let router = self.is_router(name);
        let front = &front.joined(&self.front_of(name, 0));
        for given in self.given.get(name).cloned().unwrap_or_default() {
            match (given, router) {
                (Given::List(list), _) => self.list(list, front),
                (Given::Item(item), _) => self.item(item, front),
                (Given::Registered(call), Some(is_sure)) => self.register(call, front, is_sure),
                (Given::Registered(_), None) => {}
            }
        }
        self.open.pop();
    }

    /// Reads an expression that stands for a list of routes.
    fn list(&mut self, node: Node<'t>, front: &Path) {
        let mut c = node.walk();
        let parts: Vec<Node> = node.named_children(&mut c).collect();
        match node.kind() {
            "list" | "tuple" => {
                for part in parts {
                    match part.kind() {
                        "list_splat" => self.deeper(|r| r.list(part, front)),
                        _ => self.item(part, front),
                    }
                }
            }
            "list_splat" | "parenthesized_expression" | "binary_operator" => {
                for part in parts {
                    self.deeper(|r| r.list(part, front));
                }
            }
            "conditional_expression" => {
                for part in [parts.first(), parts.get(2)].into_iter().flatten() {
                    self.deeper(|r| r.list(*part, &front.unsure()));
                }
            }
            "identifier" | "attribute" => self.named(node, front),
            "call" => {
                let args = Args::of(node, self.ctx.src).positional;
                match self.text(node.child_by_field_name("function").unwrap_or(node)) {
                    // The language can stand in front.
                    "i18n_patterns" => {
                        for item in args {
                            self.item(item, &front.unsure());
                        }
                    }
                    "format_suffix_patterns" => {
                        if let Some(list) = args.first() {
                            self.deeper(|r| r.list(*list, front));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Reads a list by its name: one of this file, `router.urls`, or one of another file.
    fn named(&mut self, node: Node<'t>, front: &Path) {
        let Some(name) = dotted(node, self.ctx.src) else { return };
        let router = name.strip_suffix(".urls").or(name.strip_suffix(".registry"));
        if self.given.contains_key(router.unwrap_or(&name)) {
            return self.variable(router.unwrap_or(&name), front);
        }
        let first = name.split('.').next().unwrap_or(&name);
        if self
            .ctx
            .out
            .imports
            .iter()
            .any(|i| i.alias.split('.').next() == Some(first))
        {
            let list = router.filter(|router| is_called_a_router(router)).unwrap_or(&name);
            self.add(node, fact::API_MOUNT, front, URL_PATTERNS, list);
        }
    }

    /// `path("orders/", views.orders)`, `re_path(r"^api/", include("api.urls"))`
    fn item(&mut self, call: Node<'t>, front: &Path) {
        if !self.goes_on() {
            return;
        }
        let is_regex = match self.function(call) {
            Some("path") => false,
            Some("re_path" | "url") => true,
            _ => return,
        };
        let args = Args::of(call, self.ctx.src);
        let route = args.get(0, if is_regex { "regex" } else { "route" });
        let (Some(route), Some(view)) = (route.or(args.keyword("route")), args.get(1, "view")) else {
            return;
        };
        let path = self.path(route, is_regex);
        if view.kind() == "call" && self.function(view) == Some("include") {
            let unknown = Path::new("${}", false);
            let front = front.joined(&path.unwrap_or(unknown));
            if let Some(included) = Args::of(view, self.ctx.src).get(0, "arg") {
                self.include(included, &front);
            }
            return;
        }
        let Some(path) = path else { return };
        let mut views = Vec::new();
        let is_sure = self.views(view, 0, &mut views);
        let path = front.joined(&Path::new(path.text, path.is_sure && is_sure));
        for view in views {
            self.route(call, &path, view);
        }
    }

    /// The path that is written for a route.
    fn path(&self, node: Node, is_regex: bool) -> Option<Path> {
        // `path(_("about/"), ...)` is another one in each language.
        let is_translated = self.function(node).is_some_and(|name| name.contains("gettext"));
        let written = match is_translated {
            true => *Args::of(node, self.ctx.src).positional.last()?,
            false => node,
        };
        let (text, is_plain) = self.ctx.key_of(written, None)?;
        let (path, is_sure) = match is_regex {
            true => patterns::of_regex(&text),
            false => (patterns::of_path(&text), true),
        };
        Some(Path::new(path, is_plain && is_sure && !is_translated))
    }

    /// `include("orders.urls")`, `include((router.urls, "api"))`, `include([path(...)])`
    fn include(&mut self, mut included: Node<'t>, front: &Path) {
        while let Some(list) = included.named_child(0).filter(|_| included.kind() == "tuple") {
            included = list;
        }
        if let Some((path, is_sure)) = self.ctx.key_of(included, None) {
            self.mount(included, &front.joined(&Path::new("", is_sure)), &path);
        } else {
            self.deeper(|r| r.list(included, front));
        }
    }

    /// `router.register(r"orders", OrderViewSet)`
    fn register(&mut self, call: Node, front: &Path, is_sure: bool) {
        let args = Args::of(call, self.ctx.src);
        let (Some(prefix), Some(set)) = (args.get(0, "prefix"), args.get(1, "viewset")) else {
            return;
        };
        let (Some(prefix), Some(name)) = (self.path(prefix, true), dotted(set, self.ctx.src)) else {
            return;
        };
        let path = front.joined(&Path::new(prefix.text, prefix.is_sure && is_sure));
        self.route(call, &path, View::new(fact::OF_VIEW_SET, name, set));
    }

    fn route(&mut self, call: Node, path: &Path, view: View) {
        self.add(call, fact::API_EXPOSE, path, &view.detail, &view.name);
        if path.is_sure {
            self.views.insert((view.name, view.line));
        }
    }

    /// What answers for a view as it is written, and whether that is sure.
    fn views(&self, view: Node<'t>, steps: usize, found: &mut Vec<View>) -> bool {
        let name = dotted(view, self.ctx.src).unwrap_or_default();
        match view.kind() {
            // `admin.site.urls` stands for routes of a library.
            "attribute" if name.ends_with(".urls") => return true,
            "identifier" => {
                // `order_list = OrderList.as_view()` in this file
                let held: Vec<Node> = self.lists(&name).collect();
                if let ([held], true) = (held.as_slice(), steps < MOST_STEPS) {
                    return self.views(*held, steps + 1, found);
                }
            }
            "call" => return self.view_of_call(view, steps, found),
            _ => {}
        }
        found.push(View::new(fact::OF_VIEW, name, view));
        true
    }

    fn view_of_call(&self, call: Node<'t>, steps: usize, found: &mut Vec<View>) -> bool {
        let args = Args::of(call, self.ctx.src);
        let Some(mut function) = call.child_by_field_name("function") else {
            return false;
        };
        let method = function.child_by_field_name("attribute").map_or("", |m| self.text(m));
        let object = function
            .child_by_field_name("object")
            .and_then(|o| dotted(o, self.ctx.src));
        match (method, object) {
            // One that is called with messages and not with requests.
            ("as_asgi", _) => return true,
            (AS_VIEW, Some(class)) => {
                let actions = args.get(0, "actions").filter(|a| a.kind() == "dictionary");
                match actions {
                    Some(actions) => found.extend(self.actions(actions, &class, call)),
                    None => found.push(View::new(fact::OF_VIEW, class, call)),
                }
                return true;
            }
            _ => {}
        }
        // `cache_page(60)(views.orders)`
        while let Some(inner) = function.child_by_field_name("function") {
            function = inner;
        }
        let name = dotted(function, self.ctx.src).unwrap_or_default();
        let last = name.rsplit('.').next().unwrap_or(&name);
        if last.starts_with(|c: char| c.is_uppercase()) {
            // `OrderFeed()`, an object that is called
            found.push(View::new(fact::OF_VIEW, name, call));
            return true;
        }
        match args.positional.first() {
            Some(view) if steps < MOST_STEPS => self.views(*view, steps + 1, found) && HANDS_ON.contains(&last),
            _ => false,
        }
    }

    /// `{"get": "list", "post": "create"}` of a view set.
    fn actions(&self, dictionary: Node, class: &str, call: Node) -> Vec<View> {
        let mut c = dictionary.walk();
        let pairs = dictionary.named_children(&mut c).filter(|n| n.kind() == "pair");
        let text = |node: Option<Node>| node.and_then(|n| self.ctx.key_of(n, None)).map(|(text, _)| text);
        let actions = pairs.filter_map(|pair| {
            let method = text(pair.child_by_field_name("key")).filter(|m| is_http_verb(m))?;
            let action = text(pair.child_by_field_name("value"))?;
            let detail = format!("{}{} {action}", fact::OF_ACTION, method.to_ascii_uppercase());
            Some(View::new(&detail, class.to_string(), call))
        });
        actions.collect()
    }

    /// The routes of a file, named by its path, get what is in front.
    fn mount(&mut self, at: Node, front: &Path, file: &str) {
        self.add(at, fact::API_MOUNT, front, "", &format!("{file}:{URL_PATTERNS}"));
    }

    /// Adds a fact about the lines of `at`, and says in which list it is.
    fn add(&mut self, at: Node, kind: &str, path: &Path, detail: &str, target: &str) {
        let (file, module) = (self.ctx.path, self.module);
        let key = if kind == fact::API_MOUNT {
            path.text.trim_end_matches('/')
        } else {
            &path.text
        };
        let route = fact_site(file, module, kind, key, detail, lines(at), path.is_sure);
        self.ctx.out.facts.push(fact_about(target, route));
        if !self.on.is_empty() && self.told.insert(lines(at).0) {
            // Nobody is served by it until another file includes it.
            let on = fact_site(file, module, fact::API_ROUTER, &self.on, "", lines(at), false);
            self.ctx.out.facts.push(on);
        }
    }
}

/// What a decorator says about the requests that a view answers: `@require_POST`,
/// `@api_view(["GET"])`, `@action(detail=True, methods=["post"])`.
pub(super) fn decorator_facts(decorator: Node, expr: Node, ctx: &mut Ctx, def_id: &str) {
    let function = expr.child_by_field_name("function").unwrap_or(expr);
    let Some(name) = dotted(function, ctx.src) else { return };
    let (first, last) = (
        name.split('.').next().unwrap_or(&name),
        name.rsplit('.').next().unwrap_or(&name),
    );
    let mut imports = ctx.out.imports.iter().filter(|i| i.alias == first);
    if !imports.any(|i| is_part_of(&i.module, "django") || is_part_of(&i.module, "rest_framework")) {
        return;
    }
    let args = Args::of(expr, ctx.src);
    let itself = Path::new("/", true);
    let (behind, methods) = match last {
        "require_GET" | "require_safe" => (itself, Some(vec!["GET".to_string()])),
        "require_POST" => (itself, Some(vec!["POST".to_string()])),
        "require_http_methods" => (itself, methods(args.get(0, "request_method_list"), ctx)),
        "api_view" => (itself, methods(args.get(0, "http_method_names"), ctx)),
        "action" => {
            let is_detail = args.get(1, "detail").map(|n| n.kind() == "true");
            let Some(is_detail) = is_detail else { return };
            (
                behind_set(decorator, &args, is_detail, ctx),
                methods(args.get(0, "methods"), ctx),
            )
        }
        "detail_route" | "list_route" => {
            let behind = behind_set(decorator, &args, last == "detail_route", ctx);
            (behind, methods(args.get(0, "methods"), ctx))
        }
        _ => return,
    };
    answers(def_id, &behind, methods, expr, ctx);
}

/// `http_method_names = ["get", "post"]`: a class that answers nothing else.
pub(super) fn class_facts(statement: Node, ctx: &mut Ctx, class: &str) {
    let Some(assignment) = statement.named_child(0).filter(|a| a.kind() == "assignment") else {
        return;
    };
    let left = assignment.child_by_field_name("left").map_or("", |n| text(n, ctx.src));
    if left == "http_method_names" {
        let methods = methods(assignment.child_by_field_name("right"), ctx);
        answers(class, &Path::new("/", true), methods, assignment, ctx);
    }
}

fn answers(symbol: &str, behind: &Path, methods: Option<Vec<String>>, at: Node, ctx: &mut Ctx) {
    let is_sure = behind.is_sure && methods.is_some();
    for method in methods.unwrap_or_else(|| vec!["ANY".to_string()]) {
        ctx.fact(symbol, fact::API_ANSWERS, &behind.text, &method, lines(at), is_sure);
    }
}

/// The path of an `@action` behind that of its view set: `/{pk}/close/` when it is about
/// one thing. It is called like the function when nothing else is said.
fn behind_set(decorator: Node, args: &Args, is_detail: bool, ctx: &Ctx) -> Path {
    let set = Path::new(if is_detail { "/{pk}/" } else { "/" }, true);
    let written = args.keyword("url_path");
    let given = written.and_then(|n| ctx.key_of(n, None)).map(|(text, is_plain)| {
        let (path, is_sure) = patterns::of_regex(&text);
        Path::new(path, is_plain && is_sure)
    });
    let definition = decorator.parent().and_then(|d| d.child_by_field_name("definition"));
    let name = definition.and_then(|d| d.child_by_field_name("name"));
    let own = || Path::new(name.map_or("", |n| text(n, ctx.src)), written.is_none());
    set.joined(&given.unwrap_or_else(own))
}

/// The methods of a list, `GET` when there is none, and nothing when it is not known. What
/// the framework answers by itself (`HEAD`, `OPTIONS`) is left out.
fn methods(list: Option<Node>, ctx: &Ctx) -> Option<Vec<String>> {
    let Some(list) = list else {
        return Some(vec!["GET".to_string()]);
    };
    if !matches!(list.kind(), "list" | "tuple" | "set") {
        return None;
    }
    let mut c = list.walk();
    let items: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
    let method = |item: &Node| {
        let word = match item.kind() {
            // `HTTPMethod.POST`
            "attribute" => text(item.child_by_field_name("attribute")?, ctx.src).to_string(),
            _ => ctx.key_of(*item, None)?.0,
        };
        is_http_verb(&word).then(|| word.to_ascii_uppercase())
    };
    let methods: Option<Vec<String>> = items.iter().map(method).collect();
    let is_asked = |method: &String| !matches!(method.as_str(), "HEAD" | "OPTIONS");
    methods.map(|methods| methods.into_iter().filter(is_asked).collect())
}

/// Whether a module is of a library: `rest_framework_nested.routers` of `rest_framework`.
fn is_part_of(module: &str, library: &str) -> bool {
    let first = module.split('.').next().unwrap_or(module);
    first == library || (library == "rest_framework" && first.starts_with("rest_framework_"))
}

fn is_called_a_router(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    last.to_ascii_lowercase().contains("router")
}
