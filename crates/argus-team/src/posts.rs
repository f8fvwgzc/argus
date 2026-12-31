//! The channel of a workspace: a post of this computer, a post of a member, the posts that were
//! missed, and the sentences of Argus itself.

use crate::handles::Whom;
use crate::host::Host;
use crate::lanes::is_lane_id;
use crate::proto::Msg;
use crate::records::{post_record, workspace_record, PostRec, PullRef, Refs, Rows, WorkRef};
use crate::repos::{is_repo_id, plain_name};
use crate::team::{complain, Inner, Live, Space, POSTS_A_MINUTE, POSTS_KEPT, VIEWER};
use crate::text::{clean_text, POST_CHARS};
use crate::Fingerprint;
use anyhow::Result;
use argus_projects::bundle::{check_branch, is_commit_id};
use std::time::{Duration, Instant};

/// How long the answer to a question for posts may take before it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(2);
/// How many posts one post can answer, and how many repositories it can point to.
const RE_MAX: usize = 5;
const WORK_MAX: usize = 10;

impl Inner {
    /// Keep `post` as the next one of `space` and trim the channel to what is kept. A post
    /// that was `caught` up (missed here and sent again) takes the place of the oldest post
    /// of its own author when the channel is full: what one member sends late never pushes
    /// out what the others wrote. A new post lets the oldest of all go.
    pub(crate) fn store_post(
        &self,
        host: &dyn Host,
        space: &mut Space,
        mut post: PostRec,
        caught: bool,
    ) -> Result<PostRec> {
        let (now, rows) = (host.now(), Rows(host.store()));
        let mut rec = space.rec.clone();
        rec.last_seq += 1;
        post.seq = rec.last_seq;
        let head = rec.heads.entry(post.author.clone()).or_insert(0);
        *head = (*head).max(post.n);
        rows.put(&[post_record(&rec.id, &post, now)?, workspace_record(&rec, now)?])?;
        space.rec = rec;
        let id = crate::records::post_id(space.id(), &post.author, post.n);
        let own = format!("{}:{}:", space.id(), post.author);
        while space.index.len() >= POSTS_KEPT {
            let of_author = || space.index.iter().position(|(_, id)| id.starts_with(&own));
            let at = if caught { of_author().unwrap_or(0) } else { 0 };
            if let Some((_, oldest)) = space.index.remove(at) {
                let _ = rows.delete_post(&oldest);
                space.agents.dropped(&oldest);
            }
        }
        space.index.push_back((post.seq, id));
        space.agents.heard(&post);
        space.note_named(&post);
        Ok(post)
    }

    /// A post of this computer: kept, then sent to everybody who is connected. The others
    /// get it by catching up.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn post_own(
        &self,
        host: &dyn Host,
        space: &mut Space,
        kind: &str,
        text: &str,
        by: &str,
        agent: Option<&str>,
        refs: Refs,
    ) -> Result<PostRec> {
        if space.rec.removed {
            anyhow::bail!("You are no longer a member of this workspace.");
        }
        if space.rec.role == VIEWER {
            anyhow::bail!("A viewer reads only. Ask the admin for the participant role to post.");
        }
        let text = clean_text(text);
        if text.is_empty() {
            anyhow::bail!("A post needs a text.");
        }
        if text.chars().count() > POST_CHARS {
            anyhow::bail!("A post has at most 4,000 characters.");
        }
        if !space.bucket.take(Instant::now()) {
            anyhow::bail!("That is more than {POSTS_A_MINUTE} posts in a minute. Wait a moment.");
        }
        let me = space.me.hex();
        let post = PostRec {
            seq: 0,
            n: space.rec.heads.get(&me).copied().unwrap_or(0).saturating_add(1),
            name: space.name_of(&space.me),
            author: me,
            at: host.now(),
            kind: kind.to_string(),
            text,
            by: by.to_string(),
            agent: agent.map(str::to_string),
            refs,
        };
        let post = self.store_post(host, space, post, false)?;
        self.broadcast(space, &post_msg(space.id(), &post));
        Ok(post)
    }

    /// Ask the members again whose answer to a question for their posts did not come.
    pub(crate) fn ask_again(&self) {
        let mut st = self.state();
        for space in st.spaces.values_mut().filter(|space| !space.rec.removed) {
            let late =
                |live: &Live| live.connected && live.need && live.asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN);
            let whom: Vec<Fingerprint> = space
                .live
                .iter()
                .filter(|(_, live)| late(live))
                .map(|(id, _)| *id)
                .collect();
            for member in whom {
                self.ask(space, member, 0);
            }
        }
    }

    /// Ask `member` for its posts after the newest one known here, up to `to`. Its answer
    /// ends with `caught`; until then the question is asked again from time to time.
    pub(crate) fn ask(&self, space: &mut Space, member: Fingerprint, to: u64) {
        let known = space.rec.heads.get(&member.hex()).copied().unwrap_or(0);
        let workspace = space.id().to_string();
        let live = space.live.entry(member).or_default();
        live.catch_to = live.catch_to.max(to);
        live.need = true;
        if live.asked.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        live.asked = Some(Instant::now());
        let want = Msg::Want {
            w: workspace,
            after: known,
        };
        let _ = self.link.send(&member, &want);
    }

    pub(crate) fn on_post(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, mut post: PostRec) {
        let by_kind = match post.kind.as_str() {
            "say" => "person",
            "note" => "agent",
            "started" | "done" | "shared" => "argus",
            "repo" | "branch" | "pull" | "conflict" | "agent" => "argus",
            // Who came and who went is for the admin to say.
            "joined" | "left" if from == space.admin => "argus",
            "joined" | "left" => return,
            _ => return self.pass_over(host, space, from, post.n),
        };
        if post.by != by_kind || post.n == 0 {
            return;
        }
        post.agent = post
            .agent
            .filter(|agent| post.by == "agent" && matches!(agent.as_str(), "codex" | "claude"));
        post.refs = clean_refs(std::mem::take(&mut post.refs));
        post.text = match post.kind.as_str() {
            // A fact of Argus holds no word its sender chose: its sentence is written
            // here, from the checked numbers and names it points to, or it is dropped.
            "say" | "note" | "joined" | "left" => clean_text(&post.text),
            _ => match space.fact_text(from, &post.kind, &post.refs) {
                Some(text) => text,
                None => return,
            },
        };
        if post.text.is_empty() || post.text.chars().count() > POST_CHARS {
            return;
        }
        let rows = Rows(host.store());
        let known = space.rec.heads.get(&post.author).copied().unwrap_or(0);
        if post.n <= known && !matches!(rows.post(space.id(), &post.author, post.n), Ok(None)) {
            return;
        }
        let now = Instant::now();
        let live = space.live.entry(from).or_default();
        // One of the posts that were missed here and asked for, or the next new one.
        let missed = post.n <= known || post.n <= live.catch_to;
        if !missed && post.n != known.saturating_add(1) {
            // Posts between the last known one and this one never arrived: all of them are
            // asked for, this one among them, so that an author's posts stay in order.
            self.ask(space, from, post.n);
            return;
        }
        let room = match missed {
            true => live.catch.take(now),
            false => live.bucket.take(now),
        };
        if !room {
            return;
        }
        post.at = post.at.clamp(0, host.now() + 300);
        post.name = space.name_of(&from);
        if self.store_post(host, space, post, missed).is_err() {
            complain("a post could not be stored");
        }
    }

    /// The post `n` of `from` is of a kind only a later Argus knows. It is not kept, but it
    /// counts: else the next one would look as if posts were missing, and all of them would be
    /// asked for again.
    fn pass_over(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, n: u64) {
        let known = space.rec.heads.get(&from.hex()).copied().unwrap_or(0);
        let live = space.live.entry(from).or_default();
        if known.checked_add(1) == Some(n) && live.bucket.take(Instant::now()) {
            space.rec.heads.insert(from.hex(), n);
            self.keep(host, space);
        }
    }

    pub(crate) fn on_want(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, after: u64) {
        let live = space.live.entry(from).or_default();
        if !live.wants.take(Instant::now()) {
            return;
        }
        let me = space.me.hex();
        let Ok(posts) = Rows(host.store()).posts(space.id(), i64::MIN) else {
            return;
        };
        let mut mine: Vec<&PostRec> = posts.iter().filter(|p| p.author == me && p.n > after).collect();
        mine.sort_by_key(|post| post.n);
        for post in mine {
            if self.link.send(&from, &post_msg(space.id(), post)).is_err() {
                return;
            }
        }
        let caught = Msg::Caught {
            w: space.id().to_string(),
            head: space.rec.heads.get(&me).copied().unwrap_or(0),
        };
        let _ = self.link.send(&from, &caught);
    }

    /// The answer to a question for posts is complete: what did not come is not there any more.
    pub(crate) fn on_caught(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, head: u64) {
        let Some(live) = space.live.get_mut(&from).filter(|live| live.need) else {
            return;
        };
        live.need = false;
        let known = space.rec.heads.get(&from.hex()).copied().unwrap_or(0);
        live.catch_to = known.max(head);
        if head > known {
            space.rec.heads.insert(from.hex(), head);
            self.keep(host, space);
        }
    }
}

impl Space {
    /// The sentence of a fact of Argus on the computer of `author`, made from what the post
    /// points to and from nothing else. The computer that posts a fact and every computer
    /// that gets it call this with the checked refs ([`clean_refs`]), so a fact reads the
    /// same everywhere and holds no word its sender chose. `None` when the refs do not
    /// suffice for the kind.
    pub(crate) fn fact_text(&self, author: Fingerprint, kind: &str, refs: &Refs) -> Option<String> {
        match kind {
            "started" | "done" | "shared" => {
                // A computer with an earlier Argus writes the sentence without the repository.
                let more = refs.repo.as_ref().filter(|rid| *rid != self.first_repo());
                let name = more.map(|rid| self.repo_name(rid)).filter(|name| !name.is_empty());
                run_text(kind, refs, name.as_deref())
            }
            "repo" => self.repo_fact(refs),
            "branch" | "pull" | "conflict" => self.lane_fact(author, kind, refs),
            "agent" => {
                let name = self.name_of(&author);
                match refs.what.as_deref()? {
                    "stopped" => {
                        // It can work at the computer of another member.
                        let there = refs.member.as_deref().and_then(Fingerprint::parse);
                        let there = there.map(|id| self.name_of(&id)).filter(|there| !there.is_empty());
                        let on = there.as_ref().unwrap_or(&name);
                        Some(format!(
                            "{name}'s agent stopped before it was done. Its changes stay on {on}'s computer and \
                             are not sent."
                        ))
                    }
                    "failed" => Some(format!("{name}'s agent could not answer.")),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Note when `post` is from somebody else and names this computer's user.
    pub(crate) fn note_named(&mut self, post: &PostRec) {
        let me = Whom::Person(self.me);
        if post.author != self.rec.me && post.seq > self.agents.named_seq && post.text.contains(['@', '＠', '﹫']) {
            let named = self.mentions(post, &self.names_of_members());
            if named.iter().any(|place| place.what == me) {
                self.agents.named_seq = post.seq;
            }
        }
    }
}

pub(crate) fn post_msg(workspace: &str, post: &PostRec) -> Msg {
    Msg::Post {
        w: workspace.to_string(),
        n: post.n,
        at: post.at,
        kind: post.kind.clone(),
        text: post.text.clone(),
        by: post.by.clone(),
        agent: post.agent.clone(),
        refs: post.refs.clone(),
    }
}

/// The sentence of a run of the board, or of a shared branch, in the repository `named` when
/// it is not the first one.
pub(crate) fn run_text(kind: &str, refs: &Refs, named: Option<&str>) -> Option<String> {
    let of = named.map(|name| format!(" in {name}")).unwrap_or_default();
    let on = refs.branch.as_ref().map(|branch| format!(" on {branch}"));
    let on = format!("{}{of}", on.unwrap_or_default());
    let files = |files: u32| match files {
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    let task = refs.task.zip(refs.of);
    match kind {
        "started" => {
            let with = refs
                .agent
                .as_ref()
                .map(|agent| format!(" with {agent}"))
                .unwrap_or_default();
            let task = task.map(|(n, of)| format!(", task {n} of {of}")).unwrap_or_default();
            Some(format!("Started issue {}{on}{with}{task}.", refs.issue?))
        }
        "done" => {
            let (issue, files) = (refs.issue?, files(refs.files?));
            Some(match task {
                Some((n, of)) => format!("Task {n} of {of} of issue {issue} is done{on}, {files}."),
                None => format!("The run on issue {issue} is done{on}, {files}."),
            })
        }
        "shared" => {
            refs.shared.as_ref()?;
            Some(format!(
                "Shared the branch {}{of}: {}.",
                refs.branch.as_ref()?,
                files(refs.files?)
            ))
        }
        _ => None,
    }
}

/// What a post points to, with everything dropped that is not what it should be.
pub(crate) fn clean_refs(refs: Refs) -> Refs {
    let shared = |id: &String| {
        let hex = id.strip_prefix("s_").unwrap_or("");
        hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    };
    Refs {
        branch: refs.branch.filter(|branch| check_branch(branch).is_ok()),
        issue: refs.issue.filter(|issue| (0..=i64::from(u32::MAX)).contains(issue)),
        task: refs.task.filter(|task| *task <= 10_000),
        of: refs.of.filter(|of| *of <= 10_000),
        files: refs.files.filter(|files| *files <= 1_000_000),
        shared: refs.shared.filter(shared),
        agent: refs.agent.filter(|agent| matches!(agent.as_str(), "codex" | "claude")),
        re: list(refs.re, RE_MAX, |name: &String| is_post_name(name)),
        lane: refs.lane.filter(|lane| is_lane_id(lane)),
        work: list(refs.work, WORK_MAX, |work: &WorkRef| {
            is_repo_id(&work.repo) && is_commit_id(&work.head) && work.files <= 1_000_000
        }),
        pull: list(refs.pull, WORK_MAX, |pull: &PullRef| {
            is_repo_id(&pull.repo) && (1..=u64::from(u32::MAX)).contains(&pull.number)
        }),
        repo: refs.repo.filter(|repo| is_repo_id(repo)),
        member: refs.member.filter(|id| Fingerprint::parse(id).is_some()),
        what: refs
            .what
            .filter(|what| (1..=24).contains(&what.len()) && what.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')),
        name: refs.name.filter(|name| plain_name(name).as_ref() == Some(name)),
        was: refs.was.filter(|name| plain_name(name).as_ref() == Some(name)),
    }
}

/// At most `most` of `list`, those that are what they should be. `None` for none.
fn list<T>(list: Option<Vec<T>>, most: usize, fits: impl Fn(&T) -> bool) -> Option<Vec<T>> {
    let kept: Vec<T> = list?.into_iter().filter(|one| fits(one)).take(most).collect();
    (!kept.is_empty()).then_some(kept)
}

/// `p_`, the first 12 characters of the author's id, and the number of the post.
fn is_post_name(name: &str) -> bool {
    let rest = name.strip_prefix("p_").and_then(|rest| rest.split_once('_'));
    rest.is_some_and(|(author, n)| {
        let hex = author.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        author.len() == 12 && hex && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty()
    })
}
