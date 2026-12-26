//! What a view of Django answers. The list of routes only names the view. Which HTTP
//! methods it answers is said by the decorators of a function, and by the methods of a
//! class or of its bases, which are often classes of a library: `ListCreateAPIView`
//! answers `GET` and `POST`.

use crate::edges::Prov;
use crate::lookup::{At, Resolver};
use crate::routes::ANY;
use crate::symbols::Want;
use crate::targets::Named;
use argus_core::{fact, kind, FactSite, SymbolRec};
use std::collections::HashMap;

/// Most classes that are read for one view.
const MOST_BASES: usize = 64;

/// A method of a class, the HTTP method that it answers, and the path of that behind the
/// route.
type Way = (&'static str, &'static str, &'static str);

const OF_CLASS: [Way; 5] = [
    ("get", "GET", ""),
    ("post", "POST", ""),
    ("put", "PUT", ""),
    ("patch", "PATCH", ""),
    ("delete", "DELETE", ""),
];

const OF_VIEW_SET: [Way; 6] = [
    ("list", "GET", ""),
    ("create", "POST", ""),
    ("retrieve", "GET", "/{pk}"),
    ("update", "PUT", "/{pk}"),
    ("partial_update", "PATCH", "/{pk}"),
    ("destroy", "DELETE", "/{pk}"),
];

/// The methods that a class of Django or its REST framework gives to those that extend it.
/// `put` of a view with a form is left out: no browser sends that.
fn of_library(class: &str) -> &'static [&'static str] {
    match class {
        "DetailView" | "ListView" | "TemplateView" | "ListAPIView" | "RetrieveAPIView" => &["get"],
        "CreateView" | "DeleteView" | "FormView" | "UpdateView" | "ListCreateAPIView" => &["get", "post"],
        "CreateAPIView" => &["post"],
        "DestroyAPIView" => &["delete"],
        "UpdateAPIView" => &["put", "patch"],
        "RetrieveDestroyAPIView" => &["get", "delete"],
        "RetrieveUpdateAPIView" => &["get", "put", "patch"],
        "RetrieveUpdateDestroyAPIView" => &["get", "put", "patch", "delete"],
        "CreateModelMixin" => &["create"],
        "DestroyModelMixin" => &["destroy"],
        "ListModelMixin" => &["list"],
        "RetrieveModelMixin" => &["retrieve"],
        "UpdateModelMixin" => &["update", "partial_update"],
        "ReadOnlyModelViewSet" => &["list", "retrieve"],
        "ModelViewSet" => &["list", "create", "retrieve", "update", "partial_update", "destroy"],
        _ => &[],
    }
}

/// One way in which a view answers.
pub(crate) struct Answer<'a> {
    /// `GET`, or `ANY` when it is not known.
    pub method: &'a str,
    /// The path behind the route of the view: `/{pk}`.
    pub behind: &'a str,
    /// The function that does it, or the view when that function is of a library.
    pub by: &'a SymbolRec,
    pub prov: Prov,
}

/// A class that a view is, or extends.
enum Base<'a> {
    Here(&'a SymbolRec),
    /// One of a library, by its name.
    There(&'a str),
}

/// A view with its bases, the nearest first.
struct View<'a> {
    itself: &'a SymbolRec,
    bases: Vec<(Base<'a>, Prov)>,
}

pub(crate) struct Views<'r, 'a> {
    resolver: &'r Resolver<'r, 'a>,
    /// Symbol -> what it says that it answers, itself.
    said: HashMap<&'a str, Vec<&'a FactSite>>,
    /// Class -> what its functions say that they answer besides the usual.
    more: HashMap<&'a str, Vec<(&'a SymbolRec, &'a FactSite)>>,
}

/// Whether a route is one that names a view of Django.
pub(crate) fn is_of_view(f: &FactSite) -> bool {
    let of_view = [fact::OF_VIEW, fact::OF_VIEW_SET].contains(&f.detail.as_str());
    f.kind == fact::API_EXPOSE && (of_view || f.detail.starts_with(fact::OF_ACTION))
}

impl<'r, 'a> Views<'r, 'a> {
    /// `facts` are in a fixed order.
    pub fn new(resolver: &'r Resolver<'r, 'a>, facts: &[&'a FactSite]) -> Views<'r, 'a> {
        let mut views = Views {
            resolver,
            said: HashMap::new(),
            more: HashMap::new(),
        };
        let ix = resolver.ix;
        for f in facts.iter().filter(|f| f.kind == fact::API_ANSWERS) {
            let Some(symbol) = ix.sym(&f.symbol_id) else { continue };
            let class = symbol.qualified_name.rsplit_once('.').map(|(class, _)| class);
            let class = class.and_then(|class| ix.member(&symbol.file_path, class, Want::Class));
            match class.filter(|_| symbol.kind == kind::METHOD) {
                Some(class) => views.more.entry(&class.id).or_default().push((symbol, f)),
                None => views.said.entry(&symbol.id).or_default().push(f),
            }
        }
        views
    }

    /// The ways in which the view of a route answers. `named` is what the route names, and
    /// `registers` what has the route: that answers for a view that is not found.
    pub fn answers(&self, f: &'a FactSite, registers: &'a SymbolRec, named: Named<&'a SymbolRec>) -> Vec<Answer<'a>> {
        let (itself, found) = match named {
            Named::One(view, prov) => (view, prov),
            Named::Several | Named::Nothing => (registers, Prov::SAME_FILE),
        };
        let mut view = View {
            itself,
            bases: Vec::new(),
        };
        if itself.kind == kind::CLASS {
            self.add_bases(itself, Prov::SAME_FILE, &mut view.bases);
        } else if itself.id == registers.id {
            self.add_library(At::fact(registers, f), &f.target, Prov::SAME_FILE, &mut view.bases);
        }
        let mut answers = match f.detail.strip_prefix(fact::OF_ACTION).and_then(|d| d.split_once(' ')) {
            Some((method, action)) => vec![self.action(&view, method, action)],
            None if f.detail == fact::OF_VIEW_SET => {
                let mut answers = self.of_methods(&view, &OF_VIEW_SET);
                answers.extend(self.of_actions(&view));
                answers
            }
            None => self.of_methods(&view, &OF_CLASS),
        };
        self.keep_said(&view, &mut answers);
        for answer in &mut answers {
            answer.prov = answer.prov.weaker(found);
        }
        answers
    }

    fn add_bases(&self, class: &'a SymbolRec, prov: Prov, found: &mut Vec<(Base<'a>, Prov)>) {
        let is_same = |base: &(Base, Prov)| matches!(base.0, Base::Here(other) if other.id == class.id);
        if found.len() >= MOST_BASES || found.iter().any(is_same) {
            return;
        }
        found.push((Base::Here(class), prov));
        for (written, line) in self.resolver.bases.get(class.id.as_str()).into_iter().flatten() {
            let at = At {
                user: &class.id,
                file: &class.file_path,
                line: *line,
            };
            let base = match written.rsplit_once('.') {
                Some((prefix, name)) => self.resolver.on_receiver(at, prefix, name, Want::Class, Want::Class),
                None => self.resolver.bare(at, written, Want::Class),
            };
            match base {
                Some((base, of_base)) => self.add_bases(base, prov.weaker(of_base), found),
                None => self.add_library(at, written, prov, found),
            }
        }
    }

    /// Adds a class that is not in the repository. Without an import that says so it is only
    /// called like the one of the library.
    fn add_library(&self, at: At, written: &'a str, prov: Prov, found: &mut Vec<(Base<'a>, Prov)>) {
        let (prefix, name) = written.rsplit_once('.').unwrap_or(("", written));
        let of_name = match self.resolver.leaves_repository(at, prefix, name) {
            true => Prov::IMPORTED,
            false => Prov::INFERRED_BARE,
        };
        found.push((Base::There(name), prov.weaker(of_name)));
    }

    /// What does `name` in a view: the function when it is the only one or its own, and else
    /// the view itself.
    fn who(&self, view: &View<'a>, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        let having = |(base, prov): &(Base<'a>, Prov)| match base {
            Base::Here(class) => {
                let member = format!("{}.{name}", class.qualified_name);
                let member = self.resolver.ix.member(&class.file_path, &member, Want::Member)?;
                Some((member, class.id == view.itself.id, *prov))
            }
            Base::There(library) => {
                let has = of_library(library).contains(&name);
                has.then_some((view.itself, false, *prov))
            }
        };
        let mut all = view.bases.iter().filter_map(having);
        let (first, is_own, prov) = all.next()?;
        match is_own || all.next().is_none() {
            true => Some((first, prov)),
            false => Some((view.itself, prov)),
        }
    }

    fn of_methods(&self, view: &View<'a>, ways: &[Way]) -> Vec<Answer<'a>> {
        let answers = ways.iter().filter_map(|(name, method, behind)| {
            let (by, prov) = self.who(view, name)?;
            Some(Answer {
                method,
                behind,
                by,
                prov,
            })
        });
        answers.collect()
    }

    /// `@action(detail=True) def close(self, request, pk)`, also of a base.
    fn of_actions(&self, view: &View<'a>) -> Vec<Answer<'a>> {
        let mut answers = Vec::new();
        for (base, prov) in &view.bases {
            let Base::Here(class) = base else { continue };
            for (action, f) in self.more.get(class.id.as_str()).into_iter().flatten() {
                // Not one that a nearer class has too.
                if self.who(view, &action.name).is_some_and(|(by, _)| by.id == action.id) {
                    answers.push(Answer {
                        method: &f.detail,
                        behind: f.key.trim_end_matches('/'),
                        by: action,
                        prov: prov.weaker(Prov::written(f.literal)),
                    });
                }
            }
        }
        answers
    }

    /// The one that the route says itself: `as_view({"get": "list"})`.
    fn action(&self, view: &View<'a>, method: &'a str, name: &str) -> Answer<'a> {
        let (by, prov) = self.who(view, name).unwrap_or((view.itself, Prov::SAME_FILE));
        Answer {
            method,
            behind: "",
            by,
            prov,
        }
    }

    /// Leaves only the HTTP methods that a view says it answers, and says `ANY` for one of
    /// which nothing is known.
    fn keep_said(&self, view: &View<'a>, answers: &mut Vec<Answer<'a>>) {
        let of_base = |(base, _): &(Base<'a>, Prov)| match base {
            Base::Here(class) => self.said.get(class.id.as_str()),
            Base::There(_) => None,
        };
        let of_function = || self.said.get(view.itself.id.as_str());
        let said = view.bases.iter().find_map(of_base).or_else(of_function);
        let said = said.map_or(&[][..], Vec::as_slice);
        if answers.is_empty() {
            let any = said.is_empty().then_some((ANY, Prov::SAME_FILE)).into_iter();
            let methods = said.iter().map(|f| (f.detail.as_str(), Prov::written(f.literal)));
            answers.extend(any.chain(methods).map(|(method, prov)| Answer {
                method,
                behind: "",
                by: view.itself,
                prov,
            }));
        } else if said.iter().all(|f| f.literal) {
            answers.retain(|answer| said.is_empty() || said.iter().any(|f| f.detail == answer.method));
        } else {
            for answer in answers {
                answer.prov = answer.prov.weaker(Prov::INFERRED_BARE);
            }
        }
    }
}
