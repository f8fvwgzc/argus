//! The pattern that gives the actions of controllers without a route of their
//! own one: `{controller=Home}/{action=Index}/{id?}`. What it gives a value for
//! can be left out of the path, from the end.

use super::syntax::Link;
use super::walk::Reader;
use argus_core::fact;

impl<'a> Reader<'_, 'a> {
    /// `app.MapControllerRoute(...)` and its like. True when the call is one.
    pub(super) fn conventional_route(&mut self, link: &Link<'a>) -> bool {
        let pattern = match link.name {
            "MapDefaultControllerRoute" | "UseMvcWithDefaultRoute" => {
                Some("{controller=Home}/{action=Index}/{id?}".to_string())
            }
            "MapControllerRoute" => link.arg("pattern", 1).and_then(|p| self.text_of(p).whole()),
            "MapAreaControllerRoute" => link.arg("pattern", 2).and_then(|p| self.text_of(p).whole()),
            "MapRoute" => link.arg("template", 1).and_then(|p| self.text_of(p).whole()),
            _ => return false,
        };
        if let Some(implied) = pattern.and_then(|pattern| implied_parts(&pattern)) {
            let certain = !self.frame().conditional;
            self.fact(fact::API_IMPLIED, &implied, "", link.node, certain);
        }
        true
    }
}

/// `/Home/Index` for the usual pattern, `{}` for a part that is always written.
/// `None` when no part can be left out, also because of one that must follow.
fn implied_parts(pattern: &str) -> Option<String> {
    let mut parts: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    while parts.last().is_some_and(|last| last.ends_with("?}")) {
        parts.pop();
    }
    fn value<'p>(part: &'p str, name: &str) -> Option<&'p str> {
        let rest = part.strip_prefix('{')?.strip_prefix(name)?.strip_suffix('}')?;
        match rest {
            "" => Some("{}"),
            value => value.strip_prefix('='),
        }
    }
    let action = value(parts.pop()?, "action").filter(|value| *value != "{}")?;
    let controller = value(parts.pop()?, "controller")?;
    let mut implied = String::new();
    for before in parts {
        implied.push('/');
        // The area: a word, or `{area:exists}`.
        implied.push_str(if before.contains('{') { "{}" } else { before });
    }
    Some(format!("{implied}/{controller}/{action}"))
}

#[cfg(test)]
mod tests {
    use super::implied_parts;

    #[test]
    fn what_a_pattern_lets_a_client_leave_out() {
        let implied = |pattern: &str| implied_parts(pattern).unwrap_or_default();
        assert_eq!(implied("{controller=Home}/{action=Index}/{id?}"), "/Home/Index");
        assert_eq!(implied("/{controller=Shop}/{action=List}"), "/Shop/List");
        assert_eq!(implied("{controller}/{action=Index}/{id?}"), "/{}/Index");
        assert_eq!(
            implied("{area:exists}/{controller=Home}/{action=Index}/{id?}"),
            "/{}/Home/Index"
        );
        assert_eq!(
            implied("Admin/{controller=Home}/{action=Index}/{id?}"),
            "/Admin/Home/Index"
        );
        for nothing in [
            "{controller}/{action}/{id?}",
            "{controller=Home}/{action}",
            "{controller=Home}/{action=Index}/{id}",
            "{controller=Home}/{action=Index}/list",
            "blog/{*article}",
            "{controller:slugify=Home}/{action=Index}",
            "{action=Index}",
            "",
        ] {
            assert_eq!(implied(nothing), "", "{nothing}");
        }
    }
}
