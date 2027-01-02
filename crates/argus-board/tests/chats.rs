//! Chats with Argus's own agent and a model of this computer, with one that stands in for the
//! agent: what it is told, where it works, and what is left of a chat.

mod common;

use argus_board::{Board, Call, ChatsAsk, Host};
use argus_projects::ProjectInfo;
use argus_providers::{Heard, Model, Near, Nearby, ProviderId, Tokens, Use, WorkEnd, Worked};
use common::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

const WINDOW: u64 = 8_192;

struct Here;

impl Nearby for Here {
    fn models(&self) -> Vec<Near> {
        let near = |name: &str| Near {
            model: Model {
                id: format!("local/{name}"),
                name: format!("{name} (this computer)"),
                effort: String::new(),
                efforts: Vec::new(),
            },
            window: WINDOW,
        };
        vec![near("small"), near("other")]
    }

    fn address(&self) -> Option<String> {
        Some("http://127.0.0.1:1".into())
    }
}

fn small() -> Use {
    Use {
        provider: ProviderId::Codex,
        model: "local/small".into(),
        effort: String::new(),
    }
}

fn answered(thread: &str, answer: &str) -> Worked {
    Worked {
        thread: Some(thread.into()),
        thread_lost: false,
        end: WorkEnd::Answered,
        answer: Some(answer.into()),
        why: None,
        tokens: Tokens {
            input: 900,
            cached: 600,
            output: 20,
            ..Tokens::default()
        },
        requests: 2,
    }
}

/// An agent that looks at a file, writes one where it may, and answers.
fn bench() -> Bench {
    let b = Bench::new();
    b.host.providers().set_nearby(Here);
    *b.host.own.lock().unwrap() = Arc::new(|dir, ask, hear| {
        let step = |output: Option<&str>| Heard::Tool {
            id: "c1".into(),
            name: "read_file".into(),
            args: "a.rs".into(),
            output: output.map(String::from),
            ms: output.map(|_| 3),
            ok: true,
        };
        hear(step(None));
        hear(step(Some("fn a() {}")));
        if ask.prompt.contains("change the files with your tools") {
            std::fs::write(dir.join("new.rs"), "fn b() {}\n").unwrap();
        }
        hear(Heard::Text {
            id: "t1".into(),
            text: "It is empty.".into(),
        });
        answered(ask.thread.as_deref().unwrap_or("a-1"), "It is empty.")
    });
    b
}

fn call(b: &Bench, method: &str, path: &str, body: Value) -> Result<Value, String> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let call = Call {
        method,
        path,
        query,
        body: &body,
        local: true,
    };
    let host: Arc<dyn Host> = b.host.clone();
    let said = match path {
        "chat" => b.board.begin_chat(&host, small(), &call),
        _ => b.board.chat(&host, &call),
    };
    said.map_err(|e| format!("{e:#}"))
}

fn begin(b: &Bench, body: Value) -> String {
    let chat = call(b, "POST", "chat", body).unwrap();
    assert_eq!((&chat["state"], &chat["agent"]), (&json!("running"), &json!("argus")));
    chat["id"].as_str().unwrap().to_string()
}

fn send(b: &Bench, id: &str, body: Value) {
    call(b, "POST", &format!("chat/{id}/send"), body).unwrap();
}

/// The page of the chat once its turn is over.
fn page(b: &Bench, id: &str) -> Value {
    until("the end of the turn", || {
        let page = call(b, "GET", &format!("chat/{id}"), Value::Null).unwrap();
        (page["thread"]["state"] != "running").then_some(page)
    })
}

fn rows(page: &Value) -> Vec<String> {
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    let row = |item: &Value| match item["kind"].as_str().unwrap() {
        "tool" => format!("tool: {} {}", text(&item["tool"]), text(&item["args"])),
        kind => format!("{kind}: {}", text(&item["text"])),
    };
    page["items"].as_array().unwrap().iter().map(row).collect()
}

fn listed(b: &Bench, ask: ChatsAsk) -> Vec<String> {
    let chats = b.board.chats(&*b.host, &ask).unwrap();
    chats
        .iter()
        .map(|chat| chat["title"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_chat_reads_in_the_folder_and_goes_on_in_its_conversation() {
    let b = bench();
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nKnown.\n</argus_context>".into());
    *b.host.own_size.lock().unwrap() = Some(1_200);
    let id = begin(&b, json!({ "project_id": "p1", "text": "What is in a.rs?\nSay it." }));
    assert!(Board::has_chat(&id) && !Board::has_chat("0190-uuid"));
    let first = page(&b, &id);
    let chat = &first["thread"];
    assert_eq!(
        (&chat["state"], &chat["title"]),
        (&json!("idle"), &json!("What is in a.rs? Say it."))
    );
    assert_eq!(
        (&chat["project_id"], &chat["project"]),
        (&json!("p1"), &json!("repo-a"))
    );
    assert_eq!((&chat["access"], &chat["worktree"]), (&json!("read"), &json!(false)));
    assert_eq!(
        (&chat["model"], &chat["last"]),
        (&json!("local/small"), &json!("It is empty."))
    );
    assert_eq!(chat["tokens"]["input"], 900);
    assert_eq!(
        (&chat["tokens"]["context"], &chat["tokens"]["window"]),
        (&json!(1_200), &json!(WINDOW))
    );
    assert_eq!(
        rows(&first),
        [
            "user: What is in a.rs?\nSay it.",
            "tool: read_file a.rs",
            "assistant: It is empty.",
            "run: discuss"
        ]
    );
    let run = first["items"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (&run["provider"], &run["label"]),
        (&json!("Argus agent"), &json!("small (this computer)"))
    );
    assert_eq!((&run["running"], &run["tokens"]["input"]), (&json!(false), &json!(900)));
    let asked = b.host.own_asked.lock().unwrap().clone();
    let (dir, ask) = &asked[0];
    assert_eq!((dir, ask.thread.as_deref()), (&b.repo(), None));
    assert!(ask.prompt.starts_with("<argus_context>") && ask.prompt.ends_with("What is in a.rs?\nSay it."));
    assert!(
        ask.prompt.contains("You can write code")
            && ask.prompt.contains("stay as they are")
            && !ask.prompt.contains("was said"),
        "{}",
        ask.prompt
    );
    assert!(!argus_board::is_board_prompt(&ask.prompt));

    // What is new since then, and all of it for a caller of another daemon.
    let (rev, epoch) = (first["rev"].as_u64().unwrap(), first["epoch"].as_str().unwrap());
    let news = |epoch: &str| {
        let path = format!("chat/{id}?after={rev}&epoch={epoch}");
        rows(&call(&b, "GET", &path, Value::Null).unwrap()).len()
    };
    assert_eq!((news(epoch), news("other")), (0, 4));

    // The next message goes into the same conversation, as it was typed.
    b.host.open_threads.lock().unwrap().push("a-1".into());
    send(&b, &id, json!({ "text": "And b.rs?" }));
    assert_eq!(rows(&page(&b, &id)).len(), 8);
    let ask = b.host.own_asked.lock().unwrap()[1].1.clone();
    assert_eq!((ask.thread.as_deref(), ask.prompt.as_str()), (Some("a-1"), "And b.rs?"));
    assert_eq!(page(&b, &id)["thread"]["tokens"]["input"], 1_800);
}

#[test]
fn a_greeting_gets_no_code_and_the_first_question_after_it_does() {
    let b = bench();
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nKnown.\n</argus_context>".into());
    b.host.open_threads.lock().unwrap().push("a-1".into());
    let id = begin(&b, json!({ "project_id": "p1", "text": "Can you write a code?" }));
    page(&b, &id);
    for text in ["Hello?", "What is in a.rs?", "thanks"] {
        send(&b, &id, json!({ "text": text }));
        page(&b, &id);
    }
    let asked = b.host.own_asked.lock().unwrap().clone();
    let prompts: Vec<&str> = asked.iter().map(|(_, ask)| ask.prompt.as_str()).collect();
    for (prompt, text) in prompts.iter().zip(["Can you write a code?", "Hello?"]) {
        assert!(
            !prompt.contains("Known.") && prompt.contains("use no tools") && prompt.ends_with(text),
            "{prompt}"
        );
        assert!(
            prompt.contains("You are a coding agent") && prompt.len() < 600,
            "{prompt}"
        );
    }
    // The same conversation, which was told nothing of the project yet.
    assert_eq!(asked[2].1.thread.as_deref(), Some("a-1"));
    assert!(
        prompts[2].starts_with("<argus_context>") && prompts[2].contains("You can write code"),
        "{}",
        prompts[2]
    );
    assert!(!prompts[2].contains("was said"), "it is above: {}", prompts[2]);
    assert_eq!(prompts[3], "thanks");

    // One that begins anew after a greeting still knows what was said.
    call(&b, "POST", &format!("chat/{id}/compact"), Value::Null).unwrap();
    send(&b, &id, json!({ "text": "Can you help me?" }));
    page(&b, &id);
    let ask = b.host.own_asked.lock().unwrap().last().unwrap().1.clone();
    assert!(
        ask.prompt.contains("What is in a.rs?") && ask.prompt.contains("use no tools"),
        "{}",
        ask.prompt
    );
}

#[test]
fn changes_are_made_in_a_worktree_of_the_chat() {
    let b = bench();
    let id = begin(&b, json!({ "project_id": "p1", "text": "Look at a.rs" }));
    page(&b, &id);
    b.host.open_threads.lock().unwrap().push("a-1".into());
    send(&b, &id, json!({ "text": "Add b", "access": "work" }));
    let done = page(&b, &id);
    let chat = &done["thread"];
    assert_eq!((&chat["access"], &chat["worktree"]), (&json!("work"), &json!(true)));
    let branch = chat["branch"].as_str().unwrap();
    assert!(branch.starts_with("argus/chat-look-at-a-rs"), "{branch}");
    let dir = std::path::PathBuf::from(chat["cwd"].as_str().unwrap());
    assert!(dir.join("new.rs").exists() && !b.repo().join("new.rs").exists());
    // The conversation is told once that it may write now.
    let ask = b.host.own_asked.lock().unwrap()[1].1.clone();
    assert!(
        ask.prompt.starts_with("Do what") && ask.prompt.ends_with("\n\nAdd b"),
        "{}",
        ask.prompt
    );
    send(&b, &id, json!({ "text": "And c" }));
    page(&b, &id);
    assert_eq!(b.host.own_asked.lock().unwrap()[2].1.prompt, "And c");
    assert_eq!(b.host.own_asked.lock().unwrap()[2].0, dir);
    // Back to reading it stays where the work is.
    send(&b, &id, json!({ "text": "Is it good?", "access": "read" }));
    assert_eq!(page(&b, &id)["thread"]["cwd"], json!(dir));
    assert_eq!(
        *b.host.own_writes.lock().unwrap(),
        [false, true, true, false],
        "as the user said it"
    );

    // Somebody removed the worktree: the next work gets a new one.
    git(&b.repo(), &["worktree", "remove", "--force", dir.to_str().unwrap()]);
    send(&b, &id, json!({ "text": "Once more", "access": "work" }));
    let done = page(&b, &id);
    let now = done["thread"]["cwd"].as_str().unwrap().to_string();
    assert!(now != dir.to_str().unwrap() && std::path::Path::new(&now).join("new.rs").exists());
    assert!(rows(&done).contains(&"note: The worktree of this chat is gone. The agent works in a new one.".into()));

    // A new conversation does not know what it did there, so it is told where to look.
    call(&b, "POST", &format!("chat/{id}/compact"), Value::Null).unwrap();
    send(&b, &id, json!({ "text": "What did you do?" }));
    page(&b, &id);
    let ask = b.host.own_asked.lock().unwrap().last().unwrap().1.clone();
    assert!(
        ask.prompt.contains("is in this worktree. See it with show_changes."),
        "{}",
        ask.prompt
    );
}

#[test]
fn a_folder_that_is_a_worktree_already_is_used() {
    let b = bench();
    let beside = b.host.dir.join("beside");
    git(
        &b.repo(),
        &["worktree", "add", "-q", "-b", "mine", beside.to_str().unwrap()],
    );
    b.host.projects.lock().unwrap()[0].worktrees.push(beside.clone());
    let id = begin(&b, json!({ "folder": beside, "text": "Add b", "access": "work" }));
    let done = page(&b, &id);
    assert_eq!(
        (&done["thread"]["cwd"], &done["thread"]["worktree"]),
        (&json!(beside), &json!(true))
    );
    assert_eq!(done["thread"]["project_id"], "p1");
    assert!(beside.join("new.rs").exists());
    // One of its own was asked for, also to read in.
    let id = begin(
        &b,
        json!({ "project_id": "p1", "place": "new_worktree", "branch": "mine", "text": "Read" }),
    );
    let done = page(&b, &id);
    assert_eq!(
        (&done["thread"]["access"], &done["thread"]["worktree"]),
        (&json!("read"), &json!(true))
    );
}

#[test]
fn a_long_chat_begins_a_new_conversation_with_the_last_of_it() {
    let b = bench();
    *b.host.own_size.lock().unwrap() = Some(1_000);
    let id = begin(&b, json!({ "project_id": "p1", "text": "The first question" }));
    page(&b, &id);
    b.host.open_threads.lock().unwrap().push("a-1".into());
    // Nearly all of a model's room is taken by now.
    *b.host.own_size.lock().unwrap() = Some(WINDOW * 7 / 10);
    send(&b, &id, json!({ "text": format!("Long {} end", "x".repeat(9_000)) }));
    page(&b, &id);
    *b.host.own_size.lock().unwrap() = Some(1_500);
    send(&b, &id, json!({ "text": "And now?" }));
    let done = page(&b, &id);
    let asked = b.host.own_asked.lock().unwrap().clone();
    assert_eq!(asked[1].1.thread.as_deref(), Some("a-1"));
    let ask = &asked[2].1;
    assert_eq!(ask.thread, None);
    assert!(ask
        .prompt
        .contains("the last of it:\n\nDeveloper: The first question\n\nYou: It is empty.\n\nDeveloper: Long xxx"));
    assert!(ask.prompt.contains("\n[…]\n") && ask.prompt.ends_with("The developer's message:\n\nAnd now?"));
    assert!(ask.prompt.len() < WINDOW as usize, "{}", ask.prompt.len());
    let note = "note: The agent goes on with a short form of this conversation.".to_string();
    assert!(rows(&done).contains(&note));

    // The user can have it so at once.
    b.host.open_threads.lock().unwrap().push("a-1".into());
    let chat = call(&b, "POST", &format!("chat/{id}/compact"), Value::Null).unwrap();
    assert_eq!(
        (&chat["state"], &chat["tokens"]["context"]),
        (&json!("idle"), &json!(0))
    );
    send(&b, &id, json!({ "text": "Go on" }));
    page(&b, &id);
    assert_eq!(b.host.own_asked.lock().unwrap()[3].1.thread, None);
}

#[test]
fn a_conversation_that_is_lost_is_told_anew_in_the_same_turn() {
    let b = bench();
    let id = begin(&b, json!({ "project_id": "p1", "text": "The first question" }));
    page(&b, &id);
    b.host.open_threads.lock().unwrap().push("a-1".into());
    *b.host.own.lock().unwrap() = Arc::new(|_, ask, _| match ask.thread {
        Some(_) => Worked {
            thread: None,
            thread_lost: true,
            requests: 0,
            ..Worked::failed(None, String::new())
        },
        None => answered("a-2", "Here."),
    });
    send(&b, &id, json!({ "text": "And now?" }));
    let done = page(&b, &id);
    assert_eq!(done["thread"]["state"], "idle", "{done}");
    let asked = b.host.own_asked.lock().unwrap().clone();
    assert_eq!(
        (asked[1].1.thread.as_deref(), asked[2].1.thread.as_deref()),
        (Some("a-1"), None)
    );
    assert!(asked[2].1.prompt.contains("Developer: The first question"));
}

#[test]
fn a_turn_can_be_stopped_and_fail() {
    let b = bench();
    *b.host.own.lock().unwrap() = Arc::new(|_, ask, _| {
        while !ask.cancel.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Worked {
            end: WorkEnd::Stopped,
            why: Some("It was stopped.".into()),
            ..answered("a-1", "")
        }
    });
    let id = begin(&b, json!({ "project_id": "p1", "text": "Wait" }));
    let send_path = format!("chat/{id}/send");
    let busy = call(&b, "POST", &send_path, json!({ "text": "More" })).unwrap_err();
    assert!(busy.starts_with("Argus's agent still works in this chat."), "{busy}");
    let busy = call(&b, "POST", &format!("chat/{id}/archive"), json!({ "archived": true })).unwrap_err();
    assert!(busy.starts_with("Argus's agent still works"), "{busy}");
    assert!(b.board.works_for(&*b.host, &["p1".into()]).unwrap());
    call(&b, "POST", &format!("chat/{id}/stop"), Value::Null).unwrap();
    let done = page(&b, &id);
    assert_eq!(
        (&done["thread"]["state"], &done["thread"]["error"]),
        (&json!("idle"), &Value::Null)
    );
    assert_eq!(rows(&done), ["user: Wait", "run: discuss"]);
    assert!(!b.board.works_for(&*b.host, &["p1".into()]).unwrap());

    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| Worked {
        end: WorkEnd::Failed,
        answer: None,
        why: Some("The model does not answer.".into()),
        ..answered("a-1", "")
    });
    send(&b, &id, json!({ "text": "More" }));
    let done = page(&b, &id);
    assert_eq!(
        (&done["thread"]["state"], &done["thread"]["error"]),
        (&json!("failed"), &json!("The model does not answer."))
    );
    assert!(rows(&done).contains(&"error: The model does not answer.".into()));
    // An agent that breaks leaves a chat that can go on.
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| panic!("a fault in this test"));
    send(&b, &id, json!({ "text": "More" }));
    assert_eq!(page(&b, &id)["thread"]["state"], "failed");
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| answered("a-3", "Here."));
    send(&b, &id, json!({ "text": "More" }));
    assert_eq!(page(&b, &id)["thread"]["state"], "idle");
}

#[test]
fn a_daemon_that_ended_in_a_turn_leaves_a_chat_that_goes_on() {
    let mut b = bench();
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| {
        std::thread::sleep(Duration::from_secs(600));
        answered("a-1", "")
    });
    let id = begin(&b, json!({ "project_id": "p1", "text": "Wait" }));
    until("the agent", || {
        (!b.host.own_asked.lock().unwrap().is_empty()).then_some(())
    });
    // Another daemon knows nothing of its runs. The first one is left as it is.
    std::mem::forget(std::mem::replace(&mut b.board, Board::new()));
    let names = b.board.recent_chats(&*b.host).unwrap();
    assert_eq!(names[0]["state"], "failed");
    let cut = "Argus ended while the agent worked. Send a message to go on.";
    let done = page(&b, &id);
    assert_eq!(done["thread"]["error"], cut);
    assert_eq!(rows(&done), ["user: Wait".to_string(), format!("error: {cut}")]);
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| answered("a-3", "Here."));
    send(&b, &id, json!({ "text": "Go on" }));
    let done = page(&b, &id);
    assert_eq!(done["thread"]["state"], "idle");
    assert!(b.host.own_asked.lock().unwrap()[1].1.prompt.contains("Developer: Wait"));
}

#[test]
fn what_is_not_possible_is_said_before_anything_begins() {
    let b = bench();
    let why = |body: Value| call(&b, "POST", "chat", body).unwrap_err();
    assert_eq!(why(json!({ "project_id": "p1", "text": " " })), "write a message first");
    assert!(why(json!({ "text": "Hi" })).starts_with("say where the agent works"));
    assert!(why(json!({ "project_id": "p1", "text": "Hi", "images": ["/a.png"] })).contains("cannot look at pictures"));
    let notes = why(json!({ "project_id": "p2", "text": "Hi" }));
    assert!(notes.starts_with("notes is not a git repository yet"), "{notes}");
    // A folder with repositories in it: one of them has to be chosen.
    let (around, inside) = (b.host.dir.join("work"), b.host.dir.join("work/api"));
    std::fs::create_dir_all(&inside).unwrap();
    git(&inside, &["init", "-q", "-b", "main"]);
    b.host.projects.lock().unwrap().push(ProjectInfo {
        id: "p3".into(),
        name: "work".into(),
        root: around,
        ..ProjectInfo::default()
    });
    let names = why(json!({ "project_id": "p3", "text": "Hi" }));
    assert!(names.starts_with("work holds the repositories api."), "{names}");
    let empty = why(json!({ "folder": inside, "text": "Hi" }));
    assert!(empty.ends_with("there is no commit in this folder yet"), "{empty}");
    commit(&inside, "b.rs", "fn b() {}\n");
    assert!(listed(&b, ChatsAsk::default()).is_empty(), "nothing is left of those");
    std::fs::create_dir_all(inside.join("src")).unwrap();
    let id = begin(&b, json!({ "folder": inside.join("src"), "text": "Hi" }));
    let done = page(&b, &id);
    assert_eq!(
        (&done["thread"]["cwd"], &done["thread"]["state"]),
        (&json!(inside), &json!("idle"))
    );

    let why = |path: &str, body: Value| call(&b, "POST", &format!("chat/{id}/{path}"), body).unwrap_err();
    assert!(
        why("send", json!({ "text": "Hi", "model": "gpt-6.2-sol" })).starts_with("This chat is one with Argus's agent")
    );
    assert!(why("fork", json!({})).contains("not possible"));
    assert!(why("name", json!({ "title": " " })).contains("a name"));
    assert!(call(&b, "GET", "chat/own-none", Value::Null)
        .unwrap_err()
        .contains("no such chat"));
    assert_eq!(listed(&b, ChatsAsk::default()).len(), 1);
}

#[test]
fn the_list_has_them_by_project_word_and_archive() {
    let b = bench();
    let one = begin(&b, json!({ "project_id": "p1", "text": "The first question" }));
    page(&b, &one);
    let two = begin(
        &b,
        json!({ "project_id": "p1", "text": "Another", "model": "local/other" }),
    );
    assert_eq!(page(&b, &two)["thread"]["model"], "local/other");
    let of = |projects: Option<&'static str>, search: &'static str, archived: bool| ChatsAsk {
        projects,
        search,
        archived,
    };
    assert_eq!(listed(&b, ChatsAsk::default()), ["Another", "The first question"]);
    assert_eq!(listed(&b, of(Some("p2,p1"), "", false)).len(), 2);
    assert!(listed(&b, of(Some("p2"), "", false)).is_empty());
    assert_eq!(listed(&b, of(None, "FIRST", false)), ["The first question"]);
    assert_eq!(listed(&b, of(None, "is empty", false)).len(), 2, "it was said in both");
    assert!(
        listed(&b, of(None, "em", false)).is_empty(),
        "two letters stand everywhere"
    );

    call(&b, "POST", &format!("chat/{one}/name"), json!({ "title": " Mine " })).unwrap();
    call(&b, "POST", &format!("chat/{one}/archive"), json!({ "archived": true })).unwrap();
    assert_eq!(listed(&b, ChatsAsk::default()), ["Another"]);
    assert_eq!(listed(&b, of(None, "", true)), ["Mine"]);
    assert_eq!(b.board.recent_chats(&*b.host).unwrap().len(), 1);
    let refused = call(&b, "POST", &format!("chat/{one}/send"), json!({ "text": "Hi" })).unwrap_err();
    assert!(refused.contains("archived"), "{refused}");

    // The project is listed under another id now.
    b.host.projects.lock().unwrap()[0].id = "p9".into();
    let formerly = HashMap::from([("p1".to_string(), "p9".to_string())]);
    b.board.gather(&*b.host, &formerly).unwrap();
    std::thread::sleep(Duration::from_millis(2_100));
    assert_eq!(listed(&b, of(Some("p9"), "", false)), ["Another"]);
}
