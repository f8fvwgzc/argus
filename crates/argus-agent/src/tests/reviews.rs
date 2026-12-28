//! A review from its start to its verdict, and the ways it can end early.

use super::support::*;
use super::*;
use crate::{ChangedFile, Existing, Nearby};
use std::time::{Duration, Instant};

#[test]
fn a_review_reads_side_by_side_reports_and_gives_its_verdict() {
    let repo = change();
    let first = {
        let mut items = vec![think("Reading the change."), call("list_changes", json!({}))];
        items.extend(reads());
        items
    };
    let lab = Setup::of(repo.path()).lab(vec![
        turn(first.clone()),
        // The line is a little off, and another finding quotes what is not there.
        turn(vec![
            finding(json!({ "line": 4 })),
            finding(json!({ "title": "Another", "quote": "    let first = items[9];" })),
        ]),
        turn(vec![say("One problem."), finish("request_changes")]),
    ]);
    let seen = lab.review(branches());
    let review = &seen["review"];
    assert_eq!(review["state"], "idle", "{seen:#}");
    assert_eq!(review["verdict"], "request_changes");
    assert_eq!(review["summary"], "It panics for an empty list.");
    assert_eq!(review["error"], Value::Null);
    assert_eq!(review["title"], "feat/x into main");
    assert_eq!(
        (&review["provider"], &review["model"], &review["effort"]),
        (&json!("openai"), &json!(MODEL), &json!("high"))
    );
    assert_eq!(
        (&review["files"], &review["additions"], &review["deletions"]),
        (&json!(1), &json!(2), &json!(1))
    );
    assert_eq!(review["head"], git(repo.path(), &["rev-parse", "feat/x"]));
    assert_eq!(
        review["stage"],
        json!({ "checks": "none", "merged": false, "deployed": null })
    );
    assert_eq!(
        review["tokens"],
        json!({ "input": 3000, "cached": 2400, "output": 150, "reasoning": 30 })
    );

    let findings = review["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!((&findings[0]["id"], &findings[0]["line"]), (&json!("f1"), &json!(2)));
    assert_eq!(
        (&findings[0]["state"], &findings[0]["reason"]),
        (&json!("open"), &json!(""))
    );

    // The chat: the finding's row is its id, the verdict's row the word and the summary.
    let kinds: Vec<&str> = seen["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "reasoning",
            "tool",
            "tool",
            "tool",
            "finding",
            "tool",
            "assistant",
            "verdict"
        ]
    );
    assert_eq!(rows(&seen, "finding")[0]["text"], "f1");
    let verdict = rows(&seen, "verdict")[0];
    assert_eq!(
        (&verdict["args"], &verdict["text"]),
        (&json!("request_changes"), &review["summary"])
    );
    assert_eq!(rows(&seen, "assistant")[0]["text"], "One problem.");
    let tools = rows(&seen, "tool");
    assert_eq!(
        (&tools[1]["tool"], &tools[1]["args"]),
        (&json!("read_diff"), &json!("src/pay.rs"))
    );
    let shown = tools[1]["output"].as_str().unwrap();
    assert!(
        shown.contains("+2|    let first = items[0];") && !shown.contains("<data"),
        "{shown}"
    );
    assert_eq!(
        (&tools[3]["tool"], &tools[3]["ok"]),
        (&json!("report_finding"), &json!(false))
    );
    let numbers: Vec<i64> = seen["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, (1..=8).collect::<Vec<_>>());

    // No fourth request: the verdict ends the review.
    let got = lab.provider.got();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].path, "/v1/responses");
    assert_eq!(got[0].header("authorization"), format!("Bearer {KEY}"));
    let body = got[0].json();
    assert_eq!(
        (&body["model"], &body["store"], &body["stream"]),
        (&json!(MODEL), &json!(false), &json!(true))
    );
    assert_eq!(body["prompt_cache_key"], "argus-review-p");
    let message = body["input"][0]["content"][0]["text"].as_str().unwrap();
    for part in [
        "feat/x into main",
        "Add the first item by itself",
        "It is faster.",
        "M src/pay.rs  +2 -1",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    // Each request starts with the bytes of the one before.
    for pair in got.windows(2) {
        let start = pair[0].body.strip_suffix("]}").unwrap();
        assert!(pair[1].body.starts_with(start), "the cached start changed");
    }
    // What the provider answered goes back unchanged, reasoning included.
    for item in &first {
        assert!(got[1].body.contains(&item.to_string()), "{item}");
    }
    // The outputs are in the order of the calls.
    let outputs = got[1].outputs();
    assert!(
        outputs[0].contains("top of the repository") || outputs[0].contains("## src"),
        "{}",
        outputs[0]
    );
    assert!(
        outputs[1].contains("+2|") && outputs[2].contains("src/api.rs:2|    total(items).to_string()"),
        "{outputs:#?}"
    );
    let refusal = &got[2].outputs()[4];
    assert!(
        refusal.contains("does not hold that quote") && refusal.contains("2|    let first = items[0];"),
        "{refusal}"
    );
}

#[test]
fn the_start_of_a_request_is_the_same_for_every_review() {
    let (one, two) = (change(), repository(&[("a.py", "x = 1\n")]));
    write(two.path(), "a.py", "x = 2\n");
    let start = |root: &std::path::Path, target: Value| {
        let lab = Setup::of(root).lab(vec![]);
        lab.review(target);
        let body = lab.provider.got()[0].body.clone();
        body[..body.find(r#""input":["#).unwrap()].to_string()
    };
    let path = two.path().canonicalize().unwrap();
    let worktree = json!({ "kind": "worktree", "path": path });
    assert_eq!(start(one.path(), branches()), start(two.path(), worktree));
}

#[test]
fn a_verdict_waits_until_the_change_was_read_and_traced() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![
        // Nothing read yet; then in the same turn as the read, which is as early.
        turn(vec![finish("approve")]),
        turn(vec![
            call("read_diff", json!({ "paths": ["src/pay.rs"] })),
            finish("approve"),
        ]),
        // Read, but nothing beyond the diff.
        turn(vec![finish("approve")]),
        turn(vec![call("search_code", json!({ "pattern": "total(" }))]),
        turn(vec![finding(json!({}))]),
        // A serious finding is open; nothing is merged.
        turn(vec![finish("approve")]),
        turn(vec![finish("revert")]),
        turn(vec![finish("request_changes")]),
    ]);
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    let refused: Vec<String> = rows(&seen, "tool")
        .iter()
        .filter(|i| i["tool"] == "finish_review")
        .map(|i| i["output"].as_str().unwrap().to_string())
        .collect();
    let reasons = [
        "not read yet",
        "not read yet",
        "beyond the diff",
        "does not fit",
        "neither",
    ];
    assert_eq!(refused.len(), reasons.len(), "{refused:#?}");
    for (text, reason) in refused.iter().zip(reasons) {
        assert!(text.contains(reason), "{reason}: {text}");
    }
    assert!(refused[0].contains("src/pay.rs"));
}

#[test]
fn files_left_out_are_named() {
    let repo = change();
    git(repo.path(), &["checkout", "-q", "feat/x"]);
    write(repo.path(), "docs/a.md", "a\n");
    write(repo.path(), "docs/b.md", "b\n");
    write(repo.path(), "package-lock.json", "{}\n");
    std::fs::write(repo.path().join("logo.png"), [0u8, 1, 2, 0, 255]).unwrap();
    commit(repo.path(), "More");
    let skipped = |path: &str| {
        let skipped = json!([{ "path": path, "reason": "only text" }]);
        call(
            "finish_review",
            json!({ "verdict": "approve", "summary": "Fine.", "skipped": skipped }),
        )
    };
    let lab = Setup::of(repo.path()).lab(vec![
        turn(reads()),
        turn(vec![skipped("docs/c.md")]),
        turn(vec![skipped("docs/")]),
    ]);
    let seen = lab.review(branches());
    let left = seen["review"]["skipped"].as_array().unwrap();
    let mut names: Vec<&str> = left.iter().map(|s| s["path"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["docs/a.md", "docs/b.md", "logo.png", "package-lock.json"],
        "{seen:#}"
    );
    let typed = rows(&seen, "tool")[2]["output"].as_str().unwrap().to_string();
    assert!(typed.contains("not one of the changed files"), "{typed}");
}

#[test]
fn a_busy_provider_and_a_lost_connection_are_tried_again() {
    let repo = change();
    let busy = r#"{"error":{"message":"Rate limit reached","code":"rate_limit_exceeded"}}"#;
    let lab = Setup::of(repo.path()).lab(vec![
        Turn::Status(429, vec![("Retry-After", "0")], busy.into()),
        Turn::Broken("Half an ans"),
        turn(vec![say("A whole answer."), reads().remove(0), reads().remove(1)]),
        Turn::Failed("server_error", "Please try again in 1ms."),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]);
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    // The broken text is replaced, not shown twice.
    let said = rows(&seen, "assistant");
    assert_eq!((said.len(), &said[0]["text"]), (1, &json!("A whole answer.")));
    let got = lab.provider.got();
    assert_eq!((&got[0].body, &got[3].body), (&got[2].body, &got[4].body));
}

#[test]
fn an_error_that_no_retry_repairs_ends_the_review_with_the_providers_words() {
    let repo = change();
    let body = r#"{"error":{"message":"The model `stand-in-model` does not exist","code":"model_not_found"}}"#;
    let lab = Setup::of(repo.path()).lab(vec![Turn::Status(404, vec![], body.into())]);
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["state"], "failed");
    let error = seen["review"]["error"].as_str().unwrap();
    assert!(error.contains("does not exist") && error.contains("404"), "{error}");
    assert_eq!(rows(&seen, "error")[0]["text"], error);
    assert_eq!(lab.provider.got().len(), 1);
}

#[test]
fn without_summaries_and_with_a_full_context_the_review_goes_on() {
    let repo = change();
    let no_summary = r#"{"error":{"message":"Your organization must be verified","param":"reasoning.summary"}}"#;
    let long = r#"{"error":{"message":"Too long","code":"context_length_exceeded"}}"#;
    let lab = Setup::of(repo.path()).lab(vec![
        Turn::Status(400, vec![], no_summary.into()),
        turn(reads()),
        turn(vec![call("read_file", json!({ "path": "src/api.rs" }))]),
        Turn::Status(400, vec![], long.into()),
    ]);
    let seen = lab.review(branches());
    let got = lab.provider.got();
    assert_eq!(
        got[0].json()["reasoning"],
        json!({ "effort": "high", "summary": "auto" })
    );
    assert_eq!(got[1].json()["reasoning"], json!({ "effort": "high" }));
    // The outputs here are too short to cut, so it ends with what to do.
    let error = seen["review"]["error"].as_str().unwrap();
    assert!(
        error.contains("Too long") && error.contains("smaller change"),
        "{error}"
    );
}

#[test]
fn old_outputs_are_cut_when_a_request_is_large() {
    let repo = change();
    git(repo.path(), &["checkout", "-q", "feat/x"]);
    let long: String = (0..900)
        .map(|i| format!("pub const N{i}: u64 = {i}; // filler\n"))
        .collect();
    for n in 0..6 {
        write(repo.path(), &format!("src/long{n}.rs"), &long);
    }
    commit(repo.path(), "Long files");
    let read = |n: usize| call("read_diff", json!({ "paths": [format!("src/long{n}.rs")] }));
    let mut first = reads();
    first.extend((0..5).map(read));
    let lab = Setup::of(repo.path()).lab(vec![
        turn(first),
        Turn::Items(vec![read(5)], [200_001, 0, 10]),
        turn(vec![finish("needs_info")]),
        turn(vec![say("Enough.")]),
    ]);
    let seen = lab.review(branches());
    let got = lab.provider.got();
    assert!(got[1].outputs().iter().all(|o| !o.contains("was cut to make room")));
    let after = got[2].outputs();
    let cut = after.iter().filter(|o| o.contains("was cut to make room")).count();
    assert!((1..=6).contains(&cut), "{cut}");
    assert!(after.last().unwrap().contains("N0"), "what was not read yet is whole");
    // From then on the start is fixed again.
    assert!(got[3].body.starts_with(got[2].body.strip_suffix("]}").unwrap()));
    assert!(lab.records().contains("was cut to make room"));
    drop(seen);
}

#[test]
fn stop_is_prompt_during_a_request() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![Turn::Silent]);
    let id = lab.start(branches());
    let until = Instant::now() + Duration::from_secs(20);
    while lab.provider.got().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let since = Instant::now();
    let review = lab.post(&format!("reviews/{id}/stop"), Value::Null);
    assert!(since.elapsed() < Duration::from_secs(2), "{:?}", since.elapsed());
    assert_eq!((&review["state"], &review["error"]), (&json!("stopped"), &Value::Null));
}

#[test]
fn stop_is_prompt_during_a_tool() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    setup.graph = Box::new(|_, tool, _| {
        if tool == "search_symbols" {
            std::thread::sleep(Duration::from_secs(5));
        }
        Ok("late".to_string())
    });
    let lab = setup.lab(vec![turn(vec![call("search_symbols", json!({ "query": "total" }))])]);
    let id = lab.start(branches());
    let tool = |v: &Value| !rows(v, "tool").is_empty();
    let seen = lab.wait(&id, tool);
    assert_eq!(rows(&seen, "tool")[0]["running"], true);
    let since = Instant::now();
    let review = lab.post(&format!("reviews/{id}/stop"), Value::Null);
    assert!(since.elapsed() < Duration::from_secs(2), "{:?}", since.elapsed());
    assert_eq!(review["state"], "stopped");
    let seen = lab.settled(&id);
    assert_eq!(rows(&seen, "tool")[0]["ok"], false);
}

#[test]
fn the_token_limit_stops_before_the_request_that_would_pass_it() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![
        Turn::Items(vec![call("list_changes", json!({}))], [30_000, 0, 100]),
        Turn::Items(
            vec![call("read_file", json!({ "path": "src/api.rs" }))],
            [40_000, 0, 100],
        ),
        turn(vec![finish("approve")]),
    ]);
    lab.post("reviewer", json!({ "max_tokens": 100_000 }));
    let seen = lab.review(branches());
    let review = &seen["review"];
    assert_eq!(
        (&review["state"], &review["verdict"]),
        (&json!("stopped"), &Value::Null),
        "{seen:#}"
    );
    let error = review["error"].as_str().unwrap();
    assert!(error.contains("100000 tokens") && error.contains("Settings"), "{error}");
    assert_eq!(
        lab.provider.left(),
        1,
        "the request that would pass the limit is not sent"
    );
    // It was told in time.
    let last = lab.provider.got()[1].body.clone();
    assert!(last.contains("close to its limit"), "{last}");
}

#[test]
fn a_review_without_a_verdict_says_so() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![turn(vec![say("Looks fine to me.")]), turn(vec![say("Really.")])]);
    let seen = lab.review(branches());
    let review = &seen["review"];
    assert_eq!((&review["state"], &review["verdict"]), (&json!("failed"), &Value::Null));
    assert!(review["error"].as_str().unwrap().contains("without a verdict"));
    let got = lab.provider.got();
    assert_eq!(got.len(), 2, "asked once");
    assert!(got[1].body.contains("[Argus] The review has no verdict yet"));
}

#[test]
fn a_tool_error_goes_to_the_model_and_ends_nothing() {
    let repo = change();
    let bad = json!({
        "id": "fc_x", "type": "function_call", "status": "completed",
        "arguments": "{\"path\":", "call_id": "call_x", "name": "read_file",
    });
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    setup.graph = Box::new(|_, tool, _| match tool {
        "search_symbols" => panic!("a tool that breaks"),
        _ => anyhow::bail!("the graph is busy"),
    });
    let lab = setup.lab(vec![
        turn(vec![
            bad,
            call("no_such_tool", json!({})),
            call("read_file", json!({ "path": "src/none.rs" })),
            call("search_symbols", json!({ "query": "x" })),
            call("find_dependencies", json!({ "target": "x" })),
        ]),
        turn(reads()),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]);
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    let outputs = lab.provider.got()[1].outputs();
    let reasons = [
        "not JSON",
        "no tool called",
        "is not in the head version",
        "failed",
        "busy",
    ];
    for (output, reason) in outputs.iter().zip(reasons) {
        assert!(
            output.starts_with("Error: ") && output.contains(reason),
            "{reason}: {output}"
        );
    }
}

#[test]
fn four_reviews_run_and_a_fifth_is_refused() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab((0..4).map(|_| Turn::Silent).collect());
    let ids: Vec<String> = (0..4).map(|_| lab.start(branches())).collect();
    let fifth = lab.call("POST", "reviews", json!({ "project_id": "p", "target": branches() }));
    assert!(fifth.unwrap_err().to_string().contains("4 reviews are running"));
    for id in ids {
        assert_eq!(
            lab.call("DELETE", &format!("reviews/{id}"), Value::Null).unwrap(),
            json!({ "deleted": true })
        );
        assert!(lab.call("GET", &format!("reviews/{id}"), Value::Null).is_err());
    }
    assert_eq!(lab.get("reviews")["reviews"], json!([]));
    assert_eq!(lab.records(), "");
}

#[test]
fn nothing_to_review_is_said_before_the_model_is_asked() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![]);
    let seen = lab.review(json!({ "kind": "branches", "base": "main", "head": "main" }));
    assert_eq!(seen["review"]["state"], "failed");
    assert!(seen["review"]["error"].as_str().unwrap().contains("nothing to review"));
    assert!(lab.provider.got().is_empty());
}

#[test]
fn one_commit_and_a_worktree_are_reviewed_too() {
    let repo = change();
    let root = repo.path().canonicalize().unwrap();
    let head = git(&root, &["rev-parse", "feat/x"]);
    let script = || {
        vec![
            turn(reads()),
            turn(vec![finding(json!({}))]),
            turn(vec![finish("request_changes")]),
        ]
    };
    let lab = Setup::of(&root).lab(script());
    let seen = lab.review(json!({ "kind": "commits", "base": format!("{head}^"), "head": head }));
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    assert!(seen["review"]["title"]
        .as_str()
        .unwrap()
        .ends_with("Add the first item by itself"));

    // Files that are not committed are read from a snapshot.
    write(&root, "src/pay.rs", PAY_NEW);
    lab.provider.add(script());
    let seen = lab.review(json!({ "kind": "worktree", "path": root }));
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    assert!(seen["review"]["title"]
        .as_str()
        .unwrap()
        .contains("1 file not committed"));
    assert_eq!(
        git(&root, &["status", "--porcelain"]),
        "M src/pay.rs",
        "the index is as it was"
    );
}

#[test]
fn the_model_is_the_users_choice_and_a_conversation_keeps_it() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![]);
    let pick = |model: &str, effort: &str| json!({ "provider": "openai", "model": model, "effort": effort });
    let rule = json!({ "project": "p", "work": "review", "use": pick("by-rule", "low") });
    lab.set("providers", json!({ "rules": [rule] }));
    let begin = |choice: Value| {
        let body = json!({ "project_id": "p", "target": branches(), "use": choice });
        lab.call("POST", "reviews", body)
    };
    let end = || vec![turn(reads()), turn(vec![finish("approve")])];
    let asked_for = || {
        let body = lab.provider.got().last().unwrap().json();
        (body["model"].clone(), body["reasoning"]["effort"].clone())
    };

    lab.provider.add(end());
    let review = begin(Value::Null).unwrap();
    lab.settled(review["id"].as_str().unwrap());
    assert_eq!(asked_for(), (json!("by-rule"), json!("low")));

    lab.provider.add(end());
    let review = begin(pick("chosen", "xhigh")).unwrap();
    let id = review["id"].as_str().unwrap();
    lab.settled(id);
    assert_eq!(asked_for(), (json!("chosen"), json!("xhigh")));
    // Other rules are for other reviews.
    lab.set("providers", json!({ "rules": [], "default": pick("later", "") }));
    lab.provider.add(vec![turn(vec![say("Yes.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Sure?" }));
    let seen = lab.settled(id);
    assert_eq!(asked_for(), (json!("chosen"), json!("xhigh")));
    assert_eq!(seen["review"]["model"], "chosen");

    // What cannot review is refused, never replaced.
    for (choice, why) in [
        (json!({ "provider": "codex" }), "Codex cannot review code"),
        (
            json!({ "provider": "anthropic", "model": "opus" }),
            "Anthropic API has no API key",
        ),
        (json!({ "provider": "openai" }), "choose a model"),
        (json!("openai"), "a choice names a provider"),
    ] {
        let refused = begin(choice).unwrap_err().to_string();
        assert!(refused.contains(why), "{refused}");
    }
    // A conversation never changes its model, also when that one is gone.
    lab.set("providers/openai", json!({ "enabled": false }));
    let message = lab.call("POST", &format!("reviews/{id}/message"), json!({ "text": "And now?" }));
    let refused = message.unwrap_err().to_string();
    assert!(
        refused.contains("OpenAI API is turned off") && refused.contains("start a new review"),
        "{refused}"
    );
}

#[test]
fn a_review_from_before_the_providers_goes_on_at_the_level_that_was_set() {
    let repo = change();
    let mut lab = Setup::of(repo.path()).lab(vec![turn(reads()), turn(vec![finish("approve")])]);
    let model = "stand-in-model";
    lab.set(
        "providers/openai",
        json!({ "models": [{ "id": model, "effort": "xhigh" }] }),
    );
    let id = lab.start(branches());
    lab.settled(&id);
    lab.rewrite(&id, |data| {
        for new in ["provider", "effort"] {
            data["review"].as_object_mut().unwrap().remove(new).unwrap();
        }
        for new in ["own", "began", "told", "retold"] {
            data["private"].as_object_mut().unwrap().remove(new).unwrap();
        }
    });
    lab.set(
        "providers",
        json!({ "default": { "provider": "openai", "model": "later", "effort": "low" } }),
    );
    lab.provider.add(vec![turn(vec![say("Yes.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Sure?" }));
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["effort"], "xhigh", "{seen:#}");
    let body = lab.provider.got().last().unwrap().json();
    assert_eq!(
        (&body["model"], &body["reasoning"]["effort"]),
        (&json!(model), &json!("xhigh"))
    );
}

#[test]
fn the_settings_name_the_model_of_a_project() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![]);
    let pick = |model: &str| json!({ "provider": "openai", "model": model, "effort": "low" });
    let rule = json!({ "project": "p", "work": "review", "use": pick("by-rule") });
    lab.set("providers", json!({ "rules": [rule], "default": pick("for-all") }));
    let model = |path: &str| lab.get(path)["route"]["use"]["model"].clone();
    assert_eq!(model("reviewer"), "for-all");
    assert_eq!(model("reviewer?project=p"), "by-rule");
    assert_eq!(model("reviewer?project=nobody"), "for-all");
    assert_eq!(model("reviewer?project="), "for-all");
}

#[test]
fn candidates_for_repeated_code_are_given_to_be_judged() {
    let repo = change();
    // The new version of the changed file, with the old one beside it.
    let near = |files: &[ChangedFile]| {
        assert_eq!(files.len(), 1);
        assert_eq!(
            (files[0].path.as_str(), files[0].text.as_str()),
            ("src/pay.rs", PAY_NEW)
        );
        assert_eq!(files[0].before.as_deref(), Some(PAY));
        let old = |name: &str, source: &str| Existing {
            name: name.to_string(),
            file: "src/api.rs".to_string(),
            source: source.to_string(),
            why: "wording 0.71".to_string(),
            likeness: 0.71,
        };
        Ok(vec![Nearby {
            what: "function",
            name: "pay.total".to_string(),
            file: "src/pay.rs".to_string(),
            line: 1,
            near: vec![old("api.show", API.trim_end()), old("api.gone", "pub fn gone() {}")],
        }])
    };
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![repo.path().canonicalize().unwrap()];
    setup.nearby = Box::new(near);
    let lab = setup.lab(vec![]);
    lab.review(branches());
    let first = lab.provider.got()[0].json()["input"][0]["content"].to_string();
    let listed = "new function pay.total at src/pay.rs:1\\n  candidate: api.show at src/api.rs:1 (wording 0.71)\\n";
    assert!(first.contains(listed), "{first}");
    // One that is not in the version under review is not named.
    assert!(!first.contains("api.gone"), "{first}");
    assert!(first.contains("The candidates are no findings."), "{first}");
}

#[test]
fn a_review_starts_without_candidates_when_they_cannot_be_had() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![repo.path().canonicalize().unwrap()];
    setup.nearby = Box::new(|_| anyhow::bail!("the graph is broken"));
    let lab = setup.lab(vec![]);
    lab.review(branches());
    let got = lab.provider.got();
    assert!(!got.is_empty() && !got[0].body.contains("candidate"));
}

#[test]
fn the_newest_review_of_some_work_is_found_by_what_it_is_about() {
    use crate::{About, Newest};
    let repo = change();
    let root = repo.path().canonicalize().unwrap();
    let mut first = vec![call("list_changes", json!({}))];
    first.extend(reads());
    let lab = Setup::of(&root).lab(vec![
        turn(first),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]);
    let none = About {
        pull_request: None,
        worktree: None,
        branch: "",
    };
    let of_branch = About {
        branch: "feat/x",
        ..none
    };
    let newest = |about: &About| lab.reviewer.newest(&*lab.host, "p", about);
    assert_eq!(newest(&of_branch), None);

    let seen = lab.review(branches());
    let id = seen["review"]["id"].as_str().unwrap().to_string();
    let made_at = seen["review"]["created_at"].as_i64().unwrap();
    let found = Newest {
        id: id.clone(),
        state: "idle",
        findings: 1,
        made_at,
    };
    assert_eq!(newest(&of_branch), Some(found.clone()));
    assert_eq!(lab.reviewer.newest(&*lab.host, "other", &of_branch), None);
    // Not of work that names nothing, of another branch, of a pull request or of a folder.
    let others = [
        none,
        About { branch: "feat", ..none },
        About { branch: "x", ..none },
        About { branch: "main", ..none },
        About {
            pull_request: Some(7),
            ..none
        },
        About {
            worktree: Some(&root),
            ..none
        },
    ];
    for about in &others {
        assert_eq!(newest(about), None, "{about:?}");
    }
    // A finding the user dismissed is not one to fix.
    let dismissal = json!({ "state": "dismissed", "reason": "Lists are never empty here" });
    lab.post(&format!("reviews/{id}/findings/f1"), dismissal);
    assert_eq!(newest(&of_branch), Some(Newest { findings: 0, ..found }));

    // A later review of the folder, named as the caller has it; nothing answers it.
    write(&root, "src/pay.rs", PAY);
    let second = lab.review(json!({ "kind": "worktree", "path": root }));
    let second_id = second["review"]["id"].as_str().unwrap();
    assert_ne!(second_id, id);
    let of_folder = About {
        worktree: Some(repo.path()),
        ..none
    };
    let found = newest(&of_folder).unwrap();
    assert_eq!(
        (found.id.as_str(), found.state),
        (second_id, second["review"]["state"].as_str().unwrap())
    );
    assert_ne!(found.state, "running");
    // Work that has both gets the newer one.
    let both = About {
        worktree: Some(&root),
        ..of_branch
    };
    assert_eq!(newest(&both).unwrap().id, second_id);
    assert_eq!(newest(&of_branch).unwrap().id, id);
    // The same after a restart of the daemon.
    let reviewer = crate::Reviewer::new();
    assert_eq!(reviewer.newest(&*lab.host, "p", &both).unwrap().id, second_id);

    // A pull request by its number, a branch also as it was fetched, two commits never.
    use crate::review::Target;
    let pull = About {
        pull_request: Some(12),
        ..of_branch
    };
    let branches = |head: &str| Target::Branches {
        base: "main".into(),
        head: head.into(),
    };
    let commits = Target::Commits {
        base: "main".into(),
        head: "feat/x".into(),
    };
    let about = crate::api::is_about;
    assert!(about(&Target::Pr { number: 12 }, &pull) && !about(&Target::Pr { number: 13 }, &pull));
    assert!(!about(&Target::Pr { number: 12 }, &of_branch));
    assert!(about(&branches("origin/feat/x"), &pull) && about(&branches("refs/heads/feat/x"), &pull));
    assert!(!about(&branches("origin/feat/xy"), &pull) && !about(&branches("upstream/x"), &pull));
    assert!(!about(&branches(""), &none) && !about(&commits, &pull));
}
