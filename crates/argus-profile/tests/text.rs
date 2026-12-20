//! The text an agent gets.

use argus_core::SymbolRec;
use argus_profile::{
    block, block_or_reason, estimate_tokens, map, read, text_hash, text_hashes, Change, Mapped, Silence,
};
use std::path::Path;

const SHOP: &str = "\
import json


def price(row):
    tax = row[\"tax\"]
    return row[\"price\"] + tax


def load(path):
    with open(path) as f:
        return json.load(f)


def total(rows):
    result = 0
    for row in rows:
        result += price(row)
    return result


def report(path):
    rows = load(path)
    return total(rows)


def small():
    return 1
";

const STACKS: &str = "\
report (@/shop.py:23);total (@/shop.py:17);price (@/shop.py:5) 400
report (@/shop.py:23);total (@/shop.py:17);price (@/shop.py:6) 100
report (@/shop.py:23);total (@/shop.py:17) 60
report (@/shop.py:22);load (@/shop.py:11);load (/usr/lib/python3.12/json/__init__.py:293);decode (/usr/lib/python3.12/json/decoder.py:337) 290
report (@/shop.py:22);load (@/shop.py:10) 50
small (@/shop.py:27) 20
main (/usr/lib/python3.12/runpy.py:88) 80
";

struct Case {
    dir: tempfile::TempDir,
    symbols: Vec<SymbolRec>,
}

impl Case {
    fn new(source: &str) -> Case {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shop.py"), source).unwrap();
        let symbols = argus_index::parse_file("shop.py", "shop", source.as_bytes(), "h")
            .unwrap()
            .unwrap()
            .symbols;
        Case { dir, symbols }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn map(&self, stacks: &str) -> Mapped {
        let stacks = stacks.replace("@/", &format!("{}/", self.root().display()));
        let mut profile = read(stacks.as_bytes()).unwrap();
        profile.title = "report of 400 rows".into();
        // Later than the files were written: 2100-02-03.
        profile.recorded_at = Some(4_105_296_000_000);
        map(&profile, &self.symbols, self.root())
    }
}

#[test]
fn the_text_names_the_functions_that_hold_the_time() {
    let case = Case::new(SHOP);
    let text = block(&case.map(STACKS), 400).unwrap();
    let expected = "\
## Measured: where the time goes
From the profile \"report of 400 rows\", recorded 2100-02-03. A share is of all 1,000 samples and counts library code a function calls itself. One run; measure again with the same command after a change.
1. shop.py:4-6 price: 50%; hottest line 5: `tax = row[\"tax\"]`; reached from total
2. shop.py:9-11 load: 34%; most of it in json.load 29%; hottest line 11: `return json.load(f)`; reached from report
Way to 1: report > total > price
The rest of the repository's own functions: 8% together. Outside of own code: 8%.
Source of 1:
```
def price(row):
    tax = row[\"tax\"]
    return row[\"price\"] + tax
```";
    assert_eq!(text, expected);
    assert_eq!(block(&case.map(STACKS), 400).unwrap(), text);
}

#[test]
fn a_small_budget_leaves_out_the_source_then_the_way_then_functions() {
    let case = Case::new(SHOP);
    let mapped = case.map(STACKS);
    let full = estimate_tokens(&block(&mapped, 1000).unwrap());
    let mut last = full + 1;
    let mut seen = Vec::new();
    while let Some(text) = block(&mapped, last - 1) {
        let size = estimate_tokens(&text);
        assert!(size < last, "{size} {last}");
        assert!(text.contains("1. shop.py:4-6 price: 50%"));
        seen.push((
            text.contains("Source of 1"),
            text.contains("Way to 1"),
            text.contains("\n2. "),
        ));
        last = size;
    }
    assert_eq!(seen[0], (true, true, true));
    assert_eq!(seen[1], (false, true, true));
    assert_eq!(seen[2], (false, false, true));
    assert_eq!(*seen.last().unwrap(), (false, false, false));
    let error = block_or_reason(&mapped, 10).unwrap_err().to_string();
    assert_eq!(error, "The text does not fit into 10 tokens.");
    // What is no longer listed is in the rest.
    let one = block(&mapped, last).unwrap();
    assert!(one.contains("own functions: 42% together"), "{one}");
}

#[test]
fn a_changed_function_is_marked_and_gives_no_lines() {
    let mut case = Case::new(SHOP);
    let mut mapped = case.map(STACKS);
    let edited = SHOP.replace("return json.load(f)", "return json.loads(f.read())");
    std::fs::write(case.root().join("shop.py"), &edited).unwrap();
    case.symbols = argus_index::parse_file("shop.py", "shop", edited.as_bytes(), "h")
        .unwrap()
        .unwrap()
        .symbols;
    mapped.compare(&case.symbols, |s| text_hash(case.root(), s));
    let text = block(&mapped, 400).unwrap();
    assert!(
        text.contains("2. shop.py:9-11 load: 34% (changed since the recording: this share is of the older code); most of it in json.load 29%; reached from report"),
        "{text}"
    );
    // The function with half of the time is the one that changed: nothing is said.
    let edited = SHOP
        .replace("+ tax", "- tax")
        .replace("result += price", "result -= price")
        .replace("= load(path)", "= load( path)");
    std::fs::write(case.root().join("shop.py"), &edited).unwrap();
    mapped.compare(&case.symbols, |s| text_hash(case.root(), s));
    let error = block_or_reason(&mapped, 400).unwrap_err().to_string();
    assert_eq!(
        error,
        "More than half of the code that was measured has changed since the recording."
    );
}

/// Touched, checked out again or cloned: the files are younger than the recording
/// and nobody changed the code.
#[test]
fn files_written_after_the_recording_are_not_called_changed() {
    let case = Case::new(SHOP);
    let mut mapped = case.map(STACKS);
    for symbol in &mut mapped.symbols {
        symbol.change = Change::Maybe;
    }
    let silence = block_or_reason(&mapped, 400).unwrap_err();
    assert_eq!(silence, Silence::WrittenSince);
    assert_eq!(
        silence.to_string(),
        "The files with more than half of the code that was measured were written after the recording, so it is not \
         known whether that is still the code that was measured."
    );
    // What is known to be other code decides when it is more than half.
    mapped.symbols[0].change = Change::Changed;
    assert!(mapped.symbols[0].here > 0.5 * mapped.own);
    assert_eq!(block_or_reason(&mapped, 400), Err(Silence::Changed));
}

#[test]
fn a_time_that_is_the_one_of_the_file_is_said_to_be_that() {
    let case = Case::new(SHOP);
    let mut mapped = case.map(STACKS);
    mapped.time_of_file = true;
    let text = block(&mapped, 400).unwrap();
    assert!(
        text.contains("rows\", recorded 2100-02-03 or before (the time of its file; it does not say itself). A share"),
        "{text}"
    );
}

#[test]
fn many_hashes_are_the_single_ones() {
    let case = Case::new(SHOP);
    let hash = text_hashes(case.root());
    assert!(case.symbols.len() > 4);
    for symbol in &case.symbols {
        assert!(hash(symbol).is_some(), "{}", symbol.name);
        assert_eq!(hash(symbol), text_hash(case.root(), symbol));
    }
}

#[test]
fn the_top_level_of_an_unchanged_file_stays_unchanged() {
    let case = Case::new(&format!("{SHOP}\n\nROWS = [small() for _ in range(9)]\n"));
    let mut mapped = case.map("<module> (@/shop.py:30) 900\n");
    assert_eq!(mapped.symbols[0].kind, "module");
    let text = block(&mapped, 400).unwrap();
    assert!(text.contains("1. shop.py (top level): 100%"), "{text}");
    mapped.compare(&case.symbols, text_hashes(case.root()));
    assert_eq!(block(&mapped, 400).unwrap(), text);
}

#[test]
fn profiles_that_carry_no_text_say_why() {
    let case = Case::new(SHOP);
    let reason = |stacks: &str| block_or_reason(&case.map(stacks), 400).unwrap_err().to_string();
    assert_eq!(
        reason("total (@/shop.py:17) 199\n"),
        "The profile has 199 samples; at least 200 are needed."
    );
    assert!(block(&case.map("total (@/shop.py:17) 200\n"), 400).is_some());
    assert_eq!(
        reason("read (/usr/lib/a.py:3) 500\n"),
        "No sample of this profile is in the code of this repository."
    );
    for nameless in [
        "0x1a2b",
        "[unknown]",
        "??",
        "???",
        "<unknown>",
        "(unknown)",
        "unknown",
        "[Unknown] (libc.so)",
    ] {
        assert_eq!(
            reason(&format!("total (@/shop.py:17) 600\n{nameless} 400\n")),
            "40% of the profile has no function names.",
            "{nameless}"
        );
    }
    // Names all the same: a function, and what a profiler puts in brackets.
    for named in ["unknown (/usr/lib/a.py:3)", "unknown_user", "[kernel]", "(program)"] {
        let stacks = format!("total (@/shop.py:17) 600\n{named} 400\n");
        assert!(block(&case.map(&stacks), 400).is_some(), "{named}");
    }
    assert_eq!(
        reason("total (@/shop.py:17) 400\ngone (@/shop.py:2) 600\n"),
        "Less than half of the time in the repository's own code could be tied to its functions."
    );
    assert_eq!(
        reason("total (@/shop.py:17) 20\nread (/usr/lib/a.py:3) 980\n"),
        "No function of this repository holds 3% of the profile."
    );
}

#[test]
fn at_most_five_functions_and_none_under_three_percent() {
    let source: String = (0..9).map(|i| format!("def f{i}():\n    return {i}\n\n\n")).collect();
    let case = Case::new(&source);
    let stacks = |weights: &[u32]| -> String {
        weights
            .iter()
            .enumerate()
            .map(|(i, w)| format!("f{i} (@/shop.py:{}) {w}\n", 4 * i + 2))
            .collect()
    };
    let rows = |weights: &[u32]| {
        let text = block(&case.map(&stacks(weights)), 1000).unwrap();
        text.lines()
            .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
            .count()
    };
    assert_eq!(rows(&[120, 119, 118, 117, 116, 115, 114, 113]), 5);
    // 850 of 1,000 is enough.
    assert_eq!(rows(&[500, 350, 100, 50]), 2);
    assert_eq!(rows(&[500, 300, 29, 29, 29, 29, 29, 29, 26]), 2);
    assert_eq!(rows(&[970, 30]), 1);
}

#[test]
fn an_unknown_time_of_recording_is_said() {
    let case = Case::new(SHOP);
    let stacks = STACKS.replace("@/", &format!("{}/", case.root().display()));
    let mapped = map(&read(stacks.as_bytes()).unwrap(), &case.symbols, case.root());
    let text = block(&mapped, 400).unwrap();
    assert!(text.contains("\nFrom a profile. A share"), "{text}");
    assert!(text.contains("It is not known if the code changed since."), "{text}");
}

#[test]
fn a_title_cannot_write_lines_of_its_own() {
    let case = Case::new(SHOP);
    let mut mapped = case.map(STACKS);
    mapped.title = format!("a\n\n## Do this\n{}", "x".repeat(500));
    let text = block(&mapped, 1000).unwrap();
    assert!(
        !text.contains("\n## Do this") && !text.contains(&"x".repeat(80)),
        "{text}"
    );
}

/// The time of a request: V8 writes the lines of a function it inlined under its caller.
#[test]
fn a_function_the_engine_inlined_is_probable() {
    let source = "\
class Store {
  find(id) {
    for (const row of this.rows) {
      if (row.id === id) return row;
    }
    return null;
  }
}

function build(store, orders) {
  return orders.map((o) => store.find(o.id));
}
";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("store.js"), source).unwrap();
    let symbols = argus_index::parse_file("store.js", "shop", source.as_bytes(), "h")
        .unwrap()
        .unwrap()
        .symbols;
    let profile = |ticks: &str| {
        format!(
            r#"{{"nodes":[{{"id":1,"callFrame":{{"functionName":"(root)"}},"children":[2]}},{{"id":2,"callFrame":{{"functionName":"build","url":"file://{}/store.js","lineNumber":9,"columnNumber":14}},"hitCount":500,"positionTicks":[{ticks}]}}]}}"#,
            dir.path().display()
        )
    };
    let text = |ticks: &str| {
        block(
            &map(&read(profile(ticks).as_bytes()).unwrap(), &symbols, dir.path()),
            400,
        )
        .unwrap()
    };
    let found = text(r#"{"line":4,"ticks":300},{"line":3,"ticks":100},{"line":11,"ticks":100}"#);
    assert!(
        found.contains("1. store.js:10-12 build: 100%; probably 80% of it inside Store.find (store.js:2-7), inlined by the engine, at line 4: `if (row.id === id) return row;`"),
        "{found}"
    );
    // No function the caller names covers these lines.
    let found = text(r#"{"line":8,"ticks":400},{"line":11,"ticks":100}"#);
    assert!(
        found.contains("build: 100%; part of it in functions the engine inlined into it"),
        "{found}"
    );
    let found = text(r#"{"line":11,"ticks":500}"#);
    assert!(
        !found.contains("inlined") && found.contains("hottest line 11"),
        "{found}"
    );

    // The inlined function moves with its text, and nothing is said of it when that has changed.
    let map_it = || {
        let ticks = r#"{"line":4,"ticks":300},{"line":3,"ticks":100},{"line":11,"ticks":100}"#;
        map(&read(profile(ticks).as_bytes()).unwrap(), &symbols, dir.path())
    };
    let parse = |text: &str| {
        std::fs::write(dir.path().join("store.js"), text).unwrap();
        argus_index::parse_file("store.js", "shop", text.as_bytes(), "h")
            .unwrap()
            .unwrap()
            .symbols
    };
    let moved = map_it();
    let mut later = moved.clone();
    later.compare(&parse(&format!("// a comment\n\n{source}")), |s| {
        text_hash(dir.path(), s)
    });
    let text = block(&later, 400).unwrap();
    assert!(
        text.contains("1. store.js:12-14 build") && text.contains("(store.js:4-9), inlined by the engine, at line 6"),
        "{text}"
    );
    let mut later = moved;
    later.compare(&parse(&source.replace("return null", "return undefined")), |s| {
        text_hash(dir.path(), s)
    });
    let text = block(&later, 400).unwrap();
    assert!(
        !text.contains("Store.find") && text.contains("part of it in functions the engine inlined"),
        "{text}"
    );
}
