//! Projects: folders Codex worked in, grouped by repository.
//!
//! Identity (`key_kind`): `git` = the git common dir (a main checkout and all
//! its worktrees, Codex's included, are one project); `folder` = a folder
//! outside git (also a folder that is gone and names no remote); `remote` =
//! folders that are gone, joined by the remote URL their sessions recorded
//! (inferred). A gone folder whose remote matches a git project joins that
//! project (inferred). Gone folders stay listed.

use crate::codex::{self, CodexConfig};
use crate::git::{self, RefEntry, RepoOf, Status, WorktreeEntry};
use crate::sessions::Session;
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
}

impl Project {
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

/// A project being assembled.
struct Draft {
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
/// caller caches it); `sessions` are newest first.
pub(crate) fn build(
    home: &Path,
    sessions: &[Session],
    graphs: &[Graph],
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
    let folders: Vec<String> = hints.keys().cloned().collect();
    let resolved = par_map(&folders, THREADS, |f| resolve_cached(f));

    let mut drafts: Vec<Draft> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut gone: Vec<(String, Option<String>)> = Vec::new();
    for (folder, res) in folders.iter().zip(resolved) {
        let (key, kind, root, git_dir) = match res {
            Resolved::Git(r) => {
                let key = r.common_dir.to_string_lossy().to_string();
                // The main worktree holds `<root>/.git`; others are fixed below.
                let root = if r.common_dir.file_name().is_some_and(|n| n == ".git") {
                    r.common_dir
                        .parent()
                        .map_or_else(|| r.toplevel.clone(), Path::to_path_buf)
                } else {
                    r.toplevel.clone()
                };
                (key, "git", root.to_string_lossy().to_string(), Some(r.toplevel))
            }
            Resolved::Folder(p) => {
                let s = p.to_string_lossy().to_string();
                (s.clone(), "folder", s, None)
            }
            Resolved::Missing => {
                gone.push((folder.clone(), hints.get(folder).cloned().flatten()));
                continue;
            }
        };
        let i = *by_key.entry(key.clone()).or_insert_with(|| {
            drafts.push(Draft {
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
    }

    // Repository facts for every git project, then the status of every worktree.
    let git_drafts: Vec<usize> = (0..drafts.len()).filter(|i| drafts[*i].git_dir.is_some()).collect();
    let facts = par_map(&git_drafts, THREADS, |i| {
        let dir = drafts[*i].git_dir.clone().unwrap_or_default();
        let worktrees = git::run(&dir, &["worktree", "list", "--porcelain", "-z"])
            .map(|b| git::parse_worktrees(&b))
            .unwrap_or_default();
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

    let mut projects = Vec::with_capacity(drafts.len());
    let mut by_folder = HashMap::new();
    for (i, d) in drafts.into_iter().enumerate() {
        let (worktree_entries, refs) = facts_of.remove(&i).unwrap_or_default();
        let worktrees = worktrees_of.remove(&i).unwrap_or_default();
        debug_assert_eq!(worktree_entries.len(), worktrees.len());
        let current_branch = worktrees.first().and_then(|w| w.entry.branch.clone());
        let name = workspaces
            .labels
            .get(&d.root)
            .cloned()
            .unwrap_or_else(|| match d.key_kind {
                "remote" => d.key.rsplit('/').next().unwrap_or(&d.key).to_string(),
                _ => base_name(&d.root),
            });
        let graph = graph_of(graphs, &d.root, &worktrees);
        for f in &d.folders {
            by_folder.insert(f.clone(), projects.len());
        }
        projects.push(Project {
            id: stable_id(&["project", &d.key]),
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
        });
    }
    Snapshot {
        built: Instant::now(),
        projects,
        by_folder,
        config,
    }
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
