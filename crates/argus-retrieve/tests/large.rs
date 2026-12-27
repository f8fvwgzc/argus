//! Questions about projects that have thousands of things of one name, or thousands of parts of
//! one thing. Each of these once held up every other request of the project.

use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

type Files = Vec<(String, String)>;

fn each(n: usize, file: impl Fn(usize) -> (String, String)) -> Files {
    (0..n).map(file).collect()
}

fn indexed(files: &Files) -> (tempfile::TempDir, Store) {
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

fn pack(store: &Store, task: &str) -> String {
    evidence_pack(store, task, &PackOptions::default()).unwrap().text
}

fn impact_of(store: &Store, name: &str) -> Impact {
    let ids: Vec<String> = store.find(name).unwrap().into_iter().map(|h| h.id).collect();
    impact(store, &ids, &WalkOptions::default()).unwrap()
}

/// What `one` takes for one second of `other`. Other work on the machine can get in between, so
/// it is tried again when it is over `most`.
fn is_below<T, O>(most: f64, one: impl Fn() -> T, other: impl Fn() -> O) -> bool {
    fn time<T>(ask: impl Fn() -> T) -> f64 {
        let start = Instant::now();
        let _ = ask();
        start.elapsed().as_secs_f64()
    }
    (0..4).any(|_| time(&one) < most * time(&other))
}

#[test]
fn index_files_that_hand_on_each_other_are_read_once() {
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let n = 14;
        let mut files = each(n, |i| {
            let others = (0..n).filter(|k| *k != i);
            let lines: String = others.map(|k| format!("export * from \"../p{k}\";\n")).collect();
            (format!("src/p{i}/index.ts"), lines)
        });
        files.push((
            "src/p13/link.tsx".into(),
            "export function Link() {\n  return <a />;\n}\n".into(),
        ));
        files[13].1.push_str("export * from \"./link\";\n");
        files.push((
            "src/page.tsx".into(),
            "import { Link as RouterLink } from \"./p0\";\nexport function Page() {\n  return <RouterLink />;\n}\n"
                .into(),
        ));
        let (_dir, store) = indexed(&files);
        let _ = tell.send(pack(&store, "Fix `RouterLink`: it does not keep the scroll position."));
    });
    let text = told.recv_timeout(Duration::from_secs(60)).expect("an answer");
    let says = "- `RouterLink` is another name of `Link` (src/page.tsx).\n";
    assert!(text.contains(says), "{text}");
    assert!(text.contains("src/p13/link.tsx:1-3  function Link\n"), "{text}");
}

#[test]
fn files_with_a_type_of_one_name_are_read_at_once() {
    let n = 1_000;
    let (_dir, store) = indexed(&each(n, |i| {
        let text = format!(
            "interface Props {{\n  title{i}: string;\n}}\nexport function Card{i}(props: Props) {{\n  return props.title{i};\n}}\n"
        );
        (format!("src/c{i}/card.tsx"), text)
    }));
    let one_by_one = || {
        for i in 0..n {
            store.symbols_of_file(&format!("src/c{i}/card.tsx")).unwrap();
        }
    };
    assert!(is_below(
        0.4,
        || pack(&store, "Fix `Props`: a field is missing."),
        one_by_one
    ));
    assert!(is_below(0.4, || impact_of(&store, "Props"), one_by_one));
    let ids: Vec<String> = store.find("Props").unwrap().into_iter().map(|h| h.id).collect();
    let things = store.nodes(&ids).unwrap();
    assert_eq!(things.len(), n);
    assert!(is_below(0.4, || users(&store, &things).unwrap(), one_by_one));
    let of_each = users(&store, &things).unwrap();
    assert!(of_each.iter().all(|u| *u == of_each[0]), "each has the same users");
}

#[test]
fn the_parts_of_a_large_class_are_counted_at_once() {
    let n = 2_000;
    let method = |i: usize| format!("    def step_{i}(self, other):\n        return other.settle()\n\n");
    let methods: String = (0..n).map(method).collect();
    let settled = |name: &str| format!("class {name}:\n    def settle(self):\n        return 1\n");
    let (_dir, store) = indexed(&vec![
        ("shop/client.py".into(), format!("class Client:\n{methods}")),
        ("shop/desk.py".into(), settled("Desk")),
        ("shop/till.py".into(), settled("Till")),
    ]);
    let file = store.symbols_of_file("shop/client.py").unwrap();
    let one_by_one = || file.iter().map(|n| store.unresolved_out(&n.id).unwrap()).sum::<i64>();
    assert_eq!(one_by_one(), n as i64);
    assert_eq!(impact_of(&store, "Client").unresolved_edges, n as i64);
    assert!(is_below(0.4, || impact_of(&store, "Client"), one_by_one));
}

#[test]
fn a_column_that_all_tables_of_a_file_have_is_found_in_one_read() {
    let table = |i: usize| format!("CREATE TABLE t{i} (\n  id bigint PRIMARY KEY,\n  created_at timestamptz\n);\n");
    let tables = (0..1_000).map(table).collect();
    let (_dir, store) = indexed(&vec![("db/schema.sql".into(), tables)]);
    let read = || store.symbols_of_file("db/schema.sql").unwrap();
    assert!(read().len() > 100);
    let some_reads = || (0..200).for_each(|_| drop(read()));
    let asked = || pack(&store, "add an index on `created_at`");
    assert!(is_below(1.0, asked, some_reads));
}
