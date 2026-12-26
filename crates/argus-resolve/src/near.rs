//! Things of one name, found by how near they are to the file that names them.

use crate::written::folder_of;
use std::collections::HashMap;

/// More things than this that are equally near are too many to mean any of them.
pub(crate) const MOST_TIED: usize = 16;

/// Things with a name, each at a file. They are noted at every folder above
/// them, so a question walks up the folders of the file that asks and never over
/// the things.
pub(crate) struct Near<'a, T> {
    by_name: HashMap<String, Places<'a>>,
    /// What is at a place or below, and no more of it than says that it is too
    /// much.
    things: Vec<Vec<T>>,
    #[cfg(test)]
    looked: std::sync::atomic::AtomicUsize,
}

/// (whose things; a folder or the file itself) -> the place in [`Near::things`].
type Places<'a> = HashMap<(Whose<'a>, &'a str), usize>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Whose<'a> {
    /// Those of one service.
    Service(&'a str),
    /// Those that the services share ([`crate::shared`]).
    Shared,
    /// Those of the whole repository.
    Any,
}

/// What is nearest.
pub(crate) struct Hit<'n, 's, T> {
    pub things: &'n [T],
    /// Where they were found: in the service of the file that asks, or else among
    /// those that the services share, or else in another service.
    pub whose: Whose<'s>,
    /// True when there was nothing to choose from there, and for what the services share
    /// nowhere else either.
    pub is_only: bool,
}

/// A file, its folder, and so on up to the root "".
fn upwards(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |at| (!at.is_empty()).then(|| folder_of(at)))
}

impl<'a, T> Near<'a, T> {
    pub fn new() -> Near<'a, T> {
        Near {
            by_name: HashMap::new(),
            things: Vec::new(),
            #[cfg(test)]
            looked: Default::default(),
        }
    }

    /// Notes one thing of a service. Things are added in a fixed order.
    pub fn add(&mut self, name: &str, service: &'a str, path: &'a str, thing: T)
    where
        T: Copy,
    {
        self.note(name, &[Whose::Service(service), Whose::Any], path, thing);
    }

    /// Notes that a thing is one of another service too, after it was added.
    pub fn add_for(&mut self, name: &str, service: &'a str, path: &'a str, thing: T)
    where
        T: Copy,
    {
        self.note(name, &[Whose::Service(service)], path, thing);
    }

    /// Notes that the other services share a thing, after it was added.
    pub fn share(&mut self, name: &str, path: &'a str, thing: T)
    where
        T: Copy,
    {
        self.note(name, &[Whose::Shared], path, thing);
    }

    fn note(&mut self, name: &str, all: &[Whose<'a>], path: &'a str, thing: T)
    where
        T: Copy,
    {
        let places = self.by_name.entry(name.to_string()).or_default();
        for at in upwards(path) {
            for whose in all {
                let place = *places.entry((*whose, at)).or_insert(self.things.len());
                if place == self.things.len() {
                    self.things.push(Vec::new());
                }
                let things = &mut self.things[place];
                if things.len() <= MOST_TIED {
                    things.push(thing);
                }
            }
        }
    }

    /// What is nearest to the file at `path`: first what is of its service, then
    /// what all services share, and of these what shares the longest folder path
    /// with it.
    pub fn find<'s>(&self, name: &str, service: &'s str, path: &str) -> Option<Hit<'_, 's, T>> {
        let places = self.by_name.get(name)?;
        let whose = [Whose::Service(service), Whose::Shared, Whose::Any]
            .into_iter()
            .find(|whose| places.contains_key(&(*whose, "")))?;
        let nearest = upwards(path).find_map(|at| {
            #[cfg(test)]
            self.looked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            places.get(&(whose, at)).copied()
        })?;
        let is_alone = |whose: Whose| places.get(&(whose, "")).is_some_and(|all| self.things[*all].len() == 1);
        Some(Hit {
            things: &self.things[nearest],
            whose,
            is_only: is_alone(whose) && (whose != Whose::Shared || is_alone(Whose::Any)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(near: &Near<'_, u32>, service: &str, path: &str) -> Option<(Vec<u32>, bool)> {
        near.find("x", service, path)
            .map(|hit| (hit.things.to_vec(), hit.is_only))
    }

    #[test]
    fn the_own_service_comes_before_a_nearer_folder() {
        let mut near = Near::new();
        near.add("x", "a", "a/db/1.sql", 1);
        near.add("x", "b", "b/db/1.sql", 2);
        near.add("x", "b", "b/old/1.sql", 3);
        assert_eq!(found(&near, "a", "b/db/x.go"), Some((vec![1], true)));
        assert_eq!(found(&near, "b", "b/db/x.go"), Some((vec![2], false)));
        assert_eq!(found(&near, "b", "b/x.go"), Some((vec![2, 3], false)));
        // Of no service that has one: only the folders tell them apart.
        assert_eq!(found(&near, "c", "a/x.go"), Some((vec![1], false)));
        assert_eq!(found(&near, "c", "c/x.go"), Some((vec![1, 2, 3], false)));
        assert!(near.find("y", "a", "a/x.go").is_none());
        // What all share is for those that have none of their own.
        near.add("x", "db", "db/1.sql", 4);
        near.add_for("x", "d", "db/1.sql", 4);
        assert_eq!(found(&near, "d", "d/x.go"), Some((vec![4], true)));
        near.share("x", "db/1.sql", 4);
        assert_eq!(found(&near, "a", "db/x.go"), Some((vec![1], true)));
        // It can also be one of the others.
        assert_eq!(found(&near, "c", "a/x.go"), Some((vec![4], false)));
    }

    #[test]
    fn what_all_share_is_the_only_one_when_no_service_has_one() {
        let mut near = Near::new();
        near.add("x", "db", "db/1.sql", 1);
        near.share("x", "db/1.sql", 1);
        assert_eq!(found(&near, "a", "a/x.go"), Some((vec![1], true)));
        near.add("x", "b", "b/1.sql", 2);
        assert_eq!(found(&near, "a", "a/x.go"), Some((vec![1], false)));
    }

    #[test]
    fn a_folder_is_one_by_its_whole_name_and_a_file_is_nearest_to_itself() {
        let mut near = Near::new();
        near.add("x", "s", "db/one.sql", 1);
        near.add("x", "s", "db/two.sql", 2);
        near.add("x", "s", "db2/one.sql", 3);
        assert_eq!(found(&near, "s", "db2/a.ts"), Some((vec![3], false)));
        assert_eq!(found(&near, "s", "db/a.ts"), Some((vec![1, 2], false)));
        assert_eq!(found(&near, "s", "db/two.sql"), Some((vec![2], false)));
        assert_eq!(found(&near, "s", "d/a.ts"), Some((vec![1, 2, 3], false)));
    }

    /// Two thousand tables of one name and twenty thousand questions: each looks
    /// at the folders of its own file and at none of the tables.
    #[test]
    fn a_question_costs_the_folders_of_its_file_and_not_the_things() {
        let paths: Vec<String> = (0..2_000).map(|n| format!("svc{n}/db/migrations/1.sql")).collect();
        let mut near = Near::new();
        for (n, path) in paths.iter().enumerate() {
            near.add("x", path.split('/').next().unwrap(), path, n);
        }
        for n in 0..20_000 {
            let (service, path) = (format!("svc{}", n % 4_000), format!("svc{}/src/a.ts", n % 4_000));
            let hit = near.find("x", &service, &path).unwrap();
            assert_eq!(hit.is_only, n % 4_000 < 2_000);
        }
        // The file, its two folders and the root.
        let looked = near.looked.into_inner();
        assert!(looked <= 4 * 20_000, "{looked}");
    }
}
