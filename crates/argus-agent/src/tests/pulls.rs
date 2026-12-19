//! Pull requests through a `gh` that answers from files.

use super::support::*;
use super::*;
use std::path::PathBuf;

/// A clone that does not have the commits of pull request 7, whose `origin`
/// has them as GitHub does.
struct Hub {
    _origin: TempDir,
    _place: TempDir,
    clone: PathBuf,
    base: String,
    head: String,
}

fn hub() -> Hub {
    let origin = change();
    let root = origin.path();
    let head = git(root, &["rev-parse", "feat/x"]);
    let base = git(root, &["rev-parse", "main"]);
    git(root, &["update-ref", "refs/pull/7/head", &head]);
    git(root, &["branch", "-q", "-D", "feat/x"]);
    let place = tempfile::tempdir().unwrap();
    let clone = place.path().join("clone");
    let from = format!("file://{}", root.display());
    git(place.path(), &["clone", "-q", &from, clone.to_str().unwrap()]);
    Hub {
        _origin: origin,
        _place: place,
        clone,
        base,
        head,
    }
}

/// The answers of `gh` for pull request 7.
fn gh(hub: &Hub, state: &str) -> FakeGh {
    let checks = json!([
        { "status": "COMPLETED", "conclusion": "FAILURE", "name": "test" },
        { "status": "COMPLETED", "conclusion": "SUCCESS", "name": "lint" },
    ]);
    let pull = json!({
        "number": 7, "title": "Sum faster", "body": "Adds the first item by itself.\n\nCloses #3",
        "author": { "login": "ada" }, "baseRefName": "main", "baseRefOid": hub.base,
        "headRefName": "feat/x", "headRefOid": hub.head, "url": "https://github.com/o/r/pull/7",
        "state": state, "isDraft": false, "updatedAt": "2026-12-01T10:00:00Z",
        "mergeCommit": if state == "MERGED" { json!({ "oid": hub.head }) } else { Value::Null },
        "reviewDecision": "", "statusCheckRollup": checks,
        "closingIssuesReferences": [{ "number": 3, "url": "https://github.com/o/r/issues/3" }],
    });
    let files = [
        ("user.json", json!({ "login": "ada" })),
        ("pull.json", pull.clone()),
        ("pulls.json", json!([pull])),
        (
            "issue.json",
            json!({ "number": 3, "title": "Sum is slow", "body": "It takes long for big lists." }),
        ),
        (
            "checks.json",
            json!([
                { "bucket": "fail", "name": "test", "state": "FAILURE", "workflow": "CI", "description": "",
                  "link": "https://github.com/o/r/actions/runs/11/job/42" },
                { "bucket": "pass", "name": "lint", "state": "SUCCESS", "workflow": "CI", "description": "", "link": "" },
            ]),
        ),
        (
            "deployments.json",
            json!([{ "id": 5, "sha": hub.head, "environment": "production", "created_at": "2026-12-02T10:00:00Z" }]),
        ),
        (
            "statuses.json",
            json!([{ "state": "success", "environment_url": "https://example.com" }]),
        ),
        (
            "posted.json",
            json!({ "html_url": "https://github.com/o/r/pull/7#pullrequestreview-1" }),
        ),
    ];
    let mut files: Vec<(&str, String)> = files.iter().map(|(name, v)| (*name, v.to_string())).collect();
    files.push((
        "log.txt",
        "test\tRun cargo test\t2026-12-01T10:00:00.0000000Z thread 'empty' panicked: index out of bounds\n".into(),
    ));
    let cases = r#"
"api user") cat "$here/user.json";;
"pr list "*) cat "$here/pulls.json";;
"pr view 7 "*) cat "$here/pull.json";;
"pr checks 7 "*) cat "$here/checks.json"; exit 1;;
"issue view https://github.com/o/r/issues/3 "*) cat "$here/issue.json";;
"run view --job 42 --log-failed") cat "$here/log.txt";;
"api repos/{owner}/{repo}/deployments?"*) cat "$here/deployments.json";;
"api repos/{owner}/{repo}/deployments/5/statuses?"*) cat "$here/statuses.json";;
"api --method POST repos/{owner}/{repo}/pulls/7/reviews --input -") cat > "$here/sent.json"; cat "$here/posted.json";;"#;
    FakeGh::new(cases, &files)
}

fn lab(hub: &Hub, gh: &FakeGh, turns: Vec<Turn>) -> Lab {
    let mut setup = Setup::of(&hub.clone);
    setup.gh = Some(gh.path());
    setup.lab(turns)
}

fn pull() -> Value {
    json!({ "kind": "pr", "number": 7 })
}

#[test]
fn a_merged_pull_request_with_failing_checks_that_is_deployed() {
    let hub = hub();
    let gh = gh(&hub, "MERGED");
    let mut reads = reads();
    reads.push(call("pr_info", json!({})));
    let lab = lab(
        &hub,
        &gh,
        vec![
            turn(reads),
            turn(vec![finding(json!({}))]),
            // The checks fail, so they have to be read first.
            turn(vec![finish("revert")]),
            turn(vec![call("ci_checks", json!({})), call("deployments", json!({}))]),
            turn(vec![finish("revert")]),
        ],
    );
    let refs = git(&hub.clone, &["for-each-ref"]);
    let seen = lab.review(pull());
    let review = &seen["review"];
    assert_eq!(review["verdict"], "revert", "{seen:#}");
    assert_eq!(review["title"], "#7 Sum faster");
    assert_eq!((&review["base"], &review["head"]), (&json!(hub.base), &json!(hub.head)));
    assert_eq!(
        review["stage"],
        json!({ "checks": "fail", "merged": true, "deployed": "production" })
    );
    assert_eq!(
        git(&hub.clone, &["for-each-ref"]),
        refs,
        "no branch and no tag was made"
    );

    let got = lab.provider.got();
    let first = got[0].json()["input"][0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    for part in ["Sum faster", "Closes #3", "Sum is slow", "Checks: fail. Merged: yes."] {
        assert!(first.contains(part), "{part}: {first}");
    }
    assert!(got[3].outputs()[4].contains("read them with ci_checks first"));
    let outputs = got[4].outputs();
    assert!(
        outputs[5].contains("fail  test") && outputs[5].contains("index out of bounds"),
        "{}",
        outputs[5]
    );
    assert!(!outputs[5].contains("2026-12-01T10:00"), "the times of the log are cut");
    assert!(
        outputs[6].contains("production") && outputs[6].contains("success"),
        "{}",
        outputs[6]
    );
}

#[test]
fn a_review_is_shown_and_then_posted_as_it_was_shown() {
    let hub = hub();
    let gh = gh(&hub, "OPEN");
    let outside = json!({
        "title": "The caller trusts it", "file": "src/api.rs", "quote": "    total(items).to_string()",
        "body": "Ask @ada about it.", "kind": "design", "severity": "low", "confidence": "guess",
    });
    let dropped =
        json!({ "title": "Wrong", "kind": "test", "line": 3, "quote": "    first + items[1..].iter().sum::<u64>()" });
    let lab = lab(
        &hub,
        &gh,
        vec![
            turn(vec![
                reads().remove(0),
                call("read_file", json!({ "path": "src/api.rs" })),
                call("ci_checks", json!({})),
            ]),
            turn(vec![finding(json!({})), finding(outside), finding(dropped)]),
            turn(vec![finish("request_changes")]),
        ],
    );
    let id = lab.start(pull());
    let path = format!("reviews/{id}/github");
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["findings"].as_array().unwrap().len(), 3, "{seen:#}");
    lab.post(&format!("reviews/{id}/findings/f3"), json!({ "state": "dismissed" }));

    let shown = lab.get(&path);
    assert_eq!(shown["event"], "COMMENT");
    let comments = shown["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 1, "{shown:#}");
    assert_eq!(
        (&comments[0]["path"], &comments[0]["line"]),
        (&json!("src/pay.rs"), &json!(2))
    );
    let body = shown["body"].as_str().unwrap();
    // A line outside the diff cannot take a comment, so it is in the text.
    assert!(
        body.contains("Changes required") && body.contains("`src/api.rs:2`"),
        "{body}"
    );
    assert!(!body.contains("@ada") && !shown.to_string().contains("Wrong"), "{body}");
    assert!(!gh.file("calls.txt").contains("--method"), "looking posts nothing");

    assert!(lab.call("POST", &path, json!({ "event": "MERGE" })).is_err());
    let posted = lab.post(&path, json!({ "event": "REQUEST_CHANGES" }));
    assert_eq!(
        posted,
        json!({ "url": "https://github.com/o/r/pull/7#pullrequestreview-1" })
    );
    let sent: Value = serde_json::from_str(&gh.file("sent.json")).unwrap();
    assert_eq!(
        (&sent["event"], &sent["commit_id"]),
        (&json!("REQUEST_CHANGES"), &json!(hub.head))
    );
    assert_eq!((&sent["body"], &sent["comments"]), (&shown["body"], &shown["comments"]));
    assert_eq!(lab.get(&format!("reviews/{id}"))["review"]["posted_url"], posted["url"]);
    let again = lab
        .call("POST", &path, json!({ "event": "REQUEST_CHANGES" }))
        .unwrap_err();
    assert!(again.to_string().contains("already"), "{again}");
    assert_eq!(gh.file("calls.txt").matches("--method POST").count(), 1);
}

#[test]
fn a_refused_post_can_be_tried_again_and_other_targets_have_none() {
    let hub = hub();
    let answers = gh(&hub, "OPEN");
    let script = || {
        vec![
            turn({
                let mut r = reads();
                r.push(call("ci_checks", json!({})));
                r
            }),
            turn(vec![finding(json!({}))]),
            turn(vec![finish("request_changes")]),
        ]
    };
    let lab = lab(&hub, &answers, vec![Turn::Silent]);
    let id = lab.start(pull());
    let refused = lab
        .call("GET", &format!("reviews/{id}/github"), Value::Null)
        .unwrap_err();
    assert!(refused.to_string().contains("still working"), "{refused}");
    lab.post(&format!("reviews/{id}/stop"), Value::Null);
    let refused = lab
        .call("GET", &format!("reviews/{id}/github"), Value::Null)
        .unwrap_err();
    assert!(refused.to_string().contains("no verdict"), "{refused}");

    let lab = Lab {
        provider: Provider::new(script()),
        ..lab
    };
    lab.connect(json!({ "base_url": lab.provider.base_url, "api_key": KEY }));
    let id = lab.start(pull());
    let path = format!("reviews/{id}/github");
    lab.settled(&id);
    let gone = std::fs::read(answers.path()).unwrap();
    std::fs::write(
        answers.path(),
        "#!/bin/sh\necho 'HTTP 422: not on your own pull request' >&2\nexit 1\n",
    )
    .unwrap();
    let refused = lab
        .call("POST", &path, json!({ "event": "APPROVE" }))
        .unwrap_err()
        .to_string();
    assert!(refused.contains("not on your own pull request"), "{refused}");
    assert_eq!(lab.get(&format!("reviews/{id}"))["review"]["posted_url"], Value::Null);
    std::fs::write(answers.path(), gone).unwrap();
    lab.post(&path, json!({ "event": "APPROVE" }));

    git(&hub.clone, &["branch", "feat/x", &hub.head]);
    lab.provider.add(vec![
        turn(reads()),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]);
    let seen = lab.review(branches());
    let path = format!("reviews/{}/github", seen["review"]["id"].as_str().unwrap());
    let refused = lab.call("GET", &path, Value::Null).unwrap_err().to_string();
    assert!(refused.contains("only the review of a pull request"), "{refused}");
}

#[test]
fn targets_and_settings_with_and_without_gh() {
    let hub = hub();
    let answers = gh(&hub, "OPEN");
    let lab1 = lab(&hub, &answers, vec![]);
    let settings = lab1.get("reviewer");
    assert_eq!(settings["gh"], json!({ "path": answers.path(), "login": "ada" }));
    let keys: Vec<&String> = settings.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["route", "max_tokens", "gh"]);
    assert_eq!(settings["max_tokens"], 2_000_000);
    assert_eq!(
        (&settings["route"]["provider"], &settings["route"]["label"]),
        (&json!("OpenAI API"), &json!("stand-in-model · high"))
    );
    let targets = lab1.get("reviewer/targets?project=p");
    assert_eq!(
        targets["prs"],
        json!([{
            "number": 7, "title": "Sum faster", "author": "ada", "base": "main", "head": "feat/x",
            "url": "https://github.com/o/r/pull/7", "draft": false, "updated_at": 1_796_119_200, "checks": "fail",
        }])
    );
    assert_eq!(
        (&targets["default_branch"], &targets["error"]),
        (&json!("main"), &Value::Null)
    );
    assert_eq!(targets["commits"][0]["sha"], json!(hub.base));
    assert!(
        targets["branches"].as_array().unwrap().contains(&json!("main")),
        "{targets}"
    );
    drop(lab1);

    let lab = Setup::of(&hub.clone).lab(vec![turn(vec![
        call("pr_info", json!({})),
        call("ci_checks", json!({})),
        call("deployments", json!({})),
    ])]);
    assert_eq!(lab.get("reviewer")["gh"], json!({ "path": null, "login": null }));
    let targets = lab.get("reviewer/targets?project=p");
    assert!(targets["error"].as_str().unwrap().contains("gh"), "{targets}");
    assert_eq!(targets["prs"], json!([]));
    let seen = lab.review(pull());
    assert!(
        seen["review"]["error"].as_str().unwrap().contains("not installed"),
        "{seen:#}"
    );
    git(
        &hub.clone,
        &["fetch", "-q", "origin", "refs/pull/7/head:refs/heads/feat/x"],
    );
    lab.review(branches());
    let outputs = lab.provider.got()[1].outputs();
    assert!(outputs[0].contains("not of a pull request"), "{outputs:#?}");
    assert!(outputs[1].contains("not installed") && outputs[2].contains("not installed"));
}

#[test]
fn commits_that_cannot_be_fetched_are_said() {
    let hub = hub();
    let answers = gh(&hub, "OPEN");
    git(
        &hub.clone,
        &["remote", "set-url", "origin", "file:///no/such/repository"],
    );
    let lab = lab(&hub, &answers, vec![]);
    let seen = lab.review(pull());
    let error = seen["review"]["error"].as_str().unwrap();
    assert!(error.contains("pull request #7 could not be fetched"), "{error}");
    assert!(lab.provider.got().is_empty());
}
