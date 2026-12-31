//! What people and agents do at the made-up computers: they write, commit, settle and leave.

use super::*;

impl Play {
    // ------------------------------------------------------------------------------- people

    pub(super) fn author(&self, i: usize, whose: Whose) -> Author {
        Author {
            name: format!("Member {i}"),
            email: format!("member{i}@example.com"),
            agent: whose.is_agents(),
            always: whose.guest().is_some(),
        }
    }

    pub(in crate::tests_lanes) fn copy(&self, i: usize, whose: Whose) -> Option<Copy> {
        self.machines[i].record.copies.get(&whose)?.copy.clone()
    }

    pub(in crate::tests_lanes) fn make_copy(&mut self, i: usize, whose: Whose) -> Option<Copy> {
        let line = self.refs(i).line?;
        let m = &mut self.machines[i];
        let made = match whose {
            Whose::Own => lane::make_copy(&m.project, &m.data, "fix", lane::Whose::Own, &line),
            Whose::Agent => lane::make_copy(&m.project, &m.data, "fix", lane::Whose::Agent, &line),
            Whose::Guest(guest) => {
                lane::make_guest_copy(&m.project, &m.data, "fix", &format!("m{}", guest.id()), &line, &|_| {
                    Ok(())
                })
            }
        };
        let copy = made.unwrap();
        m.record.copies.entry(whose).or_default().copy = Some(copy.clone());
        self.touched(i);
        self.say(i, format!("makes the {whose:?} copy"));
        Some(copy)
    }

    pub(super) fn all_copies(&self, i: usize) -> Vec<Whose> {
        let mut all = vec![Whose::Own, Whose::Agent];
        let more = self.machines[i].record.copies.keys();
        all.extend(more.filter(|whose| whose.guest().is_some()));
        all
    }

    pub(super) fn text(&self, copy: &Copy, name: &str) -> Option<String> {
        std::fs::read_to_string(copy.path.join(name)).ok()
    }

    pub(in crate::tests_lanes) fn write(&mut self, i: usize, whose: Whose, name: &str, text: Option<String>) {
        let copy = self.copy(i, whose).unwrap();
        let path = copy.path.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        match &text {
            Some(text) => std::fs::write(&path, text).unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        self.machines[i]
            .loose
            .entry(whose)
            .or_default()
            .insert(name.to_string(), text);
    }

    pub(super) fn settles(&self, i: usize, whose: Whose) -> bool {
        self.machines[i]
            .record
            .copies
            .get(&whose)
            .is_some_and(|rec| rec.settle.is_some())
    }

    /// The copy's own branch is checked out in it.
    pub(super) fn on_branch(&self, copy: &Copy) -> bool {
        let (ok, on) = try_git(&copy.path, &["symbolic-ref", "--short", "--quiet", "HEAD"]);
        ok && on == copy.branch
    }

    pub(super) fn edit(&mut self, i: usize, whose: Whose, person: bool) {
        let Some(copy) = self.copy(i, whose).filter(|_| !self.settles(i, whose)) else {
            return;
        };
        self.words += 1;
        let word = format!("{i}{}{}", if person { "p" } else { "a" }, self.words);
        let (name, text) = match self.dice.below(100) {
            0..=54 => {
                let name = format!("s{}", self.dice.below(3));
                let Some(text) = self.text(&copy, &name) else {
                    return;
                };
                let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
                let at = self.dice.below(lines.len());
                match lines.get_mut(at) {
                    Some(line) => *line = word,
                    None => lines.push(word),
                }
                (name, Some(lines.join("\n") + "\n"))
            }
            55..=74 => (format!("new{}", self.dice.below(6)), Some(format!("{word}\n"))),
            75..=94 if person => {
                let name = self.dice.pick(&["a.log", "out/x"]);
                (name.to_string(), Some(format!("{word}\n")))
            }
            _ => {
                let name = format!("new{}", self.dice.below(6));
                if self.text(&copy, &name).is_none() {
                    return;
                }
                (name, None)
            }
        };
        let known = self.machines[i]
            .loose
            .get(&whose)
            .is_some_and(|loose| loose.contains_key(&name));
        // An agent does not write over what somebody else changed there and did not send.
        if !person && known {
            return;
        }
        self.write(i, whose, &name, text);
    }

    /// Commit what lies in the copy, as "Send" and the end of a turn do.
    pub(in crate::tests_lanes) fn commit(&mut self, i: usize, whose: Whose) -> Option<String> {
        let copy = self.copy(i, whose)?;
        if self.settles(i, whose) || !self.on_branch(&copy) {
            return None;
        }
        let m = &self.machines[i];
        let done = commit_all(&m.project, &copy, &m.data, "work", &self.author(i, whose)).unwrap();
        assert!(done.left_out.is_empty(), "{:?}", done.left_out);
        let m = &mut self.machines[i];
        m.loose.entry(whose).or_default().retain(|name, _| is_ignored(name));
        self.touched(i);
        let commit = done.commit?;
        self.truth.made.push((commit.clone(), i, Kind::Work));
        self.counts.commits += 1;
        self.say(i, format!("commits {} in the {whose:?} copy", &commit[..6]));
        Some(commit)
    }

    /// Change one line of a file and send it.
    pub(in crate::tests_lanes) fn work(&mut self, i: usize, name: &str, line: usize, word: &str) -> String {
        let whose = Whose::Agent;
        let copy = self.copy(i, whose).or_else(|| self.make_copy(i, whose)).unwrap();
        let text = self.text(&copy, name).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines[line] = word;
        self.write(i, whose, name, Some(lines.join("\n") + "\n"));
        self.commit(i, whose).unwrap()
    }

    pub(super) fn turn(&mut self, i: usize) {
        let m = &self.machines[i];
        let mut wanted = vec![Whose::Agent];
        if self.two {
            wanted.push(Whose::Own);
        }
        wanted.extend(&self.guests);
        let can = m.here && m.takes_part() && m.record.keeper.ver > 0;
        let missing = wanted.iter().find(|whose| self.copy(i, **whose).is_none()).copied();
        let mut free: Vec<Whose> = wanted
            .iter()
            .filter(|whose| self.copy(i, **whose).is_some() && !m.busy.contains(whose) && !self.settles(i, **whose))
            .copied()
            .collect();
        if let Some(whose) = missing.filter(|_| can) {
            if (free.is_empty() || self.dice.chance(0.3)) && self.make_copy(i, whose).is_some() {
                free = vec![whose];
            }
        }
        if free.is_empty() {
            return;
        }
        let whose = self.dice.pick(&free);
        self.machines[i].busy.insert(whose);
        self.edit(i, whose, false);
        let after = self.dice.pick(&[5, 20, 60, 200, 600]);
        let boot = self.machines[i].boot;
        self.at(after, Event::TurnEnds { at: i, whose, boot });
    }

    /// Git by hand in a copy: a commit is written anew, or something goes to another branch.
    pub(super) fn by_hand(&mut self, i: usize, whose: Whose) {
        let Some(copy) = self.copy(i, whose).filter(|_| !self.settles(i, whose)) else {
            return;
        };
        if !self.on_branch(&copy) {
            try_git(&copy.path, &["switch", "--quiet", &copy.branch]);
            return self.touched(i);
        }
        let head = git(&copy.path, &["rev-parse", "HEAD"]);
        let mine = self
            .truth
            .made
            .iter()
            .any(|(commit, by, kind)| (commit, *by, *kind) == (&head, i, Kind::Work));
        if mine && self.dice.chance(0.4) {
            self.words += 1;
            let message = format!("written anew {}", self.words);
            git(
                &copy.path,
                &["commit", "--quiet", "--amend", "--allow-empty", "-m", &message],
            );
            let new = git(&copy.path, &["rev-parse", "HEAD"]);
            // Nobody ever saw the old one: whoever wrote it anew threw it away.
            let tops: Vec<(PathBuf, String)> = (0..self.machines.len())
                .flat_map(|j| {
                    let root = self.machines[j].root().to_path_buf();
                    let refs = self.refs(j);
                    let all = refs.line.into_iter().chain(refs.open.into_iter().map(|(_, id)| id));
                    all.map(move |id| (root.clone(), id))
                })
                .collect();
            if !tops.iter().any(|(root, top)| self.truth.of(root, top).contains(&head)) {
                self.truth.made.retain(|(commit, _, _)| *commit != head);
            }
            self.say(i, format!("writes {} anew as {}", &head[..6], &new[..6]));
            self.truth.made.push((new, i, Kind::Work));
        } else if self.machines[i].loose.get(&whose).is_none_or(BTreeMap::is_empty) && self.dice.chance(0.4) {
            self.words += 1;
            let name = format!("private{}", self.words);
            git(&copy.path, &["switch", "--quiet", "-c", &name]);
            std::fs::write(copy.path.join("diary"), &name).unwrap();
            git(&copy.path, &["add", "diary"]);
            git(&copy.path, &["commit", "--quiet", "-m", &name]);
            let commit = git(&copy.path, &["rev-parse", "HEAD"]);
            self.say(i, format!("private commit {}", &commit[..6]));
            self.truth.made.push((commit, i, Kind::Private));
        } else {
            self.commit(i, whose);
        }
        self.touched(i);
    }

    /// One random thing that happens in the world.
    pub(super) fn hands(&mut self) {
        let n = self.machines.len();
        let i = self.dice.below(n);
        let copies: Vec<Whose> = self.machines[i].record.copies.keys().copied().collect();
        let copy = (!copies.is_empty())
            .then(|| self.dice.pick(&copies))
            .filter(|whose| self.copy(i, *whose).is_some());
        let free = copy.filter(|whose| !self.machines[i].busy.contains(whose));
        let online = self.machines[i].online;
        match self.dice.below(100) {
            0..=29 if online => self.turn(i),
            30..=44 => {
                if let Some(whose) = copy {
                    self.edit(i, whose, true);
                }
            }
            45..=54 => {
                if let Some(whose) = free.filter(|_| online) {
                    self.commit(i, whose);
                }
            }
            55..=61 => {
                if let Some(whose) = free {
                    self.by_hand(i, whose);
                }
            }
            62..=69 if online => {
                self.say(i, "goes away".to_string());
                let after = self.dice.pick(&[3, 30, 90, 200, 500]);
                self.kill(i, Some(after));
            }
            70..=76 => {
                let pairs: Vec<(usize, usize)> = if self.dice.chance(0.6) {
                    let j = (i + 1 + self.dice.below(n - 1)) % n;
                    vec![(i.min(j), i.max(j))]
                } else {
                    let side: Vec<bool> = (0..n).map(|_| self.dice.chance(0.5)).collect();
                    let all = (0..n).flat_map(|a| (a + 1..n).map(move |b| (a, b)));
                    all.filter(|(a, b)| side[*a] != side[*b]).collect()
                };
                self.say(i, format!("no link: {pairs:?}"));
                self.cut(&pairs);
                let after = self.dice.pick(&[10, 60, 200, 400]);
                self.at(after, Event::Healed(pairs));
            }
            77..=81 if self.machines[i].takes_part() && self.machines[i].record.name.0 > 0 => {
                let m = &mut self.machines[i];
                m.record.name = (m.record.name.0 + 1, m.me.clone(), !m.record.name.2);
                let registers = self.registers(i);
                self.broadcast(i, registers);
            }
            82..=84 => {
                let part = self.machines.iter().filter(|m| m.role == Role::Participant).count();
                if self.machines[i].role == Role::Participant && part > 2 {
                    self.machines[i].role = Role::Viewer;
                    self.say(i, "is a viewer now".to_string());
                    self.everybody_looks();
                    if self.dice.chance(0.7) {
                        let after = 20 + self.dice.below(280) as u64;
                        self.at(after, Event::Again(i));
                    }
                }
            }
            85 => {
                let there = self.machines.iter().filter(|m| m.role != Role::Left && !m.old).count();
                if self.machines[i].role != Role::Left && there > 2 {
                    self.leave(i);
                }
            }
            86..=99 => {
                for j in 0..n {
                    let stop = self.dice.chance(0.15);
                    self.settle_some(j, stop);
                }
            }
            _ => {}
        }
    }

    pub(in crate::tests_lanes) fn leave(&mut self, i: usize) {
        self.machines[i].role = Role::Left;
        self.say(i, "leaves the workspace".to_string());
        self.everybody_looks();
        self.links(i);
    }

    // ------------------------------------------------------------------------------- conflicts

    /// The conflicts that the keeper gives to this computer, as far as it knows.
    pub(super) fn named(&self, i: usize) -> Vec<String> {
        let m = &self.machines[i];
        let Some(keeper) = m.record.keeper.keeper.as_deref() else {
            return Vec::new();
        };
        let j = self.machines.iter().position(|other| other.me == keeper);
        let row = match j {
            Some(j) if j == i => m.row.as_ref(),
            Some(j) if m.sees.contains(&j) => m.told.get(&j).and_then(|told| told.row.as_ref()),
            _ => None,
        };
        let stuck = row.map(|row| row.stuck.as_slice()).unwrap_or_default().iter();
        let mine = stuck.filter(|stuck| stuck.member == m.id() && stuck.why.is_none());
        mine.map(|stuck| stuck.commit.clone()).collect()
    }

    /// Whoever sits at the computer begins to settle, or goes on with it. True: something was
    /// done.
    pub(in crate::tests_lanes) fn settle_some(&mut self, i: usize, stop: bool) -> bool {
        let m = &self.machines[i];
        if !m.online || !m.here || !m.takes_part() {
            return false;
        }
        let crashes = self.crashes;
        let die = self.dice.chance(crashes);
        for whose in self.all_copies(i) {
            let m = &self.machines[i];
            let rec = m.record.copies.get(&whose).cloned().unwrap_or_default();
            let (Some(copy), Some(settling)) = (rec.copy, rec.settle) else {
                continue;
            };
            if m.busy.contains(&whose) {
                continue;
            }
            // Its note is about nothing when the folder never moved. The next pass sees that.
            if !self.on_branch(&copy) || git(&copy.path, &["rev-parse", "HEAD"]) != settling.merged {
                continue;
            }
            if stop {
                lane::settle_stop(&self.machines[i].project, &copy, &settling).unwrap();
                self.say(i, "gives the conflict up for now".to_string());
            } else {
                for file in &settling.files {
                    self.take_marks_away(&copy.path.join(file));
                }
                let by = self.author(i, whose);
                let project = &self.machines[i].project;
                let done = lane::settle_done(project, &copy, &settling, &settling.choose, "Settle", &by).unwrap();
                let commit = done.expect("no marks are left");
                self.counts.settled += 1;
                self.say(i, format!("settled {} as {}", &settling.offered[..6], &commit[..6]));
                self.truth.made.push((commit, i, Kind::Settle));
            }
            self.touched(i);
            if die {
                self.counts.kills += 1;
                self.kill(i, Some(3));
                return true;
            }
            self.machines[i].record.copies.entry(whose).or_default().settle = None;
            return true;
        }
        for stuck in self.named(i) {
            let Some(line) = self.refs(i).line else {
                continue;
            };
            let root = self.machines[i].root().to_path_buf();
            if !lane::has(&root, &stuck) {
                continue;
            }
            let mut copies = Vec::new();
            let mut wanted = vec![Whose::Own, Whose::Agent];
            for whose in self.all_copies(i) {
                if let Some(copy) = self.copy(i, whose) {
                    if self.on_branch(&copy) {
                        let head = git(&copy.path, &["rev-parse", "HEAD"]);
                        // The agent of a guest settles what came from its own copy.
                        if whose.guest().is_some() {
                            match lane::contains(&root, &head, &stuck).unwrap() {
                                true => wanted.insert(0, whose),
                                false => continue,
                            }
                        }
                        copies.push(CopyNow {
                            whose,
                            head,
                            settle: None,
                            free: !self.machines[i].busy.contains(&whose),
                            sends: true,
                        });
                    }
                }
            }
            let mut contains = |newer: &str, older: &str| lane::contains(&root, newer, older);
            let found = rule::place(&copies, &wanted, &stuck, &line, &mut contains).unwrap();
            let (whose, offered) = match found {
                Some(Place::Copy(whose, offered)) => (whose, offered),
                Some(Place::New(whose)) => {
                    // One is there already, and something else is checked out in it.
                    if self.copy(i, whose).is_some() || self.make_copy(i, whose).is_none() {
                        continue;
                    }
                    (whose, stuck.clone())
                }
                None => continue,
            };
            let copy = self.copy(i, whose).unwrap();
            let project = self.machines[i].project.clone();
            let record = &mut self.machines[i].record;
            let marked = &mut self.truth.marked;
            let begun = catch_unwind(AssertUnwindSafe(|| {
                let mut keep = |settling: &Settling| {
                    record.copies.entry(whose).or_default().settle = Some(settling.clone());
                    marked.insert(settling.merged.clone());
                    if die {
                        resume_unwind(Box::new(Killed));
                    }
                    Ok(())
                };
                lane::settle_start(&project, &copy, &line, &offered, &mut keep).unwrap()
            }));
            self.files_are_as_they_were(i);
            self.touched(i);
            match begun {
                Ok(Ok(settling)) => {
                    self.say(i, format!("begins to settle {} in {:?}", &offered[..6], settling.files));
                    return true;
                }
                Ok(Err(why)) => {
                    self.say(i, format!("cannot begin to settle: {why}"));
                    self.machines[i].record.copies.entry(whose).or_default().settle = None;
                }
                Err(killed) if killed.is::<Killed>() => {
                    self.counts.kills += 1;
                    self.say(i, "is killed as it begins to settle".to_string());
                    self.kill(i, Some(3));
                    return true;
                }
                Err(other) => resume_unwind(other),
            }
        }
        false
    }

    /// Both sides stay, and git's marks go.
    pub(super) fn take_marks_away(&self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let mut out = String::new();
        let mut base = false;
        for line in text.lines() {
            match line {
                _ if line.starts_with("<<<<<<<") => {}
                _ if line.starts_with("|||||||") => base = true,
                "=======" => base = false,
                _ if line.starts_with(">>>>>>>") => {}
                _ if base => {}
                _ => {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        std::fs::write(path, out).unwrap();
    }
}
