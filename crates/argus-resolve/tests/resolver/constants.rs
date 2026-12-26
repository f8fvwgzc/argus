//! Constants that other files can import. The source has to say which one is meant.

use crate::support::{edges_from, expect, run, Repo};
use argus_core::{fact, kind, EdgeType};

fn shop() -> (Repo, String, String) {
    let mut r = Repo::new();
    r.file("src/cart.ts", "");
    r.file("src/page.ts", "");
    let limits = r.def("src/cart.ts", "limits", kind::CONSTANT);
    let page = r.function("src/page.ts", "page");
    (r, limits, page)
}

#[test]
fn an_import_leads_to_a_constant() {
    let (mut r, limits, page) = shop();
    r.import("src/page.ts", "./cart", "limits", "limits");
    r.fact(&page, fact::REFERENCE, "limits", "", 3, true);
    r.call(&page, "", "limits", 4);
    let res = run(&r);
    expect(&res, EdgeType::References, &page, &limits, "static", 0.90);
    expect(&res, EdgeType::Calls, &page, &limits, "static", 0.90);
}

#[test]
fn a_constant_is_never_found_by_its_name_alone() {
    let (mut r, _, page) = shop();
    r.fact(&page, fact::REFERENCE, "limits", "", 3, true);
    r.call(&page, "", "limits", 4);
    r.call(&page, "shop", "limits", 5);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::References, &page).is_empty());
    assert!(edges_from(&res, EdgeType::Calls, &page).is_empty());
}

#[test]
fn a_constant_does_not_make_the_name_of_a_function_doubtful() {
    let (mut r, _, page) = shop();
    r.file("src/rules.ts", "");
    let rules = r.function("src/rules.ts", "limits");
    r.call(&page, "", "limits", 4);
    expect(&run(&r), EdgeType::Calls, &page, &rules, "inferred", 0.50);
}
