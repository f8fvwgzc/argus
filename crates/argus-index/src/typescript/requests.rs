//! Requests whose address needs more than the call that sends them: one through a client
//! of another file (`api.get("/orders")`), one to an address of another file
//! (`fetch(ORDERS)`), and one that a function of the project sends (`send("/orders")`).
//!
//! The file says what it knows of each: the request as it is written, with the names that
//! are found elsewhere ([`argus_core::request`]). It also says what it has for others: its
//! clients ([`fact::HTTP_CLIENT`]), its addresses ([`fact::ADDRESS`]), and the functions
//! that send a request to an address they are given ([`fact::SENDS`]). The resolver joins
//! the two.

use super::addresses::{
    gives_an_address, is_called_an_address, is_function, is_query, name_of, results_of, speaks_of_requests, Addresses,
};
use super::http::{self, is_http_verb, Method, Said, Sent};
use super::places::Name;
use super::routers::method_of;
use super::strings::dotted;
use super::{arguments, children_of_kind, function_of, is_function_value, lines, object_prop, unwrap, Ctx, Scope};
use crate::facts::{fact_about, fact_site};
use argus_core::request::{self, Call, Expr, Given, Member, Part, Request, MOST_CHARS};
use argus_core::{fact, normalize_route, split_words};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Packages that send requests: what they give is no function of the project.
const LIBRARIES: &[&str] = &[
    "axios",
    "cross-fetch",
    "got",
    "http",
    "https",
    "ky",
    "ky-universal",
    "needle",
    "node-fetch",
    "node:http",
    "node:https",
    "ofetch",
    "redaxios",
    "superagent",
    "undici",
];

/// The names that they go by where nothing is imported.
const GLOBALS: &[&str] = &["$fetch", "axios", "got", "ky", "ofetch"];

/// The package whose client has its verbs in capitals: `createClient({ baseUrl }).GET("/orders")`.
const OF_SCHEMAS: &str = "openapi-fetch";

/// The package with which a test asks the program that it has: `request(app).get("/orders")`.
const OF_TESTS: &str = "supertest";

/// What the options of a client call the address that stands in front of the others.
const BASES: &[&str] = &["baseURL", "baseUrl", "prefixUrl", "prefix"];

/// The functions of a client that say by their name what they ask for.
const VERBS: &[&str] = &["get", "post", "put", "patch", "delete", "del"];

/// How the name of a function begins that gives a client: `useApi`, `createClient`.
const MAKERS: &[&str] = &["build", "create", "get", "init", "make", "new", "setup", "use"];

/// What is written in a file that has to do with requests, in any case: `orderUrl`,
/// `createClient`, `BASE_PATH`.
const WORDS: &[&str] = &[
    ".create", ".extend", "address", "api", "axios", "client", "endpoint", "fetch", "href", "http", "path", "request",
    "resource", "route", "uri", "url",
];

/// Most steps from a name to the client that it stands for.
const MOST_STEPS: usize = 16;

/// Most functions around a call that can be the one which is given the address.
const MOST_AROUND: usize = 8;

/// Most arguments of a call that are read, and most chars of one that is told as it is.
const MOST_ARGUMENTS: usize = 6;
const MOST_OF_ONE: usize = 200;

/// Most chars that other files are told about one name: an object can have a few hundred
/// addresses.
const MOST_TOLD: usize = 20_000;

/// What a file says about requests.
#[derive(Default)]
pub(super) struct Requests {
    /// By the id of the call.
    calls: HashMap<usize, Seen>,
    /// Calls whose request is told with another one, by node.
    told_with: HashSet<usize>,
    told: Vec<Told>,
}

/// What a call asks for.
#[derive(Clone, Default)]
struct Seen {
    /// The function that is given the address, by its node: the requests are those of its
    /// callers.
    handed: Option<(usize, Vec<Asked>)>,
    /// The same as requests of the function that the call is in.
    own: Vec<Asked>,
    /// The function of this file that it goes through.
    through: Option<usize>,
    /// The function that is written in the call and sends the request for it, by its node.
    fetcher: Option<usize>,
}

/// A request as far as the file says it.
#[derive(Clone, PartialEq)]
struct Asked {
    /// "" when nothing here says that it is one.
    method: String,
    request: Request,
    /// Whether the call writes its part of the address out.
    is_plain: bool,
}

impl Seen {
    /// The same with `base` in front of the address that a method is given.
    fn behind(mut self, base: &[Part]) -> Seen {
        let handed = self.handed.iter_mut().flat_map(|(_, asked)| asked);
        for asked in self.own.iter_mut().chain(handed) {
            let Request::Through(call) = &mut asked.request else {
                continue;
            };
            let is_only = call.given.len() == 1;
            let address = call.given.iter_mut().find_map(|arg| match arg {
                Expr::Text(parts) if is_only || request::is_address(parts) => Some(parts),
                _ => None,
            });
            if let Some(address) = address {
                *address = request::behind(base, std::mem::take(address));
            }
        }
        self
    }
}

impl Asked {
    /// The same request of a function that is given `address`.
    fn with(&self, address: &Expr) -> Asked {
        let given = std::slice::from_ref(address);
        let request = match &self.request {
            Request::To(address) => Request::To(address.with(given)),
            Request::Through(call) => Request::Through(Call {
                name: call.name.clone(),
                given: call.given.iter().map(|arg| arg.with(given)).collect(),
            }),
        };
        // `(url) => fetch(url)` has the method of what it is given, if that is an object.
        let method = Expr::parse(&self.method).filter(|_| !self.method.is_empty());
        Asked {
            method: method.map_or(String::new(), |method| verb_of(&method.with(given))),
            request,
            is_plain: false,
        }
    }
}

/// What other files are told about a name at the top, or about a function, by its node.
struct Told {
    about: Option<usize>,
    kind: &'static str,
    key: String,
    detail: String,
    target: String,
    is_plain: bool,
    line: (i64, i64),
}

/// A verb, what the function around a request is given for it, or `ANY`.
fn verb_of(method: &Expr) -> String {
    match (method.as_written(), method) {
        (Some(verb), _) if is_http_verb(verb) => verb.to_ascii_uppercase(),
        (None, Expr::Text(parts)) if matches!(parts.as_slice(), [Part::Given(_)]) => method.to_string(),
        _ => "ANY".to_string(),
    }
}

/// How much the name of what is called says of a request.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Says {
    Nothing,
    /// `client.list(...)`: it has to do with them.
    Something,
    /// `api("orders")`, `store.get("orders")`: a word can be a path there, when the resolver
    /// finds that `store` is a client.
    All,
}

impl Says {
    fn of(name: &str) -> Says {
        let speaks = speaks_of_requests(name);
        match name.rsplit_once('.') {
            // `new Orders().get("a")`
            Some((on, verb)) if http::is_route_verb(verb) && (speaks || !on.ends_with("()")) => Says::All,
            None if speaks => Says::All,
            _ if speaks => Says::Something,
            _ => Says::Nothing,
        }
    }
}

/// Something that sends requests.
#[derive(Clone, Default)]
struct Client {
    base: Option<Base>,
    /// What another file has under this name, if that is a client. This one is the same,
    /// or made of it.
    of: Option<String>,
}

/// The address that a client puts in front of the others.
#[derive(Clone)]
struct Base {
    address: Vec<Part>,
    /// Whether it is written out.
    is_plain: bool,
    /// What the function at a place makes of its arguments, when it makes the client: `${0}`
    /// in `createApi = (url) => axios.create({ baseURL: url })`.
    made: Option<(usize, Expr)>,
}

impl Base {
    fn of(address: Vec<Part>, is_plain: bool) -> Base {
        Base {
            address,
            is_plain,
            made: None,
        }
    }

    fn none() -> Base {
        Base::of(Vec::new(), true)
    }
}

impl Client {
    /// Whether it is one by what this file says.
    fn is_known(&self) -> bool {
        match &self.of {
            None => true,
            Some(name) => self.base.is_some() && speaks_of_requests(name),
        }
    }
}

/// Whether a file can have something about requests in it: a path, a URL, a client, or
/// something that is called so. `get(path) { return send(path); }` has nothing else.
fn can_have_one(src: &[u8]) -> bool {
    let is_path = |at: usize| src[at] == b'/' && at > 0 && matches!(src[at - 1], b'"' | b'\'' | b'`' | b'}');
    (0..src.len()).any(is_path) || WORDS.iter().any(|word| has_word(src, word))
}

/// Whether a text has a word somewhere, in any case.
fn has_word(src: &[u8], word: &str) -> bool {
    src.windows(word.len())
        .any(|text| text.eq_ignore_ascii_case(word.as_bytes()))
}

/// Reads the requests of a file, and what it has for those of others.
pub(super) fn read(root: Node, ctx: &Ctx) -> Requests {
    if !can_have_one(ctx.src) {
        return Requests::default();
    }
    let mut reader = Reader {
        ctx,
        values: Addresses::of(root, ctx),
        clients: HashMap::new(),
        given_by: HashMap::new(),
        bases: HashMap::new(),
        giving: HashSet::new(),
        sent_by: HashMap::new(),
        in_objects: HashMap::new(),
        has_fetch: has_word(ctx.src, "fetch"),
    };
    let calls = std::mem::take(&mut reader.values.places.calls);
    let mut seen = Vec::new();
    for call in calls {
        seen.extend(reader.seen(call).map(|found| (call.id(), found)));
    }
    seen.retain(|(call, _)| !reader.giving.contains(call));
    let told_with = by_fetchers(&mut seen);
    for (_, seen) in &seen {
        if let Some((function, asked)) = &seen.handed {
            let asked = asked.iter().map(|asked| (asked.clone(), seen.through));
            reader.sent_by.entry(*function).or_default().extend(asked);
        }
    }
    let told = reader.told();
    Requests {
        calls: without_others(seen).into_iter().collect(),
        told_with,
        told,
    }
}

/// `useSWR("/orders", (path) => api.get(path))`: the request is the one that the function
/// sends for the key. Returns the calls in such functions.
fn by_fetchers(seen: &mut [(usize, Seen)]) -> HashSet<usize> {
    let fetchers: HashSet<usize> = seen.iter().filter_map(|(_, s)| s.fetcher).collect();
    let mut inside = HashSet::new();
    let mut sent: HashMap<usize, Vec<Asked>> = HashMap::new();
    for (call, s) in seen.iter() {
        let handed = s.handed.iter().filter(|(function, _)| fetchers.contains(function));
        for (function, asked) in handed {
            inside.insert(*call);
            sent.entry(*function).or_default().extend(asked.iter().cloned());
        }
    }
    for (_, seen) in seen {
        let Some(sent) = seen.fetcher.and_then(|fetcher| sent.get(&fetcher)) else {
            continue;
        };
        let of_key = |asked: &Asked| match &asked.request {
            Request::To(key) => sent.iter().map(|asked| asked.with(key)).collect(),
            Request::Through(_) => vec![asked.clone()],
        };
        let of_all = |asked: &[Asked]| asked.iter().flat_map(of_key).collect();
        seen.own = of_all(&seen.own);
        let handed = seen.handed.take();
        seen.handed = handed.map(|(function, asked)| (function, of_all(&asked)));
    }
    inside
}

/// Leaves the calls out that go through a function of the file which sends nothing.
fn without_others(seen: Vec<(usize, Seen)>) -> Vec<(usize, Seen)> {
    let mut open = Vec::new();
    let mut handed_to: HashMap<usize, Vec<usize>> = HashMap::new();
    for (_, s) in &seen {
        let Some((function, _)) = &s.handed else { continue };
        match s.through {
            None => open.push(*function),
            Some(through) => handed_to.entry(through).or_default().push(*function),
        }
    }
    let mut senders = HashSet::new();
    while let Some(function) = open.pop() {
        if senders.insert(function) {
            open.extend(handed_to.remove(&function).unwrap_or_default());
        }
    }
    let sends = |s: &Seen| s.through.is_none_or(|function| senders.contains(&function));
    seen.into_iter().filter(|(_, s)| sends(s)).collect()
}

struct Reader<'c, 's, 't> {
    ctx: &'c Ctx<'s>,
    values: Addresses<'c, 's, 't>,
    /// What was found for a name, and for a function by its node. Both begin with nothing,
    /// which ends a circle.
    clients: HashMap<Name, Option<Client>>,
    given_by: HashMap<usize, Option<Client>>,
    /// What the constructor of a class, by its node, says of the one that it extends.
    bases: HashMap<usize, Vec<Part>>,
    /// The calls that only give the address of a request, by node: they send none.
    giving: HashSet<usize>,
    /// What each function sends for its callers, by its node, and through which one.
    sent_by: HashMap<usize, Vec<(Asked, Option<usize>)>>,
    /// The clients that functions give as an object, by the node of the function.
    in_objects: HashMap<usize, Option<Client>>,
    has_fetch: bool,
}

impl<'t> Reader<'_, '_, 't> {
    fn seen(&mut self, call: Node<'t>) -> Option<Seen> {
        let args = arguments(call);
        if args.is_empty() || self.client_of_test(call, &args).is_some() {
            return None;
        }
        let called = called_on(call);
        if called.is_some_and(|on| self.ctx.is_mock(on)) {
            return None;
        }
        let like_fetch = self.sent_like_fetch(call, &args);
        let is_like_fetch = like_fetch.is_some();
        let sent = http::sent(call, &args, self.ctx).or(like_fetch);
        let client = called.and_then(|on| self.client(on, MOST_STEPS).or_else(|| self.client_in_a_field(on)));
        if let Some(client) = client.filter(Client::is_known) {
            let sent = sent.or_else(|| self.sent_through(call, &args))?;
            let base = self.base_beside(&sent, &args).or(client.base);
            let base = base.unwrap_or_else(Base::none);
            return self.directly(call, &Sent { is_sure: true, ..sent }, &base);
        }
        if let Some(sent) = sent.as_ref().filter(|sent| sent.is_key) {
            return self.by_key(call, sent, args.get(1).copied());
        }
        let sure = sent.as_ref().filter(|sent| sent.is_sure);
        let callee = self
            .values
            .callee(call)
            .filter(|callee| !is_like_fetch && !is_called_an_address(&callee.name));
        let through = callee.and_then(|callee| {
            let seen = self.through(call, &callee.name, &args, sure)?;
            let through = callee.here.map(|function| function.id());
            let is_of_base = through.is_none() && called.is_some_and(|on| on.kind() == "this");
            let seen = match is_of_base {
                true => seen.behind(&self.base_of_super(call)),
                false => seen,
            };
            Some(Seen { through, ..seen })
        });
        through.or_else(|| {
            let sent = sent?;
            let base = self.base_beside(&sent, &args).unwrap_or_else(Base::none);
            self.directly(call, &sent, &base)
        })
    }

    /// The request of a function that is `fetch` by another name.
    fn sent_like_fetch(&self, call: Node<'t>, args: &[Node<'t>]) -> Option<Sent<'t>> {
        let is_one = |function: &Node<'t>| self.has_fetch && self.values.is_like_fetch(*function);
        function_of(call).filter(is_one)?;
        Some(Sent {
            address: http::key_in(*args.first()?),
            method: Method::Of(args.get(1).copied()),
            client: None,
            is_sure: true,
            is_key: false,
        })
    }

    /// The base in the options of a call: `api.get("/orders", { baseURL: "/api" })`. The body
    /// of a request can have such a name too, and says nothing.
    fn base_beside(&mut self, sent: &Sent<'t>, args: &[Node<'t>]) -> Option<Base> {
        let options = match &sent.method {
            Method::Of(options) => *options,
            Method::Is(verb) if matches!(verb.as_str(), "PATCH" | "POST" | "PUT") => args.get(2).copied(),
            Method::Is(_) => args.get(1).copied(),
        };
        let options = options.map(unwrap).filter(|options| options.kind() == "object")?;
        let base = object_prop(options, "baseURL", self.ctx.src)?;
        let (mut values, is_plain) = self.values.values(base, None);
        let base = values.pop().filter(|_| values.is_empty()).unwrap_or_else(Expr::unknown);
        Some(Base::of(base.into_parts(), is_plain))
    }

    /// The address that the class around a call hands to the one that it extends, whose
    /// methods put it in front of what they are given: `constructor() { super("/api"); }`.
    fn base_of_super(&mut self, call: Node<'t>) -> Vec<Part> {
        let place = self.values.places.around(call);
        let Some(constructor) = self.values.places.method("constructor", place) else {
            return Vec::new();
        };
        if let Some(known) = self.bases.get(&constructor.id()) {
            return known.clone();
        }
        let body = constructor.child_by_field_name("body");
        let steps = body.map_or(Vec::new(), |body| children_of_kind(body, "expression_statement"));
        let calls = steps.into_iter().filter_map(|step| step.named_child(0));
        let mut to_super = calls.filter(|call| function_of(*call).is_some_and(|f| f.kind() == "super"));
        let given = to_super.next().and_then(|call| arguments(call).first().copied());
        let base = given.map_or(Vec::new(), |given| {
            let given = self.values.one(given, None);
            let named = BASES.iter().find_map(|name| given.member(name));
            named.unwrap_or(given).into_parts()
        });
        let base = if request::is_address(&base) { base } else { Vec::new() };
        self.bases.insert(constructor.id(), base.clone());
        base
    }

    /// `useSWR("/orders", fetcher)`: what the fetcher makes of the key, when it is a
    /// function of the project, and otherwise the key itself.
    fn by_key(&mut self, call: Node<'t>, sent: &Sent<'t>, fetcher: Option<Node<'t>>) -> Option<Seen> {
        let mut seen = self.directly(call, sent, &Base::none())?;
        let Some(fetcher) = fetcher.map(unwrap) else {
            return Some(seen);
        };
        if is_function_value(fetcher) {
            seen.fetcher = Some(fetcher.id());
        } else if let Some(fetcher) = self.values.function_at(fetcher) {
            let handed = seen.handed.iter_mut().flat_map(|(_, asked)| asked);
            for asked in seen.own.iter_mut().chain(handed) {
                if let Request::To(address) = asked.request.clone() {
                    let (name, given) = (fetcher.name.clone(), vec![address]);
                    asked.request = Request::Through(Call { name, given });
                }
            }
        }
        Some(seen)
    }

    /// The request of a call on something that is seen to be a client.
    fn sent_through(&self, call: Node<'t>, args: &[Node<'t>]) -> Option<Sent<'t>> {
        let method = match method_of(call, self.ctx.src) {
            Some((_, verb)) if http::is_route_verb(&verb.to_ascii_lowercase()) => Method::Is(http::verb_method(verb)),
            Some((_, "request")) | None => Method::Of(args.get(1).copied()),
            Some(_) => return None,
        };
        Some(Sent {
            address: *args.first()?,
            method,
            client: None,
            is_sure: true,
            is_key: false,
        })
    }

    /// The functions around a call, the innermost first.
    fn around(&self, call: Node<'t>) -> Vec<usize> {
        let places = &self.values.places;
        let mut found = Vec::new();
        let mut at = places.around(call);
        while at != 0 && found.len() < MOST_AROUND {
            found.push(at);
            at = places.outside(at);
        }
        found
    }

    /// A request that the call sends itself.
    fn directly(&mut self, call: Node<'t>, sent: &Sent<'t>, base: &Base) -> Option<Seen> {
        // `cache.get(key)` is none.
        let is_url = |parts: &[Part]| matches!(parts.first(), Some(Part::Written(text)) if text.contains("://"));
        let is_one = |parts: &[Part]| sent.is_sure || is_url(parts);
        let handed = self.around(call).into_iter().find_map(|place| {
            let (addresses, is_plain) = self.addresses(sent.address, Some(place));
            let handed: Vec<Vec<Part>> = addresses
                .into_iter()
                .filter(|address| is_one(address) && self.is_handed_on(address, place, true))
                .collect();
            let method = (!handed.is_empty()).then(|| self.method(sent, Some(place)))?;
            let function = self.values.places.node_of(place).id();
            let asked = handed.into_iter().map(|address| Asked {
                method: method.clone(),
                request: self.to(request::behind(&base.address, address)),
                is_plain: is_plain && base.is_plain && !sent.is_key,
            });
            Some((function, asked.collect()))
        });
        let (addresses, is_plain) = self.addresses(sent.address, None);
        let mut own = Vec::new();
        for address in addresses {
            if is_one(&address) && self.is_whole(&address, !base.address.is_empty()) {
                own.push(Asked {
                    method: self.method(sent, None),
                    request: self.to(request::behind(&base.address, address)),
                    is_plain: is_plain && base.is_plain && !sent.is_key,
                });
            }
        }
        (handed.is_some() || !own.is_empty()).then_some(Seen {
            handed,
            own,
            ..Seen::default()
        })
    }

    /// All that the address of a request can be. An object has it as its `url`.
    fn addresses(&mut self, node: Node<'t>, inside: Option<usize>) -> (Vec<Vec<Part>>, bool) {
        self.values.giving.clear();
        let (values, is_plain) = self.values.values(node, inside);
        self.giving.extend(self.values.giving.drain(..));
        let address = |value: Expr| value.address().map(Expr::into_parts);
        (values.into_iter().filter_map(address).collect(), is_plain)
    }

    fn to(&self, address: Vec<Part>) -> Request {
        Request::To(self.values.without_names(Expr::Text(address)))
    }

    /// Whether another file has to say what a part of an address is.
    fn is_elsewhere(&self, part: &Part) -> bool {
        match part {
            Part::Name(name) => self.values.is_imported(name),
            Part::Result(_) => true,
            _ => false,
        }
    }

    /// Whether an address can be that of a request. Without a slash at its front it can be
    /// one behind a base.
    fn is_whole(&self, address: &[Part], has_base: bool) -> bool {
        let is_text = |text: &str| has_base && !text.is_empty() && !text.contains("://");
        match address {
            _ if request::is_address(address) => true,
            [Part::Written(text), ..] => is_text(text),
            [first, ..] if self.is_elsewhere(first) => true,
            [_, second, ..] => self.is_elsewhere(second),
            _ => false,
        }
    }

    /// Whether an address is one that the function at `place` is given: it ends with an
    /// argument, and is not a path with that as a part of it (`/orders/${id}`). `is_sure`
    /// tells that it is an address in any case.
    fn is_handed_on(&self, address: &[Part], place: usize, is_sure: bool) -> bool {
        let mut given = Vec::new();
        given_in(address, &mut given);
        given.dedup();
        if given.len() > 1 {
            // `fetch(urlOf(path, options.params))`
            given.retain(|given| !is_query(self.values.argument_name(place, given)));
        }
        let [only] = given.as_slice() else { return false };
        let alone = [Part::Given((*only).clone())];
        let is_last = match address.last() {
            Some(Part::Given(_)) => true,
            Some(Part::Result(call)) => call.given.iter().any(|arg| *arg == Expr::Text(alone.to_vec())),
            _ => false,
        };
        let name = self.values.argument_name(place, only);
        if !is_last || is_called_an_address(name) {
            return is_last;
        }
        if matches!(address.last(), Some(Part::Result(_))) {
            // `fetch(orderUrl(id))`
            return false;
        }
        // `fetch(input)`, and `fetch(BASE + input)` with nothing of a path in between.
        let is_front = |part: &Part| match part {
            Part::Written(text) => !request::path_of(&[Part::Written(text.clone())]).is_empty(),
            _ => false,
        };
        let is_part = split_words(name).iter().any(|word| {
            matches!(
                word.as_str(),
                "id" | "params" | "qs" | "query" | "search" | "slug" | "suffix"
            )
        });
        is_sure && !address.iter().any(is_front) && (address.len() == 1 || !is_part)
    }

    /// The method of a request, "" when only what is called can say that it is one.
    fn method_when(&mut self, sent: Option<&Sent<'t>>, inside: Option<usize>) -> String {
        sent.map_or(String::new(), |sent| self.method(sent, inside))
    }

    /// The method of a request: a verb, `ANY`, or what the function around it is given.
    fn method(&mut self, sent: &Sent<'t>, inside: Option<usize>) -> String {
        let options = match &sent.method {
            Method::Is(verb) => return verb.clone(),
            Method::Of(options) => options.filter(|options| !is_function_value(*options)),
        };
        // `axios.request(options)` has both in one.
        let of = match options {
            Some(options) => self.values.one(options, inside).member("method"),
            None => match self.values.one(sent.address, inside) {
                options @ Expr::Object(_) => options.member("method"),
                Expr::Text(parts) if matches!(parts.as_slice(), [Part::Given(_)]) => Expr::Text(parts).member("method"),
                Expr::Text(_) => None,
            },
        };
        let get = Expr::text("GET");
        verb_of(&of.map_or(get.clone(), |of| of.or(Some(get))))
    }

    /// A request that a function or a client of the project makes of what it is given.
    /// `sent` is what the call itself says of it, when that says that it is one.
    fn through(&mut self, call: Node<'t>, name: &str, args: &[Node<'t>], sent: Option<&Sent<'t>>) -> Option<Seen> {
        let says = Says::of(name);
        let called = |given: Vec<Expr>, is_plain: bool, method: &str| Asked {
            method: method.to_string(),
            request: Request::Through(Call {
                name: name.to_string(),
                given,
            }),
            is_plain,
        };
        let handed = self.around(call).into_iter().find_map(|place| {
            let (lists, is_plain) = self.given(args, Some(place), sent.is_some());
            let is_first = |given: &[Expr]| match given.first() {
                Some(Expr::Text(parts)) => sent.is_some() && self.is_handed_on(parts, place, true),
                _ => false,
            };
            let hands_on = |given: &Vec<Expr>| is_first(given) || self.hands_on(name, given, place);
            let handed: Vec<Vec<Expr>> = lists.into_iter().filter(hands_on).collect();
            let method = (!handed.is_empty()).then(|| self.method_when(sent, Some(place)))?;
            let asked = handed.into_iter().map(|given| called(given, is_plain, &method));
            Some((self.values.places.node_of(place).id(), asked.collect()))
        });
        let (lists, is_plain) = self.given(args, None, sent.is_some());
        let has_one = |given: &Vec<Expr>| match sent {
            None => given.iter().any(|arg| self.is_asked_for(arg, says)),
            Some(_) => given.first().is_some_and(|arg| self.is_sent_to(arg)),
        };
        let lists: Vec<Vec<Expr>> = lists.into_iter().filter(has_one).collect();
        let method = self.method_when(sent, None);
        let own: Vec<Asked> = lists
            .into_iter()
            .map(|given| called(given, is_plain, &method))
            .collect();
        (handed.is_some() || !own.is_empty()).then_some(Seen {
            handed,
            own,
            ..Seen::default()
        })
    }

    /// The arguments of a call, whose first one is the address when it `is_sent` in any case.
    /// When one of them can be several things, there is a list for each.
    fn given(&mut self, args: &[Node<'t>], inside: Option<usize>, is_sent: bool) -> (Vec<Vec<Expr>>, bool) {
        let mut lists = vec![Vec::new()];
        let mut is_plain = true;
        for (at, arg) in args.iter().take(MOST_ARGUMENTS).enumerate() {
            self.values.giving.clear();
            let (mut values, plain) = match is_function_value(*arg) {
                true => (vec![Expr::unknown()], true),
                false => self.values.values(*arg, inside),
            };
            // `send("/orders", undefined)`
            if values.is_empty() {
                values.push(Expr::text(""));
            }
            if lists.len() > 1 && values.len() > 1 {
                values = vec![Expr::unknown()];
            }
            let values = values.into_iter().map(|v| shortened(self.values.without_names(v)));
            let values: Vec<Expr> = values.collect();
            let is_address = |value: &Expr| match is_sent && at == 0 {
                true => self.is_sent_to(value),
                false => self.is_asked_for(value, Says::All),
            };
            if values.iter().any(is_address) {
                is_plain &= plain;
                self.giving.extend(self.values.giving.drain(..));
            }
            let with = |list: &Vec<Expr>, value: &Expr| [list.as_slice(), std::slice::from_ref(value)].concat();
            lists = lists
                .iter()
                .flat_map(|list| values.iter().map(|value| with(list, value)).collect::<Vec<_>>())
                .collect();
        }
        (lists, is_plain)
    }

    /// Whether a function hands on an address that it is given, alone or in an object, or
    /// all the options of a request (`api.list(options)`, `sendRequest(config, options)`).
    fn hands_on(&self, callee: &str, given: &[Expr], place: usize) -> bool {
        let is_alone = given.len() == 1;
        let is_sent = match is_alone {
            true => Says::of(callee) >= Says::Something,
            false => split_words(callee)
                .last()
                .is_some_and(|word| matches!(word.as_str(), "call" | "fetch" | "request" | "send")),
        };
        given.iter().any(|arg| match arg {
            Expr::Text(parts) => {
                let is_options = |given: &Given| {
                    let name = self.values.argument_name(place, given);
                    let is_one =
                        matches!(name, "args" | "config" | "options" | "opts") || (is_alone && name == "request");
                    given.member.is_empty() && is_one
                };
                let is_whole = matches!(parts.as_slice(), [Part::Given(given)] if is_sent && is_options(given));
                is_whole || self.is_handed_on(parts, place, false)
            }
            Expr::Object(members) => members.iter().any(|member| match member {
                Member::Is(name, Expr::Text(parts)) => {
                    is_called_an_address(name) && self.is_handed_on(parts, place, false)
                }
                _ => false,
            }),
        })
    }

    /// Whether the first argument of a call that sends a request in any case is its address:
    /// the same as in `directly`, for what it goes through can put another one in front.
    fn is_sent_to(&self, arg: &Expr) -> bool {
        let address = arg.address().map(Expr::into_parts);
        address.is_some_and(|address| self.is_whole(&address, false)) || self.is_asked_for(arg, Says::All)
    }

    /// Whether an argument looks like the address of a request to something that is called so.
    fn is_asked_for(&self, arg: &Expr, says: Says) -> bool {
        let parts = match arg {
            Expr::Text(parts) => parts,
            // The base of a client is asked for by nobody.
            Expr::Object(members) => {
                let is_address = |name: &str| split_words(name).len() == 1 && is_called_an_address(name);
                let is_elsewhere = |parts: &[Part]| matches!(parts, [only] if self.is_elsewhere(only));
                return members.iter().any(|member| match member {
                    Member::Is(name, value @ Expr::Text(parts)) => {
                        is_address(name) && (is_elsewhere(parts) || self.is_asked_for(value, Says::All))
                    }
                    _ => false,
                });
            }
        };
        match parts.as_slice() {
            [Part::Written(text), ..] => request::is_address(parts) || (says == Says::All && is_path(text)),
            [Part::Result(call), ..] => gives_an_address(&call.name),
            [Part::Name(name)] => {
                // `send(ORDERS)`
                self.values.is_imported(name) && (gives_an_address(name) || is_constant(name))
            }
            [Part::Name(name), ..] if gives_an_address(name) || is_front(name) => true,
            _ => says >= Says::Something && request::is_address(parts),
        }
    }

    /// What an expression is that a call is made on.
    fn client(&mut self, value: Node<'t>, left: usize) -> Option<Client> {
        let left = left.checked_sub(1)?;
        let value = unwrap(value);
        match value.kind() {
            "identifier" => self.client_named(value, left),
            "call_expression" => self.client_made(value, left),
            _ => None,
        }
    }

    fn client_named(&mut self, node: Node<'t>, left: usize) -> Option<Client> {
        let name = name_of(node, self.ctx.src)?;
        let at = self.values.places.at(&name, node);
        if self.is_library(&at) {
            let (base, of) = (self.set_base(&at), None);
            return Some(Client { base, of });
        }
        if !self.values.places.is_bound(&at) {
            return self.values.is_of_project(&name).then(|| of_other(name));
        }
        self.held_client(&at, left)
    }

    /// `this.http = axios.create({ baseURL: "/api" })`: by its name, as the call alone says it
    /// too (see `Ctx::http_clients`). And `constructor(private http = axios.create()) {}`.
    fn client_in_a_field(&mut self, on: Node<'t>) -> Option<Client> {
        let name = dotted(on, self.ctx.src)?;
        if let Some(known) = self.ctx.http_clients.get(&name) {
            let (base, is_plain) = known.as_ref()?;
            let base = Some(Base::of(request::parts_of(base), *is_plain));
            return Some(Client { base, of: None });
        }
        let default = self.values.default_at(&self.values.places.at(&name, on))?;
        self.client(default, MOST_STEPS)
    }

    fn held_client(&mut self, at: &Name, left: usize) -> Option<Client> {
        if let Some(known) = self.clients.get(at) {
            return known.clone();
        }
        self.clients.insert(at.clone(), None);
        let value = self.values.given_once(at).or_else(|| self.values.default_at(at));
        let mut found = value.and_then(|value| self.client(value, left));
        if let Some(client) = &mut found {
            client.base = self.set_base(at).or(client.base.take());
        }
        self.clients.insert(at.clone(), found.clone());
        found
    }

    /// `api.defaults.baseURL = "/api"`
    fn set_base(&mut self, client: &Name) -> Option<Base> {
        let at = (client.0, format!("{}.defaults.baseURL", client.1));
        if !self.values.places.holds(&at) {
            return None;
        }
        let base = self.values.held(&at).unwrap_or_else(Expr::unknown);
        Some(Base::of(base.into_parts(), false))
    }

    /// The client that a function gives.
    fn client_of(&mut self, function: Node<'t>, left: usize) -> Option<Client> {
        if let Some(known) = self.given_by.get(&function.id()) {
            return known.clone();
        }
        self.given_by.insert(function.id(), None);
        let given = results_of(function)
            .into_iter()
            .find_map(|value| self.client(value, left));
        self.given_by.insert(function.id(), given.clone());
        given
    }

    /// `createClient = (base) => ({ get: (path) => fetch(base + path), ... })`: a client whose
    /// base is what all of its functions with the name of a verb put in front.
    fn client_in_object(&mut self, maker: Node<'t>) -> Option<Client> {
        if let Some(known) = self.in_objects.get(&maker.id()) {
            return known.clone();
        }
        let found = self.functions_in_object(maker);
        self.in_objects.insert(maker.id(), found.clone());
        found
    }

    fn functions_in_object(&self, maker: Node<'t>) -> Option<Client> {
        let mut objects = results_of(maker)
            .into_iter()
            .map(unwrap)
            .filter(|value| value.kind() == "object");
        let object = objects.next()?;
        let mut bases = VERBS.iter().filter_map(|verb| {
            let value = self.values.inside_of(object, verb)?;
            let function = if is_function(value) {
                value
            } else {
                self.values.function_at(value)?.here?
            };
            Some(self.base_before(function.id()))
        });
        let (base, is_plain) = bases.next()??;
        let is_one = bases.all(|other| other.is_some_and(|(other, _)| other == base));
        is_one.then(|| Client {
            base: Some(Base::of(base, is_plain)),
            of: None,
        })
    }

    /// What a function puts in front of the path that it is given: `/api` for
    /// `(path) => fetch("/api" + path)`.
    fn base_before(&self, function: usize) -> Option<(Vec<Part>, bool)> {
        let (address, is_plain) = self.address_sent(function, MOST_STEPS)?;
        let mut front = address.into_parts();
        let is_path = matches!(front.pop(), Some(Part::Given(given)) if given.at == 0 && given.member.is_empty());
        let is_alone = front
            .iter()
            .all(|part| matches!(part, Part::Written(_) | Part::Name(_)));
        (is_path && is_alone).then_some((front, is_plain))
    }

    /// The address that a function sends a request to for its callers, when that is one.
    fn address_sent(&self, function: usize, left: usize) -> Option<(Expr, bool)> {
        let [(asked, through)] = self.sent_by.get(&function)?.as_slice() else {
            return None;
        };
        match (&asked.request, through) {
            (Request::To(address), _) => Some((address.clone(), asked.is_plain)),
            (Request::Through(call), Some(other)) => {
                let (address, is_plain) = self.address_sent(*other, left.checked_sub(1)?)?;
                Some((address.with(&call.given), is_plain && asked.is_plain))
            }
            _ => None,
        }
    }

    /// Whether a name is that of a package that sends requests.
    fn is_library(&self, at: &Name) -> bool {
        match self.ctx.import_sources.get(&at.1) {
            _ if self.values.places.is_bound(at) => false,
            Some((module, _)) => LIBRARIES.contains(&module.as_str()),
            None => GLOBALS.contains(&at.1.as_str()),
        }
    }

    /// `axios.create({ baseURL: "/api" })`, `api.extend({ prefixUrl: "/orders" })`,
    /// `createClient()`, `withCache(axios.create())`
    fn client_made(&mut self, call: Node<'t>, left: usize) -> Option<Client> {
        let args = arguments(call);
        if let Some((object, "create" | "extend")) = method_of(call, self.ctx.src) {
            let of = self.client(object, left)?;
            let base = self.base_in(args.first().copied());
            return Some(Client {
                base: base.or(of.base),
                ..of
            });
        }
        if let Some(client) = self.client_of_test(call, &args) {
            return Some(client);
        }
        let maker = function_of(call).filter(|maker| maker.kind() == "identifier")?;
        let name = name_of(maker, self.ctx.src)?;
        let at = self.values.places.at(&name, maker);
        if let Some(function) = self.values.places.definition(&at) {
            let client = self.client_of(function, left)?;
            return Some(self.with_given(client, function, &args, self.named_around(call)));
        }
        let source = self.ctx.import_sources.get(&name);
        if source.is_some_and(|(module, _)| module == OF_SCHEMAS) && !self.values.places.is_bound(&at) {
            let base = self.base_in(args.first().copied());
            return Some(Client { base, of: None });
        }
        // What is made around a client is one like it.
        let first = args.first().filter(|arg| unwrap(**arg).kind() == "call_expression");
        let around = first.and_then(|first| self.client(*first, left));
        if let Some(client) = around.filter(Client::is_known) {
            return Some(client);
        }
        let is_maker = split_words(&name)
            .first()
            .is_some_and(|word| MAKERS.contains(&word.as_str()));
        let is_elsewhere = !self.values.places.is_bound(&at) && self.values.is_of_project(&name);
        if !is_maker || !is_elsewhere {
            return None;
        }
        // `createApi("/orders")`
        let given: Vec<Expr> = args.iter().map(|arg| self.values.one(*arg, None)).collect();
        let is_base = |arg: &Expr| match arg {
            Expr::Text(parts) => request::is_address(parts),
            Expr::Object(_) => BASES.iter().any(|name| arg.member(name).is_some()),
        };
        let given = match given.iter().any(is_base) {
            true => given.into_iter().map(|arg| self.values.without_names(arg)).collect(),
            false => Vec::new(),
        };
        Some(of_other(Request::Through(Call { name, given }).to_string()))
    }

    /// The base in what a client is made with: `{ baseURL: "/api" }`.
    fn base_in(&mut self, options: Option<Node<'t>>) -> Option<Base> {
        let options = options?;
        let around = self.named_around(options);
        let mut base = |inside| {
            let (options, is_plain) = self.values.values(options, inside);
            let base = BASES.iter().find_map(|name| options.first()?.member(name))?;
            Some((base, is_plain))
        };
        let (address, is_plain) = base(None)?;
        let made = around.and_then(|around| Some((around, base(Some(around))?.0)));
        Some(Base {
            address: address.into_parts(),
            is_plain,
            made,
        })
    }

    /// The place of the function with a name that some code stands in.
    fn named_around(&self, node: Node) -> Option<usize> {
        let places = &self.values.places;
        Some(places.with_a_name(places.around(node))).filter(|place| *place != 0)
    }

    /// The client that a function of the file makes when it is given all this, by code in
    /// the function `around`: `createApi("/orders")`.
    fn with_given(&mut self, client: Client, maker: Node<'t>, args: &[Node<'t>], around: Option<usize>) -> Client {
        let place = self.values.places.around(maker);
        let made = client.base.as_ref().and_then(|base| base.made.as_ref());
        let Some((_, made)) = made.filter(|(at, _)| *at == place) else {
            return client;
        };
        let mut with = |inside| {
            let given: Vec<Expr> = args.iter().map(|arg| self.values.one(*arg, inside)).collect();
            made.with(&given)
        };
        let base = Base {
            address: with(None).into_parts(),
            is_plain: false,
            made: around.map(|around| (around, with(Some(around)))),
        };
        Client {
            base: Some(base),
            of: client.of,
        }
    }

    /// `request(app)`, `request.agent(app)`, `request("http://localhost:3000/api")`
    fn client_of_test(&mut self, call: Node<'t>, args: &[Node<'t>]) -> Option<Client> {
        let maker = match method_of(call, self.ctx.src) {
            Some((object, "agent")) => unwrap(object),
            Some(_) => return None,
            None => function_of(call)?,
        };
        let name = name_of(maker, self.ctx.src)?;
        let source = self.ctx.import_sources.get(&name);
        source.filter(|(module, _)| module == OF_TESTS)?;
        let places = &self.values.places;
        let asked = *args.first().filter(|_| !places.is_bound(&places.at(&name, maker)))?;
        let base = self.values.one(asked, None).into_parts();
        Some(Client {
            base: request::is_address(&base).then(|| Base::of(base, false)),
            of: None,
        })
    }

    /// What the file has for others.
    fn told(&mut self) -> Vec<Told> {
        let mut told = Vec::new();
        let places = &self.values.places;
        let is_open = |name: &&str| places.is_shared(name) || places.is_definition(&(0, name.to_string()));
        let names = places.names_of_file().into_iter().filter(is_open).map(str::to_string);
        for name in names.collect::<Vec<_>>() {
            told.extend(self.told_of((0, name)));
        }
        for function in self.values.places.functions() {
            for address in self.values.results(function) {
                told.push(Told {
                    about: Some(function.id()),
                    kind: fact::ADDRESS,
                    key: "()".to_string(),
                    detail: String::new(),
                    target: address.to_string(),
                    is_plain: false,
                    line: lines(function),
                });
            }
        }
        let most = |told: &Told| if told.about.is_none() { MOST_TOLD } else { MOST_CHARS };
        told.retain(|told| told.target.len() <= most(told) && told.detail.len() <= MOST_CHARS);
        told
    }

    /// A client or an address that others can import by this name.
    fn told_of(&mut self, at: Name) -> Option<Told> {
        // `exports.createClient = () => axios.create()`
        let value = self.values.given_once(&at).filter(|value| is_function(*value));
        let definition = self.values.places.definition(&at).or(value);
        let written = self.values.places.written(&at);
        let said = |kind, key, detail: String, target: String, is_plain| Told {
            about: None,
            kind,
            key,
            detail,
            target,
            is_plain,
            line: (1, 1),
        };
        let client = match definition.map(|definition| (definition, is_function(definition))) {
            Some((function, true)) => {
                let client = self.client_of(function, MOST_STEPS);
                client.or_else(|| self.client_in_object(function))
            }
            Some(_) => None,
            None => {
                let maker = self.values.given_once(&at).and_then(function_of);
                let maker = maker.and_then(|maker| self.values.function_at(maker)?.here);
                let client = self.held_client(&at, MOST_STEPS);
                client.or_else(|| self.client_in_object(maker?))
            }
        };
        let key = match definition {
            Some(_) => written
                .split(',')
                .map(|name| format!("{name}()"))
                .collect::<Vec<_>>()
                .join(","),
            None => written,
        };
        // `const orderSchema = baseSchema.extend({ id })` is made of something else.
        let has_base = |client: &Client| {
            client
                .base
                .as_ref()
                .is_some_and(|base| request::is_address(&base.address))
        };
        let is_likely =
            |client: &Client| client.of.as_ref().is_none_or(|of| speaks_of_requests(of)) || has_base(client);
        if let Some(client) = client.filter(is_likely) {
            let base = client.base.unwrap_or_else(Base::none);
            let place = definition.map(|function| self.values.places.around(function));
            let made = base.made.filter(|(at, _)| Some(*at) == place);
            let address = made.map_or(Expr::Text(base.address), |(_, made)| made);
            let address = self.values.without_names(address).to_string();
            let of = client.of.unwrap_or_default();
            return Some(said(fact::HTTP_CLIENT, key, address, of, base.is_plain));
        }
        if definition.is_some() {
            return None;
        }
        let address = self.values.held(&at)?;
        let address = self.values.without_names(self.worth_telling(address)?);
        Some(said(fact::ADDRESS, key, String::new(), address.to_string(), false))
    }

    /// An address, or those members of an object that are one.
    fn worth_telling(&self, value: Expr) -> Option<Expr> {
        match value {
            Expr::Text(parts) => {
                let is_one = match parts.as_slice() {
                    [Part::Written(_), ..] => request::is_address(&parts),
                    [Part::Name(name)] => self.values.is_imported(name) && gives_an_address(name),
                    [Part::Result(call), ..] => gives_an_address(&call.name),
                    _ => request::is_address(&parts),
                };
                is_one.then_some(Expr::Text(parts))
            }
            Expr::Object(members) => {
                let worth = |member| match member {
                    Member::Is(name, value) => Some(Member::Is(name, self.worth_telling(value)?)),
                    Member::AllOf(value @ Expr::Object(_)) => Some(Member::AllOf(self.worth_telling(value)?)),
                    Member::AllOf(value) => {
                        let is_one = matches!(&value, Expr::Text(parts) if parts.iter().any(|p| self.is_elsewhere(p)));
                        is_one.then_some(Member::AllOf(value))
                    }
                };
                let members: Vec<Member> = members.into_iter().filter_map(worth).collect();
                (!members.is_empty()).then_some(Expr::Object(members))
            }
        }
    }
}

fn of_other(name: String) -> Client {
    Client {
        base: None,
        of: Some(name),
    }
}

/// An argument with as much as can say which request it is: of the thirty members of a body
/// (`api.post("/orders", { name, street, city, ... })`) nobody needs one.
fn shortened(arg: Expr) -> Expr {
    let says_which = |member: &Member| match member {
        Member::Is(name, _) => name == "method" || is_called_an_address(name),
        Member::AllOf(_) => true,
    };
    let is_long = arg.to_string().len() > MOST_OF_ONE;
    match arg {
        Expr::Object(members) if is_long => {
            let left = members.into_iter().filter(says_which);
            // That there are others is still said.
            Expr::Object([Member::AllOf(Expr::unknown())].into_iter().chain(left).collect())
        }
        arg => arg,
    }
}

/// `api` in `api.get(...)` and in `api(...)`.
fn called_on(call: Node) -> Option<Node> {
    let function = function_of(call)?;
    match function.kind() {
        "member_expression" => function.child_by_field_name("object"),
        _ => Some(function),
    }
}

/// `"orders"`, `"orders/open"`
fn is_path(text: &str) -> bool {
    let is_first = |c: char| c.is_alphanumeric() || matches!(c, ':' | '_');
    text.starts_with(is_first)
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | ':'))
}

/// `ORDERS`, `ENDPOINTS.orders`
fn is_constant(name: &str) -> bool {
    let is_one = |part: &str| part.starts_with(char::is_uppercase) && !part.contains(char::is_lowercase);
    name.split('.').any(is_one)
}

/// Whether something is called like the front of an address.
fn is_front(name: &str) -> bool {
    let is_one = |word: &String| {
        matches!(
            word.as_str(),
            "base" | "domain" | "host" | "origin" | "prefix" | "server"
        )
    };
    split_words(name).iter().any(is_one)
}

/// The arguments that an address is made of, also through a function.
fn given_in<'p>(parts: &'p [Part], found: &mut Vec<&'p Given>) {
    for part in parts {
        match part {
            Part::Given(given) => found.push(given),
            Part::Result(call) => {
                for arg in &call.given {
                    if let Expr::Text(parts) = arg {
                        given_in(parts, found);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Writes down the requests of a call. `said` is what the call alone says of them.
pub(super) fn tell(call: Node, said: Vec<Said>, ctx: &mut Ctx, scope: &Scope) {
    if ctx.requests.told_with.contains(&call.id()) {
        return;
    }
    let seen = ctx.requests.calls.get(&call.id()).cloned().unwrap_or_default();
    let at = lines(call);
    if let Some((function, asked)) = seen.handed {
        if let Some(function) = ctx.defined.get(&function).cloned() {
            for asked in asked {
                let site = fact_site(ctx.path, &function, fact::SENDS, "", &asked.method, at, asked.is_plain);
                push(site, &asked.request.to_string(), ctx);
            }
            return;
        }
    }
    let is_one = said.len() == 1 && seen.own.len() == 1;
    let mut left: Vec<Option<Said>> = said.into_iter().map(Some).collect();
    for asked in seen.own {
        let target = asked.request.to_string();
        let same = |said: &Said| {
            let is_front = said.key.starts_with("${") == target.starts_with("${");
            is_front && normalize_route(&said.key) == normalize_route(&target) && said.method == asked.method
        };
        // What stands for a front that is not known is a guess, and what the call alone says
        // still counts: `const API = process.env.API_URL || "http://localhost:3000/api"`.
        let is_guess = is_one && !has_front(&asked.request);
        let is_settled = ctx.is_settled(&asked.request);
        // The call alone says the same.
        if is_settled && left.iter().flatten().any(same) {
            continue;
        }
        if is_settled && !is_guess {
            if is_one {
                left.clear();
            }
            ctx.fact(
                scope.owner_id,
                fact::API_CALL,
                &target,
                &asked.method,
                at,
                asked.is_plain,
            );
            continue;
        }
        let said = if is_one { left.pop().flatten() } else { None };
        let (key, method) = match said {
            Some(said) if said.method != "ANY" => (said.key, said.method),
            // `fetch(url, options)`, where the file says what the options are.
            Some(said) => (said.key, asked.method),
            None => (String::new(), asked.method),
        };
        let site = fact_site(
            ctx.path,
            scope.owner_id,
            fact::API_CALL,
            &key,
            &method,
            at,
            asked.is_plain,
        );
        push(site, &target, ctx);
    }
    for said in left.into_iter().flatten() {
        ctx.fact(
            scope.owner_id,
            fact::API_CALL,
            &said.key,
            &said.method,
            at,
            said.literal,
        );
    }
}

/// Whether an address begins with something that is written out.
fn has_front(request: &Request) -> bool {
    matches!(request, Request::To(Expr::Text(parts)) if matches!(parts.first(), Some(Part::Written(_))))
}

/// Writes a request down with the names in it. One that is too long for that is what the
/// call alone says, if it says something.
fn push(site: argus_core::FactSite, target: &str, ctx: &mut Ctx) {
    let is_long = target.len() > MOST_CHARS || site.detail.len() > MOST_CHARS;
    if !is_long || !site.key.is_empty() {
        let target = if is_long { "" } else { target };
        ctx.out.facts.push(fact_about(target, site));
    }
}

impl Ctx<'_> {
    /// Whether this file says all of a request.
    fn is_settled(&self, request: &Request) -> bool {
        let is_known = |part: &Part| match part {
            Part::Name(name) => !self.import_sources.contains_key(name.split('.').next().unwrap_or(name)),
            Part::Result(_) => false,
            _ => true,
        };
        matches!(request, Request::To(Expr::Text(parts)) if parts.iter().all(is_known))
    }
}

/// Says what the file has for the requests of others.
pub(super) fn tell_others(module: &str, ctx: &mut Ctx) {
    for told in std::mem::take(&mut ctx.requests.told) {
        let about = match told.about {
            None => Some(module.to_string()),
            Some(function) => ctx.defined.get(&function).cloned(),
        };
        let Some(about) = about else { continue };
        let site = fact_site(
            ctx.path,
            &about,
            told.kind,
            &told.key,
            &told.detail,
            told.line,
            told.is_plain,
        );
        ctx.out.facts.push(fact_about(&told.target, site));
    }
}
