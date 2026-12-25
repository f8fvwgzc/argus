use super::*;
use serde_json::json;

/// A record whose cost is `cost`: uncached input only, so the number is the cost.
fn record(id: &str, mode: &str, model: &str, cost: i64, monitor: Value) -> UsageRecord {
    UsageRecord {
        id: id.to_string(),
        mode: mode.to_string(),
        model: model.to_string(),
        input_tokens: cost,
        monitor: monitor.to_string(),
        ..UsageRecord::default()
    }
}

/// A conversation the coin placed, as the proxy stores it.
fn conversation(id: &str, treated: bool, model: &str, cost: i64, requests: u64, messages: u64) -> UsageRecord {
    record(
        id,
        if treated { PROXY_ARM } else { HOLDOUT_ARM },
        model,
        cost,
        json!({"requests": requests, "randomized": true, "family": id, "typed_messages": messages}),
    )
}

/// A small deterministic generator of normal numbers.
struct Normal(u64);

impl Normal {
    fn uniform(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    fn next(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (2.0 * std::f64::consts::PI * self.uniform()).cos()
    }
}

/// `treated` and `control` conversations on two models, one of them seven times as
/// costly, with a spread of 0.5 on the log and a true change of `effect` (a log).
fn simulated(seed: u64, treated: usize, control: usize, effect: f64) -> Vec<UsageRecord> {
    let mut rng = Normal(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5eed);
    for _ in 0..8 {
        rng.uniform();
    }
    (0..treated + control)
        .map(|i| {
            let with = i < treated;
            let (model, level) = if rng.uniform() < 0.3 {
                ("big", 2.0)
            } else {
                ("small", 0.0)
            };
            let messages = 1 + (rng.uniform() * 6.0) as u64;
            let log = 12.0 + level + if with { effect } else { 0.0 } + 0.5 * rng.next();
            let cost = log.exp() * messages as f64;
            conversation(
                &format!("c{i:03}"),
                with,
                model,
                cost as i64,
                10 + 8 * messages,
                messages,
            )
        })
        .collect()
}

/// The effect on the cost per message alone: what decides `saves` and `costs`,
/// without the five other intervals of a whole proof.
fn message_effect(records: &[UsageRecord]) -> Option<Effect> {
    let (families, _) = families(records, |rec, _| Place::Coin(rec.mode == PROXY_ARM));
    let strata: Vec<usize> = families.iter().map(|f| usize::from(f.model() == "big")).collect();
    let points = log_points(&families, &strata, |f| f.metric(COST_PER_MESSAGE));
    Some(effect(COST_PER_MESSAGE, &points, SEED)?.0)
}

const SEEDS: u64 = 400;

/// Of [`SEEDS`] simulated data sets: the mean estimate (percent), the share whose
/// interval holds the truth, and the share that excludes 0.
fn simulate(treated: usize, control: usize, effect: f64) -> (f64, f64, f64) {
    let truth = percent_of(effect);
    let (mut sum, mut holds, mut decided, mut n) = (0.0, 0.0, 0.0, 0.0);
    for seed in 0..SEEDS {
        // A draw can leave an arm short of families with a partner: no result, not a wrong one.
        let Some(e) = message_effect(&simulated(seed, treated, control, effect)) else {
            continue;
        };
        n += 1.0;
        sum += (1.0 + e.percent / 100.0).ln();
        holds += f64::from(u8::from(e.low <= truth && truth <= e.high));
        decided += f64::from(side(e.low, e.high).abs());
    }
    assert!(n > 0.9 * SEEDS as f64, "{n} of {SEEDS} gave a result");
    (percent_of(sum / n), holds / n, decided / n)
}

/// The interval is worth its name: over many data sets with a known effect, two
/// models of very different cost and arms of unequal size, about 95% of them hold
/// the truth. (The plain percentile bootstrap gives 91 to 93% at 12 in an arm.)
/// With 400 data sets the share itself is known to about 2 points.
#[test]
fn the_interval_holds_a_known_effect_in_about_95_percent_of_simulated_data() {
    let effect = (0.8f64).ln();
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = [(12, 12), (40, 12), (40, 40)]
            .map(|(t, c)| s.spawn(move || ((t, c), simulate(t, c, effect))))
            .into_iter()
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    for (arms, (mean, holds, _)) in results {
        println!(
            "{arms:?}: mean estimate {mean:.1}%, interval holds the truth in {:.1}%",
            holds * 100.0
        );
        assert!((mean + 20.0).abs() < 2.0, "{arms:?}: {mean}");
        assert!((0.93..=0.98).contains(&holds), "{arms:?}: {holds}");
    }
}

#[test]
fn without_an_effect_a_saving_or_a_cost_is_called_in_about_5_percent_or_fewer() {
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = [(12, 12), (40, 12), (40, 40)]
            .map(|(t, c)| s.spawn(move || ((t, c), simulate(t, c, 0.0))))
            .into_iter()
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    for (arms, (mean, _, decided)) in results {
        println!(
            "{arms:?}: mean estimate {mean:.1}%, a wrong verdict in {:.1}%",
            decided * 100.0
        );
        assert!(decided <= 0.07, "{arms:?}: {decided}");
    }
}

#[test]
fn a_clear_effect_is_found_within_the_model_though_the_arms_differ_in_their_models() {
    // The held-out arm has mostly the cheap model: the plain means say that Argus
    // costs a lot, the comparison within a model says that it saves 30%.
    let mut records = Vec::new();
    for i in 0..60u64 {
        let with = i < 40;
        let big = if with { i % 4 != 0 } else { i % 4 == 0 };
        let cost = if big { 700_000.0 } else { 100_000.0 } * if with { 0.7 } else { 1.0 };
        let wobble = 1.0 + (i % 5) as f64 / 100.0;
        let model = if big { "big" } else { "small" };
        records.push(conversation(
            &format!("c{i}"),
            with,
            model,
            (cost * wobble) as i64,
            20,
            2,
        ));
    }
    let p = argus(&records, 0.2);
    assert_eq!(p.verdict, "saves", "{p:#?}");
    let e = &p.effects[0];
    assert_eq!(e.metric, "cost_per_message");
    assert!((e.percent + 30.0).abs() < 1.5, "{e:?}");
    assert!(e.low <= e.percent && e.percent <= e.high && e.high < 0.0, "{e:?}");
    assert!(p.treated.typical["cost_per_message"] > p.control.typical["cost_per_message"]);
    assert!(
        p.headline.starts_with("Argus saves ") && p.headline.contains("per message you type (between "),
        "{}",
        p.headline
    );
    assert!(
        p.detail
            .starts_with("40 conversations with Argus against 20 held out, placed by a coin"),
        "{}",
        p.detail
    );
    assert_eq!(p, argus(&records, 0.2), "the same records, the same result");
    let mut other_order = records.clone();
    other_order.reverse();
    assert_eq!(p, argus(&other_order, 0.2), "the order of the records changes nothing");
}

#[test]
fn copies_with_one_request_change_nothing() {
    let records = simulated(3, 30, 15, -0.2);
    let before = argus(&records, 0.3);
    assert_eq!(before.effects.len(), 3, "no tool output was read: no such effect");
    // Copies an older version stored, each a family of its own: left out.
    let mut older = records.clone();
    for i in 0..500u64 {
        let mode = if i % 3 == 0 { HOLDOUT_ARM } else { PROXY_ARM };
        let monitor = json!({"requests": 1, "randomized": true});
        older.push(record(&format!("copy{i}"), mode, "small", 90_000, monitor));
    }
    let after = argus(&older, 0.3);
    assert_eq!(after.effects, before.effects);
    assert_eq!((&after.treated, &after.control), (&before.treated, &before.control));
    assert_eq!((after.verdict, after.headline), (before.verdict, before.headline));
    assert_eq!(
        after.left_out,
        LeftOut {
            old: 500,
            ..LeftOut::default()
        }
    );
    assert!(
        after
            .detail
            .contains("Left out: 500 recorded by an older version of Argus."),
        "{}",
        after.detail
    );
    // Copies that name their family are part of it: no new observation.
    let mut named = records.clone();
    for r in &records {
        let monitor = json!({"requests": 1, "randomized": true, "family": r.id, "typed_messages": 0});
        named.push(record(&format!("{}-copy", r.id), &r.mode, &r.model, 10, monitor));
    }
    let with_copies = argus(&named, 0.3);
    assert_eq!(with_copies.treated.families, 30);
    assert_eq!(with_copies.treated.messages, before_messages(&records, PROXY_ARM));
    assert_eq!(with_copies.left_out, LeftOut::default());
    assert!((with_copies.effects[0].percent - before.effects[0].percent).abs() < 0.1);
}

fn before_messages(records: &[UsageRecord], mode: &str) -> u64 {
    let of = records.iter().filter(|r| r.mode == mode);
    of.map(|r| Monitor::of(r).typed_messages()).sum()
}

#[test]
fn a_family_is_the_sum_of_its_records_and_a_background_session_is_not_part_of_it() {
    let monitor = |requests: u64, typed: u64| json!({"requests": requests, "randomized": true, "family": "f", "typed_messages": typed, "output_tokens_seen": 500});
    let sub = UsageRecord {
        cached_input_tokens: 800,
        output_tokens: 10,
        ..record("sub", PROXY_ARM, "mini", 1_000, monitor(6, 0))
    };
    let records = [
        record("main", PROXY_ARM, "big", 20_000, monitor(6, 3)),
        sub,
        // An approval review under the same key: in both arms alike, and never in either.
        record("review", BACKGROUND_MODE, "reviewer", 9_000_000, monitor(50, 9)),
    ];
    let alone = argus(&records, 0.2);
    assert_eq!((alone.treated.families, alone.left_out.no_partner), (0, 1));
    let mut records = records.to_vec();
    records.push(conversation("held", false, "big", 5_000, 12, 1));
    let p = argus(&records, 0.2);
    assert_eq!((p.treated.families, p.treated.requests, p.treated.messages), (1, 12, 3));
    assert_eq!(p.left_out, LeftOut::default());
    // 20,000 + 200 uncached + 80 + 80 = 20,360 over 3 messages and 12 requests.
    let typical = |m: &str| p.treated.typical[m];
    assert!((typical("cost_per_message") - 20_360.0 / 3.0).abs() < 1e-6);
    assert!((typical("cost_per_request") - 20_360.0 / 12.0).abs() < 1e-6);
    assert!((typical("requests_per_message") - 4.0).abs() < 1e-9);
    assert!((typical("output_tokens_per_request") - 1_000.0 / 12.0).abs() < 1e-9);
    let (families, _) = families(&records[..3], |_, _| Place::Coin(true));
    assert_eq!(families[0].model(), "big", "the model most of the cost went to");
    assert!((families[0].other_cost() - (20_000.0 + 200.0 + 40.0 + 50.0)).abs() < 1e-6);
}

#[test]
fn what_is_left_out_is_counted_once_under_its_reason() {
    let of = |id: &str, mode: &str, family: &str, requests: u64, randomized: bool| {
        record(
            id,
            mode,
            "m",
            50_000,
            json!({"requests": requests, "randomized": randomized, "family": family}),
        )
    };
    let mut ab = of("ab", PROXY_ARM, "ab", 30, true);
    ab.monitor = json!({"requests": 30, "randomized": true, "family": "ab", "ab_arm": "on"}).to_string();
    let records = [
        of("good", PROXY_ARM, "good", 10, true),
        of("short", PROXY_ARM, "short", 9, true),
        of("m1", PROXY_ARM, "mixed", 20, true),
        of("m2", HOLDOUT_ARM, "mixed", 20, true),
        of("n1", PROXY_ARM, "partly", 20, true),
        of("n2", PROXY_ARM, "partly", 20, false),
        ab,
        // No request count; no token at all.
        record("uncounted", PROXY_ARM, "m", 50_000, json!({"family": "uncounted"})),
        of("unmeasured", PROXY_ARM, "unmeasured", 20, true),
        // Older than the family, whatever else is missing; a monitor that is not JSON.
        record("old", PROXY_ARM, "m", 50_000, json!({"raw_retries": 0})),
        UsageRecord {
            monitor: "{".into(),
            ..of("broken", HOLDOUT_ARM, "x", 1, true)
        },
        of("held", HOLDOUT_ARM, "held", 10, true),
        UsageRecord {
            model: "other".into(),
            ..of("alone", HOLDOUT_ARM, "alone", 10, true)
        },
        // Not the proxy's: never looked at.
        record("history", "history", "m", 50_000, json!({})),
    ];
    let mut records = records.to_vec();
    records[8].input_tokens = 0;
    let p = argus(&records, 0.2);
    assert_eq!((p.treated.families, p.control.families), (2, 1));
    let expected = LeftOut {
        short: 1,
        mixed: 1,
        not_random: 2,
        no_count: 2,
        old: 2,
        no_partner: 1,
        no_partner_at_share: 0,
    };
    assert_eq!(p.left_out, expected);
    assert!(
        p.detail.ends_with("Left out: 2 recorded by an older version of Argus, 2 not placed by the coin, 1 partly in each group, 2 without a count of requests or tokens, 1 on a model without a conversation in the other group. 1 with fewer than 10 requests count in the cost per message, not in the numbers per request."),
        "{}",
        p.detail
    );
}

#[test]
fn records_of_older_versions_are_read_as_they_are() {
    // No typed_messages: the typed messages of the ledger.
    let older = record(
        "older",
        PROXY_ARM,
        "m",
        60_000,
        json!({"requests": 12, "randomized": true, "family": "f", "ledger": {"contexts": {"a": true, "b": false, "c": false}, "items": {}}}),
    );
    let held = conversation("held", false, "m", 60_000, 12, 1);
    let p = argus([&older, &held], 0.2);
    assert_eq!((p.treated.families, p.treated.messages), (1, 3));
    assert!((p.treated.typical["cost_per_message"] - 20_000.0).abs() < 1e-6);
    // No typed message at all counts as one: a sub-agent whose parent is not stored.
    let mut none = older.clone();
    none.monitor = json!({"requests": 12, "randomized": true, "family": "f"}).to_string();
    assert_eq!(argus([&none, &held], 0.2).treated.messages, 1);
    // No monitor at all (before v0.0.2, or another runner's record).
    let bare = UsageRecord {
        monitor: String::new(),
        ..older.clone()
    };
    let p = argus([&bare], 0.2);
    assert_eq!((p.treated.families, p.left_out.old), (0, 1));
    assert_eq!(batch_reads([&older, &bare], "off", None).verdict, "off");
    assert_eq!(working_map([&older, &bare], "shadow", false, 0).compactions, 0);
    let c = calculated(&[older, bare]);
    assert_eq!((c.cost, c.net, c.share), (120_000.0, 0.0, Some(0.0)));
    // Fields of an unknown shape read as missing.
    let odd = record(
        "odd",
        PROXY_ARM,
        "m",
        60_000,
        json!({"requests": 12, "randomized": "yes", "family": "f", "share": "half", "typed_messages": -1, "prompt_tokens": "x", "windows": {}, "output_tokens_seen": "x", "ledger": null}),
    );
    let p = argus(std::slice::from_ref(&odd), 0.2);
    assert_eq!(p.left_out.not_random, 1);
    assert_eq!(calculated(&[odd]).prompts_once, 0);
    let number = record(
        "n",
        PROXY_ARM,
        "m",
        60_000,
        json!({"requests": 12, "randomized": true, "family": 7}),
    );
    assert_eq!(argus(&[number], 0.2).left_out.old, 1);
}

#[test]
fn nothing_damaged_or_empty_gives_a_number_that_is_not_one() {
    for p in [
        argus(&[], 0.0),
        argus(&[], 0.2),
        argus(&[], f64::NAN),
        batch_reads(&[], "trial", None),
    ] {
        assert!(
            p.effects.is_empty() && p.needed.is_none() && p.treated.typical.is_empty(),
            "{p:?}"
        );
        assert!(!p.headline.is_empty() && !p.detail.is_empty(), "{p:?}");
    }
    // Counts below zero, more cached than input, the largest count there is.
    let mut records = simulated(5, 20, 20, 0.0);
    for (i, r) in records.iter_mut().enumerate() {
        match i % 5 {
            0 => r.input_tokens = -5,
            1 => r.cached_input_tokens = i64::MAX,
            2 => r.output_tokens = i64::MAX,
            3 => r.cached_input_tokens = -7,
            _ => {}
        }
    }
    let p = argus(&records, 0.5);
    assert!(p.left_out.no_count > 0, "no input and no output: no cost");
    let text = serde_json::to_string(&p).unwrap();
    for e in p.effects.iter().chain(&p.effects_other_weights) {
        assert!(
            e.percent.is_finite() && e.low.is_finite() && e.high.is_finite(),
            "{e:?}"
        );
    }
    assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
    let c = calculated(&records);
    assert!(c.cost.is_finite() && c.net.is_finite(), "{c:?}");
}

#[test]
fn families_that_do_not_spread_give_an_estimate_without_a_width_and_no_verdict_from_rounding() {
    let same = |effect: f64| -> Vec<UsageRecord> {
        (0..24)
            .map(|i| {
                let with = i % 2 == 0;
                let cost = 333_333.0 * if with { effect } else { 1.0 };
                conversation(&format!("c{i}"), with, "m", cost as i64, 12, 3)
            })
            .collect()
    };
    let p = argus(&same(1.0), 0.5);
    assert_eq!(p.verdict, "unclear", "{p:?}");
    assert_eq!(p.needed, None, "no spread: no sample size");
    let p = argus(&same(0.5), 0.5);
    assert_eq!(p.verdict, "saves");
    assert!((p.effects[0].percent + 50.0).abs() < 0.01 && (p.effects[0].high + 50.0).abs() < 0.01);
}

#[test]
fn families_without_a_partner_on_the_same_model_compare_nothing() {
    // One model per family.
    let alone: Vec<UsageRecord> = (0..60)
        .map(|i| conversation(&format!("c{i}"), i % 2 == 0, &format!("model-{i}"), 100_000 + i, 20, 2))
        .collect();
    let p = argus(&alone, 0.5);
    assert_eq!((p.verdict.as_str(), p.effects.len(), p.needed), ("not_enough", 0, None));
    assert_eq!(
        (p.treated.families, p.control.families, p.left_out.no_partner),
        (0, 0, 60)
    );
    assert_eq!(p.headline, "Not proven yet: no conversation to compare so far.");
    assert!(
        p.detail.starts_with(
            "30 conversations with Argus and 30 held out; a comparison needs at least 10 of each on the same model."
        ),
        "{}",
        p.detail
    );
    // Pairs, ten models with one family in each arm: the least that can be compared.
    let pairs: Vec<UsageRecord> = (0..20)
        .map(|i| {
            let cost = 100_000 * (1 + i / 2) + 1_000 * (i * 7 % 5);
            conversation(
                &format!("c{i:02}"),
                i % 2 == 0,
                &format!("model-{}", i / 2),
                cost,
                20,
                2,
            )
        })
        .collect();
    let p = argus(&pairs, 0.5);
    assert_eq!(p.effects.len(), 3, "{p:?}");
    assert_eq!(p.needed, None, "one family in each arm of a model shows no spread");
    let e = &p.effects[0];
    assert!(e.low < e.high && e.low <= e.percent && e.percent <= e.high, "{e:?}");
    // One family fewer in an arm: no result.
    assert!(argus(&pairs[..19], 0.5).effects.is_empty());
}

#[test]
fn the_sample_size_follows_the_formula() {
    let n = sample_size(0.226, 0.2 * 0.8).unwrap();
    assert!((n - 225.0).abs() < 1.0, "{n}");
    assert_eq!(sample_size(0.0, 0.16), None);
    assert_eq!(sample_size(0.5, 0.0), None, "nobody held out");
    assert_eq!(sample_size(f64::NAN, 0.16), None);
    // The same spread within the arms of two models, however far these are apart.
    let points: Vec<Point> = (0..100)
        .map(|i| {
            let stratum = usize::from(i >= 50);
            let spread = 0.226 * (96.0f64 / 100.0).sqrt();
            Point {
                stratum,
                treated: i % 5 != 0,
                value: 3.0 * stratum as f64 + if (i / 5) % 2 == 0 { spread } else { -spread },
            }
        })
        .collect();
    assert_eq!(needed(&points), Some(225));
    assert_eq!(needed(&points[..9]), None, "nine families show no spread to rely on");
    assert_eq!(needed(&[]), None);
    // A tiny spread needs few families, but each arm still needs its ten.
    let even: Vec<Point> = points
        .iter()
        .map(|p| Point {
            value: p.value * 1e-3,
            ..*p
        })
        .collect();
    assert_eq!(needed(&even), Some(50));
}

#[test]
fn while_there_are_too_few_the_words_say_how_many_are_missing() {
    let mut records = simulated(11, 35, 7, 0.0);
    for r in &mut records {
        r.model = "m".into();
    }
    let p = argus(&records, 0.2);
    assert_eq!(p.verdict, "not_enough");
    let needed = p.needed.unwrap();
    assert!(needed > 42);
    assert_eq!(
        p.headline,
        format!(
            "Not proven yet: 42 of about {} conversations.",
            crate::report::grouped(needed as i64)
        )
    );
    assert!(
        p.detail.starts_with("35 conversations with Argus and 7 held out;"),
        "{}",
        p.detail
    );
    assert!(
        p.detail.contains(&format!(
            "About {} more are needed to see a 10% change in the cost per message, and about ",
            crate::report::grouped(needed as i64 - 42)
        )),
        "{}",
        p.detail
    );
    // Nobody is held out any more: the numbers stay, and it is said that they will not grow.
    let p = argus(&records, 0.0);
    assert_eq!(p.verdict, "not_enough");
    assert!(p.detail.contains("No new conversation is held out now"), "{}", p.detail);
    // Nobody was ever held out.
    records.retain(|r| r.mode == PROXY_ARM);
    let p = argus(&records, 0.0);
    assert_eq!(
        (p.verdict.as_str(), p.headline.as_str()),
        ("off", "Not measured: no conversation is held out.")
    );
    assert_eq!(argus(&records, 0.2).verdict, "not_enough");
    let held = conversation("held", false, "m", 100_000, 20, 2);
    assert_eq!(
        argus([&records[0], &held], 0.2).headline,
        "Not proven yet: 2 conversations so far."
    );
}

/// 40 conversations in each arm whose cost per request and whose requests per
/// message differ between the arms by the factors given, with the same spread.
fn arms(per_request: f64, requests: impl Fn(usize) -> u64) -> Vec<UsageRecord> {
    (0..80)
        .map(|i| {
            let with = i % 2 == 0;
            let requests = requests(i);
            let wobble = 1.0 + ((i / 2) % 7) as f64 / 50.0;
            let cost = 10_000.0 * requests as f64 * wobble * if with { per_request } else { 1.0 };
            conversation(&format!("c{i:02}"), with, "m", cost as i64, requests, 1)
        })
        .collect()
}

#[test]
fn the_verdict_follows_the_cost_per_message_and_then_the_cost_per_request() {
    // Requests per message vary so much that the cost per message cannot settle.
    let wild = |i: usize| 10 + [0, 90, 5, 300, 20, 700, 60, 3][(i / 2 * 5 + i % 2 * 3) % 8];
    let p = argus(&arms(0.9, wild), 0.5);
    assert_eq!(p.verdict, "saves_per_request", "{p:#?}");
    assert!(
        p.headline.starts_with("Argus saves 10.0% per request (between ")
            && p.headline.ends_with("the number of requests is not settled."),
        "{}",
        p.headline
    );
    assert!(p.detail.contains("Requests per message: "), "{}", p.detail);
    let p = argus(&arms(1.1, wild), 0.5);
    assert_eq!(p.verdict, "costs_per_request");
    assert!(
        p.headline.starts_with("Argus costs 10.0% more per request"),
        "{}",
        p.headline
    );
    let p = argus(&arms(1.0, wild), 0.5);
    assert_eq!(p.verdict, "unclear");
    assert!(
        p.headline
            .starts_with("No clear difference yet: per message you type between ")
            && p.headline.contains("% less and "),
        "{}",
        p.headline
    );
    // Cheaper requests, but twice as many: the message says what it costs.
    let p = argus(&arms(0.9, |i| if i % 2 == 0 { 40 } else { 20 }), 0.5);
    assert_eq!(p.verdict, "costs");
    assert!((p.effects[0].percent - 80.0).abs() < 0.1, "{:?}", p.effects);
    assert!(
        p.headline
            .starts_with("Argus costs 80.0% more per message you type (between "),
        "{}",
        p.headline
    );
    let percent = |m: &str| p.effects.iter().find(|e| e.metric == m).unwrap().percent;
    assert!((percent("cost_per_request") + 10.0).abs() < 0.1);
    assert!((percent("requests_per_message") - 100.0).abs() < 0.1);
}

#[test]
fn a_saving_that_only_one_set_of_prices_shows_is_said_to_be_one() {
    // With Argus: less uncached input, more output. At output 8 that costs, at 5 it is even.
    let records: Vec<UsageRecord> = (0..60)
        .map(|i| {
            let with = i % 2 == 0;
            let k = 1_000 + 10 * (i as i64 / 2 % 11);
            let (input, output) = if with { (50 * k, 20 * k) } else { (100 * k, 10 * k) };
            UsageRecord {
                output_tokens: output,
                ..conversation(&format!("c{i}"), with, "m", input, 20, 2)
            }
        })
        .collect();
    let p = argus(&records, 0.5);
    assert_eq!(p.verdict, "costs", "{p:#?}");
    assert!(p.effects_other_weights[0].percent.abs() < 0.01);
    assert!(
        p.detail.contains("With other price weights this is not clear."),
        "{}",
        p.detail
    );
    assert_eq!(p.effects_other_weights.len(), 2);
}

#[test]
fn the_one_step_test_compares_the_conversations_its_coin_placed() {
    let of = |i: usize, arm: Value, cost: i64, seen: u64| UsageRecord {
        reasoning_tokens: 3_000,
        ..record(
            &format!("c{i:02}"),
            PROXY_ARM,
            "m",
            cost,
            json!({"requests": 20, "randomized": false, "family": format!("f{i:02}"), "typed_messages": 2, "batch_arm": arm, "output_tokens_seen": seen}),
        )
    };
    let mut records: Vec<UsageRecord> = (0..40)
        .map(|i| {
            let with = i % 2 == 0;
            let wobble = 1_000 * (i as i64 / 2 % 9);
            let (cost, seen) = if with { (80_000, 30_000) } else { (100_000, 20_000) };
            of(i, json!(with), cost + wobble, seen)
        })
        .collect();
    // Never in the test: not there, not left out.
    records.extend((40..90).map(|i| of(i, Value::Null, 5_000_000, 1)));
    records.push(conversation("held", false, "m", 5_000_000, 20, 2));
    let p = batch_reads(&records, "trial", None);
    assert_eq!((p.treated.families, p.control.families), (20, 20));
    assert_eq!(p.left_out, LeftOut::default());
    assert_eq!(p.verdict, "saves", "{p:#?}");
    assert!(p.headline.starts_with("Reading in one step saves "), "{}", p.headline);
    assert!(
        p.detail
            .starts_with("20 conversations with the line against 20 without it"),
        "{}",
        p.detail
    );
    let metrics: Vec<&str> = p.effects.iter().map(|e| e.metric.as_str()).collect();
    assert_eq!(metrics, FAMILY_METRICS);
    assert!(
        (p.effects[3].percent - 50.0).abs() < 0.1,
        "reads half as much again per request"
    );
    assert!(!p.detail.contains("Thinking"), "{}", p.detail);
    // Part of a family outside the test: the family was not placed whole.
    let mut partly = records[40].clone();
    partly.monitor = json!({"requests": 5, "family": "f00"}).to_string();
    records.push(partly);
    let p = batch_reads(&records, "trial", None);
    assert_eq!((p.treated.families, p.left_out.not_random), (19, 1));
    // Words without data.
    let words = |mode: &str| {
        let p = batch_reads(&records[40..90], mode, None);
        (p.verdict, p.headline)
    };
    assert_eq!(words("off"), ("off".into(), "Off: the test is not running.".into()));
    assert_eq!(
        words("on"),
        (
            "off".into(),
            "Not measured: every new conversation gets the line.".into()
        )
    );
    assert_eq!(
        words("trial"),
        (
            "not_enough".into(),
            "Not proven yet: no conversation to compare so far.".into()
        )
    );
}

#[test]
fn what_argus_wrap_took_out_counts_also_where_nothing_else_runs() {
    let wrapped = json!({"wrapped": {"commands": 2, "tokens_before": 5_000, "tokens_after": 1_000, "opened": 0}});
    let with = |mode: &str| UsageRecord {
        removed_tokens_sent: 24_000,
        ..record(mode, mode, "m", 10_000, wrapped.clone())
    };
    let c = calculated([&with(PROXY_ARM)]);
    assert_eq!((c.removed_once, c.removed_later), (4_000, 20_000));
    // 4,000 + 2,000, on top of what was spent.
    assert!((c.net - 6_000.0).abs() < 1e-9, "{c:?}");
    assert!((c.share.unwrap() - 6_000.0 / (c.cost + 6_000.0)).abs() < 1e-12);
    // Held out from the rules, not from the wrapper.
    let both = calculated(&[with(PROXY_ARM), with(HOLDOUT_ARM)]);
    assert_eq!((both.removed_once, both.net), (c.removed_once, c.net));
    assert!(
        (both.share_of_all.unwrap() - c.share.unwrap()).abs() < 1e-12,
        "{both:?}"
    );
}

#[test]
fn the_calculated_saving_by_hand() {
    let rules = json!({"by_rule": {
        "check": {"tokens_before": 1_000, "tokens_after": 300, "shadow_tokens_before": 9_999, "shadow_tokens_after": 1},
        "fold": {"tokens_before": 200, "tokens_after": 100}
    }});
    let full = UsageRecord {
        cached_input_tokens: 8_000,
        output_tokens: 500,
        pack_tokens: 300,
        removed_tokens_sent: 4_000,
        added_tokens_sent: 1_750,
        rule_stats: rules.to_string(),
        ..record("a", PROXY_ARM, "m", 10_000, json!({"note_tokens": 50}))
    };
    let c = calculated([&full]);
    // 800 + 2,000 + 4,000
    assert_eq!(c.cost, 6_800.0);
    assert_eq!((c.removed_once, c.removed_later), (800, 3_200));
    assert_eq!((c.added_once, c.added_later), (350, 1_400));
    // (800 + 320) - (350 + 140)
    assert!((c.net - 630.0).abs() < 1e-9, "{c:?}");
    assert!((c.share.unwrap() - 630.0 / 7_430.0).abs() < 1e-12);
    assert_eq!(c.share_of_all, c.share, "nobody held out");
    // A copy takes over what its parent removed: only later sends. An older record counted no
    // later send, which takes nothing from the others. A background session counts too.
    let copy = UsageRecord {
        removed_tokens_sent: 1_000,
        ..record("b", BACKGROUND_MODE, "m", 1_000, json!({}))
    };
    let old = UsageRecord {
        rule_stats: rules.to_string(),
        ..record("c", PROXY_ARM, "m", 1_000, json!({}))
    };
    let held = record("d", HOLDOUT_ARM, "m", 10_000, json!({}));
    let ab = UsageRecord {
        id: "e".into(),
        monitor: json!({"ab_arm": "on"}).to_string(),
        ..full.clone()
    };
    let other = UsageRecord {
        mode: "history".into(),
        ..full.clone()
    };
    let c = calculated(&[full, copy, old, held, ab, other]);
    assert_eq!((c.removed_once, c.removed_later), (1_600, 4_200));
    assert_eq!(c.cost, 8_800.0);
    let net = 1_600.0 + 420.0 - 490.0;
    assert!((c.net - net).abs() < 1e-9);
    assert!((c.share.unwrap() - net / (8_800.0 + net)).abs() < 1e-12);
    assert!((c.share_of_all.unwrap() - net / (18_800.0 + net)).abs() < 1e-12);
    assert_eq!(c.window_days, None, "the caller knows the time");
    // Added more than removed: negative, and shown as it is.
    let packs = UsageRecord {
        pack_tokens: 900,
        added_tokens_sent: 900,
        ..record("p", PROXY_ARM, "m", 9_000, json!({}))
    };
    let c = calculated(&[packs]);
    assert_eq!((c.net, c.share), (-900.0, Some(-900.0 / 8_100.0)));
    let none = calculated(&[]);
    assert_eq!(
        (none.cost, none.net, none.share, none.share_of_all),
        (0.0, 0.0, None, None)
    );
}

fn window(arm: Value, map_tokens: i64, again: (i64, i64, i64), search: (i64, i64)) -> Value {
    json!({"at": 1, "arm": arm, "sent": arm == json!(true), "map_tokens": map_tokens, "map_files": 3, "requests": 20,
        "again_calls": again.0, "again_tokens": again.1, "again_named": again.2,
        "search_calls": search.0, "search_tokens": search.1, "tool_tokens": 9_000, "closed": true})
}

#[test]
fn the_map_is_measured_over_complete_windows_also_when_it_is_not_sent() {
    let mut open = window(Value::Null, 400, (99, 99_999, 0), (99, 99_999));
    open["closed"] = json!(false);
    let records = [
        record(
            "a",
            PROXY_ARM,
            "m",
            1,
            json!({"windows": [window(Value::Null, 400, (4, 4_000, 3), (2, 600)), open]}),
        ),
        // Held out: it counts as measured, and a coin there changed nothing. No map was built in the second.
        record(
            "b",
            HOLDOUT_ARM,
            "m",
            1,
            json!({"windows": [window(json!(true), 300, (6, 2_000, 2), (0, 0)), window(Value::Null, 0, (2, 3_000, 0), (4, 900))]}),
        ),
        record(
            "c",
            PROXY_ARM,
            "m",
            1,
            json!({"ab_arm": "off", "windows": [window(Value::Null, 400, (50, 50, 0), (0, 0))]}),
        ),
    ];
    let p = working_map(&records, "shadow", false, 0);
    assert_eq!((p.compactions, p.verdict.as_str(), &p.trial), (3, "off", &None));
    let c = p.per_compaction.unwrap();
    assert_eq!(
        (c.again_calls, c.again_tokens, c.search_calls, c.search_tokens),
        (4.0, 3_000.0, 2.0, 500.0)
    );
    assert_eq!(p.map_tokens, Some(350.0));
    assert_eq!(p.named_share, Some(0.5), "5 of 10 reads where a map was built");
    assert_eq!(
        p.headline,
        "Only measured, not sent: after a compaction Codex finds things again with about 3,500 tokens."
    );
    assert!(
        p.detail
            .starts_with("Over 3 compactions, Codex read known files again with 4.0 calls (3,000 tokens)"),
        "{}",
        p.detail
    );
    assert!(
        p.detail
            .contains("The map has about 350 tokens. The map would name the file of 50% of the known files that Codex read again."),
        "{}",
        p.detail
    );
    assert_eq!(
        working_map(&records, "on", false, 0).headline,
        "Not measured: every compaction gets the map."
    );
    let none = working_map(&[], "shadow", false, 0);
    assert_eq!(
        (none.compactions, none.per_compaction, none.map_tokens, none.named_share),
        (0, None, None, None)
    );
    assert_eq!(none.headline, "Only measured, not sent: no compaction seen yet.");
    assert_eq!(working_map(&[], "off", false, 0).verdict, "off");
    assert_eq!(working_map(&[], "trial", false, 0).verdict, "not_enough");
}

#[test]
fn compactions_outside_the_test_of_the_map_are_explained() {
    let of = |n: usize| {
        let windows = vec![window(Value::Null, 400, (3, 4_000, 2), (1, 500)); n];
        record("a", PROXY_ARM, "m", 1, json!({ "windows": windows }))
    };
    let p = working_map(&[of(7)], "trial", false, 0);
    assert_eq!(
        p.headline,
        "Not proven yet: 0 compactions with the map and 0 without it."
    );
    assert!(
        p.detail.starts_with("At least 10 of each are needed. None of the 7 compactions counted so far was in the test: they came before it, were in held-out conversations, or no map could be built. Over 7 compactions, "),
        "{}",
        p.detail
    );
    let p = working_map(&[of(1)], "trial", false, 0);
    assert!(
        p.detail.contains("needed. The one compaction counted so far was not in the test: it came before it, was in a held-out conversation, or no map could be built. Over 1 compaction, "),
        "{}",
        p.detail
    );
    // Nothing to explain without a compaction, and once one was in the test.
    for records in [vec![], map_trial(3, 0)] {
        let p = working_map(&records, "trial", false, 0);
        assert_eq!(p.verdict, "not_enough");
        assert!(!p.detail.contains("in the test"), "{}", p.detail);
    }
}

/// `n` compactions in each arm; with the map Codex reads `spared` fewer tokens to find things.
fn map_trial(n: i64, spared: i64) -> Vec<UsageRecord> {
    let windows: Vec<Value> = (0..2 * n)
        .map(|i| {
            let with = i % 2 == 0;
            let tokens = 5_000 + 137 * (i / 2 % 7) - if with { spared } else { 0 };
            window(json!(with), 400, (3, tokens, 2), (2, 500))
        })
        .collect();
    vec![record("a", PROXY_ARM, "m", 1, json!({ "windows": windows }))]
}

#[test]
fn the_test_of_the_map_weighs_what_it_spares_against_what_it_adds() {
    let p = working_map(&map_trial(20, 2_000), "trial", false, 0);
    assert_eq!(p.verdict, "saves", "{p:#?}");
    let t = p.trial.as_ref().unwrap();
    assert_eq!((t.with.windows, t.without.windows), (20, 20));
    assert_eq!(t.with.find_calls, Some(5.0));
    let metrics: Vec<&str> = t.effects.iter().map(|e| e.metric.as_str()).collect();
    assert_eq!(metrics, ["find_calls", "find_tokens", "net_tokens"]);
    let e = &t.effects[1];
    assert!(
        (e.difference + 2_000.0).abs() < 1e-6 && e.high < -400.0 && e.low < e.high,
        "{e:?}"
    );
    assert_eq!(
        (t.effects[0].difference, t.effects[0].low, t.effects[0].high),
        (0.0, 0.0, 0.0)
    );
    assert!(
        p.headline.starts_with(
            "The map adds 400 tokens and spares about 2,000: 1,600 fewer tokens per compaction in all (between "
        ),
        "{}",
        p.headline
    );
    let net = &t.effects[2];
    assert!(
        (net.difference + 1_600.0).abs() < 1e-6 && (net.high - e.high - 400.0).abs() < 1e-6,
        "{net:?} {e:?}"
    );
    assert!(
        p.detail
            .contains("about finding things again, not about cost as a whole"),
        "{}",
        p.detail
    );
    // It spares 100 tokens and adds 400: fewer are read, and it costs all the same.
    let p = working_map(&map_trial(200, 100), "trial", false, 0);
    assert!(p.trial.as_ref().unwrap().effects[1].high < 0.0);
    assert_eq!(p.verdict, "costs", "{p:#?}");
    assert!(
        p.headline.starts_with(
            "The map adds 400 tokens and spares about 100: 300 more tokens per compaction in all (between "
        ),
        "{}",
        p.headline
    );
    // It spares what it adds: nobody knows yet.
    let p = working_map(&map_trial(20, 400), "trial", false, 0);
    assert_eq!(p.verdict, "unclear", "{p:#?}");
    assert!(
        p.headline
            .starts_with("Not clear yet whether the map pays for itself: it adds 400 tokens and spares about 400, "),
        "{}",
        p.headline
    );
    let p = working_map(&map_trial(20, -2_000), "trial", false, 0);
    assert_eq!(p.verdict, "costs");
    assert!(
        p.headline.starts_with(
            "The map adds 400 tokens, and Codex reads about 2,000 more to find things again: 2,400 more tokens"
        ),
        "{}",
        p.headline
    );
    let p = working_map(&map_trial(9, 2_000), "trial", false, 0);
    assert_eq!((p.verdict.as_str(), p.trial.unwrap().effects.len()), ("not_enough", 0));
    assert_eq!(
        p.headline,
        "Not proven yet: 9 compactions with the map and 9 without it."
    );
    // The test was stopped: what it showed stays.
    let p = working_map(&map_trial(20, 2_000), "shadow", false, 0);
    assert_eq!(p.verdict, "saves");
    assert!(p.detail.contains("not running now"), "{}", p.detail);
}

/// [`map_trial`] with 2,000 tokens spared and the thinking of each window, `None` where
/// an older version of Argus counted it.
fn thought(n: i64, tokens: impl Fn(i64, bool) -> Option<i64>) -> MapProof {
    let mut records = map_trial(n, 2_000);
    let mut monitor: Value = serde_json::from_str(&records[0].monitor).unwrap();
    for (i, w) in monitor["windows"].as_array_mut().unwrap().iter_mut().enumerate() {
        w["reasoning"] = json!(tokens(i as i64, w["arm"] == true));
    }
    records[0].monitor = monitor.to_string();
    working_map(&records, "trial", false, 0)
}

#[test]
fn the_test_of_the_map_says_what_it_did_to_thinking_and_does_not_go_by_it() {
    let of = |p: &MapProof| {
        let effects = p.trial.clone().unwrap().effects;
        effects.into_iter().find(|e| e.metric == "reasoning_tokens")
    };
    let plain = working_map(&map_trial(20, 2_000), "trial", false, 0);
    assert_eq!(of(&plain), None, "windows of an older version say nothing about it");
    assert!(!plain.detail.contains("Thinking"), "{}", plain.detail);

    let spread = |i: i64| 90 * (i / 2 % 5);
    let less = thought(20, |i, with| Some(4_000 + spread(i) - if with { 1_000 } else { 0 }));
    let e = of(&less).unwrap();
    assert!((e.difference + 1_000.0).abs() < 1e-6 && e.high < 0.0, "{e:?}");
    assert!(
        less.detail
            .contains("Thinking per compaction: 1,000 fewer tokens with the map (between "),
        "{}",
        less.detail
    );
    // Twice as much thinking, and the verdict stays about finding things.
    let more = thought(20, |i, with| Some((4_000 + spread(i)) * if with { 2 } else { 1 }));
    assert!(
        more.detail.contains(" more tokens with the map (between "),
        "{}",
        more.detail
    );
    assert_eq!((more.verdict.as_str(), &more.headline), ("saves", &plain.headline));
    // Codex did not think at all: nothing to tell.
    let none = thought(20, |_, _| Some(0));
    assert_eq!(of(&none).map(|e| (e.low, e.high)), Some((0.0, 0.0)));
    assert!(!none.detail.contains("Thinking"), "{}", none.detail);
    // Nine windows with a number in one group are too few, however many there are without.
    let few = thought(20, |i, with| (!with || i < 18).then_some(4_000 + spread(i)));
    assert_eq!(of(&few), None);
}

// ---------------------------------------------------------------------------
// What a comparison must not be fooled by
// ---------------------------------------------------------------------------

/// Conversations of every length (median about nine requests), half of them with a
/// line that saves a quarter of the requests and makes each 10% dearer: a true
/// change of -17.5% per message, which the cost keeps exactly.
fn short_and_long(seed: u64, conversations: usize) -> Vec<UsageRecord> {
    let mut rng = Normal(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xb47c);
    for _ in 0..8 {
        rng.uniform();
    }
    (0..conversations)
        .map(|i| {
            let with = rng.uniform() < 0.5;
            let work = (2.2 + 1.2 * rng.next()).exp().min(3_000.0);
            let typed = (1.0 + work / 15.0 * rng.uniform()).floor() as u64;
            let per_request = (10.0 + 0.5 * rng.next()).exp();
            let (fewer, dearer) = if with { (0.75, 1.1) } else { (1.0, 1.0) };
            record(
                &format!("c{i:04}"),
                PROXY_ARM,
                "m",
                (work * fewer * per_request * dearer) as i64,
                json!({"requests": ((work * fewer).round() as u64).max(1), "typed_messages": typed,
                    "family": format!("f{i:04}"), "batch_arm": with}),
            )
        })
        .collect()
}

/// A minimum of requests drops the cheapest conversations of the group that needs
/// fewer of them, and hid most of this saving (-7.6% shown, the truth in 44% of the
/// intervals). With every conversation in it, the estimate is right.
#[test]
fn a_saving_of_requests_is_seen_whole_though_most_conversations_are_short() {
    const SETS: u64 = 160;
    let truth = -17.5;
    let found: Vec<Effect> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..4u64)
            .map(|part| {
                s.spawn(move || {
                    (part * SETS / 4..(part + 1) * SETS / 4)
                        .map(|seed| {
                            let records = short_and_long(seed, 600);
                            let (families, left_out) = families(&records, |_, m| {
                                m.batch_arm.as_bool().map_or(Place::Outside, Place::Coin)
                            });
                            assert_eq!((families.len(), left_out), (600, LeftOut::default()));
                            let points = log_points(&families, &vec![0; 600], |f| f.metric(COST_PER_MESSAGE));
                            effect(COST_PER_MESSAGE, &points, SEED).unwrap().0
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    let n = found.len() as f64;
    let mean = percent_of(found.iter().map(|e| (1.0 + e.percent / 100.0).ln()).sum::<f64>() / n);
    let holds = found.iter().filter(|e| e.low <= truth && truth <= e.high).count() as f64 / n;
    println!(
        "mean estimate {mean:.1}% (true {truth}%), interval holds the truth in {:.0}%",
        holds * 100.0
    );
    assert!((mean - truth).abs() < 2.5, "{mean}");
    assert!(holds >= 0.9, "{holds}");
}

/// `n` conversations in each arm with `requests(i)` requests for one message, each
/// request at about 10,000, times `per_request` with Argus.
fn sized(n: usize, per_request: f64, requests: impl Fn(usize, bool) -> u64) -> Vec<UsageRecord> {
    (0..2 * n)
        .map(|i| {
            let with = i % 2 == 0;
            let requests = requests(i / 2, with);
            let wobble = 1.0 + (i / 2 % 7) as f64 / 50.0;
            let cost = 10_000.0 * requests as f64 * wobble * if with { per_request } else { 1.0 };
            conversation(&format!("c{i:03}"), with, "m", cost as i64, requests, 1)
        })
        .collect()
}

#[test]
fn no_verdict_rests_on_a_request_when_one_group_has_more_short_conversations() {
    // Long conversations of very different length, so that the cost per message stays open.
    let long = |k: usize| 20 + [0, 900, 5, 300, 20, 2_000, 60, 3][k * 5 % 8];
    // As many short ones in both groups: the cost per request may be named.
    let even = argus(&sized(60, 0.8, |k, _| if k % 3 == 0 { 4 } else { long(k) }), 0.5);
    assert_eq!(even.verdict, "saves_per_request", "{even:#?}");
    assert_eq!(
        (even.left_out.short, even.treated.families, even.control.families),
        (40, 60, 60)
    );
    assert!(
        even.detail
            .contains("40 with fewer than 10 requests count in the cost per message, not in the numbers per request."),
        "{}",
        even.detail
    );
    // Half of them with Argus and one in twelve held out: what is left over is not alike.
    let uneven = sized(60, 0.8, |k, with| {
        let short = if with { k % 2 == 0 } else { k % 12 == 0 };
        if short {
            4
        } else {
            long(k)
        }
    });
    let p = argus(&uneven, 0.5);
    assert!(
        !p.verdict.contains("per_request") && !p.headline.contains("per request"),
        "{p:#?}"
    );
    assert!(
        p.detail.contains(
            "The numbers per request are not used: 50% of the conversations with Argus and 8% of those held out have fewer than 10 requests, so the longer ones are not the same kind in both groups."
        ),
        "{}",
        p.detail
    );
    assert!(!p.detail.contains("Per request"), "{}", p.detail);
    assert!(
        !p.detail.contains("not in the numbers per request"),
        "said once: {}",
        p.detail
    );
    // A table would show them all the same, so they are not given.
    let metrics = |effects: &[Effect]| effects.iter().map(|e| e.metric.clone()).collect::<Vec<_>>();
    assert_eq!(metrics(&p.effects), ["cost_per_message", "requests_per_message"]);
    assert_eq!(metrics(&p.effects_other_weights), ["cost_per_message"]);
    assert_eq!(p.needed_per_request, None);
    assert_eq!(
        metrics(&even.effects_other_weights),
        ["cost_per_message", "cost_per_request"]
    );
}

#[test]
fn a_family_of_short_conversations_has_a_cost_per_message_and_none_per_request() {
    let p = argus(
        [
            &conversation("a", true, "m", 9_000, 9, 3),
            &conversation("b", false, "m", 9_000, 1, 1),
        ],
        0.2,
    );
    assert_eq!((p.treated.families, p.control.families, p.left_out.short), (1, 1, 2));
    assert!((p.treated.typical["requests_per_message"] - 3.0).abs() < 1e-9);
    assert!((p.treated.typical["cost_per_message"] - 3_000.0).abs() < 1e-6);
    assert!(
        !p.treated.typical.contains_key("cost_per_request"),
        "{:?}",
        p.treated.typical
    );
    // No request at all is no conversation.
    let none = argus([&conversation("a", true, "m", 9_000, 0, 3)], 0.2);
    assert_eq!((none.treated.families, none.left_out.no_count), (0, 1));
}

/// An older version stored no family: each sub-agent would count as a conversation
/// of its own, though one coin placed them all.
#[test]
fn records_without_a_family_are_left_out_and_said_to_be_older() {
    let mut records = simulated(4, 30, 20, -0.2);
    let before = argus(&records, 0.3);
    for i in 0..90 {
        let mode = if i % 3 == 0 { HOLDOUT_ARM } else { PROXY_ARM };
        let arm = if i % 3 == 0 { Value::Null } else { json!(i % 2 == 0) };
        let monitor = json!({"requests": 30, "randomized": true, "typed_messages": 2, "batch_arm": arm});
        records.push(record(&format!("sub{i}"), mode, "small", 9_000_000, monitor));
    }
    let after = argus(&records, 0.3);
    assert_eq!(after.effects, before.effects);
    assert_eq!(
        after.left_out,
        LeftOut {
            old: 90,
            ..before.left_out
        }
    );
    assert!(
        after.detail.contains("90 recorded by an older version of Argus"),
        "{}",
        after.detail
    );
    let b = batch_reads(&records, "trial", None);
    assert_eq!((b.treated.families + b.control.families, b.left_out.old), (0, 60));
    assert_eq!(b.verdict, "not_enough");
}

/// The share held out was raised half way, and the work of the second half is
/// dearer in both groups: no effect of Argus, but more held out of the dear half.
#[test]
fn a_change_of_the_share_held_out_is_not_taken_for_an_effect() {
    let of = |shares: [Value; 2]| -> Vec<UsageRecord> {
        (0..240)
            .map(|i| {
                let second = i >= 120;
                let held = if second { i % 2 == 0 } else { i % 5 == 0 };
                let cost = 200_000.0 * (1.0 + (i / 10 % 7) as f64 / 20.0) * if second { 1.6 } else { 1.0 };
                let mut r = conversation(&format!("c{i:03}"), !held, "m", cost as i64, 20, 2);
                let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
                if !shares[usize::from(second)].is_null() {
                    m["share"] = shares[usize::from(second)].clone();
                }
                r.monitor = m.to_string();
                r
            })
            .collect()
    };
    let p = argus(&of([json!(0.2), json!(0.5)]), 0.5);
    assert_eq!(p.verdict, "unclear", "{p:#?}");
    assert!(p.effects[0].percent.abs() < 2.0, "{:?}", p.effects[0]);
    assert!(
        p.detail
            .contains("compared on the same model and at the same share held out."),
        "{}",
        p.detail
    );
    // A record from before the share was stored is not compared with the others.
    assert_eq!(argus(&of([Value::Null, json!(0.5)]), 0.5).verdict, "unclear");
    // Told as one share, the same conversations would show a saving that is not there.
    assert_eq!(argus(&of([json!(0.2), json!(0.2)]), 0.5).verdict, "saves");
}

/// The model is not the reason when both groups have conversations on it.
#[test]
fn without_a_partner_the_share_held_out_is_told_from_the_model() {
    let at = |id: String, with: bool, model: &str, share: f64, k: i64| {
        let mut r = conversation(&id, with, model, 100_000 + 3_000 * (k % 7), 20, 2);
        let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
        m["share"] = json!(share);
        r.monitor = m.to_string();
        r
    };
    // One model; the share was changed between the two groups.
    let mut records: Vec<UsageRecord> = (0..9).map(|k| at(format!("a{k}"), true, "m", 0.2, k)).collect();
    records.extend((0..8).map(|k| at(format!("h{k}"), false, "m", 0.5, k)));
    let p = argus(&records, 0.5);
    assert_eq!((p.left_out.no_partner, p.left_out.no_partner_at_share), (0, 17));
    assert_eq!(
        p.detail,
        "9 conversations with Argus and 8 held out; a comparison needs at least 10 of each on the same model and at the same share held out. Left out: 17 that started at a share held out with no conversation on the same model in the other group."
    );
    // Two kinds of them, each with its own reason, next to a comparison.
    let mut records: Vec<UsageRecord> = (0..40)
        .map(|k| at(format!("c{k:02}"), k % 2 == 0, "m", 0.4, k / 2))
        .collect();
    records.extend((0..2).map(|k| at(format!("new{k}"), true, "m", 0.5, k)));
    records.extend((0..3).map(|k| at(format!("other{k}"), false, "alone", 0.4, k)));
    let p = argus(&records, 0.5);
    assert_eq!((p.left_out.no_partner, p.left_out.no_partner_at_share), (3, 2));
    assert_eq!((p.treated.families, p.control.families), (20, 20));
    assert!(
        p.detail
            .contains("compared on the same model and at the same share held out."),
        "{}",
        p.detail
    );
    assert!(
        p.detail.ends_with("Left out: 3 on a model without a conversation in the other group, 2 that started at a share held out with no conversation on the same model in the other group."),
        "{}",
        p.detail
    );
    // The test of the line compares across shares: there the share is never the reason.
    for (k, r) in records.iter_mut().enumerate() {
        let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
        m["batch_arm"] = json!(k % 2 == 0 && r.model == "m");
        r.monitor = m.to_string();
        r.mode = PROXY_ARM.into();
    }
    let p = batch_reads(&records, "trial", None);
    assert_eq!((p.left_out.no_partner, p.left_out.no_partner_at_share), (3, 0));
}

/// `n` conversations of each arm of a line's test, 20 requests and 2 messages each, with what
/// `of(with)` says they cost and thought per message.
fn line_trial(arm: &str, n: usize, of: impl Fn(bool) -> (i64, i64)) -> Vec<UsageRecord> {
    (0..2 * n)
        .map(|i| {
            let with = i % 2 == 0;
            let ((cost, thought), spread) = (of(with), 1.0 + (i / 2 % 9) as f64 / 20.0);
            let (output, thought) = (4 * thought.max(1_000), thought);
            UsageRecord {
                output_tokens: 2 * output,
                reasoning_tokens: (2.0 * thought as f64 * spread) as i64,
                ..record(
                    &format!("c{i:02}"),
                    PROXY_ARM,
                    "m",
                    (2.0 * cost as f64 * spread) as i64 - 16 * output,
                    json!({"requests": 20, "family": format!("f{i:02}"), "typed_messages": 2, arm: with}),
                )
            }
        })
        .collect()
}

#[test]
fn the_test_of_the_focus_line_goes_by_its_own_coin_and_tells_what_it_did_to_thinking() {
    let mut records = line_trial(
        "focus_arm",
        20,
        |with| {
            if with {
                (400_000, 3_000)
            } else {
                (500_000, 5_000)
            }
        },
    );
    // The other line's coin fell otherwise: each test sees only its own.
    for (i, r) in records.iter_mut().enumerate() {
        let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
        m["batch_arm"] = json!(i % 4 < 2);
        r.monitor = m.to_string();
    }
    let p = focus_line(&records, "trial", None);
    assert_eq!((p.treated.families, p.control.families), (20, 20));
    assert_eq!(p.left_out, LeftOut::default());
    assert_eq!(p.verdict, "saves", "{p:#?}");
    assert!(p.headline.starts_with("The focus line saves "), "{}", p.headline);
    assert!(
        p.detail.contains("Thinking per message: 40.0% less (between "),
        "{}",
        p.detail
    );
    assert!(!p.detail.contains("Bigger steps"), "{}", p.detail);
    let thought: Vec<f64> = (0..20).map(|k| 3_000.0 + 150.0 * f64::from(k % 9)).collect();
    let typical = p.treated.typical[REASONING_PER_MESSAGE];
    assert!((typical - geometric_mean(&thought).unwrap()).abs() < 1.0, "{typical}");
    assert_eq!(batch_reads(&records, "trial", None).verdict, "unclear");
    // Without its coin a conversation is in no test, and a held-out one never.
    let (mut outside, mut held) = (records.clone(), records.clone());
    outside.iter_mut().for_each(|r| {
        r.monitor = json!({"requests": 20, "family": r.id, "typed_messages": 2, "batch_arm": true}).to_string();
    });
    held.iter_mut().for_each(|r| r.mode = HOLDOUT_ARM.into());
    assert_eq!(focus_line(&outside, "trial", None).left_out, LeftOut::default());
    assert_eq!(focus_line(&held, "trial", None).left_out.not_random, 40);
    // Words without data.
    let words = |mode: &str, blocked: Option<Block>| {
        let p = focus_line(&[], mode, blocked);
        (p.verdict, p.headline)
    };
    let said = |verdict: &str, headline: &str| (verdict.to_string(), headline.to_string());
    assert_eq!(words("off", None), said("off", "Off: the test is not running."));
    assert_eq!(
        words("on", None),
        said("off", "Not measured: every new conversation gets the line.")
    );
    assert_eq!(
        words("trial", None),
        said("not_enough", "Not proven yet: no conversation to compare so far.")
    );
    assert_eq!(
        words("trial", Some(Block::Enhancer)),
        said("blocked", "Not sent: \"Rewrite each request you type\" is off.")
    );
}

/// Less thinking is no saving by itself: it is a part of the cost, and may have been needed.
#[test]
fn thinking_never_decides_a_verdict() {
    let judged = |with: (i64, i64), without: (i64, i64)| {
        let p = focus_line(
            &line_trial("focus_arm", 20, |w| if w { with } else { without }),
            "trial",
            None,
        );
        let thought = p
            .effects
            .iter()
            .find(|e| e.metric == REASONING_PER_MESSAGE)
            .unwrap()
            .clone();
        (p, side(thought.low, thought.high))
    };
    // A third of the thinking at the same cost.
    let (p, thinking) = judged((500_000, 2_000), (500_000, 6_000));
    assert_eq!((p.verdict.as_str(), thinking), ("unclear", -1), "{p:#?}");
    assert!(!p.headline.contains("think"), "{}", p.headline);
    assert!(
        p.detail.contains("Thinking per message: 66.7% less (between "),
        "{}",
        p.detail
    );
    // More of it, and yet cheaper.
    let (p, thinking) = judged((350_000, 6_000), (500_000, 4_000));
    assert_eq!((p.verdict.as_str(), thinking), ("saves", 1), "{p:#?}");
    assert!(
        p.detail.contains("Thinking per message: 50.0% more (between "),
        "{}",
        p.detail
    );
    // None at all is no number, not 0.
    let (families, _) = families(&line_trial("focus_arm", 1, |_| (9_000, 0)), |_, _| Place::Coin(true));
    assert_eq!(families[0].metric(REASONING_PER_MESSAGE), None);
    assert!(families[0].metric(COST_PER_MESSAGE).is_some());
}

#[test]
fn thinking_is_weighed_with_the_prices_of_each_model() {
    let of = |id: &str, mode: &str, model: &str, tokens: [i64; 4], monitor: Value| UsageRecord {
        cached_input_tokens: tokens[1],
        output_tokens: tokens[2],
        reasoning_tokens: tokens[3],
        ..record(id, mode, model, tokens[0], monitor)
    };
    let person = |messages: u64| json!({"requests": 9, "family": "a", "typed_messages": messages});
    let huge = [9_000_000, 0, 9_000_000, 9_000_000];
    let records = [
        of(
            "a",
            PROXY_ARM,
            "gpt-6.2-sol",
            [1_000_000, 900_000, 10_000, 4_000],
            person(3),
        ),
        of(
            "agent",
            PROXY_ARM,
            "gpt-5.2",
            [100_000, 50_000, 2_000, 1_000],
            person(0),
        ),
        of(
            "held",
            HOLDOUT_ARM,
            "gpt-6-luna",
            [200_000, 100_000, 4_000, 1_000],
            person(1),
        ),
        // Codex's own, those of an `argus ab` run, and what did not go through Argus.
        of(
            "review",
            BACKGROUND_MODE,
            "codex-auto-review",
            huge,
            json!({"background": "guardian"}),
        ),
        of("title", PROXY_ARM, "gpt-6-luna", huge, json!({"background": "title"})),
        of(
            "run",
            PROXY_ARM,
            "gpt-6.2-sol",
            huge,
            json!({"ab_arm": "on", "typed_messages": 1}),
        ),
        of("imported", "codex", "gpt-6.2-sol", huge, json!({})),
    ];
    let t = thinking(&records, 30, &argus(&records, 0.0));
    assert_eq!((t.window_days, t.tokens, t.output_tokens), (30, 6_000, 16_000));
    let close = |a: Option<f64>, b: f64| (a.unwrap() - b).abs() < 1e-9;
    assert!(close(t.share_of_output, 6_000.0 / 16_000.0), "{t:?}");
    assert!(close(t.per_message, 1_500.0), "{t:?}");
    let thought = 5.0 * 4_000.0 + 8.0 * 1_000.0 + 5.0 * 1_000.0;
    let read = (100_000.0 + 0.05 * 900_000.0) + (50_000.0 + 0.1 * 50_000.0) + (100_000.0 + 0.1 * 100_000.0);
    let cost = read + 5.0 * 10_000.0 + 8.0 * 2_000.0 + 5.0 * 4_000.0;
    assert!(close(t.share_of_cost, thought / cost), "{t:?}");
    assert_eq!(
        t.text,
        "In the last 30 days Codex used 6,000 tokens to think in your conversations, about 1,500 for each message you typed. \
         That is about 38% of what it wrote and about 8% of the cost (calculated, at the price of output). \
         What it read is about 78% of the cost, because every request sends the whole conversation again. \
         Whether Argus changes how much it thinks is not measured: no conversation is held out."
    );
    // A damaged record: thinking is a part of the output, and no count is negative.
    let odd = [
        of("a", PROXY_ARM, "m", [10, 0, 100, 900], json!({"typed_messages": "x"})),
        of("b", PROXY_ARM, "m", [-5, -5, -5, -5], json!(null)),
    ];
    let t = thinking(&odd, 30, &Proof::default());
    assert_eq!((t.tokens, t.output_tokens, t.per_message), (100, 100, None));
    assert_eq!(t.share_of_output, Some(1.0));
    assert!(
        !t.text.contains("message you typed") && !t.text.contains("What it read"),
        "{}",
        t.text
    );
}

#[test]
fn the_words_about_thinking_say_only_what_is_known() {
    let words = |records: &[UsageRecord], share: f64| {
        let t = thinking(records, 30, &argus(records, share));
        (t.share_of_output, t.share_of_cost, t.per_message, t.text)
    };
    assert_eq!(
        words(&[], 0.2),
        (
            None,
            None,
            None,
            "In the last 30 days no conversation of yours went through Argus.".into()
        )
    );
    let mut silent = conversation("a", true, "m", 50_000, 20, 2);
    silent.output_tokens = 400;
    assert_eq!(
        words(&[silent], 0.2),
        (
            Some(0.0),
            Some(0.0),
            Some(0.0),
            "In the last 30 days Codex used no tokens to think in your conversations.".into()
        )
    );
    // A coin that placed `n` conversations in each group, thinking `with` and `without`.
    let held_out = |n: usize, with: i64, without: i64| {
        let mut records = line_trial("focus_arm", n, |w| (500_000, if w { with } else { without }));
        for (i, r) in records.iter_mut().enumerate() {
            let placed = conversation(&r.id, i % 2 == 0, "m", 0, 20, 2);
            (r.mode, r.monitor) = (placed.mode, placed.monitor);
        }
        words(&records, 0.5).3
    };
    let told = |text: String| text.rsplit_once(" again. ").unwrap().1.to_string();
    assert_eq!(
        told(held_out(4, 3_000, 5_000)),
        "Whether Argus changes how much it thinks is not known yet: there are too few conversations with thinking to compare."
    );
    let less = told(held_out(20, 3_000, 5_000));
    assert!(
        less.starts_with(
            "With Argus it thinks 40.0% less per message than in conversations held out from Argus (between "
        ),
        "{less}"
    );
    let more = told(held_out(20, 5_000, 4_000));
    assert!(
        more.starts_with("With Argus it thinks 25.0% more per message"),
        "{more}"
    );
    let open = told(held_out(20, 4_950, 5_000));
    assert!(
        open.starts_with("Argus makes no clear difference to its thinking so far: per message between ")
            && open.contains("% less and ")
            && open.ends_with("% more, compared with conversations held out from Argus."),
        "{open}"
    );
}

/// Fewer but bigger steps cost more each: that is how the line works, not a cost.
#[test]
fn the_one_step_test_is_decided_by_the_cost_per_message_alone() {
    let wild = |k: usize, _| 10 + [0, 90, 5, 300, 20, 700, 60, 3][k * 5 % 8];
    let tested = |per_request: f64, requests: &dyn Fn(usize, bool) -> u64| {
        let mut records = sized(40, per_request, requests);
        for (i, r) in records.iter_mut().enumerate() {
            r.mode = PROXY_ARM.into();
            let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
            m["batch_arm"] = json!(i % 2 == 0);
            r.monitor = m.to_string();
        }
        batch_reads(&records, "trial", None)
    };
    let p = tested(1.2, &wild);
    let request = p.effects.iter().find(|e| e.metric == "cost_per_request").unwrap();
    assert!(request.low > 5.0, "{request:?}");
    assert_eq!(p.verdict, "unclear", "{p:#?}");
    assert!(!p.headline.contains("per request"), "{}", p.headline);
    assert!(
        p.detail.contains("Per request: 20.0% more (")
            && p.detail.contains("Bigger steps are expected to cost more each."),
        "{}",
        p.detail
    );
    let p = tested(1.2, &|_, with| if with { 20 } else { 40 });
    assert_eq!(p.verdict, "saves", "{p:#?}");
    assert!(p.detail.contains("Bigger steps are expected"), "{}", p.detail);
}

/// Two looks at the same data find something by chance more often than one, so the
/// second one, the cost per request, has to be surer.
#[test]
fn a_cost_per_request_that_only_the_95_percent_interval_shows_is_no_verdict() {
    let wild = |k: usize, _| 10 + [0, 90, 5, 300, 20, 700, 60, 3][k * 5 % 8];
    // From a difference that is nothing to one that is certain, in small steps.
    let seen: Vec<(String, i8, String)> = (0..60)
        .map(|step| {
            let p = argus(&sized(40, 1.0 - step as f64 * 0.002, wild), 0.5);
            let e = p.effects.iter().find(|e| e.metric == "cost_per_request").unwrap();
            (p.verdict.clone(), side(e.low, e.high), p.detail)
        })
        .collect();
    let between: Vec<_> = seen.iter().filter(|(v, side, _)| *side < 0 && v == "unclear").collect();
    assert!(!between.is_empty(), "the 95% interval alone decided");
    for (_, _, detail) in &between {
        assert!(
            detail.contains("This points to less per request, but may be chance"),
            "{detail}"
        );
    }
    assert!(seen.iter().all(|(v, side, _)| *side < 0 || v == "unclear"));
    assert_eq!(seen.last().unwrap().0, "saves_per_request");
}

#[test]
fn conversations_without_a_partner_are_left_out_of_the_numbers_and_named() {
    let with_and_without: Vec<UsageRecord> = (0..24)
        .map(|i| {
            let cost = 100_000 + 2_000 * (i / 2 % 7) - if i % 2 == 0 { 30_000 } else { 0 };
            conversation(&format!("a{i:02}"), i % 2 == 0, "A", cost, 20, 2)
        })
        .collect();
    let before = argus(&with_and_without, 0.2);
    let mut records = with_and_without;
    records.extend((0..200).map(|i| conversation(&format!("b{i}"), true, "B", 900_000 + i, 20, 2)));
    let p = argus(&records, 0.2);
    assert_eq!((p.treated.families, p.control.families), (12, 12));
    assert_eq!(
        p.left_out,
        LeftOut {
            no_partner: 200,
            ..LeftOut::default()
        }
    );
    assert_eq!((&p.treated, &p.effects), (&before.treated, &before.effects));
    assert!(
        p.detail.starts_with("12 conversations with Argus against 12 held out"),
        "{}",
        p.detail
    );
    assert!(
        p.detail
            .contains("Left out: 200 on a model without a conversation in the other group."),
        "{}",
        p.detail
    );
}

#[test]
fn the_number_needed_is_the_one_for_the_cost_per_message() {
    // Each request costs about the same; the requests per message differ a lot.
    let wild = |k: usize, _| 10 + [0, 90, 5, 300, 20, 700, 60, 3][k * 5 % 8];
    let p = argus(&sized(40, 1.0, wild), 0.5);
    let (message, request) = (p.needed.unwrap(), p.needed_per_request.unwrap());
    assert!(message > 10 * request, "{message} {request}");
    assert!(
        p.detail.contains(&format!(
            "About {} more are needed to see a 10% change in the cost per message",
            crate::report::grouped(message as i64 - 80)
        )),
        "{}",
        p.detail
    );
}

/// Long conversations that are there already are not asked for again, and short ones
/// are not taken for them.
#[test]
fn long_conversations_are_asked_for_only_while_there_are_too_few() {
    let wild = |k: usize, _| 10 + [0, 90, 5, 300, 20, 700, 60, 3][k * 5 % 8];
    let p = argus(&sized(40, 1.0, wild), 0.5);
    assert!(p.needed_per_request.unwrap() <= 80, "{p:#?}");
    assert!(
        p.detail
            .contains(" more are needed to see a 10% change in the cost per message."),
        "{}",
        p.detail
    );
    // 10 of 120 are long: the others do not help the cost per request.
    let few_long = |k: usize, with| if k.is_multiple_of(12) { wild(k, with) } else { 3 };
    let p = argus(&sized(60, 1.0, few_long), 0.5);
    let long = 120 - p.left_out.short as u64;
    let needed = p.needed_per_request.unwrap();
    assert!(long == 10 && needed > long && needed < 120, "{long} {needed}");
    assert!(
        p.detail.contains(&format!(
            "in the cost per message, and about {} more with at least 10 requests for the cost per request.",
            needed - long
        )),
        "{}",
        p.detail
    );
}

#[test]
fn the_words_say_what_a_held_out_conversation_still_gets() {
    let p = argus(&[], 0.0);
    assert_eq!(p.verdict, "off");
    assert!(
        p.detail.contains("without Argus's shortened outputs, packs and notes")
            && p.detail
                .contains("The templates for your requests are used in both groups"),
        "{}",
        p.detail
    );
    assert!(!p.detail.contains("as Codex sent them"), "{}", p.detail);
    let p = argus(&sized(20, 0.5, |_, _| 20), 0.5);
    assert_eq!(p.verdict, "saves");
    assert!(p.detail.contains("templates for your requests"), "{}", p.detail);
}

#[test]
fn notes_that_cannot_be_sent_are_said_not_to_be() {
    const BLOCKED: &str = "Not sent: \"Add graph context\" is off.";
    for mode in ["trial", "on"] {
        let p = batch_reads(&[], mode, Some(Block::Context));
        assert_eq!((p.verdict.as_str(), p.headline.as_str()), ("blocked", BLOCKED));
        assert!(
            p.detail.starts_with("The line goes out only when that setting is on."),
            "{}",
            p.detail
        );
        let m = working_map(&map_trial(3, 0), mode, true, 0);
        assert_eq!((m.verdict.as_str(), m.headline.as_str()), ("blocked", BLOCKED));
        assert_eq!(m.compactions, 6, "what was counted stays");
    }
    // Nothing was to be sent: nothing is blocked.
    assert_eq!(batch_reads(&[], "off", Some(Block::Context)).verdict, "off");
    for mode in ["off", "shadow"] {
        assert_eq!(working_map(&[], mode, true, 0).verdict, "off");
    }
    // What a test showed before the switch was turned off stays, and it is said that it ended.
    let m = working_map(&map_trial(20, 2_000), "trial", true, 0);
    assert_eq!(m.verdict, "saves");
    assert!(
        m.detail.contains("Nothing is sent now: \"Add graph context\" is off."),
        "{}",
        m.detail
    );
}

#[test]
fn the_line_without_the_prompt_enhancer_is_said_not_to_be_sent_and_the_map_goes_on() {
    const BLOCKED: &str = "Not sent: \"Rewrite each request you type\" is off.";
    // The lines need the enhancer; the map does not.
    let all_off = |context_off: bool, enhancer_off: bool| {
        let maps = map_trial(3, 0);
        let refs: Vec<&UsageRecord> = maps.iter().collect();
        all(
            &refs,
            &[],
            30,
            0.0,
            "trial",
            "trial",
            "trial",
            context_off,
            enhancer_off,
            0,
        )
    };
    let p = all_off(false, true);
    for line in [&p.batch_reads, &p.focus_line] {
        assert_eq!((line.verdict.as_str(), line.headline.as_str()), ("blocked", BLOCKED));
        assert!(
            line.detail
                .starts_with("The line goes out only when that setting is on."),
            "{}",
            line.detail
        );
    }
    assert_ne!(p.working_map.verdict, "blocked", "{}", p.working_map.headline);
    assert!(
        !p.working_map.detail.contains("Rewrite each request"),
        "{}",
        p.working_map.detail
    );
    // Graph context off as well: that is named first, as it keeps the map back too.
    let p = all_off(true, true);
    let context = "Not sent: \"Add graph context\" is off.";
    assert_eq!(p.batch_reads.headline, context);
    assert_eq!(p.focus_line.headline, context);
    assert_eq!(p.working_map.headline, context);
    // Both on: the tests run.
    let p = all_off(false, false);
    assert_eq!(
        (p.batch_reads.verdict.as_str(), p.focus_line.verdict.as_str()),
        ("not_enough", "not_enough")
    );
    // Nothing was to be sent: nothing is blocked.
    assert_eq!(batch_reads(&[], "off", Block::of_line(false, true)).verdict, "off");
    // What the test showed before the switch went off stays, and it is said that it ended.
    let records: Vec<UsageRecord> = (0..40)
        .map(|i| {
            let with = i % 2 == 0;
            let wobble = 1_000 * (i as i64 / 2 % 9);
            let (cost, seen) = if with { (80_000, 30_000) } else { (100_000, 20_000) };
            record(
                &format!("c{i:02}"),
                PROXY_ARM,
                "m",
                cost + wobble,
                json!({"requests": 20, "randomized": false, "family": format!("f{i:02}"), "typed_messages": 2, "batch_arm": with, "output_tokens_seen": seen}),
            )
        })
        .collect();
    let p = batch_reads(&records, "trial", Block::of_line(false, true));
    assert_eq!(p.verdict, "saves", "{p:#?}");
    assert!(
        p.detail
            .contains("Nothing is sent now: \"Rewrite each request you type\" is off."),
        "{}",
        p.detail
    );
}

#[test]
fn a_window_counts_when_it_is_closed_or_its_conversation_has_been_quiet_for_a_day() {
    const NOW: i64 = 10_000_000;
    let open = |arm: bool, tokens: i64| {
        let mut w = window(json!(arm), 400, (1, tokens, 1), (0, 0));
        w["closed"] = json!(false);
        w["requests"] = json!(12);
        w
    };
    let of = |id: &str, mode: &str, quiet: i64, windows: Value| UsageRecord {
        finished_at: NOW - quiet,
        ..record(id, mode, "m", 1, json!({ "windows": windows }))
    };
    let records = [
        of(
            "done",
            PROXY_ARM,
            86_400,
            json!([open(true, 1_000), open(false, 3_000)]),
        ),
        of(
            "goes-on",
            PROXY_ARM,
            86_399,
            json!([
                window(json!(true), 400, (1, 1_000, 1), (0, 0)),
                open(true, 99_999),
                open(false, 99_999),
                open(false, 99_999)
            ]),
        ),
        of("held", HOLDOUT_ARM, 60, json!([open(false, 99_999)])),
    ];
    let p = working_map(&records, "trial", false, NOW);
    assert_eq!(p.compactions, 3);
    let t = p.trial.unwrap();
    assert_eq!((t.with.windows, t.without.windows), (2, 1));
    assert_eq!(
        (t.with.find_tokens, t.without.find_tokens),
        (Some(1_000.0), Some(3_000.0))
    );
    assert!(
        p.detail
            .contains("4 more do not count yet, because their conversations go on (1 with the map, 2 without it)."),
        "{}",
        p.detail
    );
    let p = working_map(&records, "trial", false, NOW + 86_400);
    assert_eq!(p.compactions, 7);
    assert!(!p.detail.contains("do not count yet"), "{}", p.detail);
}

#[test]
fn the_templates_are_counted_in_what_argus_added_in_both_groups() {
    let with = UsageRecord {
        pack_tokens: 300,
        added_tokens_sent: 5_000,
        ..record(
            "a",
            PROXY_ARM,
            "m",
            20_000,
            json!({"note_tokens": 50, "prompt_tokens": 650}),
        )
    };
    let held = UsageRecord {
        added_tokens_sent: 2_200,
        ..record("b", HOLDOUT_ARM, "m", 10_000, json!({"prompt_tokens": 200}))
    };
    let c = calculated([&with, &held]);
    assert!(c.prompts_counted);
    assert_eq!((c.added_once, c.added_later), (1_000, 4_000));
    // The later sends are not counted apart: they are shared out like the first ones.
    assert_eq!((c.prompts_once, c.prompts_later), (650, 2_600));
    assert_eq!(c.net, -1_400.0);
    assert!((c.share.unwrap() + 1_400.0 / 18_600.0).abs() < 1e-12);
    // Held out, the templates cost 200 + 0.1 * 2,000: that is Argus's doing as well.
    assert!((c.share_of_all.unwrap() + 1_800.0 / 28_200.0).abs() < 1e-12, "{c:?}");
    // Templates that made the messages shorter added less than nothing.
    let shorter = UsageRecord {
        added_tokens_sent: -900,
        ..record("c", PROXY_ARM, "m", 20_000, json!({"prompt_tokens": -100}))
    };
    let c = calculated([&shorter]);
    assert_eq!(
        (c.added_once, c.added_later, c.prompts_once, c.prompts_later),
        (-100, 0, -100, 0)
    );
    assert_eq!(c.net, 100.0);
    // An older version counted none: the words must be able to say so.
    let older = record("d", PROXY_ARM, "m", 20_000, json!({"note_tokens": 5}));
    let c = calculated([&older]);
    assert!(!c.prompts_counted && c.prompts_once == 0);
    assert!(!calculated(&[]).prompts_counted);
}

/// A record of the new version must not hide that all the others lack the templates.
#[test]
fn one_new_conversation_does_not_hide_that_the_others_do_not_count_the_templates() {
    let stats = json!({"by_rule": {"r": {"tokens_before": 3_000, "tokens_after": 1_000}}}).to_string();
    let of = |id: &str, mode: &str, monitor: Value| UsageRecord {
        rule_stats: stats.clone(),
        ..record(id, mode, "m", 20_000, monitor)
    };
    let old = |i: usize| of(&format!("old{i}"), PROXY_ARM, json!({"requests": 12}));
    let new = |id: &str, mode: &str| {
        of(
            id,
            mode,
            json!({"requests": 12, "family": id, "version": "0.2.0", "prompt_tokens": 500}),
        )
    };
    let mut records: Vec<UsageRecord> = (0..27).map(old).collect();
    let c = calculated(&records);
    assert_eq!((c.conversations, c.prompts_missing, c.prompts_counted), (27, 27, false));
    assert_eq!(
        c.prompts_note,
        "27 of 27 conversations do not count all templates for your requests yet, so the real saving is smaller."
    );
    records.push(new("new", PROXY_ARM));
    let c = calculated(&records);
    assert_eq!((c.conversations, c.prompts_missing, c.prompts_counted), (28, 27, true));
    assert_eq!(
        c.prompts_note,
        "27 of 28 conversations do not count all templates for your requests yet, so the real saving is smaller."
    );
    // A copy or a sub-agent is no conversation of its own, and a background session is none.
    let mut sub = new("sub", PROXY_ARM);
    sub.monitor = json!({"requests": 2, "family": "new", "version": "0.2.0", "prompt_tokens": 0}).to_string();
    records.push(sub);
    records.push(of(
        "title",
        BACKGROUND_MODE,
        json!({"requests": 1, "background": "title"}),
    ));
    let c = calculated(&records);
    assert_eq!((c.conversations, c.prompts_missing), (28, 27));
    // Held-out ones got the templates too, and the share of all counts them.
    records.push(of("held", HOLDOUT_ARM, json!({"requests": 12})));
    assert_eq!(calculated(&records).prompts_missing, 28);
    // Begun with an older version and gone on since: only the later templates are counted.
    let resumed = of(
        "resumed",
        PROXY_ARM,
        json!({"requests": 30, "family": "resumed", "version": null, "prompt_tokens": 40}),
    );
    let c = calculated([&resumed, &records[27]]);
    assert_eq!(
        c.prompts_note,
        "1 of 2 conversations does not count all templates for your requests yet, so the real saving is smaller."
    );
    // All of them count: nothing to say.
    let c = calculated([&new("a", PROXY_ARM), &new("b", HOLDOUT_ARM)]);
    assert_eq!(
        (c.conversations, c.prompts_missing, c.prompts_note.as_str()),
        (2, 0, "")
    );
    assert_eq!(calculated(&[]).prompts_note, "");
    // Argus added more than it spared, or nothing moved at all: there is no saving to be smaller.
    let added = UsageRecord {
        rule_stats: String::new(),
        pack_tokens: 900,
        ..old(0)
    };
    let idle = UsageRecord {
        pack_tokens: 0,
        ..added.clone()
    };
    for r in [added, idle] {
        assert_eq!(
            calculated([&r]).prompts_note,
            "1 of 1 conversation does not count all templates for your requests yet, so Argus added more than these numbers say."
        );
    }
}

/// The keys of a JSON object, in no order.
fn keys(v: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

#[test]
fn the_json_has_the_shape_the_page_and_the_app_read() {
    let mut records = simulated(2, 20, 12, -0.2);
    for r in &mut records {
        let mut m: Value = serde_json::from_str(&r.monitor).unwrap();
        m["output_tokens_seen"] = json!(4_000);
        r.monitor = m.to_string();
        (r.output_tokens, r.reasoning_tokens) = (900, 300);
    }
    records.extend(map_trial(12, 2_000));
    let refs: Vec<&UsageRecord> = records.iter().collect();
    // The mode of each test is its own: three that differ, so that none stands in for another.
    let made = all(&refs, &refs[..2], 30, 0.2, "off", "on", "trial", false, false, 0);
    let v = serde_json::to_value(made).unwrap();
    assert_eq!(v["batch_reads"]["headline"], "Off: the test is not running.");
    assert_eq!(
        v["focus_line"]["headline"],
        "Not measured: every new conversation gets the line."
    );
    assert_eq!(v["working_map"]["verdict"], "saves");
    assert_eq!(
        keys(&v),
        [
            "argus",
            "batch_reads",
            "calculated",
            "calculated_today",
            "focus_line",
            "thinking",
            "weights",
            "window_days",
            "working_map"
        ]
    );
    assert_eq!(v["weights"], json!({"cached": 0.1, "uncached": 1.0, "output": 8.0}));
    assert_eq!(v["window_days"], 30);
    let t = &v["thinking"];
    assert_eq!(
        keys(t),
        [
            "output_tokens",
            "per_message",
            "share_of_cost",
            "share_of_output",
            "text",
            "tokens",
            "window_days"
        ]
    );
    assert_eq!((&t["window_days"], &t["tokens"]), (&json!(30), &json!(32 * 300)));
    assert!(t["per_message"].is_f64() && t["share_of_cost"].as_f64() < t["share_of_output"].as_f64());
    for which in ["argus", "batch_reads", "focus_line"] {
        let p = &v[which];
        assert_eq!(
            keys(p),
            [
                "control",
                "detail",
                "detect_percent",
                "effects",
                "effects_other_weights",
                "headline",
                "left_out",
                "needed",
                "needed_per_request",
                "treated",
                "verdict"
            ]
        );
        assert_eq!(
            keys(&p["left_out"]),
            [
                "mixed",
                "no_count",
                "no_partner",
                "no_partner_at_share",
                "not_random",
                "old",
                "short"
            ]
        );
        assert_eq!(p["detect_percent"], 10);
        for arm in ["treated", "control"] {
            assert_eq!(keys(&p[arm]), ["families", "messages", "requests", "typical"]);
        }
    }
    assert_eq!(v["batch_reads"]["needed"], Value::Null);
    let p = &v["argus"];
    assert!(p["needed"].is_u64() && p["needed_per_request"].is_u64());
    let mut metrics = FAMILY_METRICS;
    metrics.sort_unstable();
    assert_eq!(keys(&p["treated"]["typical"]), metrics);
    let names = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap();
        list.iter().map(|e| e["metric"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names(&p["effects"]), FAMILY_METRICS);
    assert_eq!(
        names(&p["effects_other_weights"]),
        ["cost_per_message", "cost_per_request"]
    );
    assert_eq!(keys(&p["effects"][0]), ["high", "low", "metric", "percent"]);
    let m = &v["working_map"];
    assert_eq!(
        keys(m),
        [
            "compactions",
            "detail",
            "headline",
            "map_tokens",
            "named_share",
            "per_compaction",
            "trial",
            "verdict"
        ]
    );
    assert_eq!(
        keys(&m["per_compaction"]),
        ["again_calls", "again_tokens", "search_calls", "search_tokens"]
    );
    assert_eq!(keys(&m["trial"]), ["effects", "with", "without"]);
    assert_eq!(keys(&m["trial"]["with"]), ["find_calls", "find_tokens", "windows"]);
    assert_eq!(keys(&m["trial"]["effects"][0]), ["difference", "high", "low", "metric"]);
    for c in ["calculated", "calculated_today"] {
        assert_eq!(
            keys(&v[c]),
            [
                "added_later",
                "added_once",
                "conversations",
                "cost",
                "net",
                "prompts_counted",
                "prompts_later",
                "prompts_missing",
                "prompts_note",
                "prompts_once",
                "removed_later",
                "removed_once",
                "share",
                "share_of_all",
                "window_days"
            ]
        );
    }
    assert_eq!(
        (&v["calculated"]["window_days"], &v["calculated_today"]["window_days"]),
        (&json!(30), &json!(1))
    );
}

/// The status files the app is tested with have the keys of this version, and say what
/// it says for their numbers: otherwise the app is tested on words no daemon sends.
#[test]
fn the_fixtures_of_the_app_say_what_the_daemon_says() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/fixtures/status");
    let ours = serde_json::to_value(all(&[], &[], 30, 0.0, "off", "off", "off", false, false, 0)).unwrap();
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let status: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let (proof, settings) = (&status["proof"], &status["settings"]);
        if proof.is_null() {
            continue;
        }
        seen += 1;
        assert_eq!(keys(proof), keys(&ours), "{name}");
        for part in [
            "argus",
            "batch_reads",
            "focus_line",
            "working_map",
            "thinking",
            "calculated",
            "calculated_today",
        ] {
            assert_eq!(keys(&proof[part]), keys(&ours[part]), "{name} {part}");
        }
        let blocked = settings["inject_context"] == false;
        // A daemon without the key always rewrote.
        let line_blocked = Block::of_line(blocked, settings["enhance_prompts"] == false);
        // Nor does an older one have every test.
        let mode = |key: &str| settings[key].as_str().unwrap_or("off");
        let running = if settings["holdout_share"].as_f64() > Some(0.0) {
            State::Running
        } else {
            State::Stopped
        };
        let (batch, focus) = (mode("batch_reads"), mode("focus_line"));
        for (part, state, words) in [
            ("argus", running, argus_words()),
            ("batch_reads", State::of(batch, line_blocked), batch_words(batch)),
            ("focus_line", State::of(focus, line_blocked), focus_words(focus)),
        ] {
            let given = &proof[part];
            assert_eq!(keys(&given["left_out"]), keys(&ours[part]["left_out"]), "{name} {part}");
            let p: Proof = serde_json::from_value(given.clone()).unwrap();
            let request = p.effects.iter().find(|e| e.metric == COST_PER_REQUEST);
            let seen = Seen {
                all: (p.treated.families, p.control.families),
                sure_request: request.map_or(0, |e| side(e.low, e.high)),
                uneven: None,
                shares: words.by_share && p.left_out.no_partner_at_share > 0,
            };
            let (verdict, headline, detail) = judge(&p, &seen, state, &words);
            assert_eq!(
                (p.verdict.as_str(), p.headline, p.detail),
                (verdict, headline, detail),
                "{name}"
            );
        }
        let t: Thinking = serde_json::from_value(proof["thinking"].clone()).unwrap();
        // What the input makes up of the cost is in the words only.
        let read = t.text.split_once("What it read is about ").and_then(|(_, rest)| {
            let percent: f64 = rest.split_once('%')?.0.parse().ok()?;
            Some(percent / 100.0)
        });
        let compared: Proof = serde_json::from_value(proof["argus"].clone()).unwrap();
        assert_eq!(t.text, thinking_words(&t, read, &compared), "{name}");
        let m: MapProof = serde_json::from_value(proof["working_map"].clone()).unwrap();
        // The windows that do not count yet are in the words only.
        let open: &[Option<bool>] = if m.detail.contains("3 more do not count yet") {
            &[Some(true), Some(false), Some(false)]
        } else {
            &[]
        };
        let map = mode("working_map");
        let added = m.map_tokens.unwrap_or_default();
        let (verdict, headline, detail) =
            judge_map(&m, added, open, map, State::of(map, blocked.then_some(Block::Context)));
        assert_eq!(
            (m.verdict.as_str(), m.headline, m.detail),
            (verdict, headline, detail),
            "{name}"
        );
        for part in ["calculated", "calculated_today"] {
            let c: Calculated = serde_json::from_value(proof[part].clone()).unwrap();
            assert_eq!(c.prompts_note, prompts_note(&c), "{name} {part}");
            let net =
                (c.removed_once - c.added_once) as f64 + WEIGHTS.cached * (c.removed_later - c.added_later) as f64;
            assert!((net - c.net).abs() < 1.0, "{name} {part}: {net}");
            let share = (c.cost > 0.0).then(|| net / (c.cost + net));
            assert!(
                share.unwrap_or_default() - c.share.unwrap_or_default() < 1e-4,
                "{name} {part}: {share:?}"
            );
        }
    }
    assert!(seen >= 6, "{seen} fixtures with a proof in {}", dir.display());
}
