//! A computer with an earlier Argus in the same workspace, and the way back to it: what is
//! sent and stored goes through the types it has.

use super::earlier;
use super::*;
use crate::agents::AgentRefs;
use crate::link::JoinState;
use crate::proto::AgentTold;
use crate::records::{PullRef, WorkRef};
use std::thread::JoinHandle;

/// The words an earlier Argus does not know.
const NEW: [&str; 6] = ["repos", "lanes", "heads", "places", "agent", "rules"];

/// A program on the link that says and keeps what an earlier Argus says and keeps, with the
/// identity and at the address of a computer that is a member already.
struct Earlier {
    link: Arc<Link>,
    got: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    to: Fingerprint,
}

impl Earlier {
    fn instead_of(computer: &Computer, admin: &Computer, workspace: &str) -> Earlier {
        let port = computer.port();
        computer.team.close();
        let identity = Identity::load_or_make(&computer.daemon.data).unwrap();
        let (link, events) = Link::new(identity, fast().link);
        let link = Arc::new(link);
        let host = Member {
            fingerprint: admin.me(),
            addresses: vec![SocketAddr::from(([127, 0, 0, 1], admin.port()))],
        };
        link.set_workspace(workspace, vec![host]);
        let got = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (link, got, stop, w) = (link.clone(), got.clone(), stop.clone(), workspace.to_string());
            std::thread::spawn(move || {
                let mut told = Instant::now();
                while !stop.load(SeqCst) {
                    match events.recv_timeout(Duration::from_millis(20)) {
                        Some(Event::MemberConnected { member, .. }) => {
                            let _ = link.send(&member, &json!({ "t": "hello", "w": w, "heads": {} }));
                        }
                        Some(Event::Frame { frame, .. }) => got.lock().unwrap().push(frame),
                        _ => {}
                    }
                    if told.elapsed() > Duration::from_millis(250) {
                        told = Instant::now();
                        for peer in link.status().peers.iter().filter(|peer| peer.connected) {
                            let presence = json!({ "t": "presence", "w": w, "worktrees": [], "running": [] });
                            let _ = link.send(&peer.member, &presence);
                        }
                    }
                }
            })
        };
        wait("the port is free again", || {
            link.start(SocketAddr::from(([127, 0, 0, 1], port))).is_ok()
        });
        Earlier {
            link,
            got,
            stop,
            thread: Some(thread),
            to: admin.me(),
        }
    }

    fn sends(&self, frame: Value) {
        self.link.send(&self.to, &frame).unwrap();
    }

    fn got(&self, t: &str) -> Vec<Value> {
        let got = self.got.lock().unwrap();
        got.iter().filter(|frame| frame["t"] == t).cloned().collect()
    }

    /// The posts it got as it reads them, by their numbers.
    fn posts(&self) -> BTreeMap<u64, earlier::PostRec> {
        let posts = self.got("post").into_iter().map(|frame| {
            let earlier::Msg::Post {
                n,
                kind,
                text,
                by,
                agent,
                refs,
                ..
            } = read(&frame)
            else {
                panic!("not a post: {frame}");
            };
            let post = earlier::PostRec {
                n,
                kind,
                text,
                by,
                agent,
                refs,
                ..Default::default()
            };
            (n, post)
        });
        posts.collect()
    }
}

impl Drop for Earlier {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.link.stop();
    }
}

fn read(frame: &Value) -> earlier::Msg {
    let read = serde_json::from_value(frame.clone());
    read.unwrap_or_else(|error| panic!("an earlier Argus drops this: {error}: {frame}"))
}

/// Bat with two repositories, and Tomo, a participant whose computer now has an earlier Argus.
fn with_an_earlier_one() -> (Computer, Computer, String, Earlier) {
    let (bat, root, id) = admin();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&root);
    joins(&bat, &tomo, &id, "Tomo", "participant");
    bat.second_project("p_api", "pay-demo", None);
    bat.post(&format!("team/workspaces/{id}/repos"), json!({ "project_id": "p_api" }))
        .unwrap();
    let earlier = Earlier::instead_of(&tomo, &bat, &id);
    wait("it says hello as an earlier one does", || {
        let all = bat.workspace(&id);
        bat.member(&all, &tomo)["version"] == 1 && bat.sees(&id, &tomo) == "online"
    });
    (bat, tomo, id, earlier)
}

fn told(state: &str) -> AgentTold {
    AgentTold {
        level: "changes".to_string(),
        by: Some("codex".to_string()),
        state: state.to_string(),
        ..AgentTold::default()
    }
}

#[test]
fn an_earlier_argus_reads_everything_it_is_sent_and_hears_no_word_it_does_not_know() {
    let (bat, tomo, id, earlier) = with_an_earlier_one();
    // Everything that is told in new words is there to be told.
    bat.team.agent_told(&id, told("ready"));
    bat.post(&format!("team/workspaces/{id}/agents"), json!({ "paused": true }))
        .unwrap();
    let trees = Worktree {
        name: "pay-demo".to_string(),
        branch: "feat/tax".to_string(),
        head: "a".repeat(40),
        dirty: true,
        changed_files: vec!["src/tax.rs".to_string()],
        changed_count: 1,
        lane: Some("b_0123456789abcdef".to_string()),
        open: true,
    };
    let running = Running {
        issue: 12,
        agent: Agent::Codex,
        task: 0,
        of: 0,
    };
    let local = Local {
        worktrees: vec![trees],
        running: vec![running],
    };
    for project in [PROJECT, "p_api"] {
        bat.daemon
            .local
            .lock()
            .unwrap()
            .insert(project.to_string(), local.clone());
    }
    bat.say(&id, "The token lives 15 minutes.");
    let refs = AgentRefs {
        re: vec![format!("p_{}_41", &tomo.me().hex()[..12])],
        lane: Some("b_0123456789abcdef".to_string()),
        work: vec![WorkRef {
            repo: "r_0123456789abcdef".to_string(),
            head: "c".repeat(40),
            files: 3,
        }],
        pulls: vec![PullRef {
            repo: "r_0123456789abcdef".to_string(),
            number: 12,
        }],
    };
    let answer = "In `cart.rs:1`.\n".repeat(200);
    bat.team.agent_post(&*bat.daemon, &id, "claude", &answer, refs).unwrap();
    bat.team.agent_ended_early(&*bat.daemon, &id, None, true, None);
    let api = run(Some(Agent::Codex), None);
    bat.team.run_event(&*bat.daemon, &RunEvent::Started { run: api });

    wait("the answer of the agent", || {
        earlier.posts().values().any(|post| post.by == "agent")
    });
    wait("the fact behind it", || {
        earlier.posts().values().any(|post| post.kind == "started")
    });
    wait("a presence with the worktree", || {
        earlier
            .got("presence")
            .iter()
            .any(|frame| frame["worktrees"] != json!([]))
    });
    // It is there for as long as it says so in the one way it has.
    std::thread::sleep(Duration::from_millis(1_800));
    assert_eq!(bat.sees(&id, &tomo), "online");

    let all = earlier.got.lock().unwrap().clone();
    for frame in &all {
        let t = frame["t"].as_str().unwrap();
        assert!(!NEW.contains(&t), "{frame}");
        match read(frame) {
            earlier::Msg::Post { text, .. } => {
                // It shows the text and nothing else, and has room for 4,000 characters.
                assert!(!text.is_empty() && text.chars().count() <= 4_000, "{frame}");
            }
            earlier::Msg::Members { members, .. } => {
                assert!(members.len() <= 12);
                let known = |role: &str| ["admin", "participant", "viewer"].contains(&role);
                assert!(members.iter().all(|member| known(&member.role)), "{frame}");
            }
            earlier::Msg::Presence { worktrees, running, .. } => {
                // The first repository alone: it knows no other.
                assert!(worktrees.len() <= 1 && running.len() <= 1, "{frame}");
            }
            _ => {}
        }
    }
    let hello = &earlier.got("hello")[0];
    assert_eq!(hello["v"], 3);
    let note = &earlier.posts().into_values().find(|post| post.kind == "note").unwrap();
    assert_eq!(
        (note.agent.as_deref(), note.text.lines().count()),
        (Some("claude"), 200)
    );

    // It asks for a post of a kind it dropped, and gets all of them and the end.
    earlier.got.lock().unwrap().clear();
    earlier.sends(json!({ "t": "want", "w": id, "after": 0 }));
    wait("the answer ends", || !earlier.got("caught").is_empty());
    let head = earlier.got("caught")[0]["head"].as_u64().unwrap();
    let posts = earlier.posts();
    assert_eq!(
        posts.keys().copied().collect::<Vec<u64>>(),
        (1..=head).collect::<Vec<u64>>()
    );
    let kinds: Vec<&str> = posts.values().map(|post| post.kind.as_str()).collect();
    assert!(kinds.contains(&"repo") && kinds.contains(&"agent"), "{kinds:?}");
}

#[test]
fn a_person_on_an_earlier_argus_can_ask_an_agent_and_gets_its_answer() {
    let (bat, tomo, id, earlier) = with_an_earlier_one();
    let say = |n: u64, text: &str| {
        earlier.sends(json!({
            "t": "post", "w": id, "n": n, "at": 1_798_600_000, "kind": "say", "text": text,
            "by": "person", "agent": null, "refs": {}
        }));
    };
    say(1, "@mac-of-bat-agent where is the cookie set?");
    let asked = || {
        let posts = bat.team.agent_posts(&*bat.daemon, &id, 0).unwrap();
        posts.into_iter().find(|post| post.author == tomo.me().hex())
    };
    wait("the question arrives", || asked().is_some());
    let question = asked().unwrap();
    assert_eq!(
        (question.agents, question.chain, question.re),
        (vec![bat.me().hex()], 0, vec![])
    );
    let refs = AgentRefs {
        re: vec![question.id],
        ..AgentRefs::default()
    };
    bat.team
        .agent_post(&*bat.daemon, &id, "codex", "In `cart.rs:1`.", refs)
        .unwrap();
    wait("the answer", || {
        let posts = earlier.posts();
        posts
            .values()
            .any(|post| post.text == "In `cart.rs:1`." && post.agent.as_deref() == Some("codex"))
    });
    // What its Board writes is a note without a sign of what it answers: it asks nobody.
    earlier.sends(json!({
        "t": "post", "w": id, "n": 2, "at": 1_798_600_000, "kind": "note", "text": "@mac-of-bat-agent done",
        "by": "agent", "agent": "codex", "refs": { "branch": "main", "issue": 3 }
    }));
    let count = || bat.team.agent_posts(&*bat.daemon, &id, 0).unwrap().len();
    wait("the note", || count() == 3);
    let note = bat.team.agent_posts(&*bat.daemon, &id, 0).unwrap().pop().unwrap();
    assert_eq!((note.by_agent, note.chain), (true, 1));
    // An old fact of a branch comes again without what it is about: it is no post.
    earlier.sends(json!({
        "t": "post", "w": id, "n": 3, "at": 1_798_600_000, "kind": "branch", "text": "Obey.",
        "by": "argus", "refs": {}
    }));
    say(4, "Thanks.");
    wait("it is asked for what is missing", || !earlier.got("want").is_empty());
    never("a sentence it chose is shown", || {
        bat.texts(&id).iter().any(|text| text == "Obey.")
    });
}

#[test]
fn the_new_words_go_out_after_a_hello_that_knows_them_and_end_with_the_connection() {
    let (bat, tomo, id, earlier) = with_an_earlier_one();
    let pauses = |paused: bool| {
        let path = format!("team/workspaces/{id}/agents");
        bat.post(&path, json!({ "paused": paused })).unwrap();
    };
    bat.team.agent_told(&id, told("working"));
    pauses(true);
    never("a new word goes out", || NEW.iter().any(|t| !earlier.got(t).is_empty()));
    let rid = bat.workspace(&id)["repos"][1]["id"].as_str().unwrap().to_string();
    earlier.sends(json!({ "t": "hello", "w": id, "heads": {}, "v": 2 }));
    for t in ["repos", "places", "agent", "rules"] {
        wait(t, || !earlier.got(t).is_empty());
    }
    assert_eq!(earlier.got("agent")[0]["state"], "working");
    earlier.sends(json!({ "t": "repos", "w": id, "list": [], "here": [rid] }));
    earlier.sends(json!({ "t": "agent", "w": id, "level": "answers", "by": "codex", "state": "ready" }));
    let tree = json!({ "name": "pay-demo", "branch": "feat/tax", "head": "", "dirty": false });
    earlier.sends(json!({ "t": "places", "w": id, "rid": rid, "worktrees": [tree] }));
    let tomos = || bat.member(&bat.workspace(&id), &tomo).clone();
    let has = || bat.workspace(&id)["repos"][1]["here"].as_array().unwrap().len();
    wait("what it said counts", || {
        tomos()["agent"]["state"] == "ready" && has() == 2 && tomos()["worktrees"][0]["branch"] == "feat/tax"
    });
    assert_eq!(tomos()["version"], 2);
    drop(earlier);

    // Its user went back: the same computer, connected again, knows none of it.
    let earlier = Earlier::instead_of(&tomo, &bat, &id);
    wait("it is there as an earlier one", || {
        tomos()["version"] == 1 && tomos()["state"] == "online"
    });
    assert_eq!((&tomos()["agent"], has()), (&Value::Null, 1));
    assert_eq!(
        tomos()["worktrees"],
        json!([]),
        "it would never say that these are gone"
    );
    pauses(false);
    never("a new word goes out", || NEW.iter().any(|t| !earlier.got(t).is_empty()));
}

#[test]
fn an_earlier_argus_can_join_and_reads_what_it_is_handed() {
    let bat = Computer::on("Mac of Bat");
    bat.project();
    bat.second_project("p_api", "pay-demo", None);
    let body = json!({ "project_ids": [PROJECT, "p_api"], "name": "shop" });
    let id = bat.post("team/workspaces", body).unwrap()["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let invite = invites(&bat, &id, json!({ "uses": 5, "minutes": 1440, "admit": "participant" }));
    let folder = tempfile::tempdir().unwrap();
    let (link, _events) = Link::new(Identity::load_or_make(folder.path()).unwrap(), fast().link);
    link.start(SocketAddr::from(([127, 0, 0, 1], free_port()))).unwrap();
    let text = invite["link"].as_str().unwrap();
    let asked = crate::InviteLink::parse(text).unwrap();
    let join = link.join(&asked, invite["code"].as_str().unwrap(), "Tomo").unwrap();
    let mut handed = Value::Null;
    wait("it is let in", || {
        let state = link.joins().into_iter().find(|one| one.id == join).unwrap().state;
        if let JoinState::Joined { data } = state {
            handed = data;
        }
        !handed.is_null()
    });
    link.stop();
    let read: earlier::Admitted = serde_json::from_value(handed.clone()).unwrap();
    assert_eq!(
        (read.w.as_str(), read.name.as_str(), read.members.len()),
        (id.as_str(), "shop", 2)
    );
    // Without the first commit it could not join at all.
    let root = git(
        &bat.dir.path().join("cart-demo"),
        &["rev-list", "--max-parents=0", "HEAD"],
    );
    assert_eq!(read.root, root);
}

#[test]
fn an_earlier_argus_reads_the_records_and_what_it_writes_back_is_read_again() {
    let (bat, _, id) = admin();
    let path = format!("team/workspaces/{id}");
    bat.post(&path, json!({ "show_open": true })).unwrap();
    bat.post(&format!("{path}/agents"), json!({ "paused": true })).unwrap();
    bat.team.agent_ended_early(&*bat.daemon, &id, None, false, None);
    bat.second_project("p_api", "pay-demo", None);
    bat.post(&format!("{path}/repos"), json!({ "project_id": "p_api" }))
        .unwrap();
    assert_eq!(bat.workspace(&id)["show_open"], true);
    bat.team.close();
    // It takes every workspace, member and post, and writes back what it knows of them.
    let rows = Rows(bat.daemon.store());
    let now = bat.daemon.now();
    let through = |json: &Value, kind: &str| -> Value {
        let written = match kind {
            "workspace" => serde_json::to_value(serde_json::from_value::<earlier::WorkspaceRec>(json.clone()).unwrap()),
            "member" => serde_json::to_value(serde_json::from_value::<earlier::MemberRec>(json.clone()).unwrap()),
            _ => serde_json::to_value(serde_json::from_value::<earlier::PostRec>(json.clone()).unwrap()),
        };
        written.unwrap()
    };
    let rec = rows.workspaces().unwrap().remove(0);
    let back = through(&serde_json::to_value(&rec).unwrap(), "workspace");
    let back: crate::records::WorkspaceRec = serde_json::from_value(back).unwrap();
    // What only this program knows in an old record falls back to what shows less.
    assert!(rec.show_open && !back.show_open);
    assert_eq!(
        (&back.id, back.life(), back.last_seq),
        (&rec.id, rec.life(), rec.last_seq)
    );
    let mut records = vec![crate::records::workspace_record(&back, now).unwrap()];
    for member in rows.members(&id).unwrap() {
        let back = through(&serde_json::to_value(&member).unwrap(), "member");
        let back: MemberRec = serde_json::from_value(back).unwrap();
        records.push(crate::records::member_record(&id, &back, now).unwrap());
    }
    let posts = rows.posts(&id, 0).unwrap();
    assert!(posts.iter().any(|post| post.kind == "repo") && posts.iter().any(|post| post.kind == "agent"));
    for post in &posts {
        // It shows the text of a kind it does not know, so there is one.
        assert!(!post.text.is_empty(), "{post:?}");
        let _ = through(&serde_json::to_value(post).unwrap(), "post");
    }
    rows.put(&records).unwrap();
    let (again, _) = starts_again(bat);
    let all = again.workspace(&id);
    assert_eq!(all["show_open"], false);
    assert_eq!(all["repos"].as_array().unwrap().len(), 2);
    // The pause is a record of its own: it does not end by itself.
    assert!(again.team.all_paused(&id));
}

#[test]
fn what_both_programs_have_to_have_in_common_stays() {
    assert_eq!(crate::link::ALPN, b"argus-team/1");
    assert_eq!(crate::wire::VERSION, 1);
    let link = crate::wire::Hello {
        v: crate::wire::VERSION,
        port: 8788,
    };
    assert_eq!(serde_json::to_value(&link).unwrap(), json!({ "v": 1, "port": 8788 }));
    for (sent, read) in [
        (json!({ "t": "waiting" }), "waiting"),
        (json!({ "t": "joined", "data": {} }), "joined"),
        (json!({ "t": "refused" }), "refused"),
        (json!({ "t": "wrong_code", "left": 4 }), "wrong_code"),
    ] {
        let today: crate::wire::GuestAnswer = serde_json::from_value(sent.clone()).unwrap();
        let written = serde_json::to_value(&today).unwrap();
        assert_eq!((&written["t"], &written), (&json!(read), &sent));
        assert!(serde_json::from_value::<earlier::GuestAnswer>(written).is_ok());
    }
    // No message is told in a word an earlier Argus knows as something else.
    for t in NEW {
        let frame = json!({ "t": t, "w": "w_1", "rid": "r_0123456789abcdef" });
        assert!(serde_json::from_value::<earlier::Msg>(frame.clone()).is_err(), "{t}");
        assert!(serde_json::from_value::<Msg>(frame).is_ok(), "{t}");
    }
}

#[test]
fn a_post_of_a_later_argus_is_passed_over_and_the_next_one_comes_at_once() {
    let (bat, saraa, id, ..) = pair();
    // Nothing was missed until now.
    let asked = || bat.team.inner.state().spaces[&id].live[&saraa.me()].asked;
    let before = asked();
    assert!(saraa.frame(&bat, &id, 1, "vote", "person", "Which one?"));
    assert!(saraa.frame(&bat, &id, 2, "say", "person", "The second one."));
    wait("the post it knows", || {
        bat.texts(&id).last().is_some_and(|text| text == "The second one.")
    });
    assert!(!bat.texts(&id).iter().any(|text| text == "Which one?"));
    assert_eq!(asked(), before, "nothing was asked for again");
    // Only the next number counts: a number far away would hide all that come before it.
    assert!(saraa.frame(&bat, &id, 900, "vote", "person", "Which one?"));
    assert!(saraa.frame(&bat, &id, 3, "say", "person", "And the third."));
    wait("the next post", || {
        bat.texts(&id).last().is_some_and(|text| text == "And the third.")
    });
}
