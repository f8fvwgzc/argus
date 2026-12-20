//! One class that several places speak about: where it is written, where a
//! context lists it, and where it is configured. And what one class says about
//! the table of another.

use crate::support::*;
use argus_core::schema::{ColumnDef, Database, Key, KeyKind, SchemaOp, SchemaSource, TableDef};

/// The class, the property of a context and the configuration of one entity,
/// in three files.
fn in_three_files(files: [&str; 3]) -> Files {
    let mut f = Files::new();
    let [class_file, context, configuration] = files;
    let columns = vec![by_rule("Id int"), by_rule("Title string"), by_rule("Seen bool")];
    f.model(
        class_file,
        SchemaOp::Mixin {
            type_name: "Book".into(),
            columns,
            keys: vec![Key {
                guessed: true,
                ..primary(&["Id"])
            }],
            includes: vec![],
            relations: vec![],
        },
    );
    f.model(context, class("Book", "Books", &[], &["Book"])).certain = false;
    f.model(configuration, class("Book", "book", &[], &["Book"]));
    f
}

const SAID: [&str; 3] = ["shop/Book.cs", "shop/ShopContext.cs", "shop/config/BookMap.cs"];

#[test]
fn a_certain_name_takes_the_place_of_one_that_follows_from_a_rule() {
    // Whatever the files are called, and so in whatever order they are read.
    for files in [
        SAID,
        ["shop/z.cs", "shop/a.cs", "shop/m.cs"],
        ["shop/m.cs", "shop/z.cs", "shop/a.cs"],
        ["shop/a.cs", "shop/m.cs", "shop/z.cs"],
    ] {
        let mut f = in_three_files(files);
        // The context speaks about the table under the name it knows.
        f.model(files[1], add_key("Books", index("ix_title", &["Title"])));
        let db = f.only();
        assert_eq!(table_names(&db), ["book"], "{files:?}");
        let book = &db.tables[0];
        assert_eq!(names(book), ["Id", "Title", "Seen"]);
        assert_eq!(keys(book), ["Index ix_title(Title)", "Primary (Id)"]);
        assert_eq!(models(book), [format!("Book {}", files[0])], "the class itself");
        assert_eq!(book.place.file, files[2], "where the name is written");
        assert_eq!(book.columns[0].file, files[0]);
    }
}

#[test]
fn a_configured_name_counts_before_the_one_at_the_class() {
    let mut f = Files::new();
    f.model("a/Book.cs", class("Book", "t_book", &["Id int"], &[]));
    f.model("a/Context.cs", class("Book", "Books", &[], &["Book"])).certain = false;
    assert_eq!(table_names(&f.only()), ["t_book"]);
    f.model("a/Map.cs", class("Book", "book", &[], &["Book"]));
    let db = f.only();
    assert_eq!(table_names(&db), ["book"]);
    assert_eq!(names(&db.tables[0]), ["Id"]);
    assert!(db.tables[0].certain);
    // A name nobody wrote: that of a property says more than that of the class.
    let mut f = Files::new();
    f.model("a/Book.cs", mixin("Book", &["Id int"], &[]));
    f.model("a/Map.cs", class("Book", "Book", &[], &["Book"])).certain = false;
    f.model("a/Context.cs", class("Book", "Books", &[], &["Book"])).certain = false;
    let db = f.only();
    assert_eq!((table_names(&db), db.tables[0].certain), (vec!["Books"], false));
}

#[test]
fn classes_of_one_name_in_two_places_are_two_tables() {
    let mut f = Files::new();
    for side in ["buy", "sell"] {
        f.model(
            &format!("{side}/Book.cs"),
            mixin("Book", &[&format!("{side}_id int")], &[]),
        );
        let context = format!("{side}/Context.cs");
        f.model(&context, class("Book", &format!("{side}_books"), &[], &["Book"]));
    }
    let db = f.only();
    assert_eq!(table_names(&db), ["buy_books", "sell_books"]);
    assert_eq!(names(&db.tables[0]), ["buy_id"]);
    assert_eq!(names(&db.tables[1]), ["sell_id"]);
    // A class with two written names has two tables, and no step of a file that
    // knows neither is guessed to be about one of them.
    let mut f = Files::new();
    f.model("a/Book.cs", mixin("Book", &["Id int"], &[]));
    f.model("a/One.cs", class("Book", "one", &[], &["Book"]));
    f.model("a/Two.cs", class("Book", "two", &[], &["Book"]));
    f.model("a/Context.cs", class("Book", "Books", &[], &["Book"])).certain = false;
    f.model("a/Context.cs", add_key("Books", index("ix", &["Id"])));
    f.model("a/Two.cs", add_key("two", index("iy", &["Id"])));
    let db = f.only();
    assert_eq!(table_names(&db), ["one", "two"]);
    assert!(keys(&db.tables[0]).is_empty());
    assert_eq!(keys(&db.tables[1]), ["Index iy(Id)"]);
    assert_eq!(db.unread.len(), 1);
}

#[test]
fn steps_of_a_configuration_change_the_columns_of_the_class() {
    let map = SAID[2];
    let mut f = in_three_files(SAID);
    f.model(map, rename_column("book", "Title", "title"));
    f.model(
        map,
        SchemaOp::ChangeColumn {
            table: "book".into(),
            column: "Title".into(),
            data_type: Some("varchar(80)".into()),
            nullable: Some(false),
            default: None,
        },
    );
    f.model(map, drop_column("book", "Seen"));
    // The key names the property, in whatever file it is written.
    f.model(SAID[1], add_key("Books", index("ix", &["Title"])));
    f.model(
        map,
        SchemaOp::Comment {
            table: "book".into(),
            column: "Title".into(),
            text: "on the cover".into(),
        },
    );
    let db = f.only();
    let book = table_of(&db, "book");
    assert_eq!(names(book), ["Id", "title"]);
    let title = column_of(book, "title");
    assert_eq!(
        (title.field.as_str(), title.data_type.as_str()),
        ("Title", "varchar(80)")
    );
    assert_eq!((title.nullable, title.comment.as_str()), (Some(false), "on the cover"));
    assert!(title.certain, "its name is written now");
    assert!(book.certain && !column_of(book, "Id").certain);
    assert_eq!(keys(book), ["Index ix(title)", "Primary (Id)"]);
}

#[test]
fn a_written_key_takes_the_place_of_one_that_follows_from_a_rule() {
    let mut f = in_three_files(SAID);
    f.model(SAID[2], add_key("book", primary(&["Title"])));
    let db = f.only();
    assert_eq!(keys(&db.tables[0]), ["Primary (Title)"]);
    assert!(!db.tables[0].keys[0].guessed && db.tables[0].certain);
    // The other way round it stays, in both orders of the files.
    let guess = Key {
        guessed: true,
        ..foreign_to_class(&["AuthorId"], "Author")
    };
    let mut written = foreign_to_class(&["AuthorId"], "Author");
    written.name = "fk_author".into();
    written.to.as_mut().expect("a reference").on_delete = "cascade".into();
    for (first, second) in [(guess.clone(), written.clone()), (written, guess)] {
        let mut f = in_three_files(SAID);
        f.model(SAID[1], add_key("Books", first));
        f.model(SAID[2], add_key("book", second));
        let db = f.only();
        let found: Vec<&Key> = db.tables[0]
            .keys
            .iter()
            .filter(|k| k.kind == KeyKind::Foreign)
            .collect();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].guessed), ("fk_author", false));
        assert_eq!(found[0].to.as_ref().map(|to| to.on_delete.as_str()), Some("cascade"));
        // The class has no field for it, and the table has the column.
        assert_eq!(names(&db.tables[0]), ["Id", "Title", "Seen", "AuthorId"]);
    }
}

#[test]
fn a_relation_whose_class_is_a_guess_gives_way() {
    // `HasOne(b => b.Writer)` knows the property, and the class behind it is
    // in the file of the class.
    let to = |class: &str, guessed: bool| Key {
        guessed,
        ..foreign_to_class(&["WriterId"], class)
    };
    let mut by_property = to("Writer", true);
    by_property.name = "fk_writer".into();
    by_property.to.as_mut().expect("a reference").on_delete = "cascade".into();
    let result = |at_class: Key, configured: Key| {
        let mut f = Files::new();
        f.model("a/Author.cs", class("Author", "author", &["Id int"], &[]));
        f.model(
            "a/Book.cs",
            SchemaOp::Mixin {
                type_name: "Book".into(),
                columns: vec![by_rule("Id int"), by_rule("WriterId int")],
                keys: vec![at_class],
                includes: vec![],
                relations: vec![],
            },
        );
        f.model("a/Map.cs", class("Book", "book", &[], &["Book"]));
        f.model("a/Map.cs", add_key("book", configured));
        let db = f.only();
        let book = table_of(&db, "book");
        assert!(book.certain && book.keys.len() == 1, "{:?}", book.keys);
        let key = &book.keys[0];
        let table = key.to.as_ref().map(|to| format!("{} {}", to.table, to.on_delete));
        (key.name.clone(), table.unwrap_or_default(), key.guessed)
    };
    let name = || "fk_writer".to_string();
    let author = || "author cascade".to_string();
    assert_eq!(
        result(to("Author", true), by_property.clone()),
        (name(), author(), true)
    );
    assert_eq!(
        result(to("Author", false), by_property.clone()),
        (name(), author(), false)
    );
    // The written one counts, whatever the property is called.
    assert_eq!(
        result(to("Writer", true), to("Author", false)),
        (String::new(), "author ".to_string(), false)
    );
}

#[test]
fn a_length_goes_with_the_type_the_class_has() {
    let mut f = in_three_files(SAID);
    let sized = |column: &str, data_type: &str| SchemaOp::ChangeColumn {
        table: "book".into(),
        column: column.into(),
        data_type: Some(data_type.into()),
        nullable: None,
        default: None,
    };
    f.model(SAID[2], sized("Title", "text(40)")).certain = false;
    f.model(SAID[2], add("book", "Code")).certain = true;
    f.model(SAID[2], sized("Code", "text(8)")).certain = false;
    let db = f.only();
    let book = &db.tables[0];
    assert!(book.certain);
    assert_eq!(column_of(book, "Title").data_type, "string(40)");
    let code = column_of(book, "Code");
    assert_eq!((code.data_type.as_str(), code.certain), ("text(8)", false));
}

#[test]
fn a_key_over_a_field_the_class_does_not_have_is_unread() {
    let mut f = author_and_book();
    f.model(
        "a/Author.java",
        of_type("Book", &[], vec![foreign_to_class(&["AuthorId"], "Author")]),
    );
    let db = f.only();
    assert!(table_of(&db, "book").keys.is_empty() && table_of(&db, "book").columns.len() == 1);
    let unread: Vec<&str> = db.unread.iter().map(|p| p.what.as_str()).collect();
    assert_eq!(
        unread,
        ["a key of book is over AuthorId, which its class does not have"]
    );
    // It names the field, and the key is over its column.
    let mut f = author_and_book();
    f.model(
        "a/Author.java",
        of_type("Film", &[], vec![foreign_to_class(&["AuthorId"], "Author")]),
    );
    let film = SchemaOp::CreateTable(TableDef {
        name: "film".into(),
        type_name: "Film".into(),
        columns: vec![behind("author_id int", "AuthorId")],
        ..TableDef::default()
    });
    f.model("a/Film.java", film);
    assert_eq!(keys(table_of(&f.only(), "film")), ["Foreign (author_id) -> author()"]);
}

#[test]
fn a_field_whose_type_is_a_class_is_no_column() {
    let mut f = Files::new();
    f.model("a/Author.cs", class("Author", "author", &["Id int"], &[]));
    f.model("a/Money.cs", mixin("Money", &["Amount decimal"], &[]));
    let mut plain = by_rule("Number string");
    plain.name = "Number".into();
    let columns = vec![
        by_rule("Id int"),
        by_rule("Writer Author?"),
        by_rule("Price Money"),
        by_rule("Cost Money"),
        column("Editor Author"),
        by_rule("AuthorId Author"),
        plain,
    ];
    f.model(
        "a/Book.cs",
        SchemaOp::CreateTable(TableDef {
            name: "book".into(),
            type_name: "Book".into(),
            columns,
            keys: vec![Key {
                guessed: true,
                ..foreign_to_class(&["AuthorId"], "Author")
            }],
            ..TableDef::default()
        }),
    );
    // A configuration that says something about the column says that it is one.
    f.model(
        "a/Map.cs",
        SchemaOp::ChangeColumn {
            table: "book".into(),
            column: "Cost".into(),
            data_type: None,
            nullable: None,
            default: None,
        },
    );
    let db = f.only();
    let book = table_of(&db, "book");
    assert_eq!(names(book), ["Id", "Cost", "Editor", "AuthorId", "Number"]);
    assert!(!book.certain, "what the class Money has may be here");
    let unread: Vec<(&str, &str)> = db.unread.iter().map(|p| (p.file.as_str(), p.what.as_str())).collect();
    assert_eq!(
        unread,
        [(
            "a/Book.cs",
            "the field Price is of the class Money, which may have columns in this table"
        )]
    );
}

// ---------------------------------------------------------------------------
// What a class gives to the table of another
// ---------------------------------------------------------------------------

fn author_and_book() -> Files {
    let mut f = Files::new();
    f.model("a/Author.java", class("Author", "author", &["id Long"], &[]));
    f.model("a/Book.java", class("Book", "book", &["id Long"], &[]));
    f
}

#[test]
fn a_class_gives_columns_and_keys_to_the_table_of_another() {
    let mut f = author_and_book();
    f.model(
        "a/Author.java",
        of_type(
            "Book",
            &["author_id Author"],
            vec![foreign_to_class(&["author_id"], "Author")],
        ),
    );
    let db = f.only();
    let book = table_of(&db, "book");
    assert_eq!(names(book), ["id", "author_id"]);
    assert_eq!(keys(book), ["Foreign (author_id) -> author()"]);
    let given = column_of(book, "author_id");
    assert_eq!((given.file.as_str(), given.line), ("a/Author.java", 11));
    assert_eq!((book.keys[0].file.as_str(), book.keys[0].line), ("a/Author.java", 11));
    assert_eq!(changes(book), ["a/Author.java:11"]);
    assert!(book.certain && given.certain);
    assert_eq!(names(table_of(&db, "author")), ["id"]);
}

#[test]
fn both_sides_of_a_relation_say_one_thing() {
    let to_author = || foreign_to_class(&["author_id"], "Author");
    let mut f = author_and_book();
    f.model("a/Book.java", add("book", "author_id Author"));
    f.model("a/Book.java", add_key("book", to_author()));
    f.model("a/Author.java", of_type("Book", &["author_id"], vec![to_author()]));
    let db = f.only();
    let book = table_of(&db, "book");
    assert_eq!(
        (names(book), book.keys.len(), book.certain),
        (vec!["id", "author_id"], 1, true)
    );
    assert_eq!(column_of(book, "author_id").data_type, "Author");
    // Said with another type, the column stands and is in doubt.
    let mut f = Files::new();
    f.model("a/Author.java", of_type("Book", &["author_id Long"], vec![]));
    f.model("a/Book.java", class("Book", "book", &["author_id Author"], &[]));
    let db = f.only();
    let book = table_of(&db, "book");
    assert!(!column_of(book, "author_id").certain && book.certain);
}

#[test]
fn a_class_that_is_not_found_or_not_the_only_one_is_unread() {
    let why = |db: &Database| -> Vec<String> { db.unread.iter().map(|p| p.what.clone()).collect() };
    let mut f = author_and_book();
    f.model("a/Author.java", of_type("Film", &["author_id Author"], vec![]));
    let db = f.only();
    assert_eq!(
        why(&db),
        ["the column author_id belongs to the table of the class Film, for which no table was found"]
    );
    assert!(db.tables.iter().all(|t| t.certain && t.columns.len() == 1));
    let mut f = Files::new();
    f.model("a/Book.java", class("Book", "a_book", &["id"], &[]));
    f.model("b/Book.java", class("Book", "b_book", &["id"], &[]));
    f.model("c/Author.java", of_type("Book", &["x", "y"], vec![]));
    f.model("c/Near.java", of_type("b.Book", &["z"], vec![]));
    let db = f.only();
    assert_eq!(
        why(&db),
        ["the columns x, y belongs to the table of the class Book, which is there more than once"]
    );
    assert_eq!(names(table_of(&db, "a_book")), ["id"]);
    assert_eq!(names(table_of(&db, "b_book")), ["id", "z"], "the package is written");
}

#[test]
fn a_table_the_migrations_describe_gets_nothing_from_a_class() {
    let mut f = author_and_book();
    f.migration("db/V1__a.sql", create("book", &["id bigint"]));
    f.model("a/Author.java", of_type("Book", &["author_id Author"], vec![]));
    let schema = f.schema();
    let migrated = schema.databases.iter().find(|d| d.source == SchemaSource::Migration);
    let book = table_of(migrated.expect("the migrations"), "book");
    assert_eq!((names(book), book.certain), (vec!["id"], true));
    assert!(schema.databases.iter().all(|d| d.unread.is_empty()));
}

#[test]
fn a_reference_to_a_field_becomes_one_to_its_column() {
    let mut f = Files::new();
    let person = SchemaOp::CreateTable(TableDef {
        name: "person".into(),
        type_name: "Person".into(),
        columns: vec![behind("person_code text", "code"), column("id")],
        ..TableDef::default()
    });
    f.model("a/person.ts", person);
    let mut to_code = foreign_to_class(&["owner"], "Person");
    to_code.to.as_mut().expect("a reference").columns = vec!["code".into()];
    f.model("a/pet.ts", class("Pet", "pet", &["owner"], &[]));
    f.model("a/pet.ts", add_key("pet", to_code));
    assert_eq!(
        keys(table_of(&f.only(), "pet")),
        ["Foreign (owner) -> person(person_code)"]
    );
}

#[test]
fn a_column_named_by_rule_is_a_column() {
    let mut f = Files::new();
    f.model(
        "a/Book.cs",
        SchemaOp::CreateTable(TableDef {
            name: "book".into(),
            type_name: "Book".into(),
            columns: vec![ColumnDef {
                nullable: Some(true),
                ..by_rule("Title string")
            }],
            ..TableDef::default()
        }),
    );
    let db = f.only();
    assert!(db.tables[0].certain && !db.tables[0].columns[0].certain);
}
