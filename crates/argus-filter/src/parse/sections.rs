//! An output that holds the runs of several packages: `npm run build --workspaces`, a
//! script that runs other scripts, a recursive `make`.
//!
//! Each package's part stands under the runner's own heading and is read by itself. Two
//! packages can have a `src/index.ts` of their own, and one package's pass says nothing
//! about the next one's failure.

use super::{filter_full, generic, parse, parser_for, pattern, tool_of, FilterOptions, ProxyFiltered};

// What npm and pnpm print before a script, some versions with its folder:
// `> @shop/api@1.0.0 build`. And nx before a target: `> nx run api:build`.
pattern!(
    SCRIPT,
    r"^> (?:@?[\w.~-]+(?:/[\w.~-]+)?@\S+ [\w:./-]+(?: /.*)?|nx run \S+)$"
);
// The same for a package without a name: `> build`, with the command on the next line.
pattern!(NAMELESS, r"^> [\w:.-]+$");
pattern!(FOLDER, r"^make\[\d+\]: (?:Entering|Leaving) directory ");

/// Longest part shown of a package whose output no parser reads, in bytes.
const MAX_PART_BYTES: usize = 3_000;

/// Whether a package's part starts at line `i`.
fn starts(lines: &[&str], i: usize) -> bool {
    let line = lines[i];
    if SCRIPT.is_match(line) || FOLDER.is_match(line) {
        return true;
    }
    NAMELESS.is_match(line)
        && lines.get(i + 1).is_some_and(|l| l.starts_with("> "))
        && !(i > 0 && SCRIPT.is_match(lines[i - 1]))
}

/// Whether line `i` is the heading of a part or the command npm prints under it.
pub(super) fn is_heading(lines: &[&str], i: usize) -> bool {
    starts(lines, i) || (i > 0 && lines[i].starts_with("> ") && starts(lines, i - 1))
}

/// [`filter_full`] for each part of an output with two or more of them, each result under
/// its heading. `None` for any other output: one package's, a known tool's (what a test
/// printed can look like a heading), or one where a tool ran before the first heading.
pub(super) fn filter(
    tool: &str,
    text: &str,
    opts: &FilterOptions,
    rewrite: &dyn Fn(&str) -> String,
) -> Option<ProxyFiltered> {
    if parser_for(&tool_of(tool)).is_some() || !(text.contains("> ") || text.contains(" directory ")) {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let heads: Vec<usize> = (0..lines.len()).filter(|&i| starts(&lines, i)).collect();
    let first = *heads.first()?;
    // Each part: its heading and its lines, without the headings.
    let mut parts: Vec<(Option<&str>, String)> = Vec::new();
    for (n, from) in std::iter::once(None).chain(heads.iter().map(Some)).enumerate() {
        let (heading, from) = from.map_or((None, 0), |&at| (Some(lines[at]), at));
        let end = heads.get(n).copied().unwrap_or(lines.len());
        let own: Vec<&str> = (from..end)
            .filter(|&i| !is_heading(&lines, i))
            .map(|i| lines[i])
            .collect();
        if own.iter().any(|l| !l.trim().is_empty()) {
            parts.push((heading, own.join("\n") + "\n"));
        }
    }
    if parts.iter().filter(|(heading, _)| heading.is_some()).count() < 2 {
        return None;
    }
    if first > 0 {
        let before = parse("", &(lines[..first].join("\n") + "\n"), true);
        if before.recognised || !before.failures.is_empty() {
            return None;
        }
    }

    let own = FilterOptions {
        passed: None,
        max_bytes: (opts.max_bytes / parts.len()).max(MAX_PART_BYTES),
        ..*opts
    };
    let mut out = ProxyFiltered {
        failures: Vec::new(),
        warnings: 0,
        text: String::new(),
        recognised: false,
        closed: false,
        trailing: false,
        unparsed: 0,
        cut: false,
        others: Vec::new(),
    };
    for (heading, part) in parts {
        let got = filter_full(tool, &part, &own, rewrite, true);
        let passed = got.recognised && got.closed && !got.trailing && got.unparsed == 0;
        let shown = if passed || !got.failures.is_empty() {
            got.with_others()
        } else if part.len() > MAX_PART_BYTES && generic::has_errors(&part) {
            // No verdict of a known tool, and something failed: the lines around an error
            // say what it was and where.
            let (shown, all_errors) = generic::filter_whole(&part, own.max_bytes);
            out.cut |= !all_errors;
            shown
        } else {
            generic::excerpt(&part, MAX_PART_BYTES)
        };
        if let Some(heading) = heading {
            out.text.push_str(heading);
            out.text.push('\n');
        }
        out.text.push_str(shown.trim_start_matches('\n').trim_end());
        out.text.push('\n');
        out.recognised |= got.recognised;
        out.closed |= got.closed;
        out.warnings += got.warnings;
        out.failures.extend(got.failures);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use crate::{filter_for_proxy, FilterOptions, ProxyFiltered};

    fn read(tool: &str, raw: &str) -> ProxyFiltered {
        let opts = FilterOptions {
            keep_warnings: true,
            ..FilterOptions::default()
        };
        filter_for_proxy(tool, raw, &opts)
    }

    #[test]
    fn each_workspace_keeps_its_errors_under_its_name() {
        let raw = "\n> @shop/api@1.0.0 build\n> tsc -p .\n\n\
                   src/index.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.\n\
                   src/db.ts(9,1): error TS2304: Cannot find name 'Pool'.\n\
                   npm error Lifecycle script `build` failed with error:\nnpm error code 2\n\
                   npm error path /srv/shop/packages/api\nnpm error workspace @shop/api@1.0.0\n\n\
                   > @shop/db@1.0.0 build\n> node gen.js\n\nwrote 3 files\n\n\
                   > @shop/web@1.0.0 build\n> tsc -p .\n\n\
                   src/index.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        for tool in ["", "npm"] {
            let got = read(tool, raw);
            assert_eq!(got.failures.len(), 3, "{}", got.text);
            assert_eq!(
                got.text,
                "> @shop/api@1.0.0 build\nsrc/db.ts\n  9: TS2304: Cannot find name 'Pool'.\nsrc/index.ts\n  3: TS2322: Type 'string' is not assignable to type 'number'.\n\
                 > @shop/db@1.0.0 build\nwrote 3 files\n\
                 > @shop/web@1.0.0 build\nsrc/index.ts\n  3: TS2322: Type 'string' is not assignable to type 'number'.\n"
            );
        }
    }

    #[test]
    fn scripts_that_run_scripts_and_folders_of_make_are_read_apart() {
        let raw = "\n> web@1.0.0 check\n> npm run lint && npm run test\n\n\n> web@1.0.0 lint\n> eslint .\n\n\n\
                   /srv/web/a.ts\n  3:7  warning  Unexpected any  no-explicit-any\n\n✖ 1 problem (0 errors, 1 warning)\n\n\n\
                   > web@1.0.0 test\n> jest\n\nPASS src/a.test.ts\nTests:       3 passed, 3 total\n";
        let got = read("npm", raw);
        assert!(got.recognised && got.closed && !got.trailing && got.failures.is_empty());
        assert_eq!(
            got.text,
            "> web@1.0.0 lint\nok: 1 problem (0 errors, 1 warning)\nwarnings: 1 (1 rules)\nno-explicit-any (1): Unexpected any\n  at /srv/web/a.ts:3\n\
             > web@1.0.0 test\nok: Tests: 3 passed, 3 total\n"
        );

        let make = "make -C a\nmake[1]: Entering directory '/srv/a'\nmain.c:3:5: error: expected ';'\nmake[1]: *** [Makefile:2: main.o] Error 1\n\
                    make[1]: Leaving directory '/srv/a'\nmake: *** [Makefile:4: a] Error 2\n\
                    make[1]: Entering directory '/srv/b'\nmain.c:3:5: error: expected ';'\nmake[1]: Leaving directory '/srv/b'\n";
        let got = read("make", make);
        assert_eq!(got.failures.len(), 2);
        assert_eq!(
            got.text,
            "make -C a\nmake[1]: Entering directory '/srv/a'\nmain.c\n  3: error: expected ';'\nalso printed:\nmake[1]: *** [Makefile:2: main.o] Error 1\n\
             make[1]: Leaving directory '/srv/a'\nmake: *** [Makefile:4: a] Error 2\n\
             make[1]: Entering directory '/srv/b'\nmain.c\n  3: error: expected ';'\n"
        );
    }

    #[test]
    fn a_failure_no_parser_reads_keeps_its_place_and_values() {
        let node = |package: &str, wrong: usize| {
            let passed: String = (0..60)
                .map(|n| format!("# Subtest: fine {n}\nok {n} - fine {n}\n  ---\n  duration_ms: 0.56\n  ...\n"))
                .collect();
            format!(
                "\n> @s/{package}@1.0.0 test\n> node --test\n\nTAP version 13\n{passed}# Subtest: totals\nnot ok 61 - totals\n  ---\n  duration_ms: 1.5\n  type: 'test'\n  \
                 location: '/srv/s/{package}/a.test.js:3:23'\n  failureType: 'testCodeFailure'\n  error: |-\n    Expected values to be strictly equal:\n    \n    1 !== {wrong}\n    \n  \
                 code: 'ERR_ASSERTION'\n  name: 'AssertionError'\n  expected: {wrong}\n  actual: 1\n  operator: 'strictEqual'\n  stack: |-\n    a.js:3\n  ...\n\
                 1..61\n# tests 61\n# pass 60\n# fail 1\n"
            )
        };
        let got = read("npm test", &(node("api", 2) + &node("web", 3)));
        for text in [
            "> @s/api@1.0.0 test\n",
            "not ok 61 - totals\n",
            "location: '/srv/s/api/a.test.js:3:23'\n",
            "1 !== 2\n",
            "expected: 2\n",
            "location: '/srv/s/web/a.test.js:3:23'\n",
            "1 !== 3\n",
        ] {
            assert!(got.text.contains(text), "{text}: {}", got.text);
        }
        // Nothing went wrong: the end is enough.
        let built: String = (0..200).map(|n| format!("dist/assets/chunk-{n}.js  12 kB\n")).collect();
        let raw =
            format!("\n> @s/api@1.0.0 build\n> vite build\n\n{built}\n> @s/web@1.0.0 build\n> vite build\n\n{built}");
        let got = read("npm run build", &raw);
        assert!(got.text.lines().count() < 40, "{}", got.text);
    }

    #[test]
    fn headings_a_test_printed_do_not_split_its_output() {
        let raw = "running 1 test\ntest runs_npm ... FAILED\n\nfailures:\n\n---- runs_npm stdout ----\n\
                   > web@1.0.0 lint\n> eslint .\nbad\n> web@1.0.0 test\n> jest\nworse\n\
                   thread 'runs_npm' panicked at tests/npm.rs:9:5:\nno\n\nfailures:\n    runs_npm\n\n\
                   test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        for tool in ["cargo", ""] {
            let got = read(tool, raw);
            assert_eq!(got.failures.len(), 1, "{tool}: {}", got.text);
            assert!(
                got.text.starts_with("tests/npm.rs\n  9: runs_npm: no\n"),
                "{}",
                got.text
            );
        }
    }

    #[test]
    fn one_package_is_read_as_a_whole() {
        let raw = "\n> web@1.0.0 test\n> jest\n\nPASS src/a.test.ts\nTests:       3 passed, 3 total\n";
        let got = read("npm", raw);
        assert_eq!(got.text, "ok: Tests: 3 passed, 3 total");
        assert_eq!(got.others, Vec::<String>::new());
    }
}
