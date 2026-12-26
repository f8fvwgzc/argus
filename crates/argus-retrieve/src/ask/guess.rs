//! Why something is only a *maybe*. Most guesses are names: one thing of that name was
//! found. A call of the method of a base type runs that of a class below, and only one class
//! has it. A request is matched to an endpoint by its path, and of a route it can be open
//! where it is served. An answer says which of these it is, for they are checked in
//! different places.

use super::{Certainty, Row};
use crate::may_run::BY_BASE;
use crate::ontology::relation;
use argus_core::{EdgeRec, EdgeType};
use serde::{Deserialize, Serialize};

/// What a guess rests on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Guess {
    /// One thing with that name was found.
    #[default]
    Name,
    /// The method of the only class below the type whose method the call names.
    Base,
    /// A request, matched to an endpoint by its path.
    Path,
    /// A route whose whole path, or whose handler, was not read from the source.
    Route,
    /// Several of these, or something that was worked out from them.
    #[serde(other)]
    Other,
}

/// Said once in an answer with a route that is not certain.
pub(super) const ABOUT_ROUTES: &str =
    "A route is not certain when nothing is seen to put its router into an application, when a part of its path is \
     worked out at run time, or when its handler was found by its name only.";

const OF_A_KIND: [(EdgeType, Guess); 4] = [
    (EdgeType::CallsApi, Guess::Path),
    (EdgeType::ExposesApi, Guess::Route),
    (EdgeType::DependsOn, Guess::Other),
    (EdgeType::TestedBy, Guess::Other),
];

impl Guess {
    /// Behind what is a guess, or behind the title of several.
    pub fn words(self) -> &'static str {
        match self {
            Guess::Name => "matched by name only",
            Guess::Base => "through a base type",
            Guess::Path => "matched by path only",
            Guess::Route => "route not certain",
            Guess::Other => "not certain",
        }
    }

    /// Behind a sentence that says "may": why, when there is one reason to name.
    pub(super) fn aside(self) -> String {
        match self {
            Guess::Name | Guess::Base | Guess::Path => format!(", {}", self.words()),
            Guess::Route | Guess::Other => String::new(),
        }
    }

    /// `over a link that was matched by name only`
    pub(super) fn over(self) -> String {
        match self {
            Guess::Name | Guess::Path => format!("over a link that was {}", self.words()),
            Guess::Base => format!("over a call {}", self.words()),
            Guess::Route | Guess::Other => "over a link that is not certain".to_string(),
        }
    }

    /// Of a link that is a guess.
    pub(crate) fn of(e: &EdgeRec) -> Guess {
        if e.method == BY_BASE {
            return Guess::Base;
        }
        let own = OF_A_KIND.iter().find(|(t, _)| *t == e.edge_type);
        own.map_or(Guess::Name, |(_, guess)| *guess)
    }

    /// Of a row that is a *maybe*: what its links rest on that are guesses.
    pub(super) fn of_row(r: &Row) -> Guess {
        if r.chain.iter().any(|s| s.guess.is_some()) {
            return Guess::of_all(r.chain.iter().filter_map(|s| s.guess));
        }
        if r.via == BY_BASE {
            return Guess::Base;
        }
        let own = OF_A_KIND.iter().find(|(t, _)| r.via == relation(*t).verb);
        own.map_or(Guess::Name, |(_, guess)| *guess)
    }

    /// Of the rows among these that are a *maybe*.
    pub(super) fn of_rows<'r>(rows: impl IntoIterator<Item = &'r (Certainty, Row)>) -> Guess {
        let maybe = rows.into_iter().filter(|(c, _)| *c == Certainty::Maybe);
        Guess::of_all(maybe.map(|(_, r)| Guess::of_row(r)))
    }

    /// The one that all of them are.
    pub(crate) fn of_all(mut guesses: impl Iterator<Item = Guess>) -> Guess {
        match guesses.next() {
            Some(first) if guesses.all(|g| g == first) => first,
            Some(_) => Guess::Other,
            None => Guess::Name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_reasons_are_no_reason_to_name() {
        let of = |all: &[Guess]| Guess::of_all(all.iter().copied());
        assert_eq!(of(&[Guess::Path, Guess::Path]), Guess::Path);
        assert_eq!(of(&[Guess::Path, Guess::Name]), Guess::Other);
        assert_eq!(of(&[Guess::Path, Guess::Name]).aside(), "");
        assert_eq!(of(&[Guess::Route]).over(), "over a link that is not certain");
        assert_eq!(Guess::Name.over(), "over a link that was matched by name only");
        assert_eq!(Guess::Base.over(), "over a call through a base type");
        assert_eq!(of(&[Guess::Base, Guess::Name]), Guess::Other);
    }

    #[test]
    fn a_direct_link_is_told_by_its_kind() {
        let row = |t: EdgeType| Row {
            via: relation(t).verb.to_string(),
            ..Row::default()
        };
        assert_eq!(Guess::of_row(&row(EdgeType::Calls)), Guess::Name);
        assert_eq!(Guess::of_row(&row(EdgeType::CallsApi)), Guess::Path);
        assert_eq!(Guess::of_row(&row(EdgeType::ExposesApi)), Guess::Route);
        assert_eq!(Guess::of_row(&Row::default()), Guess::Name);
    }

    /// A word of a newer engine is read, and not refused.
    #[test]
    fn an_unknown_reason_is_only_not_certain() {
        let read = |word: &str| serde_json::from_str::<Guess>(word).unwrap();
        assert_eq!(read("\"path\""), Guess::Path);
        assert_eq!(read("\"weather\""), Guess::Other);
        assert_eq!(serde_json::to_string(&Guess::Route).unwrap(), "\"route\"");
    }
}
