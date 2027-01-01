//! A review by a model of the Anthropic API: what is sent, what goes back, and
//! every way an answer can end.

use super::messages::*;
use super::support::{call, rows, Got, Lab, Setup, KEY};
use super::*;
use crate::tests::support::Turn;
use std::time::{Duration, Instant};

/// A review of [`change`] by Claude, ready to start.
fn lab(root: &std::path::Path, turns: Vec<Turn>) -> Lab {
    let lab = Setup::of(root).lab(turns);
    let pick = claude(&lab);
    lab.set("providers", json!({ "default": pick }));
    lab
}

fn looks() -> Vec<Value> {
    reads().into_iter().map(tool_use).collect()
}

fn verdict(word: &str) -> Turn {
    turn(&[tool_use(finish(word))])
}

#[test]
fn a_whole_review_sends_back_what_it_got() {
    let repo = change();
    let mut first = vec![thinking("Reading the change."), text("I read it.")];
    first.extend(looks());
    let second = vec![
        thinking(""),
        tool_use(finding(json!({}))),
        tool_use(call("read_file", json!({ "path": "src/none.rs" }))),
    ];
    let lab = lab(
        repo.path(),
        vec![turn(&first), turn(&second), verdict("request_changes")],
    );
    let seen = lab.review(branches());
    let review = &seen["review"];
    assert_eq!(
        (&review["state"], &review["verdict"]),
        (&json!("idle"), &json!("request_changes")),
        "{seen:#}"
    );
    assert_eq!(
        (&review["provider"], &review["model"], &review["effort"]),
        (&json!("anthropic"), &json!(CLAUDE), &json!("high"))
    );
    assert_eq!(
        review["tokens"],
        json!({ "input": 3000, "cached": 2400, "output": 150, "reasoning": 30 })
    );
    assert_eq!(review["findings"].as_array().unwrap().len(), 1);
    assert_eq!(
        rows(&seen, "reasoning").len(),
        1,
        "thinking without a summary has no row"
    );
    assert_eq!(rows(&seen, "reasoning")[0]["text"], "Reading the change.");
    assert_eq!(rows(&seen, "assistant")[0]["text"], "I read it.");

    let got = lab.provider.got();
    assert_eq!(got.len(), 3);
    assert!(got[0].path.starts_with("/v1/messages"), "{}", got[0].path);
    assert_eq!(got[0].header("authorization"), format!("Bearer {KEY}"));
    assert!(got[0]
        .header("anthropic-beta")
        .contains("server-side-fallback-2026-07-01"));
    let body = got[0].json();
    assert_eq!((&body["model"], &body["stream"]), (&json!(CLAUDE), &json!(true)));
    assert_eq!(body["thinking"], json!({ "type": "adaptive", "display": "summarized" }));
    assert_eq!(body["output_config"], json!({ "effort": "high" }));
    assert_eq!(body["fallbacks"], "default");
    assert!(body["max_tokens"].as_u64().unwrap() >= 32_000);

    // The history only grows, and what was sent once is sent with the same bytes.
    for pair in got.windows(2) {
        let (before, after) = (history(&pair[0]), history(&pair[1]));
        assert_eq!(json!(after[..before.len()]).to_string(), json!(before).to_string());
        for part in ["system", "tools"] {
            assert_eq!(pair[0].json()[part].to_string(), pair[1].json()[part].to_string());
        }
    }
    // Every block goes back as it came: its thinking, its signature, its calls.
    let messages = history(&got[2]);
    assert_eq!(messages[1]["content"], json!(first));
    assert_eq!(messages[3]["content"], json!(second));
    // One mark after the instructions, one at the end of the conversation, one at the end of the
    // request before.
    for (place, request) in got.iter().enumerate() {
        let body = request.json();
        assert_eq!(body.to_string().matches("cache_control").count(), 2 + place.min(1));
        assert!(body["system"][0].get("cache_control").is_some());
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert!(last["content"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .get("cache_control")
            .is_some());
    }
    // All outputs of a turn are in one message, right after the calls.
    let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant", "user"]);
    let outputs = results(&got[2]);
    assert_eq!(outputs.len(), 4);
    assert!(outputs[0]["content"].as_str().unwrap().contains("+2|"));
    assert_eq!(outputs[2].get("is_error"), None, "{}", outputs[2]);
    assert_eq!(outputs[3]["is_error"], true);
    assert_eq!(outputs[3]["tool_use_id"], second[2]["id"]);
}

#[test]
fn a_call_that_is_not_json_is_answered_with_an_error() {
    let repo = change();
    let mut half = looks();
    half.push(json!({ "type": "tool_use", "id": "toolu_x", "name": "read_file", "input": "{\"path\": \"src/ap" }));
    let lab = lab(repo.path(), vec![turn(&half), verdict("approve")]);
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    let output = results(&lab.provider.got()[1])[2].clone();
    assert_eq!(output["is_error"], true);
    assert!(output["content"].as_str().unwrap().contains("not JSON"), "{output}");
}

#[test]
fn an_answer_that_was_cut_runs_no_call_and_the_review_can_go_on() {
    let repo = change();
    let mut cut = vec![thinking("Long."), text("So far it looks")];
    cut.extend(looks());
    let lab = lab(repo.path(), vec![ends(&cut, "max_tokens")]);
    let id = lab.start(branches());
    let seen = lab.settled(&id);
    let error = seen["review"]["error"].as_str().unwrap();
    assert_eq!(seen["review"]["state"], "failed");
    assert!(
        error.contains("the answer was cut") && error.contains("send a message"),
        "{error}"
    );
    assert!(rows(&seen, "tool").is_empty(), "{seen:#}");

    lab.provider.add(vec![turn(&[text("It is fine.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["state"], "idle", "{seen:#}");
    let sent = history(&lab.provider.got()[1]);
    assert_eq!(sent[1]["content"], json!(cut[..2]), "up to its last text");
    assert_eq!(sent[2]["content"][0]["text"], "Go on.");
}

#[test]
fn a_refusal_is_an_error_and_leaves_nothing_behind() {
    let repo = change();
    let details = json!({ "type": "refusal", "category": "cyber", "explanation": "It could do harm." });
    let stop = json!({ "stop_reason": "refusal", "stop_details": details });
    let half = begin(CLAUDE, [1, 0, 0]) + &blocks_of(&[text("First I")]);
    let lab = lab(
        repo.path(),
        vec![Turn::Stream(half + &end(stop, json!({ "output_tokens": 3 })))],
    );
    let id = lab.start(branches());
    let seen = lab.settled(&id);
    let error = seen["review"]["error"].as_str().unwrap();
    assert_eq!(error, "claude-opus-5-5 declined to answer (cyber): It could do harm.");
    assert_eq!(rows(&seen, "assistant")[0]["ok"], false);
    lab.provider.add(vec![turn(&[text("Yes.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Again?" }));
    lab.settled(&id);
    assert!(!lab.provider.got()[1].body.contains("First I"));
}

#[test]
fn another_model_that_takes_over_is_named_and_its_answer_goes_on() {
    let repo = change();
    let other = "claude-opus-4-8";
    let (from, to) = (json!({ "model": CLAUDE }), json!({ "model": other }));
    let takeover =
        json!({ "type": "fallback", "from": from, "to": to, "trigger": { "type": "refusal", "category": "cyber" } });
    let dropped = [thinking("Of the first."), tool_use(reads().remove(0))];
    let mut blocks = vec![dropped[0].clone(), text("I look"), dropped[1].clone(), takeover.clone()];
    blocks.extend([text(" at it."), thinking("Of the second.")]);
    blocks.extend(looks());
    let usage = json!({ "output_tokens": 50, "iterations": [
        { "type": "message", "model": CLAUDE, "input_tokens": 900, "output_tokens": 5, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 },
        { "type": "fallback_message", "model": other, "input_tokens": 50, "output_tokens": 50, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 },
    ] });
    let tail = |stop: &str| end(json!({ "stop_reason": stop }), usage.clone());
    let lab = lab(
        repo.path(),
        vec![
            Turn::Stream(begin(CLAUDE, [50, 0, 0]) + &blocks_of(&blocks) + &tail("tool_use")),
            // The same model again: its name is not said twice.
            Turn::Stream(begin(other, [50, 0, 0]) + &blocks_of(&[tool_use(finish("approve"))]) + &tail("tool_use")),
        ],
    );
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    assert_eq!(seen["review"]["model"], CLAUDE, "the review stays with its model");
    let named: Vec<&Value> = rows(&seen, "tool")
        .into_iter()
        .filter(|i| i["tool"] == "other_model")
        .collect();
    assert_eq!(named.len(), 1);
    assert_eq!(
        named[0]["args"],
        "claude-opus-4-8 answered, because claude-opus-5-5 declined"
    );
    // The sentence that two models wrote is one message.
    let said = rows(&seen, "assistant");
    assert_eq!((said.len(), &said[0]["text"]), (1, &json!("I look at it.")));
    // What the first one thought and called does not go back; the rest does.
    let back = history(&lab.provider.got()[1])[1]["content"].clone();
    let mut kept = vec![text("I look"), takeover, text(" at it."), thinking("Of the second.")];
    kept.extend(blocks[6..].to_vec());
    assert_eq!(back, json!(kept));
    assert_eq!(results(&lab.provider.got()[1]).len(), 2);
}

#[test]
fn a_busy_provider_a_lost_stream_and_a_pause_are_gone_through() {
    let repo = change();
    let busy = |kind: &str| json!({ "type": "error", "error": { "type": kind, "message": "Later" } }).to_string();
    let half = begin(CLAUDE, [1000, 0, 0]) + &blocks_of(&[text("Half an ans")]);
    let overloaded = format!("event: error\ndata: {}\n\n", busy("overloaded_error"));
    let lab = lab(
        repo.path(),
        vec![
            Turn::Status(429, vec![("retry-after", "0")], busy("rate_limit_error")),
            Turn::Status(529, vec![], busy("overloaded_error")),
            Turn::Stream(half),
            Turn::Stream(begin(CLAUDE, [1000, 0, 0]) + &overloaded),
            ends(&[thinking("Wait."), text("A whole answer.")], "pause_turn"),
            turn(&looks()),
            verdict("approve"),
        ],
    );
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    let said = rows(&seen, "assistant");
    assert_eq!((said.len(), &said[0]["text"]), (1, &json!("A whole answer.")));
    let got = lab.provider.got();
    assert!(got[..5].iter().all(|g| g.body == got[0].body), "the same request again");
    // What the lost attempts read is counted too.
    assert_eq!(seen["review"]["tokens"]["input"], 2 * 1000 + 3 * 1000);
    let paused = history(&got[5]);
    assert_eq!(
        paused.last().unwrap()["content"],
        json!([thinking("Wait."), text("A whole answer.")])
    );
}

#[test]
fn errors_say_what_is_wrong() {
    let repo = change();
    let body = |kind: &str, message: &str| json!({ "type": "error", "error": { "type": kind, "message": message } });
    for (status, kind, message, expected) in [
        (
            401,
            "authentication_error",
            format!("invalid x-api-key {KEY}"),
            "refused the API key",
        ),
        (
            400,
            "invalid_request_error",
            "Your credit balance is too low".into(),
            "no credit left",
        ),
        (402, "billing_error", "Pay first".into(), "no credit left"),
        (
            404,
            "not_found_error",
            "model: x".into(),
            "has no model claude-opus-5-5",
        ),
        (
            400,
            "invalid_request_error",
            "prompt is too long: 9 tokens > 8 maximum".into(),
            "Review a smaller change",
        ),
    ] {
        let lab = lab(
            repo.path(),
            vec![Turn::Status(status, vec![], body(kind, &message).to_string())],
        );
        let seen = lab.review(branches());
        let error = seen["review"]["error"].as_str().unwrap();
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(!lab.records().contains(KEY) && !error.contains(KEY));
        assert_eq!(lab.provider.got().len(), 1, "{expected}: not tried again");
    }
}

#[test]
fn old_outputs_are_left_out_by_the_provider_and_the_history_stays_whole() {
    let repo = change();
    git(repo.path(), &["checkout", "-q", "feat/x"]);
    let long: String = (0..900)
        .map(|i| format!("pub const N{i}: u64 = {i}; // filler\n"))
        .collect();
    for n in 0..6 {
        write(repo.path(), &format!("src/long{n}.rs"), &long);
    }
    commit(repo.path(), "Long files");
    let read = |n: usize| tool_use(call("read_diff", json!({ "paths": [format!("src/long{n}.rs")] })));
    let mut first = looks();
    first.extend((0..5).map(read));
    let full = json!({ "output_tokens": 10 });
    let large =
        begin(CLAUDE, [1, 0, 200_000]) + &blocks_of(&[read(5)]) + &end(json!({ "stop_reason": "tool_use" }), full);
    let mut lab = lab(
        repo.path(),
        vec![
            turn(&first),
            Turn::Stream(large),
            turn(&[tool_use(call("read_file", json!({ "path": "src/api.rs" })))]),
            verdict("needs_info"),
        ],
    );
    let id = lab.start(branches());
    lab.settled(&id);
    let got = lab.provider.got();
    assert!(got[1].json().get("context_management").is_none());
    let edit = |got: &[Got], at: usize| got[at].json()["context_management"]["edits"][0].clone();
    let (cleared, kept) = (
        edit(&got, 2)["trigger"]["value"].clone(),
        edit(&got, 2)["keep"]["value"].as_u64().unwrap(),
    );
    assert_eq!(cleared.as_u64().unwrap() + kept, 8, "{}", edit(&got, 2));
    assert!((1..8).contains(&kept));
    assert!(got[2]
        .header("anthropic-beta")
        .contains("context-management-2025-06-27"));
    // The line stays where it is while the conversation grows.
    assert_eq!(
        (
            &edit(&got, 3)["trigger"]["value"],
            edit(&got, 3)["keep"]["value"].as_u64()
        ),
        (&cleared, Some(kept + 1))
    );
    let (before, after) = (history(&got[1]), history(&got[3]));
    assert_eq!(after[..before.len()], before[..]);

    // Also after a restart of the daemon.
    lab.restart();
    lab.provider.add(vec![turn(&[text("Yes.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Sure?" }));
    lab.settled(&id);
    assert_eq!(edit(&lab.provider.got(), 4)["trigger"]["value"], cleared);
    let last = history(&lab.provider.got()[4]);
    assert_eq!(last[..after.len()], after[..]);
}

#[test]
fn stop_is_prompt_and_the_conversation_goes_on_after_it() {
    let repo = change();
    let lab = lab(repo.path(), vec![turn(&looks()), Turn::Silent]);
    let id = lab.start(branches());
    let until = Instant::now() + Duration::from_secs(20);
    while lab.provider.got().len() < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let since = Instant::now();
    let review = lab.post(&format!("reviews/{id}/stop"), Value::Null);
    assert!(since.elapsed() < Duration::from_secs(1), "{:?}", since.elapsed());
    assert_eq!((&review["state"], &review["error"]), (&json!("stopped"), &Value::Null));
    lab.provider.add(vec![turn(&[text("Here.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    assert_eq!(lab.settled(&id)["review"]["state"], "idle");
    let messages = history(&lab.provider.got()[2]);
    assert_eq!(messages[2]["content"][0]["type"], "tool_result");
    assert_eq!(messages[3]["content"][0]["text"], "Go on.");
}

#[test]
fn until_a_model_answered_another_provider_can_take_the_review() {
    let repo = change();
    let wrong = r#"{"error":{"message":"No such key"}}"#;
    let lab = Setup::of(repo.path()).lab(vec![Turn::Status(401, vec![], wrong.into())]);
    let id = lab.start(branches());
    assert_eq!(lab.settled(&id)["review"]["state"], "failed");
    let pick = claude(&lab);
    lab.set("providers", json!({ "default": pick }));
    lab.provider.add(vec![turn(&[text("Now I can.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Try again." }));
    let seen = lab.settled(&id);
    assert_eq!(
        (&seen["review"]["state"], &seen["review"]["provider"]),
        (&json!("idle"), &json!("anthropic")),
        "{seen:#}"
    );
    let messages = history(&lab.provider.got()[1]);
    assert_eq!(messages.len(), 2);
    assert!(messages[0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("feat/x into main"));
    assert_eq!(messages[1]["content"][0], text("Try again."));
}

#[test]
fn every_request_of_a_review_is_counted() {
    let repo = change();
    let details = json!({ "type": "refusal", "category": "cyber", "explanation": "No." });
    let attempt = |kind: &str, input: i64, output: i64| {
        json!({
            "type": kind, "model": CLAUDE, "input_tokens": input, "output_tokens": output,
            "cache_read_input_tokens": 100, "cache_creation_input_tokens": 0,
        })
    };
    // The numbers of the message are those of the model that came last.
    let usage =
        |last: &str| json!({ "output_tokens": 50, "iterations": [attempt("message", 900, 5), attempt(last, 50, 50)] });
    let over = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "Broken" } });
    let lab = lab(
        repo.path(),
        vec![
            Turn::Stream(
                begin(CLAUDE, [50, 0, 100])
                    + &blocks_of(&looks())
                    + &end(json!({ "stop_reason": "tool_use" }), usage("fallback_message")),
            ),
            Turn::Stream(
                begin(CLAUDE, [50, 0, 100])
                    + &end(
                        json!({ "stop_reason": "refusal", "stop_details": details }),
                        usage("fallback_message"),
                    ),
            ),
        ],
    );
    let id = lab.start(branches());
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["state"], "failed", "{seen:#}");
    let counted = |seen: &Value| {
        let tokens = &seen["review"]["tokens"];
        (
            tokens["input"].as_u64().unwrap(),
            tokens["cached"].as_u64().unwrap(),
            tokens["output"].as_u64().unwrap(),
        )
    };
    assert_eq!(counted(&seen), (2 * 1150, 2 * 200, 2 * 55));

    // An error in the middle of an answer ends the review, and has its price.
    lab.provider.add(vec![Turn::Stream(
        begin(CLAUDE, [500, 0, 0]) + &format!("event: error\ndata: {over}\n\n"),
    )]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    let seen = lab.settled(&id);
    assert!(seen["review"]["error"].as_str().unwrap().contains("Broken"), "{seen:#}");
    assert_eq!(counted(&seen).0, 2 * 1150 + 500);
}

#[test]
fn an_answer_that_found_the_context_full_is_closed() {
    let repo = change();
    let long: String = (0..600)
        .map(|i| format!("pub const N{i}: u64 = {i}; // filler\n"))
        .collect();
    git(repo.path(), &["checkout", "-q", "feat/x"]);
    write(repo.path(), "src/long.rs", &long);
    commit(repo.path(), "A long file");
    let mut first = looks();
    first.push(tool_use(call("read_diff", json!({ "paths": ["src/long.rs"] }))));
    let lab = lab(
        repo.path(),
        vec![
            turn(&first),
            // What the last turn read is never cut.
            turn(&[tool_use(call("read_file", json!({ "path": "src/api.rs" })))]),
            ends(&[text("Half of it")], "model_context_window_exceeded"),
            verdict("approve"),
        ],
    );
    let seen = lab.review(branches());
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    let half = rows(&seen, "assistant")[0];
    assert_eq!(
        (&half["text"], &half["running"], &half["ok"]),
        (&json!("Half of it"), &json!(false), &json!(false))
    );
    assert_eq!(seen["review"]["tokens"]["input"], 4000);
}

#[test]
fn after_an_update_of_the_instructions_an_old_review_goes_on() {
    let repo = change();
    let mut lab = lab(repo.path(), vec![turn(&looks()), verdict("approve")]);
    let id = lab.start(branches());
    lab.settled(&id);
    let ask = |lab: &Lab| {
        lab.provider.add(vec![turn(&[text("Yes.")])]);
        lab.post(&format!("reviews/{id}/message"), json!({ "text": "Sure?" }));
        assert_eq!(lab.settled(&id)["review"]["state"], "idle");
        let got = lab.provider.got().last().unwrap().clone();
        let binding = got.json()["thinking"]["block_binding"].clone();
        assert_eq!(
            got.header("anthropic-beta")
                .contains("thinking-binding-controls-2026-08-01"),
            binding != Value::Null
        );
        binding
    };
    lab.restart();
    assert_eq!(ask(&lab), Value::Null, "nothing changed");
    // As another version would have left it.
    lab.rewrite(&id, |data| data["private"]["told"] = "other instructions".into());
    let dropped = json!({ "prefix_mismatch_behavior": "drop_block" });
    assert_eq!(ask(&lab), dropped);
    lab.restart();
    assert_eq!(ask(&lab), dropped, "the old thinking is still in the conversation");
}

#[test]
fn a_model_that_answered_without_a_count_keeps_its_review() {
    let repo = change();
    let uncounted = || {
        Turn::Stream(
            begin(CLAUDE, [0, 0, 0])
                + &blocks_of(&looks())
                + &end(json!({ "stop_reason": "tool_use" }), json!({ "output_tokens": 0 })),
        )
    };
    let lab = lab(repo.path(), vec![uncounted(), Turn::Status(400, vec![], "{}".into())]);
    let id = lab.start(branches());
    assert_eq!(lab.settled(&id)["review"]["state"], "failed");
    lab.set(
        "providers",
        json!({ "default": { "provider": "openai", "model": "other" } }),
    );
    lab.provider.add(vec![turn(&[text("Still me.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    let seen = lab.settled(&id);
    assert_eq!(
        (
            &seen["review"]["state"],
            &seen["review"]["provider"],
            &seen["review"]["model"]
        ),
        (&json!("idle"), &json!("anthropic"), &json!(CLAUDE)),
        "{seen:#}"
    );
}
