//! A table, a queue, a service or an endpoint that was typed wrong: which ones are close to it.
//! Each is compared with the others of its kind only.

use crate::resources::said;
use crate::schema::{bare_graph_name, distance};
use anyhow::Result;
use argus_core::schema::{compared, last_part};
use argus_core::{kind, normalize_route, NodeLabel, NodeRec, REST};
use argus_store::GraphStore;

/// From here on a name is not a slip of the finger away: it only has a part in common.
const IN_PART: usize = 10;

/// How many letters of a name with so many of them a slip of the finger changes at most.
pub(crate) fn most_slips(letters: usize) -> usize {
    match letters {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// True for `GET /orders/{id}` and for `/orders`, and not for the path of a file.
pub(crate) fn is_route(text: &str) -> bool {
    let (method, route) = method_and_route(text);
    let has_file = route.rsplit('/').next().is_some_and(|last| last.contains('.'));
    let is_method = !method.is_empty() && method.chars().all(|c| c.is_ascii_uppercase());
    route.starts_with('/') && (is_method || method.is_empty() && !has_file)
}

/// `GET` and `/orders` of `GET /orders`.
fn method_and_route(text: &str) -> (&str, &str) {
    match text.trim().split_once(' ') {
        Some((method, route)) => (method, route.trim()),
        None => ("", text.trim()),
    }
}

/// The things of these kinds with a name that is close to `typed`, the closest first.
pub(crate) fn of_kinds(store: &dyn GraphStore, typed: &str, kinds: &[NodeLabel]) -> Result<Vec<NodeRec>> {
    Ok(all_close(store, typed, kinds)?.into_iter().map(|(_, n)| n).collect())
}

/// Those of them that are a slip of the finger away from `typed`.
pub(crate) fn by_a_slip(store: &dyn GraphStore, typed: &str, kinds: &[NodeLabel]) -> Result<Vec<NodeRec>> {
    let close = all_close(store, typed, kinds)?.into_iter();
    Ok(close.filter(|(apart, _)| *apart < IN_PART).map(|(_, n)| n).collect())
}

/// What is close to a target that says what it is: `table order`, `GET /order`. `None` for one
/// that does not say it.
pub fn close_to(store: &dyn GraphStore, target: &str) -> Result<Option<Vec<NodeRec>>> {
    match said(target) {
        Some((label, name)) => of_kinds(store, name, &[label]).map(Some),
        None if is_route(target) => of_kinds(store, target, &[NodeLabel::ApiEndpoint]).map(Some),
        None => Ok(None),
    }
}

/// How far each thing is from `typed`, without those that are not close.
fn all_close(store: &dyn GraphStore, typed: &str, kinds: &[NodeLabel]) -> Result<Vec<(usize, NodeRec)>> {
    let mut close = Vec::new();
    for label in kinds {
        let plain_typed = plain(typed, *label);
        for n in store.nodes_by_label(*label, 100_000)? {
            let apart = match label {
                _ if n.kind == kind::UNRESOLVED => None,
                NodeLabel::ApiEndpoint => routes_apart(typed, &n),
                _ => names_apart(&plain_typed, &plain(&n.name, *label)),
            };
            close.extend(apart.map(|apart| (apart, n)));
        }
    }
    close.sort_by(|(a, x), (b, y)| (a, &x.name, &x.id).cmp(&(b, &y.name, &y.id)));
    Ok(close)
}

/// A name as it is compared: without case, without the schema in front of a table and without
/// the colon of a node label.
fn plain(name: &str, label: NodeLabel) -> String {
    match bare_graph_name(name) {
        _ if label != NodeLabel::DbTable => name.to_lowercase(),
        Some(bare) => bare.to_lowercase(),
        None => last_part(&compared(name)).to_string(),
    }
}

fn names_apart(typed: &str, there: &str) -> Option<usize> {
    let (short, long) = match typed.len() < there.len() {
        true => (typed, there),
        false => (there, typed),
    };
    let is_part = short.chars().count() > 3 && long.contains(short);
    slip(typed, there).or_else(|| is_part.then(|| IN_PART + long.len() - short.len()))
}

/// The letters by which two words differ, when a slip of the finger can have changed them. One
/// for several (`log` for `logs`) is a slip too, though too many other short words are a
/// letter away.
fn slip(typed: &str, there: &str) -> Option<usize> {
    if is_plural(typed, there) || is_plural(there, typed) {
        return Some(1);
    }
    let letters = typed.chars().count();
    let most = most_slips(letters);
    let can_be = letters.abs_diff(there.chars().count()) <= most;
    can_be.then(|| distance(typed, there)).filter(|apart| *apart <= most)
}

/// True for `logs` of `log`, `branches` of `branch` and `entries` of `entry`.
fn is_plural(many: &str, one: &str) -> bool {
    let end = match one.strip_suffix('y') {
        Some(stem) => many.strip_prefix(stem),
        None => many.strip_prefix(one),
    };
    matches!(
        (end, one.ends_with('y')),
        (Some("s" | "es"), false) | (Some("ies" | "ys"), true)
    )
}

/// How far an endpoint is from what was typed: `/v1/shop/{id}/orders` is close to
/// `/v1/shops/{}/open/orders`. The parts are compared from the front and then from the end, and
/// each can have a slip. What is left between them is missing on the other side. The method can
/// be another one.
fn routes_apart(typed: &str, there: &NodeRec) -> Option<usize> {
    let (method, route) = method_and_route(typed);
    let route = normalize_route(route);
    let (typed, known) = (parts(&route), parts(&there.qualified_name));
    let front = in_common(typed.iter().zip(&known));
    let (typed_left, known_left) = (&typed[front.parts..], &known[front.parts..]);
    let end = in_common(typed_left.iter().rev().zip(known_left.iter().rev()));
    let typed_left = &typed_left[..typed_left.len() - end.parts];
    let known_left = &known_left[..known_left.len() - end.parts];

    let words = typed.iter().filter(|part| !is_open(part)).count();
    let same = front.words + end.words;
    // The last word says most: without it nearly all of the others have to be there.
    let last = typed.iter().rposition(|part| !is_open(part))?;
    let beside_it = match last {
        _ if last < front.parts => known.get(last),
        _ if last >= typed.len() - end.parts => known.get(known.len() + last - typed.len()),
        _ => None,
    };
    let has_last = beside_it.is_some_and(|part| !is_open(part));
    if same == 0 || !has_last && 2 * same <= words {
        return None;
    }
    let left = |parts: &[&str], word: usize| -> usize { parts.iter().map(|p| if is_open(p) { 1 } else { word }).sum() };
    let missing = left(typed_left, 4) + left(known_left, 2) + if has_last { 0 } else { IN_PART };
    let apart = front.letters + end.letters + missing;
    let same_method = method.is_empty() || there.kind == "ANY" || method.eq_ignore_ascii_case(&there.kind);
    Some(2 * apart + usize::from(!same_method))
}

/// What two routes have in common from one end of them.
#[derive(Default)]
struct InCommon {
    parts: usize,
    /// Those of the parts that are words on both sides.
    words: usize,
    /// The letters by which these differ. A word beside `{}` counts as some: it may be a value.
    letters: usize,
}

fn in_common<'a>(pairs: impl Iterator<Item = (&'a &'a str, &'a &'a str)>) -> InCommon {
    let mut found = InCommon::default();
    for (a, b) in pairs {
        match (is_open(a), is_open(b)) {
            (false, false) => {
                let Some(letters) = slip(a, b) else { break };
                found.letters += letters;
                found.words += 1;
            }
            (true, true) => {}
            _ => found.letters += 3,
        }
        found.parts += 1;
    }
    found
}

/// True when a request to `address` may reach `route`, as far as both are known: `{}` stands for
/// any value, and one of them can have more in front, since a base is not always written and a
/// router can be mounted elsewhere. At least one word has to stand in both at the same place.
pub(crate) fn may_reach(address: &str, route: &str) -> bool {
    let (address, route) = (parts(address), parts(route));
    match route.iter().position(|part| *part == REST) {
        None => ends_like(&address, &route),
        Some(rest) => (0..address.len()).any(|end| ends_like(&address[..end], &route[..rest])),
    }
}

fn ends_like(address: &[&str], route: &[&str]) -> bool {
    let pairs = || address.iter().rev().zip(route.iter().rev());
    pairs().all(|(a, b)| fits(a, b)) && pairs().any(|(a, b)| a == b && !a.starts_with('{'))
}

/// `{}` fits any value, and `{}:run` one that ends so.
fn fits(a: &str, b: &str) -> bool {
    let is_like = |open: &str, other: &str| {
        let end = open.strip_prefix('{').and_then(|rest| rest.split_once('}'));
        end.is_some_and(|(_, end)| other.ends_with(end))
    };
    a == b || is_like(a, b) || is_like(b, a)
}

fn parts(route: &str) -> Vec<&str> {
    route.split('/').filter(|part| !part.is_empty()).collect()
}

/// A part of a route that stands for any value, `{}`, or is one: `7`.
fn is_open(part: &str) -> bool {
    part.starts_with('{') || part.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(name: &str) -> NodeRec {
        let (method, route) = name.split_once(' ').unwrap();
        NodeRec::bare(name, NodeLabel::ApiEndpoint, name, route, method)
    }

    #[test]
    fn a_path_is_a_route_when_it_has_a_method_or_no_file() {
        for route in ["/orders", "GET /orders/{id}", "POST /export.csv", "/"] {
            assert!(is_route(route), "{route}");
        }
        for other in ["orders", "/home/dev/shop/cart.py", "fn /orders", "shop/cart", "", "GET"] {
            assert!(!is_route(other), "{other}");
        }
    }

    #[test]
    fn a_route_is_close_when_a_part_has_a_slip_or_is_missing() {
        let known = [
            "GET /v1/shops",
            "GET /v1/shops/{}",
            "POST /v1/shops",
            "GET /v1/shops/{}/open/orders",
            "GET /v2/orders",
            "GET /health",
            "GET /v1",
        ];
        let close = |typed: &str| -> Vec<&str> {
            let mut found: Vec<(usize, &str)> = known
                .iter()
                .filter_map(|name| Some((routes_apart(typed, &endpoint(name))?, *name)))
                .collect();
            found.sort();
            found.into_iter().map(|(_, name)| name).collect()
        };
        let of_shops = [
            "GET /v1/shops",
            "POST /v1/shops",
            "GET /v1/shops/{}",
            "GET /v1/shops/{}/open/orders",
        ];
        assert_eq!(close("GET /v1/shop"), of_shops);
        // Without the front, with one that the graph does not know, and with an older version.
        let of_orders = ["GET /v2/orders", "GET /v1/shops/{}/open/orders"];
        for typed in ["/orders", "GET /api/orders"] {
            assert_eq!(close(typed), of_orders, "{typed}");
        }
        assert_eq!(close("GET /v1/orders")[0], "GET /v1/shops/{}/open/orders");
        // A value stands beside the name of a parameter.
        assert_eq!(close("GET /v1/shops/7")[0], "GET /v1/shops/{}");
        assert_eq!(
            close("GET /v1/shops/north/open/order")[0],
            "GET /v1/shops/{}/open/orders"
        );
        // What has the last word comes before what has only the front.
        assert_eq!(
            close("GET /v1/shop/{id}/orders"),
            [
                "GET /v1/shops/{}/open/orders",
                "GET /v2/orders",
                "GET /v1/shops/{}",
                "GET /v1/shops",
                "POST /v1/shops"
            ]
        );
        assert!(close("/carts").is_empty() && close("/{}").is_empty());
    }

    #[test]
    fn a_request_may_reach_a_route_that_its_address_ends_like() {
        for (address, route) in [
            ("/banks", "/api/banks"),
            ("/v1/api/banks", "/api/banks"),
            ("/api/{}", "/api/banks"),
            ("/api/banks/{}/{}", "/api/banks/{}/stats"),
            ("/api/banks/7", "/banks/{}"),
            ("/models/{}", "/models/{}:run"),
            ("/models/small:run", "/models/{}:run"),
            ("/files/a/b", "/files/{...}"),
            ("/v1/files/{}", "/files/{...}"),
        ] {
            assert!(may_reach(address, route), "{address} {route}");
        }
        for (address, route) in [
            ("/v1/api/banks/{}", "/api/banks"),
            ("/v1/api/banks/{}/{}", "/api/banks"),
            ("/api/banks", "/api/banks/{}"),
            ("/shop/list", "/api/list"),
            ("/{}", "/banks"),
            ("/{}/{}", "/api/{}"),
            ("/models/small", "/models/{}:run"),
            ("/files", "/files/{...}"),
            ("/other/a/b", "/files/{...}"),
            ("/", "/"),
        ] {
            assert!(!may_reach(address, route), "{address} {route}");
        }
    }

    #[test]
    fn a_name_is_close_by_a_slip_or_by_a_part() {
        assert_eq!(names_apart("webhook", "webhooks"), Some(1));
        assert_eq!(names_apart("unit", "memory_units"), Some(IN_PART + 8));
        assert_eq!(names_apart("orders", "users"), None);
        for (one, many) in [
            ("log", "logs"),
            ("branch", "branches"),
            ("entry", "entries"),
            ("key", "keys"),
        ] {
            assert_eq!((names_apart(one, many), names_apart(many, one)), (Some(1), Some(1)));
        }
        // Three letters are a part of too many names, and too many are a letter away.
        assert_eq!(names_apart("log", "catalog"), None);
        assert_eq!(names_apart("log", "lot"), None);
        assert_eq!(plain("shop.Orders", NodeLabel::DbTable), "orders");
        assert_eq!(plain(":Person", NodeLabel::DbTable), "person");
        assert_eq!(plain("order.Created", NodeLabel::Queue), "order.created");
    }
}
