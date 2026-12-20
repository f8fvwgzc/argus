//! The classes a JPQL or HQL text names. They stand where SQL has its tables:
//! `SELECT o FROM Owner o LEFT JOIN o.pets p` reads `Owner`. The join goes
//! along a field, and which class that leads to is written somewhere else.

/// Stands for a part of the text that is not known.
pub(super) const UNKNOWN: char = '\u{1}';
/// Stands for Spring Data's `#{#entityName}`, the class of the repository.
pub(super) const OWN_ENTITY: char = '\u{2}';

/// The classes a query names, and whether it writes them. `None` when the text
/// is no query.
pub(super) fn entities(query: &str) -> Option<Vec<(String, bool)>> {
    let words = words(query);
    let first = words.iter().find(|w| *w != "(")?.to_ascii_lowercase();
    if !matches!(
        first.as_str(),
        "select" | "from" | "update" | "delete" | "insert" | "with"
    ) {
        return None;
    }
    let mut found = Found::default();
    let mut i = 0;
    while i < words.len() {
        let word = words[i].to_ascii_lowercase();
        i = match word.as_str() {
            "update" if i == 0 => found.entity(&words, i + 1, true),
            // `DELETE Owner o` and `DELETE FROM Owner o`
            "delete" if i == 0 => {
                let from = words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("from"));
                found.entity(&words, if from { 2 } else { 1 }, true)
            }
            "into" => found.entity(&words, i + 1, true),
            "from" => {
                let mut next = found.entity(&words, i + 1, false);
                while words.get(next).is_some_and(|w| w == ",") {
                    next = found.entity(&words, next + 1, false);
                }
                next
            }
            "join" => {
                let fetch = words.get(i + 1).is_some_and(|w| w.eq_ignore_ascii_case("fetch"));
                found.entity(&words, if fetch { i + 2 } else { i + 1 }, false)
            }
            _ => i + 1,
        };
    }
    Some(found.entities)
}

#[derive(Default)]
struct Found {
    entities: Vec<(String, bool)>,
    /// The names the query gives to its classes, in small letters.
    aliases: Vec<String>,
}

/// Words that follow a class without being its alias.
const KEYWORDS: &[&str] = &[
    "where",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "full",
    "cross",
    "set",
    "order",
    "group",
    "having",
    "on",
    "with",
    "fetch",
    "select",
    "union",
    "intersect",
    "except",
    "limit",
    "offset",
    "values",
    "versioned",
    "and",
    "or",
];

impl Found {
    /// Reads what stands where a class can: `Owner AS o`. Returns the index of
    /// the word after it.
    fn entity(&mut self, words: &[String], at: usize, write: bool) -> usize {
        let Some(name) = words.get(at) else { return at };
        let (first, last) = match name.split_once('.') {
            Some((first, _)) => (Some(first), name.rsplit('.').next().unwrap_or(name)),
            None => (None, name.as_str()),
        };
        let is_path = first.is_some_and(|f| self.aliases.contains(&f.to_lowercase()));
        // Classes begin with a capital; `o.date` in `EXTRACT(YEAR FROM o.date)` does not.
        let is_class = last.starts_with(|c: char| c.is_uppercase() || c == OWN_ENTITY);
        if !is_class && !is_path {
            return at + 1;
        }
        if !is_path && !name.contains(UNKNOWN) && !self.entities.iter().any(|(n, w)| n == name && *w == write) {
            self.entities.push((name.clone(), write));
        }
        let mut next = at + 1;
        if words.get(next).is_some_and(|w| w.eq_ignore_ascii_case("as")) {
            next += 1;
        }
        let alias = words.get(next).filter(|w| {
            w.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && !KEYWORDS.iter().any(|k| w.eq_ignore_ascii_case(k))
        });
        if let Some(alias) = alias {
            // A query has a few names; a text made of thousands is not searched
            // through for each of them.
            if self.aliases.len() < 64 {
                self.aliases.push(alias.to_lowercase());
            }
            next += 1;
        }
        next
    }
}

/// Names with their dots, and every other sign by itself. Texts in quotes are
/// left out.
fn words(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut quoted = false;
    let mut open = false;
    for c in query.chars() {
        if c == '\'' {
            quoted = !quoted;
            open = false;
        } else if quoted {
            continue;
        } else if c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | UNKNOWN | OWN_ENTITY) {
            match out.last_mut() {
                Some(word) if open => word.push(c),
                _ => out.push(c.to_string()),
            }
            open = true;
        } else {
            open = false;
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(names: &[&str]) -> Option<Vec<(String, bool)>> {
        Some(names.iter().map(|n| (n.to_string(), false)).collect())
    }

    #[test]
    fn classes_stand_where_sql_has_tables() {
        assert_eq!(
            entities("SELECT o FROM Owner o LEFT JOIN FETCH o.pets WHERE o.id = :id"),
            read(&["Owner"])
        );
        assert_eq!(
            entities("from Owner as o, Visit v join Pet p on p.owner = o"),
            read(&["Owner", "Visit", "Pet"])
        );
        assert_eq!(
            entities("select o from com.acme.Owner o where exists (select 1 from Visit v where v.owner = o)"),
            read(&["com.acme.Owner", "Visit"])
        );
    }

    #[test]
    fn writes() {
        let write = |name: &str| Some(vec![(name.to_string(), true)]);
        assert_eq!(entities("UPDATE Owner o SET o.name = 'from Pet'"), write("Owner"));
        assert_eq!(entities("delete from Owner where id = ?1"), write("Owner"));
        assert_eq!(entities("DELETE Owner o WHERE o.id = 1"), write("Owner"));
        assert_eq!(
            entities("insert into Archive (id) select o.id from Owner o"),
            Some(vec![("Archive".to_string(), true), ("Owner".to_string(), false)])
        );
    }

    #[test]
    fn paths_functions_and_other_texts_name_no_class() {
        assert_eq!(
            entities("select extract(year from o.date), trim(both from o.name) from Owner o, in(o.pets) p"),
            read(&["Owner"])
        );
        assert_eq!(entities("Select the owner"), read(&[]));
        assert_eq!(entities("Owners of pets"), None);
        assert_eq!(entities(""), None);
        assert_eq!(entities("select"), read(&[]));
        assert_eq!(entities("delete"), read(&[]));
        assert_eq!(entities(&format!("select x from {UNKNOWN} x")), read(&[]));
    }
}
