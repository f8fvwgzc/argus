//! Projects: folders Codex worked in, grouped by repository.
//!
//! Identity (`key_kind`): `git` = the git common dir (a main checkout and all
//! its worktrees, Codex's included, are one project); `folder` = a folder
//! outside git (also a folder that is gone and names no remote); `remote` =
//! folders that are gone, joined by the remote URL their sessions recorded
//! (inferred). A gone folder whose remote matches a git project joins that
//! project (inferred). Gone folders stay listed.
//!
//! A project the user made ([`Stored`] with `made`) adds its folder to the
//! folders looked at, so it is listed when Codex never worked there. Its
//! stored id wins over the one its folder gives now, and it stays itself when
//! the folder is gone. A stored name and stored services win for any project.
//!
//! Some of them are open ([`crate::stored::entries`]): the ones a person works with. An open
//! project holds what lies in its folder, so the repositories in it are looked for and are in
//! the list as well, also when Codex never worked in them.

use crate::codex::{self, CodexConfig};
use crate::git::{self, RefEntry, RepoOf, Status, WorktreeEntry};
use crate::services::{self, Service};
use crate::sessions::Session;
use crate::stored::{self, Stored};
use crate::util::{base_name, canonical, par_map};
use crate::Graph;
use argus_core::stable_id;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Git calls run at once while a snapshot is built.
pub(crate) const THREADS: usize = 8;

/// A worktree of a project, with its status.
#[derive(Debug, Clone)]
pub(crate) struct Worktree {
    pub entry: WorktreeEntry,
    pub missing: bool,
    pub status: Option<Status>,
}

impl Worktree {
    pub(crate) fn dirty(&self) -> i64 {
        self.status.as_ref().map_or(0, |s| s.changed.len() as i64)
    }
}

/// One project as of a snapshot.
#[derive(Debug, Clone)]
pub(crate) struct Project {
    pub id: String,
    pub key_kind: &'static str,
    pub name: String,
    pub root: String,
    pub missing: bool,
    pub remote_url: Option<String>,
    /// (branch, ref to compare with), e.g. (`main`, `origin/main`).
    pub default: Option<(String, String)>,
    pub current_branch: Option<String>,
    pub worktrees: Vec<Worktree>,
    pub refs: Vec<RefEntry>,
    pub graph: Option<Graph>,
    /// Its services: the stored list, else what [`services::find`] found.
    pub services: Vec<Service>,
    /// The user made it: it has a stored record of its own.
    pub made: bool,
    /// It is open: one of those the user works with.
    pub opened: bool,
    /// Of an open project, the ids of what belongs to it: its own, and those of the projects
    /// in its folder. Empty for any other one.
    pub holds: Vec<String>,
}

impl Project {
    /// The path of the service that the folder `cwd` is in, "" when it is in
    /// none (the root, a folder beside the services, another place).
    /// `worktree` is the checkout `cwd` is in, when the caller knows it.
    pub(crate) fn service_of(&self, cwd: &str, worktree: Option<&Worktree>) -> String {
        if self.services.is_empty() || cwd.is_empty() {
            return String::new();
        }
        let worktree = worktree.or_else(|| self.worktree_of(cwd));
        let base = worktree.map_or(self.root.as_str(), |w| w.entry.path.as_str());
        let cwd = canonical(Path::new(cwd));
        cwd.strip_prefix(canonical(Path::new(base)))
            .map(|rel| services::holding(&self.services, rel))
            .unwrap_or_default()
    }

    /// The worktree whose path is `path` (as given or with links resolved).
    pub(crate) fn worktree(&self, path: &str) -> Option<&Worktree> {
        let wanted = path.trim_end_matches('/');
        let wanted_canon = canonical(Path::new(wanted));
        self.worktrees.iter().find(|w| {
            let p = w.entry.path.trim_end_matches('/');
            p == wanted || canonical(Path::new(p)) == wanted_canon
        })
    }

    /// The worktree a session folder is in (the longest path that holds it).
    pub(crate) fn worktree_of(&self, cwd: &str) -> Option<&Worktree> {
        let cwd = canonical(Path::new(cwd));
        self.worktrees
            .iter()
            .filter(|w| !w.missing)
            .map(|w| (w, canonical(Path::new(&w.entry.path))))
            .filter(|(_, p)| cwd.starts_with(p))
            .max_by_key(|(_, p)| p.as_os_str().len())
            .map(|(w, _)| w)
    }
}

/// Projects and which folder belongs to which, built at most every few seconds.
#[derive(Debug, Clone)]
pub(crate) struct Snapshot {
    pub built: Instant,
    pub projects: Vec<Project>,
    /// Session folder (as recorded) -> index in `projects`.
    pub by_folder: HashMap<String, usize>,
    /// The folders outside git: the list is over when one of them has a repository.
    pub plain: Vec<PathBuf>,
    pub config: CodexConfig,
}

impl Snapshot {
    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// The project a session belongs to.
    pub(crate) fn project_of(&self, session: &Session) -> Option<&Project> {
        self.by_folder
            .get(&session.summary.cwd)
            .and_then(|i| self.projects.get(*i))
    }
}

/// How a folder resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resolved {
    Git(RepoOf),
    Folder(PathBuf),
    Missing,
}

/// Resolve a folder (no cache).
pub(crate) fn resolve(folder: &str) -> Resolved {
    let path = Path::new(folder);
    if !path.is_dir() {
        return Resolved::Missing;
    }
    match git::repo_of(path) {
        Some(r) => Resolved::Git(r),
        None => Resolved::Folder(canonical(path)),
    }
}

/// What a folder that exists is a project by: (key, kind, root, a folder to
/// run git in). The root of a repository is its main checkout as far as the
/// common dir tells; [`build`] asks git for the rest.
pub(crate) fn identity(res: Resolved) -> Option<(String, &'static str, String, Option<PathBuf>)> {
    match res {
        Resolved::Git(r) => {
            let key = r.common_dir.to_string_lossy().to_string();
            // The main worktree holds `<root>/.git`; others are fixed in `build`.
            let root = if r.common_dir.file_name().is_some_and(|n| n == ".git") {
                r.common_dir
                    .parent()
                    .map_or_else(|| r.toplevel.clone(), Path::to_path_buf)
            } else {
                r.toplevel.clone()
            };
            Some((key, "git", root.to_string_lossy().to_string(), Some(r.toplevel)))
        }
        Resolved::Folder(p) => {
            let s = p.to_string_lossy().to_string();
            Some((s.clone(), "folder", s, None))
        }
        Resolved::Missing => None,
    }
}

/// The id a project with `key` has when nothing is stored of it.
pub(crate) fn id_of(key: &str) -> String {
    stable_id(&["project", key])
}

/// A project being assembled.
struct Draft {
    /// The stored id of a project the user made; else the key gives it.
    id: Option<String>,
    key: String,
    key_kind: &'static str,
    root: String,
    missing: bool,
    /// A folder inside the repository to run git in.
    git_dir: Option<PathBuf>,
    remote_url: Option<String>,
    folders: Vec<String>,
}

/// Build a snapshot. `resolve_cached` maps a folder to its resolution (the
/// caller caches it); `sessions` are newest first; `records` are what the user
/// made or named.
pub(crate) fn build(
    home: &Path,
    sessions: &[Session],
    graphs: &[Graph],
    records: &[Stored],
    resolve_cached: &(dyn Fn(&str) -> Resolved + Sync),
) -> Snapshot {
    let config = codex::read_config(home);
    let workspaces = codex::read_workspaces(home);
    // Candidate folders, each with the newest remote URL a session there recorded.
    let mut hints: BTreeMap<String, Option<String>> = BTreeMap::new();
    for s in sessions {
        let cwd = &s.summary.cwd;
        if cwd.is_empty() {
            continue;
        }
        let entry = hints.entry(cwd.clone()).or_insert(None);
        if entry.is_none() {
            *entry = s.summary.repo_url.clone();
        }
    }
    for folder in config
        .folders
        .iter()
        .chain(workspaces.roots.iter())
        .cloned()
        .chain(graphs.iter().map(|g| g.root.to_string_lossy().to_string()))
    {
        hints.entry(folder).or_insert(None);
    }
    // The folder of each project the user made, with the first that names it.
    let mut made: HashMap<&str, &Stored> = HashMap::new();
    // One that was removed and whose folder is gone is nobody's business any more.
    let there = |s: &&Stored| s.listed != Some(false) || Path::new(&s.root).is_dir();
    for s in records.iter().filter(|s| s.made && !s.root.is_empty()).filter(there) {
        hints.entry(s.root.clone()).or_insert(None);
        made.entry(s.root.as_str()).or_insert(s);
    }
    // And the repositories in the folder of each open one.
    let own = std::env::home_dir();
    let entries: Vec<(&Stored, Vec<String>)> = stored::entries(records, own.as_deref())
        .into_iter()
        .map(|s| (s, repositories_in(&s.root, own.as_deref())))
        .collect();
    for folder in entries.iter().flat_map(|(_, found)| found) {
        hints.entry(folder.clone()).or_insert(None);
    }
    let folders: Vec<String> = hints.keys().cloned().collect();
    let resolved = par_map(&folders, THREADS, |f| resolve_cached(f));

    let mut drafts: Vec<Draft> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut gone: Vec<(String, Option<String>)> = Vec::new();
    for (folder, res) in folders.iter().zip(resolved) {
        let mine = made.get(folder.as_str());
        let Some((key, kind, root, git_dir)) = identity(res) else {
            let Some(mine) = mine else {
                gone.push((folder.clone(), hints.get(folder).cloned().flatten()));
                continue;
            };
            // A project the user made stays itself when its folder is gone: it
            // joins no other by a remote, and keeps its id.
            let i = *by_key.entry(format!("made:{}", mine.id)).or_insert_with(|| {
                drafts.push(Draft {
                    id: Some(mine.id.clone()),
                    key: folder.clone(),
                    key_kind: "folder",
                    root: folder.clone(),
                    missing: true,
                    git_dir: None,
                    remote_url: None,
                    folders: Vec::new(),
                });
                drafts.len() - 1
            });
            drafts[i].folders.push(folder.clone());
            continue;
        };
        let i = *by_key.entry(key.clone()).or_insert_with(|| {
            drafts.push(Draft {
                id: None,
                key,
                key_kind: kind,
                root,
                missing: false,
                git_dir,
                remote_url: None,
                folders: Vec::new(),
            });
            drafts.len() - 1
        });
        drafts[i].folders.push(folder.clone());
        // The stored id wins over the one the folder gives now (it became a
        // repository, say): issues and chats are kept under the stored one.
        if let Some(mine) = mine.filter(|_| drafts[i].id.is_none()) {
            drafts[i].id = Some(mine.id.clone());
        }
    }

    // Repository facts for every git project, then the status of every worktree.
    let git_drafts: Vec<usize> = (0..drafts.len()).filter(|i| drafts[*i].git_dir.is_some()).collect();
    let facts = par_map(&git_drafts, THREADS, |i| {
        let dir = drafts[*i].git_dir.clone().unwrap_or_default();
        let worktrees = git::run(&dir, &["worktree", "list", "--porcelain", "-z"])
            .map(|b| git::parse_worktrees(&b))
            .unwrap_or_default();
        // Those in which the agents of other members work are no work of this user's.
        let own = |tree: &WorktreeEntry| !crate::place::is_hidden(Path::new(&tree.path));
        let worktrees: Vec<WorktreeEntry> = worktrees.into_iter().filter(own).collect();
        (worktrees, git::refs(&dir), git::origin_url(&dir))
    });
    let mut facts_of: HashMap<usize, (Vec<WorktreeEntry>, Vec<RefEntry>)> = HashMap::new();
    for (i, (worktrees, refs, url)) in git_drafts.iter().zip(facts) {
        let d = &mut drafts[*i];
        if let Some(main) = worktrees.first().filter(|w| !w.bare) {
            d.root = main.path.clone();
        }
        d.remote_url = url;
        facts_of.insert(*i, (worktrees, refs));
    }
    let all_worktrees: Vec<(usize, WorktreeEntry)> = facts_of
        .iter()
        .flat_map(|(i, (wts, _))| wts.iter().map(move |w| (*i, w.clone())))
        .collect();
    let statuses = par_map(&all_worktrees, THREADS, |(_, w)| {
        let gone = w.prunable || !Path::new(&w.path).is_dir();
        if gone || w.bare {
            (gone, None)
        } else {
            (false, git::status(Path::new(&w.path)))
        }
    });
    let mut worktrees_of: HashMap<usize, Vec<Worktree>> = HashMap::new();
    for ((i, entry), (missing, status)) in all_worktrees.into_iter().zip(statuses) {
        worktrees_of
            .entry(i)
            .or_default()
            .push(Worktree { entry, missing, status });
    }

    // Gone folders: join a git project with the same remote (inferred), else
    // one project per remote, else one per folder.
    let remote_of: HashMap<String, usize> = drafts
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.remote_url.as_ref().map(|u| (git::normalize_remote(u), i)))
        .collect();
    for (folder, url) in gone {
        let norm = url.as_deref().map(git::normalize_remote);
        if let Some(i) = norm.as_ref().and_then(|n| remote_of.get(n)) {
            drafts[*i].folders.push(folder);
            continue;
        }
        let (key, kind) = match &norm {
            Some(n) => (n.clone(), "remote"),
            None => (folder.clone(), "folder"),
        };
        let i = *by_key.entry(format!("{kind}:{key}")).or_insert_with(|| {
            drafts.push(Draft {
                id: None,
                key,
                key_kind: kind,
                root: folder.clone(),
                missing: true,
                git_dir: None,
                remote_url: url.clone(),
                folders: Vec::new(),
            });
            drafts.len() - 1
        });
        drafts[i].folders.push(folder);
    }

    let mut projects: Vec<Project> = Vec::with_capacity(drafts.len());
    let mut by_folder = HashMap::new();
    // The stored services of each project, `None` where they are to be found.
    let mut kept: Vec<Option<Vec<Service>>> = Vec::with_capacity(drafts.len());
    for (i, d) in drafts.into_iter().enumerate() {
        let (worktree_entries, refs) = facts_of.remove(&i).unwrap_or_default();
        let worktrees = worktrees_of.remove(&i).unwrap_or_default();
        debug_assert_eq!(worktree_entries.len(), worktrees.len());
        let current_branch = worktrees.first().and_then(|w| w.entry.branch.clone());
        let id = d.id.clone().unwrap_or_else(|| id_of(&d.key));
        let record = records.iter().find(|s| s.id == id);
        let name = record
            .map(|s| s.name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| workspaces.labels.get(&d.root).cloned())
            .unwrap_or_else(|| match d.key_kind {
                "remote" => d.key.rsplit('/').next().unwrap_or(&d.key).to_string(),
                _ => base_name(&d.root),
            });
        let graph = graph_of(graphs, &d.root, &worktrees);
        for f in &d.folders {
            by_folder.insert(f.clone(), projects.len());
        }
        kept.push(record.and_then(|s| s.services.clone()));
        projects.push(Project {
            id,
            key_kind: d.key_kind,
            name,
            root: d.root,
            missing: d.missing,
            remote_url: d.remote_url,
            default: git::default_branch(&refs),
            current_branch,
            worktrees,
            refs,
            graph,
            services: Vec::new(),
            made: record.is_some_and(|s| s.made),
            opened: false,
            holds: Vec::new(),
        });
    }
    for (record, found) in &entries {
        let by_id = projects.iter().position(|p| p.id == record.id);
        let Some(at) = by_id.or_else(|| by_folder.get(&record.root).copied()) else {
            continue;
        };
        let found: Vec<usize> = found.iter().filter_map(|f| by_folder.get(f).copied()).collect();
        let held = held_by(&projects, at, &found, own.as_deref());
        let open = &mut projects[at];
        open.opened = true;
        // One that a repository around it hides is a part of that one meanwhile.
        for id in std::iter::once(open.id.clone()).chain(held).chain([record.id.clone()]) {
            if !open.holds.contains(&id) {
                open.holds.push(id);
            }
        }
    }
    // Each project's services: what is stored, else what its folder shows.
    let places: Vec<(Option<Vec<Service>>, &Project)> = kept.into_iter().zip(&projects).collect();
    let found = par_map(&places, THREADS, |(kept, p)| match kept {
        Some(list) => {
            let own = list.iter().filter(|s| !services::is_apart(Path::new(&p.root), &s.path));
            own.take(services::SERVICES_MAX).cloned().collect()
        }
        None if p.missing => Vec::new(),
        None => services::find(Path::new(&p.root)),
    });
    drop(places);
    for (p, services) in projects.iter_mut().zip(found) {
        p.services = services;
    }
    // One with a repository that git does not open stays as it is.
    let plain = projects.iter().filter(|p| p.key_kind == "folder" && !p.missing);
    let plain = plain
        .map(|p| PathBuf::from(&p.root))
        .filter(|root| !crate::setup::git_near(root));
    Snapshot {
        built: Instant::now(),
        plain: plain.collect(),
        projects,
        by_folder,
        config,
    }
}

/// The folders of the repositories in the folder `root` of an open project. In a repository
/// only other clones are meant: what has its `.git` elsewhere is a part of it.
fn repositories_in(root: &str, home: Option<&Path>) -> Vec<String> {
    let root = canonical(Path::new(root));
    let is_one = root.join(".git").exists();
    let found = crate::setup::inside(&root, home).into_iter();
    let found = found.filter(|one| !is_one || one.root.join(".git").is_dir());
    found.map(|one| one.root.to_string_lossy().into_owned()).collect()
}

/// The ids of the projects that belong to the open project at `at`, by their folders: those at
/// `found`, and every other one that lies in its folder.
fn held_by(projects: &[Project], at: usize, found: &[usize], home: Option<&Path>) -> Vec<String> {
    let open = &projects[at];
    let root = Path::new(&open.root);
    if open.missing || crate::setup::is_wide(root, home) {
        return Vec::new();
    }
    let lies_in = |p: &Project| crate::setup::is_part(Path::new(&p.root), root, home);
    let mut held: Vec<&Project> = projects
        .iter()
        .enumerate()
        .filter(|(i, p)| *i != at && !p.missing && (found.contains(i) || lies_in(p)))
        .map(|(_, p)| p)
        .collect();
    held.sort_by(|a, b| a.root.cmp(&b.root));
    held.into_iter().map(|p| p.id.clone()).collect()
}

/// The graph the daemon keeps for a project: the one of its root, else one
/// inside the root or one of its worktrees (the largest).
fn graph_of(graphs: &[Graph], root: &str, worktrees: &[Worktree]) -> Option<Graph> {
    let root_canon = canonical(Path::new(root));
    if let Some(g) = graphs.iter().find(|g| canonical(&g.root) == root_canon) {
        return Some(g.clone());
    }
    let places: Vec<PathBuf> = std::iter::once(root_canon)
        .chain(worktrees.iter().map(|w| canonical(Path::new(&w.entry.path))))
        .collect();
    graphs
        .iter()
        .filter(|g| {
            let r = canonical(&g.root);
            places.iter().any(|p| r.starts_with(p))
        })
        .max_by_key(|g| g.symbols)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_matches_root_then_inside() {
        let g = |root: &str, symbols: i64| Graph {
            root: PathBuf::from(root),
            files: 1,
            symbols,
        };
        let graphs = vec![g("/nope/x", 1), g("/r/sub", 5), g("/r/other", 9)];
        assert_eq!(graph_of(&graphs, "/r", &[]).map(|g| g.symbols), Some(9));
        let graphs = vec![g("/r/sub", 5), g("/r", 2)];
        assert_eq!(graph_of(&graphs, "/r", &[]).map(|g| g.symbols), Some(2));
        assert_eq!(graph_of(&graphs, "/elsewhere", &[]), None);
    }
}
