//! Agents of members at work on the computer of another one, over the real link. The tools are a
//! small stand-in: what they do to a folder is all that matters here.

use super::*;
use crate::agents::{RepoView, SpaceView};
use crate::core::session::Tools;
use crate::proto::{CoreAnswer, CoreAsk};
use crate::there::{BeginThere, Elsewhere, NoThere, Open, WorkThere};
use argus_projects::hands::Numbers;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

/// Tools that are as simple as they can be.
struct Small {
    folder: PathBuf,
    numbers: Mutex<Numbers>,
}

/// Calls of `slow` at one time, and the most there ever were.
static NOW: AtomicU32 = AtomicU32::new(0);
static MOST: AtomicU32 = AtomicU32::new(0);

impl Tools for Small {
    fn call(&self, tool: &str, args: &Value, mask: &dyn Fn(&str, &str) -> String) -> Result<String, String> {
        self.numbers.lock().unwrap().calls += 1;
        let path = args["path"].as_str().unwrap_or_default();
        match tool {
            "read_file" => std::fs::read_to_string(self.folder.join(path))
                .map(|text| mask(path, &text))
                .map_err(|_| format!("There is no file {path}.")),
            "write_file" => {
                let text = args["text"].as_str().unwrap_or_default();
                std::fs::write(self.folder.join(path), text).unwrap();
                let mut numbers = self.numbers.lock().unwrap();
                numbers.files += 1;
                numbers.bytes_written += text.len() as u64;
                Ok("Written.".to_string())
            }
            "search_text" => {
                MOST.fetch_max(NOW.fetch_add(1, SeqCst) + 1, SeqCst);
                std::thread::sleep(Duration::from_millis(args["ms"].as_u64().unwrap_or(0)));
                NOW.fetch_sub(1, SeqCst);
                Ok("Nothing.".to_string())
            }
            _ => Err(format!("There is no tool {tool}.")),
        }
    }

    fn numbers(&self) -> Numbers {
        *self.numbers.lock().unwrap()
    }
}

fn small(folder: &Path, _write: bool) -> Box<dyn Tools> {
    Box::new(Small {
        folder: folder.to_path_buf(),
        numbers: Mutex::default(),
    })
}

fn has_tools(core: &Computer) {
    *core.team.inner.core.make_tools.lock().unwrap() = Some(small);
}

/// Bat, who made the workspace and has the repository, and Saraa without any.
fn one_has_it() -> (Computer, Computer, String, PathBuf) {
    one_has_it_with(fast())
}

fn one_has_it_with(options: TeamOptions) -> (Computer, Computer, String, PathBuf) {
    let (bat, root, id) = admin_with(options);
    has_tools(&bat);
    let saraa = comes(&bat, &id, "Saraa");
    (bat, saraa, id, root)
}

/// One more member, with no repository.
fn comes(bat: &Computer, workspace: &str, name: &str) -> Computer {
    let member = Computer::on(name);
    joins_with(bat, &member, workspace, name, "participant", "");
    may_change_code(&member, workspace);
    member
}

fn opens(core: &Computer, workspace: &str, open: bool) -> Value {
    let path = format!("team/workspaces/{workspace}/core");
    core.post(&path, json!({ "open": open })).unwrap()
}

fn view(computer: &Computer, workspace: &str) -> SpaceView {
    computer.team.agent_space(workspace).unwrap()
}

fn elsewhere(computer: &Computer, workspace: &str, rid: &str) -> Option<Elsewhere> {
    let repo = |repo: &&RepoView| repo.rid == rid;
    view(computer, workspace).repos.iter().find(repo)?.elsewhere.clone()
}

fn state_of(computer: &Computer, workspace: &str, rid: &str) -> Option<Open> {
    elsewhere(computer, workspace, rid).map(|there| there.state)
}

/// The branch is known to `member`, and it can work on it.
fn is_ready(member: &Computer, workspace: &str, lid: &str, rid: &str) {
    wait("the other computer is open for it", || {
        state_of(member, workspace, rid) == Some(Open::Yes) && branch(member, workspace, lid).is_object()
    });
}

fn turn(name: &str, lid: Option<&str>, rid: &str, write: bool) -> BeginThere {
    BeginThere {
        turn: name.to_string(),
        lane: lid.map(str::to_string),
        repos: vec![rid.to_string()],
        write,
        limit: Duration::from_secs(20),
    }
}

/// A turn that writes, however long the place is taken by the one before.
fn goes(member: &Computer, workspace: &str, name: &str, lid: &str, rid: &str) -> WorkThere {
    let ask = turn(name, Some(lid), rid, true);
    let mut begun = None;
    wait("the turn begins", || {
        match member.team.begin_there(&member.host, workspace, &ask) {
            Ok(work) => begun = Some(work),
            Err(NoThere::Busy) => {}
            Err(why) => panic!("{why:?}"),
        }
        begun.is_some()
    });
    begun.unwrap()
}

fn writes(member: &Computer, work: &WorkThere, rid: &str, path: &str, text: &str) {
    let args = json!({ "path": path, "text": text });
    let said = member.team.call_there(&work.id, rid, "write_file", &args);
    assert_eq!(said.as_deref(), Ok("Written."));
}

fn reads(member: &Computer, work: &WorkThere, rid: &str, path: &str) -> Result<String, String> {
    let args = json!({ "path": path });
    member.team.call_there(&work.id, rid, "read_file", &args)
}

/// The copy of `member` as the computer `on` shows it.
fn guest(on: &Computer, workspace: &str, lid: &str, rid: &str, member: &Computer) -> Value {
    let all = place(on, workspace, lid, rid)["guests"].clone();
    let all = all.as_array().cloned().unwrap_or_default();
    let is_it = |one: &Value| one["member"] == member.me().hex().as_str();
    all.into_iter().find(is_it).unwrap_or(Value::Null)
}

fn frame(workspace: &str, what: &str) -> CoreAsk {
    CoreAsk {
        t: "core".to_string(),
        w: workspace.to_string(),
        what: what.to_string(),
        ..CoreAsk::default()
    }
}

/// A question that a program of another make could send.
fn asks(from: &Computer, to: &Computer, ask: &CoreAsk, more: &[u8]) -> (CoreAnswer, String) {
    let mut stream = from.team.link().open_stream(&to.me(), ask).unwrap();
    let _ = stream.writer.write_all(more);
    let _ = stream.writer.finish();
    let answer = stream.reader.read_answer(Duration::from_secs(20)).unwrap().unwrap();
    let mut text = String::new();
    stream.reader.read_to_string(&mut text).unwrap();
    (serde_json::from_value(answer).unwrap(), text)
}

fn begin(workspace: &str, name: &str, lid: Option<&str>, rid: &str, write: bool) -> CoreAsk {
    CoreAsk {
        turn: name.to_string(),
        boot: "b1".to_string(),
        lid: lid.map(str::to_string),
        rids: vec![rid.to_string()],
        write,
        ..frame(workspace, "begin")
    }
}

fn call(workspace: &str, key: &str, rid: &str, tool: &str) -> CoreAsk {
    CoreAsk {
        key: key.to_string(),
        rid: rid.to_string(),
        tool: tool.to_string(),
        ..frame(workspace, "call")
    }
}

fn end(workspace: &str, key: &str) -> CoreAsk {
    CoreAsk {
        key: key.to_string(),
        well: true,
        ..frame(workspace, "end")
    }
}

fn why(answer: &(CoreAnswer, String)) -> &str {
    assert!(!answer.0.ok, "{answer:?}");
    answer.0.why.as_deref().unwrap()
}

#[test]
fn an_agent_works_where_the_repository_is_when_its_person_said_yes() {
    let (bat, saraa, id, root) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    wait("saraa sees who has it", || {
        state_of(&saraa, &id, &cart) == Some(Open::No) && branch(&saraa, &id, &lid).is_object()
    });
    let there = elsewhere(&saraa, &id, &cart).unwrap();
    assert_eq!(there.member, bat.me().hex());
    assert_eq!(repos(&saraa, &id)[0]["elsewhere"]["state"], "closed");
    assert_eq!(elsewhere(&bat, &id, &cart), None);

    // Nobody decided it yet: that is no, and Bat is asked when somebody's agent waits for it.
    assert_eq!(
        bat.workspace(&id)["core"],
        json!({ "open": null, "runs": false, "asks": [], "works": [] })
    );
    assert_eq!(saraa.workspace(&id)["core"], Value::Null);
    let ask = turn("t1", Some(&lid), &cart, true);
    let no = saraa.team.begin_there(&saraa.host, &id, &ask);
    assert_eq!(no, Err(NoThere::NotOpen));
    let (answer, _) = asks(&saraa, &bat, &begin(&id, "t1", Some(&lid), &cart, true), b"");
    assert_eq!(answer.why.as_deref(), Some("closed_here"));
    let waits = AgentTold {
        level: "changes".to_string(),
        by: Some("codex".to_string()),
        state: "waiting".to_string(),
        why: Some("core_closed".to_string()),
        ..AgentTold::default()
    };
    saraa.team.agent_told(&id, waits);
    wait("bat is asked", || {
        bat.workspace(&id)["core"]["asks"][0]["name"] == "Saraa"
    });
    assert_eq!(bat.team.status()["needs"], 1);
    assert_eq!(bat.get("team")["workspaces"][0]["needs"], 1);
    assert_eq!(saraa.team.status()["needs"], 0);

    assert_eq!(opens(&bat, &id, true)["core"]["open"], true);
    assert_eq!(
        (&bat.workspace(&id)["core"]["asks"], &bat.team.status()["needs"]),
        (&json!([]), &json!(0))
    );
    may_change_code(&saraa, &id);
    is_ready(&saraa, &id, &lid, &cart);

    let work = saraa.team.begin_there(&saraa.host, &id, &ask).unwrap();
    assert_eq!((work.member.as_str(), work.cut), (bat.me().hex().as_str(), false));
    let place_there = &work.places[0];
    assert_eq!((place_there.at.as_str(), place_there.write), ("#total", true));
    assert!(place_there.conflict.is_empty());
    assert_eq!(reads(&saraa, &work, &cart, "cart.rs").unwrap(), "fn total() {}\n");
    writes(&saraa, &work, &cart, "cart.rs", "fn total() { saraa }\n");

    // What Bat sees of it, and what the others hear.
    let works = bat.workspace(&id)["core"]["works"].clone();
    assert_eq!(works.as_array().unwrap().len(), 1);
    let one = &works[0];
    assert_eq!(
        (
            &one["name"],
            &one["agent"],
            &one["branch"],
            &one["repos"],
            &one["files"],
            &one["write"]
        ),
        (
            &json!("Saraa"),
            &json!("codex"),
            &json!(lid),
            &json!([cart]),
            &json!(1),
            &json!(true)
        )
    );
    assert!(!works
        .to_string()
        .contains(&bat.team.inner.core.sessions.lock().unwrap().keys().next().unwrap()[..]));
    wait("the copy is shown on both", || {
        guest(&bat, &id, &lid, &cart, &saraa)["state"] == "working"
            && guest(&saraa, &id, &lid, &cart, &saraa)["files"] == 1
    });
    let (here, told) = (
        guest(&bat, &id, &lid, &cart, &saraa),
        guest(&saraa, &id, &lid, &cart, &saraa),
    );
    assert_eq!(
        (&here["on_name"], &told["on"]),
        (&told["on_name"], &json!(bat.me().hex()))
    );
    assert_eq!(told["worktree"], Value::Null, "a folder of Bat is told to nobody");
    let folder = PathBuf::from(here["worktree"].as_str().unwrap());
    assert!(folder.ends_with("cart-demo/total-saraa-agent"), "{folder:?}");
    // It is work of Saraa and not one more worktree of Bat.
    let trees = saraa.member(&saraa.workspace(&id), &bat)["worktrees"].to_string();
    assert!(!trees.contains("saraa"), "{trees}");
    // Others read what she changes there, by asking Bat's computer.
    let shown = || {
        let of = saraa.me().hex();
        let path = format!("team/workspaces/{id}/diff?repo={cart}&branch={lid}&of={of}:guest");
        [saraa.get(&path), bat.get(&path)]
    };
    wait("the lines are shown on both", || {
        shown().iter().all(|now| now["review"]["files"][0]["path"] == "cart.rs")
    });

    let sent = saraa.team.end_there(&work.id, "Count the total", true);
    assert_eq!((sent.len(), sent[0].files, &sent[0].why), (1, 1, &None), "{sent:?}");
    let commit = sent[0].commit.clone().unwrap();
    wait("it is in the branch", || {
        line(&bat, &id, &lid, &cart) == Some(commit.clone())
    });
    assert_eq!(
        git(&root, &["show", "-s", "--format=%an|%s", &commit]),
        "Saraa|Count the total"
    );
    assert_eq!(bat.workspace(&id)["core"]["works"], json!([]));
    assert_eq!(
        saraa.team.call_there(&work.id, &cart, "read_file", &json!({})),
        Err("This turn is over.".to_string())
    );
    own_checkout_is_as_it_was(&root);

    // The next turn goes on in the same folder, with what others sent meanwhile.
    let mine = copy(&bat, &id, &lid, &cart);
    write(&mine, "a.rs", "// Bat\n");
    sends(&bat, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert_eq!((work.places[0].moved, work.cut), (true, false));
    assert_eq!(reads(&saraa, &work, &cart, "a.rs").unwrap(), "// Bat\n");
    saraa.team.end_there(&work.id, "", true);
    assert_eq!(
        guest(&bat, &id, &lid, &cart, &saraa)["worktree"],
        json!(folder.to_str().unwrap())
    );

    // Bat takes the folder away with a click.
    let whose = json!({ "repo": cart, "whose": format!("guest:{}", saraa.me().hex()) });
    does(&bat, &id, &lid, "remove_copy", whose).unwrap();
    assert!(!folder.exists() && guest(&bat, &id, &lid, &cart, &saraa).is_null());
}

/// Agents are faster than the computers that begin a branch: Saraa's agent made it a moment ago.
#[test]
fn a_branch_that_was_made_without_the_repository_is_waited_for() {
    let slow = TeamOptions {
        pace: Pace {
            check: Duration::from_millis(700),
            ..fast().pace
        },
        ..fast()
    };
    let (bat, saraa, id, _) = one_has_it_with(slow);
    opens(&bat, &id, true);
    let cart = rid(&bat, &id, "cart-demo");
    wait("saraa's agent can work there", || {
        state_of(&saraa, &id, &cart) == Some(Open::Yes)
    });

    let lid = makes(&saraa, &id, "total", &[&cart]);
    assert_eq!(line(&saraa, &id, &lid, &cart), None, "nobody has begun it yet");
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    writes(&saraa, &work, &cart, "sum.rs", "fn sum() {}\n");
    let sent = saraa.team.end_there(&work.id, "Add sum", true);
    assert!(sent[0].commit.is_some(), "{sent:?}");

    // The same for an agent and for a person who have it.
    let agents = makes(&saraa, &id, "agents", &[&cart]);
    wait("bat hears of it", || branch(&bat, &id, &agents).is_object());
    let work = begins(&bat, &id, &agents, &cart).unwrap_or_else(|why| panic!("{why:?}"));
    ends(&bat, work, true);
    let own = makes(&saraa, &id, "own", &[&cart]);
    wait("bat hears of it", || branch(&bat, &id, &own).is_object());
    assert!(copy(&bat, &id, &own, &cart).join("cart.rs").is_file());
}

/// The same when another computer than the one with the code begins the branch: to hear of its
/// beginning is not yet to have it.
#[test]
fn a_branch_that_a_third_computer_begins_is_waited_for() {
    let slow = || TeamOptions {
        pace: Pace {
            check: Duration::from_millis(700),
            ..fast().pace
        },
        ..fast()
    };
    // The smallest one of those who have the repository begins it: that is Tomo here.
    let is_low = |computer: &Computer| computer.me().hex().as_bytes()[0] < b'8';
    let (bat, root, id) = loop {
        let made = admin_with(slow());
        if !is_low(&made.0) {
            break made;
        }
    };
    let tomo = loop {
        let tomo = Computer::on("Tomo");
        if is_low(&tomo) {
            break tomo;
        }
    };
    tomo.clone_of(&root);
    joins(&bat, &tomo, &id, "Tomo", "participant");
    has_tools(&bat);
    let saraa = comes(&bat, &id, "Saraa");
    opens(&bat, &id, true);
    let cart = rid(&bat, &id, "cart-demo");
    wait("saraa's agent can work there", || {
        state_of(&saraa, &id, &cart) == Some(Open::Yes)
    });

    for (name, guest) in [("one", true), ("two", false), ("three", true), ("four", false)] {
        let lid = makes(&saraa, &id, name, &[&cart]);
        if guest {
            let work = goes(&saraa, &id, name, &lid, &cart);
            writes(&saraa, &work, &cart, "sum.rs", "fn sum() {}\n");
            let sent = saraa.team.end_there(&work.id, "Add sum", true);
            assert!(sent[0].commit.is_some(), "{sent:?}");
        } else {
            wait("bat hears of it", || branch(&bat, &id, &lid).is_object());
            let work = begins(&bat, &id, &lid, &cart).unwrap_or_else(|why| panic!("{why:?}"));
            ends(&bat, work, true);
        }
    }
}

#[test]
fn who_may_not_work_there_gets_a_word_and_nothing_else() {
    let (bat, saraa, id, root) = one_has_it();
    let (tomo, eve) = (comes(&bat, &id, "Tomo"), Computer::on("Eve"));
    joins_with(&bat, &eve, &id, "Eve", "viewer", "");
    let cart = rid(&bat, &id, "cart-demo");
    bat.second_project(API, "Pay API", Some(&root));
    bat.second_project("p_other", "other", None);
    bat.second_project("p_more", "more", None);
    let more = bat
        .post(
            &format!("team/workspaces/{id}/repos"),
            json!({ "project_id": "p_more" }),
        )
        .unwrap();
    let more = more["repos"].as_array().unwrap()[1]["id"].as_str().unwrap().to_string();
    let other = bat
        .post("team/workspaces", json!({ "project_id": "p_other", "name": "other" }))
        .unwrap();
    let foreign = other["workspace"]["repos"][0]["id"].as_str().unwrap().to_string();
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);

    let write = |name: &str| begin(&id, name, Some(&lid), &cart, true);
    assert_eq!(why(&asks(&eve, &bat, &write("e1"), b"")), "no", "a viewer");
    let of_another = CoreAsk {
        rids: vec![foreign.clone()],
        ..write("s0")
    };
    assert_eq!(
        why(&asks(&saraa, &bat, &of_another, b"")),
        "none",
        "a repository of another workspace"
    );
    let not_in = CoreAsk {
        rids: vec![more.clone()],
        ..write("s0")
    };
    assert_eq!(
        why(&asks(&saraa, &bat, &not_in, b"")),
        "none",
        "a repository that is not in the branch"
    );
    let strange = CoreAsk {
        w: other["workspace"]["id"].as_str().unwrap().to_string(),
        rids: vec![foreign],
        lid: None,
        write: false,
        ..write("s0")
    };
    assert_eq!(
        why(&asks(&saraa, &bat, &strange, b"")),
        "no",
        "a workspace she is not in"
    );
    for bad in [
        CoreAsk {
            lid: None,
            ..write("s0")
        },
        CoreAsk {
            rids: vec!["../..".to_string()],
            ..write("s0")
        },
        CoreAsk {
            rids: Vec::new(),
            ..write("s0")
        },
        CoreAsk {
            turn: "a b/c".to_string(),
            ..write("s0")
        },
        CoreAsk {
            lid: Some("b_../../x".to_string()),
            ..write("s0")
        },
    ] {
        assert_eq!(why(&asks(&saraa, &bat, &bad, b"")), "no", "{bad:?}");
    }

    let (begun, _) = asks(&saraa, &bat, &write("s1"), b"");
    assert!(begun.ok && begun.key.len() == 32, "{begun:?}");
    // The same question again has the same answer, and one more turn has to wait.
    assert_eq!(asks(&saraa, &bat, &write("s1"), b"").0, begun);
    assert_eq!(why(&asks(&saraa, &bat, &write("s2"), b"")), "busy");
    let read = call(&id, &begun.key, &cart, "read_file");
    let args = br#"{"path":"cart.rs"}"#;
    assert_eq!(asks(&saraa, &bat, &read, args).1, "fn total() {}\n");
    // Another member's key, one of nobody, and another repository.
    assert_eq!(why(&asks(&tomo, &bat, &read, args)), "over");
    let guessed = CoreAsk {
        key: "0".repeat(32),
        ..read.clone()
    };
    assert_eq!(asks(&tomo, &bat, &guessed, args), asks(&tomo, &bat, &read, args));
    assert_eq!(why(&asks(&tomo, &bat, &end(&id, &begun.key), b"")), "over");
    let elsewhere = CoreAsk {
        rid: more,
        ..read.clone()
    };
    assert_eq!(why(&asks(&saraa, &bat, &elsewhere, args)), "none");
    assert_eq!(why(&asks(&saraa, &bat, &frame(&id, "run"), b"")), "no");
    assert_eq!(why(&asks(&saraa, &bat, &read, b"{ no json")), "failed");
    let long = vec![b' '; 5 * 1024 * 1024];
    assert_eq!(why(&asks(&saraa, &bat, &read, &long)), "full", "5 MB of arguments");
    assert_eq!(
        asks(&saraa, &bat, &read, args).1,
        "fn total() {}\n",
        "it goes on after that"
    );

    // The graph says nothing about this computer's folders, and its memory is not asked.
    let graph = |name: &str| asks(&saraa, &bat, &call(&id, &begun.key, &cart, name), b"{\"a\":1}");
    assert_eq!(
        graph("graph:who_calls").1,
        "who_calls {\"a\":1} in cart.rs: fn total() {}\n"
    );
    for name in ["graph:recall_memory", "graph:retain_memory", "graph:", "graph:../x"] {
        assert_eq!(why(&graph(name)), "failed", "{name}");
    }

    // The branch of a turn that only reads is not written in.
    let (quiet, _) = asks(&tomo, &bat, &begin(&id, "t1", Some(&lid), &cart, false), b"");
    let write_there = call(&id, &quiet.key, &cart, "write_file");
    let refused = asks(&tomo, &bat, &write_there, br#"{"path":"x","text":"x"}"#);
    assert_eq!(why(&refused), "failed");
    // It has the copy of its member for itself, as a turn at home has.
    assert!(asks(&tomo, &bat, &end(&id, &quiet.key), b"").0.ok);

    // An end that is sent twice, and one whose answer nobody heard.
    asks(
        &saraa,
        &bat,
        &call(&id, &begun.key, &cart, "write_file"),
        br#"{"path":"b.rs","text":"// b\n"}"#,
    );
    let mut stream = saraa.team.link().open_stream(&bat.me(), &end(&id, &begun.key)).unwrap();
    stream.writer.write_all(b"Add b").unwrap();
    stream.writer.finish().unwrap();
    drop(stream.reader);
    let first = asks(&saraa, &bat, &end(&id, &begun.key), b"Another text").0;
    let second = asks(&saraa, &bat, &end(&id, &begun.key), b"").0;
    assert!(
        first.ok && first == second && first.sent[0].files == 1,
        "{first:?} {second:?}"
    );
    let commit = first.sent[0].commit.clone().unwrap();
    assert_eq!(git(&root, &["show", "-s", "--format=%s", &commit]), "Add b");
    assert_eq!(why(&asks(&saraa, &bat, &read, args)), "over", "an old key");

    // The workspace has another life: nothing of the one before holds.
    let (begun, _) = asks(&saraa, &bat, &write("s3"), b"");
    let set = |by: i64| bat.team.inner.state().spaces.get_mut(&id).unwrap().rec.created_at += by;
    set(1);
    let read = CoreAsk {
        key: begun.key.clone(),
        ..read
    };
    assert_eq!(why(&asks(&saraa, &bat, &read, args)), "no");
    set(-1);
    assert_eq!(why(&asks(&saraa, &bat, &read, args)), "no", "it stays over");

    // Taken off the list while it works.
    let (begun, _) = asks(&tomo, &bat, &write("t2"), b"");
    assert!(begun.ok, "{begun:?}");
    let member = format!("team/workspaces/{id}/members/{}", tomo.me().hex());
    bat.post(&member, json!({ "role": "viewer" })).unwrap();
    let read = CoreAsk { key: begun.key, ..read };
    assert_eq!(why(&asks(&tomo, &bat, &read, args)), "no");
    bat.post(&member, json!({ "remove": true })).unwrap();
    wait("his work is over", || bat.workspace(&id)["core"]["works"] == json!([]));
    own_checkout_is_as_it_was(&root);
}

#[test]
fn a_hundred_calls_at_once_are_all_answered_and_few_run_at_a_time() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    MOST.store(0, SeqCst);
    std::thread::scope(|scope| {
        let one = || {
            saraa
                .team
                .call_there(&work.id, &cart, "search_text", &json!({ "ms": 20 }))
        };
        let all: Vec<_> = (0..100).map(|_| scope.spawn(one)).collect();
        for one in all {
            assert_eq!(one.join().unwrap().as_deref(), Ok("Nothing."));
        }
    });
    assert!(MOST.load(SeqCst) <= 4, "{}", MOST.load(SeqCst));
    // One that does not wait its turn is told so, and the end finds a place beside the calls.
    let key = bat
        .team
        .inner
        .core
        .sessions
        .lock()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    std::thread::scope(|scope| {
        let slow = || asks(&saraa, &bat, &call(&id, &key, &cart, "search_text"), br#"{"ms":600}"#);
        let all: Vec<_> = (0..4).map(|_| scope.spawn(slow)).collect();
        wait("four run", || NOW.load(SeqCst) >= 4);
        assert_eq!(why(&slow()), "busy");
        let ended = asks(&saraa, &bat, &end(&id, &key), b"").0;
        assert!(ended.ok, "{ended:?}");
        for one in all {
            assert!(one.join().unwrap().0.ok, "a call that ran is answered");
        }
    });
    let long = json!({ "text": "x".repeat(5 * 1024 * 1024) });
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    let said = saraa.team.call_there(&work.id, &cart, "write_file", &long).unwrap_err();
    assert_eq!(said, "This is more than one call can take. Do it in smaller parts.");
}

#[test]
fn there_is_room_for_a_few_turns_only() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let inner = &bat.team.inner;
    let life = inner.state().spaces[&id].rec.life();
    let who = |n: u8| Fingerprint::parse(&format!("{n:02x}").repeat(32)).unwrap();
    let place = |n: u8, name: &str, write: bool| {
        let ask = begin(&id, name, Some(&lid), &cart, write);
        inner
            .take_place(&bat.host, &who(n), &ask, &[], &life)
            .map(|taken| taken.is_ok())
    };
    assert_eq!((place(1, "a", true), place(1, "b", false)), (Ok(true), Ok(true)));
    assert_eq!(place(1, "a", true), Ok(false), "it has one already");
    for (name, write) in [("c", true), ("d", false)] {
        assert_eq!(
            place(1, name, write).unwrap_err().why,
            "busy",
            "one reads and one works"
        );
    }
    for n in 2..5 {
        assert_eq!((place(n, "a", true), place(n, "b", false)), (Ok(true), Ok(true)));
    }
    assert_eq!(place(5, "a", true).unwrap_err().why, "full");
    inner.core.sessions.lock().unwrap().clear();
    inner.core.no_room.store(true, SeqCst);
    assert_eq!(
        why(&asks(&saraa, &bat, &begin(&id, "t", Some(&lid), &cart, true), b"")),
        "disk"
    );
    let failed = saraa
        .team
        .begin_there(&saraa.host, &id, &turn("t", Some(&lid), &cart, true));
    let text = "Mac of Bat's computer has too little room on its disk.";
    assert_eq!(failed, Err(NoThere::Failed(text.to_string())));
}

/// The turn is over at once, its file stays, and the next turn hears of it.
fn ends_and_goes_on(
    what: &str,
    stops: impl Fn(&Computer, &Computer, &str),
    again: impl Fn(&Computer, &Computer, &str),
) {
    let mut options = fast();
    options.pace.guest_lost = Duration::from_millis(1_200);
    ends_and_goes_on_with(options, what, stops, again);
}

fn ends_and_goes_on_with(
    options: TeamOptions,
    what: &str,
    stops: impl Fn(&Computer, &Computer, &str),
    again: impl Fn(&Computer, &Computer, &str),
) {
    let (bat, saraa, id, root) = one_has_it_with(options);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    writes(&saraa, &work, &cart, "half.rs", "// half\n");
    let before = line(&bat, &id, &lid, &cart);
    let folder = guest(&bat, &id, &lid, &cart, &saraa)["worktree"]
        .as_str()
        .unwrap()
        .to_string();
    let core = || bat.workspace(&id)["core"]["works"].clone();
    assert_eq!(core().as_array().unwrap().len(), 1);
    stops(&bat, &saraa, &id);
    wait(what, || core() == json!([]));
    assert_eq!(read(Path::new(&folder), "half.rs"), "// half\n");
    again(&bat, &saraa, &id);
    is_ready(&saraa, &id, &lid, &cart);
    let said = reads(&saraa, &work, &cart, "half.rs");
    assert!(said.is_err(), "{what}: {said:?}");
    assert_eq!(saraa.team.over_there(&work.id), said.err(), "{what}");
    // What it ended with says so, and nothing went into the branch.
    let sent = saraa.team.end_there(&work.id, "Half", true);
    assert!(
        sent.len() == 1 && sent[0].commit.is_none() && sent[0].why.is_some(),
        "{what}: {sent:?}"
    );
    assert_eq!(line(&bat, &id, &lid, &cart), before);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert!(work.cut, "{what}");
    assert_eq!(reads(&saraa, &work, &cart, "half.rs").unwrap(), "// half\n");
    let sent = saraa.team.end_there(&work.id, "Whole", true);
    assert_eq!(sent[0].files, 1, "{sent:?}");
    own_checkout_is_as_it_was(&root);
}

#[test]
fn the_person_there_can_stop_it() {
    let stops = |bat: &Computer, _: &Computer, id: &str| {
        let work = bat.workspace(id)["core"]["works"][0]["id"].clone();
        bat.post(&format!("team/workspaces/{id}/core/stop"), json!({ "id": work }))
            .unwrap();
    };
    ends_and_goes_on("the click ends it", stops, |_, _, _| {});
}

#[test]
fn a_program_that_makes_no_call_hears_of_the_end_too() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    opens(&bat, &id, true);
    wait("it is open", || state_of(&saraa, &id, &cart) == Some(Open::Yes));
    let ask = turn("t1", None, &cart, false);
    let work = saraa.team.begin_there(&saraa.host, &id, &ask).unwrap();
    assert_eq!(saraa.team.over_there(&work.id), None);
    let one = bat.workspace(&id)["core"]["works"][0]["id"].clone();
    bat.post(&format!("team/workspaces/{id}/core/stop"), json!({ "id": one }))
        .unwrap();
    let on = work.name.clone();
    wait("saraa hears who stopped it", || {
        saraa.team.over_there(&work.id) == Some(format!("{on} stopped it on that computer."))
    });
}

#[test]
fn the_switch_off_ends_it() {
    let stops = |bat: &Computer, _: &Computer, id: &str| drop(opens(bat, id, false));
    ends_and_goes_on("the switch ends it", stops, |bat, _, id| drop(opens(bat, id, true)));
}

fn may_run(core: &Computer, workspace: &str, runs: bool) -> Value {
    let path = format!("team/workspaces/{workspace}/core");
    core.post(&path, json!({ "runs": runs })).unwrap()["core"].clone()
}

fn runs(member: &Computer, work: &WorkThere, rid: &str, command: &str) -> Result<String, String> {
    let args = json!({ "command": command });
    member.team.call_there(&work.id, rid, "run_command", &args)
}

/// What the person at `core` sees of the command that runs.
fn shown(core: &Computer, workspace: &str) -> Value {
    core.workspace(workspace)["core"]["works"][0]["command"].clone()
}

#[test]
fn a_command_runs_there_only_when_the_person_allows_it() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let path = format!("team/workspaces/{id}/core");
    let early = bat.post(&path, json!({ "runs": true })).unwrap_err().to_string();
    assert!(early.contains("first"), "{early}");
    assert_eq!(
        opens(&bat, &id, true)["core"]["runs"],
        false,
        "the one is not the other"
    );
    is_ready(&saraa, &id, &lid, &cart);

    // Without that word there is no such tool, also for a program that asks nevertheless.
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    assert!(!work.runs);
    let said = runs(&saraa, &work, &cart, "write a.rs").unwrap_err();
    assert!(said.contains("its person has not allowed it"), "{said}");
    saraa.team.end_there(&work.id, "Nothing", true);

    assert_eq!(may_run(&bat, &id, true)["runs"], true);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert!(work.runs);
    let said = runs(&saraa, &work, &cart, "write a.rs").unwrap();
    assert!(
        said.starts_with("write a.rs in ") && !said.contains(bat.dir.path().to_str().unwrap()),
        "{said}"
    );
    // What it made is a part of the turn.
    let sent = saraa.team.end_there(&work.id, "Add a.rs", true);
    assert!(
        sent.len() == 1 && sent[0].commit.is_some() && sent[0].files == 1,
        "{sent:?}"
    );

    // A turn that only reads has none.
    let ask = turn("t3", Some(&lid), &cart, false);
    let work = saraa.team.begin_there(&saraa.host, &id, &ask).unwrap();
    assert!(!work.runs);
    assert!(runs(&saraa, &work, &cart, "write b.rs").is_err());
    saraa.team.end_there(&work.id, "", true);
    assert_eq!(*bat.daemon.commands.lock().unwrap(), ["write a.rs"]);

    // Whoever closes the computer closes it for commands too, and opening it does not bring them back.
    assert_eq!(opens(&bat, &id, false)["core"]["runs"], false);
    assert_eq!(opens(&bat, &id, true)["core"]["runs"], false);
}

#[test]
fn a_command_ends_with_the_switch_and_with_its_turn() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    may_run(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    let begun = |count: usize| bat.daemon.commands.lock().unwrap().len() == count;
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| runs(&saraa, &work, &cart, "wait"));
        wait("the person sees the command", || shown(&bat, &id) == "wait");
        assert_eq!(may_run(&bat, &id, false)["runs"], false);
        assert!(waits.join().unwrap().is_ok(), "what it printed is told");
    });
    assert_eq!(shown(&bat, &id), Value::Null);
    // The turn goes on without them.
    assert!(reads(&saraa, &work, &cart, "cart.rs").is_ok());
    assert!(runs(&saraa, &work, &cart, "wait").unwrap_err().contains("not allowed"));

    // Two run at a time, of all members together. The third begins when one of them is done.
    may_run(&bat, &id, true);
    std::thread::scope(|scope| {
        let all: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| runs(&saraa, &work, &cart, "wait")))
            .collect();
        wait("two of them run", || begun(3));
        std::thread::sleep(Duration::from_millis(300));
        assert!(begun(3), "the third waits");
        // The end of the turn ends them all, the one that waits too.
        saraa.team.end_there(&work.id, "Done", true);
        let said: Vec<_> = all.into_iter().map(|one| one.join().unwrap()).collect();
        assert!(said.iter().any(|one| one.is_err()), "{said:?}");
    });
    assert!(begun(3), "the third never ran");
    assert_eq!(bat.team.inner.core.commands.load(SeqCst), 0);
}

#[test]
fn a_pause_of_all_agents_ends_it() {
    let pause = |bat: &Computer, id: &str, paused: bool| {
        let path = format!("team/workspaces/{id}/agents");
        bat.post(&path, json!({ "paused": paused })).unwrap();
    };
    ends_and_goes_on(
        "the pause ends it",
        |bat, _, id| pause(bat, id, true),
        |bat, saraa, id| {
            pause(bat, id, false);
            wait("saraa hears it", || !saraa.team.all_paused(id));
        },
    );
}

#[test]
fn a_connection_that_is_lost_for_long_ends_it() {
    ends_and_goes_on(
        "the silence ends it",
        |_, saraa, _| saraa.switch(false),
        |bat, saraa, id| {
            saraa.switch(true);
            both_are_there(bat, saraa, id);
        },
    );
}

#[test]
fn a_program_that_ends_in_the_middle_leaves_the_files_for_the_next_turn() {
    let (bat, saraa, id, root) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    writes(&saraa, &work, &cart, "half.rs", "// half\n");
    let (bat, _) = starts_again(bat);
    has_tools(&bat);
    both_are_there(&bat, &saraa, &id);
    assert_eq!(bat.workspace(&id)["core"]["open"], true, "the choice is stored");
    let said = reads(&saraa, &work, &cart, "half.rs").unwrap_err();
    assert!(said.contains("is over"), "{said}");
    saraa.team.end_there(&work.id, "", true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert!(work.cut);
    writes(&saraa, &work, &cart, "whole.rs", "// whole\n");

    // Now hers ends. The next turn of the new program does not wait for the one that is gone.
    let (saraa, _) = starts_again(saraa);
    both_are_there(&bat, &saraa, &id);
    may_change_code(&saraa, &id);
    is_ready(&saraa, &id, &lid, &cart);
    let ask = turn("t3", Some(&lid), &cart, true);
    let work = saraa.team.begin_there(&saraa.host, &id, &ask).unwrap();
    assert!(work.cut);
    let sent = saraa.team.end_there(&work.id, "Both files", true);
    assert_eq!(sent[0].files, 2, "{sent:?}");
    own_checkout_is_as_it_was(&root);
}

#[test]
fn the_real_tools_work_over_the_link_and_go_on_after_a_turn_that_was_cut() {
    let (bat, root, id) = admin_with(fast());
    let saraa = comes(&bat, &id, "Saraa");
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let calls = |work: &WorkThere, tool: &str, args: Value| saraa.team.call_there(&work.id, &cart, tool, &args);

    let work = goes(&saraa, &id, "t1", &lid, &cart);
    let listed = calls(&work, "list_files", json!({})).unwrap();
    assert!(listed.contains("cart.rs"), "{listed}");
    let text = calls(&work, "read_file", json!({ "path": "cart.rs" })).unwrap();
    assert!(text.contains("fn total() {}"), "{text}");
    let edit = json!({ "path": "cart.rs", "old": "{}", "new": "{ sum() }" });
    calls(&work, "edit_file", edit).unwrap();
    calls(
        &work,
        "write_file",
        json!({ "path": "src/sum.rs", "text": "fn sum() {}\n" }),
    )
    .unwrap();
    for path in ["../cart-demo/cart.rs", "/etc/hosts", ".GIT/config"] {
        assert!(calls(&work, "read_file", json!({ "path": path })).is_err(), "{path}");
    }
    assert_eq!(bat.workspace(&id)["core"]["works"][0]["files"], 2);
    saraa.team.end_there(&work.id, "", false);

    // The next turn has the new file too, and sends both.
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert!(work.cut);
    let changed = calls(&work, "show_changes", json!({})).unwrap();
    assert!(
        changed.contains("cart.rs") && changed.contains("src/sum.rs"),
        "{changed}"
    );
    let edit = json!({ "path": "src/sum.rs", "old": "{}", "new": "{ 1 }" });
    calls(&work, "edit_file", edit).unwrap();
    let sent = saraa.team.end_there(&work.id, "Count", true);
    assert_eq!((sent[0].files, &sent[0].why), (2, &None), "{sent:?}");
    let commit = sent[0].commit.clone().unwrap();
    assert_eq!(git(&root, &["show", &format!("{commit}:src/sum.rs")]), "fn sum() { 1 }");
    own_checkout_is_as_it_was(&root);
}

#[test]
fn three_agents_work_in_one_branch_and_everything_arrives() {
    let (bat, saraa, id, root) = one_has_it();
    let tomo = comes(&bat, &id, "Tomo");
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    is_ready(&tomo, &id, &lid, &cart);
    let mut commits = Vec::new();
    for round in 0..3 {
        let hers = goes(&saraa, &id, &format!("s{round}"), &lid, &cart);
        let his = goes(&tomo, &id, &format!("t{round}"), &lid, &cart);
        let mut own = begins(&bat, &id, &lid, &cart);
        wait("the agent of Bat has a place", || {
            if let Err(NoWork::Busy) = &own {
                own = begins(&bat, &id, &lid, &cart);
            }
            own.is_ok()
        });
        let own = own.unwrap_or_else(|why| panic!("{why}"));
        writes(&saraa, &hers, &cart, &format!("s{round}.rs"), "// Saraa\n");
        writes(&tomo, &his, &cart, &format!("t{round}.rs"), "// Tomo\n");
        write(&own.copies[0].dir, &format!("b{round}.rs"), "// Bat\n");
        std::thread::scope(|scope| {
            let of_saraa = scope.spawn(|| saraa.team.end_there(&hers.id, "Hers", true));
            let of_tomo = scope.spawn(|| tomo.team.end_there(&his.id, "His", true));
            let of_bat = ends(&bat, own, true);
            for sent in [of_saraa.join().unwrap(), of_tomo.join().unwrap(), of_bat] {
                commits.push(sent[0].commit.clone().unwrap_or_else(|| panic!("{sent:?}")));
            }
        });
    }
    wait("all of them are in the branch", || {
        let line = line(&bat, &id, &lid, &cart).unwrap();
        let all = git(&root, &["rev-list", &line]);
        commits.iter().all(|commit| all.contains(commit.as_str()))
    });
    let names = git(
        &root,
        &[
            "log",
            "--format=%an",
            "--no-merges",
            &line(&bat, &id, &lid, &cart).unwrap(),
        ],
    );
    for name in ["Saraa", "Tomo"] {
        assert_eq!(names.lines().filter(|one| *one == name).count(), 3, "{names}");
    }
    assert_eq!(place(&bat, &id, &lid, &cart)["conflicts"], json!([]));
}

/// Saraa's agent and Bat change one line, and Bat was first.
fn a_conflict_of_a_guest(bat: &Computer, saraa: &Computer, id: &str, lid: &str, cart: &str) -> PathBuf {
    let mine = copy(bat, id, lid, cart);
    let work = goes(saraa, id, "t1", lid, cart);
    writes(saraa, &work, cart, "cart.rs", "fn total() { saraa }\n");
    write(&mine, "cart.rs", "fn total() { bat }\n");
    sends(bat, id, lid, cart);
    let sent = saraa.team.end_there(&work.id, "Hers", true);
    assert!(sent[0].commit.is_some(), "{sent:?}");
    wait("the conflict is named", || {
        place(bat, id, lid, cart)["conflicts"][0].is_object() && place(saraa, id, lid, cart)["conflicts"][0].is_object()
    });
    mine
}

#[test]
fn a_conflict_of_a_guest_goes_to_the_agent_of_that_guest() {
    let (bat, saraa, id, _) = one_has_it();
    may_change_code(&bat, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let mine = a_conflict_of_a_guest(&bat, &saraa, &id, &lid, &cart);
    let named = |computer: &Computer| place(computer, &id, &lid, &cart)["conflicts"][0].clone();
    for (computer, is_mine) in [(&bat, false), (&saraa, true)] {
        let now = named(computer);
        assert_eq!(
            (&now["name"], &now["mine"], &now["by_agent"], &now["on"]),
            (&json!("Saraa"), &json!(is_mine), &json!(true), &json!(bat.me().hex())),
            "{now}"
        );
    }
    assert_eq!(bat.team.status()["needs"], 0, "it is nothing for the person there");
    // The agent of Saraa is told, and the one of Bat is not.
    let waits = |computer: &Computer| {
        let lanes = view(computer, &id).lanes;
        lanes.into_iter().find(|lane| lane.lid == lid).unwrap().conflicts
    };
    let files = vec![(cart.clone(), vec!["cart.rs".to_string()])];
    wait("it waits for the agent of Saraa", || waits(&saraa) == files);
    assert_eq!(waits(&bat), Vec::new());
    let refused = does(&bat, &id, &lid, "settle", json!({ "repo": cart, "do": "start" }));
    assert!(refused.is_err(), "Bat does not take it from her agent: {refused:?}");
    // The agent of Bat goes on beside it.
    let own = begins(&bat, &id, &lid, &cart).unwrap();
    assert_eq!(own.copies[0].conflict, None);
    ends(&bat, own, true);

    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert_eq!(work.places[0].conflict, ["cart.rs"]);
    assert!(reads(&saraa, &work, &cart, "cart.rs").unwrap().contains("<<<<<<<"));
    writes(&saraa, &work, &cart, "cart.rs", "fn total() { bat + saraa }\n");
    let sent = saraa.team.end_there(&work.id, "Settle it", true);
    assert!(sent[0].commit.is_some() && sent[0].marked.is_empty(), "{sent:?}");
    wait("everybody has it and nothing waits", || {
        read(&mine, "cart.rs") == "fn total() { bat + saraa }\n" && named(&bat).is_null() && named(&saraa).is_null()
    });
}

#[test]
fn a_conflict_that_the_guest_gives_up_is_for_the_person_there() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let mine = a_conflict_of_a_guest(&bat, &saraa, &id, &lid, &cart);
    for n in 0..3 {
        let work = goes(&saraa, &id, &format!("again{n}"), &lid, &cart);
        assert_eq!(work.places[0].conflict, ["cart.rs"], "{n}");
        let sent = saraa.team.end_there(&work.id, "Nothing", true);
        assert_eq!(sent[0].marked, ["cart.rs"], "{sent:?}");
    }
    let named = |computer: &Computer| place(computer, &id, &lid, &cart)["conflicts"][0].clone();
    wait("it is for the person now", || {
        let (his, hers) = (named(&bat), named(&saraa));
        his["mine"] == true && his["by_agent"] == false && hers["mine"] == false && hers["on"].is_null()
    });
    assert_eq!(bat.team.status()["needs"], 1);
    // They are not Bat's own changes, which he reads beside them.
    assert_eq!(named(&bat)["from_name"], "Saraa");
    let ask = turn("t9", Some(&lid), &cart, true);
    assert_eq!(saraa.team.begin_there(&saraa.host, &id, &ask), Err(NoThere::Conflict));
    let settle = |what: &str| does(&bat, &id, &lid, "settle", json!({ "repo": cart, "do": what })).unwrap();
    let begun = settle("start");
    let folder = PathBuf::from(begun["worktree"].as_str().unwrap());
    write(&folder, "cart.rs", "fn total() { both }\n");
    assert_eq!(settle("done")["state"], "done");
    wait("it is settled", || {
        read(&mine, "cart.rs") == "fn total() { both }\n" && named(&bat).is_null()
    });
    let work = goes(&saraa, &id, "t10", &lid, &cart);
    assert_eq!(reads(&saraa, &work, &cart, "cart.rs").unwrap(), "fn total() { both }\n");
    saraa.team.end_there(&work.id, "", true);
}

#[test]
fn a_conflict_that_the_agent_leaves_at_once_is_for_the_person_there() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let mine = a_conflict_of_a_guest(&bat, &saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    let sent = saraa.team.end_there(&work.id, "Which one is right?", true);
    assert_eq!(sent[0].marked, ["cart.rs"], "{sent:?}");
    let named = |computer: &Computer| place(computer, &id, &lid, &cart)["conflicts"][0].clone();
    never("one turn is enough", || named(&bat)["mine"] == true);

    // Her agent will not try it again. She has no folder of it, so it is not for her.
    saraa.team.leave_conflict(&saraa.host, &id, &lid, &cart);
    wait("it is for Bat", || {
        let (his, hers) = (named(&bat), named(&saraa));
        his["mine"] == true && his["by_agent"] == false && hers["mine"] == false
    });
    wait("everybody reads whose it is", || {
        let says = |text: &String| text.contains("Mac of Bat has to");
        saraa.texts(&id).iter().any(says) && bat.texts(&id).iter().any(says)
    });
    let texts = saraa.texts(&id);
    assert!(!texts.iter().any(|text| text.contains("Saraa has to")), "{texts:?}");
    let settle = |what: &str| does(&bat, &id, &lid, "settle", json!({ "repo": cart, "do": what })).unwrap();
    let folder = PathBuf::from(settle("start")["worktree"].as_str().unwrap());
    write(&folder, "cart.rs", "fn total() { both }\n");
    assert_eq!(settle("done")["state"], "done");
    wait("it is settled", || {
        read(&mine, "cart.rs") == "fn total() { both }\n" && named(&bat).is_null() && named(&saraa).is_null()
    });
    // Who may not work there cannot do that either.
    let leaves = |lid: &str, rid: &str| CoreAsk {
        lid: Some(lid.to_string()),
        rids: vec![rid.to_string()],
        ..frame(&id, "leave")
    };
    assert_eq!(why(&asks(&saraa, &bat, &leaves("../x", &cart), b"")), "no");
    opens(&bat, &id, false);
    assert!(!asks(&saraa, &bat, &leaves(&lid, &cart), b"").0.ok);
}

#[test]
fn a_turn_that_is_over_frees_the_branch_when_the_other_computer_is_back() {
    let mut options = fast();
    options.pace.end_waits = Duration::from_millis(300);
    let (bat, root, id) = admin_with(fast());
    has_tools(&bat);
    let saraa = Computer::with("Saraa", options);
    saraa.switch(true);
    joins_with(&bat, &saraa, &id, "Saraa", "participant", "");
    may_change_code(&saraa, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let core = || bat.workspace(&id)["core"]["works"].clone();
    for well in [true, false] {
        let work = goes(&saraa, &id, &format!("t-{well}"), &lid, &cart);
        let begun = line(&bat, &id, &lid, &cart);
        assert!(begun.is_some(), "the branch has its start");
        writes(&saraa, &work, &cart, "half.rs", "// half\n");
        writes(&saraa, &work, &cart, "half.rs", "// half of it\n");
        writes(&saraa, &work, &cart, "more.rs", "// more\n");
        saraa.switch(false);
        wait("the connection is lost", || bat.sees(&id, &saraa) != "online");
        let sent = saraa.team.end_there(&work.id, "Half", well);
        // Nothing went into the branch, and the caller knows that files are left there.
        assert_eq!((sent.len(), &sent[0].commit), (1, &None), "{sent:?}");
        assert!(
            sent[0].why.is_some() == well && (well || sent[0].files == 2),
            "{sent:?}"
        );
        assert_eq!(core().as_array().unwrap().len(), 1, "it was not told yet");
        saraa.switch(true);
        both_are_there(&bat, &saraa, &id);
        wait("the branch is free", || core() == json!([]));
        assert_eq!(line(&bat, &id, &lid, &cart), begun, "nothing went into the branch");
        // Bat's list of the branches can come later than the connection.
        wait("Saraa knows it too", || line(&saraa, &id, &lid, &cart) == begun);
        is_ready(&saraa, &id, &lid, &cart);
    }
    let work = goes(&saraa, &id, "next", &lid, &cart);
    assert!(work.cut);
    let sent = saraa.team.end_there(&work.id, "Both", true);
    assert_eq!(sent[0].files, 2, "{sent:?}");
    own_checkout_is_as_it_was(&root);
}

#[test]
fn a_turn_that_only_read_leaves_nothing_there() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    reads(&saraa, &work, &cart, "cart.rs").unwrap();
    assert_eq!(saraa.team.end_there(&work.id, "", false), []);
}

#[test]
fn a_turn_without_a_branch_reads_what_the_default_branch_has() {
    let (bat, saraa, id, root) = one_has_it();
    let tomo = comes(&bat, &id, "Tomo");
    let cart = rid(&bat, &id, "cart-demo");
    opens(&bat, &id, true);
    wait("it is open", || {
        state_of(&saraa, &id, &cart) == Some(Open::Yes) && state_of(&tomo, &id, &cart) == Some(Open::Yes)
    });
    std::fs::write(root.join("cart.rs"), "// only in the folder of Bat\n").unwrap();
    let begins = |who: &Computer, name: &str| {
        who.team
            .begin_there(&who.host, &id, &turn(name, None, &cart, false))
            .unwrap()
    };
    let hers = begins(&saraa, "s1");
    let first = git(&root, &["rev-parse", "--short=7", "main"]);
    assert_eq!(
        (hers.places[0].at.clone(), hers.places[0].write),
        (format!("main at {first}"), false)
    );
    assert_eq!(reads(&saraa, &hers, &cart, "cart.rs").unwrap(), "fn total() {}\n");
    let refused = saraa
        .team
        .call_there(&hers.id, &cart, "write_file", &json!({ "path": "x" }));
    assert_eq!(
        refused,
        Err("This turn only reads. Nothing can be changed.".to_string())
    );

    // While she reads, the folder stands still, also for who comes later.
    git(&root, &["commit", "--quiet", "-am", "second"]);
    let his = begins(&tomo, "t1");
    assert_eq!(his.places[0].at, hers.places[0].at);
    let folder = argus_projects::lane::readings(&bat.daemon.data);
    assert_eq!(folder.len(), 1);
    assert!(bat.team.inner.core.folders.lock().unwrap().is_empty());
    saraa.team.end_there(&hers.id, "", true);
    tomo.team.end_there(&his.id, "", true);
    let hers = begins(&saraa, "s2");
    assert_eq!(
        reads(&saraa, &hers, &cart, "cart.rs").unwrap(),
        "// only in the folder of Bat\n"
    );
    opens(&bat, &id, false);
    wait("the folder is gone with the switch", || {
        // It is looked for once a minute only.
        *bat.team.inner.core.tidied() = None;
        argus_projects::lane::readings(&bat.daemon.data).is_empty()
    });
    assert_eq!(git(&root, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn folders_of_guests_go_with_the_branch_and_with_the_workspace_but_for_work_nobody_sent() {
    let (bat, saraa, id, root) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    opens(&bat, &id, true);
    let mut folders = Vec::new();
    for (name, well) in [("closed", true), ("left", true), ("open", false)] {
        let lid = makes(&bat, &id, name, &[&cart]);
        is_ready(&saraa, &id, &lid, &cart);
        let work = goes(&saraa, &id, name, &lid, &cart);
        writes(&saraa, &work, &cart, "x.rs", "// x\n");
        let folder = guest(&bat, &id, &lid, &cart, &saraa)["worktree"]
            .as_str()
            .unwrap()
            .to_string();
        saraa.team.end_there(&work.id, "Work", well);
        wait("it is over", || bat.workspace(&id)["core"]["works"] == json!([]));
        folders.push((lid, PathBuf::from(folder)));
    }
    let life = bat.team.inner.state().spaces[&id].rec.life();
    let known = || Rows(bat.daemon.store()).guests().unwrap();
    assert_eq!(known().len(), 3);
    assert!(known().iter().all(|(of, _)| *of == life));

    // An earlier Argus writes the record of a branch without what it does not know.
    {
        let st = bat.team.inner.state();
        let lane = &st.spaces[&id].lanes.all[&folders[1].0];
        let record = crate::records::lane_record(&life, lane, 1).unwrap();
        assert!(!record.data.contains("saraa-agent"), "{}", record.data);
        Rows(bat.daemon.store()).put(&[record]).unwrap();
    }
    let (bat, _) = starts_again(bat);
    let known = || Rows(bat.daemon.store()).guests().unwrap();
    assert!(
        guest(&bat, &id, &folders[1].0, &cart, &saraa).is_object(),
        "it is known again"
    );

    let looks = || *bat.team.inner.core.tidied() = None;
    let path = format!("team/workspaces/{id}/branches/{}", folders[0].0);
    bat.post(&path, json!({ "close": true })).unwrap();
    wait("the folder of the closed branch is gone", || {
        looks();
        !folders[0].1.exists() && known().len() == 2
    });
    assert!(folders[1].1.exists() && folders[2].1.exists());
    bat.post(&format!("team/workspaces/{id}/leave"), json!({})).unwrap();
    wait("the one whose work is in the branch is gone", || {
        looks();
        !folders[1].1.exists() && known().len() == 1
    });
    never("work that nobody sent goes", || {
        looks();
        !folders[2].1.join("x.rs").exists() || known().is_empty()
    });
    // Nothing of the workspace is left to show it, so it is among the worktrees of its project.
    let graphs = || {
        let (files, symbols) = (1, 1);
        vec![argus_projects::Graph {
            root: root.clone(),
            files,
            symbols,
        }]
    };
    let ctx = argus_projects::Context {
        codex_home: None,
        graphs: &graphs,
        stored: &argus_projects::NoShelf,
    };
    wait("it is in the list", || {
        looks();
        let all = argus_projects::Projects::new().infos(&ctx);
        let folder = folders[2].1.canonicalize().unwrap();
        all.iter().any(|project| project.worktrees.contains(&folder))
    });
    assert_eq!(git(&root, &["symbolic-ref", "--short", "HEAD"]), "main");
}

#[test]
fn what_does_the_same_as_before_works_with_an_earlier_argus() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let says = |v: u32| {
        let mut st = saraa.team.inner.state();
        st.spaces.get_mut(&id).unwrap().live.get_mut(&bat.me()).unwrap().told.v = v;
    };
    says(2);
    assert_eq!(state_of(&saraa, &id, &cart), Some(Open::Old));
    let ask = turn("t1", Some(&lid), &cart, true);
    assert_eq!(saraa.team.begin_there(&saraa.host, &id, &ask), Err(NoThere::Old));
    // The changes in the branch can be read there as before.
    let path = format!("team/workspaces/{id}/diff?repo={cart}&branch={lid}&of=line");
    wait("the branch is shown", || saraa.get(&path)["state"] == "ready");
    says(3);
    saraa.switch(false);
    wait("it is away", || state_of(&saraa, &id, &cart) == Some(Open::Away));
    assert_eq!(saraa.team.begin_there(&saraa.host, &id, &ask), Err(NoThere::Away));
}

#[test]
fn a_folder_that_was_not_made_to_its_end_is_known_and_made_anew() {
    let (bat, saraa, id, root) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    let folder = guest(&bat, &id, &lid, &cart, &saraa)["worktree"]
        .as_str()
        .unwrap()
        .to_string();
    let folder = PathBuf::from(folder);
    saraa.team.end_there(&work.id, "", true);
    // As it is when the program is killed while git writes the files.
    let at = bat.team.inner.at(&bat.host, &id, &lid, &cart).unwrap();
    let half = |here: &mut crate::lanes::RepoHere| here.guests.values_mut().for_each(|copy| copy.making = true);
    bat.team.inner.note(&*bat.host, &at, half).unwrap();
    std::fs::remove_file(folder.join("cart.rs")).unwrap();
    let (bat, _) = starts_again(bat);
    has_tools(&bat);
    both_are_there(&bat, &saraa, &id);
    is_ready(&saraa, &id, &lid, &cart);
    wait("it is taken away, though nobody comes back", || {
        *bat.team.inner.core.tidied() = None;
        !folder.exists() && Rows(bat.daemon.store()).guests().unwrap().is_empty()
    });
    let trees = || git(&root, &["worktree", "list"]).lines().count();
    assert_eq!(trees(), 1);
    let work = goes(&saraa, &id, "t2", &lid, &cart);
    assert_eq!((work.cut, trees()), (false, 2));
    assert_eq!(reads(&saraa, &work, &cart, "cart.rs").unwrap(), "fn total() {}\n");
    saraa.team.end_there(&work.id, "", true);
}

#[test]
fn a_folder_that_is_ready_by_now_is_not_taken_for_a_part_of_one() {
    let (bat, saraa, id, _) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    writes(&saraa, &work, &cart, "half.rs", "// half\n");
    let folder = guest(&bat, &id, &lid, &cart, &saraa)["worktree"]
        .as_str()
        .unwrap()
        .to_string();
    saraa.team.end_there(&work.id, "", false);
    wait("it is over", || bat.workspace(&id)["core"]["works"] == json!([]));
    // What a look had read while git still made it.
    let (life, rec) = Rows(bat.daemon.store()).guests().unwrap().remove(0);
    let (whose, copy) = rec.repos[&cart].iter().next().unwrap();
    let mut old = copy.clone();
    old.making = true;
    let whose = crate::rule::Guest::of(whose).unwrap();
    bat.team.inner.tidy_copy(&bat.host, &life, &lid, &cart, whose, &old);
    assert_eq!(read(Path::new(&folder), "half.rs"), "// half\n");
}

#[test]
fn a_turn_that_asks_nothing_for_long_ends() {
    let mut options = fast();
    options.pace.guest_idle = Duration::from_secs(4);
    ends_and_goes_on_with(options, "the silence ends it", |_, _, _| {}, |_, _, _| {});
}

#[test]
fn the_link_off_there_ends_it() {
    let stops = |bat: &Computer, _: &Computer, _: &str| bat.switch(false);
    ends_and_goes_on("the link ends it", stops, |bat, saraa, id| {
        bat.switch(true);
        both_are_there(bat, saraa, id);
    });
}

#[test]
fn a_member_that_leaves_has_no_work_there_any_more() {
    let (bat, saraa, id, root) = one_has_it();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    opens(&bat, &id, true);
    is_ready(&saraa, &id, &lid, &cart);
    let work = goes(&saraa, &id, "t1", &lid, &cart);
    writes(&saraa, &work, &cart, "half.rs", "// half\n");
    let before = line(&bat, &id, &lid, &cart);
    saraa.post(&format!("team/workspaces/{id}/leave"), json!({})).unwrap();
    wait("her work is over", || bat.workspace(&id)["core"]["works"] == json!([]));
    assert!(reads(&saraa, &work, &cart, "half.rs").is_err());
    assert_eq!(line(&bat, &id, &lid, &cart), before);
    // Its folder still says whose it is.
    let left = place(&bat, &id, &lid, &cart)["guests"][0].clone();
    assert_eq!(
        (&left["name"], &left["state"]),
        (&json!("Saraa"), &json!("changed")),
        "{left}"
    );
    own_checkout_is_as_it_was(&root);
}
