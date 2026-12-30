//! The rule without git: commits are letters with parents, and each step is asked for alone.

use super::*;

const ME: &str = "bbbbbbbbbbbbbbbb";
const BEFORE_ME: &str = "aaaaaaaaaaaaaaaa";
const AFTER_ME: &str = "cccccccccccccccc";

/// One computer whose repository, folder and link do what a test says.
#[derive(Default)]
struct Fake {
    now: Duration,
    /// Every commit that is here, with its parents.
    commits: BTreeMap<String, Vec<String>>,
    /// Commits that lie at the others: a fetch brings them. Not named here: nothing comes.
    away: BTreeMap<String, Vec<String>>,
    /// Commits of `away` that are still on their way.
    coming: Vec<String>,
    /// Commits that are here and only this person's.
    private: Vec<String>,
    /// Pairs that do not fit together.
    fight: Vec<(String, String)>,
    refused: BTreeMap<String, String>,
    broken: Vec<String>,
    copies: Vec<CopyNow>,
    stays: Option<String>,
    refs: Refs,
    /// What was done, in this order.
    log: Vec<String>,
    /// The next change of refs meets another value.
    meets_another: bool,
    store_fails: bool,
}

impl Fake {
    fn commit(&mut self, id: &str, parents: &[&str]) {
        let parents = parents.iter().map(|parent| parent.to_string()).collect();
        self.commits.insert(id.to_string(), parents);
    }

    fn history(&self, commit: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut open = vec![commit.to_string()];
        while let Some(next) = open.pop() {
            if found.insert(next.clone()) {
                open.extend(self.commits.get(&next).cloned().unwrap_or_default());
            }
        }
        found
    }

    fn line(&self) -> &str {
        self.refs.line.as_deref().unwrap_or("none")
    }

    fn open(&self) -> Vec<(&str, &str)> {
        let open = self.refs.open.iter();
        open.map(|(member, commit)| (member.as_str(), commit.as_str()))
            .collect()
    }
}

impl World for Fake {
    fn now(&self) -> Duration {
        self.now
    }

    fn has(&mut self, commit: &str) -> bool {
        self.commits.contains_key(commit) && !self.private.iter().any(|id| id == commit)
    }

    fn contains(&mut self, newer: &str, older: &str) -> Result<bool> {
        if !self.commits.contains_key(newer) || !self.commits.contains_key(older) {
            bail!("{newer} or {older} is not here");
        }
        Ok(self.history(newer).contains(older))
    }

    fn change(&mut self, changes: &[Change]) -> Result<bool> {
        if std::mem::take(&mut self.meets_another) {
            return Ok(false);
        }
        for change in changes {
            match change {
                Change::Line { from, to } => {
                    assert_eq!(&self.refs.line, from, "the old value has to be the one in git");
                    self.refs.line = Some(to.clone());
                    self.log.push(format!("line {to}"));
                }
                Change::Open { member, commit } => {
                    assert!(self.commits.contains_key(commit));
                    self.refs.open.insert((member.clone(), commit.clone()));
                    self.log.push(format!("open {commit}"));
                }
                Change::Close { member, commit } => {
                    assert!(self.refs.open.remove(&(member.clone(), commit.clone())));
                    self.log.push(format!("close {commit}"));
                }
            }
        }
        Ok(true)
    }

    fn join(&mut self, line: &str, offered: &str) -> Result<Joined> {
        self.log.push(format!("join {line} {offered}"));
        if self.broken.iter().any(|id| id == offered) {
            bail!("git ended with 128");
        }
        if let Some(why) = self.refused.get(offered) {
            return Ok(Joined::Refused { why: why.clone() });
        }
        if self.history(offered).contains(line) {
            return Ok(Joined::Commit(offered.to_string()));
        }
        let (all, theirs) = (self.history(line), self.history(offered));
        let fights = |(a, b): &(String, String)| {
            (all.contains(a) && theirs.contains(b)) || (all.contains(b) && theirs.contains(a))
        };
        if self.fight.iter().any(fights) {
            let files = vec!["src/login.rs".to_string()];
            return Ok(Joined::Conflict { files });
        }
        let merge = format!("({line}+{offered})");
        self.commit(&merge.clone(), &[line, offered]);
        Ok(Joined::Commit(merge))
    }

    fn date(&mut self, commit: &str) -> i64 {
        // `w9` was made after `w1`.
        commit.trim_start_matches(char::is_alphabetic).parse().unwrap_or(0)
    }

    fn base(&mut self) -> Result<String> {
        Ok("main".to_string())
    }

    fn copies(&mut self) -> Vec<CopyNow> {
        self.copies.clone()
    }

    fn settle_over(&mut self, whose: Whose) -> Result<()> {
        self.log.push(format!("settle over {whose:?}"));
        for copy in self.copies.iter_mut().filter(|copy| copy.whose == whose) {
            copy.settle = None;
        }
        Ok(())
    }

    fn forward(&mut self, whose: Whose, to: &str) -> Result<Forward> {
        self.log.push(format!("move {whose:?} {to}"));
        if let Some(why) = self.stays.clone() {
            return Ok(Forward::Stays { why });
        }
        for copy in self.copies.iter_mut().filter(|copy| copy.whose == whose) {
            copy.head = to.to_string();
        }
        Ok(Forward::Moved)
    }

    fn fetch(&mut self, from: &str, commit: &str, member: &str) -> Fetched {
        self.log.push(format!("fetch {commit} of {}", &from[..1]));
        if let Some(why) = self.refused.get(commit) {
            return Fetched::Refused(why.clone());
        }
        if self.coming.iter().any(|coming| coming == commit) {
            return Fetched::Coming;
        }
        match self.away.get(commit).cloned() {
            None => Fetched::No,
            Some(parents) => {
                self.commits.insert(commit.to_string(), parents);
                self.refs.open.insert((member.to_string(), commit.to_string()));
                Fetched::Got(commit.to_string())
            }
        }
    }

    fn take_over(&mut self, keeper: &Keeper) -> Result<()> {
        if self.store_fails {
            bail!("the disk is full");
        }
        let who = keeper.keeper.clone().unwrap_or_default();
        self.log.push(format!("keeper {} {}", keeper.ver, &who[..1]));
        Ok(())
    }
}

fn at(second: u64) -> Duration {
    Duration::from_secs(second)
}

/// A member of a participant that is connected and told this.
fn told(line: Option<&str>, open: &[(&str, &str)]) -> Other {
    let open = open
        .iter()
        .map(|(member, commit)| (member.to_string(), commit.to_string()));
    Other {
        takes: true,
        connected: true,
        row: Some(Row {
            can: true,
            line: line.map(str::to_string),
            open: open.collect(),
            stuck: Vec::new(),
        }),
        never: false,
    }
}

fn away() -> Other {
    Other {
        takes: true,
        ..Other::default()
    }
}

struct Scene {
    view: View,
    world: Fake,
    memory: Memory,
}

impl Scene {
    /// This computer is `b`, the branch began at `main`, and `keeper` puts it together.
    fn new(keeper: Option<&str>) -> Scene {
        let mut world = Fake::default();
        world.commit("main", &[]);
        world.refs.line = Some("main".to_string());
        let keeper = Keeper {
            ver: 1,
            by: ME.to_string(),
            keeper: keeper.map(str::to_string),
            start: Some("main".to_string()),
        };
        let view = View {
            me: ME.to_string(),
            takes: true,
            merges: true,
            others: BTreeMap::new(),
            keeper,
        };
        Scene {
            view,
            world,
            memory: Memory::default(),
        }
    }

    fn with(mut self, id: &str, other: Other) -> Scene {
        self.view.others.insert(id.to_string(), other);
        self
    }

    fn pass_at(&mut self, second: u64) -> Passed {
        self.world.now = at(second);
        let refs = self.world.refs.clone();
        let passed = pass(&self.view, refs, &mut self.memory, &mut self.world, Waits::default());
        assert_eq!(
            passed.refs, self.world.refs,
            "the pass knows the refs as they are in git"
        );
        self.view.keeper = passed.keeper.clone();
        passed
    }

    fn log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.world.log)
    }
}

#[test]
fn a_branch_begins_where_the_register_says_on_every_computer_that_has_the_commit() {
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, away());
    scene.world.refs.line = None;
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "main");
    // One that is not here is waited for. One that is only this person's is not used either.
    for private in [false, true] {
        let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, away());
        scene.world.refs.line = None;
        scene.view.keeper.start = Some("diary".to_string());
        if private {
            scene.world.commit("diary", &["main"]);
            scene.world.private.push("diary".to_string());
        }
        scene.pass_at(0);
        assert_eq!(scene.world.line(), "none");
    }
}

#[test]
fn what_a_copy_has_and_the_line_does_not_is_offered_once() {
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("main"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.copies = vec![CopyNow {
        whose: Whose::Agent,
        head: "w1".to_string(),
        settle: None,
        free: false,
        sends: true,
    }];
    let passed = scene.pass_at(0);
    assert_eq!(scene.world.open(), [(ME, "w1")]);
    assert_eq!(passed.row.open, [(ME.to_string(), "w1".to_string())]);
    scene.log();
    scene.pass_at(5);
    assert_eq!(scene.log(), Vec::<String>::new());
    // A newer commit of the copy takes its place: the older one is in it.
    scene.world.commit("w2", &["w1"]);
    scene.world.copies[0].head = "w2".to_string();
    scene.pass_at(10);
    assert_eq!(scene.world.open(), [(ME, "w2")]);
}

#[test]
fn a_commit_with_marks_is_never_offered_and_a_note_about_nothing_is_forgotten() {
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("main"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.commit("marked", &["main", "w1"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    let copy = |head: &str| CopyNow {
        whose: Whose::Own,
        head: head.to_string(),
        settle: Some("marked".to_string()),
        free: true,
        sends: true,
    };
    scene.world.copies = vec![copy("marked")];
    scene.pass_at(0);
    assert_eq!(
        scene.world.open(),
        [(ME, "w1")],
        "it stands on the marks: nothing is offered"
    );
    // The program was ended before the folder moved.
    scene.world.copies = vec![copy("w1")];
    scene.pass_at(5);
    assert_eq!(scene.log(), ["settle over Own"]);
    // Or after it was settled: the new commit is offered, and takes the old one with it.
    scene.world.commit("settled", &["main", "w1"]);
    scene.world.copies = vec![copy("settled")];
    scene.pass_at(10);
    assert_eq!(scene.world.open(), [(ME, "settled")]);
}

#[test]
fn a_copy_that_somebody_is_in_the_middle_of_a_step_with_is_left_alone() {
    // The record says that it settles, and the branch is not there yet. Or the other way round.
    for (settle, head) in [(Some("marked".to_string()), "main"), (None, "marked")] {
        let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("main"), &[]));
        scene.world.commit("w1", &["main"]);
        scene.world.commit("marked", &["main", "w1"]);
        scene.world.copies = vec![CopyNow {
            whose: Whose::Own,
            head: head.to_string(),
            settle,
            free: false,
            sends: false,
        }];
        scene.pass_at(0);
        assert_eq!(scene.log(), Vec::<String>::new());
        assert!(scene.world.open().is_empty());
    }
}

#[test]
fn the_keeper_takes_in_what_the_members_offer() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "w1")]));
    scene.world.away.insert("w1".to_string(), vec!["main".to_string()]);
    let passed = scene.pass_at(0);
    // It is on top of the line: no commit is made for it.
    assert_eq!(scene.world.line(), "w1");
    assert_eq!(scene.world.open(), []);
    assert_eq!(passed.row.stuck, []);
    assert_eq!(scene.log(), ["fetch w1 of c", "join main w1", "line w1", "close w1"]);
    // Two that began at the same commit are put together, the older one first.
    scene.world.commit("w3", &["w1"]);
    scene.world.commit("w2", &["w1"]);
    for (member, commit) in [(ME, "w3"), (AFTER_ME, "w2")] {
        scene.world.refs.open.insert((member.to_string(), commit.to_string()));
    }
    scene.pass_at(5);
    assert_eq!(scene.world.line(), "(w2+w3)");
    // It ends: the same offers are in the line now.
    scene.log();
    scene.pass_at(10);
    assert_eq!(scene.log(), Vec::<String>::new());
}

#[test]
fn an_offer_that_another_one_has_is_not_taken_twice() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, away());
    scene.world.commit("w1", &["main"]);
    scene.world.commit("w2", &["w1"]);
    for (member, commit) in [(AFTER_ME, "w1"), (ME, "w2")] {
        scene.world.refs.open.insert((member.to_string(), commit.to_string()));
    }
    scene.pass_at(0);
    assert_eq!(scene.log(), ["join main w2", "line w2", "close w2", "close w1"]);
}

#[test]
fn a_conflict_is_named_to_one_member_who_can_settle_it_and_stays_with_that_one() {
    let mut scene = Scene::new(Some(ME))
        .with(BEFORE_ME, told(Some("main"), &[(BEFORE_ME, "w2"), (AFTER_ME, "w2")]))
        .with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "w2")]));
    scene.world.commit("w1", &["main"]);
    let parents = vec!["main".to_string()];
    scene.world.away.insert("w2".to_string(), parents);
    scene.world.refs.line = Some("w1".to_string());
    scene.world.fight.push(("w1".to_string(), "w2".to_string()));
    let named = |passed: &Passed| {
        let stuck = &passed.row.stuck;
        assert_eq!(stuck.len(), 1);
        assert_eq!(stuck[0].files, ["src/login.rs"]);
        stuck[0].member.clone()
    };
    assert_eq!(
        named(&scene.pass_at(0)),
        BEFORE_ME,
        "the smallest of those who offer it"
    );
    assert_eq!(scene.world.line(), "w1");
    scene.log();
    // It is not put together again for the same line.
    assert_eq!(named(&scene.pass_at(5)), BEFORE_ME);
    assert_eq!(scene.log(), Vec::<String>::new());
    // One whose git cannot do it, or that is a viewer now, is not waited for.
    let row = scene.view.others.get_mut(BEFORE_ME).unwrap().row.as_mut();
    row.unwrap().can = false;
    assert_eq!(named(&scene.pass_at(10)), AFTER_ME);
    // Back again: it stays with the one that was named last.
    let row = scene.view.others.get_mut(BEFORE_ME).unwrap().row.as_mut();
    row.unwrap().can = true;
    assert_eq!(named(&scene.pass_at(15)), AFTER_ME);
    // Away is not gone: that member may come back and settle it.
    *scene.view.others.get_mut(AFTER_ME).unwrap() = away();
    assert_eq!(named(&scene.pass_at(20)), AFTER_ME);
    scene.view.others.get_mut(AFTER_ME).unwrap().takes = false;
    scene.view.others.get_mut(BEFORE_ME).unwrap().takes = false;
    assert_eq!(named(&scene.pass_at(25)), ME, "nobody else is left");
}

#[test]
fn a_commit_that_cannot_be_used_is_named_with_the_reason_and_not_fetched_without_end() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "w1")]));
    let why = "It has more than 300,000 files.".to_string();
    scene.world.refused.insert("w1".to_string(), why.clone());
    let passed = scene.pass_at(0);
    assert_eq!(passed.row.stuck.len(), 1);
    assert_eq!(passed.row.stuck[0].why, Some(why));
    assert_eq!(passed.row.stuck[0].member, AFTER_ME);
    assert_eq!(scene.log(), ["fetch w1 of c"]);
    for second in 1..100 {
        assert_eq!(scene.pass_at(second * 5).row.stuck.len(), 1);
    }
    assert_eq!(scene.log(), Vec::<String>::new());
    scene.pass_at(700);
    assert_eq!(scene.log(), ["fetch w1 of c"], "much later it is tried once more");
}

#[test]
fn a_commit_that_does_not_come_is_asked_for_less_and_less_often() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "w1")]));
    let mut asked = Vec::new();
    for second in 0..400 {
        scene.pass_at(second);
        if !scene.log().is_empty() {
            asked.push(second);
        }
    }
    assert_eq!(asked, [0, 5, 15, 35, 75, 135, 195, 255, 315, 375]);
}

#[test]
fn a_commit_that_is_on_its_way_is_looked_for_again_although_nothing_else_changes() {
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("w1"), &[]));
    scene.world.away.insert("w1".to_string(), vec!["main".to_string()]);
    scene.world.coming = vec!["w1".to_string()];
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "main");
    assert!(scene.memory.due(at(0), Waits::default()), "the bundle can be here now");
    scene.world.coming.clear();
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "w1");
    assert!(!scene.memory.due(at(0), Waits::default()));
}

#[test]
fn one_offer_git_cannot_look_at_does_not_stop_the_others() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, away());
    for commit in ["w1", "w2"] {
        scene.world.commit(commit, &["main"]);
        scene.world.refs.open.insert((AFTER_ME.to_string(), commit.to_string()));
    }
    scene.world.broken.push("w1".to_string());
    let passed = scene.pass_at(0);
    assert_eq!(scene.world.line(), "w2");
    assert_eq!(passed.row.stuck[0].commit, "w1");
    assert!(passed.trouble.is_some());
    // It is not remembered as refused: git may answer the next time.
    scene.world.broken.clear();
    let passed = scene.pass_at(5);
    assert_eq!(scene.world.line(), "(w2+w1)");
    assert_eq!(passed.row.stuck, []);
}

#[test]
fn the_others_have_the_line_of_the_keeper() {
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("w1"), &[]));
    scene.world.away.insert("w1".to_string(), vec!["main".to_string()]);
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "w1");
    assert_eq!(scene.world.open(), [], "the ref the fetch made is not needed any more");
}

#[test]
fn a_line_that_goes_back_is_offered_in_the_same_step() {
    // This computer was the keeper and has a commit the new keeper does not know.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("w1"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.commit("w2", &["main"]);
    scene.world.refs.line = Some("w2".to_string());
    scene.pass_at(0);
    assert_eq!(scene.log(), ["line w1", "open w2"]);
    assert_eq!(scene.world.open(), [(ME, "w2")]);
    // What another open commit has already needs no second ref.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("w1"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.commit("w2", &["main"]);
    scene.world.commit("w3", &["w2"]);
    scene.world.refs.line = Some("w2".to_string());
    scene.world.refs.open.insert((AFTER_ME.to_string(), "w3".to_string()));
    scene.pass_at(0);
    assert_eq!(scene.log(), ["line w1"]);
}

#[test]
fn without_the_keeper_a_newer_line_is_taken_and_an_older_or_other_one_is_not() {
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, told(Some("w1"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.commit("w2", &["main"]);
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "w1");
    for other in ["main", "w2"] {
        *scene.view.others.get_mut(AFTER_ME).unwrap() = told(Some(other), &[]);
        scene.pass_at(1);
        assert_eq!(scene.world.line(), "w1");
    }
}

#[test]
fn a_commit_that_is_only_this_persons_never_gets_into_the_branch_by_its_name() {
    // The keeper tells a line this computer has, but only on a branch of its own.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("diary"), &[]));
    scene.world.commit("diary", &["main"]);
    scene.world.private.push("diary".to_string());
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "main");
    assert_eq!(scene.log(), ["fetch diary of a"], "whoever names it has to give it");
    // A member offers it to this computer, which is the keeper.
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "diary")]));
    scene.world.commit("diary", &["main"]);
    scene.world.private.push("diary".to_string());
    scene.pass_at(0);
    assert_eq!(scene.world.line(), "main");
    assert_eq!(scene.world.open(), []);
}

#[test]
fn nobody_takes_over_while_the_keeper_is_there_or_before_the_time() {
    let offer = [(AFTER_ME, "w1")];
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, told(Some("main"), &[]))
        .with(AFTER_ME, told(Some("main"), &offer));
    scene.pass_at(0);
    scene.pass_at(500);
    assert_eq!(scene.view.keeper.ver, 1);
    // It goes away. 60 seconds later the smallest of those that are able takes over.
    *scene.view.others.get_mut(BEFORE_ME).unwrap() = away();
    scene.pass_at(501);
    scene.pass_at(560);
    assert_eq!(scene.view.keeper.ver, 1);
    scene.log();
    scene.pass_at(561);
    assert_eq!(scene.view.keeper.keeper.as_deref(), Some(ME));
    assert_eq!(scene.view.keeper.start.as_deref(), Some("main"));
    assert_eq!(scene.log()[0], "keeper 2 b");
    // A short time with the keeper there begins the 60 seconds anew.
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, told(Some("main"), &offer));
    scene.pass_at(0);
    *scene.view.others.get_mut(BEFORE_ME).unwrap() = told(Some("main"), &[]);
    scene.pass_at(50);
    *scene.view.others.get_mut(BEFORE_ME).unwrap() = away();
    scene.pass_at(55);
    scene.pass_at(110);
    assert_eq!(scene.view.keeper.ver, 1);
}

#[test]
fn a_keeper_that_is_connected_and_does_not_keep_counts_as_away() {
    let offer = [(AFTER_ME, "w1")];
    // Its program is older now, it has not connected the repository, its git cannot merge, or
    // the branch is not on its computer.
    let no_row = Other {
        row: None,
        never: true,
        ..told(None, &[])
    };
    let mut cannot = told(Some("main"), &[]);
    cannot.row.as_mut().unwrap().can = false;
    for keeper in [no_row, cannot, told(None, &[])] {
        let mut scene = Scene::new(Some(BEFORE_ME))
            .with(BEFORE_ME, keeper)
            .with(AFTER_ME, told(Some("main"), &offer));
        scene.pass_at(0);
        scene.pass_at(60);
        assert_eq!(scene.view.keeper.keeper.as_deref(), Some(ME));
    }
}

#[test]
fn nobody_takes_over_alone_or_while_nothing_waits() {
    // Alone, with work of its own: the keeper can come back, and the team may go on without it.
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, away());
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    scene.pass_at(0);
    scene.pass_at(600);
    assert_eq!(scene.view.keeper.ver, 1);
    // With somebody there, and with nothing that waits.
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, told(Some("main"), &[]));
    scene.pass_at(0);
    scene.pass_at(600);
    assert_eq!(scene.view.keeper.ver, 1);
    // Two lines that went apart wait too, although nobody offers anything.
    scene.view.others.insert(AFTER_ME.to_string(), told(Some("w1"), &[]));
    scene.pass_at(601);
    assert_eq!(scene.view.keeper.ver, 2);
    // A keeper that does not take part any more does not come back: alone is enough then.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, Other::default());
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    scene.pass_at(0);
    scene.pass_at(60);
    assert_eq!(scene.world.line(), "w1");
}

#[test]
fn the_time_a_computer_was_alone_does_not_count() {
    // It comes back after an hour and meets the others one after the other, the keeper last.
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, away());
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    scene.pass_at(0);
    scene.pass_at(3600);
    scene.view.others.insert(AFTER_ME.to_string(), told(Some("main"), &[]));
    scene.pass_at(3601);
    scene.pass_at(3660);
    assert_eq!(scene.view.keeper.ver, 1);
    scene.view.others.insert(BEFORE_ME.to_string(), told(Some("main"), &[]));
    scene.pass_at(3661);
    assert_eq!(scene.view.keeper.ver, 1);
    // And when the keeper does not come, the others go on after the usual time.
    scene.view.others.insert(BEFORE_ME.to_string(), away());
    scene.pass_at(3700);
    scene.pass_at(3760);
    assert_eq!(scene.view.keeper.ver, 2);
}

#[test]
fn nobody_takes_over_with_an_older_line_while_the_newer_one_is_on_its_way() {
    let mut scene = Scene::new(Some(BEFORE_ME))
        .with(BEFORE_ME, away())
        .with(AFTER_ME, told(Some("w1"), &[]));
    scene.world.commit("w2", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w2".to_string()));
    scene.world.away.insert("w1".to_string(), vec!["main".to_string()]);
    scene.world.coming = vec!["w1".to_string()];
    scene.pass_at(0);
    scene.pass_at(60);
    scene.pass_at(120);
    assert_eq!((scene.view.keeper.ver, scene.world.line()), (1, "main"));
    scene.world.coming.clear();
    scene.pass_at(121);
    assert_eq!((scene.view.keeper.ver, scene.world.line()), (1, "w1"));
    scene.pass_at(122);
    assert_eq!((scene.view.keeper.ver, scene.world.line()), (2, "(w1+w2)"));
}

#[test]
fn a_keeper_whose_program_does_not_know_branches_any_more_is_not_waited_for() {
    // A workspace of two people, and the other one went back to an earlier Argus.
    let keeper = Other {
        row: None,
        never: true,
        ..told(None, &[])
    };
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, keeper);
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    scene.pass_at(0);
    scene.pass_at(59);
    assert_eq!(scene.view.keeper.ver, 1);
    scene.pass_at(60);
    assert_eq!(scene.view.keeper.keeper.as_deref(), Some(ME));
    assert_eq!(scene.world.line(), "w1");
}

#[test]
fn the_smallest_of_those_that_are_able_takes_over() {
    let offer = [(AFTER_ME, "w1")];
    let keeper = "dddddddddddddddd";
    let mut scene = Scene::new(Some(keeper))
        .with(keeper, away())
        .with(BEFORE_ME, told(Some("main"), &offer));
    scene.pass_at(0);
    scene.pass_at(100);
    assert_eq!(scene.view.keeper.ver, 1, "a comes before b");
    // `a` has the repository and no line yet: it is not able, so it is this computer's turn.
    scene.view.others.insert(BEFORE_ME.to_string(), told(None, &offer));
    scene.pass_at(101);
    assert_eq!(scene.view.keeper.ver, 2);
}

#[test]
fn a_branch_that_nobody_has_begun_is_begun_by_the_smallest_that_can() {
    // Whoever made it does not have the repository.
    let mut scene = Scene::new(None).with(AFTER_ME, told(None, &[]));
    scene.view.keeper.start = None;
    scene.world.refs.line = None;
    scene.pass_at(0);
    scene.pass_at(4);
    assert_eq!(scene.view.keeper.ver, 1);
    scene.pass_at(5);
    assert_eq!(scene.view.keeper.keeper.as_deref(), Some(ME));
    assert_eq!(scene.world.line(), "main");
    // The keeper left for good before anybody had its line: begun anew, 60 seconds later.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, Other::default());
    scene.view.keeper.start = Some("gone".to_string());
    scene.world.refs.line = None;
    scene.pass_at(0);
    scene.pass_at(59);
    assert_eq!(scene.world.line(), "none");
    scene.pass_at(60);
    assert_eq!(scene.world.line(), "main");
    assert_eq!(scene.view.keeper.start.as_deref(), Some("main"));
}

#[test]
fn a_register_that_could_not_be_stored_is_not_acted_on() {
    let mut scene = Scene::new(None);
    scene.world.refs.line = None;
    scene.view.keeper.start = None;
    scene.world.store_fails = true;
    scene.pass_at(0);
    let passed = scene.pass_at(5);
    assert_eq!(passed.keeper.ver, 1);
    assert_eq!(scene.world.line(), "none");
    scene.world.store_fails = false;
    scene.pass_at(6);
    assert_eq!(scene.world.line(), "main");
}

#[test]
fn a_viewer_and_an_old_git_do_not_put_anything_together() {
    for (takes, merges) in [(false, true), (true, false)] {
        let mut scene = Scene::new(Some(ME)).with(AFTER_ME, told(Some("main"), &[(AFTER_ME, "w1")]));
        (scene.view.takes, scene.view.merges) = (takes, merges);
        scene.world.commit("w1", &["main"]);
        let passed = scene.pass_at(0);
        assert_eq!(scene.world.line(), "main");
        assert!(!passed.row.can);
    }
}

#[test]
fn a_copy_follows_the_line_when_nothing_is_lost_and_a_refused_move_waits() {
    let mut scene = Scene::new(Some(ME));
    scene.world.commit("w1", &["main"]);
    scene.world.refs.line = Some("w1".to_string());
    let copy = |head: &str| CopyNow {
        whose: Whose::Own,
        head: head.to_string(),
        settle: None,
        free: true,
        sends: true,
    };
    scene.world.copies = vec![copy("main")];
    let why = "src/login.rs has changes that are not sent.".to_string();
    scene.world.stays = Some(why.clone());
    for second in 0..60 {
        scene.pass_at(second);
    }
    assert_eq!(scene.log(), ["move Own w1"], "a refused move is not tried every time");
    assert_eq!(scene.memory.stays(Whose::Own, "main", "w1"), Some(why.as_str()));
    scene.world.stays = None;
    scene.pass_at(60);
    assert_eq!(scene.log(), ["move Own w1"]);
    assert_eq!(scene.memory.stays(Whose::Own, "main", "w1"), None);
    // One in which somebody works, and one with commits the line does not have, stay.
    scene.world.commit("w2", &["w1"]);
    scene.world.refs.line = Some("w2".to_string());
    scene.world.copies[0].free = false;
    scene.pass_at(61);
    assert_eq!(scene.log(), Vec::<String>::new());
    scene.world.commit("w3", &["main"]);
    scene.world.copies = vec![copy("w3")];
    scene.world.fight.push(("w3".to_string(), "w2".to_string()));
    scene.pass_at(62);
    assert!(!scene.log().iter().any(|step| step.starts_with("move")));
}

#[test]
fn an_offer_goes_only_when_the_own_line_or_another_offer_has_it() {
    // The keeper's line has it, and this computer could not fetch that line yet.
    let mut scene = Scene::new(Some(BEFORE_ME)).with(BEFORE_ME, told(Some("theirs"), &[]));
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((ME.to_string(), "w1".to_string()));
    scene.pass_at(0);
    assert_eq!(scene.world.open(), [(ME, "w1")]);
    // Two members offer the same commit: both refs stay, neither is in the other.
    scene.world.refs.open.insert((AFTER_ME.to_string(), "w1".to_string()));
    scene.pass_at(1);
    assert_eq!(scene.world.open().len(), 2);
}

#[test]
fn a_pass_that_meets_other_refs_ends_and_the_next_one_goes_on() {
    let mut scene = Scene::new(Some(ME)).with(AFTER_ME, away());
    scene.world.commit("w1", &["main"]);
    scene.world.refs.open.insert((AFTER_ME.to_string(), "w1".to_string()));
    scene.world.meets_another = true;
    let passed = scene.pass_at(0);
    assert_eq!(passed.trouble.map(|(step, _)| step), Some("keep"));
    assert_eq!(scene.world.line(), "main");
    scene.pass_at(1);
    assert_eq!(scene.world.line(), "w1");
}

#[test]
fn a_conflict_is_settled_where_nothing_is_lost() {
    let mut world = Fake::default();
    world.commit("main", &[]);
    world.commit("line", &["main"]);
    world.commit("w1", &["main"]);
    world.commit("w2", &["w1"]);
    world.commit("other", &["main"]);
    let copy = |whose, head: &str, free| CopyNow {
        whose,
        head: head.to_string(),
        settle: None,
        free,
        sends: true,
    };
    let mut at = |copies: &[CopyNow], wanted: &[Whose]| {
        let mut contains = |newer: &str, older: &str| world.contains(newer, older);
        place(copies, wanted, "w1", "line", &mut contains).unwrap()
    };
    let both = [Whose::Own, Whose::Agent];
    // Where it was made, with what came after it.
    let copies = [copy(Whose::Own, "line", true), copy(Whose::Agent, "w2", true)];
    let there = Some(Place::Copy(Whose::Agent, "w2".to_string()));
    assert_eq!(at(&copies, &both), there);
    // Else in one that has nothing of its own.
    let copies = [copy(Whose::Own, "main", true)];
    let own = Some(Place::Copy(Whose::Own, "w1".to_string()));
    assert_eq!(at(&copies, &both), own);
    // Else in a new one: this one has a commit that would be left behind.
    let copies = [copy(Whose::Own, "other", true)];
    assert_eq!(at(&copies, &both), Some(Place::New(Whose::Agent)));
    assert_eq!(at(&copies, &[Whose::Own]), None);
    // Nobody is disturbed.
    let copies = [copy(Whose::Own, "main", false), copy(Whose::Agent, "w1", false)];
    assert_eq!(at(&copies, &both), None);
}
