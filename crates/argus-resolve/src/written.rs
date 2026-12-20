//! Names of other symbols as the code writes them, and the symbols that fit
//! one by name alone: `orders.Create`, `routes::items::create`,
//! `OrdersController@store`, `make_router()`.

use crate::symbols::{Index, Want};
use argus_core::{kind, SymbolRec};
use std::collections::{HashMap, HashSet};

/// A name as written, cut into what stands in front of it and its last part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Written<'f> {
    /// `routes::items` of `routes::items::create`; "" for a bare name.
    pub prefix: &'f str,
    pub name: &'f str,
}

/// What a class calls itself, in any language.
pub(crate) const ITSELF: [&str; 5] = ["self", "this", "cls", "static", "$this"];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Cuts the call or the type arguments a name ends with: `make(db)`, `List<T>`.
fn without_arguments(text: &str) -> &str {
    let mut text = text.trim();
    loop {
        let (open, close) = match text.chars().next_back() {
            Some(')') => ('(', ')'),
            Some('>') => ('<', '>'),
            Some(']') => ('[', ']'),
            _ => return text,
        };
        let mut depth = 0usize;
        let start = text.char_indices().rev().find(|(_, c)| {
            if *c == close {
                depth += 1;
            } else if *c == open {
                depth -= 1;
            }
            depth == 0
        });
        match start {
            // `[]Order` has nothing in front of the bracket.
            Some((at, _)) if at > 0 => text = text[..at].trim_end().trim_end_matches("::"),
            _ => return "",
        }
    }
}

impl<'f> Written<'f> {
    /// `None` when the text does not end in a name.
    pub fn of(text: &'f str) -> Option<Written<'f>> {
        let mut text = text;
        loop {
            text = without_arguments(text);
            let start = text.char_indices().rev().take_while(|(_, c)| is_word(*c)).last()?.0;
            let (before, name) = text.split_at(start);
            // `->` ends in `>`, and `&handler` has a sign in front that says nothing.
            let prefix = before.trim_end_matches(['.', ':', '@', '#', '\\', '/', '>', '-', '?', '!']);
            let prefix = prefix.trim_start_matches(|c: char| !is_word(c) && c != '$');
            if prefix.len() == before.len() && !prefix.is_empty() {
                return None;
            }
            // `this.list.bind(this)` is `this.list`, `ShowOrder::class` the class.
            if !matches!(name, "bind" | "class") || prefix.is_empty() {
                return Some(Written { prefix, name });
            }
            text = prefix;
        }
    }

    /// What stands in front, from the nearest on: `items`, `routes`. Without
    /// arguments, so `NewHandler(db).Create` is something of `NewHandler`.
    fn parts(&self) -> impl Iterator<Item = &'f str> {
        without_arguments(self.prefix)
            .rsplit(|c: char| !is_word(c))
            .filter(|p| !p.is_empty())
    }

    /// The keys under which [`ByName`] has what fits the prefix: the nearest
    /// part with the one in front of it, then the nearest alone.
    fn qualifiers(&self) -> Vec<String> {
        let mut parts = self.parts().map(str::to_lowercase);
        let Some(near) = parts.next() else { return Vec::new() };
        match parts.next() {
            Some(far) => vec![format!("{far}.{near}"), near],
            None => vec![near],
        }
    }
}

/// How something can fit a name besides the name itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Fit {
    /// A member of the type that is written in front.
    OfType,
    /// Defined in the file or folder that is written in front.
    InPlace,
    /// A member of some type in the file or folder that is written in front.
    MemberInPlace,
    /// Defined in this folder: the key is the path of the folder.
    InFolder,
    /// A member of a type in this folder: the key is the path of the folder, a
    /// `:` and the type.
    OfTypeInFolder,
    /// Called so anywhere.
    Anywhere,
}

/// What fits a name by the name alone. Built for the names somebody asks for,
/// so a name that a thousand symbols have costs nothing until it is asked for,
/// and a question is one lookup.
pub(crate) struct ByName<'w, T> {
    /// (family, name, fit, key) -> the first few that fit, outside the tests
    /// and in them. Two are enough to know that none can be chosen.
    found: HashMap<(&'w str, &'w str, Fit, String), [Vec<T>; 2]>,
    asked: HashSet<&'w str>,
    /// Every key a written prefix asks for.
    qualifiers: HashSet<String>,
}

/// A thing with a name: where it is, and the scopes around it.
pub(crate) struct Place<'w> {
    pub family: &'w str,
    pub file: &'w str,
    /// The qualified name of what is around it.
    pub scope: &'w str,
    pub is_member: bool,
    pub is_test: bool,
}

pub(crate) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

impl<'w, T: Copy + PartialEq> ByName<'w, T> {
    pub fn new(asked: impl Iterator<Item = &'w str>) -> ByName<'w, T> {
        let mut by_name = ByName {
            found: HashMap::new(),
            asked: HashSet::new(),
            qualifiers: HashSet::new(),
        };
        for target in asked {
            if let Some(written) = Written::of(target) {
                by_name.asked.insert(written.name);
                by_name.qualifiers.extend(written.qualifiers());
            }
        }
        by_name
    }

    fn put(&mut self, at: &Place<'w>, name: &'w str, fit: Fit, key: String, thing: T) {
        let found = self.found.entry((at.family, name, fit, key)).or_default();
        let side = &mut found[usize::from(at.is_test)];
        if side.len() < 2 && !side.contains(&thing) {
            side.push(thing);
        }
    }

    /// Notes one thing. Things are added in a fixed order.
    pub fn add(&mut self, name: &'w str, at: Place<'w>, thing: T) {
        if !self.asked.contains(name) {
            return;
        }
        self.put(&at, name, Fit::Anywhere, String::new(), thing);
        self.put(&at, name, Fit::InFolder, folder_of(at.file).to_string(), thing);
        let file = at.file.split('/').next_back().unwrap_or("");
        let stem = file.split('.').next().unwrap_or(file);
        let folder = folder_of(at.file).rsplit('/').next().unwrap_or("");
        let owner = at.scope.rsplit('.').next().unwrap_or("");
        if at.is_member {
            let key = format!("{}:{owner}", folder_of(at.file));
            self.put(&at, name, Fit::OfTypeInFolder, key, thing);
        }
        // What can be written in front, from the outside in.
        let trail: Vec<String> = folder_of(at.file)
            .split('/')
            .chain([stem])
            .chain(at.scope.split('.'))
            .filter(|part| !part.is_empty())
            .map(str::to_lowercase)
            .collect();
        let nearest = if at.is_member {
            [
                (owner, Fit::OfType),
                (folder, Fit::MemberInPlace),
                (stem, Fit::MemberInPlace),
            ]
        } else {
            [(owner, Fit::InPlace), (folder, Fit::InPlace), (stem, Fit::InPlace)]
        };
        for (near, fit) in nearest {
            let near = near.to_lowercase();
            if !self.qualifiers.contains(&near) {
                continue;
            }
            for far in &trail {
                let both = format!("{far}.{near}");
                if self.qualifiers.contains(&both) {
                    self.put(&at, name, fit, both, thing);
                }
            }
            self.put(&at, name, fit, near, thing);
        }
    }

    /// What fits, for somebody in code of this family: nothing of the tests,
    /// unless it is a test itself.
    pub fn fitting(&self, name: &str, fit: Fit, key: &str, family: &str, is_test: bool) -> Fitting<T> {
        // The borrowed key lives as long as this call, the stored one longer.
        let key = (family, name, fit, key.to_string());
        let Some([tested, tests]) = self.found.get(&key) else {
            return Fitting::Nothing;
        };
        let mut found = tested.clone();
        if is_test {
            found.extend(tests.iter().copied().filter(|t| !tested.contains(t)));
        }
        match found.as_slice() {
            [] => Fitting::Nothing,
            [only] => Fitting::One(*only),
            _ => Fitting::Several,
        }
    }

    /// What fits the prefix of a name as a `fit` says.
    pub fn qualified(&self, written: &Written, fit: Fit, family: &str, is_test: bool) -> Fitting<T> {
        let keys = written.qualifiers();
        let mut found = keys
            .iter()
            .map(|key| self.fitting(written.name, fit, key, family, is_test));
        found
            .find(|f| !matches!(f, Fitting::Nothing))
            .unwrap_or(Fitting::Nothing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Fitting<T> {
    One(T),
    Several,
    Nothing,
}

impl<'w> ByName<'w, &'w SymbolRec> {
    /// The symbols of a kind that fit the names in `asked`.
    pub fn symbols(ix: &Index<'w>, asked: impl Iterator<Item = &'w str>, want: Want) -> ByName<'w, &'w SymbolRec> {
        let mut by_name = ByName::new(asked);
        let mut names: Vec<&str> = by_name.asked.iter().copied().collect();
        names.sort_unstable();
        for name in names {
            for s in ix.named_iter(name, want) {
                let scope = s.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
                let at = Place {
                    family: ix.family(&s.file_path),
                    file: &s.file_path,
                    scope,
                    is_member: s.kind == kind::METHOD,
                    is_test: s.is_test,
                };
                by_name.add(&s.name, at, s);
            }
        }
        by_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Option<(&str, &str)> {
        Written::of(text).map(|w| (w.prefix, w.name))
    }

    #[test]
    fn a_name_is_cut_at_its_last_part() {
        assert_eq!(cut("Create"), Some(("", "Create")));
        assert_eq!(cut("orders.Create"), Some(("orders", "Create")));
        assert_eq!(cut("routes::items::create"), Some(("routes::items", "create")));
        assert_eq!(cut("OrdersController@store"), Some(("OrdersController", "store")));
        assert_eq!(cut("$this->list"), Some(("$this", "list")));
        assert_eq!(cut("App\\Http\\Orders::class"), Some(("App\\Http", "Orders")));
        assert_eq!(cut("&handler"), Some(("", "handler")));
        assert_eq!(cut("*models.Order"), Some(("models", "Order")));
        assert_eq!(cut("[]models.Order"), Some(("models", "Order")));
        assert_eq!(cut("größe"), Some(("", "größe")));
    }

    #[test]
    fn arguments_are_no_part_of_a_name() {
        assert_eq!(cut("make_router()"), Some(("", "make_router")));
        assert_eq!(cut("make(a, b(c)).list"), Some(("make(a, b(c))", "list")));
        assert_eq!(cut("Repository<Order>"), Some(("", "Repository")));
        assert_eq!(cut("collect::<Vec<u8>>()"), Some(("", "collect")));
        assert_eq!(cut("this.list.bind(this)"), Some(("this", "list")));
        for nothing in ["", " ", "()", "[]", ")", "a b", "\"x\"", "(a)(b)("] {
            assert_eq!(cut(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn a_name_of_any_length_is_cut() {
        let bound = format!("this.list{}", ".bind(this)".repeat(200_000));
        assert_eq!(cut(&bound), Some(("this", "list")));
        let called = format!("make{}", "(a)".repeat(200_000));
        assert_eq!(cut(&called), Some(("", "make")));
        let nested = format!("make{}{}", "(".repeat(200_000), ")".repeat(200_000));
        assert_eq!(cut(&nested), Some(("", "make")));
    }

    #[test]
    fn the_two_nearest_parts_of_a_prefix_are_asked_for() {
        let keys = |text| Written::of(text).map(|w| w.qualifiers()).unwrap_or_default();
        assert_eq!(keys("a.b.C.create"), ["b.c", "c"]);
        assert_eq!(keys("NewHandler(db).Create"), ["newhandler"]);
        assert!(keys("create").is_empty());
    }
}
