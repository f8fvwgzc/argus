//! Matching an HTTP client call against the routes the repository exposes.
//!
//! Both sides are compared in the canonical form of `argus_core::normalize_route`,
//! where every parameter and every template hole is the segment `{}`, and the rest
//! of a path the segment `{...}`.

use argus_core::REST;
use std::cmp::Ordering;

/// Stands for "any method" on either side: a route registered for all methods, or
/// a call whose method the indexer could not read.
pub(crate) const ANY: &str = "ANY";

const PARAM: &str = "{}";

/// What stands in front of the path of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Front<'k> {
    /// `/orders` goes to the program that sent the page.
    Nothing,
    /// `${API_URL}/orders`, with what is in the hole.
    Hole(&'k str),
    /// `http://localhost:3000/orders`, `http://orders-api/orders`: this machine, or a
    /// service by its name.
    Near,
    /// `https://maps.example.com/orders`: a name of the internet.
    Public,
    /// `https://${HOST}/orders`, `orders`
    Unknown,
}

impl<'k> Front<'k> {
    pub fn of(key: &'k str) -> Front<'k> {
        let key = key.trim();
        if let Some((_, rest)) = key.split_once("://") {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            return Front::of_host(&rest[..end]);
        }
        let hole = key.strip_prefix("${").or_else(|| key.strip_prefix('{'));
        match hole.and_then(|rest| rest.split_once('}')) {
            Some((hole, _)) => Front::Hole(hole.trim()),
            None if key.starts_with('/') => Front::Nothing,
            None => Front::Unknown,
        }
    }

    fn of_host(written: &str) -> Front<'k> {
        let is_hole = |part: &str| part.contains(['{', '}', '%', '<', '>']);
        let host = written.rsplit('@').next().unwrap_or(written);
        let host = match host.rsplit_once(':') {
            Some((host, port)) if is_hole(port) || port.chars().all(|c| c.is_ascii_digit()) => host,
            _ => host,
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        // `127.0.0.1` and `[::1]` are no names.
        let is_number = host.chars().all(|c| c.is_ascii_digit() || c == '.') || host.starts_with('[');
        // The end says it, also of `${shop}.example.com`.
        match host.rsplit_once('.') {
            Some((_, end)) if is_hole(end) => Front::Unknown,
            Some((_, end)) if !is_number && !NEAR.contains(&end) => Front::Public,
            None if is_hole(&host) => Front::Unknown,
            _ => Front::Near,
        }
    }
}

/// What the names of hosts end with that the internet does not know.
const NEAR: [&str; 7] = ["localhost", "local", "internal", "test", "lan", "svc", "localdomain"];

/// Upper-cased HTTP method; `ANY` when the indexer left it empty.
pub(crate) fn http_method(detail: &str) -> String {
    let m = detail.trim().to_uppercase();
    if m.is_empty() {
        ANY.to_string()
    } else {
        m
    }
}

/// The prefixes of nested routers, the outermost first, as one.
pub(crate) fn join_prefixes<'p>(prefixes: impl Iterator<Item = &'p str>) -> String {
    let mut whole = String::new();
    for prefix in prefixes {
        let part = prefix.trim().trim_matches('/');
        if !part.is_empty() {
            whole.push('/');
            whole.push_str(part);
        }
    }
    whole
}

/// The whole route of one that is registered under a prefix.
pub(crate) fn join_route(prefix: &str, route: &str) -> String {
    if prefix.is_empty() {
        return route.to_string();
    }
    format!("{prefix}/{}", route.trim().trim_start_matches('/'))
}

/// True when a part of a route is put in at run time (`/${version}/orders`). A
/// parameter (`/{id}`) is written out and is no hole.
pub(crate) fn has_hole(route: &str) -> bool {
    ["${", "{}", "%s", "%d"].iter().any(|hole| route.contains(hole))
}

pub(crate) fn methods_agree(a: &str, b: &str) -> bool {
    a == b || a == ANY || b == ANY
}

/// Segment-by-segment match of two normalized routes. A parameter in the
/// declaration matches any one segment of the call, and a hole in the call
/// matches any one declared segment. The segment counts must be equal, but for
/// the declared rest of a path: it matches one segment or more.
///
/// A URL path is matched as a name, so at least one segment must be the same
/// written text on both sides. A call that names nothing (`https://host`,
/// `${url}`, `${BASE}/${path}`) would otherwise fit the root route or any route
/// of the same length, whatever service it really goes to.
pub(crate) fn routes_match(declared: &str, called: &str) -> bool {
    let mut d = declared.split('/').filter(|s| !s.is_empty());
    let mut c = called.split('/').filter(|s| !s.is_empty());
    let mut named = false;
    loop {
        match (d.next(), c.next()) {
            (None, None) => return named,
            (Some(REST), Some(_)) => {
                // What follows the rest is the end of the call.
                let (end, more) = (d.collect::<Vec<_>>(), c.collect::<Vec<_>>());
                let Some(from) = more.len().checked_sub(end.len()) else {
                    return false;
                };
                let is_same = |(x, y): (&&str, &&str)| *x == PARAM || *y == PARAM || x == y;
                let pairs = || end.iter().zip(&more[from..]);
                return pairs().all(is_same) && (named || pairs().any(|(x, y)| x == y && *x != PARAM));
            }
            (Some(x), Some(y)) if x == PARAM || y == PARAM => {}
            (Some(x), Some(y)) if x == y => named = true,
            _ => return false,
        }
    }
}

/// Whether a route takes everything below a path (`/api/{...}`), whatever it is.
pub(crate) fn has_rest(route: &str) -> bool {
    route.split('/').any(|part| part == REST)
}

/// Which of two routes of one program that goes by folders takes a path that fits
/// both: from the left, a written part before a parameter, and that before a rest.
pub(crate) fn closer(a: &str, b: &str) -> Ordering {
    let rank = |route: &str| -> Vec<u8> {
        let parts = route.split('/').filter(|s| !s.is_empty());
        let rank = parts.map(|part| match part {
            REST => 2,
            PARAM => 1,
            _ => 0,
        });
        rank.collect()
    };
    rank(a).cmp(&rank(b))
}

/// Whether a route has something written where the call has a hole, so that only
/// the value in the hole says if the route fits.
pub(crate) fn is_open_at_a_hole(declared: &str, called: &str) -> bool {
    let parts = declared.split('/').take_while(|part| *part != REST);
    parts.zip(called.split('/')).any(|(d, c)| c == PARAM && d != PARAM)
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::normalize_route;

    fn matches(declared: &str, called: &str) -> bool {
        routes_match(&normalize_route(declared), &normalize_route(called))
    }

    #[test]
    fn a_declared_parameter_matches_any_single_segment() {
        assert!(matches("/orders/{order_id}", "http://orders-api/orders/42"));
        assert!(matches("/orders/:id", "/orders/42?verbose=1"));
        assert!(matches("/orders/<int:id>/items", "/orders/7/items"));
        assert!(!matches("/orders/{id}", "/orders"));
        assert!(!matches("/orders/{id}", "/orders/42/items"));
        assert!(!matches("/orders/{id}", "/customers/42"));
    }

    #[test]
    fn a_hole_in_the_call_matches_any_declared_segment() {
        assert!(matches("/orders/pending", "${BASE}/orders/${id}"));
        assert!(matches("/orders/{id}", "${BASE}/orders/${id}"));
        assert!(matches("/{tenant}/orders", "/${t}/orders"));
        assert!(!matches("/orders/pending/items", "/orders/${id}"));
    }

    #[test]
    fn a_path_with_no_written_segment_in_common_matches_nothing() {
        // The root, a host alone and a variable all normalize to `/`.
        assert!(!matches("/", "http://host"));
        assert!(!matches("", "/"));
        assert!(!matches("/", "${url}"));
        assert!(!matches("/", "/orders"));
        assert!(!matches("/{id}", "/"));
        // Only parameters and holes line up: the shape fits, no name does.
        assert!(!matches("/orders", "/${collection}"));
        assert!(!matches("/{slug}", "https://api.example.com/users"));
        assert!(!matches("/{tenant}/{page}", "${BASE}/${a}/${b}"));
        assert!(!matches("/{id}", "/{id}"));
    }

    #[test]
    fn the_rest_of_a_path_is_one_segment_or_more() {
        assert!(matches("/api/files/[...path]", "/api/files/a"));
        assert!(matches("/api/files/[...path]", "/api/files/a/b/c.txt?raw=1"));
        assert!(matches("/api/files/[...path]", "/api/files/${name}"));
        assert!(!matches("/api/files/[...path]", "/api/files"));
        assert!(!matches("/api/files/[...path]", "/api/orders/a"));
        // What is written behind it.
        assert!(matches("/[...path]/edit", "/a/b/edit"));
        assert!(!matches("/[...path]/edit", "/a/b/show"));
        assert!(!matches("/[...path]/edit", "/edit"));
        // Nothing written is the same on both sides.
        assert!(!matches("/[...path]", "/orders"));
        assert!(!matches("/[...path]/{id}", "/orders/7"));
    }

    #[test]
    fn the_route_with_more_written_from_the_left_is_closer() {
        for (closer_one, other) in [
            ("/api/books/{}", "/api/{...}"),
            ("/api/books/{...}", "/api/{}/covers"),
            ("/api/{}", "/api/{...}"),
        ] {
            assert_eq!(closer(closer_one, other), Ordering::Less);
            assert_eq!(closer(other, closer_one), Ordering::Greater);
        }
        assert_eq!(closer("/api/{}", "/api/{}"), Ordering::Equal);
    }

    #[test]
    fn a_hole_can_stand_for_what_is_written() {
        assert!(is_open_at_a_hole("/api/books/newest", "/api/books/{}"));
        assert!(!is_open_at_a_hole("/api/books/{}", "/api/books/{}"));
        assert!(!is_open_at_a_hole("/api/{...}", "/api/books/{}"));
    }

    #[test]
    fn a_host_is_near_or_a_name_of_the_internet() {
        for (key, front) in [
            ("/orders", Front::Nothing),
            ("${process.env.API_URL}/orders", Front::Hole("process.env.API_URL")),
            ("{base}/orders", Front::Hole("base")),
            ("orders", Front::Unknown),
            ("https://${HOST}/orders", Front::Unknown),
            ("https://api.${DOMAIN}/orders", Front::Unknown),
            ("http://localhost:3000/orders", Front::Near),
            ("http://127.0.0.1:8000", Front::Near),
            ("http://[::1]:8000/orders", Front::Near),
            ("http://orders-api:8080/orders", Front::Near),
            ("https://orders.internal/orders", Front::Near),
            ("http://orders.shop.svc.cluster.local/orders", Front::Near),
            ("https://maps.example.com/api", Front::Public),
            ("HTTPS://Maps.Example.com:443?q=1", Front::Public),
            ("https://user:word@maps.example.com/api", Front::Public),
        ] {
            assert_eq!(Front::of(key), front, "{key}");
        }
    }

    #[test]
    fn prefixes_and_routes_are_joined_with_one_slash() {
        let join = |prefixes: &[&str], route| join_route(&join_prefixes(prefixes.iter().copied()), route);
        assert_eq!(join(&["/api/", "orders"], "/{id}"), "/api/orders/{id}");
        assert_eq!(join(&["", "/"], "orders"), "orders");
        assert_eq!(normalize_route(&join(&["/orders"], "")), "/orders");
        assert_eq!(normalize_route(&join(&["/orders"], "/")), "/orders");
        assert_eq!(normalize_route(&join(&["{tenant}"], "/orders")), "/{}/orders");
        assert!(has_hole("/${a}/b") && has_hole("/%s") && !has_hole("/{id}/:id/<int:id>"));
    }

    #[test]
    fn methods_agree_when_equal_or_either_is_any() {
        assert!(methods_agree("GET", "GET"));
        assert!(methods_agree("ANY", "POST"));
        assert!(methods_agree("POST", "ANY"));
        assert!(!methods_agree("GET", "POST"));
        assert_eq!(http_method("get"), "GET");
        assert_eq!(http_method(" "), "ANY");
        assert_eq!(http_method("any"), "ANY");
    }
}
