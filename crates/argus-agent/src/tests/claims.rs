//! What the person gets to know about files, lines and names that are not
//! there, and that the model does not.

use super::support::*;
use super::*;

/// A finding with names and places that are there, and many that are not.
fn loose_finding() -> Value {
    finding(json!({
        "title": "`total` panics for `EmptyBasket`",
        "body": "`grand_total()` at src/pay.rs:40 calls it, and so does src/api.rs:2. `first_item()` is fine.",
        "fix": "Add `guard_empty` to src/pay.rs.",
        "challenge": "Looked at `show_all()`, its only caller: there is no guard.",
    }))
}

fn finish_with(summary: &str) -> Value {
    call(
        "finish_review",
        json!({ "verdict": "request_changes", "summary": summary }),
    )
}

#[test]
fn a_finding_and_the_summary_say_what_was_not_found() {
    let repo = change();
    let mut lab = Setup::of(repo.path()).lab(vec![
        turn(reads()),
        turn(vec![loose_finding()]),
        turn(vec![finish_with(
            "`EmptyBasket` breaks src/pay.rs:2, see `guard_empty`.",
        )]),
    ]);
    let id = lab.start(branches());
    let seen = lab.settled(&id);
    let review = &seen["review"];
    assert_eq!(review["verdict"], "request_changes", "{seen:#}");
    let nowhere = "the name is in no file of this version and not in the diff";
    assert_eq!(
        review["findings"][0]["claims"],
        json!({
            "checked": 7, "confirmed": 2,
            "not_found": [
                { "text": "EmptyBasket", "why": nowhere, "where": "title" },
                { "text": "grand_total()", "why": nowhere, "where": "body" },
                { "text": "src/pay.rs:40", "why": "the file has 4 lines", "where": "body" },
                { "text": "first_item()", "why": nowhere, "where": "body" },
                { "text": "show_all()", "why": nowhere, "where": "challenge" },
            ],
            "unknown": 1, "not_looked_at": 0,
        }),
        "{review:#}"
    );
    assert_eq!(
        review["claims"],
        json!({
            "checked": 2, "confirmed": 1,
            "not_found": [{ "text": "EmptyBasket", "why": nowhere, "where": "summary" }],
            "unknown": 1, "not_looked_at": 0,
        })
    );
    let totals = json!({ "checked": 9, "confirmed": 3, "not_found": 6, "unknown": 2, "not_looked_at": 0 });
    assert_eq!(seen["claim_totals"], totals);
    assert_eq!(lab.get("reviews")["claim_totals"], totals);
    assert_eq!(
        lab.get("reviews?project=other")["claim_totals"],
        json!({ "checked": 0, "confirmed": 0, "not_found": 0, "unknown": 0, "not_looked_at": 0 })
    );

    // The finding is reported as always, and the model hears nothing of it.
    let outputs = lab.provider.got()[2].outputs();
    assert_eq!(outputs.last().unwrap(), "f1 is reported, at line 2.");
    for got in lab.provider.got() {
        for word in ["not_found", "is in no file", "the file has 4 lines", "claim_totals"] {
            assert!(!got.body.contains(word), "{word}: {}", got.body);
        }
    }
    // The same after a restart.
    lab.restart();
    assert_eq!(lab.get(&format!("reviews/{id}")), seen);
}

#[test]
fn a_changed_finding_is_looked_up_again_with_its_challenge() {
    let repo = change();
    let update = |args: Value| {
        let mut all = json!({ "id": "f1", "action": "change", "reason": "wrong name" });
        for (key, value) in args.as_object().unwrap() {
            all[key] = value.clone();
        }
        call("update_finding", all)
    };
    let lab = Setup::of(repo.path()).lab(vec![
        turn(reads()),
        turn(vec![loose_finding()]),
        turn(vec![update(
            json!({ "title": "It panics", "body": "`show()` calls it.", "fix": "Guard it." }),
        )]),
        turn(vec![update(json!({ "severity": "medium" })), finish_with("It panics.")]),
    ]);
    let seen = lab.review(branches());
    let finding = &seen["review"]["findings"][0];
    assert_eq!(
        (&finding["title"], &finding["severity"]),
        (&json!("It panics"), &json!("medium"))
    );
    assert_eq!(
        finding["claims"],
        json!({
            "checked": 2, "confirmed": 1,
            "not_found": [{
                "text": "show_all()", "where": "challenge",
                "why": "the name is in no file of this version and not in the diff",
            }],
            "unknown": 0, "not_looked_at": 0,
        }),
        "{seen:#}"
    );
    assert_eq!(
        seen["review"]["claims"],
        json!({ "checked": 0, "confirmed": 0, "not_found": [], "unknown": 0, "not_looked_at": 0 })
    );
}

#[test]
fn an_answer_in_the_chat_has_its_claims() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![
        turn(reads()),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
        turn(vec![say(
            "`show` at src/api.rs:2 calls it, and `asked_for` at src/api.rs:9 does not. `made_up` neither.",
        )]),
        turn(vec![say("`made_up_too` is never called.")]),
    ]);
    let id = lab.start(branches());
    let before = lab.settled(&id);
    assert!(rows(&before, "verdict")[0]["claims"].is_null());
    let ask = |text: &str| {
        lab.post(&format!("reviews/{id}/message"), json!({ "text": text }));
        lab.settled(&id)
    };
    let seen = ask("Who calls it? And asked_for?");
    let answer = rows(&seen, "assistant")[0];
    let claims = &answer["claims"];
    let names: Vec<&str> = claims["not_found"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["text"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["src/api.rs:9"], "{claims:#}");
    assert_eq!(claims["not_found"][0]["where"], "answer");
    let seen = ask("And that?");
    assert_eq!(
        rows(&seen, "assistant")[1]["claims"]["not_found"][0]["text"],
        "made_up_too"
    );
    // All answers count, and the findings as well.
    let count = |v: &Value, what: &str| v["claim_totals"][what].as_u64().unwrap();
    assert_eq!(count(&seen, "not_found"), count(&before, "not_found") + 2);
    assert_eq!(seen["claim_totals"], lab.get("reviews")["claim_totals"]);
}

#[test]
fn a_review_from_before_the_check_loads_without_claims() {
    let repo = change();
    let mut lab = Setup::of(repo.path()).lab(vec![
        turn(reads()),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]);
    let id = lab.start(branches());
    lab.settled(&id);
    lab.rewrite(&id, |data| {
        for (at, name) in [
            ("/review", "claims"),
            ("/review/findings/0", "claims"),
            ("/private", "challenges"),
            ("/private", "chat"),
        ] {
            data.pointer_mut(at)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(name)
                .unwrap();
        }
    });
    let seen = lab.get(&format!("reviews/{id}"));
    assert_eq!(seen["review"]["verdict"], "request_changes");
    assert!(seen["review"]["claims"].is_null() && seen["review"]["findings"][0]["claims"].is_null());
    assert_eq!(seen["claim_totals"]["checked"], 0);
    assert_eq!(lab.get("reviews")["reviews"].as_array().unwrap().len(), 1);
}
