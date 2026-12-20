//! How often the check is wrong about text that people wrote: the messages of
//! real commits, each against its own version, and the documents of real
//! repositories. What those name is nearly always there, so a claim that is
//! "not found" has to be read by hand: it is a false alarm, or the text is out
//! of date.
//!
//! A document is looked up in its version with every document emptied: else
//! each name would be found in the text that names it.

use super::*;
use crate::process::Cancel;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Commits read of one repository at most, and how many at a time.
const COMMITS: &str = "-n5000";
const WORKERS: usize = 4;
const DOCUMENTS: [&str; 6] = [".md", ".mdx", ".rst", ".txt", ".adoc", ".ipynb"];

fn git(root: &Path, env: &[(&str, &Path)], args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The version `HEAD` of `root` with empty documents, as a tree in a
/// repository of its own at `at`, which reads the objects of `root`.
fn without_documents(root: &Path, at: &Path) -> Option<(Repo, String)> {
    git(Path::new("/"), &[], &["init", "-q", "--bare", at.to_str()?])?;
    let objects = git(
        root,
        &[],
        &["rev-parse", "--path-format=absolute", "--git-path", "objects"],
    )?;
    std::fs::write(at.join("objects/info/alternates"), objects).ok()?;
    let head = git(root, &[], &["rev-parse", "HEAD^{tree}"])?;
    let index = at.join("only-code.index");
    let env = [("GIT_INDEX_FILE", index.as_path())];
    git(at, &env, &["read-tree", head.trim()])?;
    let empty = git(at, &[], &["hash-object", "-w", "/dev/null"])?;
    let listed = git(at, &env, &["ls-files", "-z", "--"])?;
    let is_document = |p: &&str| DOCUMENTS.iter().any(|end| p.ends_with(end));
    let names: Vec<String> = listed
        .split('\0')
        .filter(is_document)
        .map(|name| format!("100644,{},{name}", empty.trim()))
        .collect();
    for some in names.chunks(500) {
        let mut args = vec!["update-index"];
        args.extend(some.iter().flat_map(|entry| ["--cacheinfo", entry]));
        git(at, &env, &args)?;
    }
    let tree = git(at, &env, &["write-tree"])?;
    Some((Repo::new(at, Cancel::default()), tree.trim().to_string()))
}

struct Case {
    of: String,
    claims: Claims,
}

fn documents(root: &Path) -> Vec<Case> {
    let dir = tempfile::tempdir().unwrap();
    let Some((repo, tree)) = without_documents(root, &dir.path().join("code.git")) else {
        return Vec::new();
    };
    let args = ["ls-tree", "-r", "--name-only", "-z", "HEAD"];
    let listed = git(root, &[], &args).unwrap_or_default();
    let names: Vec<&str> = listed
        .split('\0')
        .filter(|p| p.ends_with(".md") || p.ends_with(".mdx") || p.ends_with(".rst"))
        .collect();
    let version = Version {
        repo: &repo,
        base: &tree,
        head: &tree,
        changes: &[],
    };
    let mut cases = Vec::new();
    for names in names.chunks(200) {
        let read = |name: &&&str| git(root, &[], &["show", &format!("HEAD:{name}")]);
        let texts: Vec<String> = names.iter().map(|n| read(&n).unwrap_or_default()).collect();
        let groups: Vec<Vec<Text>> = texts.iter().map(|text| vec![Text { part: "body", text }]).collect();
        let found = check_for(version, &groups, &[], Duration::from_secs(600));
        cases.extend(names.iter().zip(found).map(|(name, claims)| Case {
            of: name.to_string(),
            claims,
        }));
    }
    cases
}

fn commits(root: &Path) -> Vec<Case> {
    let log = git(
        root,
        &[],
        &["log", "--no-merges", COMMITS, "--format=%H%x00%P%x00%B%x01"],
    )
    .unwrap_or_default();
    let commits: Vec<[&str; 3]> = log
        .split('\u{1}')
        .filter_map(|c| c.trim_start().split('\0').collect::<Vec<_>>().try_into().ok())
        .collect();
    let repo = Repo::new(root, Cancel::default());
    let (next, cases) = (Mutex::new(commits.iter()), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| loop {
                let commit = next.lock().unwrap().next();
                let Some([sha, parent, message]) = commit else { break };
                // The first commit of a clone has no parent to compare with.
                let Ok(changes) = repo.changes(parent, sha) else {
                    continue;
                };
                let version = Version {
                    repo: &repo,
                    base: parent,
                    head: sha,
                    changes: &changes,
                };
                let groups = [vec![Text {
                    part: "body",
                    text: message,
                }]];
                let claims = check_for(version, &groups, &[], Duration::from_secs(600)).remove(0);
                let of = sha[..10].to_string();
                cases.lock().unwrap().push(Case { of, claims });
            });
        }
    });
    let mut cases = cases.into_inner().unwrap();
    cases.sort_by(|a, b| a.of.cmp(&b.of));
    cases
}

/// `ARGUS_CLAIMS_IN=/folder/of/repositories cargo test -p argus-agent --lib -- --ignored --nocapture claims::corpus`
#[test]
#[ignore = "reads the repositories in $ARGUS_CLAIMS_IN and prints what is not found, to be read by hand"]
fn names_in_real_texts() {
    let folder = PathBuf::from(std::env::var("ARGUS_CLAIMS_IN").expect("ARGUS_CLAIMS_IN"));
    let mut roots: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join(".git").exists())
        .collect();
    roots.sort();
    let mut all = Tally::default();
    for root in roots {
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        for (kind, cases) in [("commits", commits(&root)), ("documents", documents(&root))] {
            let mut tally = Tally::default();
            for case in &cases {
                tally.add(&case.claims);
                for n in &case.claims.not_found {
                    println!("NOT FOUND\t{name}\t{kind}\t{}\t{}\t{}", case.of, n.text, n.why);
                }
            }
            let texts = cases.iter().filter(|c| c.claims != Claims::default()).count();
            println!("SUM\t{name}\t{kind}\t{texts} texts\t{tally:?}");
            all.join(tally);
        }
    }
    println!("SUM\tall\t{all:?}");
    assert!(all.checked > 300, "too few claims to say anything: {all:?}");
}
