//! Tests of the changed files and the diff of the chosen one.

use gpui::{ItemSize, size};

use super::*;
use crate::api::projects::{DiffLine, Hunk};

fn file(path: &str, generated: bool) -> ReviewFile {
    ReviewFile {
        path: path.into(),
        status: "M".into(),
        additions: 3,
        deletions: 1,
        generated,
        ..Default::default()
    }
}

/// Changed files, each as `path +added`.
fn review(files: &[(&str, i64)]) -> Arc<Review> {
    let files = files.iter().map(|(path, additions)| ReviewFile {
        additions: *additions,
        ..file(path, false)
    });
    Arc::new(Review {
        files: files.collect(),
        ..Default::default()
    })
}

/// A diff of one hunk per part, numbered as git does: `+` and `-` before a line say what became of it.
fn diff(parts: &[&[&str]]) -> FileDiff {
    let mut at = 0;
    let hunks = parts.iter().map(|lines| {
        let first = at + 1;
        let lines: Vec<DiffLine> = lines
            .iter()
            .map(|line| {
                at += 1;
                let (kind, text) = match line.split_at(1) {
                    ("+", text) => ("add", text),
                    ("-", text) => ("del", text),
                    _ => ("ctx", *line),
                };
                DiffLine {
                    kind: kind.into(),
                    old: (kind != "add").then_some(at),
                    new: (kind != "del").then_some(at),
                    text: text.into(),
                }
            })
            .collect();
        Hunk {
            header: format!("@@ -{first},{0} +{first},{0} @@ fn part()", lines.len()),
            lines,
        }
    });
    FileDiff {
        path: "src/a.rs".into(),
        hunks: hunks.collect(),
        ..Default::default()
    }
}

/// `n` lines that are all different, the first one is `from`.
fn lines(from: usize, n: usize) -> Vec<String> {
    (from..from + n).map(|i| format!("let value_{i} = {i};")).collect()
}

fn strs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

/// What drawing does to a list of `len` rows in a box of the height `height`: the wish to go to a row is
/// done, and the place is kept between the two ends.
fn drawn(scroll: &UniformListScrollHandle, row: Pixels, len: usize, height: f32) {
    let mut state = scroll.0.borrow_mut();
    let end = (row * len - px(height)).max(Pixels::ZERO);
    if state.deferred_scroll_to_item.take().is_some() {
        state.base_handle.set_offset(point(Pixels::ZERO, Pixels::ZERO));
    }
    let at = state.base_handle.offset();
    state
        .base_handle
        .set_offset(point(at.x, at.y.clamp(-end, Pixels::ZERO)));
    state.last_item_size = Some(ItemSize {
        item: size(px(600.), px(height)),
        contents: size(px(600.), row * len),
    });
}

/// The pane as the window sees it, with a diff of ten rows and a list of four in sight.
struct Page(Shown);

impl Page {
    fn live() -> Self {
        Self(Shown {
            live: true,
            ..Default::default()
        })
    }

    fn draw(&self) {
        let rows = self.0.rows.as_ref().map_or(0, |rows| rows.len());
        drawn(&self.0.diff_scroll, style::DIFF_ROW, rows, 200.);
        drawn(&self.0.files_scroll, style::FILE_ROW, self.0.entries.len(), 112.);
    }

    /// Scrolls the diff to this row and draws it.
    fn read(&self, row: f32) {
        let scroll = self.0.diff_scroll.0.borrow().base_handle.clone();
        scroll.set_offset(point(Pixels::ZERO, -style::DIFF_ROW * row));
        self.draw();
    }

    fn scroll_files(&self, row: f32) {
        let scroll = self.0.files_scroll.0.borrow().base_handle.clone();
        scroll.set_offset(point(Pixels::ZERO, -style::FILE_ROW * row));
        self.draw();
    }

    /// The words of the topmost row in sight, and how many pixels of it are out of sight.
    fn top(&self) -> (String, f32) {
        let above = -self.0.diff_scroll.0.borrow().base_handle.offset().y / style::DIFF_ROW;
        let rows = self.0.rows.as_deref().unwrap();
        let word = words(rows)[above as usize].1.to_string();
        (word, above.fract() * style::DIFF_ROW.as_f32())
    }

    fn top_file(&self) -> String {
        let above = -self.0.files_scroll.0.borrow().base_handle.offset().y / style::FILE_ROW;
        names(self.0.review.as_ref().unwrap(), &self.0.parts, &self.0.entries)[above as usize].to_string()
    }

    fn marked(&self) -> Vec<&str> {
        let files = &self.0.review.as_ref().unwrap().files;
        let marked = files.iter().filter(|f| self.0.is_marked(f));
        marked.map(|f| f.path.as_str()).collect()
    }

    fn takes(&mut self, diff: &FileDiff) {
        self.takes_key("src/a.rs", diff);
    }

    fn takes_key(&mut self, path: &str, diff: &FileDiff) {
        assert!(self.0.take_diff(path, diff));
        self.draw();
    }
}

#[test]
fn generated_files_are_folded_at_the_end() {
    let review = Review {
        files: vec![
            file("Cargo.lock", true),
            file("src/a.rs", false),
            file("dist/x.js", true),
        ],
        ..Default::default()
    };
    assert_eq!(
        file_entries(&review, &[], false),
        vec![FileEntry::File(1), FileEntry::Generated(2)]
    );
    assert_eq!(
        file_entries(&review, &[], true),
        vec![
            FileEntry::File(1),
            FileEntry::Generated(2),
            FileEntry::File(0),
            FileEntry::File(2)
        ]
    );
}

#[test]
fn diff_rows_flatten_hunks() {
    let diff = FileDiff {
        path: "a.rs".into(),
        truncated: true,
        hunks: vec![Hunk {
            header: "@@ -1,2 +1,2 @@".into(),
            lines: vec![
                DiffLine {
                    kind: "ctx".into(),
                    old: Some(1),
                    new: Some(1),
                    text: "fn main() {\n".into(),
                },
                DiffLine {
                    kind: "del".into(),
                    old: Some(2),
                    new: None,
                    text: "\told();".into(),
                },
                DiffLine {
                    kind: "add".into(),
                    old: None,
                    new: Some(2),
                    text: "    new();".into(),
                },
            ],
        }],
        ..Default::default()
    };
    let rows = diff_rows(&diff);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0], DiffRow::Hunk("@@ -1,2 +1,2 @@".into()));
    assert_eq!(
        rows[1],
        DiffRow::Line {
            kind: LineKind::Context,
            old: Some(1),
            new: Some(1),
            text: "fn main() {".into()
        }
    );
    let DiffRow::Line { kind, text, .. } = &rows[2] else {
        panic!("line")
    };
    assert_eq!((*kind, text.as_ref()), (LineKind::Del, "    old();"));
    assert!(matches!(rows[4], DiffRow::Note(_)));
}

#[test]
fn a_row_is_found_again_where_it_went() {
    let old = ["a", "b", "}", "c", "d", "}", "e", "f"];
    // Two rows more above.
    let new = ["x", "y", "a", "b", "}", "c", "d", "}", "e", "f"];
    assert_eq!(moved(&old, &new, 3..6), 2);
    // Fewer above.
    assert_eq!(moved(&new, &old, 4..8), -2);
    // More in the middle of what one reads: the upper rows stay, the lower ones make room.
    assert_eq!(moved(&old, &["a", "b", "}", "c", "x", "d", "}", "e", "f"], 0..8), 0);
    // The same, unchanged or with other rows below.
    assert_eq!(moved(&old, &old, 2..5), 0);
    assert_eq!(moved(&old, &["a", "b", "}", "c", "d", "z"], 2..5), 0);
}

#[test]
fn a_row_that_is_there_twice_says_nothing() {
    let old = ["}", "a", "}", "b"];
    // Only the end of one block is in sight; the nearest row above that is there once says it.
    assert_eq!(moved(&old, &["x", "}", "a", "}", "b"], 2..3), 1);
    // It is there once now, but was there twice.
    assert_eq!(moved(&["}", "}", "a"], &["a", "b", "c", "}"], 0..2), -2);
    assert_eq!(moved(&["}", "}"], &["}", "x", "}"], 0..2), 0);
}

#[test]
fn a_row_that_went_elsewhere_does_not_take_the_rest_along() {
    let old = ["a", "b", "c", "d", "e", "f", "g"];
    let new = ["b", "c", "d", "e", "f", "g", "x", "y", "a"];
    assert_eq!(moved(&old, &new, 0..4), -1);
    // Alone it is followed.
    assert_eq!(moved(&old, &["x", "y", "a"], 0..4), 2);
}

#[test]
fn when_all_in_sight_is_new_the_rows_around_say_it() {
    let old = ["a", "b", "c", "d", "e", "f"];
    assert_eq!(
        moved(&old, &["x", "a", "b", "y", "z", "f"], 2..4),
        1,
        "first the one above"
    );
    assert_eq!(moved(&old, &["x", "y", "z", "e", "f"], 0..3), -1, "then the one below");
    assert_eq!(moved(&old, &["x", "y"], 1..3), 0);
    assert_eq!(moved(&old, &[], 1..3), 0);
    assert_eq!(moved(&[], &old, 0..3), 0);
    // Out of what there is: the list was drawn with more rows than it has now.
    assert_eq!(moved(&old, &["x", "a", "b", "c", "d", "e", "f"], 20..30), 1);
}

#[test]
fn the_lines_one_reads_stay_while_others_come_and_go() {
    let mut page = Page::live();
    assert_eq!(
        page.0.take_review(review(&[("src/a.rs", 40)])).as_deref(),
        Some("src/a.rs")
    );
    let body = lines(0, 40);
    page.takes(&diff(&[&strs(&body)]));
    assert_eq!(page.top().0, " fn part()", "a diff that was opened begins at its top");
    // A row that is half out of sight stays so.
    page.read(15.5);
    assert_eq!(page.top(), ("let value_14 = 14;".into(), 10.));

    // A hunk more above, and so other numbers in every line and header under it.
    let head = lines(100, 7);
    page.takes(&diff(&[&strs(&head), &strs(&body)]));
    assert_eq!(page.top(), ("let value_14 = 14;".into(), 10.));
    // Lines more under it.
    let longer = lines(0, 60);
    page.takes(&diff(&[&strs(&head), &strs(&longer)]));
    assert_eq!(page.top(), ("let value_14 = 14;".into(), 10.));
    // The hunk goes again, with a part of the lines above.
    page.takes(&diff(&[&strs(&longer[5..])]));
    assert_eq!(page.top(), ("let value_14 = 14;".into(), 10.));
    // The line itself goes: the next ones stay where they are.
    let without: Vec<String> = [&longer[5..14], &longer[15..]].concat();
    page.takes(&diff(&[&strs(&without)]));
    assert_eq!(page.top(), ("let value_13 = 13;".into(), 10.));
}

#[test]
fn also_at_the_top_of_a_diff_the_lines_stay() {
    let mut page = Page::live();
    page.0.take_review(review(&[("src/a.rs", 40)]));
    let body = lines(0, 40);
    page.takes(&diff(&[&strs(&body)]));
    page.read(1.);
    page.takes(&diff(&[&strs(&lines(100, 3)), &strs(&body)]));
    assert_eq!(page.top(), ("let value_0 = 0;".into(), 0.));
    // What fits in the box has one place only.
    page.takes(&diff(&[&strs(&body[..3])]));
    assert_eq!(page.top().0, " fn part()");
}

#[test]
fn two_answers_before_a_picture_keep_the_place_too() {
    let mut page = Page::live();
    page.0.take_review(review(&[("src/a.rs", 40)]));
    let body = lines(0, 40);
    page.takes(&diff(&[&strs(&body)]));
    page.read(20.);
    // The page is behind another one: nothing is drawn.
    assert!(
        page.0
            .take_diff("src/a.rs", &diff(&[&strs(&lines(100, 30)), &strs(&body)]))
    );
    assert!(
        page.0
            .take_diff("src/a.rs", &diff(&[&strs(&lines(200, 2)), &strs(&body)]))
    );
    page.draw();
    assert_eq!(page.top(), ("let value_19 = 19;".into(), 0.));
    // A file that was just chosen begins at its top, whatever came before it was drawn.
    assert_eq!(page.0.choose(Some("src/a.rs".into())).as_deref(), Some("src/a.rs"));
    assert!(page.0.take_diff("src/a.rs", &diff(&[&strs(&body)])));
    assert!(
        page.0
            .take_diff("src/a.rs", &diff(&[&strs(&lines(100, 30)), &strs(&body)]))
    );
    page.draw();
    assert_eq!(page.top(), (" fn part()".into(), 0.));
    assert_eq!(page.0.diff_scroll.0.borrow().base_handle.offset().y, Pixels::ZERO);
}

#[test]
fn the_file_list_keeps_its_place_and_shows_what_comes_at_its_top() {
    let mut page = Page::live();
    let names = ["b.rs", "c.rs", "d.rs", "e.rs", "f.rs", "g.rs", "h.rs", "i.rs"];
    let files: Vec<(&str, i64)> = names.iter().map(|name| (*name, 1)).collect();
    page.0.take_review(review(&files));
    page.draw();
    let more = |extra: &[(&'static str, i64)]| review(&[extra, &files].concat());
    page.0.take_review(more(&[("a.rs", 1)]));
    page.draw();
    assert_eq!(page.top_file(), "a.rs");
    page.0.take_review(review(&files));
    page.scroll_files(3.);
    assert_eq!(page.top_file(), "e.rs");
    page.0.take_review(more(&[("a.rs", 1), ("a/b.rs", 1)]));
    page.draw();
    assert_eq!(page.top_file(), "e.rs");
    page.0.take_review(review(&files[2..]));
    page.draw();
    assert_eq!(page.top_file(), "e.rs");
}

#[test]
fn a_file_that_changed_since_one_looked_is_marked() {
    let mut page = Page::live();
    page.0.take_review(review(&[("a.rs", 1), ("b.rs", 1), ("c.rs", 1)]));
    assert_eq!(page.0.file.as_deref(), Some("a.rs"));
    assert!(page.marked().is_empty(), "what was there at first is not news");

    // One more changes, one is new, and the chosen one is seen as it changes.
    page.0
        .take_review(review(&[("a.rs", 2), ("b.rs", 5), ("c.rs", 1), ("d.rs", 1)]));
    assert_eq!(page.marked(), ["b.rs", "d.rs"]);
    // It stays until one looks.
    page.0
        .take_review(review(&[("a.rs", 2), ("b.rs", 5), ("c.rs", 1), ("d.rs", 1)]));
    assert_eq!(page.marked(), ["b.rs", "d.rs"]);
    page.0.choose(Some("b.rs".into()));
    assert_eq!(page.marked(), ["d.rs"]);
    // Now the one that was left changes, and one that was seen comes back as it was.
    page.0.take_review(review(&[("a.rs", 3), ("b.rs", 5), ("d.rs", 1)]));
    assert_eq!(page.marked(), ["a.rs", "d.rs"]);
    page.0
        .take_review(review(&[("a.rs", 2), ("b.rs", 5), ("c.rs", 1), ("d.rs", 1)]));
    assert_eq!(page.marked(), ["d.rs"], "as one saw it last");

    // The changes of another place are all as they were found.
    page.0.clear();
    page.0.take_review(review(&[("a.rs", 9), ("z.rs", 9)]));
    assert!(page.marked().is_empty());
}

#[test]
fn without_live_nothing_is_marked_and_the_page_stays_where_it_is() {
    let mut page = Page(Shown::default());
    page.0.take_review(review(&[("src/a.rs", 40), ("src/b.rs", 1)]));
    let body = lines(0, 40);
    page.takes(&diff(&[&strs(&body)]));
    page.read(20.);
    page.0
        .take_review(review(&[("src/a.rs", 47), ("src/b.rs", 2), ("src/c.rs", 1)]));
    page.takes(&diff(&[&strs(&lines(100, 7)), &strs(&body)]));
    assert_eq!(
        page.0.diff_scroll.0.borrow().base_handle.offset().y,
        -style::DIFF_ROW * 20.
    );
    assert!(page.marked().is_empty());
    // The chosen file goes: the first one that is not generated is shown from its top.
    let mut files = review(&[("src/b.rs", 2), ("src/c.rs", 1)]);
    Arc::get_mut(&mut files)
        .unwrap()
        .files
        .insert(0, file("Cargo.lock", true));
    assert_eq!(page.0.take_review(files).as_deref(), Some("src/b.rs"));
    assert!(page.0.rows.is_none() && !page.0.is_gone());
}

#[test]
fn the_chosen_file_stays_chosen_and_says_when_it_is_gone() {
    let mut page = Page::live();
    page.0.take_review(review(&[("src/a.rs", 40), ("src/b.rs", 1)]));
    let body = lines(0, 40);
    page.takes(&diff(&[&strs(&body)]));
    page.read(20.);
    // Its lines are asked for with every list, it may have others now.
    let wanted = page
        .0
        .take_review(review(&[("a.rs", 1), ("src/a.rs", 40), ("src/b.rs", 1)]));
    assert_eq!(wanted.as_deref(), Some("src/a.rs"));

    // Gone: nothing is asked for, no other file takes its place.
    assert_eq!(page.0.take_review(review(&[("src/b.rs", 1)])), None);
    assert_eq!(page.0.file.as_deref(), Some("src/a.rs"));
    assert!(page.0.is_gone() && page.0.chosen().is_none());
    // Back: the same lines are in sight.
    let wanted = page.0.take_review(review(&[("src/a.rs", 47), ("src/b.rs", 1)]));
    assert_eq!(wanted.as_deref(), Some("src/a.rs"));
    page.takes(&diff(&[&strs(&lines(100, 7)), &strs(&body)]));
    assert_eq!(page.top().0, "let value_19 = 19;");

    // All changes were taken back, and others come: nobody waits for the old file.
    assert_eq!(page.0.take_review(review(&[])), None);
    assert_eq!(
        page.0.take_review(review(&[("src/c.rs", 1)])).as_deref(),
        Some("src/c.rs")
    );
    assert!(page.0.rows.is_none() && !page.0.is_gone());
}

#[test]
fn a_renamed_file_is_followed_to_its_name() {
    let renamed = |status: &str| {
        let mut files = review(&[("src/b.rs", 1), ("src/new.rs", 40)]);
        let file = &mut Arc::get_mut(&mut files).unwrap().files[1];
        (file.status, file.old_path) = (status.into(), Some("src/a.rs".into()));
        files
    };
    let mut page = Page::live();
    page.0.take_review(review(&[("src/a.rs", 40), ("src/b.rs", 1)]));
    page.takes(&diff(&[&strs(&lines(0, 40))]));
    page.read(20.);
    assert_eq!(page.0.take_review(renamed("R")).as_deref(), Some("src/new.rs"));
    assert!(
        page.0
            .take_diff("src/new.rs", &diff(&[&strs(&lines(100, 7)), &strs(&lines(0, 40))]))
    );
    page.draw();
    assert_eq!(page.top().0, "let value_19 = 19;");
    assert!(page.marked().is_empty(), "it is the one that is read");
    // A copy is another file.
    let mut page = Page::live();
    page.0.take_review(review(&[("src/a.rs", 40), ("src/b.rs", 1)]));
    assert_eq!(page.0.take_review(renamed("C")), None);
    assert!(page.0.is_gone());
}

#[test]
fn only_the_diff_of_the_chosen_file_is_taken() {
    let mut page = Page::live();
    let mut files = review(&[("src/a.rs", 3), ("logo.png", 0), ("src/b.rs", 1)]);
    Arc::get_mut(&mut files).unwrap().files[1].binary = true;
    page.0.take_review(files.clone());
    assert_eq!(page.0.choose(Some("src/b.rs".into())).as_deref(), Some("src/b.rs"));
    assert!(!page.0.take_diff("src/a.rs", &diff(&[&["+late"]])));
    assert!(page.0.rows.is_none());
    assert!(page.0.take_diff("src/b.rs", &diff(&[])));
    assert_eq!(
        page.0.rows.as_ref().map(|rows| rows.len()),
        Some(0),
        "it has come, and is empty"
    );
    // Of a file that is only named no diff is asked for.
    assert_eq!(page.0.choose(Some("logo.png".into())), None);
    assert_eq!(page.0.take_review(files), None);
    assert_eq!(page.0.file.as_deref(), Some("logo.png"));
}

/// The files of the repositories `web` and `api`, each as `path +added`.
fn groups(web: &[(&str, i64)], api: Option<&[(&str, i64)]>) -> (Arc<Review>, Vec<Part>) {
    let group = |key: &str, name: &'static str, files| Group {
        key: key.into(),
        name: name.into(),
        review: review(files),
        old: false,
    };
    let all = [
        Some(group("r_1", "web", web)),
        api.map(|files| group("r_2", "api", files)),
    ];
    let (review, parts) = together(all.into_iter().flatten().collect());
    (Arc::new(review), parts)
}

#[test]
fn the_files_of_several_places_stand_under_their_names() {
    let mut page = Page::live();
    let (review, parts) = groups(
        &[("src/login.tsx", 12), ("Cargo.lock", 1)],
        Some(&[("src/login.tsx", 4)]),
    );
    let mut review = Arc::unwrap_or_clone(review);
    review.files[1].generated = true;
    let first = page.0.take(Arc::new(review), parts);
    // Two repositories can have a file of one name: each is asked for by its own.
    assert_eq!(first.as_deref(), Some("r_1/src/login.tsx"));
    assert_eq!(split_key("r_1/src/login.tsx"), Some(("r_1", "src/login.tsx")));
    assert_eq!(
        *page.0.entries,
        [
            FileEntry::Head(0),
            FileEntry::File(0),
            FileEntry::Generated(1),
            FileEntry::Head(1),
            FileEntry::File(2)
        ]
    );
    assert_eq!(
        page.0.place("r_2/src/login.tsx"),
        (Some(&"api".into()), "src/login.tsx")
    );
    assert_eq!(
        page.0.choose(Some("r_2/src/login.tsx".into())).as_deref(),
        Some("r_2/src/login.tsx")
    );
    assert!(
        !page.0.take_diff("r_1/src/login.tsx", &diff(&[&["+web"]])),
        "the other one of that name"
    );
    assert!(page.0.take_diff("r_2/src/login.tsx", &diff(&[&["+api"]])));
    // Without groups a path is a path, whatever it begins with.
    let mut page = Page::live();
    page.0.take_review(self::review(&[("r_1/a.rs", 1)]));
    assert_eq!(page.0.place("r_1/a.rs"), (None, "r_1/a.rs"));
}

#[test]
fn a_place_that_answers_later_is_not_news_and_moves_nothing() {
    let mut page = Page::live();
    let web = [("a.rs", 1), ("b.rs", 1)];
    let (review, parts) = groups(&web, None);
    page.0.take(review, parts);
    page.0.choose(Some("r_1/b.rs".into()));
    page.takes_key("r_1/b.rs", &diff(&[&strs(&lines(0, 40))]));
    page.read(20.);
    // The other repository was slower: all of it is new here, and nothing of it changed.
    let (review, parts) = groups(&web, Some(&[("a.rs", 1), ("c.rs", 1)]));
    assert_eq!(
        page.0.take(review, parts).as_deref(),
        Some("r_1/b.rs"),
        "the chosen one stays"
    );
    assert!(page.marked().is_empty());
    assert_eq!(page.top().0, "let value_19 = 19;");
    // From now on what changes there has its dot.
    let (review, parts) = groups(&web, Some(&[("a.rs", 2), ("c.rs", 1), ("d.rs", 1)]));
    page.0.take(review, parts);
    assert_eq!(page.marked(), ["r_2/a.rs", "r_2/d.rs"]);
    // All changes of one are taken back: its name stays, and says so.
    let (review, parts) = groups(&web, Some(&[]));
    page.0.take(review, parts);
    assert_eq!(page.0.entries.last(), Some(&FileEntry::Head(1)));
    page.0.clear();
    assert!(page.0.parts.is_empty() && page.0.entries.is_empty());
}

#[test]
fn what_an_earlier_look_said_makes_no_news() {
    let told = |files: &[(&str, i64)], old: bool| {
        let (review, parts) = together(vec![Group {
            key: "r_1".into(),
            name: "web".into(),
            review: review(files),
            old,
        }]);
        (Arc::new(review), parts)
    };
    let mut page = Page::live();
    let (review, parts) = told(&[("a.rs", 1)], true);
    page.0.take(review, parts);
    // The answer of now: nobody saw the list change.
    let (review, parts) = told(&[("a.rs", 3), ("b.rs", 1)], false);
    page.0.take(review, parts);
    assert!(page.marked().is_empty());
    let (review, parts) = told(&[("a.rs", 3), ("b.rs", 2)], false);
    page.0.take(review, parts);
    assert_eq!(page.marked(), ["r_1/b.rs"]);
}

#[test]
fn the_first_file_of_the_list_is_shown_until_a_person_chose_one() {
    let later = || {
        let one = |key: &str, name: &'static str, files| Group {
            key: key.into(),
            name: name.into(),
            review: review(files),
            old: false,
        };
        let (review, parts) = together(vec![
            one("r_1", "web", &[("a.rs", 1)]),
            one("r_2", "api", &[("z.rs", 1)]),
        ]);
        (Arc::new(review), parts)
    };
    let only_api = || {
        let (review, parts) = together(vec![Group {
            key: "r_2".into(),
            name: "api".into(),
            review: review(&[("z.rs", 1)]),
            old: false,
        }]);
        (Arc::new(review), parts)
    };
    // The second repository answered first.
    let mut page = Page::live();
    let (review, parts) = only_api();
    assert_eq!(page.0.take(review, parts).as_deref(), Some("r_2/z.rs"));
    let (review, parts) = later();
    assert_eq!(page.0.take(review, parts).as_deref(), Some("r_1/a.rs"));
    // Somebody reads a file: it stays.
    let mut page = Page::live();
    let (review, parts) = only_api();
    page.0.take(review, parts);
    page.0.picked = true;
    page.0.choose(Some("r_2/z.rs".into()));
    let (review, parts) = later();
    assert_eq!(page.0.take(review, parts).as_deref(), Some("r_2/z.rs"));
    // Another person is shown: nothing is chosen there yet.
    page.0.clear();
    let (review, parts) = only_api();
    page.0.take(review, parts);
    let (review, parts) = later();
    assert_eq!(page.0.take(review, parts).as_deref(), Some("r_1/a.rs"));
}

#[test]
fn what_is_hidden_is_said_and_not_taken_for_nothing() {
    let mut page = Page::live();
    let key = "it holds a private key";
    let mut files = review(&[("src/a.rs", 3), (".env", 0)]);
    let env = &mut Arc::get_mut(&mut files).unwrap().files[1];
    (env.binary, env.not_shown) = (true, Some("a file with this name often holds passwords or keys".into()));
    page.0.take_review(files);
    // The list counts a line of which only the hidden value is another; the diff has nothing to show.
    let masked = |hunks: Vec<Hunk>| FileDiff {
        masked: true,
        hunks,
        ..Default::default()
    };
    page.takes(&masked(Vec::new()));
    assert_eq!(page.0.instead.0, "Only hidden values changed");
    page.takes(&masked(diff(&[&["+port = 1"]]).hunks));
    assert_eq!(words(page.0.rows.as_deref().unwrap())[0].1, MASKED);
    page.takes(&FileDiff {
        not_shown: Some(key.into()),
        ..Default::default()
    });
    assert_eq!(page.0.instead, only_named(key));
    assert_eq!(page.0.instead.1, "Only its name is told: it holds a private key.");
    page.takes(&diff(&[]));
    assert_eq!(page.0.instead.0, "No changes in this file");
    // Of a file that is only named the lines are not asked for.
    assert_eq!(page.0.choose(Some(".env".into())), None);
}

#[test]
fn files_that_are_not_listed_are_counted() {
    let mut long = Arc::unwrap_or_clone(review(&[("a.rs", 1)]));
    long.more = 120;
    let (all, parts) = together(vec![Group {
        key: "r_1".into(),
        name: "web".into(),
        review: Arc::new(long),
        old: false,
    }]);
    let entries = file_entries(&all, &parts, false);
    assert_eq!(entries, [FileEntry::Head(0), FileEntry::File(0), FileEntry::More(120)]);
}
