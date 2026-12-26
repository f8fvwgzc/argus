//! A thing that a file calls otherwise than it is called where it is written.
use argus_retrieve::ask::{ask, Answer, AskOptions};
use argus_retrieve::*;
use argus_store::Store;
use std::time::Duration;

const SHOP: [(&str, &str); 14] = [
    (
        "web/src/ui/button.tsx",
        "export function BaseButton(p: { label: string }) {\n  return <button>{p.label}</button>;\n}\nconst BaseCard = () => <div />;\nexport const Card = BaseCard;\nexport { BaseButton as Button };\n",
    ),
    (
        "web/src/ui/index.ts",
        "export * from \"./button\";\nexport { Button as OldButton } from \"./button\";\n",
    ),
    (
        "web/src/pages/avatar.tsx",
        "export default function UserAvatar() {\n  return <img />;\n}\n",
    ),
    (
        "web/src/pages/till.tsx",
        "import { Button, Card, OldButton } from \"../ui\";\nimport { Card as Panel } from \"../ui\";\nimport Face from \"./avatar\";\nexport function Till() {\n  return <Card><Button label=\"pay\" /><OldButton label=\"back\" /><Panel /><Face /></Card>;\n}\n",
    ),
    (
        "web/src/pages/other.tsx",
        "import { BaseButton as LibButton } from \"antd\";\nimport { BaseButton } from \"../ui/button\";\nexport function Other() {\n  return <LibButton><BaseButton label=\"x\" /></LibButton>;\n}\n",
    ),
    ("shop/__init__.py", ""),
    (
        "shop/base.py",
        "class Provider:\n    def pay(self, total):\n        return total\n\n\nConfig = Provider\n\n\ndef load(path):\n    return path\n",
    ),
    (
        "shop/run.py",
        "from shop import base as shop_base\nfrom shop.base import Config, load as load_file\n\n\ndef run():\n    load_file(\"a\")\n    shop_base.load(\"b\")\n    return Config()\n",
    ),
    ("store/Cargo.toml", "[package]\nname = \"store\"\n"),
    ("store/src/lib.rs", "pub mod files;\npub mod desk;\n"),
    (
        "store/src/files.rs",
        "pub struct Shelf { pub rows: Vec<u32> }\npub fn open() -> Shelf { Shelf { rows: vec![] } }\n",
    ),
    (
        "store/src/desk.rs",
        "use crate::files::{open as open_shelf, Shelf as FileShelf};\nuse anyhow::Error as Shelf;\npub fn count(shelf: &FileShelf) -> usize { shelf.rows.len() }\npub fn all() -> usize { count(&open_shelf()) }\npub fn fail() -> Option<Shelf> { None }\n",
    ),
    ("web/src/legacy/old.ts", "export function chip() { return 1; }\n"),
    (
        "web/src/legacy/use.ts",
        "import { chip as tag } from \"./old\";\nimport { chip as tag2 } from \"chips\";\nexport const both = () => [tag(), tag2()];\n",
    ),
];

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

/// The headline, and what is said of the name.
fn answer(dir: &tempfile::TempDir, store: &Store, question: &str) -> (String, Vec<String>) {
    let opts = AskOptions {
        root: Some(dir.path().join("repo")),
        time: Duration::from_secs(60),
        ..AskOptions::default()
    };
    match ask(store, question, &opts).unwrap() {
        Answer::Given(found) => {
            let mut notes = found.notes;
            notes.retain(|note| note.contains(" is another name of "));
            (found.headline, notes)
        }
        Answer::Refused(no) => (no.reason, Vec::new()),
    }
}

#[test]
fn a_second_name_is_answered_about_the_thing_itself() {
    let (dir, store) = indexed(&SHOP);
    for (name, thing, place) in [
        ("Button", "BaseButton", "web/src/ui/button.tsx:6"),
        ("OldButton", "BaseButton", "web/src/ui/index.ts"),
        ("Card", "BaseCard", "web/src/ui/button.tsx:5"),
        ("Panel", "BaseCard", "web/src/pages/till.tsx"),
        ("Face", "UserAvatar", "web/src/pages/till.tsx"),
        ("Config", "Provider", "shop/base.py:6"),
        ("load_file", "load", "shop/run.py"),
        ("shop_base", "shop/base.py", "shop/run.py"),
        ("open_shelf", "open", "store/src/desk.rs"),
        ("tag", "chip", "web/src/legacy/use.ts"),
    ] {
        let said = format!("`{name}` is another name of `{thing}` ({place}).");
        let (headline, notes) = answer(&dir, &store, &format!("who uses {name}"));
        assert!(headline.starts_with(&format!("`{thing}` has ")), "{name}: {headline}");
        // An answer about its users says which other names it has.
        assert_eq!(notes[0], said);
        let others = notes[1..].iter().filter(|note| note.starts_with(&format!("`{name}`")));
        assert_eq!(others.count(), 0, "{notes:?}");
        let (_, notes) = answer(&dir, &store, &format!("where is {name}"));
        assert_eq!(notes, std::slice::from_ref(&said));

        let nodes = resolve_targets(&store, name).unwrap();
        assert_eq!(second_name(&store, name, &nodes).unwrap(), Some(said.clone()));
        let (told, hits) = called_otherwise(&store, name).unwrap().unwrap();
        assert_eq!((told, hits.len()), (said, 1));
    }
}

#[test]
fn a_name_for_something_of_a_library_is_no_second_name() {
    let (dir, store) = indexed(&SHOP);
    // The same file uses the `BaseButton` that stands here, and a `chip` too.
    for name in ["LibButton", "tag2"] {
        let (reason, _) = answer(&dir, &store, &format!("who uses {name}"));
        assert!(reason.starts_with("Nothing in the graph is called"), "{reason}");
        assert!(resolve_targets(&store, name).unwrap().is_empty());
    }
    // What has a name of its own is meant by it, whatever a file calls something else.
    let (headline, notes) = answer(&dir, &store, "who uses Shelf");
    assert!(headline.starts_with("`Shelf` has "), "{headline}");
    assert_eq!(notes, [""; 0]);
}

#[test]
fn a_pack_starts_at_the_thing_and_says_that_it_has_another_name() {
    let (_dir, store) = indexed(&SHOP);
    let pack = |task: &str| evidence_pack(&store, task, &PackOptions::default()).unwrap().text;
    let text = pack("Fix OldButton and `load_file`");
    for line in [
        "- `load_file` is another name of `load` (shop/run.py).",
        "- `OldButton` is another name of `BaseButton` (web/src/ui/index.ts).",
        "web/src/ui/button.tsx:1-3  function BaseButton",
        "shop/base.py:9-10  function load",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    let text = pack("the BaseButton is too small");
    assert!(!text.contains(" is another name of "), "{text}");
}
