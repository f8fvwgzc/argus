//! What a pack says is there already: the components of a package and the
//! shared parts that a request names, from files that were indexed.
use argus_retrieve::{evidence_pack, index_repo, IndexOptions, PackOptions};
use argus_store::Store;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

/// The section, without its heading and its last line, of a pack with one
/// starting point: what the pack shows in full is not told here again.
fn section(store: &Store, request: &str) -> Vec<String> {
    let options = PackOptions {
        max_seeds: 1,
        ..PackOptions::default()
    };
    let text = evidence_pack(store, request, &options).unwrap().text;
    let Some((_, rest)) = text.split_once("## Already there\n") else {
        return Vec::new();
    };
    let lines = rest
        .lines()
        .take_while(|l| !l.is_empty() && !l.starts_with("Use or extend"));
    lines.map(str::to_string).collect()
}

/// Two apps, one of them with components of its own and of a package.
fn apps() -> (tempfile::TempDir, Store) {
    let page = |name: &str, from: &str, parts: &[&str]| {
        let shown: Vec<String> = parts.iter().map(|p| format!("<{p} />")).collect();
        format!(
            "import {{ {} }} from \"{from}\";\nexport function {name}() {{\n  return <main>{}</main>;\n}}\n",
            parts.join(", "),
            shown.join("")
        )
    };
    let part = |name: &str| format!("export function {name}() {{\n  return <div />;\n}}\n");
    let files: Vec<(&str, String)> = vec![
        ("web/package.json", "{ \"name\": \"web\" }".to_string()),
        ("web/ui/button.tsx", part("Button")),
        (
            "web/ui/dialog.tsx",
            format!("{}{}", part("Dialog"), part("DialogTitle")),
        ),
        ("web/ui/spinner.tsx", part("Spinner")),
        ("web/ui/alone.tsx", part("Alone")),
        (
            "web/ui/index.ts",
            "export * from \"./button\";\nexport * from \"./dialog\";\nexport * from \"./spinner\";\nexport * from \"./alone\";\n"
                .to_string(),
        ),
        (
            "web/lib/price.ts",
            "export function formatPrice(n: number) {\n  return n.toFixed(2);\n}\n".to_string(),
        ),
        (
            "web/lib/cart.ts",
            "import { formatPrice } from \"./price\";\nexport const cartTotal = () => formatPrice(1);\n".to_string(),
        ),
        (
            "web/lib/bill.ts",
            "import { formatPrice } from \"./price\";\nexport const billTotal = () => formatPrice(2);\n".to_string(),
        ),
        (
            "web/pages/orders.tsx",
            page("Orders", "../ui", &["Button", "Dialog", "DialogTitle", "Spinner"]),
        ),
        ("web/pages/accounts.tsx", page("Accounts", "../ui", &["Button", "Dialog", "Spinner"])),
        ("web/pages/billing.tsx", page("Billing", "../ui", &["Button", "Alone"])),
        ("web/pages/billing.test.tsx", page("BillingTest", "../ui", &["Alone"])),
        ("admin/package.json", "{ \"name\": \"admin\" }".to_string()),
        ("admin/chart.tsx", part("Chart")),
        ("admin/one.tsx", page("One", "./chart", &["Chart"])),
        ("admin/two.tsx", page("Two", "./chart", &["Chart"])),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, text.as_str())).collect();
    indexed(&files)
}

#[test]
fn a_request_for_a_page_gets_the_components_its_package_shares() {
    let (_dir, store) = apps();
    // `Alone` is used by one file and a test, `DialogTitle` comes with `Dialog`,
    // and `Chart` is of the other app.
    assert_eq!(
        section(&store, "add a popup to the page of the accounts that asks before one is removed"),
        ["Shared components, each with the number of files that use it: Button 3, Dialog 2, Spinner 2. Most are in web/ui."]
    );
}

/// A project with four components in `ui`, and the pages that show them.
fn project(package: &str, ending: &str, page: impl Fn(&[&str]) -> String) -> (tempfile::TempDir, Store) {
    let mut files = vec![("package.json".to_string(), package.to_string())];
    for name in ["BaseButton", "BaseDialog", "BaseSpinner", "BaseAlone"] {
        files.push((
            format!("components/{name}.{ending}"),
            "<template><slot /></template>\n".to_string(),
        ));
    }
    for (name, parts) in [
        ("orders", ["BaseButton", "BaseDialog", "BaseSpinner"].as_slice()),
        ("accounts", &["BaseButton", "BaseDialog", "BaseSpinner"]),
        ("billing", &["BaseButton", "BaseAlone"]),
    ] {
        files.push((format!("pages/{name}.{ending}"), page(parts)));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    indexed(&files)
}

fn shown(parts: &[&str]) -> String {
    parts.iter().map(|p| format!("<{p} />")).collect()
}

#[test]
fn the_components_of_vue_svelte_and_astro_are_told_like_those_of_react() {
    let imports = |parts: &[&str], ending: &str| -> String {
        let of = |p: &&str| format!("import {p} from \"../components/{p}.{ending}\";\n");
        parts.iter().map(of).collect()
    };
    let vue = |parts: &[&str]| {
        let (imports, shown) = (imports(parts, "vue"), shown(parts));
        format!("<script setup>\n{imports}</script>\n\n<template><main>{shown}</main></template>\n")
    };
    let svelte = |parts: &[&str]| format!("<script>\n{}</script>\n\n{}\n", imports(parts, "svelte"), shown(parts));
    let astro = |parts: &[&str]| format!("---\n{}---\n\n{}\n", imports(parts, "astro"), shown(parts));
    for (_dir, store) in [
        project("{ \"dependencies\": { \"vue\": \"3\" } }", "vue", vue),
        project("{ \"dependencies\": { \"svelte\": \"5\" } }", "svelte", svelte),
        project("{ \"dependencies\": { \"astro\": \"5\" } }", "astro", astro),
    ] {
        assert_eq!(
            section(&store, "add a popup to the page of the accounts that asks before one is removed"),
            ["Shared components, each with the number of files that use it: BaseButton 3, BaseDialog 2, BaseSpinner 2. \
              Most are in components."]
        );
    }
}

#[test]
fn a_component_that_needs_no_import_is_told_with_its_likely_users() {
    let page = |parts: &[&str]| format!("<template><main>{}</main></template>\n", shown(parts));
    let (_dir, store) = project("{ \"dependencies\": { \"nuxt\": \"3\" } }", "vue", page);
    assert_eq!(
        section(&store, "add a base dialog to the page of the bills"),
        [
            "Shared parts this request names: BaseDialog (components/BaseDialog.vue:1, most likely used in 2 files)",
            "Shared components, each with the number of files that most likely use it: BaseButton 3, BaseSpinner 2. \
             Most are in components.",
        ]
    );
}

#[test]
fn a_component_of_nuxt_is_told_by_the_name_that_a_template_has_for_it() {
    let component = "<template><slot /></template>\n";
    let page = "<template><MediaCard><BaseButton /></MediaCard><LazyMediaList /><Plain /></template>\n";
    let (_dir, store) = indexed(&[
        ("package.json", "{ \"dependencies\": { \"nuxt\": \"3\" } }"),
        ("components/media/Card.vue", component),
        ("components/media/List.vue", component),
        ("components/base/BaseButton.vue", component),
        // Settings can say that the folders do not count.
        ("components/other/Plain.vue", component),
        ("pages/index.vue", page),
        ("pages/shop.vue", page),
    ]);
    assert_eq!(
        section(&store, "add a page for the opening hours"),
        [
            "Shared components, each with the number of files that most likely use it: BaseButton 2, MediaCard 2, \
             MediaList 2, Plain 2."
        ]
    );
}

#[test]
fn a_request_for_a_hook_finds_it_without_its_use() {
    let page = |name: &str| {
        format!("import {{ useBank }} from \"../lib/bank\";\nexport function {name}() {{\n  return useBank();\n}}\n")
    };
    let (_dir, store) = indexed(&[
        ("web/package.json", "{ \"name\": \"web\" }"),
        ("web/lib/bank.ts", "export function useBank() {\n  return 1;\n}\n"),
        ("web/pages/one.ts", &page("one")),
        ("web/pages/two.ts", &page("two")),
        ("web/pages/three.ts", "export function three() {\n  return 3;\n}\n"),
        ("api/pyproject.toml", "[project]\nname = \"api\"\n"),
        ("api/bank.py", "def current_bank(call):\n    return call.bank\n"),
    ]);
    // The second one starts at a function of the server.
    for request in [
        "add a hook to `three` that gives the current bank",
        "add a hook that gives the current bank",
    ] {
        assert_eq!(
            section(&store, request),
            ["Shared parts this request names: useBank (web/lib/bank.ts:1, used in 2 files)"],
            "{request}"
        );
    }
    // One word is not enough when the request speaks of no hook.
    let none: [&str; 0] = [];
    assert_eq!(section(&store, "add the name of the bank to `three`"), none);
}

#[test]
fn a_part_that_the_request_names_is_told_with_its_place() {
    let (_dir, store) = apps();
    assert_eq!(
        section(&store, "`Billing` needs a dialog on its page"),
        [
            "Shared parts this request names: Dialog (web/ui/dialog.tsx:1, used in 2 files)",
            "Shared components, each with the number of files that use it: Button 3, Spinner 2. Most are in web/ui.",
        ]
    );
    // What somebody does is no name of a part, though one of a component.
    assert_eq!(
        section(&store, "`Billing` is a page where the user can dialog with the support"),
        ["Shared components, each with the number of files that use it: Button 3, Dialog 2, Spinner 2. Most are in web/ui."]
    );
    assert_eq!(
        section(&store, "add the currency where `cartTotal` has to format the price"),
        ["Shared parts this request names: formatPrice (web/lib/price.ts:1, used in 2 files)"]
    );
}

#[test]
fn a_shared_schema_that_the_request_names_is_told_too() {
    let uses = |name: &str| {
        format!("import {{ orderSchema, orderLimit }} from \"./schema\";\nexport const {name} = (body: unknown) => orderSchema.parse(body) && orderLimit;\n")
    };
    let (_dir, store) = indexed(&[
        (
            "shop/schema.ts",
            "import { z } from \"zod\";\nexport const orderSchema = z.object({ id: z.string() });\nexport const orderLimit = 5;\n",
        ),
        ("shop/create.ts", &uses("createOrder")),
        ("shop/change.ts", &uses("changeOrder")),
        ("shop/mail.ts", "export function sendMail(to: string) { return to; }\n"),
    ]);
    assert_eq!(
        section(&store, "add the discount to the schema of an order and to `sendMail`"),
        ["Shared parts this request names: orderSchema (shop/schema.ts:2, used in 2 files)"]
    );
}

#[test]
fn who_only_asks_or_works_elsewhere_gets_no_list() {
    let (_dir, store) = apps();
    for request in [
        "how does the billing page work",
        "make cartTotal round to two digits",
        "thanks, go on",
    ] {
        assert_eq!(section(&store, request), [""; 0], "{request}");
    }
}
