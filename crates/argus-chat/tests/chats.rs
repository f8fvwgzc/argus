//! The chat endpoints with a stand-in for Codex's server.

mod common;

use argus_chat::Chats;
use common::{is_alive, rows, Test};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::process::Command;
use std::time::{Duration, Instant};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

#[test]
fn the_page_says_how_codex_is() {
    let test = Test::new();
    test.write("slow", "1");
    let began = Instant::now();
    let first = test.get("chat");
    assert!(
        began.elapsed() < Duration::from_millis(900),
        "it does not wait for Codex"
    );
    assert_eq!(
        (&first["codex"]["ready"], text(&first["codex"]["error"])),
        (&json!(false), "")
    );
    assert!(text(&first["codex"]["path"]).ends_with("/codex"));
    let page = test.page(|page| page["codex"]["account"] == "ChatGPT Pro");
    assert!(!page.to_string().contains('@'), "nobody's address: {page}");
    let codex = &page["codex"];
    assert_eq!(
        (&codex["ready"], &codex["signed_in"], &codex["version"]),
        (&json!(true), &json!(true), &json!("0.160.0"))
    );
    assert_eq!((&page["through"], text(&page["route_note"])), (&json!(true), ""));
    assert_eq!(page["wrap"]["state"], "untrusted");
    assert!(text(&page["wrap"]["text"]).contains("/hooks"));
    assert_eq!(page["models"][0]["name"], "GPT-6.2 Sol");
    assert_eq!(
        page["defaults"],
        json!({ "model": "gpt-6.2-sol", "effort": "high", "access": "", "full_access": false })
    );
    assert_eq!(page["threads"], json!([]));
    let keys: Vec<&String> = page.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "codex",
            "through",
            "route_note",
            "wrap",
            "models",
            "defaults",
            "threads"
        ]
    );
    *test.host.elsewhere.lock().unwrap() = Some("Codex goes to the company's own address.".into());
    let page = test.get("chat");
    assert_eq!(
        (&page["through"], text(&page["route_note"])),
        (&json!(false), "Codex goes to the company's own address.")
    );
    assert_eq!(test.starts(), 1);
    // Rules that a company keeps in its cloud: only Codex itself can say them.
    let other = Test::new();
    other.write("rules", r#"{"allowedModelProviders":["gateway"]}"#);
    let page = other.page(|page| page["through"] == false);
    let why = "Your company decides which model providers Codex may use, so its requests do not go through Argus.";
    assert_eq!(text(&page["route_note"]), why);
    let started = test.read("started");
    assert!(
        started.contains("arg app-server\narg -c\narg thread_unload_delay_secs=0\n"),
        "{started}"
    );
    assert!(started.contains(&format!("home {}\n", test.host.codex.join("home").display())));
    assert!(started.contains(&format!("dir {}\n", test.host.data.display())));
    let hello = &test.heard("initialize")[0];
    assert_eq!(hello["clientInfo"]["name"], "argus");
}

#[test]
fn a_chat_from_its_first_message_on() {
    let test = Test::new();
    // Codex does not say the branch when a chat starts.
    let git = Command::new("git")
        .args(["init", "-q", "-b", "work"])
        .current_dir(&test.dir)
        .status();
    assert!(git.unwrap().success());
    let id = test.start("hello there");
    let chat = test.state(&id, "idle");
    let thread = &chat["thread"];
    assert_eq!(
        (text(&thread["title"]), text(&thread["last"])),
        ("hello there", "Hello.")
    );
    assert_eq!(
        (text(&thread["project"]), &thread["project_id"]),
        ("my app", &Value::Null)
    );
    assert_eq!((text(&thread["branch"]), text(&thread["source"])), ("work", "argus"));
    assert_eq!(
        (text(&thread["access"]), text(&thread["model"]), text(&thread["effort"])),
        ("work", "gpt-6.2-sol", "medium")
    );
    assert_eq!(
        thread["tokens"],
        json!({ "input": 1000, "cached": 100, "output": 10, "reasoning": 1, "context": 1010, "window": 258400 })
    );
    let kinds: Vec<(String, String)> = rows(&chat);
    let said = |kind: &str, text: &str| (kind.to_string(), text.to_string());
    assert_eq!(
        kinds,
        [
            said("user", "hello there"),
            said("assistant", "Hello."),
            said("run", "")
        ]
    );
    let run = &chat["items"][2];
    assert_eq!(
        (text(&run["provider"]), text(&run["label"])),
        ("Codex", "GPT-6.2 Sol · medium")
    );
    assert_eq!(
        (&run["ms"], &run["ok"], &run["tokens"]["reasoning"]),
        (&json!(476), &json!(true), &json!(1))
    );
    // What Codex was told.
    let start = &test.heard("thread/start")[0];
    let url = format!(
        "http://127.0.0.1:1/mcp?repo={}",
        test.dir.display().to_string().replace(' ', "%20")
    );
    let expected = json!({ "cwd": test.dir, "config": { "mcp_servers": { "local_graph": { "url": url } } },
                           "approvalPolicy": "on-request", "approvalsReviewer": "user", "sandbox": "workspace-write" });
    assert_eq!(*start, expected, "no model: Codex takes its own");
    let turn = &test.heard("turn/start")[0];
    assert_eq!(turn["input"], json!([{ "type": "text", "text": "hello there" }]));
    let keys: Vec<&String> = turn.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["threadId", "input", "clientUserMessageId"]);
    assert_eq!(test.host.prepared.lock().unwrap()[..], [&*test.dir]);
    // Only what is new, and everything for another epoch.
    let (rev, epoch) = (&chat["rev"], text(&chat["epoch"]));
    let none = test.get(&format!("chat/{id}?after={rev}&epoch={epoch}"));
    assert_eq!((&none["items"], &none["rev"]), (&json!([]), rev));
    let all = test.get(&format!("chat/{id}?after={rev}&epoch=other"));
    assert_eq!(all["items"], chat["items"]);
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello again" }));
    let next = test.until(&id, |chat| chat["items"].as_array().unwrap().len() == 6);
    let new = test.get(&format!("chat/{id}?after={rev}&epoch={epoch}"));
    assert_eq!(
        new["items"].as_array().unwrap()[..],
        next["items"].as_array().unwrap()[3..]
    );
    assert_eq!(
        new["items"][2]["tokens"]["input"], 1000,
        "of this turn, not of the chat"
    );
    assert_eq!(test.get("chat")["threads"][0], next["thread"]);
}

#[test]
fn what_the_user_picks_goes_to_codex() {
    let test = Test::new();
    test.write(
        "config",
        r#"{"sandbox_workspace_write":{"network_access":true,"writable_roots":["/cache"]}}"#,
    );
    let picture = test.dir.join("a.png");
    std::fs::write(&picture, "png").unwrap();
    let body = json!({ "folder": test.dir, "text": "hello", "images": [picture], "access": "ask", "model": "gpt-6-luna", "effort": "low" });
    let thread = test.post("chat", body);
    let id = text(&thread["id"]);
    let start = &test.heard("thread/start")[0];
    assert_eq!(
        (text(&start["model"]), text(&start["config"]["model_reasoning_effort"])),
        ("gpt-6-luna", "low")
    );
    assert_eq!(
        (text(&start["approvalPolicy"]), text(&start["sandbox"])),
        ("on-request", "read-only")
    );
    // Codex's cache at OpenAI is lost when they come with a message, so not then.
    let first = &test.heard("turn/start")[0];
    let keys: Vec<&String> = first.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["threadId", "input", "clientUserMessageId"]);
    assert_eq!(
        test.heard("turn/start")[0]["input"][1],
        json!({ "type": "localImage", "path": picture })
    );
    let chat = test.state(id, "idle");
    assert_eq!(
        (&chat["items"][0]["images"], text(&chat["thread"]["access"])),
        (&json!([picture]), "ask")
    );
    // Another access and level, with the user's own settings for writing.
    let send = format!("chat/{id}/send");
    let thread = test.post(
        &send,
        json!({ "text": "hello", "access": "work", "effort": "high", "model": "gpt-6.2-sol" }),
    );
    assert_eq!((text(&thread["access"]), text(&thread["effort"])), ("work", "high"));
    let turn = &test.heard("turn/start")[1];
    let sandbox = json!({ "type": "workspaceWrite", "writableRoots": ["/cache"], "networkAccess": true,
                          "excludeTmpdirEnvVar": false, "excludeSlashTmp": false });
    assert_eq!(
        (&turn["sandboxPolicy"], text(&turn["approvalPolicy"])),
        (&sandbox, "on-request")
    );
    assert_eq!(turn["approvalsReviewer"], "user");
    assert!(test.heard("thread/unsubscribe").is_empty(), "it stays open");
    assert_eq!((text(&turn["effort"]), text(&turn["model"])), ("high", "gpt-6.2-sol"));
    test.state(id, "idle");
    test.post(
        &send,
        json!({ "text": "hello", "access": "work", "effort": "high", "model": "gpt-6.2-sol" }),
    );
    let turn = &test.heard("turn/start")[2];
    let keys: Vec<&String> = turn.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["threadId", "input", "clientUserMessageId"], "nothing changed");
    for (body, why) in [
        (json!({ "text": " " }), "write a message first"),
        (
            json!({ "text": "x", "access": "full" }),
            "`access` must be read, ask, work or config",
        ),
        (
            json!({ "text": "x", "images": ["/no/such.png"] }),
            "there is no picture /no/such.png",
        ),
        (json!({ "text": 5 }), "the request cannot be read"),
        (Value::Null, "the request needs a JSON object"),
    ] {
        assert!(test.refused(&send, body).starts_with(why), "{why}");
    }
}

/// What Codex was told of the rights with each `method`: when it asks, who
/// answers, and the sandbox or the permission profile.
fn rights(test: &Test, method: &str) -> Vec<[String; 3]> {
    let asked = test.heard(method).into_iter();
    asked
        .map(|asked| {
            assert!(
                asked["sandbox"].is_null() || asked["permissions"].is_null(),
                "Codex takes one"
            );
            let sandbox = [
                &asked["sandbox"],
                &asked["permissions"],
                &asked["sandboxPolicy"]["type"],
            ];
            let sandbox = sandbox.map(text).concat();
            [
                text(&asked["approvalPolicy"]).into(),
                text(&asked["approvalsReviewer"]).into(),
                sandbox,
            ]
        })
        .collect()
}

fn three(approval: &str, reviewer: &str, sandbox: &str) -> [String; 3] {
    [approval, reviewer, sandbox].map(String::from)
}

#[test]
fn a_chat_that_only_reads_has_a_profile_of_its_own() {
    let test = Test::new();
    let start = |body: Value| {
        let thread = test.post("chat", body);
        test.state(text(&thread["id"]), "idle");
        text(&thread["id"]).to_string()
    };
    let id = start(json!({ "folder": test.dir, "text": "hello", "access": "read" }));
    let reads = three("never", "user", "argus-read-only");
    assert_eq!(rights(&test, "thread/start"), vec![reads.clone()]);
    // With a file that it may not read, no rule of Codex takes a command out of the sandbox.
    let profile = &test.heard("thread/start")[0]["config"]["permissions.argus-read-only"];
    let kept = test.host.codex.join("home/auth.json").display().to_string();
    assert_eq!(
        *profile,
        json!({ "extends": ":read-only", "filesystem": { kept: "deny" } })
    );
    // Nor does a tool run there that was allowed for always.
    let tool = |mode: &str| json!({ "tools": { "create_issue": { "approval_mode": mode } } });
    test.settings(json!({ "mcp_servers": { "tracker": tool("approve") } }));
    start(json!({ "folder": test.dir, "text": "hello", "access": "read" }));
    start(json!({ "folder": test.dir, "text": "hello", "access": "work" }));
    let started = test.heard("thread/start");
    let servers = |start: &Value| start["config"]["mcp_servers"].clone();
    let graph = servers(&started[0])["local_graph"].take();
    assert_eq!(
        servers(&started[1]),
        json!({ "tracker": tool("auto"), "local_graph": graph })
    );
    assert_eq!(servers(&started[2]), json!({ "local_graph": graph }));
    test.settings(json!({}));
    // That file stays closed as long as Codex has the thread open.
    let send = format!("chat/{id}/send");
    let level = |level: &str| {
        let thread = test.post(&send, json!({ "text": "hello", "access": level }));
        assert_eq!(text(&thread["access"]), level);
        test.state(&id, "idle");
    };
    level("work");
    level("read");
    level("config");
    assert_eq!(test.heard("thread/unsubscribe").len(), 3);
    let work = three("on-request", "user", "workspace-write");
    let own = three("on-request", "user", ":workspace");
    assert_eq!(rights(&test, "thread/resume"), [work, reads, own]);
    let none = three("", "", "");
    assert_eq!(rights(&test, "turn/start"), vec![none; 6]);
    // What works for the chat would end with it.
    let busy = test.start("leave it to an agent");
    test.until(&busy, |chat| rows(chat).iter().any(|row| row.0 == "run"));
    let send = format!("chat/{busy}/send");
    let reads = json!({ "text": "hello", "access": "read" });
    let why = "Codex still works in this chat. Stop it first, or wait until it is done.";
    assert_eq!(test.refused(&send, reads.clone()), why);
    test.post(&format!("chat/{busy}/stop"), json!({}));
    assert_eq!(test.post(&send, reads)["access"], "read");
}

#[test]
fn what_codex_gives_is_what_the_page_says() {
    let test = Test::new();
    let new = |level: &str| json!({ "folder": test.dir, "text": "hello", "access": level });
    let given = |approval: &str, reviewer: &str, sandbox: &str| {
        let (sandbox, profile) = (json!({ "type": sandbox }), json!({ "id": ":x", "extends": null }));
        test.write("rights", &format!(
            r#""approvalPolicy":"{approval}","approvalsReviewer":"{reviewer}","sandbox":{sandbox},"activePermissionProfile":{profile}"#
        ));
    };
    // The rules of a company give more than the user has picked: no word of it is sent.
    given("on-request", "user", "workspaceWrite");
    for (level, name) in [("read", "Read only"), ("ask", "Ask before changes")] {
        assert_eq!(
            test.refused("chat", new(level)),
            format!(
                "The rules of your company give Codex more rights than \u{201c}{name}\u{201d} says. \
                     Pick \u{201c}As set in Codex\u{201d} to work with them."
            )
        );
    }
    given("on-request", "auto_review", "workspaceWrite");
    test.refused("chat", new("work"));
    assert!(test.heard("turn/start").is_empty());
    let closed = test.heard("thread/unsubscribe");
    assert_eq!(closed.len(), 3, "and Codex closes them again");
    assert_eq!(test.get("chat")["threads"], json!([]));
    // They give less: the chat goes on with that, and says so.
    given("on-request", "user", "readOnly");
    let thread = test.post("chat", new("work"));
    let id = text(&thread["id"]);
    assert_eq!(thread["access"], "ask");
    let chat = test.state(id, "idle");
    let note = "The rules of your company do not allow \u{201c}Work in the folder\u{201d} here. \
                This chat has \u{201c}Ask before changes\u{201d}.";
    assert_eq!(rows(&chat)[0], ("note".into(), note.into()));
    // A chat that is opened again is asked about as well.
    test.post(&format!("chat/{id}/release"), json!({}));
    given("on-request", "user", "workspaceWrite");
    let turns = test.heard("turn/start").len();
    test.refused(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    assert_eq!(test.heard("turn/start").len(), turns);
    let thread = test.post(
        &format!("chat/{id}/send"),
        json!({ "text": "hello", "access": "config" }),
    );
    assert_eq!(thread["access"], "config", "whatever the settings say");
}

#[test]
fn the_rules_of_a_company_name_the_profiles() {
    let test = Test::new();
    let rules =
        r#"{"allowedPermissionProfiles":{":workspace":true,":read-only":true},"defaultPermissions":":workspace"}"#;
    test.write("rules", rules);
    let mut ids = Vec::new();
    for level in ["read", "ask", "work"] {
        let thread = test.post("chat", json!({ "folder": test.dir, "text": "hello", "access": level }));
        assert_eq!(thread["access"], level);
        test.state(text(&thread["id"]), "idle");
        ids.push(text(&thread["id"]).to_string());
    }
    let reads = [
        three("never", "user", ":read-only"),
        three("on-request", "user", ":read-only"),
    ];
    let work = three("on-request", "user", ":workspace");
    assert_eq!(rights(&test, "thread/start"), [&reads[..], &[work]].concat());
    // In an open chat, too, by the name of the profile: a sandbox would go past the rules.
    let send = format!("chat/{}/send", ids[2]);
    test.post(&send, json!({ "text": "hello", "access": "ask" }));
    test.state(&ids[2], "idle");
    assert_eq!(rights(&test, "turn/start")[3], reads[1]);
    let forbidden = "invalid thread settings override: Configured value for `permission_profile` is disallowed by requirements; falling back from `:workspace` to required value `:read-only`.";
    test.write("forbidden", forbidden);
    let why = test.refused(&send, json!({ "text": "hello", "access": "work" }));
    assert_eq!(
        why,
        "The rules of your company do not allow what you picked. Pick something else."
    );
    assert_eq!(test.get(&format!("chat/{}", ids[2]))["thread"]["access"], "ask");
    // One that begins or ends to only read is opened anew.
    test.post(&send, json!({ "text": "hello", "access": "read" }));
    test.state(&ids[2], "idle");
    assert_eq!(rights(&test, "thread/resume"), [reads[0].clone()]);
    // And one that gets the company's own profile: in a turn Codex refuses the name.
    let rules = r#"{"allowedPermissionProfiles":{"corp":true,":read-only":true},"defaultPermissions":"corp"}"#;
    test.write("rules", rules);
    let send = format!("chat/{}/send", ids[1]);
    let thread = test.post(&send, json!({ "text": "hello", "access": "work" }));
    assert_eq!(thread["access"], "work");
    test.state(&ids[1], "idle");
    assert_eq!(
        rights(&test, "thread/resume")[1],
        three("on-request", "user", ":workspace")
    );
    let send = format!("chat/{}/send", ids[2]);
    // Rules that are not known are not the same as none: a sandbox would be sent then.
    test.write("unread", "failed to read configuration layers");
    let why = test.refused(&send, json!({ "text": "hello", "access": "work" }));
    assert!(why.contains("failed to read"), "{why}");
}

#[test]
fn as_set_in_codex_is_what_a_terminal_does() {
    let test = Test::new();
    let settings =
        json!({ "approval_policy": "untrusted", "approvals_reviewer": "auto_review", "default_permissions": "dev" });
    test.settings(settings);
    let thread = test.post(
        "chat",
        json!({ "folder": test.dir, "text": "hello", "access": "config" }),
    );
    let id = text(&thread["id"]);
    test.state(id, "idle");
    let none = three("", "", "");
    let own = three("untrusted", "auto_review", "dev");
    assert_eq!(
        rights(&test, "thread/start"),
        vec![none.clone()],
        "Codex reads them itself"
    );
    // Later it would go by what the chat had, not by what they say now.
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    assert_eq!(
        (rights(&test, "thread/fork"), &copy["access"]),
        (vec![own.clone()], &json!("config"))
    );
    test.post(&format!("chat/{id}/release"), json!({}));
    let send = format!("chat/{id}/send");
    test.post(&send, json!({ "text": "hello" }));
    test.state(id, "idle");
    // A profile can keep files from Codex, which stay so in an open chat.
    test.post(&send, json!({ "text": "hello", "access": "work" }));
    test.state(id, "idle");
    test.post(&send, json!({ "text": "hello", "access": "config" }));
    test.state(id, "idle");
    let work = three("on-request", "user", "workspace-write");
    assert_eq!(rights(&test, "thread/resume"), [own.clone(), work, own]);
    assert_eq!(rights(&test, "turn/start"), vec![none; 4]);
    // By its file it looks like another level that means the same now.
    let file = test.host.codex.join(format!("rollout.{id}.jsonl"));
    let write = |turn: &str, sandbox: &str, profile: Value| {
        let turn = json!({ "turn_id": turn, "approval_policy": "on-request", "sandbox_policy": { "type": sandbox },
                           "active_permission_profile": profile });
        std::fs::write(
            &file,
            json!({ "type": "turn_context", "payload": turn }).to_string() + "\n",
        )
        .unwrap();
    };
    write("turn-4", "workspace-write", Value::Null);
    test.post(&format!("chat/{id}/release"), json!({}));
    let chat = test.get(&format!("chat/{id}"));
    assert_eq!(chat["thread"]["access"], "config");
    // In a terminal somebody picked less for it and went on.
    write("elsewhere", "read-only", json!({ "id": ":read-only" }));
    test.until(id, |chat| chat["thread"]["access"] == "ask");
}

#[test]
fn a_chat_from_a_terminal_keeps_what_was_picked_there() {
    for (sandbox, profile, access) in [
        ("read-only", ":read-only", "ask"),
        ("workspace-write", ":workspace", "work"),
        // Only the settings have this one.
        ("workspace-write", "dev", "config"),
    ] {
        let test = Test::new();
        test.settings(json!({ "approval_policy": "never", "sandbox_mode": "danger-full-access" }));
        let file = test.host.codex.join("rollout.stored-1.jsonl");
        let turn = json!({ "turn_id": "T1", "approval_policy": "on-request", "approvals_reviewer": "user",
                           "sandbox_policy": { "type": sandbox }, "active_permission_profile": { "id": profile } });
        std::fs::write(
            &file,
            json!({ "type": "turn_context", "payload": turn }).to_string() + "\n",
        )
        .unwrap();
        test.write("cwd.stored-1", &test.dir.display().to_string());
        let listed = json!({ "id": "stored-1", "cwd": test.dir, "path": file, "createdAt": 5, "updatedAt": 9 });
        test.write("list", &listed.to_string());
        assert_eq!(test.get("chat/threads")["threads"][0]["access"], access);
        assert_eq!(test.get("chat/stored-1")["thread"]["access"], access);
        if access != "config" {
            test.post("chat/stored-1/send", json!({ "text": "hello" }));
            test.state("stored-1", "idle");
            assert_eq!(rights(&test, "thread/resume"), [three("on-request", "user", sandbox)]);
        }
    }
}

#[test]
fn a_reviewer_of_codex_leaves_a_row() {
    let test = Test::new();
    let id = test.start("review it");
    let chat = test.state(&id, "idle");
    assert_eq!(
        rows(&chat)[1],
        ("note".into(), "Codex's own reviewer allowed `npm install`.".into())
    );
    assert_eq!(rows(&chat).len(), 3, "once");
}

#[test]
fn a_refusal_of_codexs_reviewer_says_why() {
    let test = Test::new();
    let id = test.start("denied it is");
    let chat = test.state(&id, "idle");
    let notes: Vec<String> = rows(&chat)
        .into_iter()
        .filter_map(|(kind, text)| (kind == "note").then_some(text))
        .collect();
    assert_eq!(
        notes,
        [
            "Codex's own reviewer refused `npm install`: Nobody asked for that.",
            "Codex's own reviewer gave no answer about `npm install`: The usage limit has been reached",
            "Agent helper: Codex's own reviewer refused `npm install`: Not in the task.",
            "Agent helper: Automatic approval review rejected too many approval requests for this turn (3 consecutive); \
             interrupting the turn.",
            "Automatic approval review rejected too many approval requests for this turn (3 consecutive, 3 in the last \
             50 reviews); interrupting the turn.",
        ]
    );
}

#[test]
fn codex_does_not_trust_a_folder_by_itself() {
    let test = Test::new();
    // Nobody has decided about the folder.
    test.write("config", "{}");
    let id = test.start("hello");
    let chat = test.state(&id, "idle");
    // Codex trusts one where a thread may write from its start on. This one may from its first turn on.
    let reads = three("on-request", "user", "read-only");
    assert_eq!(rights(&test, "thread/start"), vec![reads.clone()]);
    assert_eq!(rights(&test, "turn/start"), [three("", "", "workspaceWrite")]);
    assert_eq!(chat["thread"]["access"], "work");
    assert!(rows(&chat).iter().all(|row| row.0 != "note"), "{chat}");
    test.post(&format!("chat/{id}/release"), json!({}));
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    test.state(&id, "idle");
    let writes = three("on-request", "user", "workspace-write");
    assert_eq!(rights(&test, "thread/resume"), vec![writes.clone()]);
    assert_eq!(rights(&test, "turn/start")[1], three("", "", ""));
    // The rules of a company can add to it, which Codex says before the first turn.
    let given = |reviewer: &str| {
        let sandbox = r#""sandbox":{"type":"readOnly"}"#;
        test.write(
            "rights",
            &format!(r#""approvalPolicy":"on-request","approvalsReviewer":"{reviewer}",{sandbox}"#),
        );
    };
    let new = json!({ "folder": test.dir, "text": "hello" });
    given("auto_review");
    let why = test.refused("chat", new.clone());
    assert!(why.contains("than \u{201c}Work in the folder\u{201d} says"), "{why}");
    assert_eq!(test.heard("turn/start").len(), 2);
    // Where they leave no more than reading a turn that asks for more would be refused.
    test.write("rules", r#"{"allowedSandboxModes":["read-only"]}"#);
    given("user");
    assert_eq!(test.post("chat", new)["access"], "ask");
    assert_eq!(rights(&test, "thread/start")[1..], [reads, writes]);
    assert_eq!(rights(&test, "turn/start")[2], three("", "", ""));
    assert!(!test.host.codex.join("trusted").exists());
}

#[test]
fn settings_in_the_folder_wait_for_a_yes() {
    let test = Test::new();
    test.write("config", "{}");
    let codex = test.dir.join(".codex");
    std::fs::create_dir(&codex).unwrap();
    let new = |more: Value| {
        let mut body = json!({ "folder": test.dir, "text": "hello" });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let settings = r#"{"mcp_servers":{"db":{"command":"npx","args":["-y","db"]}},"model":"x"}"#;
    std::fs::write(codex.join("config.json"), settings).unwrap();
    let why = "This folder has its own settings for Codex (in .codex), which you have not allowed yet. They start \
               \u{201c}npx -y db\u{201d} and set \u{201c}model\u{201d}. Trust the folder if this is what you want, or start \
               without them.";
    assert_eq!(test.refused("chat", new(json!({}))), why);
    // A level of Codex's own settings that lets it write is no better.
    test.write("config", r#"{"sandbox_mode":"workspace-write"}"#);
    assert_eq!(test.refused("chat", new(json!({ "access": "config" }))), why);
    let call = argus_projects::Call {
        method: "POST",
        path: "chat",
        query: "",
        body: &new(json!({})),
        local: true,
    };
    let host: std::sync::Arc<dyn argus_chat::Host> = test.host.clone();
    let error = test.chats.handle(&host, &call).unwrap_err();
    assert_eq!(argus_chat::needs(&error), Some("trust"));
    assert_eq!(argus_chat::needs(&anyhow::anyhow!(why)), None);
    assert!(test.heard("thread/start").is_empty() && test.host.prepared.lock().unwrap().is_empty());
    // Where Codex may not write it does not trust the folder either.
    for level in ["read", "ask"] {
        test.post("chat", new(json!({ "access": level })));
    }
    test.write("config", "{}");
    test.post("chat", new(json!({ "access": "config" })));
    // The user has read it, and wants the chat without them, or with them.
    let trusted = test.host.codex.join("trusted");
    let thread = test.post("chat", new(json!({ "trust": false })));
    assert_eq!((text(&thread["access"]), trusted.exists()), ("work", false));
    test.post("chat", new(json!({ "trust": true })));
    assert!(trusted.exists());
    let started = rights(&test, "thread/start");
    assert_eq!((&*started[3][2], &*started[4][2]), ("read-only", "workspace-write"));
    assert!(test.heard("thread/start").iter().all(|ask| ask.get("trust").is_none()));
    test.start("hello");
}

#[test]
fn a_new_worktree_is_looked_at_as_well() {
    let test = Test::new();
    test.write("config", "{}");
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args);
        let out = git.current_dir(&test.dir).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "start"]);
    // Only the branch has the settings.
    git(&["checkout", "-q", "-b", "with"]);
    std::fs::create_dir(test.dir.join(".codex")).unwrap();
    std::fs::write(test.dir.join(".codex/config.json"), r#"{"model":"x"}"#).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "settings"]);
    git(&["checkout", "-q", "main"]);
    *test.host.projects.lock().unwrap() = vec![argus_projects::ProjectInfo {
        id: "p1".into(),
        name: "app".into(),
        root: test.dir.clone(),
        git: true,
        worktrees: vec![test.dir.clone()],
        ..Default::default()
    }];
    let before = (git(&["branch", "--list"]), git(&["worktree", "list"]));
    let body = json!({ "project_id": "p1", "place": "new_worktree", "branch": "with", "text": "hello" });
    let why = test.refused("chat", body.clone());
    assert!(why.contains("They set \u{201c}model\u{201d}."), "{why}");
    assert_eq!(
        (git(&["branch", "--list"]), git(&["worktree", "list"])),
        before,
        "nothing is left of it"
    );
    assert!(test.heard("thread/start").is_empty());
    let mut agreed = body;
    agreed["trust"] = json!(true);
    let thread = test.post("chat", agreed);
    assert!(text(&thread["cwd"]).ends_with("/worktrees/app/chat-hello"), "{thread}");
}

#[test]
fn a_command_waits_for_a_click() {
    let test = Test::new();
    let id = test.start("ask me");
    let chat = test.state(&id, "waiting");
    let question = &chat["questions"][0];
    assert_eq!(
        (
            text(&question["kind"]),
            text(&question["command"]),
            text(&question["reason"])
        ),
        ("command", "npm test", "May I?")
    );
    let choices: Vec<(&str, &str)> = question["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (text(&c["id"]), text(&c["label"])))
        .collect();
    let expected = [
        ("accept", "Yes"),
        ("accept_always", "Yes, and always for `npm test`"),
        ("decline", "No, go on without it"),
        ("cancel", "No, and stop"),
    ];
    assert_eq!(choices, expected);
    assert_eq!(test.get("chat")["threads"][0]["state"], "waiting");
    let answer = format!("chat/{id}/answer");
    for body in [
        json!({ "question": "q1", "choice": "accept" }),
        json!({ "question": question["id"], "choice": "yes" }),
        json!({ "question": question["id"] }),
        json!({ "choice": "accept" }),
        json!({}),
    ] {
        test.refused(&answer, body);
    }
    assert_eq!(test.read("answers"), "", "nothing of that is a yes");
    let click = json!({ "question": question["id"], "choice": "accept_always" });
    test.post(&answer, click.clone());
    assert!(
        test.refused(&answer, click).contains("not open any more"),
        "one click, one answer"
    );
    let chat = test.state(&id, "idle");
    assert_eq!(chat["questions"], json!([]));
    let decision = json!({ "acceptWithExecpolicyAmendment": { "execpolicy_amendment": ["npm", "test"] } });
    let answers: Vec<Value> = test
        .read("answers")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(answers, [json!({ "id": 0, "result": { "decision": decision } })]);
}

#[test]
fn a_change_is_shown_before_it_is_made() {
    let test = Test::new();
    let id = test.start("edit it");
    let chat = test.state(&id, "waiting");
    let question = &chat["questions"][0];
    assert_eq!(text(&question["kind"]), "edit");
    let files = json!([{ "path": "app.py", "kind": "changed", "added": 1, "removed": 1 }]);
    assert_eq!(question["files"], files);
    assert_eq!(
        text(&question["diff"]),
        "--- a/app.py\n+++ b/app.py\n@@ -1 +1 @@\n-a\n+b"
    );
    assert_eq!(
        (&chat["items"][1]["files"], &chat["items"][1]["running"]),
        (&files, &json!(true))
    );
    test.post(
        &format!("chat/{id}/answer"),
        json!({ "question": question["id"], "choice": "decline" }),
    );
    test.state(&id, "idle");
    assert!(test.read("answers").contains(r#""decision":"decline""#));
}

#[test]
fn a_message_goes_into_the_running_turn_and_a_stop_ends_it() {
    let test = Test::new();
    let id = test.start("wait");
    let send = format!("chat/{id}/send");
    test.until(&id, |chat| chat["items"][1]["running"] == true);
    // Another level cannot count for the turn that runs, so nothing is sent.
    let why = "Codex still works in this chat. Stop it first, or wait until it is done.";
    assert_eq!(test.refused(&send, json!({ "text": "more", "access": "read" })), why);
    assert!(test.heard("turn/steer").is_empty());
    let thread = test.post(&send, json!({ "text": "more", "access": "work", "model": "other" }));
    assert_eq!(
        (text(&thread["state"]), text(&thread["access"])),
        ("running", "work"),
        "the model stays in a turn"
    );
    let steer = &test.heard("turn/steer")[0];
    assert_eq!(
        (text(&steer["expectedTurnId"]), &steer["model"]),
        ("turn-1", &Value::Null)
    );
    let chat = test.until(&id, |chat| chat["items"][2]["running"] == false);
    assert_eq!(rows(&chat)[2], ("user".into(), "more".into()));
    // One that the model does not read before the stop.
    test.post(&send, json!({ "text": "later on" }));
    let chat = test.get(&format!("chat/{id}"));
    assert_eq!(chat["items"][3]["running"], true);
    let thread = test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(text(&thread["state"]), "idle");
    let chat = test.get(&format!("chat/{id}"));
    let ok: Vec<bool> = chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["ok"] == true)
        .collect();
    assert_eq!(ok, [true, false, true, false, true, false]);
    assert!(rows(&chat)[4].1.contains("did not read the last message"));
    assert_eq!(chat["items"][5]["kind"], "run");
    // Nothing runs: a stop is no error, and Codex is not asked.
    test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(test.heard("turn/interrupt").len(), 1);
    // The turn ends while the message is on its way.
    test.post(&send, json!({ "text": "wait" }));
    test.post(&send, json!({ "text": "done" }));
    test.state(&id, "idle");
    test.post(&send, json!({ "text": "hello" }));
    test.until(&id, |chat| text(&chat["thread"]["last"]) == "Hello.");
}

#[test]
fn a_command_outlives_its_turn() {
    let test = Test::new();
    let id = test.start("serve the app");
    let row = |chat: &Value, args: &str| {
        let mut rows = chat["items"].as_array().unwrap().iter();
        let row = rows.rfind(|row| row["args"] == args).unwrap();
        (
            text(&row["text"]).to_string(),
            row["running"] == true,
            row["ok"] == true,
        )
    };
    let (runs, stopped) = ((String::new(), true, true), ("stopped".to_string(), false, false));
    let chat = test.state(&id, "idle");
    assert_eq!(row(&chat, "npm run dev"), runs, "it did not fail");
    // It would end with this server, so a new setting waits.
    let limit = ("model_auto_compact_token_limit".into(), json!(150_000));
    test.host.options.lock().unwrap().push(limit);
    test.get("chat");
    test.post(&format!("chat/{id}/send"), json!({ "text": "wait" }));
    test.until(&id, |chat| rows(chat).last().unwrap().1 == "sleep 9");
    // Codex leaves the command of the stopped turn running. The user does not.
    let stop = format!("chat/{id}/stop");
    assert_eq!(text(&test.post(&stop, json!({}))["state"]), "idle");
    let chat = test.until(&id, |chat| !row(chat, "sleep 9").1);
    assert_eq!(
        (row(&chat, "sleep 9"), row(&chat, "npm run dev")),
        (stopped.clone(), runs)
    );
    let last = chat["items"].as_array().unwrap().last().unwrap();
    assert_eq!((text(&last["kind"]), text(&last["text"])), ("run", "stopped"));
    assert_eq!(test.starts(), 1);
    // With no turn left, a stop is for what goes on without one.
    test.post(&stop, json!({}));
    let chat = test.until(&id, |chat| !row(chat, "npm run dev").1);
    assert_eq!(row(&chat, "npm run dev"), stopped);
    assert_eq!(test.heard("turn/interrupt").len(), 1);
    test.page(|_| test.starts() == 2);
    // It ends with the chat, which is no failure either.
    for (what, body) in [("release", json!({})), ("archive", json!({ "archived": true }))] {
        let id = test.start("serve the app");
        test.state(&id, "idle");
        // It is read again then. What was seen here says more than what is stored.
        let turn = format!("turn-{}", test.read("turns").trim());
        let stored = json!({ "id": turn, "status": "completed", "items": [] });
        test.write(&format!("turns.{id}"), &stored.to_string());
        test.post(&format!("chat/{id}/{what}"), body);
        let chat = test.get(&format!("chat/{id}"));
        assert_eq!(row(&chat, "npm run dev"), stopped, "{what}");
    }
}

#[test]
fn a_command_that_had_to_ask_outlives_its_turn_as_well() {
    let test = Test::new();
    let answer = |id: &str, choice: &str| {
        let chat = test.state(id, "waiting");
        let answer = json!({ "question": chat["questions"][0]["id"], "choice": choice });
        test.post(&format!("chat/{id}/answer"), answer);
        test.state(id, "idle")
    };
    let row = |chat: &Value| {
        let row = &chat["items"][1];
        assert_eq!(row["args"], "npm run dev");
        (
            text(&row["text"]).to_string(),
            row["running"] == true,
            row["ok"] == true,
        )
    };
    let (runs, stopped) = ((String::new(), true, true), ("stopped".to_string(), false, false));
    let id = test.start("allow the server");
    assert_eq!(row(&answer(&id, "accept")), runs, "it did not fail");
    test.post(&format!("chat/{id}/stop"), json!({}));
    let chat = test.until(&id, |chat| !row(chat).1);
    assert_eq!(row(&chat), stopped);
    let ended = &test.heard("thread/backgroundTerminals/terminate")[0];
    assert_eq!(ended["processId"], "1", "the name that Codex has for it");
    // One that was refused does not go on, and neither does one that nobody has answered.
    let id = test.start("allow the server");
    let (_, runs, ok) = row(&answer(&id, "decline"));
    assert_eq!((runs, ok), (false, false));
    let id = test.start("allow the server");
    test.state(&id, "waiting");
    test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(row(&test.state(&id, "idle")), stopped);
    assert_eq!(test.heard("thread/backgroundTerminals/terminate").len(), 1);
}

#[test]
fn a_stop_in_the_question_of_an_mcp_server_stops_as_well() {
    let test = Test::new();
    for (choice, stops) in [("decline", 0), ("cancel", 1)] {
        let id = test.start("form of a server");
        let chat = test.state(&id, "waiting");
        let question = &chat["questions"][0];
        assert_eq!(text(&question["kind"]), "mcp");
        let answer = json!({ "question": question["id"], "choice": choice });
        test.post(&format!("chat/{id}/answer"), answer);
        test.state(&id, "idle");
        assert!(test.read("answers").contains(&format!(r#""action":"{choice}""#)));
        assert_eq!(test.heard("turn/interrupt").len(), stops, "{choice}");
    }
}

#[test]
fn what_a_hook_refuses_is_said() {
    let test = Test::new();
    let id = test.start("hooked");
    let chat = test.state(&id, "idle");
    let said = [
        ("user", "hooked"),
        ("note", "A hook refused what Codex wanted to do: Not this command."),
        ("note", "A hook had Codex go on: Look at the tests too."),
        ("assistant", "Hello."),
        ("run", ""),
    ];
    assert_eq!(
        rows(&chat),
        said.map(|(kind, text)| (kind.to_string(), text.to_string()))
    );
}

#[test]
fn a_tool_that_is_slower_than_its_turn_has_not_failed() {
    let test = Test::new();
    let id = test.start("slow tool");
    let chat = test.state(&id, "idle");
    let row = &chat["items"][1];
    assert_eq!((text(&row["tool"]), &row["ok"]), ("demo look", &json!(true)), "{row}");
    // One that nobody allowed never began.
    let id = test.start("wipe it");
    let row = &test.state(&id, "idle")["items"][1];
    assert_eq!((text(&row["tool"]), &row["ok"]), ("demo wipe", &json!(false)), "{row}");
    assert_eq!(text(&row["output"]), "Not done: nobody said yes.");
}

#[test]
fn codex_can_die_in_the_middle() {
    let test = Test::new();
    let other = test.start("hello");
    test.state(&other, "idle");
    let id = test.start("die now");
    let chat = test.state(&id, "failed");
    assert_eq!(
        text(&chat["thread"]["error"]),
        "Codex ended unexpectedly. Send a message to go on."
    );
    assert_eq!(rows(&chat).last().unwrap().0, "error");
    let page = test.get("chat");
    let states: Vec<&str> = page["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| text(&t["state"]))
        .collect();
    assert!(states.contains(&"failed") && states.contains(&"idle"), "{states:?}");
    // It starts again for the next message, and goes on with the same thread.
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    test.until(&id, |chat| text(&chat["thread"]["last"]) == "Hello.");
    assert_eq!(test.state(&id, "idle")["thread"]["error"], "");
    let resume = &test.heard("thread/resume")[0];
    let keys: Vec<&String> = resume.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "threadId",
            "excludeTurns",
            "config",
            "approvalPolicy",
            "approvalsReviewer",
            "sandbox"
        ],
        "no model: the chat has its own"
    );
    assert_eq!(
        (text(&resume["sandbox"]), text(&resume["approvalPolicy"])),
        ("workspace-write", "on-request")
    );
}

#[test]
fn a_codex_that_does_not_start_is_not_started_in_a_loop() {
    let test = Test::new();
    test.write("broken", "Error: config.toml:3: \u{1b}[31munknown key\u{1b}[0m\n");
    test.page(|page| text(&page["codex"]["error"]) == "Codex did not start: Error: config.toml:3: unknown key");
    for _ in 0..20 {
        test.get("chat");
        test.try_call("GET", "chat/threads", Value::Null).unwrap_err();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(test.starts(), 1);
    // Somebody who wants something gets another try.
    std::fs::remove_file(test.host.codex.join("broken")).unwrap();
    let id = test.start("hello");
    test.state(&id, "idle");
    assert_eq!(test.starts(), 2);
    assert_eq!(test.get("chat")["codex"]["error"], "");
    // One that ends as soon as it is ready.
    let test = Test::new();
    test.write("weak", "");
    let why = "Codex ended unexpectedly. It is started again with your next message.";
    let page = test.page(|page| page["codex"]["error"] != "");
    assert_eq!(
        (text(&page["codex"]["error"]), &page["codex"]["ready"]),
        (why, &json!(false))
    );
    assert_eq!(test.refused("chat", json!({ "folder": test.dir, "text": "x" })), why);
}

#[test]
fn nobody_waits_for_ever_for_a_codex_that_takes_long_to_start() {
    let test = Test::new();
    test.write("slow", "60");
    let began = std::time::Instant::now();
    let why = test.refused("chat", json!({ "folder": test.dir, "text": "hello" }));
    assert_eq!(why, "Codex is still starting. Try again in a moment.");
    assert!(began.elapsed() < Duration::from_secs(40), "{:?}", began.elapsed());
    assert_eq!(test.starts(), 1);
}

#[test]
fn a_variable_that_was_missing_can_be_set() {
    let test = Test::new();
    let id = test.start("needs a key");
    let chat = test.state(&id, "failed");
    let why = "Missing environment variable: `COMPANY_KEY`.";
    assert_eq!(text(&chat["thread"]["error"]), why);
    test.get("chat");
    assert_eq!(test.starts(), 1, "nothing helps before the user has set it");
    // Codex has the variables it was started with.
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    test.until(&id, |chat| text(&chat["thread"]["last"]) == "Hello.");
    assert_eq!(test.starts(), 2);
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    test.state(&id, "idle");
    assert_eq!(test.starts(), 2);
}

#[test]
fn two_callers_at_once_get_one_server_and_one_turn() {
    let test = Test::new();
    test.write("slow", "0.2");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| test.get("chat"));
            scope.spawn(|| test.get("chat/threads"));
        }
        scope.spawn(|| test.start("hello"));
        scope.spawn(|| test.start("hello"));
    });
    assert_eq!(test.starts(), 1);
    assert_eq!(test.heard("thread/start").len(), 2);
    let id = test.start("hello");
    test.state(&id, "idle");
    let turns = test.heard("turn/start").len();
    let send = format!("chat/{id}/send");
    std::thread::scope(|scope| {
        for text in ["wait", "wait too", "wait three"] {
            let (test, send) = (&test, &send);
            scope.spawn(move || test.post(send, json!({ "text": text })));
        }
    });
    assert_eq!(
        test.heard("turn/start").len(),
        turns + 1,
        "the others go into the same turn"
    );
    assert_eq!(test.heard("turn/steer").len(), 2);
    let chat = test.until(&id, |chat| {
        chat["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["kind"] != "user" || row["running"] == false)
    });
    assert_eq!(rows(&chat).iter().filter(|row| row.0 == "user").count(), 4);
}

#[test]
fn closing_ends_the_turns_and_what_does_not_end_by_itself() {
    let test = Test::new();
    assert!(test.chats_close() < Duration::from_millis(50), "nothing runs");
    let test = Test::new();
    test.start("wait");
    assert!(test.chats_close() < Duration::from_secs(2));
    assert!(
        test.read("started").contains("end"),
        "its input was closed, it was not killed"
    );
    assert!(test
        .refused("chat", json!({ "folder": test.dir, "text": "x" }))
        .contains("about to end"));
    let test = Test::new();
    test.write("stubborn", "");
    test.start("wait");
    let took = test.chats_close();
    assert!(took < Duration::from_millis(4_700), "{took:?}");
    assert!(!is_alive(test.read("child").trim()), "what it started is gone too");
}

impl Test {
    fn chats_close(&self) -> Duration {
        let began = Instant::now();
        self.chats.close();
        began.elapsed()
    }
}

#[test]
fn a_project_keeps_its_own_compaction_limit() {
    let test = Test::new();
    // Nobody has decided about the folder.
    test.write("config", "{}");
    *test.host.options.lock().unwrap() = vec![
        ("openai_base_url".into(), json!("http://127.0.0.1:1/v1")),
        ("model_auto_compact_token_limit".into(), json!(150_000)),
    ];
    let given = |method: &str| -> Vec<Value> {
        let asked = test.heard(method).into_iter();
        asked
            .map(|mut asked| asked["config"]["model_auto_compact_token_limit"].take())
            .collect()
    };
    let shown = |id: &str| test.state(id, "idle")["thread"]["compact_limit"].clone();
    let (ours, none) = (json!(150_000), Value::Null);
    let one = test.start("hello");
    assert_eq!(shown(&one), none);
    test.post(&format!("chat/{one}/fork"), json!({}));
    std::fs::create_dir(test.dir.join(".codex")).unwrap();
    let own = json!({ "model_auto_compact_token_limit": 100_000 });
    std::fs::write(test.dir.join(".codex/config.json"), own.to_string()).unwrap();
    // Codex leaves it out as long as it does not trust the folder.
    let new = |more: Value| {
        let mut ask = json!({ "folder": test.dir, "text": "hello" });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        text(&test.post("chat", ask)["id"]).to_string()
    };
    let reads = new(json!({ "access": "read" }));
    let without = new(json!({ "trust": false }));
    let with = new(json!({ "trust": true }));
    assert_eq!(
        [&reads, &without, &with].map(|id| shown(id)),
        [none.clone(), none.clone(), json!(100_000)]
    );
    assert_eq!(
        given("thread/start"),
        [ours.clone(), ours.clone(), ours.clone(), none.clone()]
    );
    test.write("trusted", "");
    test.post(&format!("chat/{reads}/fork"), json!({}));
    assert_eq!(given("thread/fork"), [ours.clone(), none.clone()]);
    // A chat that is open has what counted when it was opened.
    assert_eq!(shown(&reads), none);
    test.post(&format!("chat/{reads}/release"), json!({}));
    assert_eq!(shown(&reads), 100_000);
    test.post(&format!("chat/{reads}/send"), json!({ "text": "hello" }));
    test.until(&reads, |chat| text(&chat["thread"]["last"]) == "Hello.");
    assert_eq!((given("thread/resume"), shown(&reads)), (vec![none], json!(100_000)));
    // The one Codex of all chats gets the address, and no limit: that would win over the project's.
    let started = test.read("started");
    assert!(
        started.contains("arg openai_base_url=\"http://127.0.0.1:1/v1\"\n"),
        "{started}"
    );
    assert!(!started.contains("compact"), "{started}");
}

#[test]
fn a_new_setting_waits_until_nothing_runs() {
    let test = Test::new();
    let id = test.start("wait");
    test.host
        .options
        .lock()
        .unwrap()
        .push(("model_auto_compact_token_limit".into(), json!(150_000)));
    for _ in 0..10 {
        test.get("chat");
    }
    test.post(&format!("chat/{id}/send"), json!({ "text": "more" }));
    assert_eq!(test.starts(), 1, "a turn runs");
    test.post(&format!("chat/{id}/stop"), json!({}));
    test.page(|_| test.starts() == 2);
    test.page(|page| page["codex"]["ready"] == true);
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    test.until(&id, |chat| text(&chat["thread"]["last"]) == "Hello.");
    let opened = test.heard("thread/resume");
    assert_eq!(opened.len(), 1, "opened again in the new one");
    assert_eq!(opened[0]["config"]["model_auto_compact_token_limit"], 150_000);
    // Another Codex in the same place.
    test.install_again();
    test.page(|_| test.starts() == 3);
    test.page(|page| page["codex"]["ready"] == true);
    // With the server the answer of an agent would be lost, which waits for the next message.
    let send = |words: &str| {
        test.post(&format!("chat/{id}/send"), json!({ "text": words }));
        test.state(&id, "idle")
    };
    send("unasked, look");
    test.post(&format!("chat/{id}/name"), json!({ "title": "With an agent" }));
    test.install_again();
    for _ in 0..10 {
        test.get("chat");
    }
    assert_eq!(test.starts(), 3, "nobody but the page has asked");
    let chat = send("hello");
    let mut rows = rows(&chat).into_iter();
    assert!(!rows.any(|row| row.0 == "note" && row.1.starts_with("An agent answered too late")));
    test.page(|_| test.starts() == 4);
    // What the user sets counts at once.
    test.page(|page| page["codex"]["ready"] == true);
    send("unasked, look");
    test.post(&format!("chat/{id}/name"), json!({ "title": "With an agent" }));
    test.host.options.lock().unwrap().pop();
    test.page(|_| test.starts() == 5);
}

#[test]
fn what_is_missing_is_said_with_what_to_do() {
    let test = Test::new();
    *test.host.installed.lock().unwrap() = false;
    let error = test.get("chat")["codex"]["error"].clone();
    assert!(text(&error).starts_with("Codex is not installed. Install"), "{error}");
    assert_eq!(
        test.refused("chat", json!({ "folder": test.dir, "text": "x" })),
        text(&error)
    );
    *test.host.installed.lock().unwrap() = true;
    test.write("version", "0.149.2");
    let page = test.page(|page| text(&page["codex"]["error"]).contains("too old"));
    assert!(text(&page["codex"]["error"]).contains("Codex 0.149.2 is too old for chats, they need 0.160.0 or newer."));
    assert_eq!(
        (&page["codex"]["ready"], &page["codex"]["version"]),
        (&json!(false), &json!("0.149.2"))
    );
    let test = Test::new();
    test.write("signed-out", "");
    let page = test.page(|page| page["codex"]["ready"] == true);
    let why = "Codex is not signed in. Run `codex login` in a terminal.";
    assert_eq!(
        (&page["codex"]["signed_in"], text(&page["codex"]["error"])),
        (&json!(false), why)
    );
    assert_eq!(test.refused("chat", json!({ "folder": test.dir, "text": "x" })), why);
    std::fs::remove_file(test.host.codex.join("signed-out")).unwrap();
    let id = test.start("hello");
    test.state(&id, "idle");
}

#[test]
fn the_home_folder_is_not_for_writing() {
    let test = Test::new();
    let home = std::env::home_dir().unwrap();
    for folder in [json!("/"), json!(home), json!(home.parent())] {
        let why = test.refused("chat", json!({ "folder": folder, "text": "hello" }));
        assert!(why.contains("too much to work in"), "{why}");
    }
    let id = test.post("chat", json!({ "folder": "/", "text": "hello", "access": "read" }));
    let id = text(&id["id"]);
    test.state(id, "idle");
    let why = test.refused(&format!("chat/{id}/send"), json!({ "text": "hello", "access": "work" }));
    assert!(why.contains("too much to work in"), "{why}");
    // One that began in a terminal goes on there with what it has, or with less.
    test.settings(json!({ "approval_policy": "never", "sandbox_mode": "danger-full-access" }));
    test.write("cwd.elsewhere", "/");
    let send = |access: &str| {
        let body = json!({ "text": "hello", "access": access });
        let sent = test.try_call("POST", "chat/elsewhere/send", body);
        test.state("elsewhere", "idle");
        sent.map(|thread| text(&thread["access"]).to_string())
    };
    let context = json!({ "turn_id": "T1", "approval_policy": "never", "sandbox_policy": { "type": "danger-full-access" }, "model": "gpt-6.2-sol", "effort": "high" });
    let line = json!({ "timestamp": "2026-12-24T07:02:57.000Z", "type": "turn_context", "payload": context });
    test.write("rollout.elsewhere.jsonl", &format!("{line}\n"));
    assert_eq!(test.get("chat/elsewhere")["thread"]["access"], "config");
    assert!(send("work").unwrap_err().contains("too much to work in"));
    assert_eq!(send("ask").unwrap(), "ask");
    assert!(send("config").unwrap_err().contains("too much to work in"));
    for (body, why) in [
        (json!({ "text": "x" }), "say where Codex works"),
        (
            json!({ "folder": "/no/such", "text": "x" }),
            "there is no folder /no/such",
        ),
        (json!({ "folder": "here", "text": "x" }), "there is no folder here"),
        (json!({ "project_id": "p9", "text": "x" }), "there is no project p9"),
        (
            json!({ "folder": test.dir, "place": "new_worktree", "text": "x" }),
            "a worktree needs a project with git",
        ),
        (
            json!({ "folder": test.dir, "place": "cloud", "text": "x" }),
            "`place` must be folder or new_worktree",
        ),
    ] {
        assert!(test.refused("chat", body).starts_with(why), "{why}");
    }
    assert_eq!(test.heard("thread/start").len(), 1);
}

#[test]
fn an_agent_asks_in_the_chat_it_works_for() {
    for (message, agent) in [
        ("agent, look", "helper"),
        ("early agent, look", "helper"),
        ("team, look", "helper/reader"),
        ("older agent, look", "look at the tests"),
    ] {
        let test = Test::new();
        let id = test.start(message);
        let chat = test.state(&id, "waiting");
        let question = &chat["questions"][0];
        assert_eq!(
            (text(&question["command"]), text(&question["agent"])),
            ("make", agent),
            "{message}"
        );
        let page = test.get("chat");
        assert_eq!(
            page["threads"].as_array().unwrap().len(),
            1,
            "it has no page of its own"
        );
        test.post(
            &format!("chat/{id}/answer"),
            json!({ "question": question["id"], "choice": "accept" }),
        );
        let answered = test.until(&id, |_| !test.read("answers").is_empty());
        assert_eq!(answered["questions"], json!([]), "{message}");
        let answer: Value = serde_json::from_str(&test.read("answers")).unwrap();
        assert_eq!(
            answer,
            json!({ "id": 0, "result": { "decision": "accept" } }),
            "{message}"
        );
    }
}

#[test]
fn a_chat_is_at_work_as_long_as_its_agents_are() {
    let test = Test::new();
    let id = test.start("team, look");
    let chat = test.state(&id, "waiting");
    let own = rows(&chat);
    assert_eq!(own[1], ("tool".to_string(), "helper".to_string()));
    assert_eq!(own.last().unwrap().0, "run", "its own turn is over");
    let question = &chat["questions"][0]["id"];
    test.post(
        &format!("chat/{id}/answer"),
        json!({ "question": question, "choice": "accept" }),
    );
    // The one that asked is done, the one it worked for is not.
    let page = test.page(|page| page["threads"][0]["state"] == "running");
    assert_eq!(text(&page["threads"][0]["id"]), id);
    test.refused(&format!("chat/{id}/archive"), json!({ "archived": true }));
    let thread = test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(text(&thread["state"]), "idle");
}

#[test]
fn a_chat_that_is_opened_slowly_is_not_open_elsewhere() {
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    test.post(&format!("chat/{id}/release"), json!({}));
    let locks = test.host.codex.join("home/thread-writer-locks");
    std::fs::create_dir(&locks).unwrap();
    let lock = std::fs::File::create(locks.join(format!("{id}.lock"))).unwrap();
    lock.try_lock().unwrap();
    test.state(&id, "elsewhere");
    // Codex locks it at once and answers when its MCP servers are there.
    test.write("not-yet", "");
    std::thread::scope(|s| {
        let sent = s.spawn(|| test.post(&format!("chat/{id}/send"), json!({ "text": "hello again" })));
        test.until(&id, |_| !test.heard("thread/resume").is_empty());
        test.state(&id, "idle");
        std::fs::remove_file(test.host.codex.join("not-yet")).unwrap();
        sent.join().unwrap();
    });
    test.until(&id, |chat| rows(chat).iter().any(|row| row.1 == "hello again"));
}

#[test]
fn another_sign_in_is_used_with_the_next_message() {
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    let send = |text: &str| test.post(&format!("chat/{id}/send"), json!({ "text": text }));
    // `codex login` writes this file, and Codex itself when it gets a new token.
    let mut count = 0;
    let mut login = || {
        count += 1;
        test.write("home/auth.json", &format!("made up {count}"));
    };
    login();
    test.get("chat");
    test.get("chat/threads");
    test.get(&format!("chat/{id}"));
    assert_eq!(test.starts(), 1, "nobody needs it yet");
    send("hello again");
    assert_eq!(test.starts(), 2);
    test.state(&id, "idle");
    send("serve the app");
    test.state(&id, "idle");
    assert_eq!(test.starts(), 2, "it is the same file still");
    // What works goes on, a command of an earlier turn too.
    login();
    send("wait");
    send("go on");
    assert_eq!(test.starts(), 2);
    let stop = format!("chat/{id}/stop");
    test.post(&stop, json!({}));
    send("hello");
    test.state(&id, "idle");
    assert_eq!(test.starts(), 2, "npm run dev runs");
    test.post(&stop, json!({}));
    send("hello");
    test.state(&id, "idle");
    assert_eq!(test.starts(), 3);
}

#[test]
fn a_message_that_codex_works_with_is_no_failure() {
    let test = Test::new();
    // It begins and does not say that it took the message.
    let id = test.start("hello unanswered");
    let chat = test.state(&id, "idle");
    let said = |text: &str| rows(&chat).iter().filter(|row| row.1 == text).count();
    assert_eq!((said("hello unanswered"), said("Hello.")), (1, 1));
    test.post(&format!("chat/{id}/send"), json!({ "text": "wait unanswered" }));
    assert_eq!(text(&test.state(&id, "running")["thread"]["title"]), "hello unanswered");
    let stopped = test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(text(&stopped["state"]), "idle");
}

#[test]
fn a_missing_mcp_server_is_said_once() {
    let test = Test::new();
    test.write("no-server", "");
    let id = test.start("hello");
    test.state(&id, "idle");
    let stored = json!({ "id": "turn-1", "status": "completed", "completedAt": 1_766_570_009, "items": [] });
    test.write(&format!("turns.{id}"), &stored.to_string());
    test.post(&format!("chat/{id}/release"), json!({}));
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello again" }));
    assert_eq!(test.heard("thread/resume").len(), 1, "it is opened anew");
    let chat = test.until(&id, |chat| rows(chat).iter().filter(|row| row.0 == "run").count() == 2);
    let notes = |chat: &Value| -> Vec<String> {
        let notes = rows(chat).into_iter().filter(|row| row.0 == "note");
        notes.map(|note| note.1).collect()
    };
    let why = "The MCP server demo did not start: No such file or directory (os error 2).";
    assert_eq!(notes(&chat), [why]);
    // Codex says it of a copy before that has a name here, and rows.
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = test.get(&format!("chat/{}", text(&copy["id"])));
    let kinds: Vec<String> = rows(&copy).into_iter().map(|row| row.0).collect();
    assert_eq!(
        (notes(&copy), kinds),
        (vec![why.to_string()], vec!["run".to_string(), "note".to_string()])
    );
}

#[test]
fn what_argus_cannot_do_is_refused_and_shown() {
    let test = Test::new();
    let id = test.start("odd things");
    let chat = test.state(&id, "idle");
    let note = rows(&chat).into_iter().find(|row| row.0 == "note").unwrap();
    assert!(note.1.contains("item/tool/call"), "{note:?}");
    let answer: Value = serde_json::from_str(test.read("answers").lines().next().unwrap()).unwrap();
    assert_eq!((&answer["id"], &answer["error"]["code"]), (&json!(0), &json!(-32601)));
}

#[test]
fn a_stop_ends_what_the_agents_do_as_well() {
    let test = Test::new();
    let id = test.start("agent, look");
    test.state(&id, "waiting");
    let why = "Codex still works in this chat. Stop it first, or wait until it is done.";
    for (what, body) in [
        ("compact", json!({})),
        ("release", json!({})),
        ("archive", json!({ "archived": true })),
    ] {
        assert_eq!(test.refused(&format!("chat/{id}/{what}"), body), why, "{what}");
    }
    let thread = test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(text(&thread["state"]), "idle");
    let stopped = test.heard("turn/interrupt");
    let stopped: Vec<&str> = stopped.iter().map(|turn| text(&turn["threadId"])).collect();
    assert_eq!(stopped, [id.as_str(), "agent-1"], "the chat first");
    test.post(&format!("chat/{id}/release"), json!({}));
    let closed = test.heard("thread/unsubscribe");
    let closed: Vec<&str> = closed.iter().map(|thread| text(&thread["threadId"])).collect();
    assert_eq!(closed, ["agent-1", id.as_str()], "its agent first");

    // One that has an agent of its own, and one whose turn Codex has not told of yet.
    for (message, agents) in [("team, look", 2), ("new agent, look", 1)] {
        let test = Test::new();
        let id = test.start(message);
        test.until(&id, |chat| rows(chat).len() > 1 && chat["thread"]["state"] != "idle");
        let thread = test.post(&format!("chat/{id}/stop"), json!({}));
        assert_eq!(text(&thread["state"]), "idle", "{message}");
        let stopped = test.heard("turn/interrupt");
        let stopped = stopped.iter().map(|turn| text(&turn["threadId"]));
        let stopped: HashSet<&str> = stopped.filter(|thread| *thread != id).collect();
        assert_eq!(stopped.len(), agents, "{message}");
    }
}

#[test]
fn a_stop_ends_what_codex_begins_after_it() {
    for (late, command) in [("sleep 8", "sleep 8"), ("agent", "sleep 7")] {
        let test = Test::new();
        let id = test.start("wait");
        test.until(&id, |chat| chat["items"][1]["running"] == true);
        test.write("late", late);
        let thread = test.post(&format!("chat/{id}/stop"), json!({}));
        assert_eq!(text(&thread["state"]), "idle", "it does not wait for that");
        let runs = || {
            let files = std::fs::read_dir(&test.host.codex).unwrap();
            let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
            names.filter(|name| name.starts_with("process.")).count()
        };
        // Its number is the second one: the stop ended the first.
        test.until(&id, |_| test.read("processes").trim() == "2" && runs() == 0);
        test.until(&id, |chat| chat["left"] == json!([]));
        let chat = test.state(&id, "idle");
        let row = |chat: &Value| {
            let mut rows = chat["items"].as_array().unwrap().iter();
            rows.find(|row| row["args"] == command).cloned()
        };
        let stopped = test.heard("turn/interrupt");
        let stopped: Vec<&str> = stopped.iter().map(|turn| text(&turn["threadId"])).collect();
        if late == "agent" {
            assert_eq!(stopped, [id.as_str(), "agent-9"]);
            assert_eq!(row(&chat), None);
        } else {
            assert_eq!(stopped, [id.as_str()]);
            let is_stopped = |row: Value| row["running"] == false && row["text"] == "stopped";
            test.until(&id, |chat| row(chat).is_some_and(is_stopped));
        }
    }
}

#[test]
fn a_command_that_an_agent_left_is_shown_and_can_be_stopped() {
    let test = Test::new();
    let id = test.start("behind, please");
    let chat = test.state(&id, "idle");
    let left = json!([{ "agent": "helper", "command": "npm run dev" }]);
    assert_eq!(chat["left"], left);
    assert!(
        chat["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["running"] != true),
        "{chat}"
    );
    test.post(&format!("chat/{id}/stop"), json!({}));
    assert_eq!(test.get(&format!("chat/{id}"))["left"], json!([]));
    assert!(!test.host.codex.join("process.1").exists());
    // One that an agent has begun and still works with is part of its work.
    let id = test.start("wait");
    test.until(&id, |chat| chat["items"][1]["running"] == true);
    assert_eq!(test.get(&format!("chat/{id}"))["left"], json!([]));
}

#[test]
fn another_level_counts_for_the_agents_as_well() {
    let test = Test::new();
    let id = test.start("behind, please");
    test.state(&id, "idle");
    let send = format!("chat/{id}/send");
    let closed = || {
        let closed = test.heard("thread/unsubscribe").into_iter();
        let closed = closed.map(|thread| text(&thread["threadId"]).to_string());
        closed.collect::<Vec<_>>()
    };
    test.post(&send, json!({ "text": "hello" }));
    test.state(&id, "idle");
    assert!(closed().is_empty(), "the level is the same");
    // As long as Codex has the chat open, it gives an agent the rights again that it was started
    // with, also when it was closed meanwhile.
    let thread = test.post(&send, json!({ "text": "hello", "access": "ask" }));
    assert_eq!(thread["access"], "ask");
    let chat = test.state(&id, "idle");
    assert_eq!(closed(), ["agent-1", id.as_str()]);
    assert_eq!(chat["left"], json!([]), "with what the agent left");
    let opened = || rights(&test, "thread/resume");
    assert_eq!(opened(), [three("on-request", "user", "read-only")]);
    test.post(&send, json!({ "text": "hello", "access": "work" }));
    test.state(&id, "idle");
    assert_eq!(closed().len(), 2, "no agent was open since");
    assert_eq!(
        rights(&test, "turn/start")[3],
        three("on-request", "user", "workspaceWrite")
    );
    // One that Codex closed by itself, to have its place for others, counts too.
    test.post(&send, json!({ "text": "done-agent, look" }));
    test.state(&id, "idle");
    test.post(&send, json!({ "text": "hello", "access": "ask" }));
    test.state(&id, "idle");
    assert_eq!(closed()[2..], [id.as_str()], "the agent is closed already");
    assert_eq!(opened()[1], three("on-request", "user", "read-only"));
    // One that works is not taken away under its work.
    let test = Test::new();
    let id = test.start("leave it to an agent");
    test.until(&id, |chat| rows(chat).iter().any(|row| row.0 == "run"));
    let send = format!("chat/{id}/send");
    let why = "Codex still works in this chat. Stop it first, or wait until it is done.";
    assert_eq!(test.refused(&send, json!({ "text": "hello", "access": "ask" })), why);
    test.post(&send, json!({ "text": "hello" }));
    assert_eq!(test.get(&format!("chat/{id}"))["thread"]["access"], "work");
}

#[test]
fn agents_that_codex_opened_by_itself_are_closed_as_well() {
    let test = Test::new();
    let id = test.start("again, please");
    test.state(&id, "idle");
    let closed = || {
        let closed = test.heard("thread/unsubscribe").into_iter();
        let closed = closed.map(|thread| text(&thread["threadId"]).to_string());
        closed.collect::<Vec<_>>()
    };
    let send = format!("chat/{id}/send");
    test.post(&send, json!({ "text": "hello", "access": "ask" }));
    test.state(&id, "idle");
    let mut all = closed();
    all.sort();
    assert_eq!(all, ["agent-1", "agent-2", &id], "the third one is not this chat's");
    // They go with the chat too: another Codex could not go on with one of them.
    test.post(&send, json!({ "text": "again" }));
    test.state(&id, "idle");
    test.post(&format!("chat/{id}/release"), json!({}));
    let mut all = closed().split_off(3);
    all.sort();
    assert_eq!(all, ["agent-1", "agent-2", &id]);
}

#[test]
fn an_older_agent_takes_another_level_while_it_is_open() {
    let test = Test::new();
    let id = test.start("keep an agent");
    test.state(&id, "idle");
    let send = |id: &str, access: &str| {
        test.post(&format!("chat/{id}/send"), json!({ "text": "hello", "access": access }));
        test.state(id, "idle");
    };
    let told = || {
        let told = rights(&test, "thread/settings/update").into_iter();
        let agents = test.heard("thread/settings/update").into_iter();
        let agents = agents.map(|agent| text(&agent["threadId"]).to_string());
        agents.zip(told).collect::<Vec<_>>()
    };
    let closed = || {
        let closed = test.heard("thread/unsubscribe").into_iter();
        closed
            .map(|thread| text(&thread["threadId"]).to_string())
            .collect::<Vec<_>>()
    };
    let agent = |sandbox: &str| ("agent-1".to_string(), three("on-request", "user", sandbox));
    send(&id, "ask");
    send(&id, "work");
    // Codex would count each closing as one more agent, until it had no place for another one.
    assert_eq!(told(), [agent("readOnly"), agent("workspaceWrite")]);
    assert!(closed().is_empty());
    // One that the model has closed comes back with what the chat has then.
    test.post(&format!("chat/{id}/send"), json!({ "text": "shut it" }));
    test.state(&id, "idle");
    send(&id, "ask");
    assert_eq!((told().len(), closed().len()), (2, 0));
    // A chat that only reads is opened anew, with all that belongs to it.
    test.post(&format!("chat/{id}/send"), json!({ "text": "reopen it" }));
    test.state(&id, "idle");
    send(&id, "read");
    assert_eq!((told().len(), closed()), (2, vec!["agent-1".to_string(), id.clone()]));
}

#[test]
fn a_yes_for_the_chat_ends_with_a_stricter_level() {
    let test = Test::new();
    let closed = || {
        let closed = test.heard("thread/unsubscribe").into_iter();
        let closed = closed.map(|thread| text(&thread["threadId"]).to_string());
        closed.collect::<Vec<_>>()
    };
    let send = |id: &str, message: &str, access: &str| {
        test.post(&format!("chat/{id}/send"), json!({ "text": message, "access": access }));
    };
    let choose = |id: &str, choice: &str| {
        let question = test.state(id, "waiting")["questions"][0]["id"].clone();
        let answer = json!({ "question": question, "choice": choice });
        test.post(&format!("chat/{id}/answer"), answer);
    };
    // Codex goes on without a question as long as it has the chat open.
    let id = test.start("edit it");
    choose(&id, "accept_session");
    test.state(&id, "idle");
    send(&id, "hello", "work");
    test.state(&id, "idle");
    send(&id, "edit it", "ask");
    assert_eq!(closed(), [id.as_str()]);
    let ask = three("on-request", "user", "read-only");
    assert_eq!(rights(&test, "thread/resume"), [ask]);
    // It is forgotten now, and a yes for one time leaves nothing.
    choose(&id, "accept");
    test.state(&id, "idle");
    send(&id, "hello", "work");
    test.state(&id, "idle");
    send(&id, "hello", "ask");
    test.state(&id, "idle");
    assert_eq!(closed().len(), 1);
    // What an agent may do for the rest of the chat counts too.
    let id = test.start("older, look");
    choose(&id, "accept_session");
    test.post(&format!("chat/{id}/stop"), json!({}));
    send(&id, "hello", "ask");
    test.state(&id, "idle");
    assert_eq!(closed()[1..], ["agent-1", id.as_str()]);
}

#[test]
fn a_copy_and_its_original_give_their_level_to_the_agents_of_both() {
    let test = Test::new();
    let id = test.start("keep an agent");
    test.state(&id, "idle");
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = text(&copy["id"]).to_string();
    let send = |id: &str, body: Value| {
        test.post(&format!("chat/{id}/send"), body);
        test.state(id, "idle");
    };
    let told = || rights(&test, "thread/settings/update").split_off(0);
    let of = |sandbox: &str| three("on-request", "user", sandbox);
    // The first question is only whether it is an older one.
    let nothing = || ["", "", ""].map(String::from);
    send(&copy, json!({ "text": "hello", "access": "ask" }));
    assert_eq!(told(), [nothing(), of("readOnly")]);
    send(&id, json!({ "text": "hello" }));
    assert_eq!(told()[2..], [nothing(), of("workspaceWrite")]);
    // While the copy works, what it may do is the most for the agents of both.
    send(&copy, json!({ "text": "hello", "access": "read" }));
    let closed = || test.heard("thread/unsubscribe").len();
    assert_eq!(
        (told().len(), closed()),
        (5, 2),
        "the copy was opened anew, and the agent let go"
    );
    // What the agent asks comes up in the chat that gave it the work, and goes with it.
    let test = Test::new();
    let id = test.start("keep an agent");
    test.state(&id, "idle");
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = text(&copy["id"]).to_string();
    for (asks, rests) in [(&copy, &id), (&id, &copy)] {
        test.post(&format!("chat/{asks}/send"), json!({ "text": "more, please" }));
        let chat = test.state(asks, "waiting");
        assert_eq!(text(&chat["questions"][0]["agent"]), "look at the tests");
        assert_eq!(test.state(rests, "idle")["questions"], json!([]));
        test.post(&format!("chat/{asks}/stop"), json!({}));
        test.state(asks, "idle");
    }
    // One that works stays open, and its next turn has as much of the level as a turn can have.
    let test = Test::new();
    let id = test.start("older, look");
    test.state(&id, "waiting");
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = text(&copy["id"]).to_string();
    test.post(
        &format!("chat/{copy}/send"),
        json!({ "text": "hello", "access": "read" }),
    );
    test.state(&copy, "idle");
    let told = rights(&test, "thread/settings/update");
    assert_eq!(told, [nothing(), three("never", "user", "readOnly")]);
    let closed = test.heard("thread/unsubscribe");
    assert_eq!(
        closed.iter().map(|one| text(&one["threadId"])).collect::<Vec<_>>(),
        [copy]
    );
    // Since the start of the engine nobody has looked at the one this is a copy of, and the
    // model gave work to an agent of that one.
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    test.write(&format!("copied.{id}"), "\"thread-9\"");
    for (file, words) in [
        ("parent.agent-9", "\"thread-9\""),
        ("loaded.agent-9", ""),
        ("older.agent-9", ""),
    ] {
        test.write(file, words);
    }
    for thread in ["thread-9", "agent-9"] {
        test.write(&format!("cwd.{thread}"), &test.dir.to_string_lossy());
    }
    test.post(&format!("chat/{id}/release"), json!({}));
    test.post(&format!("chat/{id}/send"), json!({ "text": "hello", "access": "ask" }));
    test.state(&id, "idle");
    let told = rights(&test, "thread/settings/update");
    assert_eq!(told, [nothing(), of("readOnly")]);
    // Without a relative nobody is asked.
    let alone = Test::new();
    let id = alone.start("keep an agent");
    alone.state(&id, "idle");
    alone.post(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    alone.state(&id, "idle");
    assert!(alone.heard("thread/settings/update").is_empty());
}

#[test]
fn a_copy_of_a_copy_belongs_to_the_first_one() {
    let mut test = Test::new();
    let first = test.start("keep an agent");
    test.state(&first, "idle");
    let copy_of = |test: &Test, id: &str| {
        let copy = test.post(&format!("chat/{id}/fork"), json!({}));
        text(&copy["id"]).to_string()
    };
    let second = copy_of(&test, &first);
    let third = copy_of(&test, &second);
    // After a new start of the engine nobody looks at the one in between.
    test.chats = Chats::new();
    for (file, words) in [
        ("parent.agent-1", format!("\"{first}\"")),
        ("loaded.agent-1", String::new()),
        ("cwd.agent-1", test.dir.to_string_lossy().to_string()),
    ] {
        test.write(file, &words);
    }
    let send = |id: &str, access: &str| {
        test.post(&format!("chat/{id}/send"), json!({ "text": "hello", "access": access }));
        test.state(id, "idle");
    };
    let told = || {
        let told = rights(&test, "thread/settings/update").into_iter();
        told.filter(|told| !told[0].is_empty()).collect::<Vec<_>>()
    };
    let of = |sandbox: &str| three("on-request", "user", sandbox);
    send(&third, "ask");
    assert_eq!(told(), [of("readOnly")]);
    send(&first, "work");
    assert_eq!(told(), [of("readOnly"), of("workspaceWrite")]);
    send(&third, "ask");
    assert_eq!(told().len(), 3);
    let read = test.heard("thread/read").into_iter();
    let read = read.filter(|asked| asked["threadId"] == second.as_str());
    assert_eq!(read.count(), 1, "that does not change");
}

#[test]
fn an_agent_that_has_the_level_already_is_not_closed_for_it() {
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    let send = |id: &str, words: &str, access: &str| {
        test.post(&format!("chat/{id}/send"), json!({ "text": words, "access": access }));
        test.state(id, "idle");
    };
    send(&id, "keep an agent", "read");
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = text(&copy["id"]).to_string();
    let closed = || {
        let closed = test.heard("thread/unsubscribe").into_iter();
        closed.filter(|thread| thread["threadId"] == "agent-1").count()
    };
    // Each time it is opened again it takes one more of the places that Codex has for agents.
    for _ in 0..2 {
        send(&copy, "hello", "read");
        send(&id, "hello", "read");
    }
    assert_eq!(closed(), 0);
    send(&copy, "hello", "ask");
    send(&id, "hello", "read");
    assert_eq!(closed(), 1, "the copy had given it another one");
    send(&id, "reopen it", "read");
    send(&id, "hello", "read");
    assert_eq!(closed(), 1, "it was opened with this one");
    // While the other one works, that one can have had it opened just before, together with the
    // agent it is of.
    test.post(&format!("chat/{copy}/send"), json!({ "text": "wait", "access": "ask" }));
    send(&id, "reopen it", "read");
    assert_eq!(closed(), 2, "the copy had given it another one");
    test.post(&format!("chat/{copy}/stop"), json!({}));
    test.state(&copy, "idle");
    send(&id, "hello", "read");
    assert_eq!(closed(), 3, "nobody knows its level");
    send(&id, "reopen it", "read");
    send(&id, "hello", "read");
    assert_eq!(closed(), 3, "no other one works any more");
    let read = test.heard("thread/read");
    assert!(
        read.iter().all(|asked| asked["threadId"] != id.as_str()),
        "it is known here"
    );
}

#[test]
fn an_agent_goes_on_with_what_codexs_settings_say_now() {
    let test = Test::new();
    test.settings(json!({ "default_permissions": "dev" }));
    let chat = json!({ "folder": test.dir, "text": "keep an agent", "access": "config" });
    let id = test.post("chat", chat)["id"].clone();
    test.state(text(&id), "idle");
    let copy = test.post(&format!("chat/{}/fork", text(&id)), json!({}))["id"].clone();
    // It was opened with this level, which means something else since.
    test.settings(json!({ "default_permissions": "careful" }));
    test.post(&format!("chat/{}/send", text(&copy)), json!({ "text": "hello" }));
    test.state(text(&copy), "idle");
    let closed = test.heard("thread/unsubscribe");
    assert!(
        closed.iter().any(|thread| thread["threadId"] == "agent-1"),
        "{closed:?}"
    );
}

#[test]
fn an_agent_that_works_for_a_copy_is_not_put_away_with_the_chat() {
    let test = Test::new();
    let id = test.start("keep an agent");
    test.state(&id, "idle");
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = text(&copy["id"]).to_string();
    let send = format!("chat/{copy}/send");
    let archive = |away: bool| (format!("chat/{id}/archive"), json!({ "archived": away }));
    test.post(&send, json!({ "text": "more, please" }));
    test.state(&copy, "waiting");
    let why = "An agent of this chat works for its original or a copy. Stop it there first, or wait until it is done.";
    let (path, body) = archive(true);
    assert_eq!(test.refused(&path, body), why);
    test.post(&format!("chat/{copy}/stop"), json!({}));
    test.state(&copy, "idle");
    for away in [true, false] {
        let (path, body) = archive(away);
        test.post(&path, body);
    }
    // When the copy opens it again, Codex has it down as one of the copy.
    test.post(&format!("chat/{copy}/release"), json!({}));
    test.post(&send, json!({ "text": "reopen it" }));
    test.state(&copy, "idle");
    test.post(&send, json!({ "text": "more, please" }));
    test.state(&copy, "waiting");
    let (path, body) = archive(true);
    test.post(&path, body);
    let questions = test.state(&copy, "waiting")["questions"].clone();
    assert_eq!(questions.as_array().unwrap().len(), 1);
}

#[test]
fn a_late_answer_of_an_agent_is_not_lost_without_a_word() {
    let test = Test::new();
    let id = test.start("unasked, look");
    let chat = test.state(&id, "idle");
    assert_eq!(chat["thread"]["access"], "work");
    let send = format!("chat/{id}/send");
    test.post(&send, json!({ "text": "hello", "access": "read" }));
    let chat = test.state(&id, "idle");
    let notes: Vec<_> = rows(&chat).into_iter().filter(|row| row.0 == "note").collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].1.starts_with("An agent answered too late for the last turn,"),
        "{notes:?}"
    );
    // The next turn reads it.
    let notes = |chat: &Value| rows(chat).iter().filter(|row| row.0 == "note").count();
    test.post(&send, json!({ "text": "unasked, look again" }));
    test.state(&id, "idle");
    test.post(&send, json!({ "text": "hello" }));
    test.state(&id, "idle");
    test.post(&send, json!({ "text": "hello", "access": "work" }));
    assert_eq!(notes(&test.state(&id, "idle")), 1);
    // In a terminal another Codex goes on, which has not heard of it either.
    let once_more = || {
        let turns: u32 = test.read("turns").trim().parse().unwrap();
        let stored = json!({ "id": format!("turn-{}", turns + 1), "status": "completed", "items": [] });
        test.write(&format!("turns.{id}"), &stored.to_string());
        test.post(&send, json!({ "text": "unasked, once more" }));
        test.state(&id, "idle");
        // Codex does one thing after the other: now the agent has answered as well.
        test.post(&format!("chat/{id}/name"), json!({ "title": "With an agent" }));
    };
    once_more();
    test.post(&format!("chat/{id}/release"), json!({}));
    assert_eq!(notes(&test.state(&id, "idle")), 2);
    // Nor does anybody wait for the next turn to use another sign-in.
    once_more();
    test.write("home/auth.json", "made up");
    let other = test.start("hello");
    test.state(&other, "idle");
    assert_eq!(test.starts(), 2);
    assert_eq!(notes(&test.state(&id, "idle")), 3);
}

#[test]
fn a_project_can_start_the_graph_tools_itself() {
    let test = Test::new();
    test.write("config", "{}");
    std::fs::create_dir(test.dir.join(".codex")).unwrap();
    let own = json!({ "mcp_servers": { "local_graph": { "command": "argus", "args": ["mcp"] } } });
    std::fs::write(test.dir.join(".codex/config.json"), own.to_string()).unwrap();
    let new = |more: Value| {
        let mut ask = json!({ "folder": test.dir, "text": "hello" });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let id = text(&test.post("chat", ask)["id"]).to_string();
        test.state(&id, "idle");
        id
    };
    let addresses = |method: &str| {
        let asked = test.heard(method).into_iter();
        let has = asked.map(|asked| asked["config"]["mcp_servers"]["local_graph"]["url"].is_string());
        has.collect::<Vec<_>>()
    };
    // Codex refuses an address for a server that it starts by a command. As long as it does
    // not trust the folder it leaves the command out.
    let without = new(json!({ "trust": false }));
    new(json!({ "trust": true }));
    assert_eq!(addresses("thread/start"), [true, false]);
    test.write("trusted", "");
    test.post(&format!("chat/{without}/fork"), json!({}));
    test.post(&format!("chat/{without}/release"), json!({}));
    test.post(&format!("chat/{without}/send"), json!({ "text": "hello" }));
    assert_eq!(
        (addresses("thread/fork"), addresses("thread/resume")),
        (vec![false], vec![false])
    );
}

#[test]
fn an_agent_that_codex_closed_is_not_let_go_again() {
    let test = Test::new();
    let id = test.start("done-agent, look");
    test.state(&id, "idle");
    test.post(&format!("chat/{id}/release"), json!({}));
    let closed = test.heard("thread/unsubscribe");
    let closed: Vec<&str> = closed.iter().map(|thread| text(&thread["threadId"])).collect();
    // Codex would not say that it closed it, and the user would wait for that.
    assert_eq!(closed, [id.as_str()]);
}

#[test]
fn a_chat_can_be_named_put_away_and_copied() {
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    let at = |what: &str| format!("chat/{id}/{what}");
    // Codex would call a copy by its own first message, and by nothing after a restart.
    let copy = test.post(&at("fork"), json!({}));
    assert_eq!(text(&copy["title"]), "hello");
    let named = json!({ "threadId": copy["id"], "name": "hello" });
    assert_eq!(test.heard("thread/name/set"), vec![named]);
    test.post(&format!("chat/{}/release", text(&copy["id"])), json!({}));
    let thread = test.post(&at("name"), json!({ "title": " The  login\nbug " }));
    assert_eq!(text(&thread["title"]), "The login bug");
    assert_eq!(text(&test.heard("thread/name/set")[1]["name"]), "The login bug");
    test.refused(&at("name"), json!({ "title": " " }));

    let copy = test.post(&at("fork"), json!({}));
    let other = text(&copy["id"]);
    assert!(other != id && copy["state"] == "idle", "{copy}");
    // Codex gives the copy a name that the user gave.
    assert_eq!(text(&copy["title"]), "The login bug");
    assert_eq!(test.heard("thread/name/set").len(), 2);
    let fork = &test.heard("thread/fork")[1];
    assert_eq!(
        (text(&fork["threadId"]), text(&fork["model"])),
        (id.as_str(), "gpt-6.2-sol")
    );
    assert_eq!(
        text(&fork["config"]["model_reasoning_effort"]),
        "medium",
        "a copy has no level by itself"
    );
    assert_eq!(text(&fork["sandbox"]), "workspace-write");
    test.post(&format!("chat/{other}/send"), json!({ "text": "hello" }));
    test.until(other, |chat| text(&chat["thread"]["last"]) == "Hello.");
    test.state(other, "idle");

    let thread = test.post(&at("release"), json!({}));
    assert_eq!(text(&thread["state"]), "idle");
    let ids = |page: &Value| -> Vec<String> {
        let threads = page["threads"].as_array().unwrap().iter();
        threads.map(|thread| text(&thread["id"]).to_string()).collect()
    };
    assert_eq!(ids(&test.get("chat")), [other], "it is not open here any more");
    test.post(&at("release"), json!({}));
    assert_eq!(test.heard("thread/unsubscribe").len(), 2, "once is enough");
    test.post(&at("send"), json!({ "text": "hello" }));
    test.state(&id, "idle");
    assert_eq!(test.heard("thread/resume").len(), 1, "opened again");

    let thread = test.post(&at("archive"), json!({ "archived": true }));
    assert_eq!(thread["archived"], true);
    assert_eq!(ids(&test.get("chat")), [other]);
    for what in ["send", "compact"] {
        let why = test.refused(&at(what), json!({ "text": "hello" }));
        assert_eq!(why, "This chat is archived. Take it out of the archive first.");
    }
    test.refused(&at("name"), json!({ "title": "x" }));
    test.refused(&at("archive"), json!({}));
    let thread = test.post(&at("archive"), json!({ "archived": false }));
    assert_eq!(thread["archived"], false);
    test.post(&at("send"), json!({ "text": "hello" }));
    test.state(&id, "idle");
}

#[test]
fn a_conversation_is_summarized_when_asked() {
    let test = Test::new();
    let id = test.start("hello");
    test.state(&id, "idle");
    test.post(&format!("chat/{id}/send"), json!({ "text": "wait" }));
    let compact = format!("chat/{id}/compact");
    assert!(test.refused(&compact, json!({})).starts_with("Codex still works"));
    test.post(&format!("chat/{id}/stop"), json!({}));
    test.write("not-yet", "");
    let thread = test.post(&compact, json!({}));
    assert_eq!(thread["state"], "running", "Codex takes no message now");
    std::fs::remove_file(test.host.codex.join("not-yet")).unwrap();
    let chat = test.state(&id, "idle");
    let last: Vec<(String, String)> = rows(&chat).into_iter().rev().take(2).collect();
    assert_eq!(last[0].0, "run");
    assert_eq!(
        last[1],
        ("note".into(), "Codex summarized the conversation so far.".into())
    );
    // Codex does not say what it took: 0 would be wrong.
    let runs = chat["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "run");
    let counted: Vec<bool> = runs.map(|run| run["tokens"].is_object()).collect();
    assert_eq!(counted, [true, false, false]);
}

#[test]
fn a_stored_chat_is_read_without_opening_it() {
    let test = Test::new();
    let id = "stored-1";
    let turn = |n: u64, text: &str, answer: &str| {
        json!({ "id": format!("T{n}"), "status": "completed", "startedAt": 1766570000 + n, "completedAt": 1766570009 + n, "durationMs": 9000,
                "items": [{ "type": "userMessage", "id": "u", "content": [{ "type": "text", "text": text }] },
                          { "type": "agentMessage", "id": "m", "text": answer }] })
    };
    let file = test.host.codex.join(format!("rollout.{id}.jsonl"));
    let line = |payload: Value| json!({ "type": "turn_context", "payload": payload }).to_string() + "\n";
    let context = json!({ "turn_id": "T1", "approval_policy": "never", "sandbox_policy": { "type": "read-only" }, "model": "gpt-6.2-sol", "effort": "high" });
    std::fs::write(&file, line(context)).unwrap();
    test.write(&format!("cwd.{id}"), &test.dir.display().to_string());
    test.write(&format!("turns.{id}"), &turn(1, "one", "First.").to_string());
    let chat = test.get(&format!("chat/{id}"));
    let said = |kind: &str, text: &str| (kind.to_string(), text.to_string());
    assert_eq!(
        rows(&chat),
        [said("user", "one"), said("assistant", "First."), said("run", "")]
    );
    assert_eq!(text(&chat["items"][2]["label"]), "GPT-6.2 Sol · high");
    assert_eq!(
        (text(&chat["thread"]["access"]), text(&chat["thread"]["last"])),
        ("read", "First.")
    );
    let reads = test.heard("thread/read").len();
    test.get(&format!("chat/{id}"));
    assert_eq!(test.heard("thread/read").len(), reads, "its file is the same");
    // Another Codex goes on with it.
    test.write(
        &format!("turns.{id}"),
        &format!("{},{}", turn(2, "two", "Second."), turn(1, "one", "First.")),
    );
    std::fs::write(&file, "\n".repeat(700)).unwrap();
    let (rev, epoch) = (&chat["rev"], text(&chat["epoch"]));
    let chat = test.until(id, |chat| chat["items"].as_array().unwrap().len() == 6);
    assert_eq!(text(&chat["epoch"]), epoch, "the rows go on");
    let new = test.get(&format!("chat/{id}?after={rev}&epoch={epoch}"));
    assert_eq!(
        rows(&new),
        [said("user", "two"), said("assistant", "Second."), said("run", "")]
    );
    assert!(test.heard("thread/resume").is_empty(), "nobody opened it");
    assert_eq!(test.get("chat")["threads"], json!([]));

    // The lock of a Codex that runs.
    let locks = test.host.codex.join("home/thread-writer-locks");
    std::fs::create_dir(&locks).unwrap();
    std::fs::File::create(locks.join(".coordination.lock")).unwrap();
    let lock = std::fs::File::create(locks.join(format!("{id}.lock"))).unwrap();
    assert_eq!(
        test.get(&format!("chat/{id}"))["thread"]["state"],
        "idle",
        "a crash left it"
    );
    lock.try_lock().unwrap();
    test.write(&format!("busy.{id}"), "");
    assert_eq!(test.get(&format!("chat/{id}"))["thread"]["state"], "elsewhere");
    let why = test.refused(&format!("chat/{id}/send"), json!({ "text": "hello" }));
    assert!(why.starts_with("This chat is open in another Codex. Close it there, or go on in a copy."));
    assert!(
        why.contains("codex resume"),
        "a closed terminal leaves nothing to close: {why}"
    );
    let copy = test.post(&format!("chat/{id}/fork"), json!({}));
    let copy = test.get(&format!("chat/{}", text(&copy["id"])));
    assert_eq!(rows(&copy).len(), 6, "with all that was said");
    assert_eq!(text(&copy["thread"]["access"]), "read");
    assert_eq!(
        test.refused("chat/none/send", json!({ "text": "hello" })),
        "there is no chat none"
    );
    assert!(test
        .try_call("GET", "chat/none", Value::Null)
        .unwrap_err()
        .contains("there is no chat none"));
}

/// A folder and a repository in it are asked for together.
#[test]
fn the_list_has_the_chats_of_several_projects() {
    let test = Test::new();
    let (root, web) = (test.dir.clone(), test.dir.join("web"));
    std::fs::create_dir_all(&web).unwrap();
    let one = |id: &str, root: &std::path::Path| argus_projects::ProjectInfo {
        id: id.into(),
        name: id.into(),
        root: root.into(),
        worktrees: vec![root.into()],
        git: true,
        ..Default::default()
    };
    *test.host.projects.lock().unwrap() = vec![one("p1", &root), one("p2", &web)];
    let thread = |id: &str, cwd: &std::path::Path| {
        json!({ "id": id, "name": null, "preview": id, "cwd": cwd, "createdAt": 5, "updatedAt": 9,
                "originator": "codex_cli_rs", "source": "cli", "path": format!("/none/sessions/{id}.jsonl") })
        .to_string()
    };
    let all = [
        thread("a", &root.join("src")),
        thread("b", "/elsewhere/app".as_ref()),
        thread("w", &web.join("src")),
    ];
    test.write("list", &all.join(","));
    let ids = |path: &str| -> Vec<Value> {
        let list = test.get(path);
        let threads = list["threads"].as_array().unwrap().iter();
        threads.map(|thread| thread["id"].clone()).collect()
    };
    assert_eq!(ids("chat/threads?project=p1"), ["a"]);
    assert_eq!(ids("chat/threads?project=p2"), ["w"]);
    assert_eq!(ids("chat/threads?project=p1,p2"), ["a", "w"]);
    // One that is gone by now is passed over; a folder that no project has is in neither.
    assert_eq!(ids("chat/threads?project=p2,p9"), ["w"]);
    assert_eq!(ids("chat/threads"), ["a", "b", "w"]);
    assert!(test.try_call("GET", "chat/threads?project=p8,p9", Value::Null).is_err());
}

#[test]
fn the_list_has_the_chats_of_a_project() {
    let test = Test::new();
    let (root, tree) = (test.dir.clone(), test.host.data.join("worktrees/my-app/chat-x"));
    std::fs::create_dir_all(&tree).unwrap();
    *test.host.projects.lock().unwrap() = vec![argus_projects::ProjectInfo {
        id: "p1".into(),
        name: "My app".into(),
        root: root.clone(),
        worktrees: vec![root.clone(), tree.clone()],
        git: true,
        ..Default::default()
    }];
    let thread = |id: &str, cwd: &std::path::Path, archived: bool| {
        let folder = if archived { "archived_sessions" } else { "sessions" };
        json!({ "id": id, "name": null, "preview": format!("{id} says"), "cwd": cwd, "createdAt": 5, "updatedAt": 9,
                "originator": "codex_cli_rs", "source": "cli", "gitInfo": { "branch": "main" }, "path": format!("/none/{folder}/{id}.jsonl") })
    };
    let all = [
        thread("a", &root.join("src"), false),
        thread("b", "/elsewhere/app".as_ref(), false),
        thread("c", &tree, true),
    ];
    test.write("list", &all.map(|thread| thread.to_string()).join(","));
    let list = test.get("chat/threads");
    let field = |list: &Value, key: &str| -> Vec<Value> {
        let threads = list["threads"].as_array().unwrap().iter();
        threads.map(|thread| thread[key].clone()).collect()
    };
    assert_eq!(field(&list, "project"), ["My app", "app", "My app"]);
    assert_eq!(field(&list, "project_id"), [json!("p1"), Value::Null, json!("p1")]);
    assert_eq!(field(&list, "worktree"), [false, false, true]);
    assert_eq!(field(&list, "archived"), [false, false, true]);
    assert_eq!(field(&list, "source"), ["cli", "cli", "cli"]);
    assert_eq!(field(&list, "title"), ["a says", "b says", "c says"]);
    assert_eq!(list["next"], Value::Null);
    let asked = &test.heard("thread/list")[0];
    assert_eq!(
        (&asked["limit"], &asked["archived"], &asked["searchTerm"]),
        (&json!(50), &json!(false), &Value::Null)
    );
    test.write("next", "\"more\"");
    let list = test.get("chat/threads?project=p1&search=log%20in&archived=1&cursor=x");
    assert_eq!(field(&list, "id")[..2], ["a", "c"]);
    assert_eq!(list["next"], "more");
    let asked = &test.heard("thread/list");
    assert_eq!(asked.len(), 1 + 10, "ten pages, not all there are");
    assert_eq!((text(&asked[1]["cursor"]), text(&asked[2]["cursor"])), ("x", "more"));
    assert_eq!(
        (&asked[1]["archived"], text(&asked[1]["searchTerm"])),
        (&json!(true), "log in")
    );
    assert!(test.try_call("GET", "chat/threads?project=p9", Value::Null).is_err());

    // What was said is searched as well, and the names in the ways they are likely to be written.
    let found = [thread("d", &root, false), thread("a", &root, false)];
    let found = found.map(|thread| json!({ "thread": thread, "snippet": "to log in" }).to_string());
    test.write("found", &found.join(","));
    let words = |from: usize| -> Vec<String> {
        let asked = test.heard("thread/list").into_iter().skip(from);
        asked.map(|asked| text(&asked["searchTerm"]).to_string()).collect()
    };
    let mut named = [
        thread("a", &root, false),
        thread("b", &root, false),
        thread("c", &root, false),
    ];
    named[1]["name"] = json!("The iOS LOG In");
    named[2]["preview"] = json!("Log IN fails");
    test.write("list", &named.map(|thread| thread.to_string()).join(","));
    std::fs::remove_file(test.host.codex.join("next")).unwrap();
    let before = words(0).len();
    // Codex also finds what it has put in front of a chat by itself.
    let said = |event: Value| {
        let rules = "# AGENTS.md instructions for /app\n\nUsers log in with a code.";
        let rules = json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": rules }] });
        let line = |kind: &str, payload: &Value| json!({ "type": kind, "payload": payload }).to_string();
        line("response_item", &rules) + "\n" + &line("event_msg", &event) + "\n"
    };
    let item = |kind: &str, text: &str| {
        let item = json!({ "type": kind, "content": [{ "type": "text", "text": text }] });
        json!({ "type": "item_completed", "item": item })
    };
    let files = [
        ("e", item("UserMessage", "Is the page ready?")),
        ("f", item("UserMessage", "They cannot Log In")),
        ("g", item("AgentMessage", "Now they log in.")),
        (
            "h",
            json!({ "type": "item_completed", "item": { "type": "Plan", "text": "1. Let them log in" } }),
        ),
        ("i", json!({ "type": "agent_message", "message": "They log in" })),
        ("j", json!({ "type": "user_message", "message": "Is it ready?" })),
    ];
    let mut found = vec![test.read("found")];
    for (id, event) in files {
        let file = test.host.data.join(format!("{id}.jsonl"));
        std::fs::write(&file, said(event)).unwrap();
        let mut thread = thread(id, &root, false);
        thread["path"] = json!(file);
        found.push(json!({ "thread": thread, "snippet": "Users log in with a code." }).to_string());
    }
    test.write("found", &found.join(","));
    let list = test.get("chat/threads?search=log%20in");
    let all = ["b", "c", "d", "a", "f", "g", "h", "i"];
    assert_eq!(field(&list, "id"), all, "each once, and only where somebody said it");
    assert_eq!(list["next"], Value::Null);
    let asked = &test.heard("thread/list")[before..];
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (&asked[0]["limit"], &asked[0]["searchTerm"], &asked[0]["useStateDbOnly"]),
        (&json!(100), &Value::Null, &json!(true))
    );
    // Not without end, whatever Codex says of the next page.
    test.write("next", "\"more\"");
    let before = words(0).len();
    test.get("chat/threads?search=log%20in");
    assert!((2..=100).contains(&(words(0).len() - before)));
    assert_eq!(
        text(&test.heard("thread/search").last().unwrap()["searchTerm"]),
        "log in"
    );
    let (before, searches) = (words(0).len(), test.heard("thread/search").len());
    let list = test.get("chat/threads?search=log%20in&cursor=x");
    assert_eq!(field(&list, "id")[..2], ["d", "a"]);
    test.get("chat/threads?search=lo&cursor=x");
    assert_eq!(words(before)[0], "lo");
    // Such a short word stands everywhere, so only the names count.
    std::fs::remove_file(test.host.codex.join("next")).unwrap();
    let list = test.get("chat/threads?search=OS");
    assert_eq!((field(&list, "id"), &list["next"]), (vec![json!("b")], &Value::Null));
    assert_eq!(test.heard("thread/search").len(), searches + 1);
    // Codex has no database, or cannot read it.
    test.write("refuses", "thread/list\nno database");
    let list = test.get("chat/threads?search=log%20in");
    assert_eq!(field(&list, "id"), ["d", "a", "f", "g", "h", "i"]);
    std::fs::remove_file(test.host.codex.join("refuses")).unwrap();

    // A chat of the project, in its folder.
    let thread = test.post("chat", json!({ "project_id": "p1", "text": "hello" }));
    assert_eq!(
        (text(&thread["project"]), &thread["cwd"], &thread["worktree"]),
        ("My app", &json!(root), &json!(false))
    );
    assert_eq!(*test.host.prepared.lock().unwrap(), [root]);
}

#[test]
fn a_start_that_codex_refuses_leaves_nothing_behind() {
    let test = Test::new();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"]);
        let out = git.args(args).current_dir(&test.dir).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "start"]);
    *test.host.projects.lock().unwrap() = vec![argus_projects::ProjectInfo {
        id: "p1".into(),
        name: "app".into(),
        root: test.dir.clone(),
        git: true,
        ..Default::default()
    }];
    let trees = || (git(&["branch", "--list"]), git(&["worktree", "list"]));
    let before = trees();
    let body = json!({ "project_id": "p1", "place": "new_worktree", "text": "hello" });
    let why = "required MCP servers failed to initialize: demo";
    for method in ["thread/start", "turn/start"] {
        test.write("refuses", &format!("{method}\n{why}"));
        assert_eq!(test.refused("chat", body.clone()), format!("Codex said: {why}"));
        assert_eq!(trees(), before, "{method}");
        assert_eq!(test.get("chat")["threads"], json!([]));
    }
    std::fs::remove_file(test.host.codex.join("refuses")).unwrap();
    let thread = test.post("chat", body);
    assert!(text(&thread["cwd"]).ends_with("/worktrees/app/chat-hello"), "{thread}");
}

#[test]
fn only_this_machine_may_call() {
    let test = Test::new();
    let host: std::sync::Arc<dyn argus_chat::Host> = test.host.clone();
    for (method, path) in [
        ("GET", "chat"),
        ("POST", "chat"),
        ("GET", "chat/threads"),
        ("GET", "chat/x"),
        ("POST", "chat/x/answer"),
    ] {
        let call = argus_projects::Call {
            method,
            path,
            query: "",
            body: &Value::Null,
            local: false,
        };
        assert!(test.chats.handle(&host, &call).is_err(), "{method} {path}");
    }
    assert_eq!(test.starts(), 0);
    for (method, path) in [
        ("GET", "chat/x/send"),
        ("POST", "chat/x"),
        ("POST", "chat/x/shell"),
        ("PUT", "chat"),
    ] {
        let why = test.try_call(method, path, json!({})).unwrap_err();
        assert_eq!(why, "no such endpoint", "{method} {path}");
    }
}
