//! What the Flame graph page says, as plain functions: amounts of a profile, the card at the mouse, the way
//! back, the functions with the most time, and why Codex gets a text of it or not.

use gpui::SharedString;

use super::flame::{Found, NARROWEST, Tree};
use super::style;
use crate::api::profiles::{Hot, ProfileHead, Symbol};
use crate::ui::widgets::{self, counted, n};

/// What the weights of a profile count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Weights {
    unit: String,
    measure: String,
    pub total: f64,
}

impl From<&ProfileHead> for Weights {
    fn from(head: &ProfileHead) -> Self {
        Self {
            unit: head.unit.clone(),
            measure: head.measure.clone(),
            total: head.total,
        }
    }
}

impl Weights {
    /// A part of the whole: `0.4%`.
    pub fn share(&self, weight: f64) -> String {
        percent(if self.total > 0. { weight / self.total } else { 0. })
    }

    /// An amount in the unit of the profile: `412 samples`, `3.4 s`, `1.2 MB`.
    pub fn amount(&self, weight: f64) -> String {
        match self.unit.as_str() {
            "nanoseconds" if weight < 1e6 => format!("{} µs", widgets::to_fixed(weight / 1e3, 0)),
            "nanoseconds" => style::duration((weight / 1e6) as i64),
            "bytes" => widgets::size(weight),
            "count" if !self.measure.is_empty() => format!("{} {}", n(weight.round() as i64), self.measure),
            "count" => n(weight.round() as i64),
            _ => counted(weight.round() as i64, "sample"),
        }
    }
}

/// `42%`, `3.4%`, and `under 0.1%` instead of a zero that is none.
pub fn percent(share: f64) -> String {
    let percent = share * 100.;
    if percent >= 9.95 {
        format!("{}%", widgets::to_fixed(percent, 0))
    } else if percent >= 0.05 {
        format!("{}%", widgets::to_fixed(percent, 1))
    } else if percent > 0. {
        "under 0.1%".into()
    } else {
        "0%".into()
    }
}

/// On the root of the graph.
pub fn all_words(weights: &Weights) -> String {
    format!("All · {}", weights.amount(weights.total))
}

/// A call at the mouse: its whole name, where it is, its own share and that with everything it calls.
pub fn call_lines(tree: &Tree, call: u32, weights: &Weights) -> Vec<SharedString> {
    if call == 0 {
        return vec!["The whole profile".into(), weights.amount(weights.total).into()];
    }
    let (function, call) = (tree.function(call), tree.call(call));
    let mut place = function.whose.words().to_string();
    if !function.path.is_empty() {
        place = format!("{place} · {}", super::tables_text::spot(&function.path, function.line));
    }
    vec![
        function.name.clone(),
        place.into(),
        format!("Own time {} · {}", weights.share(call.own), weights.amount(call.own)).into(),
        format!(
            "With what it calls {} · {}",
            weights.share(call.total),
            weights.amount(call.total)
        )
        .into(),
    ]
}

/// Calls without a box of their own, at the mouse.
pub fn small_lines(calls: u32, total: f64, weights: &Weights) -> Vec<SharedString> {
    vec![
        format!("{}, each too narrow to draw", counted(i64::from(calls), "call")).into(),
        format!("Together {} · {}", weights.share(total), weights.amount(total)).into(),
        "Click to make room for them".into(),
    ]
}

/// Under the graph, when something has no box.
pub fn small_words(calls: u32) -> Option<String> {
    let they = if calls == 1 { "is" } else { "are" };
    (calls > 0).then(|| {
        format!(
            "{} narrower than {NARROWEST} pixels {they} put together. Click a call to see what is under it.",
            counted(i64::from(calls), "call")
        )
    })
}

/// What a search found.
pub fn found_words(found: &Found) -> String {
    match found.functions {
        0 => "No function has this text in its name.".into(),
        some => format!(
            "{}. {} of the time ran in or under {}.",
            counted(some as i64, "function"),
            percent(found.share),
            if some == 1 { "it" } else { "them" }
        ),
    }
}

/// A step of the way from the root to what is zoomed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Call(u32),
    /// Calls between that are not shown.
    Between(usize),
}

/// Calls of a long way that are shown at its end.
const LAST_STEPS: usize = 4;

/// The way back, short enough for one line: the root, and the last calls.
pub fn steps(way: &[u32]) -> Vec<Step> {
    let call = |ix: &u32| Step::Call(*ix);
    if way.len() <= LAST_STEPS + 2 {
        return way.iter().map(call).collect();
    }
    let last = way.len() - LAST_STEPS;
    let mut steps = vec![Step::Call(way[0]), Step::Between(last - 1)];
    steps.extend(way[last..].iter().map(call));
    steps
}

/// Whether the text of a function is still what was recorded.
pub fn change_words(change: &str, compared: bool) -> &'static str {
    match change {
        _ if !compared => "Not compared",
        "same" => "Unchanged",
        "maybe" => "Maybe changed",
        "changed" => "Changed",
        "gone" => "Gone",
        _ => "Not known",
    }
}

/// A function in the list: its whole name, its hottest line and what calls it.
pub fn symbol_tip(symbol: &Symbol, weights: &Weights) -> String {
    let mut lines = vec![
        if symbol.qualified_name.is_empty() {
            symbol.name.clone()
        } else {
            symbol.qualified_name.clone()
        },
        format!(
            "{} in its own lines, {} with the libraries it calls, {} with everything it calls",
            weights.share(symbol.own),
            weights.share(symbol.here),
            weights.share(symbol.total)
        ),
    ];
    let hottest = symbol.lines.iter().max_by(|a, b| a.weight.total_cmp(&b.weight));
    if let Some(line) = hottest {
        let text = line.text.trim();
        let text = if text.is_empty() {
            String::new()
        } else {
            format!(": {text}")
        };
        lines.push(format!(
            "Hottest line {}, {}{text}",
            line.line,
            weights.share(line.weight)
        ));
    }
    let callers: Vec<&str> = symbol.callers.iter().take(3).map(|c| c.name.as_str()).collect();
    if !callers.is_empty() {
        lines.push(format!("Reached from {}", callers.join(", ")));
    }
    lines.push("Click to mark it in the graph".into());
    lines.join("\n")
}

/// `path:from-to` of a function.
pub fn symbol_place(symbol: &Symbol) -> String {
    match (symbol.start_line, symbol.end_line) {
        (..=0, _) => symbol.path.clone(),
        (from, to) if to > from => format!("{}:{from}-{to}", symbol.path),
        (from, _) => format!("{}:{from}", symbol.path),
    }
}

/// Over the text of a profile: whether Codex gets it.
pub fn hot_words(hot: &Hot) -> String {
    if let Some(reason) = &hot.reason {
        return format!("Codex gets nothing of this profile. {reason}");
    }
    let tokens = counted(hot.tokens, "token");
    if let Some(newer) = &hot.told_instead {
        return format!(
            "{tokens}. Codex does not get it: a message about speed gets the newest profile that holds, \"{newer}\"."
        );
    }
    let mode = match hot.profile_notes.as_str() {
        "shadow" => Some("only measured"),
        "off" => Some("off"),
        _ => None,
    };
    if let Some(mode) = mode {
        return format!("{tokens}. Codex does not get it: on the Savings page, \"Where the time goes\" is {mode}.");
    }
    if !hot.packs {
        return format!("{tokens}. Codex does not get it: \"Add graph context\" is off.");
    }
    let trial = if hot.profile_notes == "trial" {
        " in the sessions of the test"
    } else {
        ""
    };
    format!("{tokens}. Codex gets it with a message about speed{trial}.")
}

/// How to record a profile: the language, the command, and what comes out of it. The commands are those of
/// docs/PROXY.md.
pub const RECIPES: [(&str, &str, &str); 4] = [
    (
        "Node",
        "node --cpu-prof app.js",
        "A .cpuprofile file, when the program ends.",
    ),
    (
        "Go",
        "go test -cpuprofile cpu.out -bench .",
        "cpu.out, or a file of net/http/pprof.",
    ),
    (
        "Rust, C, C++",
        "samply record --save-only --unstable-presymbolicate -o run.json.gz target/release/app",
        "run.json.gz. Build the program with debug = true, so that it has names and lines.",
    ),
    (
        "Python",
        "py-spy record --format speedscope -o run.speedscope.json -- python app.py",
        "run.speedscope.json.",
    ),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;
    use crate::api::profiles::Calls;

    fn weights(unit: &str, total: f64) -> Weights {
        Weights {
            unit: unit.into(),
            measure: String::new(),
            total,
        }
    }

    #[test]
    fn a_share_is_never_a_zero_that_is_none() {
        let words: Vec<String> = [0.5, 0.0995, 0.0994, 0.0004, 0.].map(percent).into();
        assert_eq!(words, ["50%", "10%", "9.9%", "under 0.1%", "0%"]);
    }

    #[test]
    fn an_amount_is_in_the_unit_of_its_profile() {
        assert_eq!(weights("samples", 10.).amount(1.), "1 sample");
        assert_eq!(weights("nanoseconds", 1e9).amount(3.4e9), "3.4 s");
        assert_eq!(weights("nanoseconds", 1e9).amount(250_000.), "250 µs");
        let calls = Weights {
            measure: "allocations".into(),
            ..weights("count", 10.)
        };
        assert_eq!(calls.amount(1_200.), "1,200 allocations");
        assert_eq!(weights("samples", 0.).share(5.), "0%");
    }

    #[test]
    fn a_call_says_its_name_place_and_both_shares() {
        let calls: Calls = from_value(&json!({
            "functions": [{"name": "(all)"}, {"name": "total", "place": "own", "path": "shop/prices.py", "line": 6},
                          {"name": "open", "place": "library"}],
            "calls": [[0, 0, 0.0], [1, 0, 30.0], [2, 1, 70.0]]}));
        let tree = Tree::new(&calls).unwrap();
        let weights = weights("samples", 100.);
        assert_eq!(
            call_lines(&tree, 1, &weights),
            [
                "total",
                "Code of this project · shop/prices.py:6",
                "Own time 30% · 30 samples",
                "With what it calls 100% · 100 samples"
            ]
        );
        assert_eq!(call_lines(&tree, 2, &weights)[1], "Library or system");
        assert_eq!(call_lines(&tree, 0, &weights), ["The whole profile", "100 samples"]);
        assert_eq!(all_words(&weights), "All · 100 samples");
        assert_eq!(small_lines(3, 2., &weights)[0], "3 calls, each too narrow to draw");
    }

    #[test]
    fn what_has_no_box_is_said() {
        assert_eq!(small_words(0), None);
        assert_eq!(
            small_words(1_200).unwrap(),
            "1,200 calls narrower than 2 pixels are put together. Click a call to see what is under it."
        );
        let found = |functions, share| Found {
            is: Vec::new(),
            functions,
            share,
        };
        assert_eq!(
            found_words(&found(1, 0.25)),
            "1 function. 25% of the time ran in or under it."
        );
        assert_eq!(found_words(&found(0, 0.)), "No function has this text in its name.");
    }

    #[test]
    fn a_long_way_keeps_its_start_and_its_end() {
        let way: Vec<u32> = (0..6).collect();
        assert_eq!(steps(&way).len(), 6);
        let way: Vec<u32> = (0..20).collect();
        assert_eq!(
            steps(&way),
            [
                Step::Call(0),
                Step::Between(15),
                Step::Call(16),
                Step::Call(17),
                Step::Call(18),
                Step::Call(19)
            ]
        );
    }

    #[test]
    fn a_function_says_where_it_is_and_whether_it_changed() {
        let symbol: Symbol = from_value(&json!({
            "name": "total", "qualified_name": "prices.total", "path": "shop/prices.py", "start_line": 6, "end_line": 10,
            "own": 20.0, "here": 60.0, "total": 80.0, "callers": [{"name": "checkout", "weight": 60.0}],
            "lines": [{"line": 8, "weight": 5.0, "text": "a"}, {"line": 9, "weight": 55.0, "text": "  for item in items:"}]}));
        assert_eq!(symbol_place(&symbol), "shop/prices.py:6-10");
        assert_eq!(
            symbol_tip(&symbol, &weights("samples", 100.)),
            "prices.total\n20% in its own lines, 60% with the libraries it calls, 80% with everything it calls\n\
             Hottest line 9, 55%: for item in items:\nReached from checkout\nClick to mark it in the graph"
        );
        assert_eq!(change_words("same", true), "Unchanged");
        assert_eq!(change_words("same", false), "Not compared");
        assert_eq!(change_words("a new word", true), "Not known");
    }

    #[test]
    fn whether_codex_gets_the_text_is_said_with_its_reason() {
        let hot = |mode: &str, packs, reason: Option<&str>| Hot {
            tokens: 180,
            reason: reason.map(str::to_string),
            profile_notes: mode.into(),
            packs,
            ..Hot::default()
        };
        assert_eq!(
            hot_words(&hot("shadow", true, None)),
            "180 tokens. Codex does not get it: on the Savings page, \"Where the time goes\" is only measured."
        );
        assert_eq!(
            hot_words(&hot("on", true, None)),
            "180 tokens. Codex gets it with a message about speed."
        );
        assert_eq!(
            hot_words(&hot("on", false, None)),
            "180 tokens. Codex does not get it: \"Add graph context\" is off."
        );
        assert_eq!(
            hot_words(&hot("on", true, Some("The code has changed."))),
            "Codex gets nothing of this profile. The code has changed."
        );
        let older = Hot {
            told_instead: Some("after the cache".into()),
            ..hot("on", true, None)
        };
        assert_eq!(
            hot_words(&older),
            "180 tokens. Codex does not get it: a message about speed gets the newest profile that holds, \"after the cache\"."
        );
    }
}
