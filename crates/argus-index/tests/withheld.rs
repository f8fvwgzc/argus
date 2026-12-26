//! The values of configuration files, and keys that are written in code, are in nothing
//! that a file gives to the graph.
use argus_core::{kind, ParsedFile};
use argus_index::{parse_file, NOT_SHOWN};

fn parsed(path: &str, text: &str) -> ParsedFile {
    parse_file(path, "shop", text.as_bytes(), "hash").unwrap().unwrap()
}

/// The names and the lines of the sections of a document.
fn sections(file: &ParsedFile) -> Vec<(&str, i64, i64)> {
    let of_kind = file.symbols.iter().filter(|s| s.kind == kind::SECTION);
    of_kind.map(|s| (s.name.as_str(), s.start_line, s.end_line)).collect()
}

#[test]
fn a_document_keeps_its_keys_and_lines_but_no_value() {
    let yaml = "# NOTE: password=hunter2\nserver:\n  port: 8080\nshop:\n  password: |\n    hunter2\n    hunter2\n  owner: hunter2\n";
    let file = parsed("src/application.yml", yaml);
    assert!(!format!("{file:?}").contains("hunter2"), "{file:?}");
    assert_eq!(sections(&file), [("server", 2, 3), ("shop", 4, 8)]);
    let shop = file.symbols.iter().find(|s| s.name == "shop").unwrap();
    assert_eq!(
        shop.body,
        format!("shop:\n  password: |\n    {NOT_SHOWN}\n\n  owner: {NOT_SHOWN}")
    );
    let note = file
        .facts
        .iter()
        .find(|f| f.kind == argus_core::fact::RATIONALE)
        .unwrap();
    assert_eq!(note.key, format!("NOTE: password={NOT_SHOWN}"));
}

#[test]
fn the_values_of_a_list_are_no_sections() {
    let toml = "[tokens]\nallowed = [\n[\"hunter2\"],\n[\"hunter3\", \"a\"],\n]\n[[shop.users]]\nname = \"dev\"\n";
    let file = parsed("config/shop.toml", toml);
    assert!(!format!("{file:?}").contains("hunter"), "{file:?}");
    assert_eq!(sections(&file), [("tokens", 1, 5), ("shop.users", 6, 7)]);
}

/// Of a file that is only data the first lines are kept, and they hold values too.
#[test]
fn a_very_large_file_shows_no_value_either() {
    let rows = "  \"row\": \"some text of a row\",\n".repeat(30_000);
    let json = format!("{{\n  \"password\": \"hunter2\",\n{rows}  \"last\": 1\n}}\n");
    let file = parsed("data/shop.json", &json);
    assert!(!format!("{file:?}").contains("hunter2"));
    let document = file.symbols.iter().find(|s| s.kind == kind::DOCUMENT).unwrap();
    assert_eq!(document.end_line, 30_004);
    assert!(document
        .body
        .starts_with(&format!("{{\n  \"password\": \"{NOT_SHOWN}\",\n  \"row\"")));
}

/// Names of packages come from the file as it is.
#[test]
fn the_facts_of_a_package_stay() {
    let json = "{\n  \"name\": \"@shop/token\",\n  \"dependencies\": { \"password-hash\": \"^1.2.3\" }\n}\n";
    let file = parsed("web/package.json", json);
    let facts = format!("{:?}", file.facts);
    assert!(
        facts.contains("@shop/token") && facts.contains("password-hash"),
        "{facts}"
    );
    let name = file.symbols.iter().find(|s| s.name == "name").unwrap();
    assert_eq!(name.body, "  \"name\": \"@shop/token\",");
}

#[test]
fn a_key_that_is_written_in_code_is_in_no_symbol_and_no_fact() {
    // In two parts, so that no one takes this file for a leak.
    let key = ["sk_", "live_9hK2mVt9LpW4cZb48XsQ7xR2"].concat();
    let python = format!(
        "# WHY: the old key {key} is gone\nKEY = \"{key}\"\n\ndef charge(cents, key=\"{key}\"):\n    \"\"\"Pays with {key}.\"\"\"\n    return pay(\"{key}\", cents)\n"
    );
    let typescript =
        format!("export const charge = (key = \"{key}\") => fetch(\"/pay\", {{ headers: {{ key: \"{key}\" }} }});\n");
    let go = format!("package shop\n\n// Charge pays with {key}.\nfunc Charge() string {{ return \"{key}\" }}\n");
    for (path, text) in [("shop/pay.py", python), ("web/pay.ts", typescript), ("shop/pay.go", go)] {
        let file = parsed(path, &text);
        let all = format!("{file:?}");
        assert!(!all.contains(&key[8..]), "{path}: {all}");
        let charge = file
            .symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("charge"))
            .unwrap();
        assert!(charge.body.contains(NOT_SHOWN), "{path}: {}", charge.body);
    }
}
