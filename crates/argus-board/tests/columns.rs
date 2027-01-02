//! The columns of a project's board, where an issue stands in them, and the
//! folder of a project an issue is about.

// A shell script as Codex.
#![cfg(unix)]

mod common;

use argus_board::Host;
use argus_core::AppRecord;
use common::Bench;
use serde_json::{json, Value};

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

fn column(id: &str, name: &str, kind: &str, color: &str) -> Value {
    json!({ "id": id, "name": name, "kind": kind, "color": color })
}

/// The columns of a board that has none of its own.
fn six() -> Value {
    json!([
        column("backlog", "Backlog", "backlog", "grey"),
        column("todo", "Todo", "todo", "blue"),
        column("in_progress", "In progress", "in_progress", "navy"),
        column("hold", "On hold", "hold", "amber"),
        column("done", "Done", "done", "green"),
        column("canceled", "Canceled", "canceled", "grey"),
    ])
}

fn put_record(b: &Bench, kind: &str, id: &str, seq: i64, data: &Value) {
    let record = AppRecord {
        kind: kind.into(),
        id: id.into(),
        owner: "p1".into(),
        seq,
        updated_at: 6,
        data: data.to_string(),
    };
    b.host.store().put_records(&[record]).unwrap();
}

/// An issue of `p1` as 0.5.5 stored it: every field it wrote and no other.
fn old_issue(b: &Bench, number: i64, status: &str, position: f64) -> String {
    let id = format!("old-{number}");
    let data = json!({
        "id": id, "project_id": "p1", "number": number, "title": format!("Old {number}"), "body": "It forgets.",
        "status": status, "position": position, "contexts": [], "branch": "", "worktree": null, "plan": "# Goal",
        "use": null, "threads": {}, "created_at": 5, "updated_at": 6
    });
    put_record(b, "issue", &id, number, &data);
    id
}

/// What is stored of an issue.
fn stored(b: &Bench, id: &str) -> Value {
    let record = b.host.store().get_record("issue", id).unwrap().unwrap();
    serde_json::from_str(&record.data).unwrap()
}

/// The id of the column an issue is shown in: its own, else the first one of its
/// status, else the first one. The rule the app follows.
fn shown(board: &Value, id: &str) -> String {
    let issues = board["issues"].as_array().unwrap();
    let issue = issues.iter().find(|i| i["id"] == id).unwrap();
    let columns = board["columns"].as_array().unwrap();
    let own = columns.iter().find(|c| c["id"] == issue["column"]);
    let of_kind = columns.iter().find(|c| c["kind"] == issue["status"]);
    let column = own.or(of_kind).unwrap_or(&columns[0]);
    column["id"].as_str().unwrap().to_string()
}

/// The numbers of the issues of `p1`, in the order of the board.
fn order(b: &Bench) -> Vec<i64> {
    let board = b.get("board?project=p1");
    let issues = board["issues"].as_array().unwrap().iter();
    issues.map(|i| i["number"].as_i64().unwrap()).collect()
}

/// Give `p1` these columns, each `(name, kind)`; their ids in that order.
fn columns_of(b: &Bench, columns: &[(&str, &str)]) -> Vec<String> {
    let sent: Vec<Value> = columns
        .iter()
        .map(|(name, kind)| json!({ "name": name, "kind": kind, "color": "teal" }))
        .collect();
    let answer = b.put("board/columns?project=p1", json!({ "columns": sent }));
    let ids = answer["columns"].as_array().unwrap().iter();
    ids.map(|c| c["id"].as_str().unwrap().to_string()).collect()
}

const OWN: [(&str, &str); 6] = [
    ("Inbox", "backlog"),
    ("Ready", "todo"),
    ("Next", "todo"),
    ("Doing", "in_progress"),
    ("Review", "in_progress"),
    ("Shipped", "done"),
];

#[test]
fn a_board_written_by_0_5_5_reads_as_before() {
    let b = Bench::new();
    let kinds = ["backlog", "todo", "in_progress", "hold", "done", "canceled"];
    let mut ids = Vec::new();
    for (n, kind) in kinds.iter().enumerate() {
        let n = n as i64 * 2;
        // The later one stands first in its column.
        ids.push(old_issue(&b, n + 1, kind, 2.0));
        ids.push(old_issue(&b, n + 2, kind, 1.0));
    }
    put_record(&b, "issue_counter", "p1", 12, &json!({}));

    let board = b.get("board?project=p1");
    assert_eq!(board["columns"], six(), "no record of columns: the six");
    assert_eq!(order(&b), [2, 1, 4, 3, 6, 5, 8, 7, 10, 9, 12, 11]);
    for issue in board["issues"].as_array().unwrap() {
        let (id, kind) = (issue["id"].as_str().unwrap(), issue["status"].as_str().unwrap());
        let n = issue["number"].as_i64().unwrap();
        assert_eq!(kind, kinds[(n as usize - 1) / 2], "{id}");
        assert_eq!(shown(&board, id), kind, "in its old place");
        assert_eq!(
            (&issue["column"], &issue["service"], &issue["tasks"]),
            (&json!(""), &json!(""), &json!([]))
        );
        assert_eq!(
            (&issue["body"], &issue["plan"]),
            (&json!("It forgets."), &json!("# Goal"))
        );
    }
    assert_eq!(b.get("board")["issues"], board["issues"], "the same among all projects");

    // What this engine writes of such an issue is what 0.5.5 wrote: the same fields.
    let old = [
        "id",
        "project_id",
        "number",
        "title",
        "body",
        "status",
        "position",
        "contexts",
        "branch",
        "worktree",
        "plan",
        "use",
        "threads",
        "created_at",
        "updated_at",
    ];
    let path = format!("board/issues/{}", ids[0]);
    b.post(&path, json!({ "title": "Renamed" }));
    assert_eq!(keys(&stored(&b, &ids[0])), old);
    // An app from before the columns moves it by status and position, as ever.
    let moved = b.post(&path, json!({ "status": "done", "position": 0.5 }));
    assert_eq!(
        (
            moved["status"].as_str(),
            moved["position"].as_f64(),
            moved["column"].as_str()
        ),
        (Some("done"), Some(0.5), Some(""))
    );
    assert_eq!(order(&b), [2, 4, 3, 6, 5, 8, 7, 1, 10, 9, 12, 11]);
    assert_eq!(keys(&stored(&b, &ids[0])), old);
    // With a column, a folder and tasks, the old fields are there as they were, for 0.5.5
    // to read: the status is still the kind.
    let own = b.post(
        &path,
        json!({ "column": "todo", "service": "apps/api", "tasks": [{ "title": "One" }] }),
    );
    assert_eq!((&own["status"], &own["column"]), (&json!("todo"), &json!("todo")));
    let record = stored(&b, &ids[0]);
    let mut with_new = old.to_vec();
    with_new.extend(["column", "service", "tasks"]);
    assert_eq!(keys(&record), with_new);
    assert_eq!(
        (&record["status"], &record["position"], &record["number"]),
        (&json!("todo"), &json!(3.0), &json!(1))
    );
    assert_eq!(b.read(&b.issue("New"))["number"], 13, "the count of 0.5.5 goes on");
}

#[test]
fn the_columns_of_a_project_are_replaced_as_a_whole() {
    let b = Bench::new();
    assert_eq!(b.get("board?project=p1")["columns"], six());
    let sent = json!({ "columns": [
        column("todo", " Next  up ", "todo", "teal"),
        column("", "Doing", "in_progress", "navy"),
        { "name": "Review", "kind": "in_progress" },
        column("done", "Shipped", "done", "violet"),
    ] });
    let answer = b.put("board/columns?project=p1", sent);
    assert_eq!(keys(&answer), ["columns"]);
    let stored = answer["columns"].as_array().unwrap().clone();
    assert_eq!(stored.len(), 4);
    assert_eq!(stored[0], column("todo", "Next up", "todo", "teal"), "a known id stays");
    let (doing, review) = (stored[1]["id"].as_str().unwrap(), stored[2]["id"].as_str().unwrap());
    assert!(doing.len() == 16 && review.len() == 16 && doing != review, "{answer}");
    assert_eq!(stored[1], column(doing, "Doing", "in_progress", "navy"));
    assert_eq!(
        stored[2],
        column(review, "Review", "in_progress", "grey"),
        "grey without a color"
    );
    assert_eq!(stored[3], column("done", "Shipped", "done", "violet"));
    assert_eq!(keys(&stored[1]), ["id", "name", "kind", "color"]);
    assert_eq!(b.get("board?project=p1")["columns"], answer["columns"]);
    assert_eq!(b.get("board?project=p2")["columns"], six(), "each project has its own");
    assert_eq!(b.get("board")["columns"], six(), "all projects: one column per kind");

    // Sent again as it is, and in another order under other names: the ids stay.
    let again = b.post("board/columns?project=p1", json!({ "columns": stored }));
    assert_eq!(again, answer, "a POST replaces them as well");
    let turned = json!({ "columns": [
        column(review, "Check", "in_progress", "red"),
        column("todo", "Next up", "todo", "teal"),
    ] });
    assert_eq!(b.put("board/columns?project=p1", turned.clone()), turned);
    // An id that is gone is never given again, nor taken back.
    for gone in ["done", doing, "backlog"] {
        let back = json!({ "columns": [column(gone, "Back", "done", "green")] });
        let error = b.refused("PUT", "board/columns?project=p1", back);
        assert!(
            error.contains("column 1: `id` is not a column of this board"),
            "{error}"
        );
    }
    let new = b.put(
        "board/columns?project=p1",
        json!({ "columns": [{ "name": "Doing", "kind": "todo" }] }),
    );
    let new = new["columns"][0]["id"].as_str().unwrap();
    assert!(new != doing && new != review && new.len() == 16);

    // As many as twelve, and a name of forty characters.
    let twelve: Vec<Value> = (0..12)
        .map(|n| json!({ "name": format!("{n}{}", "ü".repeat(38)), "kind": "hold", "color": "amber" }))
        .collect();
    let answer = b.put("board/columns?project=p1", json!({ "columns": twelve }));
    assert_eq!(answer["columns"].as_array().unwrap().len(), 12);
    assert_eq!(answer["columns"][11]["name"].as_str().unwrap().chars().count(), 40);
}

#[test]
fn wrong_columns_change_nothing() {
    let b = Bench::new();
    let ids = columns_of(&b, &OWN);
    b.post(
        "board/issues",
        json!({ "project_id": "p1", "title": "One", "column": ids[2] }),
    );
    let before = b.get("board?project=p1");
    let one = |name: &str, kind: &str, color: &str| json!({ "columns": [column("", name, kind, color)] });
    let thirteen: Vec<Value> = (0..13)
        .map(|n| column("", &format!("Column {n}"), "todo", "grey"))
        .collect();
    let project = "board/columns?project=p1";
    for (path, body, says) in [
        (
            "board/columns",
            one("A", "todo", "grey"),
            "`project` is required: columns belong to the board of one project",
        ),
        (
            "board/columns?project=p9",
            one("A", "todo", "grey"),
            "no such project: p9",
        ),
        (project, Value::Null, "the request needs a JSON object"),
        (
            project,
            json!({}),
            "`columns` must be a list of columns, each with a name, a kind and a color",
        ),
        (
            project,
            json!({ "columns": "todo" }),
            "`columns` must be a list of columns",
        ),
        (
            project,
            json!({ "columns": ["todo"] }),
            "`columns` must be a list of columns",
        ),
        (
            project,
            json!({ "columns": [] }),
            "`columns` has 0 columns, a board has between 1 and 12",
        ),
        (
            project,
            json!({ "columns": thirteen }),
            "`columns` has 13 columns, a board has between 1 and 12",
        ),
        (
            project,
            one(" \n", "todo", "grey"),
            "column 1: `name` is empty, give the column a name",
        ),
        (
            project,
            json!({ "columns": [{ "kind": "todo" }] }),
            "column 1: `name` is empty",
        ),
        (
            project,
            json!({ "columns": [{ "name": 7, "kind": "todo" }] }),
            "column 1: `name` must be a text",
        ),
        (
            project,
            one(&"ü".repeat(41), "todo", "grey"),
            "column 1: `name` has 41 characters, at most 40 are allowed",
        ),
        (
            project,
            json!({ "columns": [column("", "Ready", "todo", "grey"), column("", "Later", "hold", "grey"),
                                column("", " READY ", "done", "grey")] }),
            "column 3: the name \"READY\" is taken by another column (capital letters make no difference)",
        ),
        (
            project,
            one("A", "open", "grey"),
            "column 1: `kind` must be backlog, todo, in_progress, hold, done or canceled",
        ),
        (
            project,
            json!({ "columns": [{ "name": "A" }] }),
            "column 1: `kind` must be",
        ),
        (
            project,
            one("A", "todo", "pink"),
            "column 1: `color` must be grey, navy, blue, teal, green, amber, red or violet",
        ),
        (
            project,
            json!({ "columns": [column("nope", "A", "todo", "grey")] }),
            "column 1: `id` is not a column of this board, leave it empty for a new column",
        ),
        (
            project,
            json!({ "columns": [column(&ids[0], "A", "todo", "grey"), column(&ids[0], "B", "todo", "grey")] }),
            "column 2: `id` is the one of another column in the list",
        ),
        (
            project,
            json!({ "columns": [{ "id": 3, "name": "A", "kind": "todo" }] }),
            "column 1: `id` must be a text",
        ),
    ] {
        for method in ["PUT", "POST"] {
            let error = b.refused(method, path, body.clone());
            assert!(error.contains(says), "{method} {path} {body}: {error}");
        }
    }
    assert!(b.refused("DELETE", project, Value::Null).contains("no such endpoint"));
    assert_eq!(b.get("board?project=p1"), before);
}

#[test]
fn an_issue_stands_in_a_column() {
    let b = Bench::new();
    let ids = columns_of(&b, &OWN);
    let (ready, next, doing, review) = (&ids[1], &ids[2], &ids[3], &ids[4]);
    let make = |body: Value| b.post("board/issues", body);
    let place = |issue: &Value| {
        let text = |key: &str| issue[key].as_str().unwrap().to_string();
        (text("status"), text("column"), issue["position"].as_f64().unwrap())
    };
    let at = |status: &str, column: &str, position: f64| (status.to_string(), column.to_string(), position);

    // A new one: the column says the status, whatever is sent beside it.
    let one = make(json!({ "project_id": "p1", "title": "One", "column": next }));
    assert_eq!(place(&one), at("todo", next, 1.0));
    let two = make(json!({ "project_id": "p1", "title": "Two", "column": ready, "status": "done" }));
    assert_eq!(place(&two), at("todo", ready, 2.0));
    let plain = make(json!({ "project_id": "p1", "title": "Plain", "status": "in_progress" }));
    assert_eq!(place(&plain), at("in_progress", "", 1.0));
    let error = b.refused(
        "POST",
        "board/issues",
        json!({ "project_id": "p1", "title": "x", "column": "nope" }),
    );
    assert_eq!(error, "no such column: nope");
    assert_eq!(order(&b).len(), 3);

    let id = one["id"].as_str().unwrap();
    let set = |change: Value| b.post(&format!("board/issues/{id}"), change);
    // Into a column of another kind: the status follows, and it stands at the end.
    assert_eq!(place(&set(json!({ "column": review }))), at("in_progress", review, 2.0));
    // Into another column of the same kind, at the place the caller names.
    assert_eq!(
        place(&set(json!({ "column": doing, "position": 0.5 }))),
        at("in_progress", doing, 0.5)
    );
    // The same column again is no move, and other changes leave the place alone.
    assert_eq!(place(&set(json!({ "column": doing }))), at("in_progress", doing, 0.5));
    assert_eq!(place(&set(json!({ "title": "Uno" }))), at("in_progress", doing, 0.5));
    // With both, an older engine moves it by the status and this one by the column.
    assert_eq!(
        place(&set(json!({ "column": next, "status": "done" }))),
        at("todo", next, 3.0)
    );
    // A status alone is what an app from before the columns sends: it leaves its column,
    // also when the status is the one it has.
    assert_eq!(place(&set(json!({ "status": "todo" }))), at("todo", "", 4.0));
    assert_eq!(
        shown(&b.get("board?project=p1"), id),
        *ready,
        "the first column of its kind"
    );
    set(json!({ "column": review }));
    assert_eq!(
        place(&set(json!({ "status": "done", "position": 7.0 }))),
        at("done", "", 7.0)
    );
    // No column of its own, by an empty text or `null`; the status stays.
    set(json!({ "column": doing }));
    assert_eq!(place(&set(json!({ "column": "" }))), at("in_progress", "", 3.0));
    set(json!({ "column": doing }));
    assert_eq!(
        place(&set(json!({ "column": null, "status": "hold" }))),
        at("hold", "", 1.0)
    );
    assert_eq!(
        shown(&b.get("board?project=p1"), id),
        ids[0],
        "no column of its kind: the first one"
    );

    let before = b.read(id);
    for (body, says) in [
        (json!({ "column": "nope" }), "no such column: nope"),
        (json!({ "column": "todo" }), "no such column: todo"),
        (json!({ "column": 7 }), "`column` must be a text"),
        (json!({ "column": doing, "status": "open" }), "`status` must be"),
    ] {
        let error = b.refused("POST", &format!("board/issues/{id}"), body.clone());
        assert!(error.contains(says), "{body}: {error}");
    }
    assert_eq!(b.read(id), before);
    // In a project without columns of its own, the six are the columns.
    let other = make(json!({ "project_id": "p2", "title": "There", "column": "hold" }));
    // Behind the one of the other project: a board can have the issues of several.
    assert_eq!(place(&other), at("hold", "hold", 2.0));
    let error = b.refused(
        "POST",
        "board/issues",
        json!({ "project_id": "p2", "title": "x", "column": doing }),
    );
    assert!(error.contains("no such column"), "a column of another project: {error}");
}

#[test]
fn issues_of_a_column_that_goes_fall_into_the_first_of_their_kind() {
    let b = Bench::new();
    let ids = columns_of(&b, &OWN);
    let (inbox, ready, next, doing, review) = (&ids[0], &ids[1], &ids[2], &ids[3], &ids[4]);
    let make = |title: &str, column: &str| {
        let issue = b.post(
            "board/issues",
            json!({ "project_id": "p1", "title": title, "column": column }),
        );
        issue["id"].as_str().unwrap().to_string()
    };
    let (a, c, d) = (make("A", next), make("C", review), make("D", ready));
    let untouched = b.read(&d);

    // `Next` goes, and `Review` is a column of done work from now on.
    let fewer = json!({ "columns": [
        column(inbox, "Inbox", "backlog", "teal"),
        column(ready, "Ready", "todo", "teal"),
        column(doing, "Doing", "in_progress", "teal"),
        column(review, "Review", "done", "teal"),
    ] });
    assert_eq!(b.put("board/columns?project=p1", fewer.clone()), fewer);
    let board = b.get("board?project=p1");
    let (gone, turned) = (b.read(&a), b.read(&c));
    assert_eq!((&gone["status"], &gone["column"]), (&json!("todo"), &json!("")));
    assert_eq!(shown(&board, &a), *ready, "the first column of its kind");
    assert_eq!((&turned["status"], &turned["column"]), (&json!("done"), &json!(review)));
    assert!(gone["updated_at"].as_i64() > untouched["updated_at"].as_i64());
    assert_eq!(b.read(&d), untouched, "an issue of a column that stays is not written");
    assert_eq!(order(&b), [1, 3, 2], "by the place of the column, then within it");

    // A record that names a column nobody knows: by its status, and when no column is of
    // that, in the first one. The board shows either way.
    let lost = |number: i64, status: &str| {
        let id = format!("lost-{number}");
        let data = json!({ "id": id, "project_id": "p1", "number": number, "title": "Lost", "status": status,
                           "position": 0.5, "column": "gone" });
        put_record(&b, "issue", &id, number, &data);
        id
    };
    let (working, held) = (lost(8, "in_progress"), lost(9, "hold"));
    let board = b.get("board?project=p1");
    assert_eq!(b.read(&working)["column"], "gone", "served as it is stored");
    assert_eq!(shown(&board, &working), *doing);
    assert_eq!(shown(&board, &held), *inbox);
    assert_eq!(order(&b), [9, 1, 3, 8, 2]);
    // Moved by hand it has a column again.
    let moved = b.post(&format!("board/issues/{held}"), json!({ "column": ready }));
    assert_eq!((&moved["status"], &moved["column"]), (&json!("todo"), &json!(ready)));
    // The next change of the columns clears what points nowhere.
    b.put("board/columns?project=p1", fewer);
    assert_eq!(b.read(&working)["column"], "");
    assert_eq!(b.read(&working)["status"], "in_progress");
}

#[test]
fn an_issue_without_a_column_stays_where_it_stood_when_the_columns_change() {
    let b = Bench::new();
    // Issues as 0.5.5 wrote them: a status and no column.
    let (held, todo, done) = (
        old_issue(&b, 1, "hold", 1.0),
        old_issue(&b, 2, "todo", 1.0),
        old_issue(&b, 3, "done", 1.0),
    );
    let untouched = stored(&b, &done);

    // "On hold" becomes a column of work that goes on, and a new column of kind `todo`
    // comes in front of "Todo".
    let mut sent = six().as_array().unwrap().clone();
    sent[3] = column("hold", "Waiting", "in_progress", "amber");
    sent.insert(1, column("", "Ready", "todo", "teal"));
    let answer = b.put("board/columns?project=p1", json!({ "columns": sent }));
    let ready = answer["columns"][1]["id"].as_str().unwrap().to_string();
    let board = b.get("board?project=p1");
    assert_eq!(shown(&board, &held), "hold", "it stays in its column");
    let held_now = b.read(&held);
    assert_eq!(
        (&held_now["status"], &held_now["column"]),
        (&json!("in_progress"), &json!("hold"))
    );
    assert_eq!(shown(&board, &todo), "todo", "the new column in front does not take it");
    assert_eq!(b.read(&todo)["column"], "todo");
    assert_ne!(shown(&board, &todo), ready);
    assert_eq!(
        stored(&b, &done),
        untouched,
        "an issue that stays by its status is not written"
    );

    // A column that goes: its issues fall into the first column of their kind, as before.
    sent.retain(|c| c["id"] != "todo");
    sent[1]["id"] = json!(ready);
    b.put("board/columns?project=p1", json!({ "columns": sent }));
    let fell = b.read(&todo);
    assert_eq!((&fell["status"], &fell["column"]), (&json!("todo"), &json!("")));
    assert_eq!(shown(&b.get("board?project=p1"), &todo), ready);
}

#[test]
fn a_move_argus_makes_keeps_a_column_of_the_right_kind() {
    let b = Bench::new();
    let ids = columns_of(&b, &OWN);
    let (inbox, next, doing, review) = (&ids[0], &ids[2], &ids[3], &ids[4]);
    let make = |title: &str, column: &str| {
        let issue = b.post(
            "board/issues",
            json!({ "project_id": "p1", "title": title, "column": column }),
        );
        issue["id"].as_str().unwrap().to_string()
    };
    let place = |issue: &Value| {
        let text = |key: &str| issue[key].as_str().unwrap().to_string();
        (text("status"), text("column"))
    };
    let at = |status: &str, column: &str| (status.to_string(), column.to_string());

    // A saved plan makes an issue of the backlog ready: its column is of another kind.
    let planned = make("Plan me", inbox);
    b.run(&planned, json!({ "mode": "plan" }));
    let done = b.ended(&planned);
    assert_eq!(done["run"]["state"], "idle", "{done}");
    assert_eq!(place(&done), at("todo", ""));
    // One that the developer has put elsewhere stays there.
    let waiting = make("Wait", next);
    b.run(&waiting, json!({ "mode": "plan" }));
    assert_eq!(place(&b.ended(&waiting)), at("todo", next));

    // Work begins: out of a column of things to do.
    let started = b.run(&waiting, json!({ "mode": "work" }));
    assert_eq!(place(&started), at("in_progress", ""));
    b.ended(&waiting);
    // In a column of work in progress already: nothing moves.
    let reviewed = make("Review me", review);
    b.post(&format!("board/issues/{reviewed}"), json!({ "position": 0.5 }));
    let started = b.run(&reviewed, json!({ "mode": "work" }));
    assert_eq!(place(&started), at("in_progress", review));
    assert_eq!(started["position"], 0.5);
    b.ended(&reviewed);
    // A record whose status fell behind its column: the status is set, the column stays.
    let data = json!({ "id": "behind", "project_id": "p1", "number": 9, "title": "Behind", "status": "todo",
                       "position": 1.0, "column": doing });
    put_record(&b, "issue", "behind", 9, &data);
    let started = b.run("behind", json!({ "mode": "work" }));
    assert_eq!(place(&started), at("in_progress", doing));
    b.ended("behind");
}

#[test]
fn a_rule_for_a_status_holds_in_every_column_of_that_kind() {
    let b = Bench::new();
    let ids = columns_of(&b, &OWN);
    let rule = json!({ "status": "in_progress", "use": { "provider": "codex", "model": "gpt-review", "effort": "" } });
    let rules = argus_board::Call {
        method: "POST",
        path: "providers",
        query: "",
        body: &json!({ "rules": [rule] }),
        local: true,
    };
    b.host.providers().handle(&rules).unwrap();
    let model = |column: &str| {
        let issue = b.post(
            "board/issues",
            json!({ "project_id": "p1", "title": "One", "column": column }),
        );
        issue["routes"]["work"]["use"]["model"].as_str().unwrap().to_string()
    };
    assert_eq!(model(&ids[3]), "gpt-review", "Doing");
    assert_eq!(model(&ids[4]), "gpt-review", "Review");
    assert_eq!(model(&ids[1]), "", "Ready is a column of things to do");
}

#[test]
fn an_issue_is_about_a_folder_of_its_project() {
    let b = Bench::new();
    let issue = b.post(
        "board/issues",
        json!({ "project_id": "p1", "title": "One", "service": " apps/api/ " }),
    );
    assert_eq!(issue["service"], "apps/api");
    let id = issue["id"].as_str().unwrap();
    let path = format!("board/issues/{id}");
    let set = |service: Value| b.post(&path, json!({ "service": service }))["service"].clone();
    assert_eq!(set(json!("./web")), "web");
    assert_eq!(
        b.post(&path, json!({ "title": "Uno" }))["service"],
        "web",
        "other changes keep it"
    );
    assert_eq!(set(json!("services/billing worker")), "services/billing worker");
    for none in [json!(""), json!("."), json!(null), json!("./")] {
        set(json!("web"));
        assert_eq!(set(none.clone()), "", "{none}");
    }
    set(json!("web"));
    for wrong in [
        json!("/etc"),
        json!("../other"),
        json!("a/../b"),
        json!("a//b"),
        json!("a/./b"),
        json!("/"),
        json!("a\\b"),
        json!("a\nb"),
        json!(7),
    ] {
        let error = b.refused("POST", &path, json!({ "service": wrong }));
        assert!(error.contains("`service` must be"), "{wrong}: {error}");
        let error = b.refused(
            "POST",
            "board/issues",
            json!({ "project_id": "p1", "title": "x", "service": wrong }),
        );
        assert!(error.contains("`service` must be"), "{wrong}: {error}");
    }
    assert_eq!(b.read(id)["service"], "web");
    assert_eq!(order(&b), [1]);
}
