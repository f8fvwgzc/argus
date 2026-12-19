//! Many packages in one repository, and one system in many repositories.

use super::support::*;
use super::*;
use std::path::Path;

#[test]
fn a_monorepo_is_listed_by_package() {
    let repo = repository(&[
        ("services/orders/package.json", "{}\n"),
        ("services/orders/src/a.ts", "export const a = 1\n"),
        ("services/billing/go.mod", "module billing\n"),
        ("services/billing/main.go", "package main\n"),
        ("infra/main.tf", "a = 1\n"),
    ]);
    let root = repo.path();
    git(root, &["checkout", "-q", "-b", "feat/x"]);
    write(root, "services/orders/src/a.ts", "export const a = 2\n");
    write(root, "services/orders/test/a.test.ts", "test('a')\n");
    write(root, "services/billing/main.go", "package main\n\nfunc main() {}\n");
    write(root, "infra/main.tf", "a = 2\n");
    commit(root, "All of it");
    let lab = Setup::of(root).lab(vec![turn(vec![call("list_changes", json!({}))])]);
    lab.review(branches());
    let output = lab.provider.got()[1].outputs().remove(0);
    for part in [
        "## infra: 1 file, +1 -1",
        "## services/billing (go.mod): 1 file, +2 -0",
        "## services/orders (package.json): 2 files, +2 -1",
        "A services/orders/test/a.test.ts  +1 -0  [test]",
        "4 files in 3 packages.",
    ] {
        assert!(output.contains(part), "{part}: {output}");
    }
}

#[test]
fn consumers_in_another_repository_are_found_with_how_sure_they_are() {
    let repo = change();
    let web = repository(&[("a.ts", "a\n")]);
    // Its graph knows nothing of an endpoint that lives elsewhere; its text does.
    let phone = repository(&[
        ("b.ts", "const a = `${base}/orders`;\nconst b = '/orders/7';\n"),
        ("c.ts", "old('/orders-old')\n"),
    ]);
    let quiet = repository(&[("b.ts", "b\n")]);
    let mut setup = Setup::of(repo.path());
    setup.projects.push(project_at("web", web.path()));
    setup.projects.push(project_at("phone", phone.path()));
    setup.projects.push(project_at("quiet", quiet.path()));
    // A second checkout of `web` holds the same code and is not asked again.
    let copy = web.path().canonicalize().unwrap().join("copy");
    setup.projects[1].worktrees.push(copy.clone());
    setup.roots = setup.projects.iter().map(|p| p.root.clone()).chain([copy]).collect();
    let web_root = setup.projects[1].root.clone();
    setup.graph = Box::new(move |root: &Path, tool, args| {
        if tool != "find_dependencies" {
            return Ok("No stored fact matches.".into());
        }
        assert_eq!(args["target"], "POST /orders");
        if root != web_root {
            return Ok("Nothing named `POST /orders`.\n".into());
        }
        Ok("# Dependencies of endpoint POST /orders\n## Used by (2)\n\
            CALLS_API  a.ts:1-3  function order\n\
            CALLS_API  a.ts:9-9  function again [inferred 0.60]\ncommit abc\n"
            .into())
    });
    let lab = setup.lab(vec![turn(vec![call(
        "find_consumers",
        json!({ "target": "POST /orders" }),
    )])]);
    lab.review(branches());
    let output = lab.provider.got()[1].outputs().remove(0);
    let name = web.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(output.matches(&format!("## {name}")).count(), 1, "{output}");
    assert!(output.contains("function order  [static]"), "{output}");
    assert!(output.contains("function again [inferred 0.60]"), "{output}");
    let written = "b.ts:1|const a = `${base}/orders`;  [unresolved: found as text]";
    assert!(output.contains(written), "{output}");
    assert!(
        !output.contains("/orders/7") && !output.contains("orders-old"),
        "{output}"
    );
    let quiet = quiet.path().file_name().unwrap().to_str().unwrap();
    for part in [
        "2 repositories have uses of the target.",
        "No use found in: ",
        quiet,
        "no proof",
    ] {
        assert!(output.contains(part), "{part}: {output}");
    }
}

#[test]
fn the_graph_says_which_version_it_describes() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    setup.graph = Box::new(|_, tool, args| {
        assert!(args.get("repository").is_none(), "{tool} {args}");
        Ok("# Symbols\n".into())
    });
    let ask = |repository: &str| call("search_symbols", json!({ "query": "total", "repository": repository }));
    let lab = setup.lab(vec![turn(vec![
        call("search_symbols", json!({ "query": "total" })),
        ask("nothing"),
    ])]);
    lab.review(branches());
    let outputs = lab.provider.got()[1].outputs();
    // `main` is checked out, `feat/x` is under review.
    assert!(outputs[0].contains("not the version under review"), "{}", outputs[0]);
    assert!(
        outputs[1].contains("no indexed repository is called `nothing`"),
        "{}",
        outputs[1]
    );
}

#[test]
fn past_reviews_are_found_by_file_and_by_words() {
    let repo = change();
    let script = || {
        vec![
            turn(reads()),
            turn(vec![finding(json!({}))]),
            turn(vec![finish("request_changes")]),
        ]
    };
    let lab = Setup::of(repo.path()).lab(script());
    lab.review(branches());
    let ask = |args: Value| call("past_reviews", args);
    lab.provider.add(vec![turn(vec![
        ask(json!({ "files": ["src/pay.rs"] })),
        ask(json!({ "words": "empty LIST" })),
        ask(json!({ "files": ["src/api.rs"] })),
        ask(json!({ "words": "unicorn", "all_projects": true })),
    ])]);
    lab.review(branches());
    let outputs = lab.provider.got()[4].outputs();
    for found in &outputs[..2] {
        assert!(
            found.contains("An empty list panics (src/pay.rs:2), left open"),
            "{found}"
        );
    }
    for none in &outputs[2..] {
        assert!(none.contains("No earlier review matches"), "{none}");
    }
}
