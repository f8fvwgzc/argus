//! Which files describe a database, which of them belong together, and in which
//! order they run. All of it is read from the paths and from the steps a
//! migration names; what the files hold plays no part.

use super::replay::is_marker;
use argus_core::schema::{Place, SchemaSite};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// The folder of a path, "" for a file at the root.
pub(super) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

pub(super) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The paths of a repository, for the rules that need to know what stands next
/// to a file.
pub(super) struct Paths<'a> {
    files: HashSet<&'a str>,
    folders: HashSet<&'a str>,
}

impl<'a> Paths<'a> {
    pub fn new(paths: impl Iterator<Item = &'a str>) -> Paths<'a> {
        let files: HashSet<&str> = paths.collect();
        let folders = files.iter().map(|p| folder_of(p)).collect();
        Paths { files, folders }
    }

    /// True for a migration that undoes another: `0001_x.down.sql`, `down.sql`,
    /// Flyway's `U1__x.sql`; and `0001_x_down.sql` and `down/0001_x.sql` when
    /// the way there stands next to it as `..._up.sql` or `up/`.
    pub fn is_way_back(&self, path: &str) -> bool {
        let name = file_name(path);
        let parts: Vec<&str> = name.split('.').collect();
        let undoes = |part: &str| part.eq_ignore_ascii_case("down") || part.eq_ignore_ascii_case("undo");
        let last = parts.len().saturating_sub(1);
        if parts[..last].iter().any(|p| undoes(p)) {
            return true;
        }
        if let Some((version, _)) = name.split_once("__") {
            let digits = version.strip_prefix('U').unwrap_or("");
            if digits.starts_with(|c: char| c.is_ascii_digit())
                && digits.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
            {
                return true;
            }
        }
        let folder = folder_of(path);
        if let Some(stem) = parts[0].strip_suffix("down") {
            let there = format!("{stem}up{}", &name[parts[0].len()..]);
            let there = if folder.is_empty() {
                there
            } else {
                format!("{folder}/{there}")
            };
            if stem.ends_with(['_', '-']) && self.files.contains(there.as_str()) {
                return true;
            }
        }
        file_name(folder) == "down" && {
            let above = folder_of(folder);
            let there = if above.is_empty() {
                "up".to_string()
            } else {
                format!("{above}/up")
            };
            self.folders.contains(there.as_str())
        }
    }
}

const ASIDE: &[&str] = &[
    "__fixtures__",
    "__tests__",
    "androidtest",
    "e2e",
    "example",
    "examples",
    "fixture",
    "fixtures",
    "spec",
    "specs",
    "test",
    "test-data",
    "test_data",
    "testdata",
    "tests",
];

/// Folders of SQL that is read by people, or that nobody runs any more.
const SET_ASIDE: &[&str] = &[
    "archive",
    "archived",
    "archives",
    "backup",
    "backups",
    "doc",
    "docs",
    "documentation",
    "old",
    "tutorial",
    "tutorials",
];

/// True for a script that is kept and not run: `docs/tutorial.sql`,
/// `scripts/old/backup_2019.sql`. Code is none, as an application can be called
/// `docs`, and neither is a folder of migrations in one (`archive/migrations`).
fn is_kept_only(path: &str, name: &str) -> bool {
    let mut is_kept = false;
    for folder in folder_of(path).split('/') {
        let is_chain = folder.to_ascii_lowercase().contains("migrat");
        is_kept = !is_chain && (is_kept || SET_ASIDE.iter().any(|a| folder.eq_ignore_ascii_case(a)));
    }
    is_kept && !is_code(name)
}

/// True for a file of tests, examples or fixtures, and for one that is only
/// kept. `is_step`: the file is a step of a chain of migrations, whose name says
/// what it changes (`0007_add_test.sql`), not what it is.
pub(crate) fn is_aside(path: &str, is_step: bool) -> bool {
    // Behind `src/main` a folder is a package (`com/example/shop`).
    let outside = match path.find("src/main/") {
        Some(at) if at == 0 || path[..at].ends_with('/') => &path[..at],
        _ => folder_of(path),
    };
    let mut before = "";
    for folder in outside.split('/') {
        let package = folder == "example" && matches!(before, "com" | "org" | "net" | "io" | "dev");
        if !package && ASIDE.iter().any(|a| folder.eq_ignore_ascii_case(a)) {
            return true;
        }
        // A project of C# tests: `Shop.Tests`, `Shop.IntegrationTests`.
        if let Some((_, last)) = folder.rsplit_once('.') {
            if last.ends_with("Tests") || last.ends_with("Test") {
                return true;
            }
        }
        before = folder;
    }
    let name = file_name(path);
    if !is_step && is_kept_only(path, name) {
        return true;
    }
    let mut parts = name.split('.');
    let stem = parts.next().unwrap_or(name);
    if parts.clone().count() > 1 && parts.any(|p| matches!(p, "test" | "tests" | "spec")) {
        return true;
    }
    if is_step || !is_code(name) || version_of(stem, false).is_some() {
        return false;
    }
    stem.starts_with("test_")
        || ["_test", "_tests", "_spec", "Test", "Tests"]
            .iter()
            .any(|end| stem.ends_with(end))
        || matches!(stem, "tests" | "conftest")
}

/// True for a file of a programming language, where a folder called `v2` is a
/// version of an interface and not of the database.
fn is_code(name: &str) -> bool {
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    !["sql", "xml", "yaml", "yml", "json", ""]
        .iter()
        .any(|e| extension.eq_ignore_ascii_case(e))
}

/// A number of any length: how many digits it has without the zeros in front,
/// then those digits. Compares like the number.
type Number<'a> = (usize, &'a str);

fn number(digits: &str) -> Number<'_> {
    let digits = digits.trim_start_matches('0');
    (digits.len(), digits)
}

/// The number, version or timestamp a name starts with: `0001_x` is 1,
/// `V1_2__x` and `1.2-x` are 1 and 2, `2024_01_31_081500_x` is 2024, 1, 31 and
/// 81500. One letter may stand in front (`V2`, `m20240131`). `None` when the
/// name starts with a word, or with a word that starts with a digit (`2fa`).
fn version_of(name: &str, is_folder: bool) -> Option<Vec<Number<'_>>> {
    let mut rest = name.strip_prefix(['V', 'v', 'B', 'M', 'm']).unwrap_or(name);
    let mut numbers = Vec::new();
    loop {
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let (digits, behind) = rest.split_at(end);
        let ends = behind.is_empty() || behind.starts_with(['_', '-', '.', ' ']);
        // `001init.sql` starts with a number, `2fa.sql` with a word.
        let glued = !is_folder && numbers.is_empty() && digits.len() > 2;
        if digits.is_empty() || !(ends || glued) {
            break;
        }
        numbers.push(number(digits));
        match behind.get(1..) {
            Some(next) if ends => rest = next,
            _ => break,
        }
    }
    (!numbers.is_empty()).then_some(numbers)
}

/// A path cut where its digits start and end, so that `step-2` comes before
/// `step-10`.
fn natural(path: &str) -> Vec<(bool, Number<'_>)> {
    let mut parts = Vec::new();
    let mut rest = path;
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let end = rest.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(rest.len());
        let (part, behind) = rest.split_at(end);
        parts.push((!digits, if digits { number(part) } else { (0, part) }));
        rest = behind;
    }
    parts
}

/// The folders at the end of a path that are steps themselves
/// (`20240101_init/migration.sql`, `2024/V7__x.sql`), and the folder the chain
/// is in.
fn chain_of(path: &str) -> (&str, Vec<&str>) {
    let code = is_code(file_name(path));
    let mut folder = folder_of(path);
    let mut steps = Vec::new();
    while !folder.is_empty() {
        let last = file_name(folder);
        let numbered = last.starts_with(|c: char| c.is_ascii_digit()) || (!code && last.starts_with(['v', 'V']));
        if !numbered || version_of(last, true).is_none() {
            break;
        }
        steps.push(last);
        folder = folder_of(folder);
    }
    steps.reverse();
    (folder, steps)
}

/// The folder that holds the chain of migrations a file belongs to.
pub(super) fn chain_folder(path: &str) -> &str {
    chain_of(path).0
}

/// Where a file stands in its chain when no steps are named.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Rank<'a> {
    /// 0 with a number in front, 1 without one, 2 for Flyway's repeatable
    /// migrations, which run after all others.
    group: u8,
    numbers: Vec<Number<'a>>,
    natural: Vec<(bool, Number<'a>)>,
    path: &'a str,
}

/// True for a file whose name, or that of its folder, says by a number which
/// step it is.
pub(crate) fn is_numbered(path: &str) -> bool {
    rank(path).group == 0
}

fn is_flyway(name: &str) -> bool {
    name.contains("__") && name.starts_with(['V', 'B']) && version_of(name, false).is_some()
}

fn rank(path: &str) -> Rank<'_> {
    let name = file_name(path);
    let stem = name.split('.').next().unwrap_or(name);
    let mut numbers = Vec::new();
    // Flyway looks at the version alone, whatever folder the file is in.
    let written = if is_flyway(name) {
        name.split_once("__").map_or(name, |(version, _)| version)
    } else {
        for folder in chain_of(path).1 {
            numbers.extend(version_of(folder, true).unwrap_or_default());
        }
        // `1.2.0_x.sql` has dots in its number, `1.sql` one behind it.
        let dotted = stem.chars().all(|c| c.is_ascii_digit()) && !stem.is_empty();
        match name.rsplit_once('.') {
            Some((whole, _)) if dotted => whole,
            _ => name,
        }
    };
    numbers.extend(version_of(written, false).unwrap_or_default());
    let group = match numbers.is_empty() {
        false => 0,
        true if name.starts_with("R__") => 2,
        true => 1,
    };
    Rank {
        group,
        numbers,
        natural: natural(path),
        path,
    }
}

/// One file of a chain.
pub(super) struct ChainFile<'a> {
    pub path: &'a str,
    /// What it says, in order.
    pub sites: Vec<&'a SchemaSite>,
    /// True when a number or a step says where the file stands. Without one
    /// the order of the paths is a guess.
    pub placed: bool,
}

impl<'a> ChainFile<'a> {
    pub fn new(path: &'a str, sites: Vec<&'a SchemaSite>) -> ChainFile<'a> {
        ChainFile {
            path,
            sites,
            placed: false,
        }
    }
}

/// Puts the files of one chain into the order they run in: behind the steps
/// they name, and otherwise by [`Rank`]. Steps that name each other in a circle
/// have no order; the second value has one place for each circle.
pub(super) fn in_order(files: Vec<ChainFile<'_>>) -> (Vec<ChainFile<'_>>, Vec<Place>) {
    let mut ranked: Vec<(Rank, ChainFile)> = files.into_iter().map(|f| (rank(f.path), f)).collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0));
    leave_out_baselines(&mut ranked);
    leave_out_replaced(&mut ranked);
    let files: Vec<ChainFile> = ranked
        .into_iter()
        .map(|(rank, mut file)| {
            file.placed = rank.group != 1 || file.sites.iter().any(|s| !s.step.is_empty());
            file
        })
        .collect();
    if files.iter().all(|f| f.sites.iter().all(|s| s.after.is_empty())) {
        return (files, Vec::new());
    }
    let (order, circles) = behind_their_parents(&files);
    let mut files: Vec<Option<ChainFile>> = files.into_iter().map(Some).collect();
    let files = order.into_iter().filter_map(|i| files[i].take()).collect();
    (files, circles)
}

/// A baseline of Flyway (`B5__x.sql`) says in one file what the versions up to
/// its own did. While those are still there it would say it a second time.
fn leave_out_baselines(ranked: &mut Vec<(Rank, ChainFile)>) {
    let is = |path: &str, letter: char| file_name(path).starts_with(letter) && is_flyway(file_name(path));
    let Some(first) = ranked
        .iter()
        .find(|(_, f)| is(f.path, 'V'))
        .map(|(rank, _)| rank.numbers.clone())
    else {
        return;
    };
    ranked.retain(|(rank, f)| !is(f.path, 'B') || rank.numbers < first);
}

/// The steps a file stands for: its own, and those it says it replaces. A
/// reader gives one marker for each of these, behind what the file does.
fn steps_of<'a>(file: &ChainFile<'a>) -> Vec<&'a str> {
    let own = file.sites.iter().map(|s| s.step.as_str()).find(|s| !s.is_empty());
    let mut steps: Vec<&str> = own.into_iter().collect();
    for site in file.sites.iter().filter(|s| is_marker(&s.op)) {
        if !site.step.is_empty() && !steps.contains(&site.step.as_str()) {
            steps.push(&site.step);
        }
    }
    steps
}

/// A migration that replaces others says once more what they did. They stand
/// next to it until somebody deletes them.
fn leave_out_replaced(ranked: &mut Vec<(Rank, ChainFile)>) {
    let steps: Vec<Vec<&str>> = ranked.iter().map(|(_, f)| steps_of(f)).collect();
    if steps.iter().all(|s| s.len() < 2) {
        return;
    }
    let mut files: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, steps) in steps.iter().enumerate() {
        files.entry(steps.first().unwrap_or(&"")).or_default().push(i);
    }
    let replaced_by = |i: usize| {
        let steps = steps[i].iter().skip(1);
        steps
            .filter_map(|s| files.get(s))
            .flatten()
            .copied()
            .filter(move |r| *r != i)
    };
    // Everything a file replaces, also through one that it replaces.
    let all_of = |i: usize| {
        let mut all: HashSet<usize> = HashSet::new();
        let mut open: Vec<usize> = replaced_by(i).collect();
        while let Some(next) = open.pop() {
            if all.insert(next) {
                open.extend(replaced_by(next));
            }
        }
        all
    };
    let all: HashMap<usize, HashSet<usize>> = (0..steps.len())
        .filter(|i| steps[*i].len() > 1)
        .map(|i| (i, all_of(i)))
        .collect();
    let mut left_out = vec![false; steps.len()];
    for (i, replaced) in &all {
        for r in replaced {
            // Two that replace each other: both are read.
            left_out[*r] |= !all.get(r).is_some_and(|back| back.contains(i));
        }
    }
    let mut left_out = left_out.into_iter();
    ranked.retain(|_| !left_out.next().unwrap_or(false));
}

/// The order of the files, as indexes, in which each runs after all it names.
/// Of the files that could run next the first by rank does, so one more head
/// does not move the others.
fn behind_their_parents(files: &[ChainFile]) -> (Vec<usize>, Vec<Place>) {
    let own: Vec<Vec<&str>> = files.iter().map(steps_of).collect();
    // How many files of each step have not run yet, and who waits for it.
    let mut left: HashMap<&str, usize> = HashMap::new();
    for step in own.iter().flatten() {
        *left.entry(step).or_insert(0) += 1;
    }
    let mut waiting: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut missing = vec![0usize; files.len()];
    for (i, f) in files.iter().enumerate() {
        let parents: HashSet<&str> = f
            .sites
            .iter()
            .flat_map(|s| s.after.iter().map(String::as_str))
            .filter(|p| left.contains_key(p) && !own[i].contains(p))
            .collect();
        missing[i] = parents.len();
        for p in parents {
            waiting.entry(p).or_default().push(i);
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> = (0..files.len()).filter(|i| missing[*i] == 0).map(Reverse).collect();
    let mut done = vec![false; files.len()];
    let mut order = Vec::with_capacity(files.len());
    let mut circles = Vec::new();
    let mut first_left = 0;
    while order.len() < files.len() {
        let next = match ready.pop() {
            Some(Reverse(i)) => i,
            None => {
                while done[first_left] {
                    first_left += 1;
                }
                circles.push(Place {
                    file: files[first_left].path.to_string(),
                    line: files[first_left].sites.first().map_or(0, |s| s.line),
                    what: "the order is not known: migrations name each other as the step before".to_string(),
                });
                first_left
            }
        };
        if std::mem::replace(&mut done[next], true) {
            continue;
        }
        order.push(next);
        for step in &own[next] {
            let Some(files_left) = left.get_mut(step) else { continue };
            *files_left -= 1;
            if *files_left > 0 {
                continue;
            }
            for i in waiting.remove(step).unwrap_or_default() {
                missing[i] -= 1;
                if missing[i] == 0 && !done[i] {
                    ready.push(Reverse(i));
                }
            }
        }
    }
    (order, circles)
}
