//! Requests whose address another file has a part in: `client.get("/orders")` when that file
//! has `client = httpx.Client(base_url="http://orders/api")`, `requests.get(f"{BASE}/orders")`
//! when it has `BASE = "http://orders/api"`. The file says by which names it asks, and which
//! clients and addresses it has for others ([`argus_core::request`]).

use super::scope::Bindings;
use super::strings::{dotted, text_of};
use super::{lines, text, Args, Ctx};
use crate::facts::{fact_about, fact_site, Piece};
use argus_core::request::{self, Call, Expr, Member, Part, Request};
use argus_core::{fact, normalize_route};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Most names that are looked for in one address.
const MOST_NAMES: usize = 50;

/// Packages that send requests: what they give is nothing of the project.
const LIBRARIES: &[&str] = &["aiohttp", "http", "httpx", "requests", "urllib", "urllib3"];

/// The classes whose `base_url` stands in front of every path, also of one that begins with
/// a slash.
const CLIENTS: &[&str] = &["AsyncClient", "Client"];

/// What a file knows of the addresses of requests.
#[derive(Default)]
pub(super) struct Requests {
    /// The names that it imports, without those of packages for requests.
    imported: HashSet<String>,
    /// The addresses that are given a name at its top, in their order.
    addresses: Vec<(String, Vec<Part>, i64)>,
    /// The clients there, each with the address that it puts in front of the others.
    clients: Vec<(String, Vec<Part>, i64)>,
    /// The same of all clients in the file; nothing for a name that has more than one.
    bases: HashMap<String, Vec<Part>>,
}

impl Requests {
    /// Learns the names that an import binds.
    pub(super) fn learn(&mut self, import: Node, src: &[u8]) {
        let module = import
            .child_by_field_name("module_name")
            .map_or("", |module| text(module, src));
        let mut c = import.walk();
        for name in import.children_by_field_name("name", &mut c) {
            let local = text(name.child_by_field_name("alias").unwrap_or(name), src);
            let from = if module.is_empty() { text(name, src) } else { module };
            if !LIBRARIES.contains(&from.split(['.', ' ']).next().unwrap_or(from)) {
                self.imported
                    .insert(local.split('.').next().unwrap_or(local).to_string());
            }
        }
    }
}

/// Reads the addresses and the clients of a file. `given` are the variables at its top that
/// are given one value, `clients` all variables that are given a client.
pub(super) fn read<'t>(given: &[(Node<'t>, Node<'t>)], clients: &[(Node<'t>, Node<'t>)], ctx: &mut Ctx) {
    let mut given: Vec<&(Node, Node)> = given.iter().collect();
    given.sort_by_key(|(name, _)| name.start_byte());
    for (name, value) in given {
        let (written, line) = (text(*name, ctx.src).to_string(), lines(*name).0);
        if clients.iter().any(|(_, client)| client.id() == value.id()) {
            let base = ctx.base_of(*value).unwrap_or_default();
            ctx.requests.clients.push((written, base, line));
        } else if let Some(address) = ctx.address(*value, None).filter(|address| request::is_address(address)) {
            ctx.requests.addresses.push((written, address, line));
        }
    }
    let mut several = HashSet::new();
    for (name, client) in clients {
        let Some(name) = dotted(*name, ctx.src) else { continue };
        let base = ctx.base_of(*client).unwrap_or_default();
        let known = ctx.requests.bases.insert(name.clone(), base.clone());
        if known.is_some_and(|known| known != base) {
            several.insert(name);
        }
    }
    ctx.requests.bases.retain(|name, _| !several.contains(name));
}

impl Ctx<'_> {
    /// The address that a client puts in front of the others. A host alone says nothing new,
    /// and one that the file does not say can be any.
    fn base_of(&self, client: Node) -> Option<Vec<Part>> {
        let class = client
            .child_by_field_name("function")
            .and_then(|class| dotted(class, self.src))?;
        if !CLIENTS.contains(&class.rsplit('.').next().unwrap_or(&class)) {
            return None;
        }
        let base = Args::of(client, self.src).get(usize::MAX, "base_url")?;
        let base = self.address(base, None).unwrap_or(vec![Part::Unknown]);
        let is_host = |base: &[Part]| {
            let has_path = |part: &Part| !matches!(part, Part::Written(text) if text == "/");
            matches!(base.first(), Some(Part::Written(_))) && !request::path_of(base).iter().any(has_path)
        };
        (!base.is_empty() && !is_host(&base)).then_some(base)
    }

    /// What an expression is as an address, with the names of other files in it.
    fn address(&self, node: Node, locals: Option<&Bindings>) -> Option<Vec<Part>> {
        let left = Cell::new(MOST_NAMES);
        match dotted(node, self.src) {
            Some(name) => self.named(&name, locals, &left),
            None => Some(self.parts(&text_of(node, self.src)?.pieces, locals, &left)),
        }
        .map(request::without_query)
    }

    fn parts(&self, pieces: &[Piece], locals: Option<&Bindings>, left: &Cell<usize>) -> Vec<Part> {
        let of = |piece: &Piece| match piece {
            Piece::Text(text) => request::parts_of(text),
            Piece::Hole(written) => self.named(written, locals, left).unwrap_or(vec![Part::Unknown]),
        };
        let mut parts = Vec::new();
        for part in pieces.iter().flat_map(of) {
            request::push(&mut parts, part);
        }
        parts
    }

    /// `BASE`, `settings.BASE`
    fn named(&self, written: &str, locals: Option<&Bindings>, left: &Cell<usize>) -> Option<Vec<Part>> {
        left.set(left.get().checked_sub(1)?);
        let first = written.split('.').next()?;
        let locals = locals.filter(|locals| locals.holds(first));
        if let Some(pieces) = self.const_pieces(written, locals) {
            return Some(self.parts(pieces, locals, left));
        }
        if locals.is_some() {
            return None;
        }
        let known = self.requests.addresses.iter().find(|(name, ..)| name == written);
        if let Some((_, address, _)) = known {
            return Some(address.clone());
        }
        let is_name = written.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
        let is_elsewhere = is_name && self.requests.imported.contains(first);
        is_elsewhere.then(|| vec![Part::Name(written.to_string())])
    }
}

/// The request of a call `object.verb(url)` when something of its address stands elsewhere:
/// in another file, or with the client. `said` is what the call alone says of the address,
/// and `method` is "" when nothing there says that it is a request.
pub(super) fn asked(
    (object, verb, method): (Node, &str, &str),
    url: Node,
    said: Option<&str>,
    ctx: &Ctx,
    locals: Option<&Bindings>,
) -> Option<Request> {
    let on = dotted(object, ctx.src)?;
    let address = ctx.address(url, locals)?;
    let is_first = matches!(address.first(), Some(Part::Written(text)) if text.starts_with('/'));
    let is_path = is_first && request::is_address(&address);
    let base = ctx.requests.bases.get(&on).filter(|base| is_path && !base.is_empty());
    if let Some(base) = base {
        return Some(Request::To(Expr::Text(request::behind(base, address))));
    }
    let first = on.split('.').next().unwrap_or(&on);
    let is_own = locals.is_some_and(|locals| locals.holds(first));
    if is_path && !is_own && ctx.requests.imported.contains(first) {
        // `client.get("/orders")`: the resolver knows whether `client` is one.
        let mut given = vec![Expr::Text(address)];
        if verb == "request" {
            given.push(Expr::Object(vec![Member::Is("method".to_string(), Expr::text(method))]));
        }
        let name = format!("{on}.{verb}");
        return Some(Request::Through(Call { name, given }));
    }
    let has_name = address.iter().any(|part| matches!(part, Part::Name(_)));
    let is_address = has_name || request::is_address(&address);
    let request = Request::To(Expr::Text(address));
    let is_said = said.is_some_and(|said| normalize_route(said) == normalize_route(&request.to_string()));
    (!method.is_empty() && is_address && (has_name || !is_said)).then_some(request)
}

/// Says what the file has for the requests of others.
pub(super) fn tell_others(module: &str, ctx: &mut Ctx) {
    let clients = std::mem::take(&mut ctx.requests.clients);
    let addresses = std::mem::take(&mut ctx.requests.addresses);
    for (name, base, line) in clients {
        let base = Expr::Text(base).to_string();
        let site = fact_site(ctx.path, module, fact::HTTP_CLIENT, &name, &base, (line, line), true);
        ctx.out.facts.push(site);
    }
    for (name, address, line) in addresses {
        let site = fact_site(ctx.path, module, fact::ADDRESS, &name, "", (line, line), false);
        ctx.out.facts.push(fact_about(&Expr::Text(address).to_string(), site));
    }
}
