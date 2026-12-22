//! Lines no parser reads come to the proxy apart from the result, tool by tool: what a
//! test printed, why one was skipped, what the program says beside its findings. What a
//! tool prints around every run does not.

use argus_filter::{filter_for_proxy, FilterOptions, MAX_FILTERED_BYTES};

fn others(tool: &str, raw: &str) -> Vec<String> {
    let opts = FilterOptions {
        passed: None,
        max_bytes: MAX_FILTERED_BYTES,
        keep_warnings: true,
    };
    let got = filter_for_proxy(tool, raw, &opts);
    assert!(got.recognised, "{raw}");
    got.others
}

macro_rules! sample {
    ($name:literal) => {
        include_str!(concat!("../testdata/", $name, ".txt"))
    };
}

/// `raw` with `more` in front of the line that starts with `before`.
fn with(raw: &str, before: &str, more: &str) -> String {
    let at = raw
        .match_indices(before)
        .map(|(at, _)| at)
        .find(|at| *at == 0 || raw[..*at].ends_with('\n'))
        .expect("the line is there");
    format!("{}{more}{}", &raw[..at], &raw[at..])
}

#[test]
fn a_run_with_nothing_beside_its_result_has_none() {
    for (tool, raw) in [
        ("cargo", sample!("cargo_test_pass")),
        ("cargo", sample!("cargo_build_err")),
        ("cargo", sample!("clippy_fail")),
        ("pytest", sample!("pytest_pass")),
        ("jest", sample!("jest_pass")),
        ("vitest", sample!("vitest_pass")),
        ("vitest", sample!("vitest_fail")),
        ("tsc", sample!("tsc_fail")),
        ("eslint", sample!("eslint_fail_stylish")),
        ("pyright", sample!("pyright_fail")),
        ("mypy", sample!("mypy_fail")),
        ("ruff", sample!("ruff_fail_full")),
        ("go", sample!("go_fail")),
        ("go", sample!("go_pass_json")),
        ("golangci-lint", sample!("golangci_v2")),
        ("mvn", sample!("maven_test_fail")),
        ("mvn", sample!("maven_pass")),
        ("gradle", sample!("gradle_test_fail")),
        ("gradle", sample!("gradle_pass")),
    ] {
        assert_eq!(others(tool, raw), Vec::<String>::new(), "{tool}: {raw}");
    }
}

#[test]
fn cargo_names_the_targets_to_run_again_once() {
    assert_eq!(
        others("cargo", sample!("cargo_test_fail")),
        [
            "error: test failed, to rerun pass `--lib`",
            "error: test failed, to rerun pass `--test orders`",
            "error: doctest failed, to rerun pass `--doc`",
        ]
    );
    // The start is cut off: the list is all there is.
    assert_eq!(
        others("cargo", sample!("cargo_tail_target_failed")),
        ["error: 1 target failed:", "    `--lib`"]
    );
}

#[test]
fn what_a_passing_run_prints_is_told() {
    let cargo = with(
        sample!("cargo_test_pass"),
        "test result: ",
        "cache: 3 hits, 1 miss\ntest cart::slow ... ignored, needs a database\n",
    );
    assert_eq!(
        others("cargo", &cargo),
        ["cache: 3 hits, 1 miss", "test cart::slow ... ignored, needs a database"]
    );
    let jest = with(
        sample!("jest_pass"),
        "Tests: ",
        "  console.warn\n    deprecated: use total()\n\n      at total (src/cart.ts:9:11)\n\n",
    );
    assert_eq!(
        others("jest", &jest),
        [
            "  console.warn",
            "    deprecated: use total()",
            "      at total (src/cart.ts:9:11)"
        ]
    );
    let vitest = with(
        sample!("vitest_pass"),
        " ✓ src/cart.test.ts",
        "stdout | src/cart.test.ts > Cart > totals items\ncart has 3 items\n\n   ↓ Cart > needs a database\n",
    );
    assert_eq!(
        others("vitest", &vitest),
        [
            "stdout | src/cart.test.ts > Cart > totals items",
            "cart has 3 items",
            "   ↓ Cart > needs a database",
        ]
    );
    let maven = with(
        sample!("maven_pass"),
        "[INFO] BUILD SUCCESS",
        "order 17 has no items\n[WARNING] Using platform encoding (UTF-8 actually) to copy filtered resources\n",
    );
    assert!(
        others("mvn", &maven).contains(&"order 17 has no items".to_string()),
        "{maven}"
    );
    let gradle = with(
        sample!("gradle_pass"),
        "BUILD SUCCESSFUL",
        "CartTest > totals STANDARD_OUT\n    cart has 3 items\n\n",
    );
    assert_eq!(
        others("gradle", &gradle),
        ["CartTest > totals STANDARD_OUT", "    cart has 3 items"]
    );
}

#[test]
fn what_a_type_checker_was_asked_for_is_told() {
    // `reveal_type(order)` is a question to the type checker, and this is its answer.
    let mypy =
        "shop/orders.py:9: note: Revealed type is \"shop.orders.Order\"\nSuccess: no issues found in 14 source files\n";
    assert_eq!(
        others("mypy", mypy),
        ["shop/orders.py:9: note: Revealed type is \"shop.orders.Order\""]
    );
    let pyright = "/home/dev/shop/orders.py\n  /home/dev/shop/orders.py:9:13 - information: Type of \"order\" is \"Order\"\n0 errors, 0 warnings, 1 information \n";
    let text = {
        let opts = FilterOptions {
            passed: Some(true),
            max_bytes: MAX_FILTERED_BYTES,
            keep_warnings: true,
        };
        filter_for_proxy("pyright", pyright, &opts).with_others()
    };
    assert!(text.contains("Type of \"order\" is \"Order\""), "{text}");
    assert!(text.contains("orders.py") && text.contains('9'), "{text}");
}
