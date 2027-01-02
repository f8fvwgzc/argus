//! Which projects there are for the user, and what of them is looked at (DESIGN.md section 2).
//!
//! A project is a folder the user opened. What lies in it belongs to it: the repositories in the
//! folder, and under each of them its services. The engine lists every folder Codex worked in as
//! well; those are known, and nobody has to see them ([`Known::open`], [`Known::listed`]).
//!
//! The sidebar chooses WHERE: all projects, one, a repository in it, or a service. That choice is
//! a [`Scope`], and every list of the app asks it whether a row is shown. An issue is about a
//! folder, so it is shown while its folder and the chosen one lie in each other: an issue about
//! the whole project never disappears because a part of it is chosen.

use gpui::SharedString;

use crate::api::board::Issue;
use crate::api::projects::{Project, Service};

/// The projects as the engine lists them, asked how they belong together.
#[derive(Debug, Clone, Copy)]
pub struct Known<'a>(pub &'a [Project]);

impl<'a> Known<'a> {
    pub fn get(self, id: &str) -> Option<&'a Project> {
        self.0.iter().find(|project| project.id == id)
    }

    /// The projects the user works with, by their names: a row of the sidebar stays where it is
    /// while the work goes from one to the other.
    pub fn open(self) -> Vec<&'a Project> {
        let mut open: Vec<&Project> = self.0.iter().filter(|project| project.is_open()).collect();
        open.sort_by_cached_key(|project| (project.name.to_lowercase(), project.root.clone()));
        open
    }

    /// The open project that has `id` in its folder, or is it. Of two that lie in each other, the
    /// inner one, whatever was worked in last.
    pub fn holder(self, id: &str) -> Option<&'a Project> {
        let open = || self.0.iter().filter(|project| project.is_open());
        let own = open().find(|project| project.id == id);
        own.or_else(|| {
            let around = open().filter(|project| project.holds.iter().any(|held| held == id));
            around.max_by_key(|project| project.root.len())
        })
    }

    /// How many sessions run or wait in all projects, each counted once: the numbers of an open
    /// project have those of what lies in its folder.
    pub fn live(self) -> i64 {
        let has = |open: &Project, one: &Project| open.is_open() && open.id != one.id && open.holds.contains(&one.id);
        let counted = self.0.iter().filter(|one| !self.0.iter().any(|open| has(open, one)));
        counted.map(|one| one.running + one.waiting).sum()
    }

    /// What lies in the folder of a project, without the project itself, by its path.
    pub fn inside(self, project: &Project) -> Vec<&'a Project> {
        let held = project.holds.iter().filter(|id| **id != project.id);
        held.filter_map(|id| self.get(id)).collect()
    }

    /// The open projects and what lies in them, each once: where the user can work.
    pub fn listed(self) -> Vec<&'a Project> {
        let mut listed: Vec<&Project> = Vec::new();
        for project in self.open() {
            let all = std::iter::once(project).chain(self.inside(project));
            for one in all {
                if !listed.iter().any(|other| other.id == one.id) {
                    listed.push(one);
                }
            }
        }
        listed
    }

    /// Folders Codex worked in that a person could open as a project: there, in no open project,
    /// and not one that a program made for itself. The one that was worked in last comes first.
    pub fn to_open(self) -> Vec<&'a Project> {
        let free = |project: &&Project| {
            !project.is_open()
                && !project.missing
                && !is_of_a_program(&project.root)
                && self.holder(&project.id).is_none()
        };
        let mut free: Vec<&Project> = self.0.iter().filter(free).collect();
        free.sort_by_key(|project| std::cmp::Reverse(project.last_activity));
        free
    }

    /// The repository that the pages of git show for a project: the chosen one; else the project
    /// itself when it is one; else the repository in it that was worked in last.
    pub fn repository(self, project: &'a Project, chosen: Option<&str>) -> &'a Project {
        let inside = self.inside(project);
        let named = chosen.and_then(|id| inside.iter().find(|one| one.id == id));
        if let Some(named) = named {
            return named;
        }
        if project.is_repository() {
            return project;
        }
        let repositories = inside.into_iter().filter(|one| one.is_repository());
        repositories
            .min_by_key(|one| std::cmp::Reverse(one.last_activity))
            .unwrap_or(project)
    }

    /// What is looked at: a project (`None`: all), a repository in it, a service of either.
    pub fn scope(self, project: Option<&str>, repository: Option<&str>, service: Option<&str>) -> Scope {
        let Some(id) = project else {
            return Scope::default();
        };
        let own = self.get(id);
        let mut holds = vec![id.to_string()];
        holds.extend(
            own.into_iter()
                .flat_map(|own| own.holds.iter().filter(|held| *held != id).cloned()),
        );
        let repository = repository.filter(|chosen| holds.iter().any(|held| held == chosen));
        let root = match repository {
            Some(repository) => self.get(repository).map(|one| one.root.as_str()),
            None => own.map(|own| own.root.as_str()),
        };
        let service = service.filter(|path| !path.is_empty());
        let folder = match (root, service) {
            (Some(root), Some(service)) => Some(joined(root, service)),
            (Some(root), None) if repository.is_some() => Some(root.to_string()),
            _ => None,
        };
        let roots = holds.iter().filter_map(|held| {
            let root = self.get(held)?.root.clone();
            Some((held.clone(), root))
        });
        Scope {
            project: Some(id.to_string()),
            repository: repository.map(str::to_string),
            roots: roots.collect(),
            holds,
            folder,
        }
    }
}

impl<'a> Known<'a> {
    /// The parts of a project that an issue can be about: its services; and with each repository
    /// in its folder, that one and its services. Their paths begin at the folder of the project.
    pub fn parts(self, project: &Project) -> Vec<Service> {
        let mut parts = project.services.clone();
        for held in self.inside(project).into_iter().filter(|one| one.is_repository()) {
            let Some(path) = within(&held.root, &project.root) else {
                continue;
            };
            parts.push(Service {
                name: held.name.clone(),
                path: path.to_string(),
            });
            parts.extend(held.services.iter().map(|service| Service {
                name: format!("{} / {}", held.name, service.name),
                path: joined(path, &service.path),
            }));
        }
        parts
    }

    /// The parts an issue can be about: those of its project. Once its work has begun, only the
    /// ones of the repository it is in.
    pub fn parts_for(self, issue: &Issue) -> Vec<Service> {
        let Some(project) = self.get(&issue.project_id) else {
            return Vec::new();
        };
        let mut parts = self.parts(project);
        let begun = self.get(&issue.repository).filter(|_| issue.has_worktree());
        if let Some(place) = begun.and_then(|held| within(&held.root, &project.root)) {
            parts.retain(|part| lies_in(&part.path, place));
        }
        parts
    }

    /// The name of the part of the open project that an issue is about; `None`: the whole project.
    /// An issue from the time when a repository in it was a project of its own is about that one.
    pub fn about(self, issue: &Issue) -> Option<String> {
        let own = self.get(&issue.project_id);
        let is_held = |own: &&Project| self.holder(&own.id).is_some_and(|holder| holder.id != own.id);
        let held = own.filter(is_held).map(|own| own.name.as_str());
        if issue.service.is_empty() {
            let repository = Some(&issue.repository).filter(|id| !id.is_empty() && **id != issue.project_id);
            let repository = repository.and_then(|id| self.get(id)).map(|one| one.name.as_str());
            return repository.or(held).map(str::to_string);
        }
        let parts = own.map(|own| self.parts(own)).unwrap_or_default();
        let named = parts.into_iter().find(|part| part.path == issue.service);
        let name = named.map_or_else(|| issue.service.clone(), |part| part.name);
        Some(match held {
            Some(held) => format!("{held} / {name}"),
            None => name,
        })
    }

    /// The name of a project, with that of the project it lies in before it: for a list that
    /// has both.
    pub fn full_name(self, project: &Project) -> String {
        match self.holder(&project.id).filter(|holder| holder.id != project.id) {
            Some(holder) => format!("{} / {}", holder.name, project.name),
            None => project.name.clone(),
        }
    }
}

/// The path of `inner` from `outer`, which it lies in; `None`: it does not, or is the same.
fn within<'p>(inner: &'p str, outer: &str) -> Option<&'p str> {
    let rest = inner.strip_prefix(outer.trim_end_matches('/'))?;
    rest.strip_prefix('/').filter(|rest| !rest.is_empty())
}

/// A folder that a program made for itself: a worktree of an agent, or a place for temporary
/// files. Nobody opened it, and it is gone again soon.
fn is_of_a_program(root: &str) -> bool {
    let hidden = [".codex", ".claude", ".argus", ".lge", ".cursor"];
    root.split('/').any(|part| hidden.contains(&part))
        || ["/private/tmp/", "/tmp/", "/private/var/", "/var/folders/"]
            .iter()
            .any(|place| root.starts_with(place))
}

fn joined(root: &str, path: &str) -> String {
    format!("{}/{path}", root.trim_end_matches('/'))
}

/// `inner` is `outer`, or lies in it.
pub fn lies_in(inner: &str, outer: &str) -> bool {
    let rest = inner.strip_prefix(outer.trim_end_matches('/'));
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What of the projects is looked at. The default is everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    /// The open project; `None`: all of them.
    project: Option<String>,
    /// The repository of it that is chosen.
    repository: Option<String>,
    /// The project and what lies in its folder, the project first.
    holds: Vec<String>,
    /// The folders of those.
    roots: Vec<(String, String)>,
    /// The folder of the chosen repository or service; `None`: the whole project.
    folder: Option<String>,
}

impl Scope {
    /// Only the project `id`, whatever lies in its folder.
    pub fn of(id: &str) -> Scope {
        Scope {
            project: Some(id.to_string()),
            holds: vec![id.to_string()],
            ..Default::default()
        }
    }

    /// One repository alone: its rows need not say which one they are of.
    pub fn is_one(&self) -> bool {
        self.repository.is_some() || (self.project.is_some() && self.holds.len() == 1)
    }

    /// The ids of what is shown, as the engine is asked for them; `None`: everything.
    pub fn asked(&self) -> Option<String> {
        self.project.as_ref()?;
        Some(match &self.repository {
            Some(repository) => repository.clone(),
            None => self.holds.join(","),
        })
    }

    /// What a new issue is about while a part of the project is chosen: its folder, from that of
    /// the project.
    pub fn about(&self) -> Option<String> {
        let (_, root) = self.roots.first()?;
        within(self.folder.as_deref()?, root).map(str::to_string)
    }

    /// All projects.
    pub fn is_all(&self) -> bool {
        self.project.is_none()
    }

    /// A part of the project is chosen: a repository or a service.
    pub fn is_narrow(&self) -> bool {
        self.folder.is_some()
    }

    /// Something of the project `id` is shown: a chat, a session, a review, a context.
    pub fn takes(&self, id: &str) -> bool {
        match (&self.project, &self.repository) {
            (None, _) => true,
            (Some(_), Some(repository)) => repository == id,
            (Some(_), None) => self.has(id),
        }
    }

    /// `id` is the project or lies in its folder, whatever part of it is chosen.
    pub fn has(&self, id: &str) -> bool {
        self.project.is_none() || self.holds.iter().any(|held| held == id)
    }

    /// An issue of the project itself, which has the columns of its board. One of a repository in
    /// it has the columns of its own, from the time when it was a project of its own.
    pub fn owns(&self, id: &str) -> bool {
        self.project.as_deref().is_none_or(|project| project == id)
    }

    /// The issue is on the board.
    pub fn shows(&self, issue: &Issue) -> bool {
        self.has(&issue.project_id)
            && self.folder.as_deref().is_none_or(|chosen| {
                let about = self.folder_of(issue);
                about.is_some_and(|about| lies_in(&about, chosen) || lies_in(chosen, &about))
            })
    }

    /// How many open issues are on the board.
    pub fn open_issues(&self, issues: &[Issue]) -> usize {
        issues
            .iter()
            .filter(|issue| issue.is_open() && self.shows(issue))
            .count()
    }

    /// The folder an issue is about: its service, else the repository its work is in, else its
    /// project.
    fn folder_of(&self, issue: &Issue) -> Option<String> {
        let root = |id: &str| self.roots.iter().find(|(of, _)| of == id).map(|(_, root)| root.clone());
        let own = root(&issue.project_id);
        if !issue.service.is_empty() {
            return own.map(|own| joined(&own, &issue.service));
        }
        root(&issue.repository).or(own)
    }

    /// How many open issues are shown when a folder of the project is chosen, for the number of its
    /// row: a click on the row shows as many.
    pub fn open_in(&self, issues: &[Issue], folder: &str) -> usize {
        let chosen = Scope {
            folder: Some(folder.to_string()),
            ..self.clone()
        };
        chosen.open_issues(issues)
    }

    /// The name the whole project is compared by: for what is kept per choice.
    pub fn key(&self) -> SharedString {
        let parts = [self.project.as_deref(), self.folder.as_deref()];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ").into()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A folder with two repositories, one of them with services; a repository of its own; and
    /// what Codex left behind.
    pub(crate) fn projects() -> Vec<Project> {
        let one = |id: &str, root: &str, kind: &str, opened: bool, holds: &[&str]| Project {
            id: id.into(),
            name: root.rsplit('/').next().unwrap().into(),
            root: root.into(),
            key_kind: kind.into(),
            opened: Some(opened),
            holds: holds.iter().map(|id| id.to_string()).collect(),
            ..Default::default()
        };
        vec![
            one("site", "/src/site", "git", true, &["site"]),
            one("work", "/src/Work", "folder", true, &["work", "api", "web"]),
            one("api", "/src/Work/api", "git", false, &[]),
            one("web", "/src/Work/web", "git", false, &[]),
            one("tree", "/Users/sam/.codex/worktrees/77/api", "git", false, &[]),
            one("temp", "/private/tmp/try", "folder", false, &[]),
            one("old", "/src/old", "git", false, &[]),
        ]
    }

    fn issue(project: &str, repository: &str, service: &str) -> Issue {
        Issue {
            project_id: project.into(),
            repository: repository.into(),
            service: service.into(),
            status: "in_progress".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_list_has_what_the_user_opened_and_what_lies_in_it() {
        let all = projects();
        let ids = |list: Vec<&Project>| list.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(Known(&all).open()), ["site", "work"]);
        assert_eq!(ids(Known(&all).listed()), ["site", "work", "api", "web"]);
        // Worktrees of a program and temporary folders are not offered either.
        assert_eq!(ids(Known(&all).to_open()), ["old"]);
        assert_eq!(Known(&all).holder("web").unwrap().id, "work");
        assert_eq!(Known(&all).holder("site").unwrap().id, "site");
        assert!(Known(&all).holder("old").is_none());
        // An older engine does not say which ones are open: every one is listed, as before.
        let older: Vec<Project> = all
            .iter()
            .cloned()
            .map(|p| Project {
                opened: None,
                holds: Vec::new(),
                ..p
            })
            .collect();
        assert_eq!(Known(&older).open().len(), 7);
        assert!(Known(&older).to_open().is_empty());
    }

    /// The fault of 0.10.4: work started on an issue of a folder, and the folder's board was
    /// empty.
    #[test]
    fn an_issue_stays_on_the_board_of_its_folder_while_its_work_is_in_a_repository() {
        let all = projects();
        let works = issue("work", "web", "");
        let scope = |repository, service| Known(&all).scope(Some("work"), repository, service);
        assert!(scope(None, None).shows(&works));
        assert!(scope(Some("web"), None).shows(&works));
        assert!(
            scope(Some("web"), Some("apps/admin")).shows(&works),
            "it is about all of web"
        );
        assert!(!scope(Some("api"), None).shows(&works));
        // An Argus before 0.10.5 gave it to the repository: it is on the folder's board again.
        assert!(scope(None, None).shows(&issue("web", "", "")));
        // One about the whole folder is seen from everywhere in it.
        let whole = issue("work", "", "");
        for (repository, service) in [(None, None), (Some("api"), None), (Some("web"), Some("apps/admin"))] {
            assert!(scope(repository, service).shows(&whole));
        }
        assert!(!scope(None, None).shows(&issue("site", "", "")));
        assert!(
            Scope::default().shows(&issue("site", "", "")),
            "all projects show everything"
        );
    }

    #[test]
    fn a_service_shows_what_is_about_it_and_about_what_it_lies_in() {
        let all = projects();
        let scope = Known(&all).scope(Some("site"), None, Some("apps/shop"));
        assert!(scope.is_narrow());
        assert!(scope.shows(&issue("site", "", "apps/shop")));
        assert!(scope.shows(&issue("site", "", "")));
        assert!(
            !scope.shows(&issue("site", "", "apps/shopping")),
            "a name that only begins the same"
        );
        assert!(!scope.shows(&issue("site", "", "apps/docs")));
        // The same folder, named from the folder around the repository and from the repository.
        let web = Known(&all).scope(Some("work"), Some("web"), Some("apps/admin"));
        assert!(web.shows(&issue("work", "web", "web/apps/admin")));
        assert!(web.shows(&issue("web", "", "apps/admin")));
        assert!(!web.shows(&issue("work", "web", "web/apps/shop")));
    }

    #[test]
    fn a_new_issue_is_about_the_part_that_is_chosen() {
        let all = projects();
        let about = |project, repository, service| Known(&all).scope(Some(project), repository, service).about();
        assert_eq!(about("work", None, None), None);
        assert_eq!(about("work", Some("web"), None).as_deref(), Some("web"));
        assert_eq!(
            about("work", Some("web"), Some("apps/admin")).as_deref(),
            Some("web/apps/admin")
        );
        assert_eq!(about("site", None, Some("apps/shop")).as_deref(), Some("apps/shop"));
        assert_eq!(Scope::default().about(), None);
    }

    #[test]
    fn the_parts_of_a_folder_are_its_repositories_and_their_services() {
        let mut all = projects();
        all[3].services = vec![Service {
            name: "admin".into(),
            path: "apps/admin".into(),
        }];
        let known = Known(&all);
        let parts = known.parts(known.get("work").unwrap());
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|part| (part.name.as_str(), part.path.as_str()))
            .collect();
        assert_eq!(
            parts,
            [("api", "api"), ("web", "web"), ("web / admin", "web/apps/admin")]
        );
        let paths = |issue: &Issue| -> Vec<String> {
            let parts = known.parts_for(issue).into_iter();
            parts.map(|part| part.path).collect()
        };
        let mut begun = issue("work", "web", "");
        assert_eq!(
            paths(&begun),
            ["api", "web", "web/apps/admin"],
            "any of them may be meant"
        );
        begun.worktree = Some("/work/.trees/1".into());
        assert_eq!(paths(&begun), ["web", "web/apps/admin"], "the work is in web by now");
        assert_eq!(
            known.about(&issue("work", "web", "web/apps/admin")).as_deref(),
            Some("web / admin")
        );
        assert_eq!(known.about(&issue("work", "web", "")).as_deref(), Some("web"));
        assert_eq!(known.about(&issue("work", "", "gone")).as_deref(), Some("gone"));
        assert_eq!(known.about(&issue("work", "", "")), None);
        // From the time when the repository was a project of its own.
        assert_eq!(known.about(&issue("web", "", "")).as_deref(), Some("web"));
        assert_eq!(
            known.about(&issue("web", "", "apps/admin")).as_deref(),
            Some("web / admin")
        );
        assert_eq!(known.about(&issue("site", "", "")), None);
        assert_eq!(known.full_name(known.get("web").unwrap()), "Work / web");
        assert_eq!(known.full_name(known.get("site").unwrap()), "site");
    }

    #[test]
    fn a_chat_or_a_review_is_shown_with_its_project_or_its_repository() {
        let all = projects();
        let whole = Known(&all).scope(Some("work"), None, None);
        assert!(["work", "api", "web"].iter().all(|id| whole.takes(id)));
        assert!(!whole.takes("site") && whole.owns("work") && !whole.owns("web"));
        let web = Known(&all).scope(Some("work"), Some("web"), None);
        assert!(web.takes("web") && !web.takes("api") && !web.takes("work"));
        // A repository that is not in the project any more narrows nothing.
        let gone = Known(&all).scope(Some("work"), Some("old"), None);
        assert!(gone.takes("api") && !gone.is_narrow());
    }

    #[test]
    fn the_number_of_a_row_is_what_a_click_on_it_shows() {
        let all = projects();
        let scope = Known(&all).scope(Some("work"), None, None);
        let done = Issue {
            status: "done".into(),
            ..issue("work", "web", "")
        };
        let issues = [
            issue("work", "web", ""),
            issue("work", "", "web/apps/admin"),
            issue("web", "", "apps/admin"),
            issue("work", "", ""),
            issue("site", "", ""),
            done,
        ];
        assert_eq!(scope.open_in(&issues, "/src/Work"), 4);
        // With the one about the whole folder.
        for (repository, service, count) in [("web", None, 4), ("web", Some("apps/admin"), 4), ("api", None, 1)] {
            let chosen = Known(&all).scope(Some("work"), Some(repository), service);
            let root = format!("/src/Work/{repository}");
            let folder = service.map_or(root.clone(), |service| format!("{root}/{service}"));
            assert_eq!(scope.open_in(&issues, &folder), count, "{folder}");
            assert_eq!(chosen.open_issues(&issues), count, "{folder}");
        }
    }

    /// `/src/Work` is open and has the folder `/src/Work/shop`, which is open as well and has the
    /// repository `/src/Work/shop/api`.
    fn nested() -> Vec<Project> {
        let one = |id: &str, root: &str, holds: &[&str], running: i64| Project {
            id: id.into(),
            root: root.into(),
            opened: Some(!holds.is_empty()),
            holds: holds.iter().map(|id| id.to_string()).collect(),
            running,
            ..Default::default()
        };
        vec![
            one("work", "/src/Work", &["work", "shop", "api"], 3),
            one("shop", "/src/Work/shop", &["shop", "api"], 2),
            one("api", "/src/Work/shop/api", &[], 2),
            one("tried", "/src/tried", &[], 1),
        ]
    }

    #[test]
    fn of_two_projects_in_each_other_the_inner_one_has_a_repository() {
        let mut all = nested();
        for _ in 0..2 {
            let known = Known(&all);
            assert_eq!(known.holder("api").unwrap().id, "shop");
            assert_eq!(known.holder("shop").unwrap().id, "shop");
            assert!(known.holder("tried").is_none());
            // The engine lists the one that was worked in last first.
            all.reverse();
        }
    }

    #[test]
    fn a_session_is_counted_once_for_all_projects() {
        // Three in Work, two of them in its shop; and one in a folder that nobody opened.
        assert_eq!(Known(&nested()).live(), 4);
        // An engine that knows no open projects counts each folder for itself.
        let mut old = nested();
        for one in &mut old {
            (one.opened, one.holds) = (None, vec![one.id.clone()]);
        }
        assert_eq!(Known(&old).live(), 8);
    }

    #[test]
    fn the_pages_of_git_show_the_chosen_repository_or_the_one_worked_in_last() {
        let mut all = projects();
        let (known, work) = (Known(&all), Known(&all).get("work").unwrap());
        assert_eq!(known.repository(work, None).id, "api", "the folder itself is none");
        assert_eq!(known.repository(work, Some("web")).id, "web");
        assert_eq!(known.repository(work, Some("old")).id, "api");
        let site = known.get("site").unwrap();
        assert_eq!(known.repository(site, None).id, "site");
        let empty = Project {
            holds: vec!["work".into()],
            ..work.clone()
        };
        assert_eq!(known.repository(&empty, None).id, "work", "a folder without any");
        all[3].last_activity = 5;
        let known = Known(&all);
        assert_eq!(known.repository(known.get("work").unwrap(), None).id, "web");
    }
}
