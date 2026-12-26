//! A field, a member of an enum and a column are no symbols. Their names lead to the type or the
//! table that has them: in a question, and at the start of a request.
use argus_core::{fact, FactSite};
use argus_retrieve::ask::{ask, render_answer, AskOptions};
use argus_retrieve::{evidence_pack, find_seeds, index_repo, IndexOptions, PackOptions, SeedOptions};
use argus_store::{GraphStore, Store};
use std::path::{Path, PathBuf};

const TYPES: &str = "\
export enum OrderStatus {
  Open = \"open\",
  Paid = \"paid\",
}

export interface Order {
  id: string;
  totalCents: number;
  status: OrderStatus;
}

export interface Invoice {
  id: string;
  status: OrderStatus;
}
";

const SCHEMA: &str = "\
CREATE TABLE invoices (
    id BIGINT PRIMARY KEY,
    due_on DATE NOT NULL
);
";

const MODELS: &str = "\
from sqlalchemy import Column, Integer, String


class Shipment(Base):
    __tablename__ = \"shipments\"
    id = Column(Integer, primary_key=True)
    tracking_code = Column(String)


def send_shipment(shipment):
    return shipment
";

fn shop() -> (tempfile::TempDir, PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    write(&root, "web/types.ts", TYPES);
    write(&root, "db/schema.sql", SCHEMA);
    write(&root, "shop/models.py", MODELS);
    write(
        &root,
        "client/types.gen.ts",
        "export interface OrderOut {\n  totalCents: number;\n  etag: string;\n  buyerMail: string;\n}\n",
    );
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, root, store)
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn answer(store: &Store, root: &Path, question: &str) -> String {
    let options = AskOptions {
        root: Some(root.to_path_buf()),
        time: std::time::Duration::from_secs(60),
        ..AskOptions::default()
    };
    render_answer(&ask(store, question, &options).unwrap())
}

/// The names of the symbols a request starts from.
fn starts(store: &Store, task: &str) -> Vec<String> {
    let seeds = find_seeds(store, task, &SeedOptions::default()).unwrap();
    seeds.into_iter().map(|s| s.hit.name).collect()
}

#[test]
fn a_question_for_a_field_gives_its_type_and_its_line() {
    let (_dir, root, store) = shop();
    let text = answer(&store, &root, "where is totalCents");
    let own = "  totalCents, a field of interface Order  web/types.ts:8\n";
    let made = "  totalCents, a field of interface OrderOut  [generated]  client/types.gen.ts:2\n";
    assert!(text.contains(&format!("{own}{made}")), "{text}");
    for (question, says) in [
        (
            "where is OrderStatus.Paid",
            "`Paid` is a member of enum `OrderStatus`, in web/types.ts:3.",
        ),
        (
            "where is Order.totalCents",
            "`totalCents` is a field of interface `Order`, in web/types.ts:8.",
        ),
        (
            "where is parcel.tracking_code",
            "`tracking_code` is a field of class `Shipment`, in shop/models.py:7.",
        ),
        (
            "where is due_on",
            "`due_on` is a column of table `invoices`, in db/schema.sql:3.",
        ),
        (
            "where is tracking_code",
            "`tracking_code` is a field of class `Shipment`, in shop/models.py:7.",
        ),
    ] {
        let text = answer(&store, &root, question);
        assert!(text.starts_with(says), "{question}: {text}");
    }
}

#[test]
fn other_questions_about_a_field_say_what_to_ask_about() {
    let (_dir, root, store) = shop();
    let text = answer(&store, &root, "who uses due_on");
    assert!(
        text.starts_with(
            "`due_on` is a column of table `invoices` (db/schema.sql:3). The graph does not know who uses a single \
             field or column, so ask about `invoices`."
        ),
        "{text}"
    );
    for question in [
        "where is refund_reason",
        "where is function totalCents",
        "where is types.json",
        "where is Shipment.totalCents",
    ] {
        let text = answer(&store, &root, question);
        assert!(!text.contains("Defined in"), "{question}: {text}");
    }
}

#[test]
fn a_request_with_a_field_starts_at_its_type() {
    let (_dir, _root, store) = shop();
    assert_eq!(starts(&store, "rename totalCents to amountCents"), ["Order"]);
    assert_eq!(starts(&store, "rename due_on to payable_until"), ["table invoices"]);
    assert_eq!(starts(&store, "make tracking_code optional"), ["Shipment"]);
    assert_eq!(starts(&store, "drop OrderStatus.Paid"), ["OrderStatus"]);
    // Only the client has it.
    assert_eq!(starts(&store, "add a buyerMail"), ["OrderOut"]);
    let pack = evidence_pack(&store, "rename totalCents to amountCents", &PackOptions::default()).unwrap();
    assert!(pack.text.contains("  totalCents: number;"), "{}", pack.text);
}

#[test]
fn a_named_function_comes_first_and_a_plain_word_starts_no_type() {
    let (_dir, _root, store) = shop();
    assert_eq!(
        starts(&store, "send_shipment must check due_on and totalCents")[0],
        "send_shipment"
    );
    for task in ["show the etag", "fix order.json", "read web/etag"] {
        assert!(!starts(&store, task).contains(&"OrderOut".to_string()), "{task}");
    }
    assert_eq!(starts(&store, "show the `etag`"), ["OrderOut"]);
}

#[test]
fn a_test_that_is_called_like_a_column_does_not_hide_it() {
    let (_dir, root, store) = shop();
    write(
        &root,
        "tests/test_invoices.py",
        "import pytest\n\n\n@pytest.fixture\ndef due_on():\n    return 1\n",
    );
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert_eq!(starts(&store, "rename due_on to payable_until")[0], "table invoices");
    assert_eq!(starts(&store, "the test needs another due_on")[0], "due_on");
    let text = answer(&store, &root, "where is due_on");
    assert!(
        text.starts_with("`due_on` is defined in tests/test_invoices.py:4 (function)."),
        "{text}"
    );
    assert!(
        text.contains("`due_on` is also a column of table `invoices` (db/schema.sql:3)."),
        "{text}"
    );
}

#[test]
fn a_name_that_many_types_have_starts_none_of_them() {
    let (_dir, root, store) = shop();
    let many: String = (0..6)
        .map(|n| format!("class Row{n}:\n    created_at: int\n\n\n"))
        .collect();
    write(&root, "shop/rows.py", &many);
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert_eq!(starts(&store, "rename created_at"), [""; 0]);
    let text = answer(&store, &root, "where is created_at");
    assert!(
        text.starts_with("`created_at` is in 6 types and tables: shop/rows.py:2, "),
        "{text}"
    );
}

#[test]
fn the_members_of_a_changed_file_are_those_of_a_graph_made_from_nothing() {
    let (dir, root, store) = shop();
    write(&root, "web/types.ts", &TYPES.replace("totalCents", "amountCents"));
    std::fs::remove_file(root.join("shop/models.py")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    let members = |store: &Store| -> Vec<FactSite> { store.facts_of_kind(fact::MEMBERS).unwrap() };
    let at_once = Store::open(&dir.path().join("at-once.lbug")).unwrap();
    index_repo(&at_once, &root, &IndexOptions::default()).unwrap();
    assert_eq!(members(&store), members(&at_once));
    let names: Vec<String> = members(&store).into_iter().map(|f| f.key).collect();
    assert_eq!(
        names,
        [
            "totalCents etag buyerMail",
            "Open Paid",
            "id amountCents status",
            "id status"
        ]
    );
}
