//! The sections of the overview of a project (its services, endpoints, queues and tables): each
//! as a whole, or as much of it as there is room for.

use crate::budget::{count, Budget};
use std::cmp::Reverse;
use std::collections::HashMap;

/// After about so many characters of names a new line begins.
const LINE: usize = 100;

/// A section, for example the tables.
pub(crate) struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

/// One thing of a section.
pub(crate) struct Row {
    pub name: String,
    /// Its line with everything that is linked to it.
    pub whole: String,
    /// Its line with the first of that.
    pub short: String,
    /// How many use it, those in tests left out.
    pub uses: usize,
}

impl Section {
    /// All of it, in the order of the rows.
    pub fn whole(&self) -> String {
        let lines: String = self.rows.iter().map(|r| format!("{}\n", r.whole)).collect();
        format!("\n## {}\n{lines}", self.title)
    }

    fn title_and_number(&self) -> String {
        format!("\n## {} ({})", self.title, self.rows.len())
    }

    /// The things by their names, the most used first. A name that several have stands once:
    /// `orders (3)` for the table of that name in three databases.
    fn names(&self) -> Vec<(String, &Row)> {
        let mut rows: Vec<&Row> = self.rows.iter().collect();
        rows.sort_by_key(|r| (Reverse(r.uses), route(&r.name)));
        let mut times: HashMap<&str, usize> = HashMap::new();
        for row in &rows {
            *times.entry(&row.name).or_default() += 1;
        }
        let first = rows
            .into_iter()
            .filter_map(|r| Some((times.remove(r.name.as_str())?, r)));
        let named = first.map(|(times, row)| match times {
            1 => (row.name.clone(), row),
            _ => (format!("{} ({times})", row.name), row),
        });
        named.collect()
    }

    /// The room with which [`Section::within`] names every thing of it.
    pub fn room_for_names(&self) -> usize {
        let names = self.names();
        count(&self.title_and_number()) + CLOSING + names.iter().map(|(name, _)| cost(name)).sum::<usize>()
    }

    /// What `room` tokens hold of it: the names of the most used things, and when these are all
    /// of them, what is linked to the first ones.
    pub fn within(&self, room: usize) -> String {
        let title = self.title_and_number();
        let mut budget = Budget::new(room);
        budget.force(count(&title) + CLOSING);
        let names = self.names();
        let (text, told) = in_lines(names.iter().map(|(name, _)| name.as_str()), &mut budget);
        if told == 0 {
            return format!("{title}\n");
        }
        let mut out = format!("{title}, the most used first\n{text}");
        if told < names.len() {
            return format!("{out}and {} more\n", names.len() - told);
        }
        for (_, row) in names {
            if !budget.take(count(&row.short) + 1) {
                break;
            }
            out.push_str(&row.short);
            out.push('\n');
        }
        out
    }
}

/// Tokens for `, the most used first` and `and 12 more`.
const CLOSING: usize = 12;

/// Tokens of a name in a list.
fn cost(name: &str) -> usize {
    count(name) + 2
}

/// `/orders` of the endpoint `GET /orders`; any other name as it is.
fn route(name: &str) -> &str {
    name.split_once(' ').map_or(name, |(_, route)| route)
}

/// The first of the names, as far as there is room, on lines of about the same length, and how
/// many they are: `a, b, ` when more follow, and `a, b` with the end of its line when not.
fn in_lines<'a>(names: impl ExactSizeIterator<Item = &'a str>, budget: &mut Budget) -> (String, usize) {
    let all = names.len();
    let mut out = String::new();
    let mut width = 0;
    for (before, name) in names.enumerate() {
        if !budget.take(cost(name)) {
            return (out, before);
        }
        out.push_str(name);
        width += name.len();
        if before + 1 == all {
            out.push('\n');
        } else if width > LINE {
            out.push_str(",\n");
            width = 0;
        } else {
            out.push_str(", ");
        }
    }
    (out, all)
}

/// What each part gets of `room`: one that needs less than the others leaves them the rest.
pub(crate) fn shares(needs: &[usize], room: usize) -> Vec<usize> {
    let mut by_need: Vec<usize> = (0..needs.len()).collect();
    by_need.sort_by_key(|&part| needs[part]);
    let mut shares = vec![0; needs.len()];
    let mut left = room;
    for (served, &part) in by_need.iter().enumerate() {
        shares[part] = needs[part].min(left / (needs.len() - served));
        left -= shares[part];
    }
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_small_part_leaves_goes_to_the_large_ones() {
        assert_eq!(shares(&[1000, 10, 1000], 210), [100, 10, 100]);
        assert_eq!(shares(&[usize::MAX, 50], 60), [30, 30]);
        assert_eq!(shares(&[5, 5], 100), [5, 5]);
        assert_eq!(shares(&[], 100), [0; 0]);
    }

    fn row(name: &str, uses: usize) -> Row {
        Row {
            name: name.to_string(),
            whole: format!("- {name}  read by {}", vec!["shop.orders.load"; uses].join(", ")),
            short: format!("- {name}  read by load"),
            uses,
        }
    }

    #[test]
    fn the_names_come_first_and_then_what_is_linked_to_the_most_used() {
        let tables = Section {
            title: "Tables",
            rows: vec![row("carts", 1), row("orders", 90), row("users", 0)],
        };
        assert!(tables
            .whole()
            .starts_with("\n## Tables\n- carts  read by shop.orders.load\n- orders  read by "));
        let title = "\n## Tables (3), the most used first\n";
        let named = tables.room_for_names();
        assert_eq!(tables.within(named), format!("{title}orders, carts, users\n"));
        assert_eq!(tables.within(named - 1), format!("{title}orders, carts, and 1 more\n"));
        let row = "- orders  read by load";
        assert_eq!(
            tables.within(named + count(row) + 1),
            format!("{title}orders, carts, users\n{row}\n")
        );
        assert_eq!(tables.within(5), "\n## Tables (3)\n");
    }

    #[test]
    fn a_name_that_several_have_stands_once() {
        let tables = Section {
            title: "Tables",
            rows: vec![row("carts", 1), row("orders", 9), row("orders", 5)],
        };
        assert_eq!(
            tables.within(tables.room_for_names()),
            "\n## Tables (3), the most used first\norders (2), carts\n"
        );
    }

    #[test]
    fn endpoints_stand_in_the_order_of_their_routes() {
        let endpoints = Section {
            title: "Endpoints",
            rows: ["DELETE /orders/{}", "GET /carts", "GET /orders", "POST /carts"]
                .map(|name| row(name, 0))
                .into(),
        };
        let names =
            "\n## Endpoints (4), the most used first\nGET /carts, POST /carts, GET /orders, DELETE /orders/{}\n";
        assert_eq!(endpoints.within(endpoints.room_for_names()), names);
    }

    #[test]
    fn many_names_stand_on_several_lines() {
        let rows = (10..40).map(|i| row(&format!("table_{i}"), 0)).collect();
        let tables = Section { title: "Tables", rows };
        let text = tables.within(400);
        let names: Vec<&str> = text.lines().skip(2).take(3).collect();
        assert!(
            names[0].starts_with("table_10, table_11, ") && names[0].ends_with(','),
            "{text}"
        );
        assert!(names[2].ends_with("table_39"), "{text}");
    }
}
