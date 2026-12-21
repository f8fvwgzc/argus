//! Every client that can reach the internet is made by `argus_providers::outbound`,
//! so that each one trusts the system's certificates and uses its proxy. A
//! client made anywhere else must be one for the local daemon, in a file of
//! [`LOCAL`], with no proxy.
//!
//! This reads the sources, so it is a check, not a proof: a client made in a
//! way it does not know (a `Config` turned into an `Agent` with `.into()`, a
//! macro) is not seen. It knows the ways ureq 3 offers by name.

use std::path::{Path, PathBuf};

/// Ways to set up a ureq client: each must say `.proxy(None)` outside the helper.
const BUILDERS: [&str; 3] = [
    "Agent::config_builder()",
    "Config::builder()",
    "Agent::new_with_config(",
];
/// Ways to get a ureq client or call with ureq's defaults (Mozilla's certificates, a
/// proxy from the environment only): never allowed.
const DEFAULTS: [&str; 15] = [
    "Agent::new_with_defaults(",
    "Agent::from(",
    ".with_default_agent()",
    "ureq::agent(",
    "ureq::get(",
    "ureq::post(",
    "ureq::put(",
    "ureq::patch(",
    "ureq::delete(",
    "ureq::head(",
    "ureq::options(",
    "ureq::connect(",
    "ureq::trace(",
    "ureq::run(",
    "Agent::default(",
];
/// The one place that makes clients for the internet.
const HELPER: &str = "crates/argus-providers/src/outbound.rs";
/// The files that make clients for the local daemon (`127.0.0.1`), each read
/// and found to call nothing else. A new one is added here only after that.
const LOCAL: [&str; 4] = [
    "crates/argus-cli/src/ask.rs",
    "crates/argus-cli/src/control/host.rs",
    "crates/argus-bench/src/ab/daemon.rs",
    "desktop/src/api/client.rs",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The code of a file without its comments and without white space, so that
/// a call split over lines (`ureq::Agent::\n    config_builder()`) is seen.
fn code_of(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
        .collect()
}

/// How many times `code` has any of `what` (compared without white space).
fn count(code: &str, what: &[&str]) -> usize {
    what.iter()
        .map(|w| {
            let w: String = w.chars().filter(|c| !c.is_whitespace()).collect();
            code.matches(w.as_str()).count()
        })
        .sum()
}

/// What is wrong with a file's code, or nothing.
fn verdict(name: &str, code: &str) -> Option<String> {
    // A file that names no ureq makes no ureq client.
    if name == HELPER || !code.contains("ureq") {
        return None;
    }
    let (built, defaults) = (count(code, &BUILDERS), count(code, &DEFAULTS));
    if defaults > 0 {
        return Some(format!("{name}: a ureq client with its defaults"));
    }
    if built == 0 {
        return None;
    }
    if !LOCAL.contains(&name) {
        return Some(format!("{name}: a ureq client of its own"));
    }
    (count(code, &[".proxy(None)"]) < count(code, &["Agent::config_builder()", "Config::builder()"]))
        .then(|| format!("{name}: a client for the local daemon without .proxy(None)"))
}

#[test]
fn every_client_for_the_internet_comes_from_the_helper() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut files = Vec::new();
    let crates = std::fs::read_dir(root.join("crates")).unwrap();
    for krate in crates.flatten() {
        rust_files(&krate.path().join("src"), &mut files);
    }
    rust_files(&root.join("desktop/src"), &mut files);
    assert!(files.len() > 50, "the sources were not found under {}", root.display());
    let mut local_seen = Vec::new();
    let mut wrong = Vec::new();
    for file in files {
        let name = file.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let code = code_of(&std::fs::read_to_string(&file).unwrap());
        if LOCAL.contains(&name.as_str()) && count(&code, &BUILDERS) > 0 {
            local_seen.push(name.clone());
        }
        wrong.extend(verdict(&name, &code));
    }
    // The list stays true: each file of it still makes a local client.
    let mut local: Vec<&str> = LOCAL.to_vec();
    local.sort_unstable();
    local_seen.sort();
    assert_eq!(local_seen, local, "a file of LOCAL moved or no longer makes a client");
    assert!(
        wrong.is_empty(),
        "use argus_providers::outbound::client for a call that can leave this computer; a client \
         for the local daemon sets .proxy(None) and its file is added to LOCAL after a review: {wrong:?}"
    );
}

#[test]
fn the_check_sees_the_ways_around_it() {
    let local = LOCAL[0];
    let other = "crates/argus-acme/src/fetch.rs";
    for (name, code, wrong) in [
        // A client for the internet anywhere but the helper, even with no proxy.
        (
            other,
            "let a = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build());",
            true,
        ),
        // Split over lines, or after a `use`.
        (
            other,
            "use ureq::Agent;\nlet c = Agent::\n    config_builder()\n    .build();",
            true,
        ),
        (
            other,
            "use ureq::config::Config;\nlet c = Config::builder().build();",
            true,
        ),
        (other, "use ureq::Agent;\nlet a = Agent::from(config);", true),
        (
            other,
            "use ureq::RequestExt;\nhttp::Request::get(url).with_default_agent().call();",
            true,
        ),
        (other, "let r = ureq::get(\"https://api.example.com\").call();", true),
        (other, "let a = ureq::Agent::new_with_defaults();", true),
        // The local daemon's client: only in a file of the list, and only with no proxy.
        (
            local,
            "ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build())",
            false,
        ),
        (
            local,
            "ureq::Agent::new_with_config(ureq::Agent::config_builder().build())",
            true,
        ),
        (local, "ureq::agent()", true),
        // Comments may name the calls, and a file without ureq is not read.
        (other, "// ureq::get(url) is not used here\nlet x = 1;", false),
        (other, "let c = acme::Config::builder().build();", false),
        (HELPER, "ureq::Agent::config_builder()", false),
    ] {
        assert_eq!(verdict(name, &code_of(code)).is_some(), wrong, "{name}: {code}");
    }
}
