use super::*;
use serde_json::{json, Value};

/// Settings with a model at each API, the given default and the given rules.
fn saved(default: Value, rules: Value) -> Saved {
    let mut saved = Saved::default();
    saved
        .set_choices(&json!({ "default": default, "rules": rules }))
        .unwrap();
    for (id, model) in [(ProviderId::Openai, "gpt-6"), (ProviderId::Anthropic, "opus-5")] {
        let models = json!({ "models": [{ "id": model, "effort": "high" }] });
        saved.set_connection(id, &models).unwrap();
    }
    saved
}

fn ask(work: Work) -> Ask<'static> {
    Ask {
        work,
        project: "p1",
        repository: "",
        contexts: &[],
        status: Some("todo"),
        own: None,
        name: &|id| match id {
            "p1" => Some("repo-a".to_string()),
            "c1" => Some("Decision".to_string()),
            _ => None,
        },
    }
}

fn all_ready(_: ProviderId) -> State {
    State::Ready
}

fn codex() -> Value {
    json!({ "provider": "codex" })
}

/// The model a route leads to, and why.
fn led(route: &Route) -> (&str, &str) {
    assert_eq!(route.error, None);
    (&route.pick.as_ref().unwrap().model, &route.why)
}

#[test]
fn a_rule_for_the_repository_in_a_folder_counts_for_the_work_in_it() {
    let uses = |model: &str| json!({ "provider": "claude", "model": model });
    let rules = json!([
        { "project": "p1", "use": uses("folder") },
        { "project": "api", "use": uses("repository") },
        { "project": "p1", "work": "plan", "use": uses("plans") },
    ]);
    let saved = saved(codex(), rules);
    let routed = |repository, work| {
        let ask = Ask {
            repository,
            ..ask(work)
        };
        led(&route(&ask, &saved, &all_ready)).0.to_string()
    };
    assert_eq!(routed("", Work::Work), "folder");
    assert_eq!(routed("web", Work::Work), "folder");
    assert_eq!(routed("api", Work::Work), "repository");
    assert_eq!(routed("api", Work::Plan), "plans", "it says more about the work");
}

#[test]
fn the_most_exact_rule_wins_then_the_order_of_the_list() {
    let uses = |model: &str| json!({ "provider": "claude", "model": model });
    let rules = json!([
        { "use": uses("all") },
        { "work": "plan", "use": uses("plan") },
        { "work": "plan", "use": uses("plan-later") },
        { "status": "todo", "use": uses("status") },
        { "project": "p1", "use": uses("project") },
        { "project": "p1", "status": "todo", "work": "plan", "use": uses("all-but-context") },
        { "context": "c1", "use": uses("context") },
        { "project": "p2", "context": "c1", "use": uses("elsewhere") },
    ]);
    let saved = saved(codex(), rules);
    let contexts = ["c0".to_string(), "c1".to_string()];
    let cases = [
        // Context 8 > project 4 + status 2 + work 1.
        (
            Ask {
                contexts: &contexts,
                ..ask(Work::Plan)
            },
            "context",
            "Rule: everything with Decision",
        ),
        (ask(Work::Plan), "all-but-context", "Rule: plans in repo-a, status todo"),
        // Project 4 > status 2.
        (ask(Work::Work), "project", "Rule: everything in repo-a"),
        (
            Ask {
                project: "p3",
                ..ask(Work::Plan)
            },
            "status",
            "Rule: everything, status todo",
        ),
        (
            Ask {
                project: "p3",
                status: Some("hold"),
                ..ask(Work::Plan)
            },
            "plan",
            "Rule: plans",
        ),
        (
            Ask {
                project: "",
                status: None,
                ..ask(Work::Discuss)
            },
            "all",
            "Rule: everything",
        ),
    ];
    for (ask, model, why) in cases {
        assert_eq!(led(&route(&ask, &saved, &all_ready)), (model, why));
    }
}

#[test]
fn what_is_passed_over_is_said() {
    let rules = json!([{ "work": "plan", "project": "p1", "use": { "provider": "claude", "model": "opus" } }]);
    let saved = saved(json!({ "provider": "codex", "model": "m", "effort": "high" }), rules);
    let signed_out = |id| match id {
        ProviderId::Claude => State::NotSignedIn,
        _ => State::Ready,
    };
    let plan = route(&ask(Work::Plan), &saved, &signed_out);
    assert_eq!(led(&plan), ("m", "Claude is not signed in, so the default is used"));
    assert_eq!((plan.provider.as_str(), plan.label.as_str()), ("Codex", "m · high"));
    let work = route(&ask(Work::Work), &saved, &signed_out);
    assert_eq!(led(&work), ("m", "The default"));
    // While it is looked at, a CLI that is there counts.
    let first = route(&ask(Work::Plan), &saved, &|_| State::Checking);
    assert_eq!(led(&first), ("opus", "Rule: plans in repo-a"));
    assert_eq!(first.label, "Opus");
}

#[test]
fn without_a_default_the_first_connected_provider_is_used() {
    let mut saved = saved(Value::Null, json!([]));
    let only = |ready: ProviderId| {
        move |id| {
            if id == ready {
                State::Ready
            } else {
                State::NotInstalled
            }
        }
    };
    // A CLI needs no model, and what it is set to is used.
    let codex = route(&ask(Work::Discuss), &saved, &all_ready);
    assert_eq!(led(&codex), ("", "The first connected provider"));
    assert_eq!(codex.label, "Codex's own setting");
    let api = route(&ask(Work::Discuss), &saved, &only(ProviderId::Anthropic));
    assert_eq!(api.label, "opus-5 · high");
    assert_eq!(led(&route(&ask(Work::Review), &saved, &all_ready)).0, "gpt-6");
    // An API without a model cannot be used.
    saved
        .set_connection(ProviderId::Openai, &json!({ "models": [] }))
        .unwrap();
    assert_eq!(led(&route(&ask(Work::Review), &saved, &all_ready)).0, "opus-5");
}

#[test]
fn a_default_that_is_not_ready_is_not_replaced() {
    let saved = saved(codex(), json!([]));
    let signed_out = |id| match id {
        ProviderId::Codex => State::NotSignedIn,
        _ => State::Ready,
    };
    let refused = route(&ask(Work::Plan), &saved, &signed_out);
    assert_eq!(refused.pick, None);
    assert_eq!(
        refused.error.as_deref(),
        Some("No model is ready to make plans: Codex is not signed in. Run `codex login` in Terminal.")
    );
    // But one that can never do this work is no default for it.
    let review = route(&ask(Work::Review), &saved, &all_ready);
    assert_eq!(
        led(&review),
        (
            "gpt-6",
            "Codex cannot review code, so the first connected provider is used"
        )
    );
}

#[test]
fn the_default_of_a_new_argus_does_not_need_codex() {
    let mut saved = Saved::default();
    let key = json!({ "models": [{ "id": "opus-5", "name": "Opus 5" }] });
    saved.set_connection(ProviderId::Anthropic, &key).unwrap();
    let without = |codex: State| {
        move |id| match id {
            ProviderId::Codex => codex,
            ProviderId::Anthropic => State::Ready,
            _ => State::NotInstalled,
        }
    };
    let found = route(&ask(Work::Plan), &saved, &without(State::NotInstalled));
    let why = "Codex is not installed, so the first connected provider is used";
    assert_eq!(led(&found), ("opus-5", why));
    // A Codex that is there only needs its sign-in: nothing else is used, and paid for, unasked.
    assert_eq!(
        error(&saved, Work::Plan, &without(State::NotSignedIn)),
        "No model is ready to make plans: Codex is not signed in. Run `codex login` in Terminal."
    );
}

/// The error when no provider can do `work`.
fn error(saved: &Saved, work: Work, state: &dyn Fn(ProviderId) -> State) -> String {
    let route = route(&ask(work), saved, state);
    assert_eq!(route.pick, None);
    route.usable().unwrap_err().to_string()
}

#[test]
fn an_api_does_the_work_when_the_user_says_so_or_nothing_else_can() {
    let api = || json!({ "provider": "openai", "model": "gpt-6" });
    let (mut by_default, by_rule) = (
        saved(api(), json!([])),
        saved(codex(), json!([{ "work": "work", "use": api() }])),
    );
    by_default.set_choices(&json!({ "default": api() })).unwrap();
    let with = |cli: State| move |id: ProviderId| if id.is_cli() { cli } else { State::Ready };
    // What is the default for talks and plans does not take the work away from a CLI that is there.
    let routed = route(&ask(Work::Plan), &by_default, &with(State::Ready));
    assert_eq!(led(&routed), ("gpt-6", "The default"));
    let routed = route(&ask(Work::Work), &by_default, &with(State::Ready));
    assert_eq!(routed.why, "The first connected provider");
    assert!(routed.pick.unwrap().provider.is_cli());
    for cli in [State::NotInstalled, State::NotSignedIn] {
        let routed = route(&ask(Work::Work), &by_default, &with(cli));
        assert_eq!(led(&routed), ("gpt-6", "The default"));
    }
    let routed = route(&ask(Work::Work), &by_rule, &with(State::Ready));
    assert_eq!(led(&routed), ("gpt-6", "Rule: work"));
}

#[test]
fn with_nothing_set_up_it_says_what_the_work_needs() {
    let nothing = |id: ProviderId| match id.is_cli() {
        true => State::NotInstalled,
        false => State::NoKey,
    };
    let mut saved = Saved::default();
    assert_eq!(
        error(&saved, Work::Review, &nothing),
        "Code reviews need the OpenAI API or the Anthropic API. Add a key and a model in Settings > AI providers."
    );
    assert_eq!(
        error(&saved, Work::Work, &nothing),
        "Nothing here can change files yet. Install Codex or Claude and sign in, or add a key and a model in Settings > AI providers."
    );
    // A model the user chose is named, also when its program is not there at all.
    let chosen = json!({ "default": { "provider": "codex", "model": "gpt-6-codex" } });
    saved.set_choices(&chosen).unwrap();
    assert_eq!(
        error(&saved, Work::Work, &nothing),
        "No model is ready to change files: Codex is not installed. Install it."
    );
    saved.set_choices(&json!({ "default": null })).unwrap();
    assert_eq!(
        error(&saved, Work::Discuss, &nothing),
        "No model is set up yet. Install Codex or Claude, or add a key and a model in Settings > AI providers."
    );
    let api = json!({ "default": { "provider": "openai", "model": "gpt-6" } });
    saved.set_choices(&api).unwrap();
    assert_eq!(
        error(&saved, Work::Work, &nothing),
        "No model is ready to change files: OpenAI API has no API key. Add a key in Settings > AI providers."
    );
}

#[test]
fn the_provider_that_needs_one_more_step_is_named() {
    let mut empty = Saved::default();
    let review = |saved: &Saved, openai: State, anthropic: State| {
        error(saved, Work::Review, &move |id| match id {
            ProviderId::Openai => openai,
            _ => anthropic,
        })
    };
    assert_eq!(
        review(&empty, State::NoKey, State::Ready),
        "No model is ready to review code: Anthropic API has no model. Add a model in Settings > AI providers."
    );
    let with_models = saved(codex(), json!([]));
    assert_eq!(
        review(&with_models, State::NoKey, State::NoKey),
        "No model is ready to review code: OpenAI API has no API key. Add a key in Settings > AI providers."
    );
    // Without both, the key is what is missing first.
    let lacks = missing(
        &empty,
        &|_| State::NoKey,
        Work::Review,
        &empty.first_choice(ProviderId::Openai),
    )
    .unwrap();
    assert_eq!(
        (lacks.what.as_str(), lacks.fix.as_deref()),
        (
            "OpenAI API has no API key",
            Some("Add a key and a model in Settings > AI providers")
        )
    );
    let off = json!({ "enabled": false });
    empty.set_connection(ProviderId::Openai, &off).unwrap();
    assert!(review(&empty, State::Ready, State::NoKey).contains("OpenAI API is turned off. Turn it on"));
    let signed_out = |id| match id {
        ProviderId::Claude => State::NotSignedIn,
        _ => State::NotInstalled,
    };
    empty.set_choices(&json!({ "default": null })).unwrap();
    assert_eq!(
        error(&empty, Work::Work, &signed_out),
        "No model is ready to change files: Claude is not signed in. Run `claude auth login` in Terminal."
    );
}

#[test]
fn a_choice_made_for_the_work_is_never_replaced() {
    let mut saved = saved(codex(), json!([]));
    let own = |provider, model: &str| Use {
        provider,
        model: model.to_string(),
        effort: String::new(),
    };
    let routed = |saved: &Saved, own: &Use, work, state| {
        let ask = Ask {
            own: Some(own),
            ..ask(work)
        };
        route(&ask, saved, &|_| state)
    };
    let opus = own(ProviderId::Claude, "opus");
    assert_eq!(
        led(&routed(&saved, &opus, Work::Plan, State::Ready)),
        ("opus", "Chosen for this issue")
    );
    let gpt = own(ProviderId::Openai, "gpt-6");
    let review = routed(&saved, &gpt, Work::Review, State::Ready);
    assert_eq!(led(&review), ("gpt-6", "Chosen for this review"));
    for (pick, work, state, error) in [
        (
            &opus,
            Work::Plan,
            State::NotSignedIn,
            "Claude is not signed in. Run `claude auth login` in Terminal, or choose another model.",
        ),
        (
            &opus,
            Work::Plan,
            State::NotInstalled,
            "Claude is not installed. Install it, or choose another model.",
        ),
        (
            &opus,
            Work::Review,
            State::Ready,
            "Claude cannot review code. Choose another model.",
        ),
        (
            &gpt,
            Work::Review,
            State::Failed,
            "OpenAI API failed its last check. See why in Settings > AI providers, or choose another model.",
        ),
    ] {
        let refused = routed(&saved, pick, work, state);
        assert_eq!((refused.pick, refused.error.as_deref()), (None, Some(error)));
        assert_eq!(refused.provider, pick.provider.name(), "what was chosen is still shown");
    }
    saved
        .set_connection(ProviderId::Claude, &json!({ "enabled": false }))
        .unwrap();
    let off = routed(&saved, &opus, Work::Plan, State::Ready);
    assert!(off.error.unwrap().starts_with("Claude is turned off. Turn it on in"));
}
