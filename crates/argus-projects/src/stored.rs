//! Projects the user made or named: what is kept of each, and the three calls
//! that change it.
//!
//! This crate has no database. The daemon keeps the records (kind `project`
//! in its own database, through the store crate) and hands them in as a
//! [`Shelf`] with each call. A record is a made project (`made`), or only a
//! name and services for a project the list has anyway.
//!
//! `POST projects` opens the project over a folder, and makes it when there is none. `PATCH
//! projects/<id>` (or `POST` to the same path) sets its name, its services and its folder,
//! `DELETE projects/<id>` takes it out of the open ones. None of them writes into a folder,
//! indexes it or removes anything of it. After each the project list is built again, so the
//! answer and the next `GET projects` are right.
//!
//! The open projects are the ones a person works with ([`entries`]); the list has the others as
//! well, for what Codex did in their folders.

use crate::projects::{self, Project};
use crate::services::{self, Service, SERVICES_MAX};
use crate::util::{canonical, one_line};
use crate::{lock, project_info, project_json, rollups, setup, Context, ProjectInfo, Projects, SNAPSHOT_TTL};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Characters a project's name may have.
pub const NAME_MAX: usize = 80;
/// Characters a service's name may have.
pub const SERVICE_NAME_MAX: usize = 60;

/// What is kept of a project. A field that is missing in a stored record
/// reads as its default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stored {
    pub id: String,
    /// The name the user gave; "" = the name the list finds.
    pub name: String,
    /// The folder: of a made project the one it is listed by.
    pub root: String,
    /// The services the user set; `None` = found from the folder.
    pub services: Option<Vec<Service>>,
    /// The user made this project: it is listed whatever Codex did there.
    pub made: bool,
    /// Whether it is one of the open projects, where somebody said so: they opened it, or
    /// removed it. `None`, as in every record before 0.10.5: see [`entries`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listed: Option<bool>,
}

impl Stored {
    /// Whether the record says by itself that a person works with the project.
    fn is_used(&self) -> bool {
        match self.listed {
            Some(listed) => listed,
            None => self.made || !self.name.is_empty() || self.services.is_some(),
        }
    }
}

/// The open projects of `all`: the ones a person opened, and, where nobody said anything, the
/// ones they made, named or noted work for. Such a one is not open by itself when it lies in
/// the folder of an open project: it belongs to that one. `home` is the user's own folder:
/// nothing belongs to a project over that one.
pub(crate) fn entries<'a>(all: &'a [Stored], home: Option<&Path>) -> Vec<&'a Stored> {
    let mut used: Vec<(PathBuf, &Stored)> = all
        .iter()
        .filter(|s| s.is_used() && !s.root.is_empty())
        .map(|s| (canonical(Path::new(&s.root)), s))
        .collect();
    // A folder comes before what lies in it.
    used.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut open: Vec<(PathBuf, &Stored)> = Vec::new();
    for (root, s) in used {
        if s.listed == Some(true) || !open.iter().any(|(around, _)| lies_in(&root, around, home)) {
            open.push((root, s));
        }
    }
    open.into_iter().map(|(_, s)| s).collect()
}

/// Whether the project in `folder` belongs to an open one in `around`. One whose folder is gone
/// belongs to none: it stands for itself, so that it can be given another folder.
fn lies_in(folder: &Path, around: &Path, home: Option<&Path>) -> bool {
    setup::is_part(folder, around, home) && folder.is_dir()
}

/// Whether the folder `root` lies in the one of an open project.
fn belongs(all: &[Stored], root: &Path) -> bool {
    let (root, home) = (canonical(root), std::env::home_dir());
    let around = |s: &&Stored| lies_in(&root, &canonical(Path::new(&s.root)), home.as_deref());
    entries(all, home.as_deref()).iter().any(around)
}

/// Where the daemon keeps the [`Stored`] projects.
pub trait Shelf {
    fn all(&self) -> Result<Vec<Stored>>;
    /// Store `project` under its id, in place of what was there.
    fn put(&self, project: &Stored) -> Result<()>;
    fn forget(&self, id: &str) -> Result<()>;
}

/// A shelf that holds nothing and takes nothing.
pub struct NoShelf;

impl Shelf for NoShelf {
    fn all(&self) -> Result<Vec<Stored>> {
        Ok(Vec::new())
    }

    fn put(&self, _: &Stored) -> Result<()> {
        bail!("projects cannot be stored here")
    }

    fn forget(&self, _: &str) -> Result<()> {
        bail!("projects cannot be stored here")
    }
}

/// A name as it is kept: one line, no space around it. `None` in `body`
/// when the key is not there; "" for `null`.
fn name_in(body: &Map<String, Value>) -> Result<Option<String>> {
    let name = match body.get("name") {
        None => return Ok(None),
        Some(Value::Null) => String::new(),
        Some(Value::String(text)) => one_line(text, usize::MAX),
        Some(_) => bail!("`name` must be a text"),
    };
    let n = name.chars().count();
    if n > NAME_MAX {
        bail!("`name` has {n} characters, at most {NAME_MAX} are allowed");
    }
    Ok(Some(name))
}

/// The services of a request, checked: `None` in the answer for `null`
/// (find them again). `root` is the project's folder when it exists.
fn services_in(list: &Value, root: Option<&Path>) -> Result<Option<Vec<Service>>> {
    let list = match list {
        Value::Null => return Ok(None),
        Value::Array(list) => list,
        _ => bail!("`services` must be a list of services, each with a `path`, or null to find them again"),
    };
    if list.len() > SERVICES_MAX {
        bail!(
            "`services` has {} services, at most {SERVICES_MAX} are allowed",
            list.len()
        );
    }
    let root = root.map(canonical);
    let mut paths: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for (i, item) in list.iter().enumerate() {
        let n = i + 1;
        let Some(item) = item.as_object() else {
            bail!("`services` must be a list of services, each with a `path`, or null to find them again");
        };
        let text = |key: &str| match item.get(key) {
            None | Some(Value::Null) => Ok(""),
            Some(Value::String(text)) => Ok(text.as_str()),
            Some(_) => Err(anyhow!("service {n}: `{key}` must be a text")),
        };
        let (path, name) = (text("path")?, one_line(text("name")?, usize::MAX));
        let Some(parts) = services::parts(path) else {
            bail!("service {n}: `path` must be a folder inside the project, relative to its root");
        };
        let path = parts.join("/");
        if paths.contains(&path) {
            bail!("service {n}: the folder {path} is listed twice");
        }
        if let Some(root) = &root {
            let folder = root.join(&path).canonicalize();
            if !folder.is_ok_and(|f| f.is_dir() && f.starts_with(root)) {
                bail!("service {n}: there is no folder {path} in the project");
            }
            if services::is_apart(root, &path) {
                bail!("service {n}: {path} is a repository of its own, it is listed beside the services");
            }
        }
        let chars = name.chars().count();
        if chars > SERVICE_NAME_MAX {
            bail!("service {n}: `name` has {chars} characters, at most {SERVICE_NAME_MAX} are allowed");
        }
        paths.push(path);
        names.push(name);
    }
    // One without a name gets the name it would be found with.
    let mut out = services::named(paths);
    let mut taken: HashSet<String> = HashSet::new();
    for (i, (service, name)) in out.iter_mut().zip(names).enumerate() {
        if !name.is_empty() {
            service.name = name;
        }
        if !taken.insert(service.name.to_lowercase()) {
            bail!(
                "service {}: the name \"{}\" is taken by another service (capital letters make no difference)",
                i + 1,
                service.name
            );
        }
    }
    Ok(Some(out))
}

impl Projects {
    /// True when `method` on `path` changes what is stored of a project:
    /// [`Projects::change`] answers it.
    pub fn changes(method: &str, path: &str) -> bool {
        let path = path.trim_end_matches('/');
        let one = path
            .strip_prefix("projects/")
            .is_some_and(|id| crate::segment(id).is_some());
        match method {
            "POST" => path == "projects" || one,
            "PATCH" | "DELETE" => one,
            _ => false,
        }
    }

    /// Answer `POST projects`, `PATCH projects/<id>` (also as `POST`) and
    /// `DELETE projects/<id>`. Only the stored record changes.
    pub fn change(&self, ctx: &Context, call: &crate::Call) -> Result<Value> {
        call.only_local()?;
        let path = call.path.trim_end_matches('/');
        let id = path.strip_prefix("projects/").and_then(crate::segment);
        // One at a time: each reads what is stored and writes it back.
        let _one = lock(&self.changing);
        let done = match (call.method, id) {
            ("POST", None) if path == "projects" => self.make(ctx, call.body),
            ("POST" | "PATCH", Some(id)) => self.set(ctx, &id, call.body),
            ("DELETE", Some(id)) => self.forget(ctx, &id),
            _ => bail!("no such endpoint"),
        };
        // Also after a failure: the next list is read from what is stored now.
        self.forget_lists();
        done
    }

    /// Drop what is remembered of the project list and of folders.
    fn forget_lists(&self) {
        *lock(&self.snapshot) = None;
        lock(&self.resolved).clear();
    }

    /// Look at every folder anew when the list is asked for next.
    pub fn look_again(&self) {
        self.forget_lists();
    }

    /// Keep the project `id` as the user's own: work was noted for it. It is an open one from
    /// now on, unless it belongs to one or somebody took it out of them. One outside git would
    /// be another project once its folder is a repository, if nothing were stored of it.
    pub fn keep(&self, ctx: &Context, id: &str) -> Result<()> {
        self.note(ctx, id, false)
    }

    /// [`Projects::keep`] for work that somebody notes now: one they had removed is open again,
    /// or nobody would find the work.
    pub fn reopen(&self, ctx: &Context, id: &str) -> Result<()> {
        self.note(ctx, id, true)
    }

    fn note(&self, ctx: &Context, id: &str, now: bool) -> Result<()> {
        let _one = lock(&self.changing);
        let Some(p) = self.present(ctx, id).filter(|p| !p.missing) else {
            return Ok(());
        };
        let all = ctx.stored.all()?;
        let before = all.iter().find(|s| s.id == id).cloned();
        let removed = before.as_ref().is_some_and(|s| s.listed == Some(false));
        let as_it_is = match removed {
            true => !now,
            false => p.made,
        };
        if as_it_is {
            return Ok(());
        }
        // Git does not open it at the moment: this is not the id it has.
        if p.key_kind == "folder" && setup::git_near(Path::new(&p.root)) {
            return Ok(());
        }
        if (removed || p.key_kind != "folder") && belongs(&all, Path::new(&p.root)) {
            return Ok(());
        }
        ctx.stored.put(&Stored {
            id: id.to_string(),
            root: p.root,
            made: true,
            listed: before.as_ref().and_then(|s| s.listed).filter(|listed| *listed),
            ..before.unwrap_or_default()
        })?;
        self.forget_lists();
        Ok(())
    }

    /// The project over the folder `root`, made when there is none. `name` is the one it gets
    /// then: one that is listed already stays what it is, with its id and its name. It is open
    /// afterwards, by itself or as a part of an open one.
    pub fn over(&self, ctx: &Context, root: &Path, name: &str) -> Result<ProjectInfo> {
        let id = {
            let _one = lock(&self.changing);
            let known = projects::identity(projects::resolve(&root.to_string_lossy()));
            let known = known.and_then(|(_, _, top, _)| self.listed_over(ctx, &canonical(Path::new(&top))));
            if let Some(found) = &known {
                if found.opened || belongs(&ctx.stored.all()?, Path::new(&found.root)) {
                    return Ok(project_info(found));
                }
            }
            let made = self.make(ctx, &json!({ "root": root.to_string_lossy() }))?;
            let id = made["project"]["id"].as_str().unwrap_or_default().to_string();
            let record = ctx.stored.all()?.into_iter().find(|s| s.id == id);
            if let Some(record) = record.filter(|s| known.is_none() && s.name.is_empty() && !name.is_empty()) {
                let name = name.to_string();
                ctx.stored.put(&Stored { name, ..record })?;
            }
            self.forget_lists();
            id
        };
        let found = self.infos(ctx).into_iter().find(|p| p.id == id);
        found.ok_or_else(|| anyhow!("{} is not listed as a project", root.display()))
    }

    /// The name the user gave the project `id`, "" without one.
    pub fn name_given(&self, ctx: &Context, id: &str) -> String {
        let all = ctx.stored.all().unwrap_or_default();
        all.into_iter().find(|s| s.id == id).map(|s| s.name).unwrap_or_default()
    }

    /// Forget what is stored of the project `id`: another one has taken its place.
    pub fn retire(&self, ctx: &Context, id: &str) -> Result<()> {
        let _one = lock(&self.changing);
        ctx.stored.forget(id)?;
        self.forget_lists();
        Ok(())
    }

    /// The project `id` as `GET projects` lists it now.
    fn listed(&self, ctx: &Context, id: &str) -> Option<Value> {
        self.forget_lists();
        let home = crate::home_of(ctx);
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        let rows = rollups(&snap, &sessions, home, crate::util::now_ms());
        let at = snap.projects.iter().position(|p| p.id == id)?;
        Some(project_json(&snap.projects[at], &rows[at]))
    }

    /// The project `id` and those that belong to it, as the list has them.
    pub fn held(&self, ctx: &Context, id: &str) -> Vec<String> {
        let held = self.present(ctx, id).map(|p| p.holds).unwrap_or_default();
        let own = std::iter::once(id.to_string()).filter(|id| !held.contains(id));
        own.chain(held.iter().cloned()).collect()
    }

    /// The project `id` of the list as it is now.
    fn present(&self, ctx: &Context, id: &str) -> Option<Project> {
        let home = crate::home_of(ctx);
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        snap.project(id).cloned()
    }

    /// The project that the list has for the folder `here` now.
    fn listed_over(&self, ctx: &Context, here: &Path) -> Option<Project> {
        self.forget_lists();
        let home = crate::home_of(ctx);
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        let is_it = |p: &&Project| !p.missing && canonical(Path::new(&p.root)) == here;
        snap.projects.iter().find(is_it).cloned()
    }

    /// `POST projects {"root", "name"?}`.
    fn make(&self, ctx: &Context, body: &Value) -> Result<Value> {
        let Some(body) = body.as_object() else {
            bail!("the request needs a JSON object with `root`, the folder of the project");
        };
        let Folder { typed, key, root } = folder_in(body.get("root"))?;
        let name = name_in(body)?;
        let all = ctx.stored.all()?;
        // A made project that has this folder already keeps its id, whatever
        // the folder would give now.
        let here = canonical(Path::new(&root));
        // A folder inside a repository gives the project of that repository. The
        // name that came with it was meant for the folder: the project keeps its own.
        let name = name.filter(|_| typed == here);
        let before = all.iter().find(|s| s.made && canonical(Path::new(&s.root)) == here);
        // Or its folder is part of this repository by now, and the list has it for the whole.
        let before = before.or_else(|| {
            let known = self.listed_over(ctx, &here)?;
            all.iter().find(|s| s.made && s.id == known.id)
        });
        let id = before.map_or_else(|| projects::id_of(&key), |s| s.id.clone());
        let before = before.or_else(|| all.iter().find(|s| s.id == id));
        let project = Stored {
            name: name
                .filter(|name| !name.is_empty())
                .or_else(|| before.map(|s| s.name.clone()))
                .unwrap_or_default(),
            services: before.and_then(|s| s.services.clone()),
            id: id.clone(),
            root,
            made: true,
            listed: Some(true),
        };
        ctx.stored.put(&project)?;
        let listed = self.listed(ctx, &id);
        Ok(json!({ "project": listed.ok_or_else(|| anyhow!("no such project: {id}"))? }))
    }

    /// `GET projects/look?root=`: what the folder would be as a project, before it is one.
    /// Nothing is kept of it.
    pub(crate) fn look(&self, ctx: &Context, root: Option<String>) -> Result<Value> {
        let Folder { typed, root, .. } = folder_in(root.map(Value::from).as_ref())?;
        let here = canonical(Path::new(&root));
        let own = std::env::home_dir();
        let git = setup::git_near(&here);
        let inside = setup::inside(&here, own.as_deref());
        let inside: Vec<Value> = inside
            .iter()
            .filter(|one| !git || one.root.join(".git").is_dir())
            .map(|one| json!({ "name": one.name, "on": one.on }))
            .collect();
        let known = self.listed_over(ctx, &here);
        let open = known.as_ref().filter(|p| p.opened);
        Ok(json!({
            "root": root, "name": crate::util::base_name(&root), "git": git, "around": typed != here,
            "wide": setup::is_wide(&here, own.as_deref()), "inside": inside,
            "services": services::find(&here), "opened": open.map(|p| p.id.clone()),
        }))
    }

    /// `PATCH projects/<id> {"name"?, "services"?, "root"?}`.
    fn set(&self, ctx: &Context, id: &str, body: &Value) -> Result<Value> {
        let Some(body) = body.as_object() else {
            bail!("the request needs a JSON object with `name`, `services` or `root`");
        };
        if !["name", "services", "root"].iter().any(|key| body.contains_key(*key)) {
            bail!("give `name`, `services` or `root`: nothing else of a project can be set");
        }
        self.forget_lists();
        let project = self.present(ctx, id).ok_or_else(|| anyhow!("no such project: {id}"))?;
        let name = name_in(body)?;
        let all = ctx.stored.all()?;
        let moved = body.get("root").map(|root| folder_in(Some(root))).transpose()?;
        if let Some(moved) = &moved {
            let here = canonical(Path::new(&moved.root));
            let over = |s: &&&Stored| s.id != id && canonical(Path::new(&s.root)) == here;
            if let Some(other) = entries(&all, std::env::home_dir().as_deref()).iter().find(over) {
                let name = Some(other.name.clone()).filter(|name| !name.is_empty());
                let name = name.unwrap_or_else(|| crate::util::base_name(&other.root));
                bail!("the project {name} has this folder already");
            }
        }
        let root = moved.as_ref().map(|moved| moved.root.as_str());
        let root = root.or_else(|| (!project.missing).then_some(project.root.as_str()));
        let root = root.map(Path::new);
        let services = body.get("services").map(|list| services_in(list, root)).transpose()?;
        let before = all.into_iter().find(|s| s.id == id);
        let mut record = before.clone().unwrap_or_else(|| Stored {
            id: id.to_string(),
            root: project.root.clone(),
            ..Stored::default()
        });
        if let Some(name) = name {
            record.name = name;
        }
        if let Some(services) = services {
            record.services = services;
        }
        if let Some(moved) = moved {
            // Its services are found anew there, unless they came with it.
            if !body.contains_key("services") && canonical(Path::new(&record.root)) != canonical(Path::new(&moved.root))
            {
                record.services = None;
            }
            (record.root, record.made, record.listed) = (moved.root, true, Some(true));
        }
        // A project the list has anyway needs no record that says nothing.
        if !record.made && record.name.is_empty() && record.services.is_none() && record.listed.is_none() {
            if before.is_some() {
                ctx.stored.forget(id)?;
            }
        } else if before.as_ref() != Some(&record) {
            ctx.stored.put(&record)?;
        }
        let listed = self.listed(ctx, id);
        Ok(json!({ "project": listed.ok_or_else(|| anyhow!("no such project: {id}"))? }))
    }

    /// `DELETE projects/<id>`: it is no open project any more. What was noted for it, its name
    /// and its services stay and are there again when its folder is opened.
    fn forget(&self, ctx: &Context, id: &str) -> Result<Value> {
        let all = ctx.stored.all()?;
        self.forget_lists();
        // What belongs to it. Nothing may be stored of one: then the work that is noted for it
        // would make it an open project of its own later.
        let held = self.present(ctx, id).map(|p| p.holds).unwrap_or_default();
        let bare = |id: &str| {
            Some(Stored {
                id: id.to_string(),
                root: self.present(ctx, id)?.root,
                ..Stored::default()
            })
        };
        let known = |id: &str| all.iter().find(|s| s.id == id).cloned();
        let parts: Vec<Stored> = held
            .iter()
            .filter(|part| *part != id)
            .filter_map(|part| known(part).or_else(|| bare(part)))
            .collect();
        let record = known(id).or_else(|| bare(id));
        let Some(record) = record else {
            bail!("no such project: {id}");
        };
        let (root, home) = (canonical(Path::new(&record.root)), std::env::home_dir());
        ctx.stored.put(&Stored {
            listed: Some(false),
            ..record
        })?;
        // What belonged to it does not take its place in the list.
        let used = all.iter().filter(|s| s.id != id && s.is_used());
        let used = used.filter(|s| lies_in(&canonical(Path::new(&s.root)), &root, home.as_deref()));
        for part in parts.into_iter().chain(used.cloned()).filter(|s| s.listed.is_none()) {
            ctx.stored.put(&Stored {
                listed: Some(false),
                ..part
            })?;
        }
        Ok(json!({ "removed": true, "listed": false }))
    }

    /// The projects somebody removed, without those that an open one holds by now: nothing that
    /// was noted for them is shown while nobody opens them again.
    pub fn removed(&self, ctx: &Context) -> Vec<String> {
        let all = ctx.stored.all().unwrap_or_default();
        let gone = all.iter().filter(|s| s.listed == Some(false));
        gone.filter(|s| !belongs(&all, Path::new(&s.root)))
            .map(|s| s.id.clone())
            .collect()
    }
}

/// A folder that came with a request.
struct Folder {
    /// As it was given, links resolved.
    typed: PathBuf,
    /// What its project is known by.
    key: String,
    /// The folder of its project: itself, or the repository it lies in.
    root: String,
}

/// The folder of a request: an absolute path to one that exists.
fn folder_in(root: Option<&Value>) -> Result<Folder> {
    let root = match root {
        Some(Value::String(root)) if !root.trim().is_empty() => root.trim(),
        None | Some(Value::Null | Value::String(_)) => {
            bail!("`root` is required: the folder of the project, as an absolute path")
        }
        Some(_) => bail!("`root` must be a text"),
    };
    if !Path::new(root).is_absolute() {
        bail!("`root` must be an absolute path, got {root}");
    }
    if !Path::new(root).exists() {
        bail!("{root} does not exist");
    }
    let typed = canonical(Path::new(root));
    match projects::identity(projects::resolve(root)) {
        Some((key, _, root, _)) => Ok(Folder { typed, key, root }),
        None => bail!("{root} is not a folder"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(list: Value, root: Option<&Path>) -> Result<Vec<(String, String)>, String> {
        let done = services_in(&list, root).map_err(|e| format!("{e:#}"))?;
        Ok(done.unwrap_or_default().into_iter().map(|s| (s.name, s.path)).collect())
    }

    #[test]
    fn services_of_a_request_are_named_and_checked() {
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter().map(|(n, p)| (n.to_string(), p.to_string())).collect()
        };
        let given =
            json!([{"path": "./apps/api/"}, {"path": "libs/api", "name": null}, {"name": " The  web ", "path": "web"}]);
        assert_eq!(
            checked(given, None),
            Ok(pairs(&[
                ("apps/api", "apps/api"),
                ("libs/api", "libs/api"),
                ("The web", "web")
            ]))
        );
        assert_eq!(services_in(&Value::Null, None).unwrap(), None);
        assert_eq!(services_in(&json!([]), None).unwrap(), Some(Vec::new()));
        let words = |list: Value| checked(list, None).unwrap_err();
        let form = "`services` must be a list of services, each with a `path`, or null to find them again";
        assert_eq!(words(json!("api")), form);
        assert_eq!(words(json!(["api"])), form);
        assert_eq!(words(json!([{"path": 1}])), "service 1: `path` must be a text");
        assert_eq!(
            words(json!([{"path": "a", "name": []}])),
            "service 1: `name` must be a text"
        );
        let inside = "`path` must be a folder inside the project, relative to its root";
        for bad in ["", ".", "/abs", "../up", "a/../b", "a//b", "a\\b"] {
            assert_eq!(
                words(json!([{"path": "ok"}, {"path": bad}])),
                format!("service 2: {inside}"),
                "{bad:?}"
            );
        }
        assert_eq!(
            words(json!([{"path": "a"}, {"path": "./a/"}])),
            "service 2: the folder a is listed twice"
        );
        assert_eq!(
            words(json!([{"path": "a", "name": "Api"}, {"path": "b", "name": "API"}])),
            "service 2: the name \"API\" is taken by another service (capital letters make no difference)"
        );
        // A name that is given may be the one another would be found with.
        assert_eq!(
            words(json!([{"path": "x/api"}, {"path": "b", "name": "api"}])),
            "service 2: the name \"api\" is taken by another service (capital letters make no difference)"
        );
        assert_eq!(
            words(json!([{"path": "a", "name": "n".repeat(61)}])),
            "service 1: `name` has 61 characters, at most 60 are allowed"
        );
        let many: Vec<Value> = (0..61).map(|i| json!({ "path": format!("s{i}") })).collect();
        assert_eq!(words(json!(many)), "`services` has 61 services, at most 60 are allowed");
    }

    #[test]
    fn a_service_must_be_a_folder_of_the_project_when_that_is_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("apps/api")).unwrap();
        std::fs::write(dir.path().join("file"), "").unwrap();
        let root = Some(dir.path());
        assert!(checked(json!([{"path": "apps/api"}, {"path": "apps"}]), root).is_ok());
        assert_eq!(
            checked(json!([{"path": "apps/web"}]), root).unwrap_err(),
            "service 1: there is no folder apps/web in the project"
        );
        assert_eq!(
            checked(json!([{"path": "file"}]), root).unwrap_err(),
            "service 1: there is no folder file in the project"
        );
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
            assert_eq!(
                checked(json!([{"path": "out"}]), root).unwrap_err(),
                "service 1: there is no folder out in the project"
            );
        }
    }

    /// A project over the home folder comes from a chat there that became an issue. The projects
    /// in that folder are not parts of it: all of them would go out of the list.
    #[test]
    fn nothing_belongs_to_a_project_over_the_home_folder() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let of = |id: &str, path: &str, listed: Option<bool>| {
            let root = home.join(path);
            if !path.contains("gone") {
                std::fs::create_dir_all(&root).unwrap();
            }
            Stored {
                id: id.to_string(),
                root: root.to_string_lossy().trim_end_matches('/').to_string(),
                made: true,
                listed,
                ..Stored::default()
            }
        };
        let all = [
            of("home", "", None),
            of("papers", "Documents", None),
            of("shop", "Documents/shop", None),
            of("api", "Documents/shop/api", None),
            of("tool", "Documents/shop/.cache/tool", None),
            of("gone", "Documents/shop/gone", None),
            of("closed", "Documents/closed", Some(false)),
            of("web", "Documents/shop/web", Some(true)),
        ];
        let open = |home: Option<&Path>| -> Vec<String> { entries(&all, home).iter().map(|s| s.id.clone()).collect() };
        let mut now = open(Some(&home));
        now.sort();
        assert_eq!(now, ["gone", "home", "papers", "shop", "tool", "web"]);
        // Without a home folder that is known, a folder is one like every other.
        let mut now = open(None);
        now.sort();
        assert_eq!(now, ["gone", "home", "tool", "web"]);
    }

    #[test]
    fn names_are_one_line_and_bounded() {
        let of = |v: Value| name_in(v.as_object().unwrap()).map_err(|e| format!("{e:#}"));
        assert_eq!(of(json!({})), Ok(None));
        assert_eq!(of(json!({"name": null})), Ok(Some(String::new())));
        assert_eq!(of(json!({"name": "  Shop\n mono "})), Ok(Some("Shop mono".to_string())));
        assert_eq!(of(json!({"name": 3})), Err("`name` must be a text".to_string()));
        assert_eq!(
            of(json!({"name": "x".repeat(81)})),
            Err("`name` has 81 characters, at most 80 are allowed".to_string())
        );
        assert!(of(json!({"name": "é".repeat(80)})).is_ok());
    }

    #[test]
    fn which_calls_change_a_project() {
        assert!(Projects::changes("POST", "projects") && Projects::changes("POST", "projects/"));
        assert!(Projects::changes("POST", "projects/ab12") && Projects::changes("PATCH", "projects/ab12"));
        assert!(Projects::changes("DELETE", "projects/ab12"));
        assert!(!Projects::changes("GET", "projects") && !Projects::changes("GET", "projects/ab12"));
        assert!(!Projects::changes("PATCH", "projects") && !Projects::changes("DELETE", "projects"));
        assert!(!Projects::changes("POST", "projects/ab12/git") && !Projects::changes("DELETE", "projects/a/review"));
        assert!(!Projects::changes("PUT", "projects/ab12") && !Projects::changes("POST", "sessions"));
    }
}
