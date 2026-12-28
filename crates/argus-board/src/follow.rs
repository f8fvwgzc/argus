//! A run of a CLI: its process is started, its output read, and how it ends
//! put into words.

use crate::cli::{dialect, Dialect, Start};
use crate::events::{each_line, Event};
use crate::job::{Job, Outcome, Task};
use crate::model::{Mode, Told};
use crate::run::{Slot, Stopper};
use crate::{Host, Shared};
use anyhow::{Context as _, Result};
use argus_core::family::{has_exited, Ending, Patience};
use argus_core::process::{signal_group, Signal};
use argus_core::terminal;
use argus_projects::checkout::tail;
use argus_providers::{sign_in_command, Heard, ProviderId, Tokens};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Child;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the output of an ended CLI is waited for: a process it left
/// behind can hold the pipe open. Of a stopped run nobody needs the answer.
const DRAIN_GRACE: Duration = Duration::from_secs(2);
const STOPPED_DRAIN: Duration = Duration::from_millis(300);
/// How long Argus's own count of a run may come behind that of Codex.
const COUNT_GRACE: Duration = Duration::from_secs(1);
/// The end of stderr kept for an error, in bytes.
const STDERR_KEPT: usize = 8 * 1024;
/// What Codex says of a thread that another Codex has open. It holds one for a minute more
/// after somebody left it.
const OPEN_ELSEWHERE: &str = "already has an active writer";
/// Part of the lines that Codex logs in each run behind Argus, which speaks no WebSocket:
/// Codex goes on without it.
const NO_WEBSOCKET: &str = "endpoint::responses_websocket";

/// To the thread that follows a process.
pub(crate) enum Message {
    /// End it.
    Stop(Patience),
    /// It closed its output.
    Output(Report),
}

/// How a process ended that was waited for.
struct Ended {
    /// Somebody asked for its end.
    stopped: bool,
    report: Report,
    code: Option<i32>,
    /// The end of what it wrote beside its output; nothing of one that was stopped.
    stderr: String,
}

/// What the output of a run said.
#[derive(Debug, Default)]
pub(crate) struct Report {
    /// The thread it is in, so one to go on with was found.
    thread: Option<String>,
    done: bool,
    failed: Option<String>,
    /// The last error on the way. The CLI retries some, so it counts only when
    /// the run fails.
    error: Option<String>,
    answer: Option<String>,
    tokens: Option<Tokens>,
}

/// Start a CLI and follow it in threads of its own. `told` is what its thread
/// knows once it has the prompt.
pub(crate) fn start(
    slot: Slot,
    shared: &Arc<Shared>,
    host: &Arc<dyn Host>,
    task: Task,
    start: Start,
    told: Told,
) -> Result<()> {
    let name = start.pick.provider.name();
    // Codex may take a company's key from one of them. Claude Code's sign-in could
    // be another one there. Before the launch, as the shell can take seconds.
    let codex = start.pick.provider == ProviderId::Codex;
    let terminal = codex.then(terminal::variables).flatten();
    let counted = start.thread.as_deref().map(|thread| host.counted(thread));
    let (mut child, sender, messages) = slot.launch(&task.dir, || {
        let child = start.command(terminal.as_ref()).spawn();
        let child = child.with_context(|| format!("{name} could not be started"))?;
        let (sender, messages) = channel();
        Ok(((child, sender.clone(), messages), Stopper::Process(sender)))
    })?;
    let began = Instant::now();
    let job = Job::begin(shared, host, task);
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = start.prompt.clone();
        // In a thread: a long prompt waits for the CLI to read it. The pipe is
        // closed at the end, it reads until then.
        std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
    }
    let stderr = keep_tail(child.stderr.take());
    let start = Arc::new(start);
    if let Some(stdout) = child.stdout.take() {
        let (job, start) = (job.clone(), start.clone());
        std::thread::spawn(move || {
            let report = read(&job, &start, BufReader::new(stdout), told);
            let _ = sender.send(Message::Output(report));
        });
    }
    let counted = counted.unwrap_or_default();
    std::thread::spawn(move || follow(&job, &start, child, &messages, &stderr, began, counted));
    Ok(())
}

/// Read what a CLI says until it closes its output.
fn read(job: &Job, start: &Start, stdout: impl BufRead, told: Told) -> Report {
    let dialect = dialect(start.pick.provider);
    let mut report = Report::default();
    let mut told = Some(told);
    // What the thread had used when this run began, and what it has used by now.
    let mut before: Option<Tokens> = None;
    let mut used: Option<Tokens> = None;
    each_line(stdout, |line| {
        let line = start.redact(&String::from_utf8_lossy(line));
        let Ok(line) = serde_json::from_str::<Value>(&line) else {
            return;
        };
        for event in (dialect.read)(&line, &start.dir) {
            match event {
                Event::Thread(id) if report.thread.as_ref() != Some(&id) => {
                    let begins = start.thread.is_none() && report.thread.is_none();
                    job.change_thread("the thread", |thread| {
                        if begins {
                            // It has read nothing yet, whatever the one before it had.
                            *thread = Default::default();
                        }
                        if thread.id.as_ref() != Some(&id) {
                            thread.id = Some(id.clone());
                            thread.used = Some(Tokens::default());
                        }
                    });
                    report.thread = Some(id);
                }
                Event::Thread(_) => {}
                Event::Turn => {
                    // Only now the prompt is part of the thread.
                    if let Some(told) = told.take() {
                        before = job.has_read(told, start.named);
                    }
                }
                Event::Heard(heard) => {
                    if let Heard::Text { text, .. } = &heard {
                        report.answer = Some(text.clone());
                    }
                    job.hear(heard);
                }
                Event::Output { id, text, ok } => {
                    job.with_steps(|steps, host| steps.output(host, &id, &text, None, ok));
                }
                Event::Used(mut tokens) if dialect.counts_thread => {
                    // Codex 0.180 goes on by itself where the model set a goal. Only the first
                    // turn of a run has all of the thread, each one after it has its own part.
                    tokens.add(used.unwrap_or_default());
                    used = Some(tokens);
                    report.tokens = before.map(|before| since(before, tokens));
                    job.change_thread("the tokens", |thread| thread.used = Some(tokens));
                }
                Event::Used(tokens) => report.tokens = Some(tokens),
                Event::Done => report.done = true,
                Event::Failed(error) => report.failed = Some(error),
                Event::Error(error) => {
                    job.note(&error);
                    report.error = Some(error);
                }
                Event::Warned(warning) => job.with_steps(|steps, host| steps.warn(host, &warning)),
                Event::Todo(done) => job.mark_tasks(&done),
            }
        }
        // A CLI says a message in one piece.
        job.with_steps(|steps, host| steps.settle(host));
    });
    report
}

/// What was used between two counts of a thread. One that went back was begun anew.
fn since(before: Tokens, now: Tokens) -> Tokens {
    if now.total() < before.total() {
        return now;
    }
    Tokens {
        input: now.input.saturating_sub(before.input),
        cached: now.cached.saturating_sub(before.cached),
        output: now.output.saturating_sub(before.output),
        reasoning: now.reasoning.saturating_sub(before.reasoning),
    }
}

/// What the run used. Argus counts all of its requests, and had counted `before` when the run
/// began. Codex's own count, `own`, leaves out the summaries of its compactions and its agents,
/// has in it what a terminal used in the thread since the last run, and is missing when the run
/// did not end well: it is only for a Codex whose requests go elsewhere.
fn used(job: &Job, thread: Option<&str>, before: Tokens, own: Option<Tokens>) -> Option<Tokens> {
    let least = own.unwrap_or_default();
    let until = Instant::now() + COUNT_GRACE;
    while let Some(thread) = thread {
        let counted = since(before, job.counted(thread));
        if counted.total() == 0 {
            break;
        }
        // The last answer is counted a moment after Codex has it.
        let is_all = counted.input >= least.input && counted.output >= least.output;
        if is_all || Instant::now() >= until {
            return Some(counted);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    own
}

/// Wait for the process, stop it when asked, and say how it ended. What it left in its
/// own group ends with it.
fn wait(mut child: Child, messages: &Receiver<Message>, stderr: &Receiver<String>) -> Ended {
    let mut report: Option<Report> = None;
    let mut ending: Option<Ending> = None;
    loop {
        // A CLI ends right after its output does.
        let pause = match (&report, &ending) {
            (_, Some(_)) => Duration::from_millis(50),
            (Some(_), None) => Duration::from_millis(10),
            (None, None) => Duration::from_millis(200),
        };
        match messages.recv_timeout(pause) {
            Ok(Message::Output(r)) => report = Some(r),
            Ok(Message::Stop(patience)) => match &mut ending {
                Some(ending) => ending.patience = patience,
                None => ending = Some(Ending::begin(&child, patience)),
            },
            Err(RecvTimeoutError::Timeout) => {}
            // Every sender is gone: only the process is left to wait for.
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(pause),
        }
        let over = match &mut ending {
            Some(ending) => ending.is_over(&mut child),
            None => has_exited(&mut child),
        };
        if over {
            break;
        }
    }
    let stopped = ending.is_some();
    // What the CLI left in its own group (an MCP server, say) ends with it.
    let group = i32::try_from(child.id()).unwrap_or(0);
    signal_group(group, Signal::Term);
    let drained = Instant::now() + if stopped { STOPPED_DRAIN } else { DRAIN_GRACE };
    while report.is_none() {
        let left = drained.saturating_duration_since(Instant::now());
        match messages.recv_timeout(left) {
            Ok(Message::Output(r)) => report = Some(r),
            Ok(Message::Stop(_)) => {}
            Err(_) => break,
        }
    }
    signal_group(group, Signal::Kill);
    let code = child.wait().ok().and_then(|s| s.code());
    let stderr = match stopped {
        true => String::new(),
        false => stderr.recv_timeout(DRAIN_GRACE).unwrap_or_default(),
    };
    Ended {
        stopped,
        report: report.unwrap_or_default(),
        code,
        stderr,
    }
}

/// Wait for the process of a run and record how it ended. `counted`: what Argus had
/// counted for its thread before it.
fn follow(
    job: &Job,
    start: &Start,
    child: Child,
    messages: &Receiver<Message>,
    stderr: &Receiver<String>,
    began: Instant,
    counted: Tokens,
) {
    let Ended {
        stopped,
        report,
        code,
        stderr,
    } = wait(child, messages, stderr);
    eprintln!(
        "argus: issue {}: {} run of {} {} after {} s, exit code {}",
        job.task.issue,
        job.task.mode.name(),
        start.pick.provider.name(),
        if stopped { "stopped" } else { "ended" },
        began.elapsed().as_secs(),
        code.map_or("none".to_string(), |c| c.to_string()),
    );
    let error = match stopped {
        true => None,
        false => failure(job, start, code, &report, &start.redact(&stderr)),
    };
    job.finish(
        stopped,
        Outcome {
            error,
            tokens: used(job, report.thread.as_deref(), counted, report.tokens),
            answer: report.answer,
        },
    );
}

/// A CLI that was started for one question outside every conversation: nothing of it
/// becomes a row, and no issue keeps its thread.
pub(crate) struct Quiet {
    start: Arc<Start>,
    child: Child,
    messages: Receiver<Message>,
    stderr: Receiver<String>,
    began: Instant,
}

/// Start a CLI for one question outside every conversation. The sender ends it.
pub(crate) fn start_quiet(start: Start) -> Result<(Quiet, Sender<Message>)> {
    let name = start.pick.provider.name();
    let codex = start.pick.provider == ProviderId::Codex;
    let terminal = codex.then(terminal::variables).flatten();
    let child = start.command(terminal.as_ref()).spawn();
    let mut child = child.with_context(|| format!("{name} could not be started"))?;
    let (sender, messages) = channel();
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = start.prompt.clone();
        std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
    }
    let stderr = keep_tail(child.stderr.take());
    let start = Arc::new(start);
    if let Some(stdout) = child.stdout.take() {
        let (sender, start) = (sender.clone(), start.clone());
        std::thread::spawn(move || {
            let report = read_quietly(&start, BufReader::new(stdout));
            let _ = sender.send(Message::Output(report));
        });
    }
    let quiet = Quiet {
        start,
        child,
        messages,
        stderr,
        began: Instant::now(),
    };
    Ok((quiet, sender))
}

/// Read what a CLI says to its end: its last message is the answer.
fn read_quietly(start: &Start, stdout: impl BufRead) -> Report {
    let dialect = dialect(start.pick.provider);
    let mut report = Report::default();
    each_line(stdout, |line| {
        let line = start.redact(&String::from_utf8_lossy(line));
        let Ok(line) = serde_json::from_str::<Value>(&line) else {
            return;
        };
        for event in (dialect.read)(&line, &start.dir) {
            match event {
                Event::Thread(id) => report.thread = Some(id),
                Event::Heard(Heard::Text { text, .. }) => report.answer = Some(text),
                Event::Done => report.done = true,
                Event::Failed(error) => report.failed = Some(error),
                Event::Error(error) => report.error = Some(error),
                _ => {}
            }
        }
    });
    report
}

impl Quiet {
    /// Wait for its end. The answer, or why there is none, in words for the developer;
    /// `None` when it was stopped. `what` names it in the log, which gets no text of it.
    pub(crate) fn answer(self, what: &str) -> Option<Result<String, String>> {
        let Quiet {
            start,
            child,
            messages,
            stderr,
            began,
        } = self;
        let name = start.pick.provider.name();
        let ended = wait(child, &messages, &stderr);
        eprintln!(
            "argus: {what} by {name} {} after {} s, exit code {}",
            if ended.stopped { "stopped" } else { "ended" },
            began.elapsed().as_secs(),
            ended.code.map_or("none".to_string(), |c| c.to_string()),
        );
        if ended.stopped {
            return None;
        }
        let stderr = start.redact(&ended.stderr);
        Some(
            match error_of(name, Mode::Discuss, ended.code, &ended.report, &stderr) {
                Some(error) => Err(in_words(&start, error)),
                None => Ok(ended.report.answer.unwrap_or_default()),
            },
        )
    }
}

/// Why a run that nobody stopped failed, and what to do about it; `None` when
/// it went well.
fn failure(job: &Job, start: &Start, code: Option<i32>, report: &Report, stderr: &str) -> Option<String> {
    let dialect = dialect(start.pick.provider);
    let name = start.pick.provider.name();
    let error = error_of(name, job.task.mode, code, report, stderr)?;
    let says = |words: &str| [&error, stderr].iter().any(|said| said.contains(words));
    if says(OPEN_ELSEWHERE) {
        return Some(format!(
            "This issue's conversation is open in another {name}. Close it there and try again in a minute."
        ));
    }
    if report.thread.is_none() && start.thread.is_some() && says(dialect.lost) {
        // The user deleted the thread: the next run starts a new one.
        job.change_thread("the lost thread", |thread| *thread = Default::default());
        return Some(format!(
            "the {name} thread of this issue is gone, run again to start a new one"
        ));
    }
    Some(in_words(start, error))
}

/// The error of a CLI that did not end well, or what to do where it only lacks a sign-in.
fn in_words(start: &Start, error: String) -> String {
    let name = start.pick.provider.name();
    if terminal::is_missing(&error) {
        // The user may set it before the next run.
        terminal::forget();
    }
    if !needs_sign_in(dialect(start.pick.provider), &error) {
        return error;
    }
    match start.cli.key {
        Some(_) => {
            format!("{name} could not use the API key. Check it in Settings > AI providers, then try again.")
        }
        None => format!(
            "{name} is not signed in. Run `{}` in Terminal, then try again.",
            sign_in_command(start.pick.provider)
        ),
    }
}

fn needs_sign_in(dialect: &Dialect, error: &str) -> bool {
    dialect.signed_out.iter().any(|said| error.contains(said))
}

/// The best explanation of a failure; `None` for a run that went well.
fn error_of(name: &str, mode: Mode, code: Option<i32>, report: &Report, stderr: &str) -> Option<String> {
    if code == Some(0) && report.failed.is_none() && (report.done || report.answer.is_some()) {
        // Work shows in its changes, and a plan that is missing has an error of its own.
        let silent = mode == Mode::Discuss && report.answer.is_none();
        return silent.then(|| format!("{name} ended without an answer, ask again"));
    }
    let is_reason = |line: &&str| !line.contains(NO_WEBSOCKET) && !is_no_error(line);
    let log: Vec<&str> = stderr.lines().filter(is_reason).collect();
    let stderr = tail(&log.join("\n"));
    Some(match (&report.failed, &report.error) {
        (Some(error), _) | (None, Some(error)) => error.clone(),
        (None, None) if !stderr.is_empty() => stderr,
        _ => match code {
            Some(0) => format!("{name} ended without an answer"),
            Some(code) => format!("{name} ended with exit code {code}"),
            None => format!("{name} was ended by another program"),
        },
    })
}

/// A line of Codex's own log that tells of no error: the time, which may be cut off, the
/// level, and where it is from.
fn is_no_error(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let is_time = |word: &&str| word.ends_with('Z') && word.contains('T');
    let level = words.find(|word| !is_time(word));
    matches!(level, Some("WARN" | "INFO" | "DEBUG" | "TRACE"))
}

/// Read a pipe to its end in a thread and keep the last [`STDERR_KEPT`] bytes.
fn keep_tail(pipe: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (done, kept) = channel();
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut bytes: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        bytes.extend_from_slice(&chunk[..n]);
                        let extra = bytes.len().saturating_sub(STDERR_KEPT);
                        bytes.drain(..extra);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = done.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_explanation_of_a_failure_wins() {
        let says = |code, report: &Report, stderr| error_of("Codex", Mode::Work, code, report, stderr);
        let none = Report::default();
        assert_eq!(says(Some(2), &none, "\nbad flag\n").unwrap(), "bad flag");
        assert_eq!(
            says(Some(2), &none, "bad flag\nWarning: old flag\n").unwrap(),
            "bad flag"
        );
        assert_eq!(says(Some(2), &none, "").unwrap(), "Codex ended with exit code 2");
        let log = "2026-12-25T03:30:36Z ERROR codex_api::endpoint::responses_websocket: failed to connect to \
                   Responses WebSocket stage=Unknown\n";
        assert_eq!(says(None, &none, log).unwrap(), "Codex was ended by another program");
        let both = format!("bad flag\n{log}");
        assert_eq!(says(Some(2), &none, &both).unwrap(), "bad flag");
        let place = "codex_mcp_startup: MCP server unavailable server_name=\"docs\"";
        let warned = format!("{log}  WARN {place}\n2026-12-25T05:55:19.927054Z  WARN {place}\n");
        assert_eq!(
            says(None, &none, &warned).unwrap(),
            "Codex was ended by another program"
        );
        let error = "2026-12-25T05:55:20Z ERROR codex_core: no space left";
        let failed = format!("{warned}{error}\n");
        assert_eq!(says(None, &none, &failed).unwrap(), error);
        assert_eq!(says(Some(0), &none, "").unwrap(), "Codex ended without an answer");
        let retried = Report {
            error: Some("reconnecting".into()),
            done: true,
            ..Report::default()
        };
        assert_eq!(says(Some(0), &retried, ""), None);
        let silent = error_of("Codex", Mode::Discuss, Some(0), &retried, "log").unwrap();
        assert_eq!(silent, "Codex ended without an answer, ask again");
        assert_eq!(says(Some(1), &retried, "log").unwrap(), "reconnecting");
        let failed = Report {
            failed: Some("no credit".into()),
            error: Some("reconnecting".into()),
            ..Report::default()
        };
        assert_eq!(says(Some(0), &failed, "").unwrap(), "no credit");
    }

    #[test]
    fn a_missing_sign_in_is_known_by_its_words() {
        for (provider, said) in [
            (ProviderId::Codex, "Not logged in"),
            (
                ProviderId::Codex,
                "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header",
            ),
            (
                ProviderId::Codex,
                "Your access token could not be refreshed. Please log out and sign in again.",
            ),
            (ProviderId::Claude, "Not logged in · Please run /login"),
            (
                ProviderId::Claude,
                "Failed to authenticate: OAuth session expired and could not be refreshed",
            ),
        ] {
            assert!(needs_sign_in(dialect(provider), said), "{said}");
        }
        assert!(!needs_sign_in(dialect(ProviderId::Claude), "API Error: 529 Overloaded"));
        assert!(!needs_sign_in(dialect(ProviderId::Codex), "no credit left"));
    }

    #[test]
    fn a_thread_is_counted_from_where_it_was() {
        let tokens = |input, output| Tokens {
            input,
            cached: input / 2,
            output,
            reasoning: 0,
        };
        assert_eq!(since(tokens(100, 10), tokens(160, 12)), tokens(60, 2));
        assert_eq!(since(tokens(100, 10), tokens(40, 2)), tokens(40, 2));
    }

    #[test]
    fn only_the_end_of_stderr_is_kept() {
        let text = "x".repeat(STDERR_KEPT * 3) + "end";
        let kept = keep_tail(Some(std::io::Cursor::new(text))).recv().unwrap();
        assert_eq!(kept.len(), STDERR_KEPT);
        assert!(kept.ends_with("end"));
    }
}
