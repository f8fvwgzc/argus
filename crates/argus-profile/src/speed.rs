//! Is a typed request about speed, memory or the cost of running?
//!
//! A rule of its own, beside the kind of task a template is chosen by: that kind
//! finds less than half of such requests. The words are English; a request in
//! another language is found only when it uses one of them. They were chosen on 30
//! requests about speed and 43 others.

/// One of these words is enough. A `*` at the end stands for any ending.
const ENOUGH: &[&str] = &[
    "slow",
    "slower",
    "slowness",
    "slowly",
    "faster",
    "quicker",
    "sluggish",
    "speed up",
    "speedup",
    "speed it up",
    "perf",
    "latency",
    "throughput",
    "bottleneck*",
    "profiling",
    "profiler*",
    "flame graph*",
    "flamegraph*",
    "hot path*",
    "hotspot*",
    "hot spot*",
    "memory leak*",
    "leaks memory",
    "memory usage",
    "uses too much memory",
    "too much memory",
    "out of memory",
    "oom",
    "cpu profile*",
    "heap profile*",
    "takes too long",
    "take too long",
    "taking too long",
    "takes forever",
    "take so long",
    "running cost",
    "cost of running",
    "compute cost",
];

/// Words that say it only together with one of the others.
const TOGETHER: &[(&str, &[&str])] = &[
    (
        "optimi*",
        &[
            "speed",
            "time",
            "loop",
            "query",
            "memory",
            "function",
            "algorithm",
            "runtime",
            "startup",
            "build time",
            "load",
        ],
    ),
    (
        "performance",
        &[
            "improv*",
            "increase",
            "better",
            "best",
            "bad",
            "poor",
            "worse",
            "terrible",
            "degrad*",
            "regress*",
            "optimi*",
            "tun*",
            "boost",
            "hurts",
            "issue*",
            "problem*",
            "test*",
            "benchmark*",
            "measure*",
        ],
    ),
    (
        "cpu",
        &[
            "high", "too much", "at 100", "spike*", "burn*", "reduce", "busy", "hungry", "heavy", "time", "hog*",
        ],
    ),
    (
        "allocations",
        &["too many", "reduce", "fewer", "avoid", "heap", "memory"],
    ),
    ("memory", &["reduce", "high", "grows", "growing", "footprint", "peak"]),
    ("time", &["reduce", "cut", "shorten", "seconds", "minutes"]),
    ("hang*", &["seconds", "minutes"]),
    ("seconds", &["takes", "takes about", "down to", "reduce"]),
];

/// Taken out first: here the word means something else.
const ELSEWHERE: &[&str] = &["performance review"];

/// In front of `profile` when it is something to do: "and profile the importer".
/// Otherwise it is mostly the profile of a user, of AWS or of Cargo.
const BEFORE_PROFILE: &[&str] = &[
    "and", "to", "then", "please", "can", "could", "you", "we", "i", "let's", "lets", "should", "must", "first", "now",
    "just", "or",
];
/// And behind it, beside a name of the code.
const BEHIND_PROFILE: &[&str] = &[
    "the", "it", "this", "that", "these", "our", "my", "all", "both", "how", "why",
];

/// True when a text a person typed asks about speed, memory or the cost of running.
pub fn about_speed(text: &str) -> bool {
    let mut text = text.to_lowercase();
    for words in ELSEWHERE {
        if text.contains(words) {
            text = text.replace(words, " ");
        }
    }
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '\'' | '/' | '-')))
        .filter(|w| !w.is_empty())
        .collect();
    let says = |word: &str| has(&text, &words, word);
    ENOUGH.iter().any(|word| says(word))
        || asks_to_profile(&words)
        || TOGETHER
            .iter()
            .any(|(word, others)| says(word) && others.iter().any(|other| says(other)))
}

fn asks_to_profile(words: &[&str]) -> bool {
    let is_name = |word: &str| word.contains('_') || word.contains('/');
    words.iter().enumerate().any(|(i, word)| {
        let before = i.checked_sub(1).map(|i| words[i]);
        let behind = words.get(i + 1);
        *word == "profile"
            && before.is_none_or(|w| BEFORE_PROFILE.contains(&w))
            && behind.is_some_and(|w| BEHIND_PROFILE.contains(w) || is_name(w))
    })
}

fn has(text: &str, words: &[&str], wanted: &str) -> bool {
    match wanted.strip_suffix('*') {
        Some(start) if start.contains(' ') => text.contains(start),
        Some(start) => words.iter().any(|w| w.starts_with(start)),
        None if wanted.contains(' ') => {
            let inside = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            text.match_indices(wanted).any(|(at, found)| {
                !inside(text[..at].chars().next_back()) && !inside(text[at + found.len()..].chars().next())
            })
        }
        None => words.contains(&wanted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sentences the words were chosen on.
    const SPEED: [&str; 30] = [
        "the index command is very slow on our big repo, make it faster",
        "fix the slow query in orders",
        "why does startup take so long?",
        "argus index takes 40 seconds, get it down to 10",
        "reduce memory usage of the resolver",
        "we have a memory leak in the worker",
        "optimize the loop in replace_edges",
        "profile the importer and fix the bottleneck",
        "improve performance of the dashboard page",
        "CPU is at 100% when the watcher runs",
        "the tests are slow, speed up the suite",
        "lower the latency of GET /orders",
        "refactor parse_file so it is faster",
        "the build uses too much memory and gets killed",
        "cut the time of the nightly job",
        "this endpoint hangs for 8 seconds sometimes",
        "make it faster",
        "reduce the running cost of this job",
        "too many allocations in the tokenizer",
        "find the hot path in the parser",
        "fix bug: search becomes slower the longer the app is open",
        "the page loads slowly on mobile",
        "compare the flamegraph before and after",
        "improve throughput of the queue consumer",
        "the lambda goes out of memory on large files",
        "make it quicker",
        "can you profile create_order",
        "look at the cpu profile and tell me what to change",
        "performance is bad when the list is long",
        "the search page feels sluggish",
    ];

    const OTHERS: [&str; 43] = [
        "add a profile page for the user",
        "change the profile picture upload",
        "add a test for create_order",
        "fix the failing login test",
        "optimize the wording of the README",
        "optimize imports in this file",
        "explain how memory recall works in argus-memory",
        "store the fact in project memory",
        "add a timeout of 30 seconds to the request",
        "create a new branch from main",
        "rename Timer to Clock",
        "review my pull request",
        "add the column fastest_route to orders",
        "use the aws profile staging for deploy",
        "what does the cost column mean in the report?",
        "reduce the number of tables in the ER diagram",
        "why are there two date pickers? use the common one",
        "add a speed field to the vehicle form",
        "write the performance review template text",
        "add memory card component to the game",
        "set the cargo profile to release",
        "increase the time between two retries",
        "make the button load the next page",
        "the time zone is wrong in the report",
        "let the user edit their profile",
        "add a profiles table with a foreign key to customers",
        "write a test for ProfileController",
        "show the performance of each fund in the portfolio",
        "store the cpu and ram of each server in the inventory table",
        "show the CPU model in the settings page",
        "a user can have more than one profile, the first one is shown",
        "redirect to profile after the login",
        "profile is null when the user signs out",
        "rename profile to account",
        "upload a photo to the profile",
        "list the allocations of each fund by quarter",
        "the --profile option of the deploy script is ignored",
        "create a profile for the new tenant and store it",
        "use profile.name in the greeting",
        "add a page about the performance of our sales team",
        "the musician has a new performance on friday",
        "return the profile of the signed in user",
        "a quick fix for the typo in the header",
    ];

    #[test]
    fn requests_about_speed_are_found() {
        let missed: Vec<&str> = SPEED.into_iter().filter(|t| !about_speed(t)).collect();
        assert!(missed.is_empty(), "{missed:?}");
    }

    #[test]
    fn other_requests_are_not() {
        let wrong: Vec<&str> = OTHERS.into_iter().filter(|t| about_speed(t)).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Known limits of a list of words, kept here so that a change of the list shows them.
    #[test]
    fn what_the_words_get_wrong() {
        assert!(about_speed("improve the chart with the performance of each fund"));
        assert!(!about_speed("look at the profile of the importer"));
        assert!(!about_speed("mach das schneller"));
        assert!(!about_speed("keep the parsed price list so that each call costs less"));
    }

    #[test]
    fn odd_texts_do_no_harm() {
        for text in ["", "   ", "\u{130}\u{130} profile. \u{1F600}", "*", "İSLOW", "profile"] {
            about_speed(text);
        }
        assert!(about_speed("SLOW"));
        assert!(!about_speed("slowpoke"));
        assert!(!about_speed("hotspotted owl".replace("hotspot", "spot").as_str()));
    }
}
