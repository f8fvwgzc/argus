//! What stands around the starting points of a pack: who uses them, the tests,
//! what they use. The sections get a line in turn, so that a long one does not
//! take the room of the others, and what finds no room is named at the end.

use crate::budget::{count, Budget};

/// Things named in the list of what is not shown, and those that are tried.
const NAMED: usize = 8;
const TRIED: usize = 20;

/// What an entry stands for, in the list of what is not shown.
#[derive(Clone)]
pub(super) struct Place {
    pub file: String,
    /// `Cart.total 10-18`
    pub what: String,
    /// How many symbols it is: a line can have all tests of a file.
    pub symbols: usize,
}

/// One line of a section, or a part of a line.
#[derive(Default)]
pub(super) struct Entry {
    /// What it shares with other entries, which stand on one line with it: the
    /// hop and the file. Empty for one with a line of its own.
    pub head: String,
    pub text: String,
    /// `None` for what is not counted when it finds no room.
    pub place: Option<Place>,
    /// More than one step away: it waits until every section had its turns.
    pub is_far: bool,
}

/// The entries of a section, the most important one first.
pub(super) struct Section {
    pub title: &'static str,
    /// What its entries are, in the list of what is not shown.
    pub role: &'static str,
    pub entries: Vec<Entry>,
    /// Entries shown at most, whatever the room.
    pub most: usize,
}

/// The sections as a pack prints them.
pub(super) struct Printed {
    pub text: String,
    /// Symbols in `text`.
    pub shown: usize,
    /// What found no room, the nearest first, and what it is.
    pub left_out: Vec<(&'static str, Place)>,
}

/// Tokens that every entry of `sections` would take.
pub(super) fn cost(sections: &[Section]) -> usize {
    fill(sections, &mut Budget::new(usize::MAX)).2
}

/// Print what fits into `budget`.
pub(super) fn print(sections: &[Section], budget: &mut Budget) -> Printed {
    let (taken, left, _) = fill(sections, budget);
    let mut text = String::new();
    for (section, taken) in sections.iter().zip(&taken) {
        if !taken.is_empty() {
            text.push_str(&format!("\n## {}\n{}", section.title, lines(taken)));
        }
    }
    Printed {
        text,
        shown: taken
            .iter()
            .flatten()
            .filter_map(|e| Some(e.place.as_ref()?.symbols))
            .sum(),
        left_out: left
            .into_iter()
            .filter_map(|(section, e)| Some((section.role, e.place.clone()?)))
            .collect(),
    }
}

type Filled<'a> = (Vec<Vec<&'a Entry>>, Vec<(&'a Section, &'a Entry)>, usize);

/// The entries of each section that fit into `budget`, those that do not, and
/// the tokens taken.
fn fill<'a>(sections: &'a [Section], budget: &mut Budget) -> Filled<'a> {
    let mut turns: Vec<(bool, usize, usize)> = Vec::new();
    for (at, section) in sections.iter().enumerate() {
        turns.extend(section.entries.iter().enumerate().map(|(turn, e)| (e.is_far, turn, at)));
    }
    turns.sort_unstable();
    let before = budget.used;
    let mut taken: Vec<Vec<&Entry>> = sections.iter().map(|_| Vec::new()).collect();
    let mut left = Vec::new();
    for (_, turn, at) in turns {
        let (section, entry) = (&sections[at], &sections[at].entries[turn]);
        let mut cost = count(&entry.text) + 1;
        if entry.head.is_empty() || !taken[at].iter().any(|e| e.head == entry.head) {
            cost += count(&entry.head) + 1;
        }
        if taken[at].is_empty() {
            cost += count(section.title) + 3;
        }
        if turn < section.most && budget.take(cost) {
            taken[at].push(entry);
        } else {
            left.push((section, entry));
        }
    }
    (taken, left, budget.used - before)
}

/// `texts` under their heads, in the order in which each head is first met.
fn under_heads<'a>(entries: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(&'a str, Vec<&'a str>)> {
    let mut lines: Vec<(&str, Vec<&str>)> = Vec::new();
    for (head, text) in entries {
        match lines.iter_mut().find(|(h, _)| !head.is_empty() && *h == head) {
            Some((_, texts)) => texts.push(text),
            None => lines.push((head, vec![text])),
        }
    }
    lines
}

fn lines(entries: &[&Entry]) -> String {
    let line = |(head, texts): (&str, Vec<&str>)| match head {
        "" => format!("{}\n", texts.concat()),
        head => format!("{head}: {}\n", texts.join(", ")),
    };
    let entries = entries.iter().map(|e| (e.head.as_str(), e.text.as_str()));
    under_heads(entries).into_iter().map(line).collect()
}

/// The closing line about what is not shown: how much it is and, in at most
/// `room` tokens, the nearest of it.
pub(super) fn left_out_line(left_out: &[(&'static str, Place)], room: usize) -> String {
    let all: usize = left_out.iter().map(|(_, place)| place.symbols).sum();
    let mut line = format!("{all} more symbol(s) not shown.\n");
    let mut chosen: Vec<(&'static str, Place)> = Vec::new();
    for one in left_out.iter().take(TRIED) {
        chosen.push(one.clone());
        let more = if chosen.len() < left_out.len() { "; ..." } else { "" };
        let longer = format!("{all} more symbol(s) not shown: {}{more}\n", named(&chosen));
        // One with a long name leaves its place to the next.
        match chosen.len() <= NAMED && count(&longer) <= room {
            true => line = longer,
            false => _ = chosen.pop(),
        }
    }
    line
}

/// `used by a.py: f 1-9, g 12; tests t.py: test_f 3-5`: what a thing is stands
/// before the first of its kind, and a file before what is in it.
fn named(places: &[(&'static str, Place)]) -> String {
    let mut roles: Vec<&str> = Vec::new();
    for (role, _) in places {
        if !roles.contains(role) {
            roles.push(role);
        }
    }
    let of_role = |role: &str| {
        let places = places.iter().filter(|(r, _)| *r == role);
        let files = under_heads(places.map(|(_, place)| (place.file.as_str(), place.what.as_str())));
        let files: Vec<String> = files
            .iter()
            .map(|(file, in_it)| format!("{file}: {}", in_it.join(", ")))
            .collect();
        format!("{role} {}", files.join("; "))
    };
    roles.into_iter().map(of_role).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(file: &str, what: &str) -> Place {
        Place {
            file: file.to_string(),
            what: what.to_string(),
            symbols: 1,
        }
    }

    fn entry(file: &str, name: &str, is_far: bool) -> Entry {
        let text = format!("{name} 1-9");
        Entry {
            head: file.to_string(),
            place: Some(place(file, &text)),
            text,
            is_far,
        }
    }

    fn section(title: &'static str, role: &'static str, entries: Vec<Entry>) -> Section {
        Section {
            title,
            role,
            entries,
            most: 20,
        }
    }

    fn sections() -> [Section; 3] {
        let users = vec![
            entry("a.py", "f", false),
            entry("b.py", "g", false),
            entry("a.py", "h", false),
            entry("c.py", "far", true),
        ];
        [
            section("Used by", "used by", users),
            section("Tests to run", "tests", vec![entry("t.py", "test_f", false)]),
            section("Uses", "uses", Vec::new()),
        ]
    }

    #[test]
    fn a_file_is_written_once_and_a_section_without_entries_not_at_all() {
        let printed = print(&sections(), &mut Budget::new(1000));
        assert_eq!(
            printed.text,
            "\n## Used by\na.py: f 1-9, h 1-9\nb.py: g 1-9\nc.py: far 1-9\n\n## Tests to run\nt.py: test_f 1-9\n"
        );
        assert_eq!((printed.shown, printed.left_out.len()), (5, 0));
        assert!(cost(&sections()) >= count(&printed.text));
    }

    #[test]
    fn each_section_gets_its_turn_and_what_is_far_waits() {
        let all = sections();
        let mut budget = Budget::new(33);
        let printed = print(&all, &mut budget);
        assert_eq!(
            printed.text, "\n## Used by\na.py: f 1-9\n\n## Tests to run\nt.py: test_f 1-9\n",
            "{} tokens taken",
            budget.used
        );
        let left = named(&printed.left_out);
        assert_eq!(left, "used by b.py: g 1-9; a.py: h 1-9; c.py: far 1-9");
        assert!(count(&printed.text) <= budget.used && budget.used <= 33);
    }

    #[test]
    fn no_more_than_the_most_of_a_section_is_shown() {
        let mut all = sections();
        all[0].most = 1;
        let printed = print(&all, &mut Budget::new(1000));
        assert!(
            printed.text.starts_with("\n## Used by\na.py: f 1-9\n\n"),
            "{}",
            printed.text
        );
        assert_eq!((printed.shown, printed.left_out.len()), (2, 3));
    }

    #[test]
    fn what_is_not_shown_is_named_as_far_as_there_is_room() {
        let left = [
            ("used by", place("a.py", "f 1-9")),
            ("tests", place("t.py", "test_f 3-5")),
            ("used by", place("b.py", "g 9")),
            ("used by", place("a.py", "h 12")),
        ];
        assert_eq!(
            left_out_line(&left, 100),
            "4 more symbol(s) not shown: used by a.py: f 1-9, h 12; b.py: g 9; tests t.py: test_f 3-5\n"
        );
        let two = "4 more symbol(s) not shown: used by a.py: f 1-9; tests t.py: test_f 3-5; ...\n";
        assert_eq!(left_out_line(&left, count(two)), two);
        assert_eq!(left_out_line(&left, 5), "4 more symbol(s) not shown.\n");
        let mut long = left.clone();
        long[0].1.what = "a_name_that_is_much_too_long_for_the_room_that_there_is 1-9".to_string();
        let others = "4 more symbol(s) not shown: tests t.py: test_f 3-5; used by b.py: g 9; ...\n";
        assert_eq!(left_out_line(&long, count(others)), others);
        let many: Vec<_> = (0..20).map(|n| ("uses", place("a.py", &format!("f{n} {n}")))).collect();
        assert!(left_out_line(&many, 1000).ends_with("f7 7; ...\n"));
    }
}
