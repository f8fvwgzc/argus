//! The runtime's check of a finding. What the model reports must quote the
//! code it is about, and the quote is looked up in that version of the file.
//! A refusal says what the file really holds, so the model can correct
//! itself; nothing is ever filled in for it.

use crate::git::clean_path;
use crate::review::{Confidence, Finding, FindingKind, FindingState, Ledger, Severity, Side};
use crate::text::{cut, one_line};
use crate::tools::{fenced, Args};
use anyhow::{anyhow, bail, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A quote may be this many lines away from the line the model gave.
const NEAR: usize = 5;
const MAX_QUOTE_LINES: usize = 40;
const MAX_QUOTE_CHARS: usize = 6_000;
const MAX_FINDINGS: usize = 60;
const MAX_BODY_CHARS: usize = 8_000;
/// An attempt to disprove a finding takes more than a word.
const MIN_CHALLENGE_CHARS: usize = 20;

/// The value of an enum by its name in the API; the error lists the names.
fn choice<T: DeserializeOwned>(args: &Args, field: &str, names: &str) -> Result<Option<T>> {
    let Some(given) = args.maybe_text(field) else {
        return Ok(None);
    };
    serde_json::from_value(Value::String(given.trim().to_string()))
        .map(Some)
        .map_err(|_| anyhow!("`{field}` must be one of {names}"))
}

const KINDS: &str = "bug, regression, security, contract, test, performance, design, question";
const SEVERITIES: &str = "critical, high, medium, low";
const CONFIDENCES: &str = "verified, likely, guess";

fn kind(args: &Args) -> Result<Option<FindingKind>> {
    choice(args, "kind", KINDS)
}

fn severity(args: &Args) -> Result<Option<Severity>> {
    choice(args, "severity", SEVERITIES)
}

fn confidence(args: &Args) -> Result<Option<Confidence>> {
    choice(args, "confidence", CONFIDENCES)
}

fn missing(field: &str, names: &str) -> anyhow::Error {
    anyhow!("`{field}` is missing: one of {names}")
}

/// Which file and version a finding is about, before the file is read.
pub(crate) fn place(args: &Args) -> Result<(String, Side)> {
    let side = choice(args, "side", "new, old")?.unwrap_or(Side::New);
    Ok((clean_path(&args.text("file")?)?, side))
}

/// A quote as lines, without line ends and spaces at the end of a line.
fn quote_lines(quote: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = quote.split('\n').map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let blank = lines.iter().take_while(|l| l.is_empty()).count();
    lines.split_off(blank)
}

/// Where the quote is in the file: the place nearest to `line`, counted from 1.
fn find_quote(file: &[&str], quote: &[&str], line: usize) -> Option<usize> {
    if quote.is_empty() || quote.len() > file.len() {
        return None;
    }
    (1..=file.len() - quote.len() + 1)
        .filter(|at| file[at - 1..].iter().zip(quote).all(|(a, b)| a == b))
        .min_by_key(|at| at.abs_diff(line))
}

/// The lines around `line`, to show what the file holds there.
fn around(file: &[&str], line: usize) -> String {
    let from = line.saturating_sub(4).min(file.len());
    let to = (line + 3).min(file.len());
    file[from..to]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("{}|{}\n", from + i + 1, cut(l, 300)))
        .collect()
}

/// Build the finding a call reports, or say why it is refused. `file_text` is
/// the text of its file in its version; a refusal shows lines of it in `fence`.
pub(crate) fn check(
    args: &Args,
    fence: &str,
    (file, side): (String, Side),
    file_text: Option<&str>,
    ledger: &Ledger,
    known: &[Finding],
) -> Result<Finding> {
    if known.len() >= MAX_FINDINGS {
        bail!("there are {MAX_FINDINGS} findings already; more would not be read");
    }
    let kind = kind(args)?.ok_or_else(|| missing("kind", KINDS))?;
    let severity = severity(args)?.ok_or_else(|| missing("severity", SEVERITIES))?;
    let confidence = confidence(args)?.ok_or_else(|| missing("confidence", CONFIDENCES))?;
    let title = one_line(&args.text("title")?, 200);
    let body = cut(args.text("body")?.trim(), MAX_BODY_CHARS);
    if !ledger.opened.contains(&file) {
        bail!("read {file} first (read_diff or read_file): a finding is about code you have seen");
    }
    if args.text("challenge")?.trim().chars().count() < MIN_CHALLENGE_CHARS {
        bail!("`challenge` must say how you tried to prove the finding wrong, and what you found");
    }
    if confidence == Confidence::Verified && ledger.looks == 0 {
        bail!(
            "`verified` needs a look beyond the diff (the callers, the rest of the file, a test); \
             look first, or report it as likely or guess"
        );
    }
    let version = match side {
        Side::New => "new",
        Side::Old => "old",
    };
    let Some(text) = file_text else {
        bail!("{file} is not a text file of the {version} version; for removed code use side old");
    };
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let quote = args.text("quote")?;
    let quoted = quote_lines(&quote);
    if quoted.is_empty() {
        bail!("`quote` is empty: copy the line the finding is about");
    }
    if quoted.len() > MAX_QUOTE_LINES || quote.len() > MAX_QUOTE_CHARS {
        bail!("the quote is too long: copy only the lines that matter");
    }
    let line = args.number("line")?.ok_or_else(|| anyhow!("`line` is missing"))?.max(1);
    let at = match find_quote(&lines, &quoted, line) {
        Some(at) if at.abs_diff(line) <= NEAR => at,
        Some(at) => bail!("the quote is at line {at} of {file}, not at line {line}; give that line if you mean that place"),
        None => bail!(
            "the {version} version of {file} does not hold that quote. Copy the text after `|` exactly, with its indentation. Around line {line} it has:\n{}",
            fenced(fence, &file, around(&lines, line).trim_end())
        ),
    };
    let end = at + quoted.len() - 1;
    let same_place = |f: &&Finding| f.file == file && f.side == side && f.line <= end && at <= f.end_line;
    let same = known
        .iter()
        .find(|f| (f.file == file && f.title.eq_ignore_ascii_case(&title)) || (f.kind == kind && same_place(f)));
    if let Some(same) = same {
        bail!(
            "{} already reports this (\"{}\"); change it with update_finding instead",
            same.id,
            same.title
        );
    }
    Ok(Finding {
        id: format!("f{}", known.len() + 1),
        kind,
        severity,
        title,
        body,
        file,
        line: at,
        end_line: end,
        side,
        quote: quoted.join("\n"),
        confidence,
        fix: cut(args.maybe_text("fix").unwrap_or_default().trim(), MAX_BODY_CHARS),
        state: FindingState::Open,
        reason: String::new(),
        claims: None,
    })
}

/// The `challenge` of a call, as it is kept.
pub(crate) fn challenge(args: &Args) -> String {
    cut(args.maybe_text("challenge").unwrap_or_default().trim(), MAX_BODY_CHARS)
}

/// Apply `update_finding`. What the user decided stays decided.
pub(crate) fn update(args: &Args, findings: &mut [Finding]) -> Result<String> {
    let id = args.text("id")?;
    let reason = one_line(&args.text("reason")?, 1000);
    let finding = findings
        .iter_mut()
        .find(|f| f.id == id.trim())
        .ok_or_else(|| anyhow!("there is no finding `{}`", one_line(&id, 40)))?;
    match finding.state {
        FindingState::Open => {}
        FindingState::Accepted => bail!(
            "the user accepted {}; say in the chat what is wrong with it and leave the decision to them",
            finding.id
        ),
        FindingState::Dismissed => bail!("{} is already dismissed", finding.id),
    }
    match args.text("action")?.trim() {
        "withdraw" => {
            finding.state = FindingState::Dismissed;
            finding.reason = format!("Withdrawn by the agent: {reason}");
            Ok(format!("{} is withdrawn.", finding.id))
        }
        "change" => {
            // All values are read before the first is set.
            let (kind, severity, confidence) = (kind(args)?, severity(args)?, confidence(args)?);
            finding.kind = kind.unwrap_or(finding.kind);
            finding.severity = severity.unwrap_or(finding.severity);
            finding.confidence = confidence.unwrap_or(finding.confidence);
            if let Some(title) = args.maybe_text("title") {
                finding.title = one_line(&title, 200);
            }
            if let Some(body) = args.maybe_text("body") {
                finding.body = cut(body.trim(), MAX_BODY_CHARS);
            }
            if let Some(fix) = args.maybe_text("fix") {
                finding.fix = cut(fix.trim(), MAX_BODY_CHARS);
            }
            Ok(format!("{} is changed.", finding.id))
        }
        other => bail!("`action` is withdraw or change, not `{}`", one_line(other, 40)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = "fn a() {\n    one();  \n    two();\r\n}\n\nfn b() {\n    one();\n}\n";

    fn ledger() -> Ledger {
        Ledger {
            opened: ["a.rs".to_string()].into(),
            looks: 1,
            ..Ledger::default()
        }
    }

    fn finding(change: Value) -> Value {
        let mut value = json!({
            "kind": "bug", "severity": "high", "title": "It breaks", "body": "It does.", "file": "a.rs",
            "line": 2, "quote": "    one();", "confidence": "verified",
            "challenge": "Read every caller; none of them guards it.", "fix": "Guard it.",
        });
        for (k, v) in change.as_object().unwrap() {
            value[k] = v.clone();
        }
        value
    }

    fn run(change: Value, known: &[Finding]) -> Result<Finding> {
        let value = finding(change);
        let args = Args(&value);
        check(&args, "f00d", place(&args)?, Some(FILE), &ledger(), known)
    }

    #[test]
    fn a_quote_is_accepted_corrected_or_refused() {
        // Spaces and line ends at the end of a line do not count.
        let found = run(json!({ "quote": "    one();\n    two();\n" }), &[]).unwrap();
        assert_eq!((found.id.as_str(), found.line, found.end_line), ("f1", 2, 3));
        assert_eq!(found.quote, "    one();\n    two();");
        // A line a little off is corrected to the nearest place of the quote.
        assert_eq!(run(json!({ "line": 8 }), &[]).unwrap().line, 7);
        assert_eq!(run(json!({ "line": "4" }), &[]).unwrap().line, 2);
        // A line far off is refused with the right one.
        let far = run(json!({ "line": 40 }), &[]).unwrap_err().to_string();
        assert!(far.contains("at line 7"), "{far}");
        // Another text, or the same with other indentation, is refused with what is there.
        for quote in ["    three();", "one();", "2|    one();"] {
            let refused = run(json!({ "quote": quote }), &[]).unwrap_err().to_string();
            assert!(refused.contains("2|    one();"), "{refused}");
        }
        assert!(run(json!({ "quote": "\n  \n" }), &[]).is_err());
    }

    #[test]
    fn nothing_is_made_up() {
        for bad in [
            json!({ "severity": "blocker" }),
            json!({ "severity": null }),
            json!({ "kind": "nit" }),
            json!({ "confidence": "sure" }),
            json!({ "challenge": "none" }),
            json!({ "file": "../a.rs" }),
            json!({ "file": "b.rs" }),
            json!({ "line": null }),
            json!({ "side": "left" }),
        ] {
            assert!(run(bad.clone(), &[]).is_err(), "{bad}");
        }
        let value = finding(json!({}));
        let args = Args(&value);
        let unseen = Ledger { looks: 0, ..ledger() };
        let refused = check(&args, "f00d", place(&args).unwrap(), Some(FILE), &unseen, &[]).unwrap_err();
        assert!(refused.to_string().contains("beyond the diff"));
    }

    #[test]
    fn the_same_problem_is_reported_once() {
        let first = run(json!({}), &[]).unwrap();
        let known = [first];
        assert!(run(json!({ "title": "Other words" }), &known).is_err());
        assert!(run(json!({ "title": "it breaks", "line": 7 }), &known).is_err());
        let other = run(json!({ "title": "Other place", "line": 7 }), &known).unwrap();
        assert_eq!(other.id, "f2");
        assert!(run(json!({ "title": "Other kind", "kind": "security" }), &known).is_ok());
    }

    #[test]
    fn the_agent_may_withdraw_or_correct_its_own() {
        let mut known = vec![run(json!({}), &[]).unwrap()];
        let update = |known: &mut Vec<Finding>, v: Value| update(&Args(&v), known);
        assert!(update(
            &mut known,
            json!({ "id": "f1", "action": "change", "severity": "huge", "reason": "r" })
        )
        .is_err());
        update(
            &mut known,
            json!({ "id": "f1", "action": "change", "severity": "low", "reason": "rare" }),
        )
        .unwrap();
        assert_eq!(known[0].severity, Severity::Low);
        known[0].state = FindingState::Accepted;
        assert!(update(&mut known, json!({ "id": "f1", "action": "withdraw", "reason": "r" })).is_err());
        known[0].state = FindingState::Open;
        update(
            &mut known,
            json!({ "id": "f1", "action": "withdraw", "reason": "a guard exists" }),
        )
        .unwrap();
        assert_eq!(known[0].state, FindingState::Dismissed);
        assert!(known[0].reason.contains("a guard exists"));
        assert!(update(&mut known, json!({ "id": "f9", "action": "withdraw", "reason": "r" })).is_err());
    }
}
