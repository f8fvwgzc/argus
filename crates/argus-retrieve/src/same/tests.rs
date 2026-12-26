//! Small repositories by hand, with the exact pairs that are told. Each reason to
//! leave a pair out is shown twice: with what causes it, and without.

use super::*;
use crate::{index_repo, IndexOptions};
use argus_store::Store;
use std::path::PathBuf;
use std::time::Duration;

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn repo(files: &[(&str, &str)]) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        write(&root, path, text);
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    Repo { _dir: dir, root, store }
}

fn soon() -> Instant {
    // Not the second of a person: a busy machine must not change a test.
    Instant::now() + Duration::from_secs(120)
}

impl Repo {
    fn same(&self, files: &[&str]) -> Vec<Same> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        let opts = SameOptions {
            until: soon(),
            at_least: 0.0,
        };
        same_code(&self.store, &self.root, &files, &opts).unwrap().unwrap()
    }

    fn report(&self, asked: &Asked) -> Report {
        report(&self.store, &self.root, asked, soon()).unwrap().unwrap()
    }
}

/// `new = old` for each pair.
fn names(pairs: &[Same]) -> Vec<String> {
    let name = |n: &NodeRec| format!("{}:{}", n.file_path, n.name);
    pairs
        .iter()
        .map(|p| format!("{} = {}", name(&p.new), name(&p.old)))
        .collect()
}

/// The pairs of a repository, and the reasons for those that are not told.
fn told(files: &[(&str, &str)]) -> (Vec<String>, Vec<(Why, usize)>) {
    let report = repo(files).report(&Asked::All);
    let pairs: Vec<Same> = report.pairs.into_iter().map(|p| p.same).collect();
    (names(&pairs), report.left_out.into_iter().collect())
}

const LABEL: &str = r#"
def shelf_label(book, width):
    parts = [book.author.upper(), book.title.strip()]
    line = " / ".join(parts)
    if len(line) > width:
        line = line[: width - 3] + "..."
    return "[" + line.ljust(width) + "]"
"#;

/// [`LABEL`] as somebody writes it who does not know it.
const TICKET: &str = r#"
def ticket_text(item, size):
    pieces = [item.author.upper(), item.title.strip()]
    text = " / ".join(pieces)
    if len(text) > size:
        text = text[: size - 3] + "..."
    return "[" + text.ljust(size) + "]"
"#;

#[test]
fn a_copy_with_other_names_for_its_variables_is_the_same() {
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        (
            "shop/print.py",
            "from shop.labels import shelf_label\n\n\ndef show(b):\n    return shelf_label(b, 20)\n",
        ),
        ("shop/tickets.py", &format!("import os\n{TICKET}")),
    ]);
    let pairs = repo.same(&["shop/tickets.py"]);
    assert_eq!(
        names(&pairs),
        ["shop/tickets.py:ticket_text = shop/labels.py:shelf_label"]
    );
    let pair = &pairs[0];
    assert_eq!(
        (pair.likeness, pair.same_literals, pair.level()),
        (1.0, true, Level::Same)
    );
    assert_eq!((pair.old_used_by_files, pair.old_is_reachable), (1, true));
    assert_eq!((pair.new.start_line, pair.new.end_line, pair.old.start_line), (3, 8, 2));
    assert_eq!(what_differs(&repo.root, pair), Some(Differences::default()));
    // Nothing is asked about a file that did not change.
    assert_eq!(names(&repo.same(&["shop/print.py"])), [""; 0]);
}

#[test]
fn another_literal_is_nearly_the_same_and_is_told() {
    let other = TICKET.replace("\" / \"", "\" - \"");
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        ("shop/tickets.py", &other),
    ]);
    let pairs = repo.same(&["shop/tickets.py"]);
    let [pair] = pairs.as_slice() else { panic!("{pairs:?}") };
    assert!(pair.likeness >= NEARLY && pair.likeness < SAME, "{}", pair.likeness);
    assert_eq!((pair.same_literals, pair.level()), (false, Level::Nearly));
    let differ = what_differs(&repo.root, pair).unwrap();
    let place = Difference {
        new: "\" - \"".to_string(),
        old: "\" / \"".to_string(),
    };
    assert_eq!((differ.places, differ.differ_in, differ.types), (1, vec![place], None));
}

/// One function in each language; NAME, ROWS, MOST, LINE and OUT are what another
/// person calls things.
const LANGUAGES: &[(&str, &str)] = &[
    (
        "go",
        "package shop\n\nfunc NAME(ROWS []string, MOST int) string {\n\tOUT := \"\"\n\tfor _, LINE := range ROWS {\n\t\tif len(OUT)+len(LINE) > MOST {\n\t\t\tbreak\n\t\t}\n\t\tOUT += strings.TrimSpace(LINE) + \"; \" + strings.ToLower(LINE)\n\t}\n\treturn strings.ToUpper(OUT)\n}\n",
    ),
    (
        "java",
        "class OfNAME {\n  static String NAME(List<String> ROWS, int MOST) {\n    String OUT = \"\";\n    for (String LINE : ROWS) {\n      if (OUT.length() + LINE.length() > MOST) {\n        break;\n      }\n      OUT += LINE.trim() + \"; \";\n    }\n    return OUT.toUpperCase();\n  }\n}\n",
    ),
    (
        "kt",
        "fun NAME(ROWS: List<String>, MOST: Int): String {\n    var OUT = \"\"\n    for (LINE in ROWS) {\n        if (OUT.length + LINE.length > MOST) {\n            break\n        }\n        OUT += LINE.trim().lowercase() + \"; \" + LINE.reversed()\n    }\n    return OUT.uppercase()\n}\n",
    ),
    (
        "cs",
        "static class OfNAME {\n  public static string NAME(List<string> ROWS, int MOST) {\n    var OUT = \"\";\n    foreach (var LINE in ROWS) {\n      if (OUT.Length + LINE.Length > MOST) {\n        break;\n      }\n      OUT += LINE.Trim().ToLower() + \"; \" + LINE.Length;\n    }\n    return OUT.ToUpper();\n  }\n}\n",
    ),
    (
        "ts",
        "export function NAME(ROWS: string[], MOST: number): string {\n  let OUT = \"\";\n  for (const LINE of ROWS) {\n    if (OUT.length + LINE.length > MOST) {\n      break;\n    }\n    OUT += LINE.trim().toLowerCase() + \"; \" + LINE.length;\n  }\n  return OUT.toUpperCase();\n}\n",
    ),
    (
        "vue",
        "<template>\n  <p>{{ NAME([], 9) }}</p>\n</template>\n\n<script setup>\nfunction NAME(ROWS, MOST) {\n  let OUT = \"\";\n  for (const LINE of ROWS) {\n    if (OUT.length + LINE.length > MOST) {\n      break;\n    }\n    OUT += LINE.trim() + \"; \" + LINE.length;\n  }\n  return OUT.toUpperCase();\n}\n</script>\n",
    ),
    (
        "svelte",
        "<script>\nfunction NAME(ROWS, MOST) {\n  let OUT = \"\";\n  for (const LINE of ROWS) {\n    if (OUT.length + LINE.length > MOST) {\n      break;\n    }\n    OUT += LINE.trim() + \"; \" + LINE.length;\n  }\n  return OUT.toUpperCase();\n}\n</script>\n\n<p>{NAME([], 9)}</p>\n",
    ),
    (
        "astro",
        "---\nfunction NAME(ROWS, MOST) {\n  let OUT = \"\";\n  for (const LINE of ROWS) {\n    if (OUT.length + LINE.length > MOST) {\n      break;\n    }\n    OUT += LINE.trim() + \"; \" + LINE.length;\n  }\n  return OUT.toUpperCase();\n}\n---\n\n<p>{NAME([], 9)}</p>\n",
    ),
    (
        "rb",
        "def NAME(ROWS, MOST)\n  OUT = \"\"\n  ROWS.each do |LINE|\n    if OUT.length + LINE.length > MOST\n      break\n    end\n    OUT += LINE.strip.squeeze + \"; \" + LINE.reverse\n  end\n  OUT.upcase.center(MOST).strip\nend\n",
    ),
    (
        "php",
        "<?php\nfunction NAME($ROWS, $MOST) {\n  $OUT = \"\";\n  foreach ($ROWS as $LINE) {\n    if (strlen($OUT) + strlen($LINE) > $MOST) {\n      break;\n    }\n    $OUT .= trim(strtolower($LINE)) . \"; \" . strlen($LINE);\n  }\n  return strtoupper(str_replace(\",\", \" \", $OUT));\n}\n",
    ),
    (
        "swift",
        "func NAME(_ ROWS: [String], _ MOST: Int) -> String {\n  var OUT = \"\"\n  for LINE in ROWS {\n    if OUT.count + LINE.count > MOST {\n      break\n    }\n    OUT += LINE.lowercased() + \"; \" + String(LINE.count)\n  }\n  return OUT.uppercased()\n}\n",
    ),
    (
        "c",
        "int NAME(const char **ROWS, int MOST) {\n  int OUT = 0;\n  for (int LINE = 0; ROWS[LINE] != 0; LINE++) {\n    if (OUT + strlen(ROWS[LINE]) > MOST) {\n      break;\n    }\n    OUT += strlen(ROWS[LINE]) + 2 + width_of(ROWS[LINE]);\n  }\n  return clamp(OUT, 12, MOST);\n}\n",
    ),
    (
        "scala",
        "object OfNAME {\n  def NAME(ROWS: List[String], MOST: Int): String = {\n    var OUT = \"\"\n    for (LINE <- ROWS) {\n      if (OUT.length + LINE.length < MOST) {\n        OUT += LINE.trim + \"; \" + LINE.reverse\n      }\n    }\n    OUT.toUpperCase.take(MOST)\n  }\n}\n",
    ),
];

#[test]
fn a_copy_is_found_in_each_of_these_languages() {
    for (end, text) in LANGUAGES {
        let named = |names: [&str; 5]| {
            let places = ["NAME", "ROWS", "MOST", "LINE", "OUT"].into_iter().zip(names);
            places.fold(text.to_string(), |t, (place, name)| t.replace(place, name))
        };
        let (old, new) = (format!("shop/old.{end}"), format!("shop/new.{end}"));
        let repo = repo(&[
            (&old, &named(["joined", "rows", "most", "line", "out"])),
            (&new, &named(["addresses", "parts", "limit", "piece", "text"])),
        ]);
        let pairs = repo.same(&[&new]);
        let expected = format!("{new}:addresses = {old}:joined");
        assert_eq!(names(&pairs), [expected], "{end}");
        assert_eq!(pairs[0].level(), Level::Same, "{end}");
    }
}

#[test]
fn what_is_not_the_same_word_for_word_is_never_called_the_same() {
    // Every run of words is the same when variables have no names: only the
    // order of the two is not.
    let turned = TICKET.replace("ticket_text(item, size)", "ticket_text(size, item)");
    let repo = repo(&[("shop/labels.py", LABEL), ("shop/tickets.py", &turned)]);
    let pairs = repo.same(&["shop/tickets.py"]);
    assert_eq!((pairs[0].level(), pairs[0].same_literals), (Level::Nearly, true));
    assert!(what_differs(&repo.root, &pairs[0]).unwrap().places > 0);
}

/// The same words do not make the same code: a call inside a condition or
/// behind it, a quote of one kind or of the other, and one decorator or
/// another do other things. A copy with other names for its variables is
/// still the same.
#[test]
fn what_differs_in_nesting_quotes_or_decorators_is_not_the_same() {
    let close = "def close_order(order):\n    log_step(order, \"close\")\n    if not order.paid:\n        refund_all(order)\n        mark_closed(order)\n    return order.number + 100\n";
    let finish = close
        .replace("close_order", "finish_order")
        .replace("        mark_closed", "    mark_closed");
    let copy = close
        .replace("close_order", "end_order")
        .replace("order", "o")
        .replace("end_o(", "end_order(");
    let single = "def quote_single(text):\n    cleaned = strip_control_marks(text)\n    parts = split_on_quotes(cleaned, \"'\")\n    joined = join_doubled(parts, \"''\")\n    audit_escaped_text(cleaned, joined)\n    count_escape_metric(len(parts))\n    return wrap_in_quotes(joined, \"'\")\n";
    let double = single
        .replace("quote_single", "quote_double")
        .replace('"', "#")
        .replace('\'', "\"")
        .replace('#', "'");
    let admin = "@admin_only\ndef remove_order(order):\n    log_step(order, \"remove\")\n    order.lines.clear()\n    order.total = order.number * 0\n    return order.save(force=True)\n";
    let anyone = admin
        .replace("@admin_only", "@anyone")
        .replace("remove_order", "drop_order");
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/close.py", close),
        ("shop/finish.py", &finish),
        ("shop/end.py", &copy),
        ("shop/single.py", single),
        ("shop/double.py", &double),
        ("shop/admin.py", admin),
        ("shop/anyone.py", &anyone),
    ]);
    let report = repo.report(&Asked::All);
    let same: Vec<String> = report
        .pairs
        .iter()
        .filter(|p| p.level == Level::Same)
        .map(|p| {
            let mut files = [p.same.new.file_path.as_str(), p.same.old.file_path.as_str()];
            files.sort();
            files.join(" = ")
        })
        .collect();
    assert_eq!(same, ["shop/close.py = shop/end.py"], "{:?}", report.pairs);
}

#[test]
fn two_functions_of_one_file_are_not_told() {
    let (pairs, left_out) = told(&[("shop/labels.py", &format!("{LABEL}\n{TICKET}"))]);
    assert_eq!((pairs, left_out), (vec![], vec![]));
}

#[test]
fn of_two_new_ones_the_used_one_is_the_old_one() {
    let files = [
        ("shop/a.py", TICKET),
        ("shop/b.py", LABEL),
        (
            "shop/print.py",
            "from shop.b import shelf_label\n\n\ndef show(b):\n    return shelf_label(b, 20)\n",
        ),
    ];
    let repo = repo(&files);
    let expected = ["shop/a.py:ticket_text = shop/b.py:shelf_label"];
    assert_eq!(names(&repo.same(&["shop/a.py", "shop/b.py"])), expected);
    // In whatever order they are asked for, and every time.
    assert_eq!(
        repo.same(&["shop/b.py", "shop/a.py"]),
        repo.same(&["shop/a.py", "shop/b.py"])
    );
}

/// Both repositories have a pair that looks alike. It is told in the first and
/// left out in the second.
fn only_the_second_is_left_out(first: &[(&str, &str)], second: &[(&str, &str)], why: Why) {
    let (pairs, left_out) = told(first);
    assert_eq!((pairs.len(), left_out), (1, vec![]), "without {why:?}: {pairs:?}");
    let (pairs, left_out) = told(second);
    assert_eq!(pairs, [""; 0], "with {why:?}");
    assert!(
        left_out.iter().any(|(w, n)| *w == why && *n > 0),
        "{why:?}: {left_out:?}"
    );
}

#[test]
fn code_that_is_not_for_use_is_not_compared() {
    for (path, why) in [
        ("tests/tickets.py", Why::Test),
        ("shop/generated/tickets.py", Why::Generated),
        ("shop/third_party/tickets.py", Why::Vendored),
        ("shop/examples/tickets.py", Why::Example),
        ("shop/migrations/tickets.py", Why::Migration),
        ("shop/legacy/tickets.py", Why::Legacy),
        // Helpers that only tests use.
        ("shop/testing/tickets.py", Why::Test),
        ("test-utils/tickets.py", Why::Test),
        ("cypress/support/tickets.py", Why::Test),
        ("shop/testHelpers.py", Why::Test),
        ("shop/tickets.mock.py", Why::Test),
    ] {
        only_the_second_is_left_out(
            &[("shop/labels.py", LABEL), ("shop/tickets.py", TICKET)],
            &[("shop/labels.py", LABEL), (path, TICKET)],
            why,
        );
    }
}

#[test]
fn a_function_inside_another_one_is_not_compared() {
    let inner = TICKET.replace('\n', "\n    ");
    let nested = format!("def all_tickets(items):\n    {inner}\n    return [ticket_text(i, 9) for i in items]\n");
    only_the_second_is_left_out(
        &[("shop/labels.py", LABEL), ("shop/tickets.py", TICKET)],
        &[("shop/labels.py", LABEL), ("shop/tickets.py", &nested)],
        Why::Nested,
    );
}

/// A component with a function of its own.
fn component(before: &str, function: &str) -> String {
    format!("<script setup>\n{before}\n{function}</script>\n\n<template><p>{{{{ label([], 9) }}}}</p></template>\n")
}

const LABEL_VUE: &str = r#"
function label(rows, most) {
  const kept = rows.filter((row) => row.title.trim().length > 0);
  const parts = kept.slice(0, most).map((row) => row.title.toUpperCase());
  return parts.join(" / ") + " (" + kept.length + ")";
}
"#;

#[test]
fn a_function_that_stands_in_two_components_is_told() {
    let files = [
        ("web/Orders.vue", &*component("const page = ref(1);", LABEL_VUE)),
        ("web/Bills.vue", &*component("const total = ref(9);", LABEL_VUE)),
        ("web/text.ts", &format!("export {}", LABEL_VUE.trim_start())),
    ];
    let expected = [
        "web/Bills.vue:label = web/text.ts:label",
        "web/Orders.vue:label = web/text.ts:label",
    ];
    // The components themselves are no functions that could be used instead.
    let report = repo(&files).report(&Asked::All);
    assert_eq!(
        (report.functions, report.unread, &report.left_out),
        (3, 0, &BTreeMap::new())
    );
    let pairs: Vec<Same> = report.pairs.into_iter().map(|p| p.same).collect();
    assert_eq!(names(&pairs), expected);
    assert!(pairs.iter().all(|p| p.level() == Level::Same && p.old_is_reachable));

    let pairs = repo(&files[..2]).same(&["web/Bills.vue"]);
    assert_eq!(names(&pairs), ["web/Bills.vue:label = web/Orders.vue:label"]);
    assert_eq!(pairs[0].apart, Some(Apart::OwnFile));
}

#[test]
fn a_function_that_uses_what_its_component_holds_is_not_compared_with_another() {
    let held = LABEL_VUE
        .replace("most", "page.value")
        .replace("rows, page.value", "rows");
    let before = "const page = ref(1);";
    let (orders, bills) = (component(before, &held), component(before, LABEL_VUE));
    only_the_second_is_left_out(
        &[("web/Orders.vue", &bills), ("web/Bills.vue", &bills)],
        &[("web/Orders.vue", &orders), ("web/Bills.vue", &orders)],
        Why::OwnObjects,
    );
}

const PRICE_RS: &str = r#"
    let whole = cents / 100;
    let rest = cents % 100;
    let sign = if cents < 0 { "-" } else { "" };
    let mut line = format!("{sign}{whole}.{rest:02}");
    if line.len() < 8 {
        line.insert_str(0, "  ");
    }
    line
"#;

#[test]
fn a_name_that_a_trait_gives_is_not_compared() {
    let of_trait = format!("pub struct Receipt;\n\nimpl Show for Receipt {{\n    fn show(&self, cents: i64) -> String {{{PRICE_RS}}}\n}}\n");
    let plain = format!("pub fn show(cents: i64) -> String {{{PRICE_RS}}}\n");
    let old = format!("pub fn price(cents: i64) -> String {{{PRICE_RS}}}\n");
    only_the_second_is_left_out(
        &[("src/price.rs", &old), ("src/receipt.rs", &plain)],
        &[("src/price.rs", &old), ("src/receipt.rs", &of_trait)],
        Why::NamedByOthers,
    );
}

#[test]
fn a_function_for_one_system_is_not_compared() {
    let old = format!("pub fn price(cents: i64) -> String {{{PRICE_RS}}}\n");
    let new = format!("pub fn show(cents: i64) -> String {{{PRICE_RS}}}\n");
    let only_there = format!("#[cfg(windows)]\n{new}");
    only_the_second_is_left_out(
        &[("src/price.rs", &old), ("src/receipt.rs", &new)],
        &[("src/price.rs", &old), ("src/receipt.rs", &only_there)],
        Why::Conditional,
    );
}

#[test]
fn a_folder_that_is_kept_twice_is_left_out() {
    only_the_second_is_left_out(
        &[
            ("plugins/one/run/labels.py", LABEL),
            ("plugins/two/run/tickets.py", LABEL),
        ],
        &[
            ("plugins/one/skills/run/labels.py", LABEL),
            ("plugins/two/skills/run/labels.py", LABEL),
        ],
        Why::Mirrored,
    );
}

fn class(name: &str, base: &str) -> String {
    let method = LABEL.replace('\n', "\n    ");
    format!("class {name}({base}):\n    @staticmethod{}\n", method.trim_end())
}

#[test]
fn one_method_of_two_classes_with_one_base_is_left_out() {
    only_the_second_is_left_out(
        &[
            ("shop/paper.py", &class("Paper", "Sheet")),
            ("shop/film.py", &class("Film", "Roll")),
        ],
        &[
            ("shop/paper.py", &class("Paper", "Printer")),
            ("shop/film.py", &class("Film", "Printer")),
        ],
        Why::SameBase,
    );
}

#[test]
fn a_copy_that_says_so_is_left_out() {
    let body = "    parts = [";
    for comment in [
        "# Duplicated: this runs without the shop package.",
        "# The same line as shelf_label.",
    ] {
        let said = TICKET.replace(body, &format!("    {comment}\n{body}"));
        only_the_second_is_left_out(
            &[("shop/labels.py", LABEL), ("shop/tickets.py", TICKET)],
            &[
                ("shop/labels.py", LABEL),
                (
                    "shop/tickets.py",
                    &said.replace("    pieces = [", &format!("    {comment}\n    pieces = [")),
                ),
            ],
            Why::SaysSo,
        );
    }
}

/// A file that starts by saying that it is a copy: a licence that speaks of
/// "a copy of" it says nothing of the sort.
#[test]
fn a_file_that_says_it_is_a_copy_is_left_out() {
    let licence = "# Licensed under the Apache License 2.0. You may obtain a copy of the License at\n#\n#     https://www.apache.org/licenses/LICENSE-2.0\n";
    let frozen = "# Frozen copy of the labels as they were printed in 2024.\n# Never edit to match new behaviour.\n";
    only_the_second_is_left_out(
        &[
            ("shop/labels.py", LABEL),
            ("shop/tickets.py", &format!("{licence}import os\n{TICKET}")),
        ],
        &[
            ("shop/labels.py", LABEL),
            ("shop/tickets.py", &format!("{licence}#\n{frozen}import os\n{TICKET}")),
        ],
        Why::SaysSo,
    );
}

/// Two services that each have their own list of what they install.
#[test]
fn services_with_a_list_of_what_they_install_are_packages_of_their_own() {
    let files = |needs: &'static str| {
        [
            ("services/orders/requirements.txt", needs),
            ("services/orders/Dockerfile", "FROM python:3.12\nCOPY . /app\n"),
            ("services/orders/app/text.py", LABEL),
            ("services/stock/requirements.txt", "fastapi\n"),
            ("services/stock/app/names.py", TICKET),
        ]
    };
    only_the_second_is_left_out(&files("fastapi\n-e ../stock\n"), &files("fastapi\n"), Why::OtherPackage);
}

/// A library cannot use what a binary has, whatever it is called there.
#[test]
fn a_function_of_a_program_of_its_own_is_apart() {
    let old = format!("pub fn price(cents: i64) -> String {{{PRICE_RS}}}\n\nfn main() {{}}\n");
    let new = format!("pub fn show(cents: i64) -> String {{{PRICE_RS}}}\n");
    let manifest = ("Cargo.toml", "[package]\nname = \"till\"\n");
    let of_library = repo(&[manifest, ("src/bin/export.rs", &old), ("src/receipt.rs", &new)]);
    let pair = &of_library.same(&["src/receipt.rs"])[0];
    assert_eq!((pair.old_is_reachable, pair.apart), (false, Some(Apart::InProgram)));
    // Another file of the same program can.
    let in_program = repo(&[
        manifest,
        ("src/bin/export/main.rs", &old),
        ("src/bin/export/receipt.rs", &new),
    ]);
    let pair = &in_program.same(&["src/bin/export/receipt.rs"])[0];
    assert_eq!((pair.old_is_reachable, pair.apart), (true, None));
}

#[test]
fn packages_that_do_not_use_each_other_are_left_out() {
    let old = format!("pub fn price(cents: i64) -> String {{{PRICE_RS}}}\n");
    let new = format!("pub fn show(cents: i64) -> String {{{PRICE_RS}}}\n");
    let alone = "[package]\nname = \"till\"\n\n[dependencies]\n";
    let uses = format!("{alone}shop-price = {{ path = \"../price\" }}\n");
    let files = |till| {
        [
            ("price/Cargo.toml", "[package]\nname = \"shop-price\"\n"),
            ("price/src/price.rs", old.as_str()),
            ("till/Cargo.toml", till),
            ("till/src/receipt.rs", new.as_str()),
        ]
    };
    only_the_second_is_left_out(&files(&uses), &files(alone), Why::OtherPackage);
    // What is in another package is told, but it is not at hand there.
    let used = repo(&files(&uses)).same(&["till/src/receipt.rs"]);
    assert_eq!(
        (names(&used).len(), used[0].old_is_reachable, used[0].apart),
        (1, false, Some(Apart::OtherPackage))
    );
}

#[test]
fn methods_that_use_their_own_object_are_left_out() {
    let method = |own: &str| {
        format!(
            "class A{own}:\n    def label(self, book, width):\n        parts = [book.author.upper(), book.title.strip()]\n        \
             line = \" / \".join(parts)\n        if len(line) > width:\n            line = line[: width - 3] + \"...\"\n        \
             return \"[\" + line.ljust(width) + {own}\n"
        )
    };
    let (plain, own) = (
        method("\"]\"").replace("A\"]\"", "A"),
        method("self.end").replace("Aself.end", "A"),
    );
    only_the_second_is_left_out(
        &[
            ("shop/one.py", &plain),
            ("shop/two.py", &plain.replace("class A", "class B")),
        ],
        &[
            ("shop/one.py", &own),
            ("shop/two.py", &own.replace("class A", "class B")),
        ],
        Why::OwnObjects,
    );
}

#[test]
fn functions_that_call_different_ones_of_the_same_name_are_left_out() {
    let call = |text: &str| {
        text.replace("return \"[\"", "return frame(\"[\"")
            .replace("+ \"]\"", "+ \"]\")")
    };
    let import = "from shop.frames import frame\n";
    let own = |sign: &str| format!("def frame(text):\n    return \"{sign}\" + text\n");
    let shared = own("=");
    only_the_second_is_left_out(
        &[
            ("shop/frames.py", &shared),
            ("shop/labels.py", &format!("{import}{}", call(LABEL))),
            ("shop/tickets.py", &format!("{import}{}", call(TICKET))),
        ],
        &[
            ("shop/labels.py", &format!("{}{}", own("-"), call(LABEL))),
            ("shop/tickets.py", &format!("{}{}", own("*"), call(TICKET))),
        ],
        Why::OtherCalls,
    );
}

#[test]
fn functions_with_a_type_of_their_own_are_left_out() {
    let body = |name: &str, of: &str| {
        format!(
            "export function {name}(rows: {of}[], most: number): string {{\n  const kept = rows.filter((r) => r.total > 10).slice(0, most);\n  \
             const names = kept.map((r) => r.name.trim().toLowerCase());\n  return names.join(\", \") + \" of \" + rows.length;\n}}\n"
        )
    };
    only_the_second_is_left_out(
        &[
            ("src/orders.ts", &body("orderNames", "Row")),
            ("src/carts.ts", &body("cartNames", "Row")),
        ],
        &[
            ("src/orders.ts", &body("orderNames", "Order")),
            ("src/carts.ts", &body("cartNames", "Cart")),
        ],
        Why::OtherTypes,
    );
}

#[test]
fn components_that_render_others_are_left_out() {
    let other = |n: usize| {
        format!(
            "export function step{n}(a) {{\n  const b = a.part{n}(first{n}, {n}{n}7);\n  \
             const c = b.next{n}(last{n}) + rest{n};\n  return c.done{n}.kept{n};\n}}\n"
        )
    };
    let filler: String = (0..120).map(other).collect();
    let body = |name: &str, icon: &str| {
        format!(
            r#"export function {name}({{ title, count, onOpen }}) {{
  return (
    <section className="card card-wide" aria-label={{title}}>
      <{icon} size={{16}} />
      <h2 className="card-title">{{title.trim()}}</h2>
      <p className="card-count">{{count > 99 ? "99+" : count}}</p>
      <button type="button" className="card-open" onClick={{() => onOpen(title)}}>
        Open the list
      </button>
      <ul className="card-rows" aria-label="Last rows">
        {{title.split(",").map((part) => <li key={{part}} className="card-row">{{part.toUpperCase()}}</li>)}}
      </ul>
      <footer className="card-foot">{{new Date().toLocaleDateString("en-GB")}}</footer>
    </section>
  );
}}
"#
        )
    };
    let files = |icon: &str| {
        [
            ("src/filler.ts", filler.clone()),
            ("src/Orders.tsx", body("Orders", "BoxIcon")),
            ("src/Carts.tsx", body("Carts", icon)),
        ]
    };
    let (same, own) = (files("BoxIcon"), files("CartIcon"));
    only_the_second_is_left_out(
        &same.each_ref().map(|(path, text)| (*path, text.as_str())),
        &own.each_ref().map(|(path, text)| (*path, text.as_str())),
        Why::OtherComponents,
    );
}

/// Functions that have nothing to do with the others, so that a name in two of
/// them is a rare one.
fn filler() -> String {
    let one = |n: usize| {
        format!("def step_{n}(a):\n    b = a.part{n}(first{n}, {n}{n}7)\n    c = b.next{n}(last{n}) + rest{n}\n    return c.done{n}\n\n\n")
    };
    (0..120).map(one).collect()
}

const EXPORT: &str = r#"
def export_orders(orders, target):
    rows = open_sheet(target)
    for order in orders:
        rows.append_row(order.number, order.customer, order.total_cents)
    rows.freeze_header()
    CLOSE
"#;

#[test]
fn two_that_each_call_something_else_do_different_things() {
    let file = |name: &str, close: &str| EXPORT.replace("export_orders", name).replace("CLOSE", close);
    let filler = filler();
    let pairs = |new: &str| {
        let (old, new) = (file("export_orders", "rows.save_sheet()"), file("send_orders", new));
        told(&[("shop/filler.py", &filler), ("shop/a.py", &old), ("shop/b.py", &new)]).0
    };
    // One has a call more.
    assert_eq!(pairs("rows.save_sheet(stamp())").len(), 1);
    assert_eq!(pairs("rows.mail_sheet()"), [""; 0]);
}

#[test]
fn a_short_function_is_not_compared() {
    let short = "def total(cart):\n    return sum(line.price for line in cart.lines)\n";
    let repo = repo(&[("shop/a.py", short), ("shop/b.py", short)]);
    let report = repo.report(&Asked::All);
    assert_eq!((report.pairs, report.too_small, report.functions), (vec![], 2, 0));
}

#[test]
fn without_time_there_is_no_answer_and_the_next_one_is_there() {
    let repo = repo(&[("shop/labels.py", LABEL), ("shop/tickets.py", TICKET)]);
    let files = ["shop/tickets.py".to_string()];
    let late = SameOptions {
        until: Instant::now(),
        at_least: NEARLY,
    };
    assert_eq!(same_code(&repo.store, &repo.root, &files, &late).unwrap(), None);
    assert_eq!(repo.same(&["shop/tickets.py"]).len(), 1);
}

#[test]
fn the_files_on_disk_count_and_not_those_of_the_graph() {
    let repo = repo(&[("shop/labels.py", LABEL), ("shop/tickets.py", "x = 1\n")]);
    assert_eq!(repo.same(&["shop/tickets.py"]), []);
    // Written a moment ago, and a file the graph does not know.
    write(&repo.root, "shop/tickets.py", TICKET);
    write(&repo.root, "shop/stamps.py", TICKET);
    assert_eq!(repo.same(&["shop/tickets.py"]).len(), 1);
    assert_eq!(repo.same(&["shop/stamps.py"]).len(), 1);
    // The old one moved, and then went.
    write(&repo.root, "shop/labels.py", &format!("import os\n\n{LABEL}"));
    assert_eq!(repo.same(&["shop/tickets.py"])[0].old.start_line, 4);
    write(&repo.root, "shop/labels.py", "");
    assert_eq!(repo.same(&["shop/tickets.py"]), []);
    std::fs::remove_file(repo.root.join("shop/labels.py")).unwrap();
    assert_eq!(repo.same(&["shop/tickets.py"]), []);
    // A path out of the repository is not read.
    assert_eq!(repo.same(&["../outside.py", "/etc/hosts.py"]), []);
}

#[test]
fn a_pair_is_still_there_until_one_of_the_two_changes() {
    for (new, level) in [
        (TICKET.to_string(), Level::Same),
        (TICKET.replace(" / ", " - "), Level::Nearly),
    ] {
        let repo = repo(&[
            ("shop/filler.py", &filler()),
            ("shop/labels.py", LABEL),
            ("shop/tickets.py", &new),
        ]);
        let pair = repo.same(&["shop/tickets.py"]).remove(0);
        assert_eq!(pair.level(), level);
        assert_eq!(now(&repo.root, &pair).as_ref(), Some(&pair));
        // Other lines: still the same two.
        write(&repo.root, "shop/labels.py", &format!("import os\n{LABEL}"));
        let moved = now(&repo.root, &pair).unwrap();
        assert_eq!(
            (moved.old.start_line, moved.likeness),
            (pair.old.start_line + 1, pair.likeness)
        );
        assert_eq!(moved.new, pair.new);
        write(
            &repo.root,
            "shop/labels.py",
            "def shelf_label(book, width):\n    known = load_names(book.shelf)\n    return known.get(book.title, width * 2) or default_name\n",
        );
        assert_eq!(now(&repo.root, &pair), None);
        std::fs::remove_file(repo.root.join("shop/labels.py")).unwrap();
        assert_eq!(now(&repo.root, &pair), None);
    }
}

#[test]
fn the_old_one_is_reachable_when_the_new_place_can_use_it() {
    let old = |open: &str| format!("{open}fn price(cents: i64) -> String {{{PRICE_RS}}}\n");
    let new = format!("pub fn show(cents: i64) -> String {{{PRICE_RS}}}\n");
    for (open, reachable) in [("pub ", true), ("pub(crate) ", true), ("", false)] {
        let repo = repo(&[("src/price.rs", &old(open)), ("src/receipt.rs", &new)]);
        assert_eq!(repo.same(&["src/receipt.rs"])[0].old_is_reachable, reachable, "{open}");
    }
}

#[test]
fn the_closest_functions_of_a_version_are_candidates() {
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        ("shop/till.py", "x = 1\n"),
    ]);
    let files = [NewFile {
        path: "shop/till.py".to_string(),
        text: format!("x = 1\n{TICKET}"),
        before: Some("x = 1\n".to_string()),
    }];
    let found = nearest(&repo.store, &repo.root, &files, 3, soon()).unwrap().unwrap();
    let [candidate] = found.as_slice() else {
        panic!("{found:?}")
    };
    assert_eq!(
        (candidate.new.name.as_str(), candidate.new.start_line),
        ("ticket_text", 3)
    );
    assert_eq!(candidate.near[0].old.name, "shelf_label");
    assert!(candidate.near.len() <= 3 && candidate.near[0].by_words > 0.99);
    // A function that was there before is not a new one.
    let files = [NewFile {
        before: Some(files[0].text.clone()),
        ..NewFile {
            path: files[0].path.clone(),
            text: files[0].text.clone(),
            before: None,
        }
    }];
    assert_eq!(
        nearest(&repo.store, &repo.root, &files, 3, soon()).unwrap().unwrap(),
        []
    );
}

#[test]
fn the_report_says_what_was_compared_and_what_was_left_out() {
    let nearly = TICKET.replace("\" / \"", "\" - \"");
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        (
            "shop/print.py",
            "from shop.labels import shelf_label\n\n\ndef show(b):\n    return shelf_label(b, 20)\n",
        ),
        ("shop/tickets.py", &nearly),
        ("tests/cards.py", TICKET),
    ]);
    let asked = Asked::Under("shop/tickets.py".to_string());
    let report = repo.report(&asked);
    let likeness = report.pairs[0].same.likeness;
    assert_eq!(
        render(&report, &asked),
        format!(
            "ticket_text (shop/tickets.py:2-7) is nearly the same as shelf_label (shop/labels.py:2-7), \
             likeness {likeness:.2}, used by 1 other file\n    they differ in: `\" - \"` / `\" / \"`\n\n\
             1 pair found. Compared: 1 function in 1 file under the path, with 121 functions of the other files in the same \
             language.\nThis finds copies, also with other names for the variables. A function that does the same in \
             other words is not found. Two that are alike can be meant to change apart.\n"
        )
    );
    let all = render(&repo.report(&Asked::All), &Asked::All);
    assert!(
        all.contains("Compared: 122 functions in 5 files of the repository, with each other in the same language."),
        "{all}"
    );
    assert!(
        all.contains("Functions not compared: 1 too short to compare, 1 in tests."),
        "{all}"
    );
    assert!(!all.contains("must"), "{all}");
}

/// Two lists of types that begin alike would be cut to the same text.
#[test]
fn of_the_types_only_those_are_named_that_the_other_one_does_not_have() {
    let with = |name: &str, types: &str| format!("pub fn {name}(cents: i64, {types}) -> String {{{PRICE_RS}}}\n");
    let long = "a: &AccountOfTheCustomer, b: &BasketOfTheCustomer, c: &CatalogOfTheShop";
    let repo = repo(&[
        ("src/price.rs", &with("price", &format!("{long}, d: &CatalogOfTheShop"))),
        ("src/receipt.rs", &with("show", &format!("{long}, d: &Screen"))),
    ]);
    let asked = Asked::Under("src/receipt.rs".to_string());
    let text = render(&repo.report(&asked), &asked);
    assert!(
        text.contains("the types in the signature: `Screen` / nothing\n"),
        "{text}"
    );
}

#[test]
fn places_that_differ_are_said_in_words_that_fit() {
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        ("shop/tickets.py", TICKET),
    ]);
    let asked = Asked::Under("shop/tickets.py".to_string());
    let mut report = repo.report(&asked);
    let place = |new: &str, old: &str| Difference {
        new: new.to_string(),
        old: old.to_string(),
    };
    report.pairs[0].differences = Differences {
        places: 3,
        differ_in: vec![place("left", "left"), place("", "right")],
        types: None,
    };
    let text = render(&report, &asked);
    let differ = "they differ in: `left`, which is another variable there; nothing / `right`; 1 more place\n";
    assert!(text.contains(differ), "{text}");
}

/// Uses found by the name alone are counted apart from certain ones, and a
/// function that the new place cannot use says why.
#[test]
fn the_users_and_the_reach_of_the_old_one_are_said_as_they_are() {
    let repo = repo(&[
        ("shop/filler.py", &filler()),
        ("shop/labels.py", LABEL),
        ("shop/tickets.py", TICKET),
    ]);
    let asked = Asked::Under("shop/tickets.py".to_string());
    let mut report = repo.report(&asked);
    let mut said = Vec::new();
    for (sure, perhaps, apart) in [
        (0, 0, None),
        (0, 2, None),
        (1, 0, None),
        (3, 1, Some(Apart::OtherPackage)),
    ] {
        let pair = &mut report.pairs[0].same;
        (pair.old_used_by_files, pair.old_perhaps_used_by_files) = (sure, perhaps);
        pair.apart = apart;
        let text = render(&report, &asked);
        let line = text.lines().find(|l| l.contains("shelf_label (")).unwrap();
        said.push(line.split_once("), ").unwrap().1.to_string());
    }
    assert_eq!(
        said,
        [
            "no other file is known to use it",
            "no other file surely uses it, 2 files perhaps",
            "used by 1 other file",
            "used by 3 other files, perhaps by 1 more, the old one is in another package, which the package of the new one depends on",
        ]
    );
}

#[test]
fn a_file_with_many_copies_is_one_line() {
    let many = |from: usize| -> String {
        (0..3)
            .map(|n| {
                LABEL
                    .replace("shelf_label", &format!("label_{}", from + n))
                    .replace("3]", &format!("{n}77]"))
            })
            .collect()
    };
    let repo = repo(&[("shop/a.py", &many(0)), ("shop/b.py", &many(10))]);
    let asked = Asked::Under("shop/b.py".to_string());
    let report = repo.report(&asked);
    assert_eq!(report.pairs.len(), 3);
    let text = render(&report, &asked);
    assert!(
        text.starts_with("shop/b.py repeats shop/a.py: 3 functions have the same code\n\n3 pairs found."),
        "{text}"
    );
}

#[test]
fn the_closest_tables_of_a_version_are_candidates() {
    let books = "CREATE TABLE books (id int, title text, author text, shelf text);\n";
    let loans = "CREATE TABLE loans (id int, reader text, due date);\n";
    let repo = repo(&[("db/books.sql", books), ("db/loans.sql", loans)]);
    let new = "CREATE TABLE volumes (id int, title text, author text, pages int);\n";
    let file = |text: &str, before: Option<&str>| NewFile {
        path: "db/new.sql".to_string(),
        text: text.to_string(),
        before: before.map(str::to_string),
    };
    let found = nearest_tables(&repo.store, &[file(new, None)], 3).unwrap();
    let [candidate] = found.as_slice() else {
        panic!("{found:?}")
    };
    let near: Vec<&str> = candidate.near.iter().map(|(t, _, _)| t.name.as_str()).collect();
    assert_eq!((candidate.new.name.as_str(), near), ("volumes", vec!["books"]));
    // A table that was there, in this file or in another one, is not new.
    assert_eq!(nearest_tables(&repo.store, &[file(new, Some(new))], 3).unwrap(), []);
    assert_eq!(nearest_tables(&repo.store, &[file(books, None)], 3).unwrap(), []);
}
