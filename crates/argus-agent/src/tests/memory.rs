//! What a review leaves behind for later work, and what it gets of it.

use super::support::*;
use super::*;
use argus_memory::{related_episodes, remember_episode, Episode};

#[test]
fn a_finished_review_is_remembered_and_earlier_work_is_told() {
    let repo = change();
    let script = || {
        vec![
            turn(reads()),
            turn(vec![finding(json!({}))]),
            turn(vec![finish("request_changes")]),
        ]
    };
    let lab = Setup::of(repo.path()).lab(script());
    let run = Episode {
        project_id: "p".into(),
        of: "issue-1".into(),
        title: "Make total faster".into(),
        work: "work".into(),
        model: "GPT-6-Luna · high".into(),
        answer: "total now adds the first item by itself.".into(),
        files: vec!["src/pay.rs".into()],
        ok: true,
        at: 1_760_000_000,
        ..Episode::default()
    };
    let elsewhere = Episode {
        project_id: "q".into(),
        of: "issue-2".into(),
        title: "Other project".into(),
        ..run.clone()
    };
    for episode in [&run, &elsewhere] {
        remember_episode(lab.host.store(), episode).unwrap();
    }
    let seen = lab.review(branches());
    let first = |at: usize| {
        let body = lab.provider.got()[at].json();
        body["input"][0]["content"][0]["text"].as_str().unwrap().to_string()
    };
    let told = first(0);
    assert!(
        told.contains("## Related earlier work here\n- 2025-10-09, work on \"Make total faster\""),
        "{told}"
    );
    assert!(told.contains("adds the first item") && !told.contains("Other project"));
    let fence = told.rsplit("<data ").next().unwrap().split(':').next().unwrap();
    let inside = told.rfind("Related earlier work").unwrap() < told.rfind(&format!("</data {fence}>")).unwrap();
    assert!(inside, "it is data: {told}");

    let files = ["src/pay.rs".to_string()];
    let kept = related_episodes(lab.host.store(), "p", "", &files, &[], "issue-1", 9);
    assert_eq!(kept.len(), 1, "{kept:#?}");
    let review = &seen["review"];
    assert_eq!((&json!(kept[0].of), kept[0].work.as_str()), (&review["id"], "review"));
    assert_eq!(
        (kept[0].title.as_str(), kept[0].asked.as_str()),
        ("feat/x into main", "feat/x into main")
    );
    assert_eq!(
        kept[0].answer,
        "It panics for an empty list.\n\nVerdict: Changes required"
    );
    assert_eq!(
        (&kept[0].files[..], kept[0].model.as_str()),
        (&files[..], "stand-in-model · high")
    );
    assert_eq!((kept[0].tokens, kept[0].ok), (3150, true));

    // A later verdict takes the place of the first.
    let id = review["id"].as_str().unwrap();
    let withdraw = json!({ "id": "f1", "action": "withdraw", "reason": "It is guarded." });
    lab.provider.add(vec![
        turn(vec![call("update_finding", withdraw)]),
        turn(vec![finish("approve")]),
        turn(vec![say("You are right.")]),
    ]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "It is guarded." }));
    let seen = lab.settled(id);
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    let kept = related_episodes(lab.host.store(), "p", "feat/x into main", &files, &[], "issue-1", 9);
    assert_eq!(kept.len(), 1, "{kept:#?}");
    assert!(kept[0].answer.ends_with("Verdict: Approve"));

    // The next review is told of the work, and of this review once.
    lab.provider.add(script());
    let asked = lab.provider.got().len();
    lab.review(branches());
    let told = first(asked);
    assert!(told.contains("Make total faster"));
    assert_eq!(told.matches("It panics for an empty list").count(), 0, "{told}");
}

#[test]
fn a_review_without_findings_is_remembered_with_the_files_it_read() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![turn(reads()), turn(vec![finish("approve")])]);
    lab.review(branches());
    let of = |file: &str| related_episodes(lab.host.store(), "p", "", &[file.to_string()], &[], "", 9);
    let kept = of("src/pay.rs");
    assert_eq!(kept.len(), 1, "{kept:#?}");
    assert!(kept[0].answer.ends_with("Verdict: Approve"));
    assert!(of("src/api.rs").is_empty(), "it is not part of the change");
}

#[test]
fn nothing_is_told_of_a_review_that_was_deleted() {
    let repo = change();
    let script = || {
        vec![
            turn(reads()),
            turn(vec![finding(json!({}))]),
            turn(vec![finish("request_changes")]),
        ]
    };
    let mut twice = script();
    twice.extend(script());
    let lab = Setup::of(repo.path()).lab(twice);
    let (one, two) = (lab.review(branches()), lab.review(branches()));
    let id = |seen: &Value| seen["review"]["id"].as_str().unwrap().to_string();
    let files = ["src/pay.rs".to_string()];
    let kept = || {
        let found = related_episodes(lab.host.store(), "p", "", &files, &[], "", 9);
        found.into_iter().map(|e| e.of).collect::<Vec<_>>()
    };
    assert_eq!(kept().len(), 2);
    lab.call("DELETE", &format!("reviews/{}", id(&one)), Value::Null)
        .unwrap();
    assert_eq!(kept(), [id(&two)]);
}
