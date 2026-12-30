//! The registers: what is taken from another computer, and what is dropped.

use super::*;

const W: &str = "ws_1234";
const CART: &str = "r_00000000000000ca";
const PAY: &str = "r_00000000000000fa";

fn id(letter: char) -> String {
    letter.to_string().repeat(64)
}

fn commit(letter: char) -> String {
    letter.to_string().repeat(40)
}

fn repo(ver: u64, by: char) -> WireLaneRepo {
    WireLaneRepo {
        rid: CART.to_string(),
        k: WireKeeper {
            ver,
            by: id(by),
            keeper: Some(id(by)),
            start: commit('1'),
        },
        p: None,
    }
}

fn lane(name: &str, ver: u64, by: char) -> WireLane {
    WireLane {
        lid: lane_id(W, name),
        ver,
        by: id(by),
        name: name.to_string(),
        open: true,
        made_by: id('a'),
        made_at: 1_000,
        at: 1_000,
        repos: vec![repo(1, 'a')],
        ..WireLane::default()
    }
}

fn pull(ver: u64, by: char, number: u64, state: &str) -> WirePull {
    WirePull {
        ver,
        by: id(by),
        number,
        state: state.to_string(),
        head: commit('2'),
        who: id(by),
        ..WirePull::default()
    }
}

#[test]
fn of_two_registers_the_newer_one_holds_and_a_tie_goes_to_the_higher_member() {
    assert!(is_newer((2, "a"), (1, "b")));
    assert!(is_newer((2, "b"), (2, "a")));
    assert!(!is_newer((2, "a"), (2, "a")));
    assert!(!is_newer((1, "b"), (2, "a")));
    // One at the end of the numbers would leave no room for a next one.
    assert!(is_newer((AHEAD, "a"), (0, "")));
    assert!(!is_newer((u64::MAX, "a"), (2, "a")));
}

#[test]
fn two_computers_end_with_the_same_whoever_hears_it_first() {
    let (mut one, mut two) = (lane("fix-login", 3, 'a'), lane("fix-login", 2, 'c'));
    // Bat closed it. Saraa began to put it together and opened a pull request.
    one.open = false;
    two.repos = vec![WireLaneRepo {
        p: Some(pull(1, 'c', 7, "open")),
        ..repo(2, 'c')
    }];
    let (first, second) = (one.clone(), two.clone());
    let cart = BTreeSet::from([CART.to_string()]);
    assert_eq!(take_newer(&mut one, second), Some(cart.clone()));
    assert_eq!(take_newer(&mut two, first), Some(cart));
    assert_eq!(one, two);
    // Each of the three is by itself: the newest of each is there.
    assert!(!one.open);
    assert_eq!(one.repos[0].k.keeper, Some(id('c')));
    assert_eq!(one.repos[0].p.as_ref().map(|pull| pull.number), Some(7));
    // Nothing is new any more, so nothing is told on.
    assert_eq!(take_newer(&mut one, two), None);
}

#[test]
fn a_repository_somebody_adds_comes_along_and_none_goes() {
    let mut mine = lane("fix-login", 1, 'a');
    let mut theirs = lane("fix-login", 1, 'a');
    theirs.repos = vec![WireLaneRepo {
        rid: PAY.to_string(),
        ..repo(1, 'b')
    }];
    let pay = BTreeSet::from([PAY.to_string()]);
    assert_eq!(take_newer(&mut mine, theirs), Some(pay));
    let rids: Vec<&str> = mine.repos.iter().map(|repo| repo.rid.as_str()).collect();
    assert_eq!(rids, [CART, PAY]);
}

#[test]
fn a_branch_that_is_not_what_it_says_is_dropped() {
    let good = lane("fix-login", 1, 'a');
    assert_eq!(clean_lane(W, good.clone(), 5_000), Some(good.clone()));
    let bad = |change: fn(&mut WireLane)| {
        let mut lane = good.clone();
        change(&mut lane);
        assert_eq!(clean_lane(W, lane, 5_000), None);
    };
    // The name reaches refs, folders and commands: only one this computer would have made too.
    for name in [
        "../up",
        "a b",
        "-x",
        "Fix-Login",
        "a..b",
        "x.lock",
        "",
        "1234",
        "@{-1}",
        "a/b",
    ] {
        let mut lane = lane(name, 1, 'a');
        assert_eq!(clean_lane(W, lane.clone(), 5_000), None, "{name}");
        lane.lid = good.lid.clone();
        assert_eq!(clean_lane(W, lane, 5_000), None, "{name}");
    }
    // The id of another branch, or of one in another workspace.
    bad(|lane| lane.lid = lane_id(W, "other"));
    assert_eq!(clean_lane("ws_other", good.clone(), 5_000), None);
    bad(|lane| lane.ver = 0);
    bad(|lane| lane.by = "bat".to_string());
    bad(|lane| lane.repos[0].rid = "../r".to_string());
    bad(|lane| lane.repos[0].k.start = "--upload-pack=x".to_string());
    bad(|lane| lane.repos[0].k.keeper = Some("x".to_string()));
    bad(|lane| lane.repos.push(lane.repos[0].clone()));
    // A pull request that is none goes alone, and a time to come is no time to come.
    let mut lane = good.clone();
    lane.repos[0].p = Some(pull(1, 'b', 0, "open"));
    lane.made_at = i64::MAX;
    let clean = clean_lane(W, lane, 5_000).unwrap();
    assert_eq!((clean.repos[0].p.clone(), clean.made_at), (None, 5_300));
}

#[test]
fn a_row_is_taken_without_what_is_no_commit_no_member_and_no_path() {
    let member = "a".repeat(16);
    let stuck = |member: &str, files: &[&str]| WireStuck {
        member: member.to_string(),
        commit: commit('3'),
        files: files.iter().map(|file| file.to_string()).collect(),
        ..WireStuck::default()
    };
    let head = WireHead {
        lid: lane_id(W, "fix-login"),
        can: true,
        line: Some("HEAD".to_string()),
        open: vec![
            (member.clone(), commit('4')),
            (member.clone(), "--all".to_string()),
            ("bat".to_string(), commit('4')),
        ],
        stuck: vec![stuck(&member, &["src/a.rs", "../../b.rs"]), stuck("bat", &[])],
        files: u32::MAX,
        ..WireHead::default()
    };
    let clean = clean_head(head.clone()).unwrap();
    assert_eq!(clean.line, None);
    assert_eq!(clean.open, [(member.clone(), commit('4'))]);
    assert_eq!(clean.stuck.len(), 1);
    assert_eq!(clean.stuck[0].files, ["src/a.rs"]);
    assert_eq!(clean.files, 1_000_000);
    let other = WireHead {
        lid: "fix-login".to_string(),
        ..head
    };
    assert_eq!(clean_head(other), None);
}

#[test]
fn a_long_list_goes_in_pieces_that_the_link_takes_and_none_is_lost() {
    let rows: Vec<String> = (0..500).map(|n| format!("{n:>2000}")).collect();
    let of = |list: Vec<String>| Msg::Lanes {
        w: list.join(","),
        list: Vec::new(),
    };
    let pieces = in_pieces(rows.clone(), of);
    assert!(pieces.len() > 1);
    let mut back = Vec::new();
    for piece in pieces {
        assert!(serde_json::to_vec(&piece).unwrap().len() < 200 * 1024);
        let Msg::Lanes { w, .. } = piece else { panic!() };
        back.extend(w.split(',').map(str::to_string));
    }
    assert_eq!(back, rows);
    assert!(in_pieces(Vec::<String>::new(), of).is_empty());
}

#[test]
fn the_log_gets_a_fixed_text_and_none_of_gits_words() {
    for (error, text) in [
        ("git took longer than 60 s", "it took too long"),
        (
            "git update-ref failed: fatal: Unable to create '/Users/bat/shop/.git/refs/x.lock': File exists.",
            "another git works there",
        ),
        (
            "write /Users/bat/shop/a.txt: No space left on device (os error 28)",
            "the disk is full",
        ),
        ("fatal: bad object 1234", "a commit is missing"),
        ("the salary list of Bat", "another reason"),
    ] {
        assert_eq!(mover::kind_of(error), text);
    }
}

#[test]
fn a_reason_ends_before_the_words_of_git() {
    let why = "it holds something git does not allow: error: object 3646: contains '.git'\nfatal: fsck error";
    assert_eq!(world::our_words(why), "it holds something git does not allow");
    assert_eq!(world::our_words("a.txt is too large"), "a.txt is too large");
}
