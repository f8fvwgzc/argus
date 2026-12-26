//! What a request asks for when a part of it stands in another file or in a function: the
//! address in front of `api.get("/orders")`, the text of `ORDERS` in `fetch(ORDERS)`, the
//! request that `send("/orders")` sends. The reader writes it down with the names that it
//! does not know ([`argus_core::request`]), and here they are filled in.
//!
//! What cannot be filled in stays a hole. A function or a client is only what the source
//! says it is, never one that is merely called so.

use crate::calls::said;
use crate::clients::Told;
use crate::edges::Prov;
use crate::lookup::Found;
use crate::routes::ANY;
use crate::typed::Typed;
use argus_core::request::{self, Call, Expr, Member, Part, Request};
use argus_core::{fact, CallSite, FactSite, SymbolRec};
use std::cell::Cell;
use std::collections::HashMap;

/// Most functions and clients that one request goes through.
const MOST_STEPS: usize = 8;

/// Most names, functions and clients that are looked for to fill in one request.
const MOST_NAMES: usize = 100;

/// Most requests that one function sends for its callers. Which one of more is meant,
/// nobody can say.
const MOST_SENT: usize = 20;

/// A request with all that is known of it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Wanted {
    /// The HTTP method, `ANY` for one that is not known.
    pub method: String,
    pub address: String,
    /// How sure an edge for it can be.
    pub prov: Prov,
}

pub(crate) struct Requests<'r, 'a> {
    typed: &'r Typed<'r, 'a>,
    clients: Told<'a>,
    addresses: Told<'a>,
    /// By the function: what it gives, and the requests that it sends for its callers.
    results: HashMap<&'a str, Vec<&'a FactSite>>,
    sent: HashMap<&'a str, Vec<&'a FactSite>>,
}

/// Where something of a request is written, and what the function there is given.
#[derive(Clone, Copy)]
struct Place<'p, 'a> {
    user: &'a SymbolRec,
    file: &'p str,
    line: i64,
    given: &'p [Expr],
    /// How many functions and clients can still be gone through.
    left: usize,
}

/// What was found on the way of one request.
struct Way {
    prov: Cell<Prov>,
    names: Cell<usize>,
}

impl Way {
    fn over(&self, prov: Prov) {
        self.prov.set(self.prov.get().weaker(prov));
    }

    /// Whether one more name can be looked for.
    fn goes_on(&self) -> bool {
        let left = self.names.get();
        self.names.set(left.saturating_sub(1));
        left > 0
    }
}

/// An edge rests on a text that is written out, or on one that is put together.
fn prov_of(literal: bool) -> Prov {
    match literal {
        true => Prov::INFERRED_HIGH,
        false => Prov::INFERRED_BARE,
    }
}

impl<'r, 'a> Requests<'r, 'a> {
    /// `facts` are in a fixed order.
    pub fn new(typed: &'r Typed<'r, 'a>, facts: &[&'a FactSite]) -> Requests<'r, 'a> {
        let of_functions = |kind: &str| {
            let mut found: HashMap<&'a str, Vec<&'a FactSite>> = HashMap::new();
            let is_one = |f: &&&'a FactSite| f.kind == kind && matches!(f.key.as_str(), "" | "()");
            for f in facts.iter().filter(is_one) {
                found.entry(f.symbol_id.as_str()).or_default().push(f);
            }
            found
        };
        Requests {
            typed,
            clients: Told::new(facts, fact::HTTP_CLIENT),
            addresses: Told::new(facts, fact::ADDRESS),
            results: of_functions(fact::ADDRESS),
            sent: of_functions(fact::SENDS),
        }
    }

    /// The request of a fact, first with all that is known of it and then as the call alone
    /// says it. Nothing for a call that turns out to be none.
    pub fn asked(&self, owner: &'a SymbolRec, f: &'a FactSite) -> impl Iterator<Item = Wanted> {
        let alone = (!f.key.trim().is_empty()).then(|| Wanted {
            method: f.detail.clone(),
            address: f.key.clone(),
            prov: prov_of(f.literal),
        });
        let filled = Request::parse(&f.target).filter(|_| !f.target.is_empty());
        filled
            .and_then(|request| self.wanted(owner, f, &request))
            .into_iter()
            .chain(alone)
    }

    fn wanted(&self, owner: &'a SymbolRec, f: &'a FactSite, request: &Request) -> Option<Wanted> {
        let way = Way {
            prov: Cell::new(prov_of(f.literal)),
            names: Cell::new(MOST_NAMES),
        };
        let at = Place {
            user: owner,
            file: if f.file_path.is_empty() {
                &owner.file_path
            } else {
                &f.file_path
            },
            line: f.line,
            given: &[],
            left: MOST_STEPS,
        };
        let (method, address) = match request {
            Request::To(address) => (f.detail.clone(), self.filled(address, at, &way).into_parts()),
            Request::Through(call) => self
                .through(call, at, &way)
                .or_else(|| self.by_name(f, call, at, &way))?,
        };
        let address = request::without_query(address);
        way.over(prov_of(address.iter().all(|part| matches!(part, Part::Written(_)))));
        request::is_address(&address).then(|| Wanted {
            method,
            address: Expr::Text(address).to_string(),
            prov: way.prov.get(),
        })
    }

    /// The method and the address of the request that a client or a function makes of a
    /// call. Nothing when the source does not say that it does so, or when it can be more
    /// than one.
    fn through(&self, call: &Call, at: Place<'_, 'a>, way: &Way) -> Option<(String, Vec<Part>)> {
        let left = at.left.checked_sub(1).filter(|_| way.goes_on())?;
        let at = Place { left, ..at };
        if let Some(found) = self.by_client(call, at, way) {
            return Some(found);
        }
        let (function, prov) = self.function(&call.name, at)?;
        let sent = self.sent.get(function.id.as_str());
        let sent = sent.filter(|sent| sent.len() <= MOST_SENT)?;
        way.over(prov);
        let given = self.given(call, at, way);
        let mut found: Vec<(String, Vec<Part>)> = Vec::new();
        for f in sent {
            let inner = Place {
                user: function,
                file: &f.file_path,
                line: f.line,
                given: &given,
                left,
            };
            let one = match Request::parse(&f.target)? {
                Request::To(address) => {
                    let method = Expr::parse(&f.detail)?;
                    let method = method_of(self.filled(&method, inner, way));
                    // `send(new Request("/orders"))`
                    let address = self.filled(&address, inner, way).address();
                    (method, address.unwrap_or_else(Expr::unknown).into_parts())
                }
                // A call of something that turns out to send nothing says nothing.
                Request::Through(call) => {
                    let found = self.through(&call, inner, way);
                    match found.or_else(|| self.by_name(f, &call, inner, way)) {
                        Some(found) => found,
                        None => continue,
                    }
                }
            };
            way.over(prov_of(f.literal));
            found.push((one.0, request::without_query(one.1)));
        }
        found.retain(|(_, address)| request::is_address(address));
        let (methods, addresses): (Vec<String>, Vec<Vec<Part>>) = found.into_iter().unzip();
        let mut addresses = request::distinct(addresses);
        let address = addresses.pop().filter(|_| addresses.is_empty())?;
        let method = methods.first()?;
        let is_one = methods.iter().all(|other| other == method);
        Some((if is_one { method.clone() } else { ANY.to_string() }, address))
    }

    /// The request of a call whose name says that it sends one (`client.get("/orders")`), when
    /// no file says what it does with the address.
    fn by_name(&self, f: &FactSite, call: &Call, at: Place<'_, 'a>, way: &Way) -> Option<(String, Vec<Part>)> {
        let method = Expr::parse(&f.detail).filter(|_| !f.detail.is_empty())?;
        let address = self.filled(call.given.first()?, at, way).address()?;
        Some((method_of(self.filled(&method, at, way)), address.into_parts()))
    }

    /// `api.get("/orders")`, `api({ url: "/orders" })` of a client of another file.
    fn by_client(&self, call: &Call, at: Place<'_, 'a>, way: &Way) -> Option<(String, Vec<Part>)> {
        let (on, verb) = match call.name.rsplit_once('.') {
            Some((on, verb)) if is_verb(verb) || verb == "request" => (on, verb),
            // `clients.shop({ url: "/orders" })` with a module in front
            _ => (call.name.as_str(), ""),
        };
        let (base, prov) = self.base_of(at.file, on, &[], at.left)?;
        way.over(prov);
        let given = self.given(call, at, way);
        let first = given.first()?;
        let options = match first {
            Expr::Object(_) => Some(first),
            Expr::Text(_) => given.get(1),
        };
        let method = match verb {
            "" | "request" => {
                let method = options.and_then(|options| options.member("method"));
                method.map_or_else(|| "GET".to_string(), method_of)
            }
            "del" => "DELETE".to_string(),
            verb => verb.to_ascii_uppercase(),
        };
        Some((method, request::behind(&base, first.address()?.into_parts())))
    }

    /// The address that a client puts in front of the others. `given` is what the function
    /// is given that makes it.
    fn base_of(&self, file: &str, name: &str, given: &[Expr], left: usize) -> Option<(Vec<Part>, Prov)> {
        let left = left.checked_sub(1)?;
        let resolver = self.typed.resolver;
        let (told, prov) = self.clients.of(resolver.ix, resolver.imports, file, name)?;
        let way = Way {
            prov: Cell::new(prov),
            names: Cell::new(MOST_NAMES),
        };
        let at = Place {
            given,
            ..self.top(told, left)?
        };
        // What another one is made of has its address, unless it says one of its own.
        let of = match Request::parse(&told.target) {
            _ if told.target.is_empty() => None,
            // `createApi("/orders")`
            Some(Request::Through(call)) => {
                let given = self.given(&call, at, &way);
                Some(self.base_of(&told.file_path, &format!("{}()", call.name), &given, left)?)
            }
            _ => Some(self.base_of(&told.file_path, &told.target, &[], left)?),
        };
        if told.detail.is_empty() {
            let (base, of_way) = of.unwrap_or((Vec::new(), Prov::LITERAL));
            return Some((base, way.prov.get().weaker(of_way)));
        }
        way.over(prov_of(told.literal));
        let base = self.filled(&Expr::parse(&told.detail)?, at, &way).into_parts();
        Some((base, way.prov.get()))
    }

    /// What stands at the top of a file.
    fn top(&self, told: &'a FactSite, left: usize) -> Option<Place<'a, 'a>> {
        Some(Place {
            user: self.typed.resolver.ix.sym(&told.symbol_id)?,
            file: &told.file_path,
            line: told.line,
            given: &[],
            left,
        })
    }

    /// The function that the code at a place calls so.
    fn function(&self, written: &str, at: Place<'_, 'a>) -> Option<(&'a SymbolRec, Prov)> {
        let (receiver, name) = written.rsplit_once('.').unwrap_or(("", written));
        let call = CallSite {
            id: String::new(),
            caller_id: at.user.id.clone(),
            file_path: at.file.to_string(),
            name: name.to_string(),
            receiver: if receiver == "this" { "self" } else { receiver }.to_string(),
            line: at.line,
        };
        match said(self.typed, at.user, &call, at.file)? {
            (_, Some((function, prov))) => Some((function, prov)),
            (Found::Symbol(function, prov), None) => Some((function, prov)),
            _ => None,
        }
    }

    /// What a call gives to what it runs.
    fn given(&self, call: &Call, at: Place<'_, 'a>, way: &Way) -> Vec<Expr> {
        let all = call.given.iter().map(|arg| self.filled(arg, at, way).bounded());
        all.collect()
    }

    /// The same with what stands for the names and the arguments in it.
    fn filled(&self, value: &Expr, at: Place<'_, 'a>, way: &Way) -> Expr {
        match value {
            Expr::Object(members) => {
                let member = |member: &Member| match member {
                    Member::Is(name, value) => Member::Is(name.clone(), self.filled(value, at, way)),
                    Member::AllOf(value) => Member::AllOf(self.filled(value, at, way)),
                };
                Expr::Object(members.iter().map(member).collect())
            }
            Expr::Text(parts) => match parts.as_slice() {
                [only] => self.part(only, at, way),
                parts => request::joined(parts.iter().map(|part| self.part(part, at, way))),
            },
        }
    }

    fn part(&self, part: &Part, at: Place<'_, 'a>, way: &Way) -> Expr {
        let same = || Expr::Text(vec![part.clone()]);
        match part {
            Part::Written(_) | Part::Unknown => same(),
            Part::Given(given) => given.of(at.given),
            Part::Name(name) => self.constant(name, at, way).unwrap_or_else(same),
            Part::Result(call) => self.result(call, at, way).unwrap_or_else(Expr::unknown),
        }
    }

    /// `ORDERS`, `ROUTES.orders.list`, `urls.ORDERS` of another file.
    fn constant(&self, name: &str, at: Place<'_, 'a>, way: &Way) -> Option<Expr> {
        let left = at.left.checked_sub(1).filter(|_| way.goes_on())?;
        let resolver = self.typed.resolver;
        let mut ends = name.match_indices('.').map(|(at, _)| at).chain([name.len()]);
        // The first name is an import, or a module that has the second one.
        let (told, prov, end) = ends.by_ref().take(2).find_map(|end| {
            let (told, prov) = self
                .addresses
                .of(resolver.ix, resolver.imports, at.file, &name[..end])?;
            Some((told, prov, end))
        })?;
        let there = self.top(told, left)?;
        let value = Expr::parse(&told.target)?;
        let value = match name[end..].strip_prefix('.') {
            // Only the one that is asked for is filled in: there can be hundreds.
            Some(member) => self.with_others(value, there, way).member(member)?,
            None => value,
        };
        way.over(prov.weaker(prov_of(false)));
        Some(self.filled(&value, there, way))
    }

    /// An object with what it has of others: `{ ...BASE_ROUTES, orders: "/orders" }`.
    fn with_others(&self, value: Expr, at: Place<'_, 'a>, way: &Way) -> Expr {
        let member = |member| match member {
            Member::AllOf(of) => Member::AllOf(self.filled(&of, at, way)),
            member => member,
        };
        match value {
            Expr::Object(members) => Expr::Object(members.into_iter().map(member).collect()),
            text => text,
        }
    }

    /// What a function gives for what it is given, when that is one thing.
    fn result(&self, call: &Call, at: Place<'_, 'a>, way: &Way) -> Option<Expr> {
        let left = at.left.checked_sub(1).filter(|_| way.goes_on())?;
        let (function, prov) = self.function(&call.name, at)?;
        let results = self.results.get(function.id.as_str())?;
        let given = self.given(call, at, way);
        let mut found = Vec::new();
        for f in results {
            let inner = Place {
                user: function,
                file: &f.file_path,
                line: f.line,
                given: &given,
                left,
            };
            let text = self.filled(&Expr::parse(&f.target)?, inner, way).into_parts();
            found.push(request::without_query(text));
        }
        let mut found = request::distinct(found);
        // `if (!path) return "/"` is there for nobody who asks for something.
        if found.len() > 1 {
            found.retain(|text| *text != [Part::Written("/".to_string())]);
        }
        // What can be nothing or something is not known: `${basePath}/orders`.
        let is_maybe = found.len() == 2 && found.contains(&Vec::new());
        let only = match is_maybe {
            true => vec![Part::Unknown],
            false => found.pop().filter(|_| found.is_empty())?,
        };
        way.over(prov.weaker(prov_of(false)));
        Some(Expr::Text(only))
    }
}

/// `get`, and `GET` as the clients of some packages have it.
fn is_verb(name: &str) -> bool {
    let verbs = ["get", "post", "put", "patch", "delete", "del", "head", "options"];
    verbs.iter().any(|verb| verb.eq_ignore_ascii_case(name))
}

/// The HTTP method that a text says.
fn method_of(value: Expr) -> String {
    let verbs = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
    let written = value.as_written().map(str::to_ascii_uppercase);
    written
        .filter(|verb| verbs.contains(&verb.as_str()))
        .unwrap_or_else(|| ANY.to_string())
}
