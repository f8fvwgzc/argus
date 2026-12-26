//! Which file an import of TypeScript or JavaScript leads to, by what the settings
//! of the project say, and how sure that is.

use crate::support::{edges_from, expect, run, Repo};
use argus_core::{file_id, modules, EdgeType};

const PATH: &str = modules::PATH;
const BASE: &str = modules::BASE;
const EXTENDS: &str = modules::EXTENDS;
const PARTS: &str = modules::PARTS;
const BUILT: &str = modules::BUILT;
const PACKAGE: &str = modules::PACKAGE;
const EXPORT: &str = modules::EXPORT;
const MAIN: &str = modules::MAIN;
const OWN: &str = modules::OWN;
const USES: &str = modules::USES;
const LINKED: &str = modules::LINKED;
const WORKSPACE: &str = modules::WORKSPACE;

fn with(files: &[&str]) -> Repo {
    let mut r = Repo::new();
    for path in files {
        r.file(path, "");
    }
    r
}

/// The file that an import written in `from` leads to, and how sure it is.
fn leads(r: &Repo, from: &str, specifier: &str) -> String {
    let mut one = Repo::new();
    one.input = r.input.clone();
    one.import(from, specifier, "", "");
    let res = run(&one);
    let edges = edges_from(&res, EdgeType::Imports, &file_id(from));
    let path = |id: &str| {
        one.input
            .files
            .iter()
            .find(|f| f.id == id)
            .expect("a file")
            .path
            .clone()
    };
    let found: Vec<String> = edges.iter().map(|e| format!("{} {}", e.method, path(&e.to))).collect();
    found.join(", ")
}

#[test]
fn the_paths_of_a_tsconfig_lead_to_files() {
    let mut r = with(&[
        "web/src/app.ts",
        "web/src/card.tsx",
        "web/src/both.ts",
        "web/gen/both.ts",
        "web/gen/api.ts",
        "web/kit/button.tsx",
        "web/src/form/index.ts",
        "web/env.ts",
        "web/plain.ts",
    ]);
    r.setting("web/tsconfig.json", PATH, "@/*", &["./gen/*", "./src/*"]);
    r.setting("web/tsconfig.json", PATH, "@/kit/*", &["./kit/*"]);
    r.setting("web/tsconfig.json", PATH, "@/env", &["./env"]);
    r.setting("web/tsconfig.json", PATH, "nowhere/*", &["./no/*"]);
    r.setting("web/tsconfig.json", BASE, "", &["."]);
    let leads = |specifier| leads(&r, "web/src/app.ts", specifier);
    assert_eq!(leads("@/card"), "static web/src/card.tsx");
    // The places are tried in the order they are written.
    assert_eq!(leads("@/both"), "static web/gen/both.ts");
    assert_eq!(leads("@/api"), "static web/gen/api.ts");
    // The longest beginning is the one that counts, and a whole name before it.
    assert_eq!(leads("@/kit/button"), "static web/kit/button.tsx");
    assert_eq!(leads("@/env"), "static web/env.ts");
    assert_eq!(leads("@/form"), "static web/src/form/index.ts");
    assert_eq!(leads("@/missing"), "");
    // From the `baseUrl`, unless one of the paths fits.
    assert_eq!(leads("src/card"), "static web/src/card.tsx");
    assert_eq!(leads("nowhere/plain"), "");
    assert_eq!(leads("react"), "");
}

#[test]
fn settings_hold_for_the_files_below_them() {
    let mut r = with(&["web/src/app.ts", "web/src/card.ts", "lib/card.ts", "tools/run.ts"]);
    r.setting("tsconfig.json", PATH, "@/*", &["./lib/*"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "static lib/card.ts");
    r.setting("web/tsconfig.json", PATH, "@/*", &["./src/*"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "static web/src/card.ts");
    assert_eq!(leads(&r, "tools/run.ts", "@/card"), "static lib/card.ts");
    // The compiler does not read the ones further out.
    r.setting("tsconfig.json", PATH, "lib/*", &["./lib/*"]);
    assert_eq!(leads(&r, "web/src/app.ts", "lib/card"), "inferred lib/card.ts");
    // A file of settings that says nothing about names is still the nearest one.
    let mut r = with(&["web/src/app.ts", "lib/card.ts", "web/jsconfig.json"]);
    r.setting("tsconfig.json", PATH, "@/*", &["./lib/*"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "inferred lib/card.ts");
}

#[test]
fn settings_that_extend_others_have_what_those_say() {
    let mut r = with(&[
        "apps/web/src/app.ts",
        "apps/web/src/card.ts",
        "packages/ui/src/index.ts",
        "tooling/package.json",
    ]);
    r.setting("tsconfig.base.json", BASE, "", &["."]);
    r.setting("tsconfig.base.json", PATH, "@shop/*", &["packages/*/src"]);
    r.setting("apps/web/tsconfig.json", EXTENDS, "", &["../../tsconfig.base"]);
    let from = "apps/web/src/app.ts";
    assert_eq!(leads(&r, from, "@shop/ui"), "static packages/ui/src/index.ts");
    // Its own `baseUrl` is the one that all the paths are seen from.
    r.setting("apps/web/tsconfig.json", BASE, "", &["../.."]);
    assert_eq!(leads(&r, from, "@shop/ui"), "static packages/ui/src/index.ts");
    assert_eq!(leads(&r, from, "apps/web/src/card"), "static apps/web/src/card.ts");
    // Its own paths take the place of all the others.
    r.setting("apps/web/tsconfig.json", PATH, "@/*", &["apps/web/src/*"]);
    assert_eq!(leads(&r, from, "@/card"), "static apps/web/src/card.ts");
    assert_eq!(leads(&r, from, "@shop/ui"), "");
    // Also with none in them.
    let mut r = with(&["web/app.ts", "web/lib/card.ts"]);
    r.setting("base.json", PATH, "lib/*", &["./web/lib/*"]);
    r.setting("web/tsconfig.json", EXTENDS, "", &["../base.json"]);
    assert_eq!(leads(&r, "web/app.ts", "lib/card"), "static web/lib/card.ts");
    r.setting("web/tsconfig.json", PATH, "", &[]);
    assert_eq!(leads(&r, "web/app.ts", "lib/card"), "");
}

#[test]
fn settings_can_extend_those_of_a_package() {
    let mut r = with(&["web/src/app.ts", "web/src/card.ts"]);
    r.setting("tooling/ts/package.json", PACKAGE, "", &["@shop/tsconfig"]);
    r.setting("tooling/ts/next.json", PATH, "@/*", &["${configDir}/src/*"]);
    r.setting("web/tsconfig.json", EXTENDS, "", &["@shop/tsconfig/next.json"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "static web/src/card.ts");
    // The last of several has the last word.
    r.setting("web/other.json", PATH, "@/*", &["./no/*"]);
    r.setting(
        "web/tsconfig.json",
        EXTENDS,
        "",
        &["./other.json", "@shop/tsconfig/next"],
    );
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "static web/src/card.ts");
    r.setting(
        "web/tsconfig.json",
        EXTENDS,
        "",
        &["@shop/tsconfig/next", "./other.json"],
    );
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "");
    // Files that extend each other come to an end.
    r.setting("web/other.json", EXTENDS, "", &["./tsconfig.json"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "");
}

#[test]
fn settings_can_be_made_of_several_projects() {
    let mut r = with(&["web/src/app.ts", "web/src/card.ts", "web/no/card.ts", "api/src/card.ts"]);
    let app = ["./tsconfig.app.json", "./tsconfig.node.json"];
    r.setting("web/tsconfig.json", PARTS, "", &app);
    r.setting("web/tsconfig.app.json", PATH, "@/*", &["./src/*"]);
    r.setting("web/tsconfig.node.json", BASE, "", &["."]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "static web/src/card.ts");
    // Two that lead to different files say nothing.
    r.setting("web/tsconfig.node.json", PATH, "@/*", &["./no/*"]);
    assert_eq!(leads(&r, "web/src/app.ts", "@/card"), "");
    // One in another folder is another project.
    let mut r = with(&["run.ts", "api/src/card.ts"]);
    r.setting("tsconfig.json", PARTS, "", &["./api"]);
    r.setting("api/tsconfig.json", PATH, "@/*", &["./src/*"]);
    assert_eq!(leads(&r, "run.ts", "@/card"), "inferred api/src/card.ts");
}

#[test]
fn a_package_of_the_workspace_is_imported_by_its_name() {
    let files = [
        "apps/web/src/app.ts",
        "packages/ui/src/index.ts",
        "packages/ui/src/card.tsx",
        "packages/ui/src/form/field.tsx",
        "packages/ui/src/hidden.ts",
    ];
    let mut r = with(&files);
    r.setting(
        "package.json",
        WORKSPACE,
        "",
        &["apps/*", "./packages/**", "!packages/old"],
    );
    r.setting("apps/web/package.json", PACKAGE, "", &["web"]);
    r.setting("packages/ui/package.json", PACKAGE, "", &["@shop/ui"]);
    r.setting("packages/ui/package.json", EXPORT, ".", &["./src/index.ts"]);
    r.setting("packages/ui/package.json", EXPORT, "./*", &["./src/*.tsx"]);
    let from = "apps/web/src/app.ts";
    assert_eq!(leads(&r, from, "@shop/ui"), "static packages/ui/src/index.ts");
    assert_eq!(leads(&r, from, "@shop/ui/card"), "static packages/ui/src/card.tsx");
    assert_eq!(
        leads(&r, from, "@shop/ui/form/field"),
        "static packages/ui/src/form/field.tsx"
    );
    // Not offered, and still most likely this one.
    assert_eq!(leads(&r, from, "@shop/ui/hidden"), "inferred packages/ui/src/hidden.ts");
    assert_eq!(leads(&r, from, "@shop/ui/none"), "");
    assert_eq!(leads(&r, from, "@shop/uikit"), "");
    // A package can use its own name.
    assert_eq!(
        leads(&r, "packages/ui/src/hidden.ts", "@shop/ui/card"),
        "static packages/ui/src/card.tsx"
    );
    // Another of that name, which is no part of the workspace.
    r.file("packages/old/index.ts", "");
    r.setting("packages/old/package.json", PACKAGE, "", &["@shop/ui"]);
    assert_eq!(leads(&r, from, "@shop/ui"), "static packages/ui/src/index.ts");
    // And one that is.
    r.file("packages/new/index.ts", "");
    r.setting("packages/new/package.json", PACKAGE, "", &["@shop/ui"]);
    assert_eq!(leads(&r, from, "@shop/ui"), "");
}

#[test]
fn a_package_outside_of_a_workspace_can_be_an_installed_one() {
    let mut r = with(&[
        "web/app.ts",
        "sdk/index.ts",
        "sdk/lib/client.ts",
        "examples/hello/app.ts",
    ]);
    r.setting("web/package.json", USES, "", &["shop-client", "zod"]);
    r.setting("sdk/package.json", PACKAGE, "", &["shop-client"]);
    assert_eq!(leads(&r, "web/app.ts", "shop-client"), "inferred sdk/index.ts");
    assert_eq!(
        leads(&r, "web/app.ts", "shop-client/lib/client"),
        "inferred sdk/lib/client.ts"
    );
    // `"shop-client": "file:../sdk"`
    r.setting("web/package.json", LINKED, "shop-client", &["../sdk"]);
    assert_eq!(leads(&r, "web/app.ts", "shop-client"), "static sdk/index.ts");
    // One that is only there to show something is not what others import.
    let mut r = with(&["web/app.ts", "examples/hello/index.ts", "examples/hello/app.ts"]);
    r.setting("examples/hello/package.json", PACKAGE, "", &["hello"]);
    assert_eq!(leads(&r, "web/app.ts", "hello"), "");
    assert_eq!(
        leads(&r, "examples/hello/app.ts", "hello"),
        "static examples/hello/index.ts"
    );
}

#[test]
fn what_a_build_makes_leads_to_its_source() {
    let files = ["web/app.ts", "ui/src/index.ts", "ui/src/card.tsx", "ui/code/index.ts"];
    let mut r = with(&files);
    r.setting("package.json", WORKSPACE, "", &["*"]);
    r.setting("web/package.json", PACKAGE, "", &["web"]);
    r.setting("ui/package.json", PACKAGE, "", &["ui"]);
    r.setting(
        "ui/package.json",
        MAIN,
        "",
        &["./dist/index.d.ts", "./dist/esm/index.js"],
    );
    // From how such folders are called.
    assert_eq!(leads(&r, "web/app.ts", "ui"), "inferred ui/src/index.ts");
    assert_eq!(leads(&r, "web/app.ts", "ui/dist/card.js"), "inferred ui/src/card.tsx");
    // The settings say where it is put, but not from which folder.
    r.setting("ui/tsconfig.json", BUILT, "", &["./dist"]);
    assert_eq!(leads(&r, "web/app.ts", "ui"), "inferred ui/src/index.ts");
    r.setting("ui/tsconfig.json", BUILT, "./code", &["./dist/esm"]);
    assert_eq!(leads(&r, "web/app.ts", "ui"), "static ui/code/index.ts");
}

#[test]
fn a_package_without_exports_offers_every_file() {
    let mut r = with(&[
        "web/app.ts",
        "ui/index.js",
        "ui/lib/card.js",
        "ui/src/theme.ts",
        "ui/code/main.ts",
    ]);
    r.setting("package.json", WORKSPACE, "", &["*"]);
    r.setting("web/package.json", PACKAGE, "", &["web"]);
    r.setting("ui/package.json", PACKAGE, "", &["ui"]);
    assert_eq!(leads(&r, "web/app.ts", "ui"), "static ui/index.js");
    assert_eq!(leads(&r, "web/app.ts", "ui/lib/card"), "static ui/lib/card.js");
    assert_eq!(leads(&r, "web/app.ts", "ui/theme"), "inferred ui/src/theme.ts");
    r.setting("ui/package.json", MAIN, "", &["code/main.ts"]);
    assert_eq!(leads(&r, "web/app.ts", "ui"), "static ui/code/main.ts");
    // The folder of a package, by the way to it.
    assert_eq!(leads(&r, "web/app.ts", "../ui"), "static ui/index.js");
}

#[test]
fn a_package_has_names_of_its_own() {
    let mut r = with(&["web/src/app.ts", "web/src/lib/card.ts", "src/lib/card.ts"]);
    r.setting("web/package.json", OWN, "#lib/*", &["./src/lib/*.ts"]);
    assert_eq!(leads(&r, "web/src/app.ts", "#lib/card"), "static web/src/lib/card.ts");
    assert_eq!(leads(&r, "web/src/app.ts", "#app"), "");
    // The compiler knows such names too.
    r.setting("web/tsconfig.json", PATH, "#app", &["./src/app.ts"]);
    assert_eq!(leads(&r, "web/src/lib/card.ts", "#app"), "static web/src/app.ts");
}

#[test]
fn a_habit_is_a_guess() {
    let mut r = with(&["web/src/app.js", "web/src/lib/card.js", "web/package.json"]);
    assert_eq!(
        leads(&r, "web/src/app.js", "@/lib/card"),
        "inferred web/src/lib/card.js"
    );
    assert_eq!(
        leads(&r, "web/src/app.js", "~/lib/card"),
        "inferred web/src/lib/card.js"
    );
    // Another project has the file, and this one has two.
    r.file("lib/card.js", "");
    assert_eq!(
        leads(&r, "web/src/app.js", "@/lib/card"),
        "inferred web/src/lib/card.js"
    );
    r.file("web/lib/card.js", "");
    assert_eq!(leads(&r, "web/src/app.js", "@/lib/card"), "");
    // `$lib` is a rule of SvelteKit.
    let mut r = with(&["web/src/routes/page.ts", "web/src/lib/card.ts", "web/src/lib/index.ts"]);
    assert_eq!(leads(&r, "web/src/routes/page.ts", "$lib/card"), "");
    r.setting("web/package.json", USES, "", &["@sveltejs/kit"]);
    assert_eq!(
        leads(&r, "web/src/routes/page.ts", "$lib/card"),
        "static web/src/lib/card.ts"
    );
    assert_eq!(
        leads(&r, "web/src/routes/page.ts", "$lib"),
        "static web/src/lib/index.ts"
    );
}

#[test]
fn a_file_is_found_by_every_way_to_write_it() {
    let r = with(&[
        "a/app.ts",
        "a/node.mts",
        "a/old.cts",
        "a/view.tsx",
        "a/shapes.d.ts",
        "a/work.ts",
    ]);
    let leads = |specifier| leads(&r, "a/app.ts", specifier);
    assert_eq!(leads("./node.mjs"), "static a/node.mts");
    assert_eq!(leads("./node.mts"), "static a/node.mts");
    assert_eq!(leads("./old.cjs"), "static a/old.cts");
    assert_eq!(leads("./view.js"), "static a/view.tsx");
    assert_eq!(leads("./view.jsx"), "static a/view.tsx");
    assert_eq!(leads("./shapes"), "static a/shapes.d.ts");
    assert_eq!(leads("./work?worker"), "static a/work.ts");
    assert_eq!(leads("../../a/work"), "");
    assert_eq!(leads("/a/work"), "");
    assert_eq!(leads(""), "");
}

/// What a call of an imported name reaches, when one function of that name is in
/// another file of the repository.
fn calls_format_of(r: &mut Repo, module: &str) -> String {
    let input = r.input.clone();
    let own = r.function("web/money.ts", "format");
    let main = r.function("web/app.ts", "main");
    r.import("web/app.ts", module, "format", "format");
    r.call(&main, "", "format", 3);
    let res = run(r);
    let found = edges_from(&res, EdgeType::Calls, &main);
    r.input = input;
    match found.as_slice() {
        [] => "nothing".to_string(),
        [one] if one.to == own => format!("{} {}", one.method, one.confidence),
        _ => "others".to_string(),
    }
}

#[test]
fn a_package_that_is_installed_is_not_one_of_the_repository() {
    let mut r = with(&[
        "web/app.ts",
        "web/money.ts",
        "web/date-fns/readme.ts",
        "web/kit/index.ts",
    ]);
    // A folder of the repository is called like the package.
    assert_eq!(calls_format_of(&mut r, "date-fns"), "inferred 0.5");
    r.setting("package.json", USES, "", &["date-fns", "@types/kit"]);
    assert_eq!(calls_format_of(&mut r, "date-fns"), "nothing");
    assert_eq!(calls_format_of(&mut r, "date-fns/esm"), "nothing");
    assert_eq!(calls_format_of(&mut r, "kit"), "nothing");
    assert_eq!(calls_format_of(&mut r, "node:util"), "nothing");
    assert_eq!(calls_format_of(&mut r, "util"), "nothing");
    assert_eq!(calls_format_of(&mut r, "npm:money@1"), "nothing");
    // It stands in the repository, though the file was not found.
    r.setting("fns/package.json", PACKAGE, "", &["date-fns"]);
    assert_eq!(calls_format_of(&mut r, "date-fns"), "inferred 0.5");
}

#[test]
fn a_name_is_as_sure_as_the_way_to_it() {
    let files = [
        "web/src/app.ts",
        "web/src/kit.ts",
        "web/src/card.ts",
        "ui/src/index.ts",
        "ui/src/card.ts",
    ];
    let mut r = with(&files);
    r.setting("web/package.json", USES, "", &["ui"]);
    r.setting("ui/package.json", PACKAGE, "", &["ui"]);
    let card = r.function("ui/src/card.ts", "openCard");
    let main = r.function("web/src/app.ts", "main");
    // web/src/app.ts -> ./kit -> ui (a guess) -> ./card
    r.import("web/src/app.ts", "./kit", "openIt", "openIt");
    r.import("web/src/kit.ts", "ui", "openCard", "openIt");
    r.import("ui/src/index.ts", "./card", "*", "");
    r.call(&main, "", "openIt", 3);
    expect(&run(&r), EdgeType::Calls, &main, &card, "inferred", 0.60);
    r.setting("web/package.json", LINKED, "ui", &["../ui"]);
    r.setting("ui/package.json", MAIN, "", &["src/index.ts"]);
    expect(&run(&r), EdgeType::Calls, &main, &card, "static", 0.90);
}

#[test]
fn a_module_can_be_handed_on_under_a_name() {
    let mut r = with(&["app.ts", "ui/index.ts", "ui/all.ts", "ui/card.ts"]);
    let card = r.function("ui/card.ts", "openCard");
    let main = r.function("app.ts", "main");
    // `import { cards } from "./ui"`, `export * from "./all"`, `export * as cards from "./card"`
    r.import("app.ts", "./ui", "cards", "cards");
    r.import("ui/index.ts", "./all", "*", "");
    r.import("ui/all.ts", "./card", "*", "cards");
    r.call(&main, "cards", "openCard", 3);
    expect(&run(&r), EdgeType::Calls, &main, &card, "static", 0.90);
}

#[test]
fn files_that_hand_each_other_their_names_come_to_an_end() {
    let mut r = with(&["app.ts", "a.ts", "b.ts", "c.ts"]);
    let c = r.function("c.ts", "openCard");
    let main = r.function("app.ts", "main");
    r.import("app.ts", "./a", "openCard", "openCard");
    r.import("app.ts", "./a", "nothingLikeIt", "nothingLikeIt");
    r.import("a.ts", "./b", "*", "");
    r.import("b.ts", "./a", "*", "");
    r.import("b.ts", "./c", "*", "");
    r.call(&main, "", "openCard", 3);
    r.call(&main, "", "nothingLikeIt", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &c, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::Calls, &main).len(), 1);
}
