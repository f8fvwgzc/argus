//! What is written for a route in Django, as a path: `<int:pk>/edit/` and
//! `^(?P<pk>\d+)/edit/$` are both `{pk}/edit/`.

/// Stands for a part of a path that is not known.
const UNKNOWN: &str = "${}";

/// The path that `path()` is given.
pub(super) fn of_path(written: &str) -> String {
    let mut out = String::new();
    let mut rest = written;
    while let Some((before, behind)) = rest.split_once('<') {
        let Some((parameter, after)) = behind.split_once('>') else {
            break;
        };
        out.push_str(before);
        let (converter, name) = parameter.split_once(':').unwrap_or(("str", parameter));
        out.push_str(&parameter_of(name, converter == "path"));
        rest = after;
    }
    out + rest
}

/// `[...name]` for one that takes the rest of the path.
fn parameter_of(name: &str, takes_all: bool) -> String {
    match takes_all {
        true => format!("[...{name}]"),
        false => format!("{{{name}}}"),
    }
}

/// The path that a regular expression stands for, and whether it surely is that one: a
/// group is a parameter, and what else can be several things is not known.
pub(super) fn of_regex(written: &str) -> (String, bool) {
    let mut chars: Vec<char> = written.chars().collect();
    if chars.first() == Some(&'^') {
        chars.remove(0);
    }
    if chars.last() == Some(&'$') && chars.iter().rev().nth(1) != Some(&'\\') {
        chars.pop();
    }
    // `orders/?$`: with the slash or without it.
    if chars.ends_with(&['/', '?']) {
        chars.pop();
    }
    let (mut out, mut is_sure, mut groups, mut at) = (String::new(), true, 0, 0);
    while at < chars.len() {
        let next = chars.get(at + 1).copied().unwrap_or(' ');
        match chars[at] {
            '(' => {
                let end = end_of(&chars, at);
                let group: String = chars[at + 1..end.max(at + 1)].iter().collect();
                let (name, inner) = match group.strip_prefix("?P<").and_then(|g| g.split_once('>')) {
                    Some((name, inner)) => (name.to_string(), inner),
                    None => (groups.to_string(), group.as_str()),
                };
                groups += 1;
                let is_parameter = !inner.starts_with('?') && !has_slash(inner);
                is_sure &= is_parameter;
                out.push_str(&match is_parameter {
                    true => parameter_of(&name, matches!(inner, ".*" | ".+" | ".*?" | ".+?")),
                    false => UNKNOWN.to_string(),
                });
                at = end + 1;
            }
            '.' if matches!(next, '*' | '+') => {
                out.push_str(&parameter_of("", true));
                at += 2;
            }
            // The begin, the end and the border of a word.
            '\\' if matches!(next, 'A' | 'Z' | 'b' | 'B') => at += 2,
            '\\' if !next.is_alphanumeric() => {
                out.push(next);
                at += 2;
            }
            '\\' | '[' => {
                out.push_str(UNKNOWN);
                is_sure = false;
                at = if chars[at] == '[' {
                    end_of(&chars, at) + 1
                } else {
                    at + 2
                };
            }
            // How often what is in front of it comes.
            '?' | '*' | '+' => {
                is_sure = false;
                at += 1;
            }
            '{' => {
                is_sure = false;
                at = end_of(&chars, at) + 1;
            }
            '|' => return (UNKNOWN.to_string(), false),
            other => {
                out.push(other);
                at += 1;
            }
        }
    }
    (out, is_sure)
}

/// Whether a group can go over a slash: `[\w/]+`, but not `[^/]+`.
fn has_slash(group: &str) -> bool {
    let mut rest = group;
    while let Some((before, class)) = rest.split_once("[^") {
        if before.contains('/') {
            return true;
        }
        rest = class.split_once(']').map_or("", |(_, behind)| behind);
    }
    rest.contains('/')
}

/// The place of the bracket that closes the one at `start`, or the last one of all.
fn end_of(chars: &[char], start: usize) -> usize {
    let (mut depth, mut in_class, mut at) = (0, false, start);
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 1,
            ']' if in_class && chars[start] == '[' => return at,
            ']' => in_class = false,
            _ if in_class => {}
            '[' => in_class = true,
            '(' | '{' => depth += 1,
            ')' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
        at += 1;
    }
    chars.len() - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_converter_is_a_parameter() {
        assert_eq!(of_path("<int:pk>/edit/"), "{pk}/edit/");
        assert_eq!(of_path("<name>/files/<path:file>"), "{name}/files/[...file]");
        assert_eq!(of_path("page-<int:number>/"), "page-{number}/");
        assert_eq!(of_path("a<b"), "a<b");
    }

    #[test]
    fn a_group_is_a_parameter() {
        let sure = |written: &str| {
            let (path, is_sure) = of_regex(written);
            assert!(is_sure, "{written}");
            path
        };
        assert_eq!(sure(r"^orders/$"), "orders/");
        assert_eq!(sure(r"^orders/?$"), "orders/");
        assert_eq!(sure(r"^(?P<year>[0-9]{4})/(?P<slug>[-\w]+)/$"), "{year}/{slug}/");
        assert_eq!(sure(r"^(\d+)/items/(\d+)$"), "{0}/items/{1}");
        assert_eq!(sure(r"^files/(?P<file>.*)$"), "files/[...file]");
        assert_eq!(sure(r"^robots\.txt$"), "robots.txt");
        assert_eq!(sure(r"^.*$"), "[...]");
        assert_eq!(sure(r"^(?P<day>(\d\d?))/$"), "{day}/");
        assert_eq!(sure(r"^(?P<slug>[^/.]+)/$"), "{slug}/");
        assert_eq!(sure(""), "");
    }

    #[test]
    fn what_can_be_several_things_is_not_known() {
        for (written, path) in [
            (r"^items/\d+/$", "items/${}/"),
            (r"^(?P<way>[\w/]+)/$", "${}/"),
            (r"^(?:old|new)/$", "${}/"),
            (r"^colou?r/$", "colour/"),
            (r"^[a-z]+/$", "${}/"),
            (r"^a/$|^b/$", "${}"),
        ] {
            assert_eq!(of_regex(written), (path.to_string(), false), "{written}");
        }
    }

    #[test]
    fn what_is_no_pattern_is_read_to_its_end() {
        for written in ["(", "x(", "[", "a[^", "{", r"\", "?", "$", "^", "(((", "[]", "a{"] {
            of_regex(written);
            of_path(written);
        }
    }
}
