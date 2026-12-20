//! One turn of the agent, as the chat shows it: the rows of an answer while it
//! is written, and the calls it makes.

use crate::claims::{self, Text};
use crate::input::{Output, ToolCall};
use crate::llm::{Event, Reply};
use crate::review::{name_of, Finding, Item, ItemKind, Ledger, Mark, Side};
use crate::session::{lock, Session};
use crate::text::cut;
use crate::tools::{call, label, lane, unfenced, Answer, Args, Bench, Lane};
use crate::{findings, verdict, Host};
use anyhow::{anyhow, bail, Result};
use argus_providers::Tokens;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Reads that run at the same time.
const WORKERS: usize = 6;
/// Characters of a tool's output that the chat keeps.
const SHOWN: usize = 4_000;
/// Characters of an error the model gets.
const MAX_ERROR: usize = 6_000;

struct Row {
    place: u64,
    kind: ItemKind,
    seq: i64,
    since: Instant,
}

/// The rows of an answer that is being written.
pub(crate) struct Rows<'a> {
    host: &'a dyn Host,
    session: &'a Session,
    open: Vec<Row>,
    /// Rows of an attempt that failed on its way; the next attempt takes them over.
    void: Vec<Row>,
}

impl<'a> Rows<'a> {
    pub(crate) fn new(host: &'a dyn Host, session: &'a Session) -> Rows<'a> {
        Rows {
            host,
            session,
            open: Vec::new(),
            void: Vec::new(),
        }
    }

    fn row(&mut self, place: u64, kind: ItemKind) -> i64 {
        if let Some(row) = self.open.iter().find(|r| r.place == place && r.kind == kind) {
            return row.seq;
        }
        let seq = match self.void.iter().position(|r| r.kind == kind) {
            Some(at) => {
                let seq = self.void.remove(at).seq;
                self.session.edit(seq, |item| item.text.clear());
                seq
            }
            None => {
                let mut item = Item::new(kind, "");
                item.running = true;
                self.session.add(self.host, item)
            }
        };
        self.open.push(Row {
            place,
            kind,
            seq,
            since: Instant::now(),
        });
        seq
    }

    pub(crate) fn hear(&mut self, event: Event) {
        match event {
            Event::Text(place, more) => {
                let seq = self.row(place, ItemKind::Assistant);
                self.session.edit(seq, |item| item.text.push_str(&more));
            }
            Event::Reasoning(place, more, paragraph) => {
                let seq = self.row(place, ItemKind::Reasoning);
                self.session.edit(seq, |item| {
                    if paragraph && !item.text.is_empty() {
                        item.text.push_str("\n\n");
                    }
                    item.text.push_str(&more);
                });
            }
            Event::Again => self.void.append(&mut self.open),
        }
    }

    /// The answer is complete: its rows get their final text, the first one
    /// the tokens of the request.
    pub(crate) fn done(mut self, reply: &Reply, tokens: &mut Option<Tokens>) {
        for (place, kind, text) in &reply.said {
            if text.trim().is_empty() {
                continue;
            }
            let seq = self.row(*place, *kind);
            let since = self
                .open
                .iter()
                .position(|r| r.seq == seq)
                .map(|at| self.open.remove(at).since);
            self.session.update(self.host, seq, |item| {
                item.text.clone_from(text);
                item.running = false;
                item.ms = since.map_or(0, |s| s.elapsed().as_millis() as i64);
                item.tokens = tokens.take();
            });
        }
        // Text that was heard and is not in the answer: it stays, marked as broken off.
        for row in self.open.iter().chain(&self.void) {
            self.session.update(self.host, row.seq, |item| {
                item.running = false;
                item.ok = false;
            });
        }
    }
}

/// What the calls of a turn gave.
pub(crate) struct Answered {
    /// For the conversation, in the order of the calls.
    pub outputs: Vec<Output>,
    /// The verdict was accepted.
    pub finished: bool,
}

fn tool_row(call: &ToolCall, tokens: Option<Tokens>) -> Item {
    let mut item = Item::new(ItemKind::Tool, "");
    item.tool = Some(call.name.clone());
    item.args = call.args.as_ref().ok().and_then(|args| label(&call.name, args));
    item.tokens = tokens;
    item
}

/// Run `work` so that neither an error nor a panic ends the review.
fn guarded(work: impl FnOnce() -> Result<Answer>) -> Result<Answer> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(anyhow!("the tool failed unexpectedly")))
}

fn error_text(error: &anyhow::Error) -> String {
    cut(&format!("Error: {error:#}"), MAX_ERROR)
}

/// Answer the calls of one turn. Reads run side by side (the graph answers one
/// at a time); then what changes the review, in order, judged by what the
/// model had seen before this turn.
pub(crate) fn answer(bench: &Bench, session: &Session, calls: &[ToolCall], mut tokens: Option<Tokens>) -> Answered {
    let host = bench.host.get();
    let before = session.with_state(|s| s.private.ledger.clone());
    let mut free = Vec::new();
    let mut graph = Vec::new();
    for (at, call) in calls.iter().enumerate() {
        let lane = lane(&call.name);
        if lane == Lane::Own {
            continue;
        }
        let mut item = tool_row(call, tokens.take());
        item.running = true;
        let job = (at, call, session.add(host, item));
        match lane {
            Lane::Graph => graph.push(job),
            _ => free.push(job),
        }
    }

    let read: Mutex<Vec<(usize, Output, Vec<Mark>)>> = Mutex::new(Vec::new());
    let run = |(at, call, seq): &(usize, &ToolCall, i64)| {
        let since = Instant::now();
        let result = guarded(|| {
            let args = call.args.as_ref().map_err(|why| anyhow!("{why}"))?;
            self::call(bench, &call.name, args)
        });
        let ok = result.is_ok();
        let answer = result.unwrap_or_else(|e| Answer::plain(error_text(&e)));
        session.update(host, *seq, |item| {
            item.output = Some(cut(&unfenced(&bench.fence, &answer.text), SHOWN));
            item.ms = since.elapsed().as_millis() as i64;
            item.ok = ok;
            item.running = false;
        });
        let output = Output {
            id: call.id.clone(),
            text: answer.text,
            ok,
        };
        lock(&read).push((*at, output, answer.marks));
    };
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(free.len()) {
            scope.spawn(|| {
                while let Some(job) = free.get(next.fetch_add(1, Ordering::Relaxed)) {
                    run(job);
                }
            });
        }
        if !graph.is_empty() {
            scope.spawn(|| graph.iter().for_each(run));
        }
    });

    let mut outputs = Vec::new();
    let mut marks = Vec::new();
    for (at, output, found) in read.into_inner().unwrap_or_else(|e| e.into_inner()) {
        outputs.push((at, output));
        marks.push((at, found));
    }
    let mut turn = Turn {
        bench,
        session,
        before,
        refused: false,
        finished: false,
        written: Vec::new(),
    };
    for (at, call) in calls.iter().enumerate() {
        if lane(&call.name) == Lane::Own {
            outputs.push((at, turn.own(call, tokens.take())));
        }
    }
    turn.check_claims();
    outputs.sort_by_key(|(at, _)| *at);
    marks.sort_by_key(|(at, _)| *at);
    session.change(host, |s| {
        for mark in marks.iter().flat_map(|(_, found)| found) {
            s.private.ledger.mark(mark, &mut s.review.stage);
        }
    });
    Answered {
        outputs: outputs.into_iter().map(|(_, output)| output).collect(),
        finished: turn.finished,
    }
}

/// The part of a turn that changes the review.
struct Turn<'a> {
    bench: &'a Bench<'a>,
    session: &'a Session,
    /// What the model had seen when it made these calls.
    before: Ledger,
    /// A finding of this turn was refused.
    refused: bool,
    finished: bool,
    /// Ids of the findings whose texts are new.
    written: Vec<String>,
}

impl Turn<'_> {
    /// Carry out a call and add its row: an accepted finding or verdict has a
    /// row of its own kind, everything else is a step.
    fn own(&mut self, call: &ToolCall, tokens: Option<Tokens>) -> Output {
        let since = Instant::now();
        let mut item = tool_row(call, tokens);
        let result = guarded(|| {
            self.bench.cancel.check()?;
            let args = call.args.as_ref().map_err(|why| anyhow!("{why}"))?;
            match call.name.as_str() {
                "report_finding" => self.report(&Args(args), &mut item),
                "finish_review" => self.finish(&Args(args), &mut item),
                "update_finding" => self.update(&Args(args)),
                name => self::call(self.bench, name, args),
            }
        });
        let text = match &result {
            Ok(answer) => answer.text.clone(),
            Err(e) => error_text(e),
        };
        self.refused |= result.is_err() && call.name == "report_finding";
        item.ok = result.is_ok();
        item.ms = since.elapsed().as_millis() as i64;
        if item.kind == ItemKind::Tool {
            item.output = Some(cut(&unfenced(&self.bench.fence, &text), SHOWN));
        }
        self.session.add(self.bench.host.get(), item);
        Output {
            id: call.id.clone(),
            text,
            ok: result.is_ok(),
        }
    }

    fn report(&mut self, args: &Args, item: &mut Item) -> Result<Answer> {
        let (file, side) = findings::place(args)?;
        let text = version_text(self.bench, &file, side)?;
        let known = self.session.review().findings;
        let finding = findings::check(
            args,
            &self.bench.fence,
            (file, side),
            text.as_deref(),
            &self.before,
            &known,
        )?;
        let answer = format!("{} is reported, at line {}.", finding.id, finding.line);
        let mut row = Item::new(ItemKind::Finding, finding.id.clone());
        row.tokens = item.tokens.take();
        *item = row;
        self.written.push(finding.id.clone());
        self.session.change(self.bench.host.get(), |s| {
            let challenge = findings::challenge(args);
            s.private.challenges.insert(finding.id.clone(), challenge);
            s.review.findings.push(finding);
        });
        Ok(Answer::plain(answer))
    }

    fn update(&mut self, args: &Args) -> Result<Answer> {
        let host = self.bench.host.get();
        let done = self
            .session
            .change(host, |s| findings::update(args, &mut s.review.findings))?;
        if ["title", "body", "fix"].iter().any(|t| args.maybe_text(t).is_some()) {
            self.written
                .extend(args.maybe_text("id").map(|id| id.trim().to_string()));
        }
        Ok(Answer::plain(done))
    }

    /// Look up which files, lines and names the new texts of this turn claim,
    /// all in one pass. It comes last: a finding or a verdict is there before
    /// it, and none is changed or refused for it. The person sees the result;
    /// the model is not told.
    fn check_claims(&self) {
        let (review, challenges) = self
            .session
            .with_state(|s| (s.review.clone(), s.private.challenges.clone()));
        let written: Vec<&Finding> = review
            .findings
            .iter()
            .filter(|f| self.written.contains(&f.id))
            .collect();
        let challenge = |f: &Finding| challenges.get(&f.id).map_or("", String::as_str);
        let mut groups: Vec<Vec<Text>> = written
            .iter()
            .map(|f| {
                let texts = [
                    ("title", f.title.as_str()),
                    ("body", &f.body),
                    ("fix", &f.fix),
                    ("challenge", challenge(f)),
                ];
                texts.map(|(part, text)| Text { part, text }).to_vec()
            })
            .collect();
        if self.finished {
            groups.push(vec![Text {
                part: "summary",
                text: &review.summary,
            }]);
        }
        if groups.is_empty() {
            return;
        }
        // The summary may name what a fix proposes.
        let proposed: Vec<&str> = review.findings.iter().map(|f| f.fix.as_str()).collect();
        let mut found = claims::check_safely(self.bench, &groups, &proposed);
        if found.is_empty() {
            return;
        }
        let summary = if self.finished { found.pop() } else { None };
        self.session.change(self.bench.host.get(), |s| {
            s.review.claims = summary.or(s.review.claims.take());
            for (written, claims) in written.iter().zip(found) {
                // The user may have judged it meanwhile: only its claims are set.
                if let Some(finding) = s.review.findings.iter_mut().find(|f| f.id == written.id) {
                    finding.claims = Some(claims);
                }
            }
        });
    }

    fn finish(&mut self, args: &Args, item: &mut Item) -> Result<Answer> {
        if self.refused {
            bail!("a finding of this turn was refused; correct it or leave it out, then finish");
        }
        let review = self.session.review();
        let finish = verdict::check(args, &self.bench.fence, &self.bench.changes, &self.before, &review)?;
        let mut row = Item::new(ItemKind::Verdict, finish.summary.clone());
        row.args = Some(name_of(finish.verdict));
        row.tokens = item.tokens.take();
        *item = row;
        self.session.change(self.bench.host.get(), |s| {
            s.review.verdict = Some(finish.verdict);
            s.review.summary = finish.summary;
            s.review.skipped = finish.skipped;
            s.private.finished = true;
        });
        self.finished = true;
        Ok(Answer::plain("The verdict is recorded."))
    }
}

/// The text of a file in the version of `side`. A renamed file is found in
/// the old version by its new name too.
fn version_text(bench: &Bench, file: &str, side: Side) -> Result<Option<String>> {
    if side == Side::New {
        return bench.repo.file_text(&bench.scope.head, file);
    }
    let renamed = bench.changes.iter().find(|c| c.path == file);
    let old = renamed.and_then(|c| c.old_path.as_deref()).unwrap_or(file);
    bench.repo.file_text(&bench.scope.base, old)
}
