//! ASP.NET controllers: `[Route]` on the class, `[HttpGet("{id}")]` on its
//! methods, put together the way the framework does it.

use super::endpoints::{plain_route, verb};
use super::names::is_interface_name;
use super::syntax::{attributes, child_of_kind, hole_text, modifiers, Attribute, Type};
use super::walk::Reader;
use argus_core::fact;
use std::collections::HashSet;
use tree_sitter::Node;

/// Base classes of the framework. They have no route of their own.
const FRAMEWORK_BASES: &[&str] = &["ControllerBase", "Controller", "ODataController", "ApiController"];

/// The most base classes of one file that are followed.
const MOST_BASES: usize = 8;

/// The most routes of one class and the most HTTP methods of one action: each of
/// them is put together with each of the others.
const MOST_ROUTES: usize = 16;

/// A route template with `[controller]` still in it.
#[derive(Clone)]
struct Template {
    text: String,
    certain: bool,
}

/// What stands in front of the routes of a controller.
enum ClassRoutes {
    /// One route for each `[Route]`.
    Written(Vec<Template>),
    /// `[RoutePrefix]` of the old frameworks, which only counts in front of a
    /// route of the method itself.
    Prefix(Vec<Template>),
    None,
    /// The base class, in another file, may have one. Its name.
    Unknown(String),
    /// Another part of this class may have one. The name of the class.
    Partial(String),
}

/// One route of an action: the methods it answers to and its own template.
struct Selector<'a> {
    verbs: Vec<String>,
    template: Option<Template>,
    node: Node<'a>,
}

impl<'a> Reader<'_, 'a> {
    pub(super) fn controller(&mut self, index: usize) {
        let src = self.src;
        let class = &self.names.classes[index];
        if class.has("static") || class.is_interface() || class.attribute("NonController").is_some() {
            return;
        }
        // `EnemyController : MonoBehaviour` is none. What tells is a class of the
        // framework, or its attributes on something called a controller.
        let of_framework = class.bases.iter().any(|b| FRAMEWORK_BASES.contains(&b.name));
        let called_one =
            class.name.ends_with("Controller") || class.bases.iter().any(|b| b.name.contains("Controller"));
        let marked = ["ApiController", "Controller"]
            .iter()
            .any(|a| class.attribute(a).is_some());
        let imports = self.words.mvc;
        // `class Create : EndpointBaseAsync.WithRequest<Order>...` has one action.
        let bases = child_of_kind(class.node, "base_list").map_or("", |b| src.text(b));
        let one_action = bases.contains("EndpointBase") || bases.contains("BaseAsyncEndpoint");
        if !(of_framework || marked || called_one || one_action) {
            return;
        }
        let old_api = class.bases.iter().any(|b| b.name == "ApiController")
            || (self.words.web_api && class.bases.iter().any(|b| b.name.ends_with("ApiController")));
        let routes = match self.class_routes(index) {
            ClassRoutes::Unknown(_) if one_action => ClassRoutes::None,
            routes => routes,
        };
        let shared = class.has("abstract") || class.is_generic();
        let api = class.attribute("ApiController").is_some();
        let area = self.area(index);
        let name = class.name.strip_suffix("Controller").filter(|n| !n.is_empty());
        let name = name.unwrap_or(class.name);

        let mut found = Vec::new();
        for method in class.methods() {
            let modifiers = modifiers(src, method);
            let hidden = ["static", "abstract", "private", "protected", "internal"];
            if !modifiers.contains(&"public") || hidden.iter().any(|m| modifiers.contains(m)) {
                continue;
            }
            let attributes = attributes(src, method);
            if attributes.iter().any(|a| a.name == "NonAction") {
                continue;
            }
            // Without an attribute it is the action of the base class, or a hook
            // of the framework such as `OnActionExecuting`.
            let says_route = |a: &Attribute| a.name == "Route" || verbs_of(a).is_some();
            if modifiers.contains(&"override") && !attributes.iter().any(says_route) {
                continue;
            }
            let Some(name_node) = method.child_by_field_name("name") else {
                continue;
            };
            let mut selectors = self.selectors(&attributes, name_node);
            if old_api {
                for selector in selectors.iter_mut().filter(|s| s.verbs == ["ANY"]) {
                    selector.verbs = vec![verb_of_name(src.text(name_node)).to_string()];
                }
            }
            let has_template = selectors.iter().any(|s| s.template.is_some());
            let says_verb = attributes.iter().any(|a| verbs_of(a).is_some());
            // Without a word of the framework on it, it is an action only when
            // its class says so or it returns what actions return.
            let is_action = has_template
                || says_verb
                || old_api
                || matches!(routes, ClassRoutes::Written(_))
                || ((of_framework || imports) && !one_action && returns_result(src, method));
            if !is_action || child_of_kind(method, "type_parameter_list").is_some() {
                continue;
            }
            let action_name = attributes.iter().find(|a| a.name == "ActionName");
            let action_name = action_name.and_then(|a| self.text_of(a.args.get("name", 0)?).whole());
            // The framework leaves the ending `Async` away, unless it is told not to.
            let written = src.text(name_node);
            let short = written.strip_suffix("Async").filter(|s| !s.is_empty());
            let action = Template {
                certain: action_name.is_some() || short.is_none(),
                text: action_name.unwrap_or_else(|| short.unwrap_or(written).to_string()),
            };
            let owner = self
                .names
                .symbol(src, method)
                .map_or(self.frame().symbol, |s| s.id.as_str());
            let tokens = Tokens {
                controller: (!shared).then_some(name),
                area: area.as_ref(),
                action: &action,
                is_api: api,
            };
            let usual = match (old_api, area.is_some()) {
                (true, _) => "api/[controller]",
                (_, true) => "[area]/[controller]/[action]",
                _ => "[controller]/[action]",
            };
            for selector in &selectors {
                // `[ApiController]` without any route does not start.
                for (route, certain) in joined(&routes, selector, &tokens, usual) {
                    if api && selector.template.is_none() && matches!(routes, ClassRoutes::None) {
                        continue;
                    }
                    let certain = certain && !shared;
                    for verb in &selector.verbs {
                        found.push((owner, verb.clone(), route.clone(), certain, selector.node));
                    }
                }
            }
        }
        // All routes of one method together: verb by verb, then route by route.
        for (owner, verb, route, certain, node) in found {
            self.fact_of(owner, fact::API_EXPOSE, &route, &verb, node, certain, "");
        }
    }

    /// The `[Route]` attributes of a class, or of the nearest base class with one.
    fn class_routes(&self, index: usize) -> ClassRoutes {
        let mut at = index;
        for _ in 0..MOST_BASES {
            let class = &self.names.classes[at];
            let written = class
                .attributes
                .iter()
                .filter(|a| matches!(a.name, "Route" | "RoutePrefix"))
                .take(MOST_ROUTES);
            let written: Vec<Template> = written
                .map(|a| match a.args.get("template", 0).or_else(|| a.args.named("prefix")) {
                    Some(template) => self.template(template),
                    None => Template {
                        text: String::new(),
                        certain: true,
                    },
                })
                .collect();
            if !written.is_empty() {
                return match class.attribute("Route") {
                    Some(_) => ClassRoutes::Written(written),
                    None => ClassRoutes::Prefix(written),
                };
            }
            if class.has("partial") {
                return ClassRoutes::Partial(class.name.to_string());
            }
            let Some(base) = class.base_class().filter(|b| !FRAMEWORK_BASES.contains(&b.name)) else {
                return ClassRoutes::None;
            };
            match self.names.class_named(base.name) {
                Some(here) => at = here,
                None => return ClassRoutes::Unknown(base.name.to_string()),
            }
        }
        ClassRoutes::Unknown(self.names.classes[at].name.to_string())
    }

    fn area(&self, index: usize) -> Option<Template> {
        let mut at = index;
        for _ in 0..MOST_BASES {
            let class = &self.names.classes[at];
            if let Some(area) = class.attribute("Area") {
                return Some(self.template(area.args.get("areaName", 0)?));
            }
            at = self.names.class_named(class.base_class()?.name)?;
        }
        None
    }

    fn template(&self, node: Node<'a>) -> Template {
        let (text, certain) = self.name_in(node);
        Template { text, certain }
    }

    /// The routes the attributes of a method make. An attribute with a template
    /// is a route; one without only says the HTTP method: of the `[Route]` next to
    /// it, or of the route of the class.
    fn selectors(&self, attributes: &[Attribute<'a>], name: Node<'a>) -> Vec<Selector<'a>> {
        let mut defining = Vec::new();
        let mut silent: Vec<String> = Vec::new();
        let mut silent_node = None;
        let mut has_route = false;
        for a in attributes {
            let verbs = verbs_of(a);
            let template = match a.name {
                "Route" => a.args.get("template", 0),
                "AcceptVerbs" => a.args.named("Route"),
                _ if verbs.is_some() => a.args.get("template", 0),
                _ => continue,
            };
            let verbs = match (a.name, verbs) {
                ("AcceptVerbs", _) => self.accepted_verbs(a),
                (_, Some(verb)) => vec![verb.to_string()],
                _ => Vec::new(),
            };
            match template {
                Some(template) => {
                    has_route |= verbs.is_empty();
                    defining.push(Selector {
                        verbs,
                        template: Some(self.template(template)),
                        node: a.node,
                    });
                }
                None => {
                    silent.extend(verbs);
                    silent_node.get_or_insert(a.node);
                }
            }
        }
        let mut known = HashSet::new();
        silent.retain(|v| known.insert(v.clone()));
        silent.truncate(MOST_ROUTES);
        for route in defining.iter_mut().filter(|s| s.verbs.is_empty()) {
            route.verbs = silent.clone();
        }
        if !has_route && !silent.is_empty() || defining.is_empty() {
            defining.push(Selector {
                verbs: silent,
                template: None,
                node: silent_node.unwrap_or(name),
            });
        }
        for selector in defining.iter_mut().filter(|s| s.verbs.is_empty()) {
            selector.verbs.push("ANY".to_string());
        }
        defining
    }

    /// `[AcceptVerbs("GET", "POST")]`, `[AcceptVerbs(HttpVerbs.Get | HttpVerbs.Post)]`.
    fn accepted_verbs(&self, attribute: &Attribute<'a>) -> Vec<String> {
        let mut found = Vec::new();
        for arg in attribute.args.unnamed() {
            match self.text_of(arg).whole() {
                Some(text) => found.extend(text.split(',').map(|v| v.trim().to_ascii_uppercase())),
                None => {
                    let named = self.src.text(arg).split('|').filter_map(|v| v.rsplit('.').next());
                    found.extend(named.filter_map(|v| verb(v.trim())).map(str::to_string));
                }
            }
        }
        found
    }
}

/// `GET` for `[HttpGet]`; "" for `[AcceptVerbs]`, whose arguments say it.
fn verbs_of(attribute: &Attribute) -> Option<&'static str> {
    match attribute.name {
        "AcceptVerbs" => Some(""),
        name => name.strip_prefix("Http").and_then(verb),
    }
}

/// The HTTP method of an action of Web API 2 that says none: `GetOrders`.
fn verb_of_name(name: &str) -> &'static str {
    let verbs = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
    let starts = |v: &&&str| name.get(..v.len()).is_some_and(|start| start.eq_ignore_ascii_case(v));
    verbs.iter().find(starts).copied().unwrap_or("POST")
}

/// True for `IActionResult`, `Task<ActionResult<Order>>`, `JsonResult`, ...
fn returns_result<'a>(src: &crate::stacks::Source<'a>, method: Node<'a>) -> bool {
    let Some(returns) = method.child_by_field_name("returns") else {
        return false;
    };
    let mut ty = Type::of(src, returns);
    if matches!(ty.name, "Task" | "ValueTask") && ty.args.len() == 1 {
        ty = Type::of(src, ty.args[0]);
    }
    ty.name.ends_with("Result") && (ty.name.ends_with("ActionResult") || !is_interface_name(ty.name))
}

/// What the words in brackets stand for.
struct Tokens<'t> {
    /// `None` in a class that others derive from.
    controller: Option<&'t str>,
    area: Option<&'t Template>,
    action: &'t Template,
    /// The class says `[ApiController]`.
    is_api: bool,
}

/// The routes of one selector, one for each route of the class. `usual` is the
/// pattern most apps register for actions without a route.
fn joined(routes: &ClassRoutes, selector: &Selector, tokens: &Tokens, usual: &str) -> Vec<(String, bool)> {
    let own = selector.template.as_ref();
    if let Some(template) = own.filter(|t| t.text.starts_with('/') || t.text.starts_with("~/")) {
        return vec![finished(&[template], tokens)];
    }
    let guess = |text: String| Template { text, certain: false };
    let hole = |name: &str| guess(format!("${{{}}}", hole_text(name)));
    let usual = guess(usual.to_string());
    match (routes, own) {
        (ClassRoutes::Written(templates), _) | (ClassRoutes::Prefix(templates), Some(_)) => templates
            .iter()
            .map(|t| finished(&[&[t], own.as_slice()].concat(), tokens))
            .collect(),
        (ClassRoutes::Unknown(name) | ClassRoutes::Partial(name), Some(own)) => {
            vec![finished(&[&hole(name), own], tokens)]
        }
        // The base of an API has the whole route; that of pages has none or an area.
        (ClassRoutes::Unknown(name), None) if name.contains("Api") || tokens.is_api => {
            vec![finished(&[&hole(name)], tokens)]
        }
        (ClassRoutes::Partial(name), None) if tokens.is_api => vec![finished(&[&hole(name)], tokens)],
        (ClassRoutes::Unknown(name), None) => vec![finished(&[&hole(name), &usual], tokens)],
        (ClassRoutes::None, Some(own)) => vec![finished(&[own], tokens)],
        _ => vec![finished(&[&usual], tokens)],
    }
}

/// The parts as one path, with the words in brackets replaced.
fn finished(parts: &[&Template], tokens: &Tokens) -> (String, bool) {
    let mut certain = parts.iter().all(|p| p.certain);
    let mut path = String::new();
    for part in parts {
        path.push('/');
        certain &= replace_tokens(part.text.trim_start_matches('~'), tokens, &mut path);
    }
    let (route, plain) = plain_route(&path);
    (route, certain && plain)
}

/// Appends `template` with `[controller]`, `[action]` and `[area]` replaced.
/// False when one of them is not known or not certain.
fn replace_tokens(template: &str, tokens: &Tokens, out: &mut String) -> bool {
    let mut certain = true;
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('[') {
        out.push_str(before);
        if let Some(after) = after.strip_prefix('[') {
            // `[[` is a bracket, and what is inside may be a regular expression.
            out.push('[');
            rest = after;
            continue;
        }
        let Some((token, after)) = after.split_once(']') else {
            out.push('[');
            rest = after;
            continue;
        };
        let hole = || format!("${{{}}}", hole_text(token));
        let (value, known) = match token.to_ascii_lowercase().as_str() {
            "controller" => match tokens.controller {
                Some(name) => (name.to_string(), true),
                None => (hole(), false),
            },
            "action" => (tokens.action.text.clone(), tokens.action.certain),
            "area" => tokens
                .area
                .map_or_else(|| (hole(), false), |a| (a.text.clone(), a.certain)),
            _ => (hole(), false),
        };
        out.push_str(&value);
        certain &= known;
        rest = after;
    }
    out.push_str(&rest.replace("]]", "]"));
    certain
}
