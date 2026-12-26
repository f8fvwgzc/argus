//! A request as a file writes it when a part of it stands in another one: the address of
//! `fetch(API_BASE + "/orders")`, the call of `send("/orders", { method: "POST" })` when
//! `send` is a function of the project. The reader writes it into a fact and the resolver
//! takes it apart again, so how it is written stands here, for both of them.
//!
//! | written | what it means |
//! | --- | --- |
//! | `/orders` | text |
//! | `${}` | something that the file does not say |
//! | `${API_BASE}`, `${ROUTES.orders}` | what the file, or one that it imports, has under this name |
//! | `${0}`, `${0.url}` | what a function is given first, and the `url` of that |
//! | `${1.method=GET}` | the `method` of what it is given second, `GET` when there is none |
//! | `${1.url=${0.url}}` | the `url` of the second one, or else that of the first |
//! | `${orderUrl(${},/items)}` | what a function gives back |
//! | `{url:/orders,method:POST}` | an object |
//! | `{...${1},method:POST}` | the same with all that the second argument has; `...${}` is not known |
//! | `api.get(/orders)` | a call that is the request itself |

use std::fmt::{self, Display, Formatter};

/// How deep a request can be nested. Nobody writes more, and a text that is not one of
/// ours ends here.
const MOST_DEPTH: usize = 12;

/// Most chars of an address, and most of what a function is given or gives back. Nobody
/// writes more: a longer text is a picture (`"/9j/4AAQ..."`), or one that is put into itself
/// again and again.
pub const MOST_CHARS: usize = 600;
const MOST_GIVEN: usize = 2_000;

/// Something that a request is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Text(Vec<Part>),
    Object(Vec<Member>),
}

/// A part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text that stands for itself, see [`can_be_written`].
    Written(String),
    Unknown,
    /// `API_BASE`, `ROUTES.orders`, `process.env.API_URL`
    Name(String),
    Given(Given),
    /// What a function gives back.
    Result(Call),
}

/// What the function around the request is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    /// Which argument it is, from 0.
    pub at: usize,
    /// `url` when it is a member of the argument, "" for the argument itself.
    pub member: String,
    /// What it is when nothing is given for it.
    pub or: Option<Box<Expr>>,
}

/// One member of an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member {
    Is(String, Expr),
    /// `...options`: all that another object has.
    AllOf(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// As written: `send`, `api.get`, `this.fetchApi`, `useApi().get`.
    pub name: String,
    pub given: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// One to this address.
    To(Expr),
    /// What a function or a client of the project makes of what it is given.
    Through(Call),
}

/// Whether a text can stand for itself: it has none of the signs that mean something here.
pub fn can_be_written(text: &str) -> bool {
    !text.contains(is_sign)
}

fn is_sign(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '$' | '{' | '}' | '(' | ')' | ',' | '"' | '\'' | '`')
}

fn is_of_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '#')
}

impl Expr {
    pub fn parse(written: &str) -> Option<Expr> {
        let mut reader = Reader { left: written };
        let found = reader.expr(MOST_DEPTH)?;
        reader.left.is_empty().then_some(found)
    }

    /// Something that nobody knows.
    pub fn unknown() -> Expr {
        Expr::Text(vec![Part::Unknown])
    }

    /// Text that stands for itself.
    pub fn text(written: &str) -> Expr {
        match written {
            "" => Expr::Text(Vec::new()),
            _ => Expr::Text(vec![Part::Written(written.to_string())]),
        }
    }

    /// The parts of a text; what is no text is not known in one.
    pub fn into_parts(self) -> Vec<Part> {
        match self {
            Expr::Text(parts) => parts,
            Expr::Object(_) => vec![Part::Unknown],
        }
    }

    /// The text when all of it is written out.
    pub fn as_written(&self) -> Option<&str> {
        match self {
            Expr::Text(parts) => match parts.as_slice() {
                [] => Some(""),
                [Part::Written(text)] => Some(text),
                _ => None,
            },
            Expr::Object(_) => None,
        }
    }

    /// The address in what a request is given: the text itself, or the `url` of an object.
    /// `{ url: "/orders", ...options }` has the one that is written there: that the options
    /// have another one is possible, and nobody does it.
    pub fn address(&self) -> Option<Expr> {
        let Expr::Object(members) = self else {
            return Some(self.clone());
        };
        let written = members.iter().rev().find_map(|member| match member {
            Member::Is(name, value) if name == "url" => Some(value.clone()),
            _ => None,
        });
        written.or_else(|| self.member("url"))
    }

    /// The member `name` of an object, `list.url` for one of a member. `None` when the
    /// object has none, as a text (`fetch("/orders")`), and an unknown one when nobody can
    /// say. Of `{ method: "POST", ...options }` the one that is written counts here too.
    pub fn member(&self, name: &str) -> Option<Expr> {
        let (first, rest) = name.split_once('.').unwrap_or((name, ""));
        let found = match self {
            Expr::Object(members) => members.iter().enumerate().rev().find_map(|(i, member)| match member {
                Member::Is(name, value) => (name == first).then(|| value.clone()),
                // What stands in front of `...options` counts when that has none.
                Member::AllOf(of) => of.member(first).map(|found| {
                    let before = Expr::Object(members[..i].to_vec()).member(first);
                    match before {
                        Some(before) if *of == Expr::unknown() => before,
                        before => found.or(before),
                    }
                }),
            })?,
            Expr::Text(parts) => match parts.as_slice() {
                [Part::Unknown | Part::Result(_)] => Expr::unknown(),
                [Part::Name(of)] => Expr::Text(vec![Part::Name(format!("{of}.{first}"))]),
                [Part::Given(given)] => {
                    let dot = if given.member.is_empty() { "" } else { "." };
                    let member = format!("{}{dot}{first}", given.member);
                    // `send(path, options = { method: "POST" })`: options without a method have none.
                    let or = given.or.as_ref().and_then(|or| or.member(first));
                    let (at, or) = (given.at, or.map(|_| Box::new(Expr::unknown())));
                    Expr::Text(vec![Part::Given(Given { at, member, or })])
                }
                _ => return None,
            },
        };
        match rest {
            "" => Some(found),
            _ => found.member(rest),
        }
    }

    /// What a function makes of what it is given: `/orders/${0}` and `7` are `/orders/7`.
    pub fn with(&self, given: &[Expr]) -> Expr {
        let all = |values: &[Expr]| values.iter().map(|value| value.with(given)).collect();
        let part = |part: &Part| match part {
            Part::Given(argument) => argument.of(given),
            Part::Result(call) => Expr::Text(vec![Part::Result(Call {
                name: call.name.clone(),
                given: all(&call.given),
            })]),
            part => Expr::Text(vec![part.clone()]),
        };
        let made = match self {
            Expr::Text(parts) => match parts.as_slice() {
                [only] => part(only),
                parts => joined(parts.iter().map(part)),
            },
            Expr::Object(members) => {
                let member = |member: &Member| match member {
                    Member::Is(name, value) => Member::Is(name.clone(), value.with(given)),
                    Member::AllOf(value) => Member::AllOf(value.with(given)),
                };
                Expr::Object(members.iter().map(member).collect())
            }
        };
        made.bounded()
    }

    /// The same, or something that is not known when it is longer than what people write.
    /// Without this a chain of functions like `(path) => other(path + path)` would fill the
    /// memory.
    pub fn bounded(self) -> Expr {
        match self.chars() > MOST_GIVEN {
            true => Expr::unknown(),
            false => self,
        }
    }

    /// About how many chars it has when it is written.
    fn chars(&self) -> usize {
        let of_member = |member: &Member| match member {
            Member::Is(name, value) => name.len() + value.chars() + 2,
            Member::AllOf(value) => value.chars() + 4,
        };
        match self {
            Expr::Text(parts) => parts.iter().map(Part::chars).sum(),
            Expr::Object(members) => members.iter().map(of_member).sum(),
        }
    }

    /// The same with what stands for an argument that is not given.
    pub fn or(self, default: Option<Expr>) -> Expr {
        match (self, default) {
            (Expr::Text(mut parts), Some(default)) => {
                if let [Part::Given(given)] = parts.as_mut_slice() {
                    given.or = Some(Box::new(match given.or.take() {
                        Some(or) => or.or(Some(default)),
                        None => default,
                    }));
                }
                Expr::Text(parts)
            }
            (other, _) => other,
        }
    }

    /// The argument that the whole text stands for.
    fn as_given(&self) -> Option<&Given> {
        match self {
            Expr::Text(parts) => match parts.as_slice() {
                [Part::Given(given)] => Some(given),
                _ => None,
            },
            Expr::Object(_) => None,
        }
    }
}

impl Part {
    fn chars(&self) -> usize {
        match self {
            Part::Written(text) => text.len(),
            Part::Unknown => 3,
            Part::Name(name) => name.len() + 3,
            Part::Given(given) => given.member.len() + given.or.as_ref().map_or(0, |or| or.chars()) + 5,
            Part::Result(call) => call.name.len() + call.given.iter().map(|arg| arg.chars() + 1).sum::<usize>() + 5,
        }
    }
}

impl Given {
    /// What the argument is in a call with all these.
    pub fn of(&self, all: &[Expr]) -> Expr {
        let argument = all.get(self.at);
        let found = argument.and_then(|argument| match self.member.as_str() {
            "" => Some(argument.clone()),
            member => argument.member(member),
        });
        let default = || self.or.as_ref().map(|or| or.with(all));
        match found {
            Some(found) if argument == Some(&Expr::unknown()) => self.beside(all).unwrap_or(found),
            // `send("/orders", undefined)`
            Some(found) if found.as_written() == Some("") => default().unwrap_or(found),
            Some(found) => found.or(default()),
            None => default().unwrap_or_else(Expr::unknown),
        }
    }

    /// What another argument has for it: of `{ ...config, ...options }` with options that
    /// nobody knows that is what the config says.
    fn beside(&self, all: &[Expr]) -> Option<Expr> {
        let mut other = self.or.as_ref()?.as_given()?.clone();
        other.or = other.or.filter(|or| or.as_given().is_some());
        Some(other.of(all)).filter(|found| *found != Expr::unknown())
    }
}

/// What texts are together, one behind the other.
pub fn joined(texts: impl IntoIterator<Item = Expr>) -> Expr {
    let mut whole = Vec::new();
    let parts = texts.into_iter().flat_map(Expr::into_parts);
    parts.for_each(|part| push(&mut whole, part));
    Expr::Text(whole).bounded()
}

/// What ends the path of an address. An `&` stands behind a question mark that a part
/// which is not known has.
pub const ENDS: [char; 3] = ['?', '#', '&'];

fn is_absolute(text: &str) -> bool {
    text.starts_with("http://") || text.starts_with("https://")
}

/// Puts a part behind the others of an address. Behind the end of the path nothing
/// counts, and a whole URL counts without what is in front of it: axios does so with
/// its base, and other code asks for it (`url.startsWith("http") ? url : BASE + url`).
/// `"/api/"` and `"/orders"` have one slash between them.
pub fn push(parts: &mut Vec<Part>, part: Part) {
    if matches!(parts.last(), Some(Part::Written(last)) if last.contains(ENDS)) {
        return;
    }
    match (parts.last_mut(), part) {
        (_, Part::Written(text)) if text.is_empty() => {}
        (_, Part::Written(text)) if is_absolute(&text) => *parts = vec![Part::Written(text)],
        (Some(Part::Written(last)), Part::Written(text)) => {
            let is_twice = last.ends_with('/') && text.starts_with('/');
            last.push_str(if is_twice { &text[1..] } else { &text });
        }
        (_, part) => parts.push(part),
    }
}

/// An address behind that of the client which asks for it. One without a slash is a path
/// there too: ky and axios ask for `/api/orders` when `orders` stands behind `/api`.
pub fn behind(base: &[Part], address: Vec<Part>) -> Vec<Part> {
    let mut whole = base.to_vec();
    let is_apart = |part: &Part| matches!(part, Part::Written(text) if text.starts_with('/') || is_absolute(text));
    if !whole.is_empty() && !address.first().is_some_and(is_apart) {
        push(&mut whole, Part::Written("/".to_string()));
    }
    address.into_iter().for_each(|part| push(&mut whole, part));
    whole
}

/// An address without what stands behind its path.
pub fn without_query(mut parts: Vec<Part>) -> Vec<Part> {
    if let Some(Part::Written(last)) = parts.last_mut() {
        last.truncate(last.find(ENDS).unwrap_or(last.len()));
        if last.is_empty() {
            parts.pop();
        }
    }
    parts
}

/// The path of an address, without the host or the hole in front of it.
pub fn path_of(parts: &[Part]) -> Vec<Part> {
    let mut parts = parts.iter().cloned();
    let mut path = Vec::new();
    match parts.next() {
        Some(Part::Written(text)) => match text.split_once("://") {
            None => path.push(Part::Written(text)),
            Some((_, host)) => {
                // `http://${HOST}:3000/api`
                let is_behind = |part: Part| match part {
                    Part::Written(text) => text.find('/').map(|at| text[at..].to_string()),
                    _ => None,
                };
                let first = is_behind(Part::Written(host.to_string())).or_else(|| parts.find_map(is_behind));
                path.extend(first.map(Part::Written));
            }
        },
        Some(Part::Given(given)) => path.push(Part::Given(given)),
        _ => {}
    }
    path.extend(parts);
    path
}

/// The parts of a text of the source, up to the end of the path. A parameter in it
/// (`"/orders/{id}"`) is a hole.
pub fn parts_of(written: &str) -> Vec<Part> {
    let end = written.find(ENDS).map_or(written.len(), |at| at + 1);
    let mut rest = &written[..end];
    let mut parts = Vec::new();
    while let Some((before, behind)) = rest.split_once('{') {
        let Some((_, behind)) = behind.split_once('}') else {
            break;
        };
        push(&mut parts, Part::Written(before.trim_end_matches('$').to_string()));
        parts.push(Part::Unknown);
        rest = behind;
    }
    push(&mut parts, Part::Written(rest.to_string()));
    let is_clean = |part: &Part| !matches!(part, Part::Written(text) if !can_be_written(text));
    match parts.iter().all(is_clean) {
        true => parts,
        false => vec![Part::Unknown],
    }
}

/// Whether a text is a whole address: a URL, a path, or a path behind something.
pub fn is_address(parts: &[Part]) -> bool {
    if parts.iter().map(Part::chars).sum::<usize>() > MOST_CHARS {
        return false;
    }
    match parts {
        [Part::Written(text), ..] => is_absolute(text) || (text.starts_with('/') && !text.starts_with("//")),
        [_, Part::Written(text), ..] => text.starts_with('/'),
        _ => false,
    }
}

/// What several texts are that one address can be, each of them once. Two that have the
/// same path are one, whose front is not known when they do not agree on it
/// (`isProduction ? "https://shop.example/api" : "http://localhost:3000/api"`). An argument
/// alone is the one with something in front (`isWhole(url) ? url : BASE + url`), and one
/// with a slash in front is the one without (`url.startsWith("/") ? url : "/" + url`).
pub fn distinct(texts: Vec<Vec<Part>>) -> Vec<Vec<Part>> {
    let mut texts = texts;
    let with_slash: Vec<Vec<Part>> = texts.iter().filter_map(|parts| without_slash(parts)).collect();
    texts.retain(|parts| !with_slash.contains(parts));
    let mut found: Vec<Vec<Part>> = Vec::new();
    for parts in texts {
        let path = path_of(&parts);
        let same = found.iter_mut().find(|known| {
            let is_same = path_of(known) == path && (!path.is_empty() || **known == parts);
            is_same || is_with_front(known, &parts) || is_with_front(&parts, known)
        });
        match same {
            None => found.push(parts),
            Some(known) if *known == parts || is_with_front(known, &parts) => {}
            Some(known) if is_with_front(&parts, known) => *known = parts,
            Some(known) => {
                let has_nothing = |parts: &[Part]| *parts == path[..];
                *known = match (has_nothing(known), has_nothing(&parts)) {
                    (true, _) => parts,
                    (_, true) => std::mem::take(known),
                    _ => std::iter::once(Part::Unknown).chain(path).collect(),
                };
            }
        }
    }
    found
}

/// `/api${0}` for `/api/${0}`, and nothing for any other text.
fn without_slash(parts: &[Part]) -> Option<Vec<Part>> {
    let [front @ .., Part::Written(text), Part::Given(given)] = parts else {
        return None;
    };
    let before = text.strip_suffix('/').filter(|before| !before.ends_with('/'))?;
    let before = (!before.is_empty()).then(|| Part::Written(before.to_string()));
    Some(
        front
            .iter()
            .cloned()
            .chain(before)
            .chain([Part::Given(given.clone())])
            .collect(),
    )
}

/// Whether `whole` is the argument `alone` behind something.
fn is_with_front(whole: &[Part], alone: &[Part]) -> bool {
    matches!(alone, [Part::Given(_)]) && whole.len() > 1 && whole.last() == alone.last()
}

impl Request {
    pub fn parse(written: &str) -> Option<Request> {
        let mut reader = Reader { left: written };
        // A name in front of a parenthesis, which no address has.
        let is_call = !written.starts_with("${") && !reader.name().is_empty() && reader.left.starts_with('(');
        if !is_call {
            return Expr::parse(written).map(Request::To);
        }
        let mut reader = Reader { left: written };
        let call = reader.call(MOST_DEPTH)?;
        reader.left.is_empty().then_some(Request::Through(call))
    }
}

struct Reader<'t> {
    left: &'t str,
}

impl<'t> Reader<'t> {
    fn take(&mut self, sign: &str) -> bool {
        let rest = self.left.strip_prefix(sign);
        self.left = rest.unwrap_or(self.left);
        rest.is_some()
    }

    /// All up to the first char that is none of it.
    fn while_it_is(&mut self, is_it: impl Fn(char) -> bool) -> &'t str {
        let end = self.left.find(|c| !is_it(c)).unwrap_or(self.left.len());
        let (taken, rest) = self.left.split_at(end);
        self.left = rest;
        taken
    }

    /// `api.get`, `useApi().get` for a member of what a function gives, and `useApi()` for
    /// that itself when it is called: `useApi()(/orders)`.
    fn name(&mut self) -> &'t str {
        let start = self.left;
        loop {
            self.while_it_is(is_of_name);
            match self.left.strip_prefix("()") {
                Some(rest) if rest.starts_with(['.', '(']) => self.left = rest,
                _ => break,
            }
        }
        &start[..start.len() - self.left.len()]
    }

    fn expr(&mut self, depth: usize) -> Option<Expr> {
        let depth = depth.checked_sub(1)?;
        if self.take("{") {
            return self.members(depth).map(Expr::Object);
        }
        let mut parts = Vec::new();
        loop {
            let written = self.while_it_is(|c| !is_sign(c));
            if !written.is_empty() {
                parts.push(Part::Written(written.to_string()));
            }
            if !self.take("${") {
                return Some(Expr::Text(parts));
            }
            parts.push(self.hole(depth)?);
        }
    }

    /// What stands between `${` and `}`.
    fn hole(&mut self, depth: usize) -> Option<Part> {
        let part = if self.left.starts_with(|c: char| c.is_ascii_digit()) {
            let at = self.while_it_is(|c| c.is_ascii_digit()).parse().ok()?;
            let member = self.while_it_is(is_of_name).trim_start_matches('.').to_string();
            let or = match self.take("=") {
                true => Some(Box::new(self.expr(depth)?)),
                false => None,
            };
            Part::Given(Given { at, member, or })
        } else {
            let before = self.left;
            let name = self.name();
            if self.left.starts_with('(') {
                self.left = before;
                Part::Result(self.call(depth)?)
            } else if name.is_empty() {
                Part::Unknown
            } else {
                Part::Name(name.to_string())
            }
        };
        self.take("}").then_some(part)
    }

    fn members(&mut self, depth: usize) -> Option<Vec<Member>> {
        let mut found = Vec::new();
        while !self.take("}") {
            if !found.is_empty() && !self.take(",") {
                return None;
            }
            if self.take("...") {
                found.push(Member::AllOf(self.expr(depth)?));
                continue;
            }
            let name = self.while_it_is(is_of_name);
            if name.is_empty() || !self.take(":") {
                return None;
            }
            found.push(Member::Is(name.to_string(), self.expr(depth)?));
        }
        Some(found)
    }

    fn call(&mut self, depth: usize) -> Option<Call> {
        let name = self.name().to_string();
        if name.is_empty() || !self.take("(") {
            return None;
        }
        let mut given = Vec::new();
        while !self.take(")") {
            if !given.is_empty() && !self.take(",") {
                return None;
            }
            given.push(self.expr(depth)?);
        }
        Some(Call { name, given })
    }
}

/// `items` with a comma between.
fn list<T: Display>(items: &[T], f: &mut Formatter) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(",")?;
        }
        item.fmt(f)?;
    }
    Ok(())
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Expr::Text(parts) => parts.iter().try_for_each(|part| part.fmt(f)),
            Expr::Object(members) => {
                f.write_str("{")?;
                list(members, f)?;
                f.write_str("}")
            }
        }
    }
}

impl Display for Part {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Part::Written(text) => f.write_str(text),
            Part::Unknown => f.write_str("${}"),
            Part::Name(name) => write!(f, "${{{name}}}"),
            Part::Given(given) => write!(f, "${{{given}}}"),
            Part::Result(call) => write!(f, "${{{call}}}"),
        }
    }
}

impl Display for Given {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        self.at.fmt(f)?;
        if !self.member.is_empty() {
            write!(f, ".{}", self.member)?;
        }
        match &self.or {
            Some(or) => write!(f, "={or}"),
            None => Ok(()),
        }
    }
}

impl Display for Member {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Member::Is(name, value) => write!(f, "{name}:{value}"),
            Member::AllOf(value) => write!(f, "...{value}"),
        }
    }
}

impl Display for Call {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{}(", self.name)?;
        list(&self.given, f)?;
        f.write_str(")")
    }
}

impl Display for Request {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Request::To(address) => address.fmt(f),
            Request::Through(call) => call.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str) -> Part {
        Part::Written(text.to_string())
    }

    fn given(at: usize, member: &str, or: Option<&str>) -> Part {
        Part::Given(Given {
            at,
            member: member.to_string(),
            or: or.map(|or| Box::new(Expr::text(or))),
        })
    }

    #[test]
    fn an_address_is_taken_apart_into_text_and_what_stands_for_text() {
        let orders = |rest: Vec<Part>| Some(Request::To(Expr::Text(rest)));
        assert_eq!(Request::parse("/orders"), orders(vec![written("/orders")]));
        assert_eq!(Request::parse(""), orders(Vec::new()));
        assert_eq!(
            Request::parse("${API_BASE}/orders/${}"),
            orders(vec![Part::Name("API_BASE".into()), written("/orders/"), Part::Unknown])
        );
        assert_eq!(
            Request::parse("http://localhost:3000/api${0}"),
            orders(vec![written("http://localhost:3000/api"), given(0, "", None)])
        );
        assert_eq!(
            Request::parse("${1.method=GET}"),
            orders(vec![given(1, "method", Some("GET"))])
        );
        assert_eq!(Request::parse("${0=}"), orders(vec![given(0, "", Some(""))]));
    }

    #[test]
    fn a_call_is_told_from_an_address() {
        let call = |name: &str, given: Vec<Expr>| Call {
            name: name.to_string(),
            given,
        };
        let options = Expr::Object(vec![
            Member::AllOf(Expr::Text(vec![given(1, "", None)])),
            Member::Is("method".into(), Expr::text("POST")),
        ]);
        assert_eq!(
            Request::parse("send(/orders,{...${1},method:POST})"),
            Some(Request::Through(call("send", vec![Expr::text("/orders"), options])))
        );
        assert_eq!(
            Request::parse("useApi().get(/orders)"),
            Some(Request::Through(call("useApi().get", vec![Expr::text("/orders")])))
        );
        assert_eq!(
            Request::parse("$api.get()"),
            Some(Request::Through(call("$api.get", Vec::new())))
        );
        // Here what the call gives is the address.
        let url = Part::Result(call("orderUrl", vec![Expr::unknown(), Expr::text("")]));
        assert_eq!(
            Request::parse("${orderUrl(${},)}"),
            Some(Request::To(Expr::Text(vec![url])))
        );
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        for text in [
            "",
            "/orders",
            "${}",
            "${API_BASE}/orders/${}/items",
            "${process.env.API_URL}/v1${0.path=/}",
            "${orderUrl(${id},/items)}",
            "${base(${env(API_URL)})}/orders",
            "{}",
            "{url:/orders,method:POST}",
            "{orders:/orders,of:{list:/of/list,one:/of/${}}}",
            "{...${1},...${},method:${0=GET}}",
            "api.get(/orders)",
            "this.#send(POST,${ROUTES.orders},{...${}})",
            "useApi().get(/orders)",
            "useRequest()({url:/orders})",
            "send(${1.url=${0.url}},{method:${1.method=${0.method=GET}},...${2={method:POST}}})",
        ] {
            let read = Request::parse(text).unwrap_or_else(|| panic!("{text} is not read"));
            assert_eq!(read.to_string(), text);
        }
    }

    fn parts(text: &str) -> Vec<Part> {
        match Expr::parse(text) {
            Some(Expr::Text(parts)) => parts,
            other => panic!("{text} is no text: {other:?}"),
        }
    }

    #[test]
    fn a_member_is_the_last_one_that_is_written() {
        let member = |object: &str, name: &str| {
            let object = Expr::parse(object).unwrap();
            object.member(name).map(|found| found.to_string())
        };
        assert_eq!(member("{method:POST,url:/orders}", "url").as_deref(), Some("/orders"));
        assert_eq!(member("{url:/orders}", "method"), None);
        assert_eq!(member("", "method"), None);
        assert_eq!(
            member("{orders:{list:/orders}}", "orders.list").as_deref(),
            Some("/orders")
        );
        assert_eq!(member("${1}", "method").as_deref(), Some("${1.method}"));
        assert_eq!(member("${1={}}", "method").as_deref(), Some("${1.method}"));
        assert_eq!(
            member("${1={method:POST}}", "method").as_deref(),
            Some("${1.method=${}}")
        );
        assert_eq!(member("${ROUTES}", "orders").as_deref(), Some("${ROUTES.orders}"));
        assert_eq!(member("${}", "method").as_deref(), Some("${}"));
        assert_eq!(member("${optionsOf(/a)}", "method").as_deref(), Some("${}"));
        assert_eq!(member("/orders", "method"), None);
        assert_eq!(member("${}/orders/${}", "method"), None);
        // What stands behind counts, and what stands in front when there is nothing behind.
        assert_eq!(member("{...${1},method:POST}", "method").as_deref(), Some("POST"));
        assert_eq!(
            member("{method:POST,...${1}}", "method").as_deref(),
            Some("${1.method=POST}")
        );
        assert_eq!(member("{method:POST,...{url:/a}}", "method").as_deref(), Some("POST"));
        assert_eq!(member("{method:POST,...${}}", "method").as_deref(), Some("POST"));
        // One that is there, whatever it is, counts more.
        assert_eq!(
            member("{method:POST,...{method:${}}}", "method").as_deref(),
            Some("${}")
        );
        assert_eq!(member("{url:/a,...${}}", "method").as_deref(), Some("${}"));
        assert_eq!(member("{...${0},...${1}}", "url").as_deref(), Some("${1.url=${0.url}}"));
        assert_eq!(
            member("{method:PUT,...${0},...${1}}", "method").as_deref(),
            Some("${1.method=${0.method=PUT}}")
        );
    }

    #[test]
    fn an_address_ends_with_its_path_and_begins_with_a_host() {
        let joined = |texts: &[&str]| {
            let mut whole = Vec::new();
            for part in texts.iter().flat_map(|text| parts(text)) {
                push(&mut whole, part);
            }
            Expr::Text(without_query(whole)).to_string()
        };
        assert_eq!(joined(&["/api", "/orders"]), "/api/orders");
        assert_eq!(joined(&["${BASE}", "/orders?page=", "${}"]), "${BASE}/orders");
        assert_eq!(joined(&["/orders", "?"]), "/orders");
        assert_eq!(joined(&["/api/", "/orders"]), "/api/orders");
        assert_eq!(
            joined(&["/api", "https://maps.example.com/a"]),
            "https://maps.example.com/a"
        );
        let path = |text: &str| Expr::Text(path_of(&parts(text))).to_string();
        assert_eq!(path("http://localhost:3000/api/${}"), "/api/${}");
        assert_eq!(path("http://${HOST}:3000/api"), "/api");
        assert_eq!(path("http://localhost:3000"), "");
        assert_eq!(path("${BASE}/orders"), "/orders");
        assert_eq!(path("/orders"), "/orders");
    }

    #[test]
    fn a_text_of_the_source_is_read_up_to_the_end_of_its_path() {
        let read = |written: &str| Expr::Text(without_query(parts_of(written))).to_string();
        assert_eq!(read("/orders"), "/orders");
        assert_eq!(read("/orders?page=1#top"), "/orders");
        assert_eq!(read("/orders/{id}/items"), "/orders/${}/items");
        assert_eq!(read("https://shop.example/api"), "https://shop.example/api");
        assert_eq!(read("two words"), "${}");
        assert_eq!(read("/orders/{"), "${}");
        assert_eq!(read(""), "");
    }

    #[test]
    fn a_client_puts_its_address_in_front() {
        let behind = |base: &str, address: &str| Expr::Text(behind(&parts(base), parts(address))).to_string();
        assert_eq!(behind("/api", "/orders"), "/api/orders");
        assert_eq!(behind("/api/", "/orders"), "/api/orders");
        assert_eq!(behind("/api", "orders/${}"), "/api/orders/${}");
        assert_eq!(behind("/api/", "${0}"), "/api/${0}");
        assert_eq!(behind("${API_URL}", "/orders"), "${API_URL}/orders");
        assert_eq!(
            behind("/api", "https://shop.example/orders"),
            "https://shop.example/orders"
        );
        // Without one it stays as it is.
        assert_eq!(behind("", "/orders"), "/orders");
        assert_eq!(behind("", "orders"), "orders");
    }

    #[test]
    fn an_object_has_its_address_as_the_url() {
        let of = |written: &str| Expr::parse(written).unwrap().address().map(|found| found.to_string());
        assert_eq!(of("/orders").as_deref(), Some("/orders"));
        assert_eq!(of("{url:/orders,...${0}}").as_deref(), Some("/orders"));
        assert_eq!(of("{method:GET,...${0}}").as_deref(), Some("${0.url}"));
        assert_eq!(of("{method:GET}"), None);
    }

    #[test]
    fn a_function_makes_an_address_of_what_it_is_given() {
        let with = |function: &str, given: &[&str]| {
            let given: Vec<Expr> = given.iter().map(|arg| Expr::parse(arg).unwrap()).collect();
            Expr::parse(function).unwrap().with(&given).to_string()
        };
        assert_eq!(with("/api${0}", &["/orders"]), "/api/orders");
        assert_eq!(with("/orders/${0}${1=}", &["${}"]), "/orders/${}");
        assert_eq!(with("/orders/${0}${1=}", &["7", "/items"]), "/orders/7/items");
        assert_eq!(with("${BASE}${0}", &["/orders?open=1"]), "${BASE}/orders?open=1");
        assert_eq!(
            with("${0}", &["https://shop.example/orders"]),
            "https://shop.example/orders"
        );
        assert_eq!(with("${1.method=GET}", &["/orders", "{method:POST}"]), "POST");
        assert_eq!(with("${1.method=GET}", &["/orders", "{body:${}}"]), "GET");
        assert_eq!(with("${1.method=GET}", &["/orders", ""]), "GET");
        assert_eq!(with("${1.method=GET}", &["/orders", "${}"]), "${}");
        // `{ ...config, ...options }`
        let method = "${1.method=${0.method=GET}}";
        assert_eq!(with(method, &["{method:PUT}", "{method:POST}"]), "POST");
        assert_eq!(with(method, &["{method:PUT}", "{url:/a}"]), "PUT");
        assert_eq!(with(method, &["{method:PUT}"]), "PUT");
        assert_eq!(with(method, &["{method:PUT}", "${}"]), "PUT");
        assert_eq!(with(method, &["{method:PUT}", "{method:${}}"]), "${}");
        assert_eq!(with(method, &["{url:/a}", "${}"]), "${}");
        assert_eq!(with(method, &["{url:/a}"]), "GET");
        assert_eq!(with(method, &["{url:/a}", "${2}"]), "${2.method=GET}");
        assert_eq!(with("${orderUrl(${0})}/items", &["${id}"]), "${orderUrl(${id})}/items");
        assert_eq!(
            with("{...${1},url:${0}}", &["/orders", "{method:PUT}"]),
            "{...{method:PUT},url:/orders}"
        );
    }

    #[test]
    fn a_text_that_nobody_writes_is_not_known() {
        let long = "/a".repeat(400);
        assert!(is_address(&parts(&long[..MOST_CHARS])));
        assert!(!is_address(&parts(&long)));
        // `(path) => other(path + path)`, thirty times.
        let twice = Expr::parse("${0}${0}").unwrap();
        let mut path = Expr::text("/a");
        for _ in 0..30 {
            path = twice.with(&[path]);
            assert!(path.chars() <= MOST_GIVEN);
        }
        let options = Expr::parse("{a:${0},b:{c:${0}},d:${of(${0})}}").unwrap();
        for _ in 0..30 {
            path = options.with(&[path]);
            assert!(path.chars() <= MOST_GIVEN);
        }
    }

    #[test]
    fn texts_that_mean_one_address_are_one() {
        let one = |texts: &[&str]| {
            let found = distinct(texts.iter().map(|text| parts(text)).collect());
            found
                .into_iter()
                .map(|parts| Expr::Text(parts).to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(one(&["/a", "/a"]), ["/a"]);
        assert_eq!(one(&["/a", "/b"]), ["/a", "/b"]);
        assert_eq!(one(&["https://shop.example/a", "http://localhost/a"]), ["${}/a"]);
        assert_eq!(one(&["/a", "${BASE}/a", "/a"]), ["${BASE}/a"]);
        assert_eq!(one(&["${0}", "/api${0}"]), ["/api${0}"]);
        assert_eq!(one(&["/api${0}", "${0}"]), ["/api${0}"]);
        assert_eq!(one(&["${0}", "/${0}"]), ["/${0}"]);
        assert_eq!(one(&["/api/${0}", "${0}", "/api${0}"]), ["/api/${0}"]);
        assert_eq!(one(&["${BASE}/${0}", "${BASE}${0}"]), ["${BASE}/${0}"]);
        assert_eq!(one(&["http://a", "http://b"]), ["http://a", "http://b"]);
    }

    #[test]
    fn what_is_no_request_is_not_read() {
        for text in [
            "${",
            "${API_BASE",
            "send(/orders",
            "send(/orders))",
            "send(/a b)",
            "{url}",
            "{url:/a,}",
            "${0.url=a b}",
            "/orders)",
        ] {
            assert_eq!(Request::parse(text), None, "{text}");
        }
        let deep = format!("{}{}", "${f(".repeat(40), ")}".repeat(40));
        assert_eq!(Request::parse(&deep), None);
        assert!(can_be_written("/orders/:id") && !can_be_written("/orders/{id}") && !can_be_written("a b"));
    }
}
