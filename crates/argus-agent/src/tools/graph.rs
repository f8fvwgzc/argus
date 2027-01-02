//! The tools that ask the code graphs. A graph describes a folder as it was
//! indexed, not the version under review, and not every link in it is
//! certain: both are said with every answer.

use super::{Answer, Args, Bench};
use crate::git::Repo;
use crate::review::Mark;
use crate::text::one_line;
use crate::ProjectInfo;
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Tokens a graph tool may use for its answer.
const BUDGET: usize = 6_000;
/// The same for one repository of `find_consumers`.
const CONSUMER_BUDGET: usize = 1_500;
const MAX_REPOSITORIES: usize = 40;
/// Lines of one repository that only a text search found.
const MAX_WRITTEN: usize = 10;

/// The folder whose graph answers for a project: the checkout under review,
/// else the main one, else any other.
pub(crate) fn best_root(project: &ProjectInfo, checkout: Option<&Path>, roots: &[PathBuf]) -> Option<PathBuf> {
    checkout
        .into_iter()
        .chain([project.root.as_path()])
        .chain(project.worktrees.iter().map(PathBuf::as_path))
        .find(|folder| roots.iter().any(|r| r == folder))
        .map(Path::to_path_buf)
}

/// What a repository is called in the tools: the name of its folder.
fn graph_name(root: &Path) -> String {
    root.file_name()
        .map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// One indexed folder per repository, the one under review first. Other
/// checkouts of the same repository are left out: they hold the same code.
fn repositories(bench: &Bench) -> Vec<(String, PathBuf)> {
    let roots = bench.host.get().graph_roots();
    let projects = bench.host.get().projects();
    let mut picked: Vec<PathBuf> = bench.graph_root.iter().cloned().collect();
    let others = projects.iter().filter(|p| p.id != bench.project.id);
    picked.extend(others.filter_map(|p| best_root(p, None, &roots)));
    // Folders that belong to no known project.
    for root in &roots {
        let known = projects
            .iter()
            .chain([&bench.project])
            .any(|p| p.root == *root || p.worktrees.contains(root));
        if !known && !picked.contains(root) {
            picked.push(root.clone());
        }
    }
    let mut named: Vec<(String, PathBuf)> = Vec::new();
    for root in picked {
        let name = graph_name(&root);
        // Two repositories of one name are told apart by their folder.
        let taken = named.iter().any(|(n, _)| *n == name);
        named.push((if taken { root.display().to_string() } else { name }, root));
    }
    named
}

/// Which version the graph of `root` describes, next to the one under review.
fn version_note(bench: &Bench, name: &str, root: &Path) -> String {
    let own = bench.graph_root.as_deref() == Some(root);
    let head = Repo::new(root, bench.cancel.clone()).head().ok();
    let at = match &head {
        Some((sha, Some(branch))) => format!("{branch} at {}", super::code::short(sha)),
        Some((sha, None)) => super::code::short(sha).to_string(),
        None => "no commit".to_string(),
    };
    let same = own && bench.scope.uncommitted == 0 && head.is_some_and(|(sha, _)| sha == bench.scope.head_commit);
    if own && bench.review.is_empty() {
        format!("The graph of {name} describes its folder as it was last indexed: files may have changed since.")
    } else if same {
        format!("The graph of {name} describes its folder, which is at the version under review.")
    } else if own {
        format!(
            "The graph of {name} describes its folder ({at}), not the version under review: \
             code this change adds may be missing, and code it removes may still be there."
        )
    } else {
        format!("This is the graph of another repository, {name} ({at}).")
    }
}

/// Pass a call on to a graph.
pub(super) fn ask(bench: &Bench, tool: &str, args: &Args) -> Result<Answer> {
    let (name, root) = match args.maybe_text("repository") {
        None => match &bench.graph_root {
            Some(root) => (graph_name(root), root.clone()),
            None => bail!("this repository has no code graph yet; use search_code and read_file"),
        },
        Some(wanted) => {
            bench.other_projects()?;
            let known = repositories(bench);
            let wanted = wanted.trim();
            match known
                .iter()
                .find(|(name, root)| name == wanted || root.as_path() == Path::new(wanted))
            {
                Some((name, root)) => (name.clone(), root.clone()),
                None => {
                    let names: Vec<&str> = known.iter().map(|(n, _)| n.as_str()).collect();
                    bail!(
                        "no indexed repository is called `{}`; there are: {}",
                        one_line(wanted, 80),
                        names.join(", ")
                    );
                }
            }
        }
    };
    let mut passed: Map<String, Value> = args.0.as_object().cloned().unwrap_or_default();
    passed.remove("repository");
    passed.insert("budget".to_string(), json!(BUDGET.min(bench.page / 4)));
    let text = bench.graph(&root, tool, Value::Object(passed))?;
    let text = crate::text::cut(&text, bench.page);
    let note = format!(
        "{} Links marked inferred or unresolved are not certain; the others are static.",
        version_note(bench, &name, &root)
    );
    Ok(bench
        .data(&format!("code graph of {name}"), &text, &note)
        .marked(Mark::Looked))
}

/// True when the daemon answered that this graph cannot be asked now, or
/// answered from the graph of another folder instead (its first line says so).
/// Such an answer must not be taken for one about this repository.
pub(crate) fn is_no_answer(answer: &str) -> bool {
    let first = answer.trim_start().lines().next().unwrap_or("");
    [
        "this answer comes from the graph of",
        "has no graph of its own",
        "so the graph has no answer",
        "so its graph has no answer",
        "is busy with other calls",
        "is being rebuilt",
    ]
    .iter()
    .any(|sign| first.contains(sign))
}

/// The lines of a `find_dependencies` answer about who uses the thing (`## Used by`, and of a
/// table `## Read by` and `## Written by`), and the one at the end of the answer that says how
/// many lines did not fit.
fn used_by(answer: &str) -> Vec<String> {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in answer.lines() {
        let is_notice = !lines.is_empty() && line.contains("line(s) not shown");
        if line.starts_with('#') {
            inside = line.starts_with("## ") && !line.starts_with("## Uses ");
        } else if (inside || is_notice) && !line.trim().is_empty() && !line.starts_with("commit ") {
            lines.push(with_provenance(line));
        }
    }
    lines
}

/// The graph names only the links that are not certain; here each one says
/// what it is. A link begins with its kind (`CALLS`). Any other line counts
/// something, and is none: calls of the name whose target is not known.
fn with_provenance(line: &str) -> String {
    let marked = line.contains(" [inferred ") || line.contains(" [unresolved ");
    let kind = line.split([' ', ':']).next().unwrap_or("");
    let is_link = !kind.is_empty() && kind.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    if marked || !is_link {
        line.to_string()
    } else {
        format!("{line}  [static]")
    }
}

/// The path of an endpoint (`POST /orders/{id}`, `/orders`) as an extended
/// regular expression that fits it in code, whatever stands for its
/// parameters. `None` for another target, and for a path that fits anything.
fn route_pattern(target: &str) -> Option<String> {
    let words: Vec<&str> = target.split_whitespace().collect();
    let route = match words.as_slice() {
        [route] => route,
        [method, route] if method.chars().all(|c| c.is_ascii_alphabetic()) => route,
        _ => return None,
    };
    let segments: Vec<&str> = route.strip_prefix('/')?.trim_end_matches('/').split('/').collect();
    let is_parameter = |s: &str| s.starts_with(['{', ':', '<', '[', '*', '$']);
    let mut pattern = String::new();
    for segment in &segments {
        pattern.push('/');
        if is_parameter(segment) {
            pattern.push_str(".*");
        } else {
            for c in segment.chars() {
                if r".[]{}()*+?^$|\".contains(c) {
                    pattern.push('\\');
                }
                pattern.push(c);
            }
        }
    }
    let named = segments.iter().any(|s| !is_parameter(s) && s.len() > 2);
    if !is_parameter(segments.last()?) {
        // `/orders` is not `/orders/7` and not `/orders-old`.
        pattern.push_str("/?([^[:alnum:]_/-]|$)");
    }
    named.then_some(pattern)
}

/// Lines of another repository that write the path of an endpoint out. A graph
/// only links a call to an endpoint of its own repository, so for a service
/// that lives elsewhere this is all there is: a text, not a known link.
fn written_uses(bench: &Bench, root: &Path, pattern: &str) -> Vec<String> {
    let repo = Repo::new(root, bench.cancel.clone());
    let Ok((commit, _)) = repo.head() else {
        return Vec::new();
    };
    let mut lines = repo.grep(&commit, pattern, true, false, None).unwrap_or_default();
    let total = lines.len();
    lines.truncate(MAX_WRITTEN);
    let mut lines: Vec<String> = lines
        .iter()
        .map(|line| format!("{}  [unresolved: found as text]", crate::text::cut(line, 300)))
        .collect();
    if total > MAX_WRITTEN {
        lines.push(format!("{} more lines write this path", total - MAX_WRITTEN));
    }
    lines
}

/// Ask every repository who uses the target.
pub(super) fn find_consumers(bench: &Bench, args: &Args) -> Result<Answer> {
    let target = args.text("target")?;
    let known = repositories(bench);
    if known.is_empty() {
        bail!("no repository has a code graph yet; search_code finds uses in this one");
    }
    let pattern = route_pattern(&target);
    let mut body = String::new();
    let mut without = Vec::new();
    let mut silent = Vec::new();
    let mut users = 0;
    for (name, root) in known.iter().take(MAX_REPOSITORIES) {
        let asked = json!({ "target": target, "budget": CONSUMER_BUDGET });
        let answer = bench
            .graph(root, "find_dependencies", asked)
            .ok()
            .filter(|answer| !is_no_answer(answer));
        bench.cancel.check()?;
        let mut lines = answer.as_deref().map(used_by).unwrap_or_default();
        if let Some(pattern) = pattern.as_deref().filter(|_| bench.graph_root.as_ref() != Some(root)) {
            lines.extend(written_uses(bench, root, pattern));
        }
        if answer.is_none() {
            silent.push(name.as_str());
        }
        if !lines.is_empty() {
            users += 1;
            body.push_str(&format!("## {name} ({})\n{}\n", root.display(), lines.join("\n")));
        } else if answer.is_some() {
            without.push(name.as_str());
        }
    }
    let mut note = match users {
        1 => "1 repository has uses of the target.".to_string(),
        n => format!("{n} repositories have uses of the target."),
    };
    if !without.is_empty() {
        note.push_str(&format!(" No use found in: {}.", without.join(", ")));
    }
    if !silent.is_empty() {
        note.push_str(&format!(" The graph could not answer now for: {}.", silent.join(", ")));
    }
    if known.len() > MAX_REPOSITORIES {
        note.push_str(&format!(" {} more were not asked.", known.len() - MAX_REPOSITORIES));
    }
    note.push_str(
        " Links marked inferred or unresolved are not certain; one found as text may be another service's path, \
         a test or a comment: read it. \
         A repository that is not indexed is not seen at all, so no use here is no proof that nobody uses it.",
    );
    if body.is_empty() {
        return Ok(Answer::plain(note).marked(Mark::Looked));
    }
    let body = crate::text::cut(&body, bench.page);
    let source = format!("who uses {}", one_line(&target, 80));
    Ok(bench.data(&source, &body, &note).marked(Mark::Looked))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_consumer_keeps_how_sure_it_is() {
        let answer = "# Dependencies of endpoint POST /orders\n## Used by (3)\n\
            CALLS_API  web/api.ts:3-9  function createOrder  at web/api.ts:5\n\
            CALLS_API  web/b.ts:1-2  function b [inferred 0.60]  at web/b.ts:1\n\
            CALLS_API  web/c.ts:1-2  function c [unresolved 0.00]\n\
            5 more call(s) name `create` and their target is not known: web/d.ts:7, ...\n\
            ## Uses (1)\nHANDLES  a.py:1  f\n\
            2 line(s) not shown. Ask with a budget of about 1900 tokens to see all.\n\
            # `create` names 4 things; the 3 with the most users are shown. The others:\n\
            - `Till.create`  shop/till.py:3  used by 1 file\ncommit abc\n";
        let lines = used_by(answer);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].ends_with("[static]"));
        assert!(lines[1].contains("[inferred 0.60]") && !lines[1].contains("static"));
        assert!(lines[2].contains("[unresolved 0.00]") && !lines[2].contains("static"));
        assert!(lines[3].starts_with("5 more call(s)") && !lines[3].contains("static"));
        assert!(lines[4].starts_with("2 line(s) not shown.") && !lines[4].contains("static"));
        assert!(used_by("No edges in the graph.\n").is_empty());
        let table = "# Dependencies of table orders\n## Read by (1)\nREADS_FROM a.py: find 2-9 at 3\n\
            ## Written by (1)\nWRITES_TO a.py: save 12-19 at 14\ncommit abc\n";
        assert_eq!(
            used_by(table),
            [
                "READS_FROM a.py: find 2-9 at 3  [static]",
                "WRITES_TO a.py: save 12-19 at 14  [static]"
            ]
        );
    }

    #[test]
    fn a_route_is_looked_for_as_it_is_written() {
        let slash = "/?([^[:alnum:]_/-]|$)";
        assert_eq!(route_pattern("POST /orders"), Some(format!("/orders{slash}")));
        assert_eq!(
            route_pattern("/v1/users/{id}/cards"),
            Some(format!("/v1/users/.*/cards{slash}"))
        );
        assert_eq!(route_pattern("GET /users/:id"), Some("/users/.*".to_string()));
        assert_eq!(route_pattern("/a.json"), Some(format!(r"/a\.json{slash}")));
        for other in [
            "create_order",
            "orders.created",
            "GET /",
            "/{}",
            "/v1",
            "the path /orders",
            "",
            "src/a.rs",
        ] {
            assert_eq!(route_pattern(other), None, "{other}");
        }
    }

    #[test]
    fn an_answer_of_another_graph_is_none() {
        for none in [
            "note: /a is still being indexed; this answer comes from the graph of /b (another checkout, maybe another branch).\n# Dependencies of x\n",
            "note: /a has no graph of its own; this answer is about /b (another checkout, maybe another branch).\n# Dependencies of x\n",
            "No indexed folder holds /a, so the graph has no answer yet.\n",
            "The graph of /a is busy with other calls and did not come free in 5 seconds\n",
            "/a could not be indexed, so its graph has no answer: no.\n",
        ] {
            assert!(is_no_answer(none), "{none}");
        }
        assert!(!is_no_answer(
            "# Dependencies of x\n## Used by (1)\n// the job is busy with other calls\n"
        ));
    }

    #[test]
    fn the_graph_of_the_reviewed_checkout_goes_first() {
        let project = ProjectInfo {
            root: "/a".into(),
            worktrees: vec!["/a".into(), "/w/1".into(), "/w/2".into()],
            ..ProjectInfo::default()
        };
        let roots: Vec<PathBuf> = vec!["/a".into(), "/w/1".into()];
        assert_eq!(
            best_root(&project, Some(Path::new("/w/1")), &roots),
            Some("/w/1".into())
        );
        assert_eq!(best_root(&project, Some(Path::new("/w/2")), &roots), Some("/a".into()));
        assert_eq!(best_root(&project, None, &["/w/1".into()]), Some("/w/1".into()));
        assert_eq!(best_root(&project, None, &["/b".into()]), None);
    }
}
