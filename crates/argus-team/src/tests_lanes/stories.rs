//! Stories of a branch that went wrong on paper once, each with real git.

use super::play::{git, Play, Role};
use crate::rule::Whose;

fn has(play: &Play, i: usize, commit: &str) -> bool {
    let line = play.refs(i).line.unwrap();
    let root = &play.machines[i].project.root;
    git(root, &["rev-list", &line]).lines().any(|one| one == commit)
}

fn keeper(play: &Play, i: usize) -> usize {
    let keeper = play.machines[i].record.keeper.keeper.clone().unwrap();
    play.machines.iter().position(|m| m.me == keeper).unwrap()
}

/// Who has to settle what does not fit, as the keeper tells it.
fn named(play: &Play, i: usize) -> Vec<String> {
    let keeper = keeper(play, i);
    let row = play.machines[keeper].row.clone().unwrap();
    row.stuck.into_iter().map(|stuck| stuck.member).collect()
}

#[test]
fn what_two_people_do_is_in_both_copies_a_moment_later() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 3, 0);
    let first = play.work(0, "s0", 2, "by 0");
    let second = play.work(1, "s1", 3, "by 1");
    play.run(30);
    for i in 0..3 {
        assert!(has(&play, i, &first) && has(&play, i, &second), "{i}");
    }
    let copy = play.copy(1, Whose::Agent).unwrap();
    let text = std::fs::read_to_string(copy.path.join("s0")).unwrap();
    assert!(text.contains("by 0"), "the copy of the other one went on");
}

#[test]
fn a_computer_that_was_alone_does_not_hold_the_others_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 3, 0);
    for k in 0..3 {
        play.work(0, "s1", 2 + k, &format!("a{k}"));
        play.run(15);
        play.work(1, "s2", 2 + k, &format!("b{k}"));
        play.run(15);
    }
    play.cut(&[(0, 2), (1, 2)]);
    play.run(50);
    let alone = play.work(2, "s0", 5, "c alone");
    play.run(100);
    let mut group = vec![play.work(0, "s0", 5, "a while c is away")];
    play.run(20);
    for k in 0..4 {
        let (who, file) = if k % 2 == 0 { (0, "s1") } else { (1, "s2") };
        group.push(play.work(who, file, 7 + k, &format!("group {k}")));
        play.run(20);
    }
    play.heal();
    play.run(60);
    group.push(play.work(0, "s1", 11, "after"));
    group.push(play.work(1, "s2", 11, "after"));
    play.run(60);
    // The one that came back has the conflict, and nobody waited for it.
    for commit in &group {
        assert!(has(&play, 1, commit), "{commit}");
    }
    assert_eq!(named(&play, 0), [play.machines[2].id()]);
    assert!(!has(&play, 1, &alone));
    assert!(play.settle_some(2, false) && play.settle_some(2, false));
    play.run(60);
    for i in 0..3 {
        assert!(has(&play, i, &alone), "{i}");
    }
}

#[test]
fn a_member_that_never_comes_back_takes_nothing_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 3, 0);
    // The third one sees the keeper, and the second one is alone.
    play.cut(&[(0, 1), (1, 2)]);
    play.run(60);
    play.make_copy(2, Whose::Agent);
    let by_first = play.work(0, "s0", 5, "by a");
    play.run(20);
    let by_third = play.work(2, "s1", 3, "by c");
    play.leave(0);
    play.work(1, "s0", 5, "by b");
    play.work(1, "s1", 3, "by b too");
    play.heal();
    play.run(200);
    for _ in 0..12 {
        for i in 1..3 {
            play.settle_some(i, false);
        }
        play.run(30);
    }
    assert!(has(&play, 1, &by_first) && has(&play, 1, &by_third));
    assert!(play.refs(1).open.is_empty() && play.refs(2).open.is_empty());
}

#[test]
fn two_lines_become_one_when_both_that_made_them_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 4, 2);
    play.cut(&[(1, 2), (2, 3), (0, 1), (0, 3)]);
    play.run(60);
    let by_keeper = play.work(2, "s0", 3, "by c");
    play.run(20);
    let by_second = play.work(1, "s1", 3, "by b");
    play.run(100);
    // One of the two that are together took over.
    let gone = keeper(&play, 1);
    assert_ne!(gone, 2);
    play.leave(2);
    play.leave(gone);
    play.heal();
    play.run(400);
    let left: Vec<usize> = (0..4).filter(|i| play.machines[*i].role == Role::Participant).collect();
    let lines: Vec<_> = left.iter().map(|i| play.refs(*i).line).collect();
    assert_eq!(lines[0], lines[1]);
    assert!(has(&play, left[0], &by_keeper));
    // Its commit is known where its copy is, and that is everywhere it was told.
    let knows = |i: &usize| has(&play, *i, &by_second);
    assert!(gone == 1 || left.iter().all(knows));
}

#[test]
fn when_the_keeper_is_away_somebody_else_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 3, 0);
    play.work(0, "s0", 1, "before");
    play.run(30);
    play.kill(0, None);
    play.run(60);
    let commit = play.work(1, "s1", 3, "while it is away");
    play.run(20);
    assert!(!has(&play, 2, &commit), "it waits a minute first");
    play.run(80);
    assert!(has(&play, 1, &commit) && has(&play, 2, &commit));
    assert_ne!(keeper(&play, 1), 0);
    play.starts(0);
    play.run(40);
    assert!(has(&play, 0, &commit), "the first one has it when it is back");
    assert_eq!(keeper(&play, 0), keeper(&play, 1));
}

#[test]
fn whoever_is_alone_does_not_take_the_branch_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 2, 0);
    play.kill(0, None);
    play.run(60);
    let commit = play.work(1, "s1", 3, "alone");
    play.run(600);
    assert_eq!(keeper(&play, 1), 0);
    assert!(!has(&play, 1, &commit), "it is offered, and it waits");
    assert_eq!(play.refs(1).open.len(), 1);
    play.starts(0);
    play.run(60);
    assert!(has(&play, 0, &commit) && has(&play, 1, &commit));
}

#[test]
fn an_earlier_argus_beside_it_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut play = Play::calm(dir.path(), 3, 0);
    play.machines[2].old = true;
    play.kill(2, None);
    play.starts(2);
    play.run(60);
    let first = play.work(0, "s0", 2, "by 0");
    let second = play.work(1, "s1", 3, "by 1");
    play.run(60);
    assert!(has(&play, 0, &second) && has(&play, 1, &first));
    // It has the smallest id and is there when the keeper goes: it still cannot keep.
    play.kill(0, None);
    play.run(60);
    play.work(1, "s1", 5, "later");
    play.run(200);
    assert_ne!(keeper(&play, 1), 2);
}
