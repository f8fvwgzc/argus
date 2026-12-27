//! `argus report`: the daemon's page as plain text (or JSON), to share in place
//! of copying the page by hand.
//!
//! Everything is read from the status JSON (`GET /argus/api/status`, or
//! `/lge/api/status` of a daemon from before the rename) as a
//! [`Value`], so the status of an older daemon, with fewer or differently named
//! fields, renders too: a missing field or section is left out (or shown as
//! "–" in a table cell), never as `null`, and unknown fields are ignored.
//! `--redact` rewrites the JSON before anything is rendered: task texts become
//! stable session labels, and paths become their last component.

use crate::ask::must_answer;
use crate::control::daemon::address;
use anyhow::{bail, Context, Result};
use argus_bench::ab::{DaemonApi, HttpDaemon};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

/// The key `--json` puts the compaction what-if under, next to the status fields.
pub const WHATIF_KEY: &str = "compact_whatif";

/// Shown for a value that is unknown or missing, as the page does.
const DASH: &str = "–";

/// Characters of a task shown in the sessions table.
const TASK_CHARS: usize = 60;

#[derive(clap::Args)]
pub struct ReportArgs {
    /// The address of the running daemon (`argus serve`). Default: where `argus daemon` looks for it,
    /// mostly http://127.0.0.1:8787.
    #[arg(long, env = "ARGUS_DAEMON")]
    pub url: Option<String>,
    /// Rows of the sessions table: the sessions with the most input tokens.
    #[arg(long, default_value_t = 25)]
    pub sessions: usize,
    /// Print the status JSON (pretty), with the compaction what-if under `compact_whatif`.
    #[arg(long)]
    pub json: bool,
    /// Make the report shareable: task texts become session labels and paths their last
    /// component. Numbers are kept.
    #[arg(long)]
    pub redact: bool,
    /// Write the report to this file instead of printing it.
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
}

/// What the text report shows.
pub struct Options {
    /// Rows of the sessions table.
    pub sessions: usize,
    /// The JSON was redacted: the top says so.
    pub redacted: bool,
}

/// What the report says about itself at the top.
pub struct Header {
    pub cli_version: String,
    pub url: String,
    pub local_time: String,
}

/// `argus report`: read the daemon's status (and its compaction what-if when it
/// has one), render it, and print it or write it to `--out`.
pub fn run(args: &ReportArgs) -> Result<()> {
    let daemon = HttpDaemon::new(&address(args.url.as_deref()))?;
    let base = daemon.base().to_string();
    must_answer(&base)?;
    let status_url = format!("{base}{}", daemon.api_path("status"));
    let mut status = daemon.status().with_context(|| {
        format!("cannot read the Argus status at {status_url}: `argus serve` must be running at {base}")
    })?;
    if !status.is_object() {
        bail!("{status_url} did not answer with Argus's status JSON: is `argus serve` running at {base}?");
    }
    // Only daemons of v0.0.6 and later have it; an error (404 on older ones) leaves it out.
    let mut whatif = daemon.get("compact-whatif").ok().filter(Value::is_object);
    if args.redact {
        let home = std::env::home_dir().map(|h| h.to_string_lossy().to_string());
        redact(&mut status, whatif.as_mut(), home.as_deref());
    }
    let text = if args.json {
        json_text(&status, whatif.as_ref(), args.redact)?
    } else {
        let header = Header {
            cli_version: env!("CARGO_PKG_VERSION").to_string(),
            url: if args.redact {
                shareable_url(&base)
            } else {
                base.clone()
            },
            local_time: local_time(now(), true),
        };
        let opts = Options {
            sessions: args.sessions,
            redacted: args.redact,
        };
        render(&status, whatif.as_ref(), &opts, &header)
    };
    match &args.out {
        Some(path) => {
            std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
            eprintln!("argus report: wrote {}", path.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

/// The status JSON, pretty, with the what-if under [`WHATIF_KEY`] when there
/// is one and `"redacted": true` after `--redact`.
pub fn json_text(status: &Value, whatif: Option<&Value>, redacted: bool) -> Result<String> {
    let mut v = status.clone();
    if let Value::Object(map) = &mut v {
        if let Some(w) = whatif {
            map.insert(WHATIF_KEY.to_string(), w.clone());
        }
        if redacted {
            map.insert("redacted".to_string(), Value::Bool(true));
        }
    }
    Ok(serde_json::to_string_pretty(&v)? + "\n")
}

// ---------------------------------------------------------------------------
// Reading values

/// The value at `ptr` (a JSON pointer such as `/saved/since`), unless it is missing or null.
fn at<'a>(v: &'a Value, ptr: &str) -> Option<&'a Value> {
    v.pointer(ptr).filter(|x| !x.is_null())
}

/// `new` when `v` has it, else `old`: a field renamed in 0.1.0 (`/proxy_breaks`,
/// formerly `/lge_breaks`), read from a daemon of either version.
fn renamed<'a>(v: &Value, new: &'a str, old: &'a str) -> &'a str {
    if at(v, new).is_some() {
        new
    } else {
        old
    }
}

fn float(v: &Value, ptr: &str) -> Option<f64> {
    at(v, ptr)?.as_f64()
}

fn int(v: &Value, ptr: &str) -> Option<i64> {
    let x = at(v, ptr)?;
    x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64))
}

fn text<'a>(v: &'a Value, ptr: &str) -> Option<&'a str> {
    at(v, ptr)?.as_str().filter(|s| !s.is_empty())
}

fn list<'a>(v: &'a Value, ptr: &str) -> Option<&'a [Value]> {
    at(v, ptr)?.as_array().map(Vec::as_slice)
}

fn flag(v: &Value, ptr: &str) -> bool {
    at(v, ptr).and_then(Value::as_bool).unwrap_or(false)
}

/// A number with thousands separators (a fraction is rounded), or `None`.
fn num(v: &Value, ptr: &str) -> Option<String> {
    let x = at(v, ptr)?;
    if let Some(i) = x.as_i64() {
        return Some(group(i));
    }
    x.as_f64().filter(|f| f.is_finite()).map(|f| group(f.round() as i64))
}

/// [`num`], or "–".
fn n(v: &Value, ptr: &str) -> String {
    num(v, ptr).unwrap_or_else(|| DASH.to_string())
}

/// `1234567` -> `1,234,567`.
fn group(i: i64) -> String {
    let digits = i.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if i < 0 {
        out.push('-');
    }
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `a` as a whole percentage of `b`, as the page's `pct`.
fn pct(a: Option<f64>, b: Option<f64>) -> String {
    match (a, b) {
        (Some(a), Some(b)) if b > 0.0 => format!("{}%", (100.0 * a / b).round() as i64),
        _ => DASH.to_string(),
    }
}

/// A share from 0 to 1 as a percentage with one decimal, as the page's `rate`.
fn rate(r: Option<f64>) -> String {
    r.map_or_else(|| DASH.to_string(), |r| format!("{:.1}%", 100.0 * r))
}

/// Bytes as the page's `size`: B, KB, MB, GB, TB.
fn size(bytes: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut b, mut i) = (bytes.max(0.0), 0);
    while b >= 1024.0 && i < units.len() - 1 {
        b /= 1024.0;
        i += 1;
    }
    match i {
        0 => format!("{b} {}", units[0]),
        _ if b < 10.0 => format!("{b:.1} {}", units[i]),
        _ => format!("{b:.0} {}", units[i]),
    }
}

/// Bytes in MB as the page's graphs table shows them.
fn mb(bytes: f64) -> String {
    let m = bytes / 1_048_576.0;
    if bytes >= 10_485_760.0 {
        format!("{m:.0} MB")
    } else {
        format!("{m:.1} MB")
    }
}

/// A unix time as local `YYYY-MM-DD HH:MM`, or "–" for none.
fn when(v: &Value, ptr: &str) -> String {
    match int(v, ptr) {
        Some(t) if t > 0 => local_time(t, false),
        _ => DASH.to_string(),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `YYYY-MM-DD HH:MM` in local time, with the UTC offset when `offset`.
pub(crate) fn local_time(unix: i64, offset: bool) -> String {
    let (y, mo, d, h, mi, off) = local_parts(unix);
    let mut s = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}");
    if offset {
        match off {
            Some(secs) => {
                let sign = if secs < 0 { '-' } else { '+' };
                let a = secs.unsigned_abs();
                let _ = write!(s, " {sign}{:02}:{:02}", a / 3600, a % 3600 / 60);
            }
            None => s.push_str(" UTC"),
        }
    }
    s
}

/// Year, month, day, hour, minute, and the offset from UTC in seconds.
#[cfg(unix)]
fn local_parts(unix: i64) -> (i64, i64, i64, i64, i64, Option<i64>) {
    let t = unix as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers
    // are valid for the call, and the result is checked before use.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !filled {
        return utc_parts(unix);
    }
    (
        i64::from(tm.tm_year) + 1900,
        i64::from(tm.tm_mon) + 1,
        i64::from(tm.tm_mday),
        i64::from(tm.tm_hour),
        i64::from(tm.tm_min),
        // `c_long`: 32 bits on some targets.
        Some(tm.tm_gmtoff as i64),
    )
}

#[cfg(not(unix))]
fn local_parts(unix: i64) -> (i64, i64, i64, i64, i64, Option<i64>) {
    utc_parts(unix)
}

/// The civil date and time in UTC; no offset known.
fn utc_parts(unix: i64) -> (i64, i64, i64, i64, i64, Option<i64>) {
    let z = unix.div_euclid(86_400) + 719_468;
    let secs = unix.rem_euclid(86_400);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, secs / 3600, secs % 3600 / 60, None)
}

/// A task as the page shows it: a mention Codex writes as `[$name](path)` or
/// `[@name](path)` shown by its label, and whitespace (newlines) collapsed.
fn clean_task(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match mention(tail) {
            Some((label, len)) => {
                out.push_str(label);
                rest = &tail[len..];
            }
            None => {
                out.push('[');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `[$label](target)` at the start of `t`: the label and the length of the whole.
fn mention(t: &str) -> Option<(&str, usize)> {
    let close = t.find(']')?;
    let label = &t[1..close];
    let sigil = label.starts_with('$') || label.starts_with('@');
    if !sigil || label.len() < 2 || label.contains('\n') {
        return None;
    }
    let after = t[close + 1..].strip_prefix('(')?;
    let end = after.find(')')?;
    let target = &after[..end];
    if target.is_empty() || target.contains('\n') {
        return None;
    }
    Some((label, close + 2 + end + 1))
}

/// At most `max` characters, with "…" when cut.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The sessions in the order of the table: most input tokens first; ties keep
/// the status's order (newest first). Redaction numbers the labels in it.
fn table_order(sessions: &[Value]) -> Vec<&Value> {
    let mut rows: Vec<&Value> = sessions.iter().collect();
    rows.sort_by(|a, b| {
        let input = |v: &Value| float(v, "/input_tokens").unwrap_or(0.0);
        input(b).total_cmp(&input(a))
    });
    rows
}

// ---------------------------------------------------------------------------
// Tables

/// A plain-text table: columns whose heading starts with `#` are right-aligned
/// (as on the page); each row can carry indented notes below it.
struct Table {
    head: Vec<String>,
    rows: Vec<(Vec<String>, Vec<String>)>,
}

impl Table {
    fn new(head: &[&str]) -> Table {
        Table {
            head: head.iter().map(|h| h.to_string()).collect(),
            rows: Vec::new(),
        }
    }

    fn row(&mut self, cells: Vec<String>) -> &mut Vec<String> {
        self.rows.push((cells, Vec::new()));
        &mut self.rows.last_mut().expect("just pushed").1
    }

    fn write(&self, o: &mut String, empty: &str) {
        if self.rows.is_empty() {
            if !empty.is_empty() {
                let _ = writeln!(o, "{empty}");
            }
            return;
        }
        let right: Vec<bool> = self.head.iter().map(|h| h.starts_with('#')).collect();
        let names: Vec<&str> = self.head.iter().map(|h| h.trim_start_matches('#')).collect();
        let mut widths: Vec<usize> = names.iter().map(|h| h.chars().count()).collect();
        for (cells, _) in &self.rows {
            for (w, c) in widths.iter_mut().zip(cells) {
                *w = (*w).max(c.chars().count());
            }
        }
        let line = |cells: &[&str]| -> String {
            let padded: Vec<String> = cells
                .iter()
                .zip(widths.iter().zip(&right))
                .map(|(c, (&w, &r))| if r { format!("{c:>w$}") } else { format!("{c:<w$}") })
                .collect();
            padded.join("  ").trim_end().to_string()
        };
        if names.iter().any(|h| !h.is_empty()) {
            let _ = writeln!(o, "{}", line(&names));
        }
        for (cells, notes) in &self.rows {
            let cells: Vec<&str> = cells.iter().map(String::as_str).collect();
            let _ = writeln!(o, "{}", line(&cells));
            for note in notes {
                let _ = writeln!(o, "    {note}");
            }
        }
    }
}

fn heading(o: &mut String, title: &str) {
    let _ = writeln!(o, "\n## {title}\n");
}

/// The parts that are there, joined with `sep`.
fn join(parts: impl IntoIterator<Item = Option<String>>, sep: &str) -> String {
    parts.into_iter().flatten().collect::<Vec<_>>().join(sep)
}

/// `"{number} {what}"` when the field is there.
fn clause(v: &Value, ptr: &str, what: &str) -> Option<String> {
    num(v, ptr).map(|n| format!("{n} {what}"))
}

// ---------------------------------------------------------------------------
// The report

/// The whole text report, sections in the page's order.
pub fn render(s: &Value, whatif: Option<&Value>, opts: &Options, h: &Header) -> String {
    let mut o = String::new();
    write_header(&mut o, s, opts, h);
    let proven = write_proof(&mut o, s);
    write_cards(&mut o, s);
    write_folders(&mut o, s);
    write_sessions(&mut o, s, whatif, opts);
    write_rules(&mut o, s);
    // A daemon from before `proof` has only the medians per session.
    if !proven {
        write_holdout(&mut o, s);
    }
    write_cache(&mut o, s);
    write_prefix(&mut o, s);
    write_modes(&mut o, s);
    write_settings(&mut o, s);
    o
}

fn write_header(o: &mut String, s: &Value, opts: &Options, h: &Header) {
    let _ = writeln!(o, "# Argus report");
    if opts.redacted {
        let _ = writeln!(
            o,
            "Redacted: task texts are replaced by session labels and paths by their last component; numbers are kept."
        );
    }
    let daemon = text(s, "/version").map_or_else(|| "unknown".to_string(), |v| format!("v{v}"));
    let _ = writeln!(
        o,
        "argus CLI v{} · daemon {daemon} · {} · {}",
        h.cli_version, h.url, h.local_time
    );
    let up = int(s, "/uptime_seconds").map(|secs| format!("up {} min", group(secs / 60)));
    let line = join(
        [
            text(s, "/version").map(|v| format!("v{v}")),
            text(s, "/listen").map(|l| format!("listening on {l}")),
            up,
        ],
        " · ",
    );
    if !line.is_empty() {
        let _ = writeln!(o, "{line}");
    }
    if let Some(e) = text(s, "/settings_error") {
        let _ = writeln!(o, "\nSettings error: {e}");
    }
}

/// The measures of a comparison: (metric id, label), in the page's order.
const PROOF_METRICS: [(&str, &str); 5] = [
    ("cost_per_message", "Cost per message"),
    ("cost_per_request", "Cost per request"),
    ("requests_per_message", "Requests per message"),
    ("output_tokens_per_request", "Tool output per request"),
    (REASONING_PER_MESSAGE, "Thinking per message"),
];
/// Compared since v0.5.0: the table of an older daemon has no row for it.
const REASONING_PER_MESSAGE: &str = "reasoning_per_message";

/// "Does Argus save?": the daemon's verdicts with their numbers, what Codex
/// thought, and the calculated saving. The verdicts are the daemon's own
/// sentences, so that the page, the app and this report say the same. False
/// when the daemon has none.
fn write_proof(o: &mut String, s: &Value) -> bool {
    let Some(p) = at(s, "/proof").filter(|p| at(p, "/argus").is_some_and(Value::is_object)) else {
        return false;
    };
    heading(o, "Does Argus save?");
    let days = n(p, "/window_days");
    if let Some(share) = float(s, "/settings/holdout_share") {
        let _ = writeln!(
            o,
            "Share held out: {share} (this part of the new conversations goes out without Argus's shortened outputs, packs and notes; the templates for your requests are used in both groups, or in neither when the prompt enhancer is off; what argus wrap shortens is short in both groups)."
        );
    }
    let _ = writeln!(
        o,
        "Conversations started in the last {days} days, each with its copies and sub-agents. Cost counts an input token from the cache as {}, any other as {} and an output token as {}; it is not money.",
        weight(p, "/weights/cached"),
        weight(p, "/weights/uncached"),
        weight(p, "/weights/output"),
    );
    write_verdict(o, "Argus", p, "/argus");
    let mut shown = vec![write_comparison(o, p, "/argus", "With Argus", "Held out")];
    if let Some(thinking) = text(p, "/thinking/text") {
        let _ = writeln!(o, "\nThinking: {thinking}");
    }
    let mode = |key: &str| text(s, key).map(test_mode);
    write_verdict(
        o,
        &named("Map after a compaction", mode("/settings/working_map")),
        p,
        "/working_map",
    );
    write_map(o, p);
    for (key, what) in [
        ("/batch_reads", "Read several things in one step"),
        ("/focus_line", "Focus line"),
    ] {
        if at(p, key).is_some() {
            write_verdict(o, &named(what, mode(&format!("/settings{key}"))), p, key);
            shown.push(write_comparison(o, p, key, "With the line", "Without it"));
        }
    }
    // Not in the proof: it is there for right answers, and no saving is claimed for it.
    if at(s, "/profile_notes").is_some() {
        let name = named("Where the time goes", mode("/settings/profile_notes"));
        write_verdict(o, &name, s, "/profile_notes");
    }
    for (key, what) in [
        ("/table_notes", "Tables that exist already"),
        ("/duplicate_notes", "Code that exists already"),
    ] {
        if at(s, key).is_some() {
            let name = named(what, mode(&format!("/settings{key}")));
            write_verdict(o, &name, s, key);
        }
    }
    let remarks = join(
        [
            (shown.contains(&Shown::Values) || shown.contains(&Shown::Differences)).then(|| {
                "Cost per request and tool output per request count only conversations with at least 10 requests.".to_string()
            }),
            shown.contains(&Shown::Values).then(|| {
                "Without a difference these values prove nothing: there are too few conversations.".to_string()
            }),
            shown.contains(&Shown::Differences).then(|| {
                "A difference compares conversations on the same model, so it is not exactly that of the two values beside it. An interval is meant for one look: if you look every day, it will exclude 0 by chance more often than 1 time in 20.".to_string()
            }),
        ],
        " ",
    );
    if !remarks.is_empty() {
        let _ = writeln!(o, "\n{remarks}");
    }
    write_calculated(o, p, &days);
    true
}

/// What the table of a comparison had to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// No number is known yet, so there is no table.
    Nothing,
    /// Typical values, but no difference.
    Values,
    Differences,
}

/// A price weight: 0.1, 1 or 8.
fn weight(v: &Value, ptr: &str) -> String {
    float(v, ptr).map_or_else(|| DASH.to_string(), |w| w.to_string())
}

/// What a test setting does now, in the page's words.
fn test_mode(word: &str) -> &str {
    match word {
        "off" => "off",
        "shadow" => "measured, not sent",
        "trial" => "test: half get it, by a coin",
        "on" => "on for all",
        other => other,
    }
}

fn named(test: &str, mode: Option<&str>) -> String {
    mode.map_or_else(|| test.to_string(), |m| format!("{test} ({m})"))
}

/// `name: headline`, and the detail below it.
fn write_verdict(o: &mut String, name: &str, p: &Value, key: &str) {
    let headline = text(p, &format!("{key}/headline")).unwrap_or("no result.");
    let _ = writeln!(o, "\n{name}: {headline}");
    if let Some(detail) = text(p, &format!("{key}/detail")) {
        let _ = writeln!(o, "{detail}");
    }
}

/// A change in percent, with its sign.
fn signed(percent: Option<f64>) -> String {
    percent.map_or_else(
        || DASH.to_string(),
        |p| match format!("{p:+.1}%").as_str() {
            "+0.0%" | "-0.0%" => "0.0%".to_string(),
            text => text.to_string(),
        },
    )
}

/// The typical conversation of both arms, and the difference with its interval.
/// Nothing while no number is known.
fn write_comparison(o: &mut String, p: &Value, key: &str, with: &str, without: &str) -> Shown {
    let Some(c) = at(p, key) else { return Shown::Nothing };
    let effects = list(c, "/effects").unwrap_or(&[]);
    let typical = |arm: &str, metric: &str| {
        let ptr = format!("/{arm}/typical/{metric}");
        match metric {
            // A few units: whole numbers would hide the difference.
            "requests_per_message" => float(c, &ptr).map(|v| format!("{v:.1}")),
            _ => num(c, &ptr),
        }
    };
    let with = format!("#{with} ({})", n(c, "/treated/families"));
    let without = format!("#{without} ({})", n(c, "/control/families"));
    let mut t = Table::new(&["Typical conversation", &with, &without, "#Difference (95% interval)"]);
    let mut known = false;
    for (metric, label) in PROOF_METRICS {
        let (a, b) = (typical("treated", metric), typical("control", metric));
        let effect = effects.iter().find(|e| text(e, "/metric") == Some(metric));
        let any = a.is_some() || b.is_some() || effect.is_some();
        if !any && metric == REASONING_PER_MESSAGE {
            continue;
        }
        known |= any;
        let dash = |v: Option<String>| v.unwrap_or_else(|| DASH.to_string());
        t.row(vec![
            label.to_string(),
            dash(a),
            dash(b),
            dash(effect.map(|e| {
                format!(
                    "{} ({} to {})",
                    signed(float(e, "/percent")),
                    signed(float(e, "/low")),
                    signed(float(e, "/high"))
                )
            })),
        ]);
    }
    if !known {
        return Shown::Nothing;
    }
    o.push('\n');
    t.write(o, "");
    let other = list(c, "/effects_other_weights").unwrap_or(&[]);
    let check = join(
        [("cost_per_message", "message"), ("cost_per_request", "request")].map(|(metric, of)| {
            let e = other.iter().find(|e| text(e, "/metric") == Some(metric))?;
            Some(format!("{} per {of}", signed(float(e, "/percent"))))
        }),
        ", ",
    );
    if !check.is_empty() {
        let _ = writeln!(o, "With other price weights: {check}.");
    }
    if effects.is_empty() {
        Shown::Values
    } else {
        Shown::Differences
    }
}

/// What Codex looks for again after a compaction; and, once the map is tested,
/// the same with and without it.
fn write_map(o: &mut String, p: &Value) {
    let Some(m) = at(p, "/working_map") else { return };
    let one = |v: Option<f64>| {
        v.map_or_else(
            || DASH.to_string(),
            |v| match format!("{v:.1}").as_str() {
                "-0.0" => "0.0".to_string(),
                text => text.to_string(),
            },
        )
    };
    let mut t = Table::new(&["Per compaction", "#Calls", "#Tokens"]);
    if at(m, "/per_compaction").is_some() {
        for (label, key) in [
            ("Known files read again", "again"),
            ("Searches and lists of paths", "search"),
        ] {
            t.row(vec![
                label.to_string(),
                one(float(m, &format!("/per_compaction/{key}_calls"))),
                n(m, &format!("/per_compaction/{key}_tokens")),
            ]);
        }
    }
    if at(m, "/trial").is_some() {
        for (label, arm) in [("Both, with the map", "with"), ("Both, without it", "without")] {
            t.row(vec![
                format!("{label} ({})", n(m, &format!("/trial/{arm}/windows"))),
                one(float(m, &format!("/trial/{arm}/find_calls"))),
                n(m, &format!("/trial/{arm}/find_tokens")),
            ]);
        }
        let effects = list(m, "/trial/effects").unwrap_or(&[]);
        let effect = |metric: &str| effects.iter().find(|e| text(e, "/metric") == Some(metric));
        let cell = |[difference, low, high]: [String; 3]| format!("{difference} ({low} to {high})");
        let tokens = |e: &Value| cell(["/difference", "/low", "/high"].map(|ptr| n(e, ptr)));
        if let (Some(calls), Some(found)) = (effect("find_calls"), effect("find_tokens")) {
            let calls = ["/difference", "/low", "/high"].map(|ptr| one(float(calls, ptr)));
            t.row(vec![
                "Difference (95% interval)".to_string(),
                cell(calls),
                tokens(found),
            ]);
        }
        // The first decides the verdict: the map pays for itself only when it is below 0.
        for (label, metric) in [
            ("The map's own tokens counted", "net_tokens"),
            ("Difference in thinking", "reasoning_tokens"),
        ] {
            if let Some(found) = effect(metric) {
                t.row(vec![label.to_string(), DASH.to_string(), tokens(found)]);
            }
        }
    }
    if !t.rows.is_empty() {
        o.push('\n');
        t.write(o, "");
    }
}

/// The saving worked out from the tokens Argus removed and added, and what that
/// calculation leaves out. Conversations of an older version do not count what the
/// templates for typed requests added: as long as there is one, it says so in the
/// daemon's words, and never "nothing".
fn write_calculated(o: &mut String, p: &Value, days: &str) {
    let Some(c) = at(p, "/calculated") else { return };
    let some = |keys: &[&str]| keys.iter().any(|ptr| int(c, ptr).unwrap_or(0) != 0);
    let counted = flag(c, "/prompts_counted");
    let note = match c.get("prompts_note").and_then(Value::as_str) {
        Some("") => String::new(),
        Some(note) => format!(" {note}"),
        None if counted => String::new(),
        None => " The templates for your requests are not counted: they add tokens too.".to_string(),
    };
    if !some(&["/removed_once", "/removed_later", "/added_once", "/added_later"]) {
        let _ = match (counted && note.is_empty(), float(c, "/cost")) {
            (false, Some(0.0)) => writeln!(o, "\nCalculated: no conversation to count in the last {days} days."),
            (true, _) => writeln!(
                o,
                "\nCalculated: Argus removed and added nothing in the last {days} days."
            ),
            (false, _) => writeln!(
                o,
                "\nCalculated: Argus shortened no output and added no pack or note in the last {days} days.{note}"
            ),
        };
        return;
    }
    let part = |x: f64| format!("{:.1}% {}", (100.0 * x).abs(), if x < 0.0 { "more" } else { "less" });
    let share = float(c, "/share").map_or_else(String::new, |share| {
        let all = float(c, "/share_of_all")
            .map(|all| format!(", {} with the held-out ones counted", part(all)))
            .unwrap_or_default();
        format!(
            " That comes to about {} cost for the conversations it worked on{all}.",
            part(share)
        )
    });
    let _ = writeln!(
        o,
        "\nCalculated, not measured, for the last {days} days: Argus removed {} tokens (and kept {} out of later requests) and added {}.{share}{note} It does not see cold caches, compactions (a shorter history fills up again to Codex's compaction limit, so the real saving can be smaller) or Codex working in another way because of Argus.",
        n(c, "/removed_once"),
        n(c, "/removed_later"),
        added_words(c, counted),
    );
}

/// What Argus added, with the part of the templates for typed requests in it.
fn added_words(c: &Value, counted: bool) -> String {
    let (once, later) = (n(c, "/added_once"), n(c, "/added_later"));
    let part = |ptr: &str| int(c, ptr).unwrap_or(0);
    match (part("/prompts_once"), part("/prompts_later")) {
        _ if !counted => format!("{once} (sent again {later})"),
        (0, 0) => format!("{once} (sent again {later}), none of it by the templates for your requests"),
        (a, b) if a >= 0 && b >= 0 => format!(
            "{once}, of which {} by the templates for your requests (sent again {later}, of which {})",
            group(a),
            group(b)
        ),
        // A template can also make a message shorter.
        (a, b) => format!(
            "{once} (sent again {later}); the templates for your requests are counted in it and took {} away (later {})",
            group(-a),
            group(-b)
        ),
    }
}

fn write_cards(o: &mut String, s: &Value) {
    let mut t = Table::new(&["", "#", ""]);
    if let Some(modes) = list(s, "/modes") {
        let none = Value::Object(Map::new());
        let p = modes
            .iter()
            .find(|m| text(m, "/mode") == Some("proxy"))
            .unwrap_or(&none);
        let zero = |ptr: &str| num(p, ptr).unwrap_or_else(|| "0".to_string());
        t.row(vec![
            "Sessions".into(),
            zero("/sessions"),
            "all stored; background and argus ab runs apart".into(),
        ]);
        t.row(vec![
            "Input tokens".into(),
            zero("/input_tokens"),
            format!(
                "cached {}",
                pct(float(p, "/cached_input_tokens"), float(p, "/input_tokens"))
            ),
        ]);
        t.row(vec![
            "Output tokens".into(),
            zero("/output_tokens"),
            format!(
                "{} of them for thinking ({})",
                zero("/reasoning_tokens"),
                thinking_share(p)
            ),
        ]);
    }
    if let Some(sv) = at(s, "/saved") {
        let since = int(sv, "/since")
            .filter(|t| *t > 0)
            .map(|t| format!(" at {}", local_time(t, false)))
            .unwrap_or_default();
        let before = float(sv, "/tokens_before");
        let removed = before.zip(float(sv, "/tokens_after")).map(|(b, a)| b - a);
        t.row(vec![
            "Removed from tool output".into(),
            removed.map_or_else(|| DASH.to_string(), |r| group(r as i64)),
            format!(
                "{} outputs, {} smaller; since the daemon started{since}, each change counted once",
                n(sv, "/outputs_shortened"),
                pct(removed, before)
            ),
        ]);
        t.row(vec![
            "Graph context added".into(),
            n(sv, "/context_tokens"),
            format!(
                "{} packs; since the daemon started{since}, each pack counted once",
                n(sv, "/contexts_added")
            ),
        ]);
    }
    if let Some(w) = at(s, "/wrapped").filter(|w| int(w, "/commands").unwrap_or(0) > 0) {
        let before = float(w, "/tokens_before");
        let kept = before.zip(float(w, "/tokens_after")).map(|(b, a)| b - a);
        t.row(vec![
            "Shortened before Codex".into(),
            kept.map_or_else(|| DASH.to_string(), |k| group(k as i64)),
            format!(
                "{} outputs, {} smaller, by argus wrap; all stored sessions, each output counted once, at most as much of it as Codex would have shown; whole output opened {} times",
                n(w, "/commands"),
                pct(kept, before),
                n(w, "/opened")
            ),
        ]);
    }
    if let Some(an) = at(s, "/annuity") {
        t.row(vec![
            "Kept out of requests".into(),
            n(an, "/removed_tokens_sent"),
            "all stored sessions, on every answered request that carried the change".into(),
        ]);
        t.row(vec![
            "Added to requests".into(),
            n(an, "/added_tokens_sent"),
            "packs, notes, briefs and (in newer records) the templates for your requests; all stored sessions that were not held out, on every answered request that carried them".into(),
        ]);
    }
    if !t.rows.is_empty() {
        heading(o, "Cards");
        t.write(o, "");
    }
}

fn write_folders(o: &mut String, s: &Value) {
    let repos = list(s, "/repos");
    let graphs = at(s, "/graphs");
    if repos.is_none() && graphs.is_none() {
        return;
    }
    heading(o, "Folders in the graph");
    if let Some(repos) = repos {
        let mut t = Table::new(&["Folder", "State", "#Files", "#Symbols", "#Facts"]);
        for r in repos {
            let name = text(r, "/name").or_else(|| text(r, "/root")).unwrap_or(DASH);
            let state = text(r, "/state").unwrap_or(DASH);
            let notes = t.row(vec![
                name.to_string(),
                state.to_string(),
                n(r, "/files"),
                n(r, "/symbols"),
                n(r, "/memories"),
            ]);
            if let Some(root) = text(r, "/root").filter(|root| *root != name) {
                notes.push(root.to_string());
            }
            if let Some(detail) = text(r, "/detail") {
                notes.push(format!("{state}: {}", one_line(detail)));
            }
            if let Some(secs) = float(r, "/index_seconds") {
                notes.push(format!("last index {secs:.1} s"));
            }
            notes.extend(bulky(r));
        }
        t.write(
            o,
            "No folder yet. Add one on the page, or start Codex in a git repository.",
        );
    }
    if let Some(gr) = graphs {
        let rows = list(gr, "/graphs").unwrap_or(&[]);
        let _ = writeln!(
            o,
            "\nGraphs on disk: {}, {}; {} for folders not in the list, {}.",
            group(rows.len() as i64),
            mb(float(gr, "/total_bytes").unwrap_or(0.0)),
            n(gr, "/unlisted"),
            mb(float(gr, "/unlisted_bytes").unwrap_or(0.0)),
        );
        let mut t = Table::new(&["Graph folder", "Built for", "#Size", "State"]);
        for g in rows {
            let state = if flag(g, "/listed") {
                "listed"
            } else if at(g, "/exists").and_then(Value::as_bool) == Some(false) {
                "not listed, folder no longer exists"
            } else {
                "not listed"
            };
            t.row(vec![
                text(g, "/dir").or_else(|| text(g, "/path")).unwrap_or(DASH).to_string(),
                text(g, "/root")
                    .unwrap_or("unknown (built before Argus recorded it)")
                    .to_string(),
                mb(float(g, "/bytes").unwrap_or(0.0)),
                state.to_string(),
            ]);
        }
        if !rows.is_empty() {
            o.push('\n');
        }
        t.write(o, "");
    }
}

/// The page's warnings on folders searches would read, at most five and a count.
fn bulky(r: &Value) -> Vec<String> {
    let list = list(r, "/bulky").unwrap_or(&[]);
    let mut out: Vec<String> = list
        .iter()
        .take(5)
        .map(|d| {
            let file = text(d, "/ignore_file")
                .map(str::to_string)
                .or_else(|| text(r, "/root").map(|root| format!("{root}/.gitignore")))
                .unwrap_or_else(|| ".gitignore".to_string());
            let mut line = format!(
                "Searches would read {}/ ({}, {} files)",
                text(d, "/path").unwrap_or(DASH),
                size(float(d, "/bytes").unwrap_or(0.0)),
                n(d, "/files"),
            );
            if let Some(reason) = text(d, "/reason") {
                let _ = write!(line, ": {reason}");
            }
            if let Some(ignore) = text(d, "/ignore_line") {
                let _ = write!(line, ". Add {ignore} to {file}");
            }
            line
        })
        .collect();
    if list.len() > 5 {
        out.push(format!("and {} more such folders", list.len() - 5));
    }
    out
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A session's name as the page shows it: its task, else `fallback`.
fn task_of(v: &Value, fallback: &str) -> String {
    let t = text(v, "/task").map(clean_task).unwrap_or_default();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

fn write_sessions(o: &mut String, s: &Value, whatif: Option<&Value>, opts: &Options) {
    let Some(sessions) = list(s, "/sessions") else {
        // An older daemon without the table may still have the rest.
        write_long(o, s);
        write_whatif(o, s, whatif);
        write_packs(o, s);
        write_background(o, s);
        return;
    };
    heading(o, "Sessions through the proxy");
    let rows = table_order(sessions);
    let shown = rows.len().min(opts.sessions);
    let mut t = Table::new(&[
        "Task",
        "#Requests",
        "#Input / request",
        "#Input",
        "#Cached",
        "#Output",
        "#Thinking",
        "#Kept out (all requests)",
        "#Added",
        "#Net",
        "#Net share",
    ]);
    for x in rows.iter().take(shown) {
        let mut task = task_of(x, "(no typed message)");
        if let Some(bg) = text(x, "/background") {
            task = format!("[background: {bg}] {task}");
        }
        let notes = t.row(vec![
            cut(&task, TASK_CHARS),
            n(x, "/requests"),
            n(x, "/mean_input_tokens"),
            n(x, "/input_tokens"),
            pct(float(x, "/cached_input_tokens"), float(x, "/input_tokens")),
            n(x, "/output_tokens"),
            format!("{} ({})", n(x, "/reasoning_tokens"), thinking_share(x)),
            n(x, "/removed_tokens_sent"),
            n(x, "/added_tokens_sent"),
            n(x, "/net_tokens"),
            rate(float(x, "/net_share")),
        ]);
        let detail = session_detail(x);
        if !detail.is_empty() {
            notes.push(detail);
        }
    }
    t.write(o, "No session has gone through the proxy yet.");
    if !rows.is_empty() {
        let _ = writeln!(
            o,
            "{} of {} sessions left out (the {} with the most input are shown; --sessions N to change).",
            group((rows.len() - shown) as i64),
            group(rows.len() as i64),
            group(shown as i64),
        );
    }
    write_long(o, s);
    write_whatif(o, s, whatif);
    write_packs(o, s);
    write_background(o, s);
}

/// Which part of the output was thinking.
fn thinking_share(x: &Value) -> String {
    pct(float(x, "/reasoning_tokens"), float(x, "/output_tokens"))
}

/// The line under a session's task: model, folder, router, arm, thinking that OpenAI
/// left out, packs.
fn session_detail(x: &Value) -> String {
    let router = text(x, "/recommended_level").map(|l| {
        let applied = if text(x, "/applied_level").is_some() {
            " (applied)"
        } else {
            ""
        };
        format!("router: {l}{applied}")
    });
    // At a new turn it is normal: some models never use the thinking of an earlier turn.
    let withheld = int(x, "/withheld_reasoning/items").unwrap_or(0)
        - int(x, "/withheld_reasoning/reasons/turn_boundary").unwrap_or(0);
    let withheld = (withheld > 0).then(|| {
        let times = if withheld == 1 { "time" } else { "times" };
        format!("OpenAI left out earlier thinking {} {times}", group(withheld))
    });
    let packs = [
        "/packs_added",
        "/packs_known",
        "/packs_over_budget",
        "/packs_too_large",
        "/packs_retired",
    ]
    .iter()
    .any(|p| int(x, p).unwrap_or(0) != 0)
    .then(|| {
        format!(
            "packs: {}",
            join(
                [
                    clause(x, "/packs_added", "added"),
                    clause(x, "/packs_known", "already known"),
                    clause(x, "/packs_over_budget", "no room"),
                    clause(x, "/packs_too_large", "too large"),
                    clause(x, "/packs_retired", "retired after a rewrite of the history"),
                ],
                ", "
            )
        )
    });
    join(
        [
            text(x, "/model").map(str::to_string),
            text(x, "/repo").map(|r| r.rsplit(['/', '\\']).next().unwrap_or(r).to_string()),
            router,
            (text(x, "/mode") == Some("proxy-holdout")).then(|| "held out".to_string()),
            text(x, "/ab_arm").map(|a| format!("argus ab arm {a}")),
            withheld,
            packs,
        ],
        " · ",
    )
}

fn write_long(o: &mut String, s: &Value) {
    let long = list(s, "/long_sessions/sessions").unwrap_or(&[]);
    if long.is_empty() {
        return;
    }
    let _ = writeln!(o, "\nLong sessions:");
    for l in long {
        let fallback = text(l, "/id").unwrap_or(DASH);
        let mut line = format!(
            "- {}: {} requests, {} input tokens each on average",
            task_of(l, fallback),
            n(l, "/requests"),
            n(l, "/mean_input_tokens"),
        );
        if at(l, "/finished_at").is_some() {
            let _ = write!(line, ", last request {}", when(l, "/finished_at"));
        }
        let _ = writeln!(o, "{line}");
    }
    if let Some(note) = text(s, "/long_sessions/note") {
        let _ = writeln!(o, "{note}");
    }
}

/// The summary of the compaction what-if, as the page's box under the long sessions.
fn write_whatif(o: &mut String, s: &Value, whatif: Option<&Value>) {
    let Some(w) = whatif else { return };
    let _ = writeln!(
        o,
        "\nWhat if Codex compacted sooner? (an estimate, read from Codex's own session files)"
    );
    let analyses = list(w, "/sessions").unwrap_or(&[]);
    if analyses.is_empty() {
        let read = num(w, "/rollouts_read")
            .map(|r| format!(" ({r} session files read)"))
            .unwrap_or_default();
        let _ = writeln!(
            o,
            "No long session in Codex's session files of the last {} days{read}.",
            n(w, "/days")
        );
        return;
    }
    let stored = list(s, "/sessions").unwrap_or(&[]);
    for a in analyses {
        let id = text(a, "/session_id").unwrap_or(DASH);
        let name = match stored.iter().find(|x| text(x, "/id") == Some(id)) {
            Some(known) => task_of(known, id),
            // A redacted id is a label already.
            None if id.contains(' ') => id.to_string(),
            None => format!(
                "session {} (not matched to a stored session)",
                id.chars().take(8).collect::<String>()
            ),
        };
        let about = join(
            [
                clause(a, "/work_requests", "requests"),
                num(a, "/limit").map(|l| format!("limit {l}")),
                text(a, "/limit_source").map(str::to_string),
                text(a, "/confidence").map(|c| format!("confidence {c}")),
            ],
            ", ",
        );
        let _ = writeln!(o, "- {name} ({about})");
        let model_compactions = int(a, "/model_run/compactions").unwrap_or(0);
        for c in list(a, "/candidates").unwrap_or(&[]) {
            let Some(limit) = num(c, "/limit") else { continue };
            let session_limit = list(c, "/flags")
                .unwrap_or(&[])
                .iter()
                .any(|f| f.as_str() == Some("session limit"));
            if session_limit {
                continue;
            }
            let line = if flag(c, "/thrash") {
                format!("At {limit}: Codex would compact every few requests; no saving is shown.")
            } else if let Some(d) = float(c, "/delta_pct") {
                let more = int(c, "/run/compactions").unwrap_or(0) - model_compactions;
                format!(
                    "At {limit}: about {:.0}% {} weighted input cost, {} more compactions, Codex works from a summary after each.",
                    d.abs(),
                    if d <= 0.0 { "less" } else { "more" },
                    group(more)
                )
            } else {
                format!("At {limit}: no estimate.")
            };
            let _ = writeln!(o, "    {line}");
        }
        if let Some(e) = float(a, "/error_pct/cost") {
            let _ = writeln!(
                o,
                "    The model at the current limit is off by {e:.1}% from your measured totals."
            );
        }
    }
    let caveats: Vec<&str> = list(w, "/caveats")
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !caveats.is_empty() {
        let _ = writeln!(o, "{}", caveats.join(" "));
    }
}

fn write_packs(o: &mut String, s: &Value) {
    if let Some(pk) = at(s, "/packs") {
        let mut parts = Vec::new();
        let decided = join(
            [
                clause(pk, "/added", "added"),
                clause(pk, "/known", "not added as already known"),
                clause(pk, "/over_budget", "not added: no room left in the conversation budget"),
                clause(
                    pk,
                    "/too_large",
                    "not added: larger than a follow-up pack may be (600 tokens)",
                ),
                clause(
                    pk,
                    "/retired",
                    "retired after the history was rewritten (compaction, edit, rollback)",
                ),
            ],
            ", ",
        );
        if !decided.is_empty() {
            parts.push(format!("Packs (sessions not held out): {decided}."));
        }
        if let Some(sent) = num(pk, "/tokens_sent") {
            let since = if at(pk, "/since").is_some() {
                format!(" since {}", when(pk, "/since"))
            } else {
                String::new()
            };
            let of_them = join(
                [
                    clause(
                        pk,
                        "/tokens_sent_uncounted",
                        "in sessions whose records count no pack (recorded before v0.0.2)",
                    ),
                    clause(pk, "/tokens_sent_background", "in Codex's background sessions"),
                ],
                ", ",
            );
            let of_them = if of_them.is_empty() {
                String::new()
            } else {
                format!("; of them {of_them}")
            };
            parts.push(format!(
                "{sent} tokens of packs, notes and (in newer records) templates for your requests sent over all requests{since}{of_them}."
            ));
        }
        if let Some(w) = num(pk, "/holdout_would_add") {
            parts.push(format!("Held-out sessions would have added {w}."));
        }
        if let Some(g) = num(pk, "/no_graph") {
            parts.push(format!(
                "{g} typed messages were first seen while their folder had no graph yet."
            ));
        }
        if let Some(l) = num(pk, "/at_limit") {
            let gone = int(pk, "/at_limit_live_would_add")
                .filter(|x| *x > 0)
                .map(|x| {
                    format!(
                        ", {} of them only because Argus before v0.5.0 also counted packs that a compaction had taken away",
                        group(x)
                    )
                })
                .unwrap_or_default();
            parts.push(format!(
                "{l} typed messages with a strong starting point got no pack because 6 packs stood in their conversation already{gone}."
            ));
        }
        if !parts.is_empty() {
            let _ = writeln!(o, "\n{}", parts.join(" "));
        }
    }
    if let Some(us) = at(s, "/unread_scripts") {
        let any = int(us, "/outputs").unwrap_or(0) != 0 || int(us, "/tool_output_tokens").unwrap_or(0) != 0;
        if any {
            let share = float(us, "/share").map_or_else(|| DASH.to_string(), |x| format!("{:.1}%", x * 100.0));
            let _ = writeln!(
                o,
                "\nScripts Argus could not read: {} outputs, {} tokens ({share} of tool output; outputs of 400 tokens or more, counted once each). A count, nothing was changed.",
                n(us, "/outputs"),
                n(us, "/tokens"),
            );
        } else {
            let _ = writeln!(
                o,
                "\nScripts Argus could not read: none counted yet (outputs of 400 tokens or more, counted once each)."
            );
        }
    }
}

fn write_background(o: &mut String, s: &Value) {
    let Some(rows) = list(s, "/background") else { return };
    let _ = writeln!(
        o,
        "\nCodex's background requests (approval reviews, reviews, titles, recaps, memory, an app's own prompts):"
    );
    let mut t = Table::new(&[
        "Label",
        "#Sessions",
        "#Requests",
        "#Input tokens of these requests",
        "#Cached",
        "#Uncached",
        "#Removed by Argus",
        "#Input tokens of its sessions",
    ]);
    for b in rows {
        let counted = int(b, "/input_counted_requests").unwrap_or(0);
        let input = if counted == 0 {
            DASH.to_string()
        } else {
            let missing = int(b, "/requests").unwrap_or(0) - counted;
            let mut cell = n(b, "/request_input_tokens");
            if missing > 0 {
                let _ = write!(cell, " + {} requests not counted (before v0.0.5)", group(missing));
            }
            cell
        };
        let (cached, uncached) = if at(b, "/cached_tokens").is_none() {
            (DASH.to_string(), DASH.to_string())
        } else {
            let mut cell = n(b, "/cached_tokens");
            let basis = float(b, "/cached_basis_tokens").unwrap_or(0.0);
            let input = float(b, "/request_input_tokens").unwrap_or(0.0);
            if basis < input {
                let _ = write!(
                    cell,
                    " over {} of {} input tokens",
                    n(b, "/cached_basis_tokens"),
                    n(b, "/request_input_tokens")
                );
            }
            (cell, n(b, "/uncached_tokens"))
        };
        let sessions_input = if at(b, "/sessions").is_none() {
            DASH.to_string()
        } else {
            n(b, "/input_tokens")
        };
        t.row(vec![
            text(b, "/label").unwrap_or(DASH).to_string(),
            n(b, "/sessions"),
            n(b, "/requests"),
            input,
            cached,
            uncached,
            n(b, "/removed_tokens"),
            sessions_input,
        ]);
    }
    t.write(o, "No background request yet.");
    write_guardian(o, s);
}

fn write_guardian(o: &mut String, s: &Value) {
    let Some(gd) = at(s, "/guardian") else { return };
    if int(gd, "/threads").unwrap_or(0) == 0 {
        return;
    }
    let without = int(gd, "/threads_without_parent")
        .filter(|x| *x > 0)
        .map(|x| format!(" ({} threads recorded without a parent)", group(x)))
        .unwrap_or_default();
    let per_parent = float(gd, "/requests_per_parent")
        .map(|x| format!(" ({x:.1} per parent)"))
        .unwrap_or_default();
    let split = |k: &str| -> String {
        // A daemon from before the rename names the proxy's bucket `lge_...`.
        let b = gd
            .pointer(&format!("/splits/{k}"))
            .or_else(|| gd.pointer(&format!("/splits/{}", k.replacen("proxy_", "lge_", 1))))
            .filter(|b| !b.is_null());
        b.map_or_else(
            || "0".to_string(),
            |b| format!("{} requests, {} tokens", n(b, "/requests"), n(b, "/shareable_uncached")),
        )
    };
    let _ = writeln!(
        o,
        "\nGuardian: {} threads for {} parent threads{without}, {} requests{per_parent}; {} threads had a single request ({} of the threads' input). \
         Common prefix with the previous request of the same parent (a measurement): {} requests had a previous sibling, {} of them shared 1,024 tokens or more; \
         at most {} tokens (about {} weighted) were shared with the previous request and yet not cached (an upper bound). \
         By cause: overlapped {}; gap over 300 s {}; key the same {}, key different {}; Argus changed bytes {}; same thread {}, new thread {}.",
        n(gd, "/threads"),
        n(gd, "/parents"),
        n(gd, "/requests"),
        n(gd, "/single_request_threads"),
        pct(float(gd, "/single_request_input_tokens"), float(gd, "/thread_input_tokens")),
        n(gd, "/with_previous"),
        n(gd, "/long_prefix"),
        n(gd, "/shareable_uncached"),
        n(gd, "/shareable_uncached_weighted"),
        split("overlapped"),
        split("gap_over_300s"),
        split("key_same"),
        split("key_different"),
        split("proxy_changed_bytes"),
        split("same_thread"),
        split("new_thread"),
    );
}

fn write_rules(o: &mut String, s: &Value) {
    let rules = list(s, "/rules");
    let cohorts = list(s, "/cohorts");
    if rules.is_none() && cohorts.is_none() {
        return;
    }
    heading(o, "Rules");
    if let Some(th) = at(s, "/thresholds") {
        let _ = writeln!(
            o,
            "Each rule runs off, in shadow (what it would save is counted) or on. A lossy rule whose outputs are recovered more than {} of the time over at least {} judged outputs moves to shadow by itself; below {} it is healthy. Counts are over the stored sessions of the last {} days.\n",
            rate(float(th, "/demote_above")),
            n(th, "/min_judged"),
            rate(float(th, "/healthy_below")),
            n(th, "/window_days"),
        );
    }
    if let Some(rules) = rules {
        let mut t = Table::new(&[
            "Rule",
            "Mode",
            "#Outputs",
            "#Tokens before",
            "#After",
            "#Shadow would save",
            "#Recovered",
            "#Judged",
            "Status",
        ]);
        for r in rules {
            let kind = text(r, "/kind").unwrap_or("");
            let mut mode = text(r, "/mode").unwrap_or(DASH).to_string();
            if kind == "measure_only" && mode == "on" {
                mode = "shadow".to_string();
            }
            let status = if let Some(why) = text(r, "/demoted") {
                format!("in shadow: {why}")
            } else if flag(r, "/healthy") {
                "healthy".to_string()
            } else if kind == "lossy" && int(r, "/stats/judged").unwrap_or(0) > 0 {
                "judging".to_string()
            } else {
                String::new()
            };
            let shadow = float(r, "/stats/shadow_tokens_before")
                .map(|b| group((b - float(r, "/stats/shadow_tokens_after").unwrap_or(0.0)) as i64))
                .unwrap_or_else(|| DASH.to_string());
            let id = text(r, "/id").unwrap_or(DASH);
            let rule = if kind.is_empty() {
                id.to_string()
            } else {
                format!("{id} ({})", kind.replace('_', " "))
            };
            t.row(vec![
                rule,
                mode,
                n(r, "/stats/items"),
                n(r, "/stats/tokens_before"),
                n(r, "/stats/tokens_after"),
                shadow,
                rate(float(r, "/rate")),
                n(r, "/stats/judged"),
                status,
            ]);
        }
        t.write(o, "No rule data yet.");
    }
    if let Some(cohorts) = cohorts {
        let _ = writeln!(o, "\nSkeletons of first reads, by language and size (measured):");
        let mut t = Table::new(&["Language and size", "#Reads", "#Would save", "#Patched within 5 calls"]);
        for c in cohorts {
            t.row(vec![
                text(c, "/cohort").unwrap_or(DASH).to_string(),
                n(c, "/reads"),
                n(c, "/would_save_tokens"),
                n(c, "/patched_within_5"),
            ]);
        }
        t.write(o, "No first read of an indexed file of 16 KB or more yet.");
    }
}

fn write_holdout(o: &mut String, s: &Value) {
    let Some(h) = at(s, "/holdout").filter(|h| h.is_object()) else {
        return;
    };
    heading(o, "Holdout");
    if let Some(share) = float(s, "/settings/holdout_share").or_else(|| float(h, "/share")) {
        let _ = writeln!(o, "Share held out (every rule in shadow, no pack added): {share}\n");
    }
    const METRICS: [(&str, &str); 7] = [
        ("input_tokens", "Input / session"),
        ("cached_input_tokens", "Cached"),
        ("uncached_input_tokens", "Uncached"),
        ("output_tokens", "Output"),
        ("reasoning_tokens", "Reasoning"),
        ("requests", "Requests"),
        ("removed_tokens_sent", "Kept out by Argus"),
    ];
    let diffs: HashMap<&str, &Value> = list(h, "/differences")
        .unwrap_or(&[])
        .iter()
        .filter_map(|d| Some((text(d, "/metric")?, d)))
        .collect();
    // The headings carry the session count of each arm.
    let proxy_head = format!("#Through Argus ({})", n(h, "/proxy/sessions"));
    let held_head = format!("#Held out ({})", n(h, "/holdout/sessions"));
    let mut t = Table::new(&[
        "Median per session",
        &proxy_head,
        &held_head,
        "#Difference (95% interval)",
    ]);
    for (key, label) in METRICS {
        let diff = diffs.get(key).map_or_else(
            || DASH.to_string(),
            |d| format!("{} ({} to {})", n(d, "/difference"), n(d, "/low"), n(d, "/high")),
        );
        t.row(vec![
            label.to_string(),
            n(h, &format!("/proxy/medians/{key}")),
            n(h, &format!("/holdout/medians/{key}")),
            diff,
        ]);
    }
    t.write(o, "");
    let note = join(
        [
            text(h, "/note").map(|x| format!("{x}: each arm needs 30 sessions of the last 30 days.")),
            text(h, "/left_out_note").map(|x| {
                format!("{x}. The arms measure the rules, the packs and, with router_apply on, the effort together, not the prompt enhancer, which both have or neither has.")
            }),
        ],
        " ",
    );
    if !note.is_empty() {
        let _ = writeln!(o, "{note}");
    }
}

fn write_cache(o: &mut String, s: &Value) {
    let monitor = at(s, "/monitor");
    let conversations = list(s, "/prefix/conversations");
    if monitor.is_none() && conversations.is_none() {
        return;
    }
    heading(o, "Prompt cache");
    if let Some(m) = monitor {
        let mut t = Table::new(&["", "#"]);
        for (label, ptr) in [
            ("Breaks caused by Argus", renamed(m, "/proxy_breaks", "/lge_breaks")),
            ("Client breaks", "/client_breaks"),
            ("Cold restarts", "/cold_restarts"),
            ("Tokens not cached after them", "/cold_tokens"),
            ("Requests sent again", "/raw_retries"),
        ] {
            if let Some(v) = num(m, ptr) {
                t.row(vec![label.to_string(), v]);
            }
        }
        t.write(o, "");
        o.push('\n');
        write_causes(o, m);
        write_copies(o, m);
    }
    if let Some(conversations) = conversations {
        let mut t = Table::new(&["Session", "#Argus breaks", "#Client breaks", "#Cold restarts"]);
        let breaks = |c: &Value| renamed(c, "/proxy_breaks", "/lge_breaks");
        let broke = |c: &Value| {
            [breaks(c), "/client_breaks", "/cold_restarts"]
                .iter()
                .any(|p| int(c, p).unwrap_or(0) != 0)
        };
        for c in conversations.iter().filter(|c| broke(c)) {
            let fallback = text(c, "/id").unwrap_or(DASH);
            let notes = t.row(vec![
                cut(&task_of(c, fallback), TASK_CHARS),
                n(c, breaks(c)),
                n(c, "/client_breaks"),
                n(c, "/cold_restarts"),
            ]);
            if let Some(causes) = top_causes(c) {
                notes.push(causes);
            }
            if int(c, breaks(c)).unwrap_or(0) > 0 {
                notes.push(format!(
                    "Argus changed item {}: a bug, please report it",
                    n(c, renamed(c, "/first_proxy_break_item", "/first_lge_break_item"))
                ));
            }
        }
        t.write(o, "No cache break and no cold restart.");
    }
}

/// The cache breaks by what changed, most first. Breaks an older version
/// counted have no cause, and are shown as such.
fn write_causes(o: &mut String, monitor: &Value) {
    let proxy = int(monitor, renamed(monitor, "/proxy_breaks", "/lge_breaks")).unwrap_or(0);
    let total = proxy + int(monitor, "/client_breaks").unwrap_or(0);
    if total == 0 {
        return;
    }
    let mut t = Table::new(&["What changed", "#Breaks", "#Input not cached in those requests"]);
    let mut named = 0;
    for c in list(monitor, "/causes").unwrap_or(&[]) {
        named += int(c, "/breaks").unwrap_or(0);
        t.row(vec![
            text(c, "/cause").unwrap_or(DASH).to_string(),
            n(c, "/breaks"),
            n(c, "/uncached_tokens"),
        ]);
    }
    if total > named {
        t.row(vec![
            "Cause not recorded (counted before v0.0.21)".to_string(),
            group(total - named),
            String::new(),
        ]);
    }
    t.write(o, "");
    o.push('\n');
}

/// The first requests of sessions that started with a history (copies of a
/// conversation, threads Argus did not see start). They miss the cache without
/// a break: there is no request before them to compare with.
fn write_copies(o: &mut String, monitor: &Value) {
    let mut t = Table::new(&[
        "Sessions that started with a history, first request",
        "#Sessions",
        "#Input",
        "#Cached",
    ]);
    let mut any = false;
    for (label, ptr) in [
        ("A copy, sent as its parent was", "/copies/from_parent"),
        ("No parent known that Argus had changed", "/copies/no_parent"),
    ] {
        let Some(c) = at(monitor, ptr).filter(|c| int(c, "/sessions").unwrap_or(0) > 0) else {
            continue;
        };
        any = true;
        let (input, cached) = (
            int(c, "/input_tokens").unwrap_or(0),
            int(c, "/cached_input_tokens").unwrap_or(0),
        );
        let share = if input > 0 {
            format!("{:.0}%", cached as f64 * 100.0 / input as f64)
        } else {
            DASH.to_string()
        };
        t.row(vec![label.to_string(), n(c, "/sessions"), group(input), share]);
    }
    if any {
        t.write(o, "");
        o.push('\n');
    }
}

/// The three most frequent causes of a session's breaks, on one line.
fn top_causes(conversation: &Value) -> Option<String> {
    let mut causes: Vec<(&String, i64)> = at(conversation, "/causes")?
        .as_object()?
        .iter()
        .map(|(cause, count)| (cause, int(count, "/breaks").unwrap_or(0)))
        .collect();
    if causes.is_empty() {
        return None;
    }
    causes.sort_by_key(|(cause, breaks)| (std::cmp::Reverse(*breaks), (*cause).clone()));
    let line: Vec<String> = causes
        .iter()
        .take(3)
        .map(|(cause, breaks)| format!("{cause} {}", group(*breaks)))
        .collect();
    Some(line.join(", "))
}

fn write_prefix(o: &mut String, s: &Value) {
    let fixed = at(s, "/prefix/fixed");
    let ghosts = list(s, "/ghost_tools");
    if let Some(fixed) = fixed {
        heading(o, "Fixed prefix");
        let _ = writeln!(
            o,
            "What Codex sends at the start of every request, by tool group, since the daemon started (Argus never changes it).\n"
        );
        let mut t = Table::new(&["Group", "#Tools", "#Tokens per request", "Configuration entry"]);
        t.row(vec![
            "Instructions".into(),
            String::new(),
            n(fixed, "/instructions_tokens"),
            String::new(),
        ]);
        for g in list(fixed, "/groups").unwrap_or(&[]) {
            let mut name = text(g, "/group").unwrap_or(DASH).to_string();
            if flag(g, "/mcp") {
                name.push_str(" [MCP]");
            }
            t.row(vec![
                name,
                n(g, "/tools"),
                n(g, "/tokens"),
                text(g, "/config").unwrap_or("").to_string(),
            ]);
        }
        t.write(o, "");
    }
    if let Some(ghosts) = ghosts {
        heading(o, "Unused tools");
        let _ = writeln!(
            o,
            "Tools never called since the daemon started (a call inside an exec script counts by its name there).\n"
        );
        let mut t = Table::new(&[
            "Tool",
            "Group",
            "#Tokens per request",
            "#Requests seen",
            "Configuration entry",
        ]);
        for g in ghosts.iter().take(50) {
            t.row(vec![
                text(g, "/name").unwrap_or(DASH).to_string(),
                text(g, "/group").unwrap_or(DASH).to_string(),
                n(g, "/tokens"),
                n(g, "/requests_seen"),
                text(g, "/config").unwrap_or("").to_string(),
            ]);
        }
        let groups = fixed.and_then(|f| list(f, "/groups")).unwrap_or(&[]);
        t.write(
            o,
            if groups.is_empty() {
                "No request seen since the daemon started."
            } else {
                "Every tool in the definitions was called."
            },
        );
        if ghosts.len() > 50 {
            let _ = writeln!(o, "and {} more", group((ghosts.len() - 50) as i64));
        }
    }
}

fn write_modes(o: &mut String, s: &Value) {
    let Some(modes) = list(s, "/modes") else { return };
    heading(o, "Before and after");
    let mut t = Table::new(&[
        "",
        "#Sessions",
        "#Input / session",
        "#Cached",
        "#Output / session",
        "#Thinking / session",
    ]);
    for m in modes {
        let mode = text(m, "/mode").unwrap_or(DASH);
        let label = match mode {
            "history" => "Past sessions (before Argus)",
            "proxy" => "Through the proxy",
            "proxy-holdout" => "Held out (rules in shadow)",
            "ab" => "argus ab runs (both arms)",
            other => other,
        };
        let sessions = float(m, "/sessions").unwrap_or(0.0).max(1.0);
        let per = |ptr: &str| float(m, ptr).map_or_else(|| DASH.to_string(), |x| group((x / sessions).round() as i64));
        t.row(vec![
            label.to_string(),
            n(m, "/sessions"),
            per("/input_tokens"),
            pct(float(m, "/cached_input_tokens"), float(m, "/input_tokens")),
            per("/output_tokens"),
            format!("{} ({})", per("/reasoning_tokens"), thinking_share(m)),
        ]);
    }
    t.write(o, "Nothing measured yet.");
    if !modes.is_empty() {
        let _ = writeln!(
            o,
            "Over every stored session. Sessions of an argus ab run are counted apart; runs recorded before Argus tagged them count as through the proxy."
        );
    }
}

/// The setting's name, as on the page and in the app.
const COMPACTS_AT: &str = "Codex compacts at";

fn write_settings(o: &mut String, s: &Value) {
    let Some(st) = at(s, "/settings").filter(|v| v.is_object()) else {
        return;
    };
    let on_off = |ptr: &str| {
        at(st, ptr)
            .and_then(Value::as_bool)
            .map(|b| if b { "on" } else { "off" }.to_string())
    };
    let router = text(st, "/router_apply").map(|r| {
        match r {
            "off" => "off (log the recommendation only)",
            "low-only" => "low only (a change in one file)",
            "low-and-medium" => "low and medium (one service)",
            other => other,
        }
        .to_string()
    });
    let mode = |ptr: &str| text(st, ptr).map(|word| test_mode(word).to_string());
    let limit = int(st, "/compact_limit").map(|limit| match limit {
        0 => "left to Codex".to_string(),
        tokens => format!("{} tokens", group(tokens)),
    });
    let mut t = Table::new(&["", ""]);
    for (label, value) in [
        (
            "Add graph context after a message about the code",
            on_off("/inject_context"),
        ),
        (
            "Rewrite each request you type with the prompt templates",
            on_off("/enhance_prompts"),
        ),
        ("Apply the rules to tool output", on_off("/shorten_outputs")),
        (
            "Index a git repository the first time the agent works in it",
            on_off("/auto_index"),
        ),
        (
            "Tokens of graph context in one request at most",
            num(st, "/pack_conversation_budget"),
        ),
        ("Lower the reasoning effort when the router recommends it", router),
        (COMPACTS_AT, limit),
        ("Map after a compaction", mode("/working_map")),
        ("Read several things in one step", mode("/batch_reads")),
        ("Focus line", mode("/focus_line")),
        ("Where the time goes", mode("/profile_notes")),
        ("Tables that exist already", mode("/table_notes")),
        ("Code that exists already", mode("/duplicate_notes")),
    ] {
        if let Some(v) = value {
            let notes = t.row(vec![format!("{label}:"), v]);
            if label == COMPACTS_AT {
                // Codex's own file can say otherwise: the daemon knows what counts.
                notes.extend(text(s, "/compaction/text").map(one_line));
            }
        }
    }
    if !t.rows.is_empty() {
        heading(o, "Settings");
        t.write(o, "");
    }
}

// ---------------------------------------------------------------------------
// Redaction

/// Keys whose value is a path: an absolute one becomes its last component.
const PATH_KEYS: [&str; 7] = [
    "root",
    "path",
    "repo",
    "ignore_file",
    "codex_home",
    "workspaces",
    "data_dir",
];

/// Where a home folder starts, whoever's it is.
const HOME_PREFIXES: [&str; 3] = ["/Users/", "/home/", "\\Users\\"];

/// The provider addresses Argus uses by default; any other upstream is redacted.
const DEFAULT_UPSTREAMS: [&str; 2] = ["https://api.openai.com/v1", "https://chatgpt.com/backend-api/codex"];

/// Rewrite the status (and the what-if) for sharing: every session's task
/// becomes `session N`, numbered in the sessions table's order and the same
/// in every section (its id too); a path under a home folder or a listed
/// folder, anywhere in any string, becomes its last component; an upstream
/// other than the default is hidden. Numbers are kept.
pub fn redact(status: &mut Value, whatif: Option<&mut Value>, home: Option<&str>) {
    let mut r = Redactor::new(status, whatif.as_deref(), home);
    r.value(status, None);
    if let Some(w) = whatif {
        r.value(w, None);
    }
}

struct Redactor {
    /// Session id (or `task:` and its text, without an id) -> label.
    labels: HashMap<String, String>,
    /// Absolute folders the status names (listed folders, graphs, workspaces).
    roots: Vec<String>,
    home: Option<String>,
    /// Folder names (a folder's last component, and the name a graph's
    /// directory is made from) -> `folder N`, longest first. A folder's own
    /// name is often a project or company name, so it is not kept either.
    names: Vec<(String, String)>,
}

impl Redactor {
    fn new(status: &Value, whatif: Option<&Value>, home: Option<&str>) -> Redactor {
        let home = home
            .map(|h| h.trim_end_matches(['/', '\\']).to_string())
            .filter(|h| !h.is_empty());
        let mut r = Redactor {
            labels: HashMap::new(),
            roots: Vec::new(),
            home,
            names: Vec::new(),
        };
        // Labels in the table's order first, then the sessions only other sections name.
        if let Some(rows) = list(status, "/sessions") {
            for row in table_order(rows) {
                r.label(row.as_object());
            }
        }
        for ptr in ["/long_sessions/sessions", "/prefix/conversations"] {
            for row in list(status, ptr).unwrap_or(&[]) {
                r.label(row.as_object());
            }
        }
        if let Some(w) = whatif {
            for ptr in ["/sessions", "/explain"] {
                for row in list(w, ptr).unwrap_or(&[]) {
                    r.label(row.as_object());
                }
            }
        }
        let mut roots: Vec<&str> = Vec::new();
        for ptr in ["/repos", "/graphs/graphs"] {
            for x in list(status, ptr).unwrap_or(&[]) {
                roots.extend(text(x, "/root"));
                roots.extend(text(x, "/path"));
            }
        }
        for x in list(status, "/workspaces").unwrap_or(&[]) {
            roots.extend(x.as_str());
        }
        roots.extend(text(status, "/codex_home"));
        for x in list(status, "/sessions").unwrap_or(&[]) {
            roots.extend(text(x, "/repo"));
        }
        // Folder names, numbered in the order they first appear.
        let mut names: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            let n = n.trim();
            if n.len() > 1 && n != "~" && !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        };
        for p in &roots {
            if let Some(last) = p
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .find(|c| !c.is_empty())
            {
                if !is_home_folder(p) {
                    add(last);
                }
            }
        }
        for x in list(status, "/repos").unwrap_or(&[]) {
            add(text(x, "/name").unwrap_or(""));
            add(graph_dir_name(text(x, "/graph_dir").unwrap_or("")));
        }
        for x in list(status, "/graphs/graphs").unwrap_or(&[]) {
            add(graph_dir_name(text(x, "/dir").unwrap_or("")));
        }
        let mut labelled: Vec<(String, String)> = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let label = format!("folder {}", i + 1);
            labelled.push((n.clone(), label.clone()));
            // The same name as a graph directory spells it.
            let dir = graph_dir_spelling(n);
            if dir != *n && !names.contains(&dir) {
                labelled.push((dir, label));
            }
        }
        labelled.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        r.names = labelled;
        let mut roots: Vec<String> = roots
            .into_iter()
            .filter(|p| is_absolute(p))
            .map(|p| p.trim_end_matches(['/', '\\']).to_string())
            .filter(|p| p.len() > 1)
            .collect();
        // Longest first, so a folder inside another is replaced whole.
        roots.sort_by_key(|p| std::cmp::Reverse(p.len()));
        roots.dedup();
        r.roots = roots;
        r
    }

    /// The label of a session object, given on first sight.
    fn label(&mut self, obj: Option<&Map<String, Value>>) -> String {
        let key = obj.and_then(|o| {
            ["id", "session_id"]
                .iter()
                .find_map(|k| o.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()))
                .map(str::to_string)
                .or_else(|| o.get("task").and_then(Value::as_str).map(|t| format!("task:{t}")))
        });
        let next = self.labels.len() + 1;
        match key {
            Some(k) => self
                .labels
                .entry(k)
                .or_insert_with(|| format!("session {next}"))
                .clone(),
            None => {
                // Nothing to know it by: a label of its own.
                self.labels.insert(format!("unnamed:{next}"), format!("session {next}"));
                format!("session {next}")
            }
        }
    }

    fn value(&mut self, v: &mut Value, key: Option<&str>) {
        match v {
            Value::String(s) => *s = self.string(s, key),
            Value::Array(items) => {
                for item in items {
                    if key == Some("bulky") {
                        // A folder inside a repository: its parents can name a service.
                        for k in ["path", "ignore_line"] {
                            if let Some(Value::String(p)) = item.get_mut(k) {
                                *p = inner_last(p);
                            }
                        }
                    }
                    self.value(item, key);
                }
            }
            Value::Object(map) => {
                let has_task = map.contains_key("task");
                let has_sid = map.get("session_id").is_some_and(Value::is_string);
                if has_task || has_sid {
                    let label = self.label(Some(map));
                    if has_task {
                        map.insert("task".to_string(), Value::String(label.clone()));
                        if map.get("id").is_some_and(Value::is_string) {
                            map.insert("id".to_string(), Value::String(label.clone()));
                        }
                    }
                    if has_sid {
                        map.insert("session_id".to_string(), Value::String(label));
                    }
                }
                for (k, mut val) in std::mem::take(map) {
                    self.value(&mut val, Some(&k));
                    map.insert(self.text(&k), val);
                }
            }
            _ => {}
        }
    }

    fn string(&self, s: &str, key: Option<&str>) -> String {
        let out = match key {
            Some("upstream_api" | "upstream_chatgpt") if !DEFAULT_UPSTREAMS.contains(&s) => {
                return "(custom upstream, redacted)".to_string();
            }
            // What the person typed, and the prompt it became.
            Some("original" | "sent") => return "(prompt redacted)".to_string(),
            Some(k) if PATH_KEYS.contains(&k) && is_absolute(s) => self.short(s),
            _ => self.text(s),
        };
        self.folder_names(&out)
    }

    /// Every known folder name, where it stands as a name of its own (not
    /// inside a longer word), replaced by its label.
    fn folder_names(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (name, label) in &self.names {
            let mut result = String::with_capacity(out.len());
            let mut rest = out.as_str();
            let mut before: Option<char> = None;
            while let Some(i) = rest.find(name.as_str()) {
                let prev = rest[..i].chars().last().or(before);
                let next = rest[i + name.len()..].chars().next();
                let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                result.push_str(&rest[..i]);
                if word(prev) || word(next) {
                    result.push_str(name);
                } else {
                    result.push_str(label);
                }
                before = name.chars().last();
                rest = &rest[i + name.len()..];
            }
            result.push_str(rest);
            out = result;
        }
        out
    }

    /// Free text with every private path in it shortened to its last component.
    fn text(&self, s: &str) -> String {
        let mut s = s.to_string();
        // A folder with a space in it cannot be found as one word.
        for root in self.roots.iter().filter(|r| r.contains(is_delimiter)) {
            if s.contains(root.as_str()) {
                s = s.replace(root.as_str(), &self.short(root));
            }
        }
        let mut out = String::with_capacity(s.len());
        let mut word = String::new();
        for c in s.chars() {
            if is_delimiter(c) {
                out.push_str(&self.word(&word));
                word.clear();
                out.push(c);
            } else {
                word.push(c);
            }
        }
        out.push_str(&self.word(&word));
        out
    }

    fn word(&self, w: &str) -> String {
        let core = w.trim_end_matches(['.', '!', '?']);
        if core.is_empty() || !self.private(core) {
            return w.to_string();
        }
        format!("{}{}", self.short(core), &w[core.len()..])
    }

    /// A path under a home folder or a folder the status names.
    fn private(&self, w: &str) -> bool {
        let bare = w.trim_end_matches(['/', '\\']);
        let under = |root: &str| bare == root || w.contains(&format!("{root}/")) || w.contains(&format!("{root}\\"));
        HOME_PREFIXES.iter().any(|p| w.contains(p))
            || self.home.as_deref().is_some_and(under)
            || self.roots.iter().any(|r| under(r))
    }

    /// The last component of a path; a home folder itself is `~`.
    fn short(&self, path: &str) -> String {
        let bare = path.trim_end_matches(['/', '\\']);
        if bare.is_empty() {
            return path.to_string();
        }
        if self.home.as_deref() == Some(bare) || is_home_folder(bare) {
            return "~".to_string();
        }
        bare.rsplit(['/', '\\'])
            .find(|c| !c.is_empty())
            .unwrap_or(bare)
            .to_string()
    }
}

/// The folder name a graph directory is made from: `<name>-<8 hex digits>`.
fn graph_dir_name(dir: &str) -> &str {
    match dir.rsplit_once('-') {
        Some((name, hash)) if hash.len() == 8 && hash.chars().all(|c| c.is_ascii_hexdigit()) => name,
        _ => "",
    }
}

/// A folder name as a graph directory writes it: what is not a letter, a
/// digit, `_`, `.` or `-` becomes `-`.
fn graph_dir_spelling(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The last component of a folder inside a repository, keeping a leading or
/// trailing slash (`/a/b/vendor/` -> `/vendor/`).
fn inner_last(p: &str) -> String {
    let lead = if p.starts_with('/') { "/" } else { "" };
    let trail = if p.ends_with('/') { "/" } else { "" };
    match p.trim_matches('/').rsplit('/').next() {
        Some(last) if !last.is_empty() => format!("{lead}{last}{trail}"),
        _ => p.to_string(),
    }
}

/// Characters that end a path inside free text.
fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || "\"'`,;:()[]{}<>|=".contains(c)
}

fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with('\\')
        || p.starts_with("~/")
        || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
}

/// `/Users/<name>` or `/home/<name>` and nothing below it.
fn is_home_folder(p: &str) -> bool {
    HOME_PREFIXES.iter().any(|prefix| {
        p.find(prefix).is_some_and(|i| {
            let rest = &p[i + prefix.len()..];
            !rest.is_empty() && !rest.contains(['/', '\\'])
        })
    })
}

/// The daemon's address in a redacted report: kept when it is this machine.
fn shareable_url(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("");
    let name = if host.starts_with('[') {
        host.split(']').next().map(|h| format!("{h}]")).unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    };
    if ["127.0.0.1", "localhost", "[::1]", "0.0.0.0"].contains(&name.as_str()) {
        url.to_string()
    } else {
        "(daemon address redacted)".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOME: &str = "/Users/tester";

    fn header() -> Header {
        Header {
            cli_version: "9.9.9".into(),
            url: "http://127.0.0.1:8787".into(),
            local_time: "2026-01-02 03:04 +00:00".into(),
        }
    }

    fn opts(sessions: usize, redacted: bool) -> Options {
        Options { sessions, redacted }
    }

    /// A status shaped like the current daemon's `status()`: synthetic values only.
    fn current() -> Value {
        serde_json::from_str(
            r#"
            {
              "version": "0.0.7",
              "uptime_seconds": 7260,
              "listen": "127.0.0.1:8787",
              "upstream_api": "https://gateway.example.test/v1",
              "upstream_chatgpt": "https://chatgpt.com/backend-api/codex",
              "workspaces": ["/Users/tester/work"],
              "codex_home": "/Users/tester/.codex",
              "settings": {
                "inject_context": true,
                "shorten_outputs": true,
                "shorten_reads": false,
                "context_budget": 1500,
                "pack_conversation_budget": 3000,
                "auto_index": false,
                "rules": {"check": "on", "skeleton": "shadow"},
                "holdout_share": 0.25,
                "demoted": {"line_clip": "recovered 40% of 50 outputs"},
                "rule_since": {},
                "router_apply": "low-only",
                "ab_arm": "",
                "enhance_prompts": false,
                "focus_line": "trial",
                "compact_limit": 150000
              },
              "compaction": {"limit": 120000, "state": "config", "text": "Codex compacts at 120,000 tokens: /Users/tester/.codex/config.toml says so, and that wins.", "config_limit": 120000, "config_source": "/Users/tester/.codex/config.toml", "asked_at": 1767000000, "models": [{"id": "gpt-test", "window": 272000, "own": 244800, "limit": 150000}]},
              "settings_error": "cannot parse /Users/tester/.argus/daemon.json: expected value",
              "repos": [
                {"root": "/Users/tester/work/demo-app", "name": "demo-app", "state": "ready", "detail": "", "files": 1204, "symbols": 23456, "services": 2, "memories": 17, "index_seconds": 3.25, "graph_dir": "demo-app-0a1b2c3d", "bulky": [{"path": "vendor/blobs", "bytes": 52428800, "files": 3000, "reason": "large generated files", "ignore_line": "/vendor/blobs/", "ignore_file": "/Users/tester/work/demo-app/.gitignore"}]},
                {"root": "/Users/tester/work/broken-svc", "name": "broken-svc", "state": "failed", "detail": "cannot read /Users/tester/work/broken-svc/src/main.rs: permission denied", "files": 0, "symbols": 0, "services": 0, "memories": 0, "bulky": [], "index_seconds": null, "graph_dir": "broken-svc-11223344"}
              ],
              "graphs": {
                "graphs": [
                  {"dir": "demo-app-0a1b2c3d", "path": "/Users/tester/.argus/graphs/demo-app-0a1b2c3d", "root": "/Users/tester/work/demo-app", "bytes": 15728640, "listed": true, "exists": true},
                  {"dir": "old-tool-99887766", "path": "/Users/tester/.argus/graphs/old-tool-99887766", "root": "/srv/scratch/old-tool", "bytes": 1048576, "listed": false, "exists": false}
                ],
                "total_bytes": 16777216,
                "unlisted": 1,
                "unlisted_bytes": 1048576
              },
              "stored_records": 42,
              "modes": [
                {"mode": "history", "sessions": 10, "input_tokens": 5000000, "cached_input_tokens": 4000000, "output_tokens": 100000, "reasoning_tokens": 50000},
                {"mode": "proxy", "sessions": 3, "input_tokens": 1234567, "cached_input_tokens": 1049382, "output_tokens": 20000, "reasoning_tokens": 5000}
              ],
              "saved": {
                "outputs_shortened": 12,
                "tokens_before": 40000,
                "tokens_after": 30000,
                "contexts_added": 4,
                "context_tokens": 2400,
                "since": 1767000000,
                "by_rule": {}
              },
              "sessions": [
                {"id": "aaaa1111-0000", "task": "Rename the widget factory in [$lint](/Users/tester/.codex/skills/lint/SKILL.md) code", "model": "gpt-test", "repo": "/Users/tester/work/demo-app", "mode": "proxy", "background": null, "ab_arm": null, "requests": 12, "mean_input_tokens": 20000, "packs_added": 2, "packs_known": 1, "packs_over_budget": 0, "packs_too_large": 0, "packs_retired": 0, "packs_no_graph": 0, "started_at": 1767000000, "finished_at": 1767003600, "input_tokens": 240000, "cached_input_tokens": 200000, "output_tokens": 3000, "reasoning_tokens": 1000, "withheld_reasoning": {"items": 43, "reasons": {"prefix_mismatch": 3, "turn_boundary": 40}}, "recommended_level": "low", "applied_level": "low", "removed_tokens_sent": 5000, "added_tokens_sent": 1000, "net_tokens": 4000, "net_share": 0.0164, "lge_breaks": 0, "client_breaks": 1, "first_lge_break_item": null, "cold_restarts": 0, "cold_tokens": 0, "raw_retries": 0},
                {"id": "bbbb2222-0000", "task": "Investigate the flaky checkout test", "model": "gpt-test", "repo": "/Users/tester/work/demo-app", "mode": "proxy", "background": null, "ab_arm": null, "requests": 60, "mean_input_tokens": 160000, "started_at": 1767100000, "finished_at": 1767200000, "input_tokens": 9600000, "cached_input_tokens": 9000000, "output_tokens": 15000, "reasoning_tokens": 4000, "withheld_reasoning": {"items": 7, "reasons": {"turn_boundary": 7}}, "removed_tokens_sent": 0, "added_tokens_sent": 0, "net_tokens": 0, "net_share": 0.0, "lge_breaks": 1, "client_breaks": 0, "first_lge_break_item": 7, "cold_restarts": 2},
                {"id": "cccc3333-0000", "task": "", "model": "gpt-test", "repo": null, "mode": "proxy-background", "background": "review", "requests": null, "mean_input_tokens": null, "input_tokens": 1000, "cached_input_tokens": 0, "output_tokens": 10, "reasoning_tokens": 0, "removed_tokens_sent": 0, "added_tokens_sent": 0, "net_tokens": 0, "net_share": 0.0}
              ],
              "rules": [
                {"id": "line_clip", "kind": "lossy", "mode": "on", "effective_mode": "shadow", "demoted": "recovered 40% of 50 outputs", "since": null, "stats": {"items": 50, "tokens_before": 10000, "tokens_after": 6000, "shadow_tokens_before": 0, "shadow_tokens_after": 0, "judged": 50, "recovered": 20}, "rate": 0.4, "healthy": false},
                {"id": "check", "kind": "lossless", "mode": "on", "effective_mode": "on", "demoted": null, "since": null, "stats": {"items": 3, "tokens_before": 900, "tokens_after": 300, "judged": 0}, "rate": null, "healthy": true}
              ],
              "thresholds": {"min_judged": 30, "demote_above": 0.2, "healthy_below": 0.05, "window_days": 30},
              "cohorts": [
                {"cohort": "rust:16-64KB", "reads": 5, "would_save_tokens": 8000, "patched_within_5": 1}
              ],
              "holdout": {
                "proxy": {"arm": "proxy", "sessions": 31, "medians": {"input_tokens": 100000.4, "requests": 12.0}},
                "holdout": {"arm": "proxy-holdout", "sessions": 30, "medians": {"input_tokens": 120000.0, "requests": 13.0}},
                "differences": [
                  {"metric": "input_tokens", "difference": -19999.6, "low": -30000.0, "high": -5000.0}
                ],
                "note": null,
                "left_out": 2,
                "left_out_note": "2 sessions recorded before v0.0.2 have no request count and are left out",
                "share": 0.25
              },
              "prefix": {
                "lge_breaks": 1,
                "client_breaks": 1,
                "conversations": [
                  {"id": "aaaa1111-0000", "task": "Rename the widget factory in [$lint](/Users/tester/.codex/skills/lint/SKILL.md) code", "lge_breaks": 0, "client_breaks": 1, "first_lge_break_item": null, "cold_restarts": 0},
                  {"id": "bbbb2222-0000", "task": "Investigate the flaky checkout test", "lge_breaks": 1, "client_breaks": 0, "first_lge_break_item": 7, "cold_restarts": 2, "causes": {"client: image": {"breaks": 3, "uncached_tokens": 88000}, "client: compaction": {"breaks": 9, "uncached_tokens": 1234500}}}
                ],
                "fixed": {
                  "instructions_tokens": 4100,
                  "tool_tokens": 9000,
                  "groups": [
                    {"group": "built-in", "mcp": false, "tools": 5, "tokens": 7000, "requests_seen": 20, "config": ""},
                    {"group": "notes_server", "mcp": true, "tools": 2, "tokens": 2000, "requests_seen": 20, "config": "[mcp_servers.notes_server]"}
                  ]
                }
              },
              "ghost_tools": [
                {"name": "mcp__notes_server__search", "group": "notes_server", "mcp": true, "tokens": 1200, "requests_seen": 20, "config": "[mcp_servers.notes_server]"}
              ],
              "monitor": {"raw_retries": 1, "cold_restarts": 2, "cold_tokens": 150000, "proxy_breaks": 1, "client_breaks": 14,
                "causes": [{"cause": "client: compaction", "breaks": 9, "uncached_tokens": 1234500}, {"cause": "client: image", "breaks": 3, "uncached_tokens": 88000}],
                "copies": {"from_parent": {"sessions": 12, "input_tokens": 1500000, "cached_input_tokens": 1395000}, "no_parent": {"sessions": 0, "input_tokens": 0, "cached_input_tokens": 0}}},
              "annuity": {"removed_tokens_sent": 5000, "added_tokens_sent": 1000, "net_tokens": 4000},
              "packs": {
                "no_graph": 1,
                "added": 2,
                "known": 1,
                "over_budget": 0,
                "retired": 0,
                "too_large": 0,
                "tokens_sent": 1000,
                "tokens_sent_uncounted": 0,
                "tokens_sent_background": 0,
                "since": 1767000000,
                "holdout_would_add": 3,
                "at_limit": 5,
                "at_limit_live_would_add": 2
              },
              "unread_scripts": {"outputs": 2, "tokens": 1500, "tool_output_tokens": 30000, "share": 0.05},
              "background": [
                {"label": "review", "sessions": 1, "requests": 4, "input_tokens": 1000, "request_input_tokens": 1000, "input_counted_requests": 3, "cached_tokens": 200, "uncached_tokens": 600, "cached_basis_tokens": 800, "removed_tokens": 0},
                {"label": "title", "sessions": null, "requests": 9, "input_tokens": 0, "request_input_tokens": 0, "input_counted_requests": 0, "cached_tokens": null, "uncached_tokens": null, "cached_basis_tokens": 0, "removed_tokens": 0}
              ],
              "guardian": {"threads": 0, "requests": 0, "parents": 0, "requests_per_parent": null, "splits": {}},
              "long_sessions": {
                "min_requests": 50,
                "min_mean_input_tokens": 150000,
                "sessions": [
                  {"id": "bbbb2222-0000", "task": "Investigate the flaky checkout test", "requests": 60, "mean_input_tokens": 160000, "started_at": 1767100000, "finished_at": 1767200000}
                ],
                "note": "Every request of these sessions re-sends that many input tokens."
              },
              "a_field_from_the_future": {"anything": [1, 2, 3]}
            }
            "#,
        )
        .expect("fixture")
    }

    /// A status shaped like v0.0.4's: fewer fields, other shapes.
    fn v004() -> Value {
        serde_json::from_str(
            r#"
            {
              "version": "0.0.4",
              "uptime_seconds": 60,
              "listen": "127.0.0.1:8787",
              "workspaces": [],
              "codex_home": null,
              "settings": {
                "inject_context": true,
                "shorten_outputs": false,
                "shorten_reads": false,
                "context_budget": 1500,
                "auto_index": true,
                "rules": {},
                "holdout_share": 0.0,
                "demoted": {},
                "rule_since": {}
              },
              "settings_error": null,
              "repos": [
                {"root": "/Users/tester/work/demo-app", "name": "demo-app", "state": "indexing", "detail": "", "files": 0, "symbols": 0, "memories": 0}
              ],
              "modes": [
                {"mode": "proxy", "sessions": 1, "input_tokens": 5000, "cached_input_tokens": 0, "output_tokens": 100, "reasoning_tokens": 0}
              ],
              "saved": {
                "outputs_shortened": 0,
                "tokens_before": 0,
                "tokens_after": 0,
                "contexts_added": 0,
                "context_tokens": 0
              },
              "sessions": [
                {"id": "dddd4444", "task": "Add a health endpoint", "model": "gpt-test", "repo": null, "mode": "proxy", "background": null, "requests": null, "mean_input_tokens": null, "packs_added": 0, "input_tokens": 5000, "cached_input_tokens": 0, "output_tokens": 100, "reasoning_tokens": 0, "removed_tokens_sent": 0, "added_tokens_sent": 0, "net_tokens": 0, "net_share": 0.0}
              ],
              "rules": [],
              "thresholds": {"min_judged": 30, "demote_above": 0.2, "healthy_below": 0.05, "window_days": 30},
              "cohorts": [],
              "holdout": {
                "proxy": {"sessions": 0, "medians": {}},
                "holdout": {"sessions": 0, "medians": {}},
                "differences": [],
                "note": "not enough sessions",
                "share": 0.0
              },
              "prefix": {
                "lge_breaks": 0,
                "client_breaks": 0,
                "conversations": [],
                "fixed": {"instructions_tokens": 0, "tool_tokens": 0, "groups": []}
              },
              "ghost_tools": [],
              "monitor": {"raw_retries": 0, "cold_restarts": 0, "cold_tokens": 0, "lge_breaks": 0, "client_breaks": 0},
              "annuity": {"removed_tokens_sent": 0, "added_tokens_sent": 0, "net_tokens": 0},
              "packs": {"added": 0, "known": 0, "over_budget": 0, "retired": 0, "tokens_sent": 0, "holdout_would_add": 0},
              "background": [
                {"label": "review", "sessions": 2, "requests": 3, "input_tokens": 900}
              ],
              "long_sessions": {"min_requests": 50, "min_mean_input_tokens": 150000, "sessions": [], "note": null}
            }
            "#,
        )
        .expect("fixture")
    }

    fn whatif() -> Value {
        serde_json::from_str(
            r#"
            {
              "generated_at": 1767300000,
              "days": 30,
              "weights": {"cached": 0.1},
              "rollouts_read": 5,
              "total": null,
              "explain": [],
              "sessions": [
                {"session_id": "bbbb2222-0000", "model": "gpt-test", "work_requests": 60, "limit": 200000, "limit_source": "observed", "confidence": "medium", "model_run": {"compactions": 2}, "error_pct": {"cost": 3.21}, "candidates": [{"limit": 150000, "run": {"compactions": 4}, "delta_pct": -12.4, "thrash": false, "flags": []}, {"limit": 100000, "run": {"compactions": 9}, "delta_pct": null, "thrash": true, "flags": []}, {"limit": 200000, "run": {"compactions": 2}, "delta_pct": 0.0, "thrash": false, "flags": ["session limit"]}]}
              ],
              "caveats": ["An estimate."]
            }
            "#,
        )
        .expect("fixture")
    }

    #[test]
    fn current_status_renders_every_section_in_order() {
        let out = render(&current(), Some(&whatif()), &opts(25, false), &header());
        let sections = [
            "# Argus report",
            "## Cards",
            "## Folders in the graph",
            "## Sessions through the proxy",
            "Long sessions:",
            "What if Codex compacted sooner?",
            "Packs (sessions not held out)",
            "Codex's background requests",
            "## Rules",
            "## Holdout",
            "## Prompt cache",
            "## Fixed prefix",
            "## Unused tools",
            "## Before and after",
            "## Settings",
        ];
        let mut from = 0;
        for s in sections {
            let at = out[from..]
                .find(s)
                .unwrap_or_else(|| panic!("`{s}` missing or out of order:\n{out}"));
            from += at;
        }
        for expected in [
            "argus CLI v9.9.9 · daemon v0.0.7 · http://127.0.0.1:8787",
            "v0.0.7 · listening on 127.0.0.1:8787 · up 121 min",
            "1,234,567",
            "cached 85%",
            "10,000",
            "25% smaller",
            "Settings error: cannot parse",
            "failed: cannot read /Users/tester/work/broken-svc/src/main.rs: permission denied",
            "Searches would read vendor/blobs/ (50 MB, 3,000 files): large generated files",
            "Rename the widget factory in $lint code",
            "router: low (applied)",
            "5,000 of them for thinking (25%)",
            "1,000 (33%)",
            "OpenAI left out earlier thinking 3 times",
            "5 typed messages with a strong starting point got no pack because 6 packs stood in their conversation already, 2 of them only because",
            "[background: review] (no typed message)",
            "Investigate the flaky checkout test: 60 requests, 160,000 input tokens each on average",
            "At 150,000: about 12% less weighted input cost, 2 more compactions",
            "At 100,000: Codex would compact every few requests",
            "off by 3.2% from your measured totals",
            "line_clip (lossy)",
            "in shadow: recovered 40% of 50 outputs",
            "40.0%",
            "-20,000 (-30,000 to -5,000)",
            "Argus changed item 7: a bug, please report it",
            "What changed",
            "client: compaction                                9                           1,234,500",
            "Cause not recorded (counted before v0.0.21)       3",
            "client: compaction 9, client: image 3",
            "A copy, sent as its parent was",
            "1,500,000",
            "93%",
            "notes_server [MCP]",
            "mcp__notes_server__search",
            "Past sessions (before Argus)",
            "low only (a change in one file)",
            "\n    Codex compacts at 120,000 tokens: /Users/tester/.codex/config.toml says so, and that wins.\n",
            "+ 1 requests not counted (before v0.0.5)",
        ] {
            assert!(out.contains(expected), "`{expected}` missing:\n{out}");
        }
        let enhancer = out
            .lines()
            .find(|l| l.contains("Rewrite each request you type with the prompt templates:"))
            .unwrap_or_else(|| panic!("the enhancer's switch missing:\n{out}"));
        assert!(enhancer.trim_end().ends_with("off"), "{enhancer}");
        let set = out.lines().find(|l| l.starts_with("Codex compacts at:")).unwrap();
        assert!(set.ends_with(" 150,000 tokens"), "{set}");
        // The advice for another limit is the daemon's, in its caveats.
        assert!(
            out.contains("\nAn estimate.\n") && !out.contains("model_auto_compact_token_limit"),
            "{out}"
        );
        // The what-if's own session limit is not a candidate.
        assert!(!out.contains("At 200,000"), "{out}");
        // What is left out at a new turn is normal, and the second session had nothing else.
        assert_eq!(out.matches("OpenAI left out").count(), 1, "{out}");
        assert!(!out.contains("null"), "{out}");
    }

    /// [`current`] from a daemon that says what Argus and its tests save.
    fn proven() -> Value {
        let mut status = current();
        status["settings"]["working_map"] = json!("trial");
        status["settings"]["batch_reads"] = json!("off");
        status["proof"] = serde_json::from_str(
            r#"
            {
              "weights": {"cached": 0.1, "uncached": 1.0, "output": 8.0},
              "window_days": 30,
              "argus": {
                "verdict": "saves",
                "headline": "Argus saves 8.1% per message you type (between 3.0% and 13.0%).",
                "detail": "214 conversations with Argus against 31 held out, placed by a coin and compared on the same model. Per request: 6.2% less (between 8.9% less and 3.2% less). Both groups get the templates for your requests, or neither does, and what argus wrap shortens is short in both: this does not show what the templates cost or what argus wrap saves. Left out: 18 recorded by an older version of Argus, 12 not placed by the coin, 4 partly in each group, 7 without a count of requests or tokens, 2 on a model without a conversation in the other group. 96 with fewer than 10 requests count in the cost per message, not in the numbers per request.",
                "treated": {"families": 214, "requests": 12840, "messages": 1190, "typical": {"cost_per_message": 88120.4, "cost_per_request": 9012.8, "requests_per_message": 9.78}},
                "control": {"families": 31, "requests": 1902, "messages": 171, "typical": {"cost_per_message": 95890.2, "cost_per_request": 9604.9, "requests_per_message": 9.98}},
                "effects": [
                  {"metric": "cost_per_message", "percent": -8.1, "low": -13.0, "high": -3.0},
                  {"metric": "cost_per_request", "percent": -6.17, "low": -8.9, "high": -3.2},
                  {"metric": "requests_per_message", "percent": 0.01, "low": -9.4, "high": 6.1}
                ],
                "effects_other_weights": [
                  {"metric": "cost_per_message", "percent": -7.4, "low": -12.1, "high": -2.2},
                  {"metric": "cost_per_request", "percent": -5.8, "low": -8.4, "high": -2.9}
                ],
                "left_out": {"short": 96, "mixed": 4, "not_random": 12, "no_count": 7, "old": 18, "no_partner": 2},
                "needed": 190, "needed_per_request": 120, "detect_percent": 10
              },
              "batch_reads": {
                "verdict": "off",
                "headline": "Off: the test is not running.",
                "detail": "In the test a coin gives the line to half of the new conversations, and the two halves are compared.",
                "treated": {"families": 0, "requests": 0, "messages": 0, "typical": {}},
                "control": {"families": 0, "requests": 0, "messages": 0, "typical": {}},
                "effects": [], "effects_other_weights": [],
                "left_out": {"short": 0, "mixed": 0, "not_random": 0, "no_count": 0},
                "needed": null, "detect_percent": 10
              },
              "working_map": {
                "verdict": "saves",
                "headline": "The map adds 322 tokens and spares about 4,211: 3,888 fewer tokens per compaction in all (between 882 and 7,078).",
                "detail": "14 compactions with the map against 13 without it, placed by a coin. This is about finding things again, not about cost as a whole. The map names the file of 61% of the known files that Codex read again. 3 more do not count yet, because their conversations go on (1 with the map, 2 without it).",
                "compactions": 27,
                "per_compaction": {"again_calls": 5.1, "again_tokens": 7020.0, "search_calls": 2.6, "search_tokens": 1904.5},
                "map_tokens": 322.4, "named_share": 0.61,
                "trial": {
                  "with": {"windows": 14, "find_calls": 5.2, "find_tokens": 6810.2},
                  "without": {"windows": 13, "find_calls": 9.8, "find_tokens": 11020.7},
                  "effects": [
                    {"metric": "find_calls", "difference": -4.6, "low": -7.0, "high": -2.1},
                    {"metric": "find_tokens", "difference": -4210.5, "low": -7400.1, "high": -1204.0},
                    {"metric": "net_tokens", "difference": -3888.1, "low": -7077.7, "high": -881.6},
                    {"metric": "reasoning_tokens", "difference": 310.4, "low": -900.2, "high": 1500.8}
                  ]
                }
              },
              "calculated": {"window_days": 30, "cost": 18400000.0, "removed_once": 412000, "removed_later": 1904000, "added_once": 96000, "added_later": 1420000, "prompts_once": 12000, "prompts_later": 260000, "prompts_counted": true, "net": 364400.0, "share": 0.01942, "share_of_all": 0.017634},
              "calculated_today": null
            }"#,
        )
        .expect("fixture");
        status
    }

    #[test]
    fn what_profiles_said_stands_with_the_tests_and_older_daemons_have_none() {
        let mut status = proven();
        let without = render(&status, None, &opts(25, false), &header());
        assert!(!without.contains("\nWhere the time goes"), "{without}");
        status["settings"]["profile_notes"] = json!("shadow");
        status["profile_notes"] = json!({
            "headline": "1 of 3 messages about speed would have got a text of 310 tokens on average. Nothing was sent.",
            "detail": "Nothing to say to the others: no profile of the folder 2. Reading took 4.0 ms on average, 9.1 ms at most.",
        });
        let out = render(&status, None, &opts(25, false), &header());
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("`{s}` missing:\n{out}"));
        let line = at("\nWhere the time goes (measured, not sent): 1 of 3 messages about speed would have got a text of 310 tokens on average. Nothing was sent.\nNothing to say to the others: no profile of the folder 2.");
        assert!(at("Map after a compaction") < line && line < at("## Cards"), "{out}");
    }

    #[test]
    fn what_was_there_already_stands_with_the_tests_and_older_daemons_have_none() {
        let mut status = proven();
        let without = render(&status, None, &opts(25, false), &header());
        assert!(
            !without.contains("already (") && !without.contains("already:"),
            "{without}"
        );
        status["settings"]["table_notes"] = json!("shadow");
        status["settings"]["duplicate_notes"] = json!("trial");
        status["table_notes"] = json!({ "headline": "1 new table; 1 note of 118 tokens would have gone out. Nothing was sent.", "detail": "Looking took 2.0 ms on average, 2.0 ms at most." });
        status["duplicate_notes"] = json!({ "headline": "No function like an old one yet.", "detail": "" });
        let out = render(&status, None, &opts(25, false), &header());
        for line in [
            "\nTables that exist already (measured, not sent): 1 new table; 1 note of 118 tokens would have gone out. Nothing was sent.\nLooking took 2.0 ms on average, 2.0 ms at most.",
            "\nCode that exists already (test: half get it, by a coin): No function like an old one yet.",
        ] {
            let at = out.find(line).unwrap_or_else(|| panic!("`{line}` missing:\n{out}"));
            assert!(at < out.find("## Cards").unwrap(), "{out}");
        }
        let settings = &out[out.find("## Settings").unwrap()..];
        assert!(settings.contains("Tables that exist already") && settings.contains("Code that exists already"));
    }

    #[test]
    fn thinking_and_the_focus_line_stand_with_the_proof_and_older_daemons_have_none() {
        let mut status = proven();
        let without = render(&status, None, &opts(25, false), &header());
        let proof = &without[..without.find("## Cards").unwrap()];
        assert!(!proof.contains("Thinking") && !proof.contains("Focus line"), "{proof}");
        let text = "In the last 30 days Codex used 9,000 tokens to think in your conversations.";
        status["proof"]["thinking"] = json!({ "window_days": 30, "tokens": 9000, "text": text });
        let effect = json!({ "metric": "reasoning_per_message", "percent": -11.2, "low": -19.8, "high": -1.7 });
        status["proof"]["focus_line"] = json!({
            "verdict": "unclear",
            "headline": "No clear difference yet: per message you type between 5.0% less and 4.0% more.",
            "detail": "30 conversations with the line against 28 without it.",
            "treated": { "families": 30, "typical": { "cost_per_message": 70000.0, "reasoning_per_message": 4100.4 } },
            "control": { "families": 28, "typical": { "cost_per_message": 70400.0, "reasoning_per_message": 4617.0 } },
            "effects": [{ "metric": "cost_per_message", "percent": -0.6, "low": -5.0, "high": 4.0 }, effect],
        });
        let out = render(&status, None, &opts(25, false), &header());
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("`{s}` missing:\n{out}"));
        let thinking = at(&format!("\nThinking: {text}\n"));
        assert!(at("Argus: Argus saves 8.1%") < thinking && thinking < at("Map after a compaction ("));
        let line = at("\nFocus line (test: half get it, by a coin): No clear difference yet: per message you type between 5.0% less and 4.0% more.\n30 conversations with the line against 28 without it.\n");
        assert!(at("Read several things in one step (off)") < line && line < at("## Cards"));
        let row = out.lines().find(|l| l.starts_with("Thinking per message")).unwrap();
        let cells: Vec<&str> = row.split("  ").map(str::trim).filter(|c| !c.is_empty()).collect();
        assert_eq!(
            cells,
            ["Thinking per message", "4,100", "4,617", "-11.2% (-19.8% to -1.7%)"]
        );
    }

    #[test]
    fn a_limit_of_0_is_left_to_codex_and_a_daemon_without_one_has_no_row() {
        let limit = |status: Value| {
            let out = render(&status, None, &opts(25, false), &header());
            let from = out.find("\nCodex compacts at:")?;
            Some(out[from + 1..].lines().take(2).collect::<Vec<_>>().join("\n"))
        };
        let settings = |settings: Value| json!({ "settings": settings, "compaction": { "text": "Codex decides." } });
        let left = limit(settings(json!({ "compact_limit": 0 }))).unwrap();
        assert_eq!(left, "Codex compacts at:  left to Codex\n    Codex decides.");
        assert_eq!(limit(settings(json!({ "auto_index": true }))), None);
        assert_eq!(limit(v004()), None);
        // No sentence, no line: never an empty one.
        let bare = limit(json!({ "settings": { "compact_limit": 200000 } })).unwrap();
        assert_eq!(bare, "Codex compacts at:  200,000 tokens");
    }

    #[test]
    fn the_proof_is_near_the_top_and_replaces_the_medians_per_session() {
        let out = render(&proven(), None, &opts(25, false), &header());
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("`{s}` missing:\n{out}"));
        assert!(at("# Argus report") < at("## Does Argus save?") && at("## Does Argus save?") < at("## Cards"));
        assert!(!out.contains("## Holdout"), "{out}");
        for expected in [
            "Share held out: 0.25 (this part of the new conversations goes out without Argus's shortened outputs, packs and notes; the templates for your requests are used in both groups, or in neither when the prompt enhancer is off; what argus wrap shortens is short in both groups).",
            "an input token from the cache as 0.1, any other as 1 and an output token as 8; it is not money.",
            "Argus: Argus saves 8.1% per message you type (between 3.0% and 13.0%).",
            "With Argus (214)",
            "Held out (31)",
            "-8.1% (-13.0% to -3.0%)",
            "0.0% (-9.4% to +6.1%)",
            "With other price weights: -7.4% per message, -5.8% per request.",
            "An interval is meant for one look",
            "Map after a compaction (test: half get it, by a coin): The map adds 322 tokens and spares about 4,211: 3,888 fewer tokens per compaction in all (between 882 and 7,078).",
            "Both, with the map (14)",
            "-4.6 (-7.0 to -2.1)",
            "-4,211 (-7,400 to -1,204)",
            "The map's own tokens counted",
            "-3,888 (-7,078 to -882)",
            "Difference in thinking",
            "310 (-900 to 1,501)",
            "Read several things in one step (off): Off: the test is not running.",
            "Calculated, not measured, for the last 30 days: Argus removed 412,000 tokens (and kept 1,904,000 out of later requests) and added 96,000, of which 12,000 by the templates for your requests (sent again 1,420,000, of which 260,000).",
            "about 1.9% less cost for the conversations it worked on, 1.8% less with the held-out ones counted.",
        ] {
            assert!(out.contains(expected), "`{expected}` missing:\n{out}");
        }
        // A metric no arm has a value for, and a test without a conversation, have no numbers.
        let row = out.lines().find(|l| l.starts_with("Tool output per request")).unwrap();
        assert_eq!(row.matches(DASH).count(), 3, "{row}");
        assert!(!out.contains("With the line (0)"), "{out}");
        let settings = &out[at("## Settings")..];
        assert!(settings.contains("Map after a compaction") && settings.contains("test: half get it, by a coin"));
        assert!(!out.contains("null") && !out.contains("NaN"), "{out}");
    }

    #[test]
    fn a_proof_with_parts_missing_or_odd_renders_what_is_there() {
        // Nothing to prove with: the medians of an older daemon stay.
        for proof in [Value::Null, json!(3), json!({}), json!({ "argus": null })] {
            let mut status = current();
            status["proof"] = proof;
            let out = render(&status, None, &opts(25, false), &header());
            assert!(
                !out.contains("## Does Argus save?") && out.contains("## Holdout"),
                "{out}"
            );
        }
        let odd = json!({ "proof": {
            "argus": { "effects": [null, { "metric": 3 }, { "metric": "cost_per_request" }], "treated": 5,
                       "effects_other_weights": "x" },
            "working_map": { "trial": { "effects": "x" }, "per_compaction": {} },
            "calculated": { "removed_once": 5, "share": -0.02 }
        } });
        let out = render(&odd, None, &opts(25, false), &header());
        assert!(out.contains("Argus: no result."), "{out}");
        assert!(
            out.contains("Argus removed 5 tokens") && out.contains("about 2.0% more cost"),
            "{out}"
        );
        assert!(!out.contains("null") && !out.contains("NaN"), "{out}");
    }

    /// The line with the calculated saving of a status with this `calculated`.
    fn calculated(c: Value) -> String {
        let status = json!({ "proof": { "window_days": 30, "argus": {}, "calculated": c } });
        let out = render(&status, None, &opts(25, false), &header());
        let line = out.lines().find(|l| l.starts_with("Calculated"));
        line.unwrap_or_else(|| panic!("no line:\n{out}")).to_string()
    }

    #[test]
    fn the_calculated_line_never_hides_that_the_templates_are_not_counted() {
        const NOT_COUNTED: &str = "The templates for your requests are not counted: they add tokens too.";
        // Records of an older version, or a daemon without the key: what is missing is said.
        for c in [
            json!({ "cost": 9, "removed_once": 500, "added_once": 40, "prompts_counted": false }),
            json!({ "cost": 9, "removed_once": 500, "added_once": 40 }),
        ] {
            let line = calculated(c);
            assert!(line.contains("and added 40 (sent again –)."), "{line}");
            assert!(line.contains(NOT_COUNTED), "{line}");
        }
        // Nothing counted is not "nothing added" while the templates are left out of it.
        let line = calculated(json!({ "cost": 9, "removed_once": 0, "added_once": 0, "prompts_counted": false }));
        assert_eq!(
            line,
            format!(
                "Calculated: Argus shortened no output and added no pack or note in the last 30 days. {NOT_COUNTED}"
            )
        );
        let nothing = json!({ "cost": 9, "removed_once": 0, "added_once": 0, "prompts_counted": true });
        assert_eq!(
            calculated(nothing),
            "Calculated: Argus removed and added nothing in the last 30 days."
        );
        let empty = json!({ "cost": 0.0, "removed_once": 0, "added_once": 0, "prompts_counted": false });
        assert_eq!(
            calculated(empty),
            "Calculated: no conversation to count in the last 30 days."
        );
    }

    /// One new conversation counts its templates, 27 older ones do not: that is said
    /// in the daemon's words, after the share it is about.
    #[test]
    fn the_calculated_line_warns_as_long_as_one_conversation_misses_its_templates() {
        const NOTE: &str =
            "27 of 28 conversations do not count all templates for your requests yet, so the real saving is smaller.";
        let with = |note: &str, removed: i64| {
            calculated(json!({
                "cost": 9, "removed_once": removed, "added_once": 0, "share": 0.061, "share_of_all": 0.05,
                "prompts_counted": true, "conversations": 28, "prompts_missing": 27, "prompts_note": note
            }))
        };
        let line = with(NOTE, 500);
        assert!(
            line.contains(&format!(
                "5.0% less with the held-out ones counted. {NOTE} It does not see cold caches"
            )),
            "{line}"
        );
        assert!(!line.contains("are not counted"), "said once: {line}");
        // Nothing moved, and nobody knows what the templates added.
        assert_eq!(
            with(NOTE, 0),
            format!("Calculated: Argus shortened no output and added no pack or note in the last 30 days. {NOTE}")
        );
        // Every conversation counts them.
        assert_eq!(
            with("", 0),
            "Calculated: Argus removed and added nothing in the last 30 days."
        );
        assert!(!with("", 500).contains("templates for your requests yet"));
    }

    #[test]
    fn the_calculated_line_names_the_part_of_the_templates() {
        let with = |once: i64, later: i64| {
            calculated(json!({
                "cost": 9, "removed_once": 5, "removed_later": 6, "added_once": 700, "added_later": 800,
                "prompts_once": once, "prompts_later": later, "prompts_counted": true
            }))
        };
        let line = with(90, 100);
        assert!(
            line.contains("added 700, of which 90 by the templates for your requests (sent again 800, of which 100)."),
            "{line}"
        );
        assert!(!line.contains("not counted"), "{line}");
        // A template can make a message shorter, and then it is no part of what was added.
        let line = with(-90, -100);
        assert!(
            line.contains("added 700 (sent again 800); the templates for your requests are counted in it and took 90 away (later 100)."),
            "{line}"
        );
        let line = with(0, 0);
        assert!(
            line.contains("added 700 (sent again 800), none of it by the templates for your requests."),
            "{line}"
        );
        // A copy only sends again what its parent changed.
        let copy = calculated(json!({ "cost": 9, "removed_once": 0, "removed_later": 70, "prompts_counted": true }));
        assert!(copy.contains("kept 70 out of later requests"), "{copy}");
    }

    #[test]
    fn what_was_added_names_the_templates_too() {
        let out = render(&current(), None, &opts(25, false), &header());
        let row = out
            .lines()
            .find(|line| line.contains("Added to requests"))
            .expect("the card");
        assert!(row.contains("1,000"), "{row}");
        assert!(row.contains("templates for your requests"), "{row}");
        assert!(row.contains("all stored sessions that were not held out"), "{row}");
        assert!(!out.contains("Packs sent"), "more than packs is in that number");
        assert!(
            out.contains("1,000 tokens of packs, notes and (in newer records) templates for your requests sent over all requests"),
            "{out}"
        );
    }

    #[test]
    fn a_blocked_test_shows_the_daemon_s_words() {
        let mut status = proven();
        status["settings"]["inject_context"] = json!(false);
        status["settings"]["batch_reads"] = json!("on");
        for key in ["working_map", "batch_reads"] {
            status["proof"][key] =
                json!({ "verdict": "blocked", "headline": "Not sent: \"Add graph context\" is off.", "detail": "" });
        }
        let out = render(&status, None, &opts(25, false), &header());
        for expected in [
            "Map after a compaction (test: half get it, by a coin): Not sent: \"Add graph context\" is off.",
            "Read several things in one step (on for all): Not sent: \"Add graph context\" is off.",
        ] {
            assert!(out.contains(expected), "`{expected}` missing:\n{out}");
        }
    }

    #[test]
    fn a_difference_that_rounds_to_nothing_has_no_sign() {
        let mut status = proven();
        status["proof"]["working_map"]["trial"]["effects"] = json!([
            { "metric": "find_calls", "difference": -0.04, "low": -1.5, "high": 1.5 },
            { "metric": "find_tokens", "difference": -0.4, "low": -90.0, "high": 80.0 }
        ]);
        let out = render(&status, None, &opts(25, false), &header());
        assert!(out.contains("0.0 (-1.5 to 1.5)") && !out.contains("-0.0"), "{out}");
        assert!(out.contains("0 (-90 to 80)") && !out.contains("-0 ("), "{out}");
        // An older daemon gives no net difference and none in thinking: no row for them.
        assert!(
            !out.contains("The map's own tokens counted") && !out.contains("in thinking"),
            "{out}"
        );
    }

    #[test]
    fn values_without_a_difference_are_said_to_prove_nothing() {
        const FEW: &str = "Without a difference these values prove nothing";
        const PER_REQUEST: &str = "count only conversations with at least 10 requests";
        let mut status = proven();
        let out = render(&status, None, &opts(25, false), &header());
        assert!(!out.contains(FEW) && out.contains(PER_REQUEST), "{out}");
        status["proof"]["argus"]["effects"] = json!([]);
        let out = render(&status, None, &opts(25, false), &header());
        assert!(out.contains(FEW) && out.contains(PER_REQUEST), "{out}");
    }

    #[test]
    fn older_and_empty_statuses_render_without_null() {
        let old = render(&v004(), None, &opts(25, false), &header());
        assert!(!old.contains("null"), "{old}");
        assert!(old.contains("daemon v0.0.4"), "{old}");
        assert!(old.contains("Add a health endpoint"), "{old}");
        // A session of v0.0.4 had no request count: unknown, not 0.
        let row = old
            .lines()
            .find(|l| l.starts_with("Add a health endpoint"))
            .expect("session row");
        assert!(
            row["Add a health endpoint".len()..].trim_start().starts_with('–'),
            "{row}"
        );
        // Fields v0.0.4 did not have are left out, not shown as 0 or null.
        assert!(
            !old.contains("too_large") && !old.contains("larger than a follow-up pack"),
            "{old}"
        );
        assert!(!old.contains("Tokens of graph context in one request"), "{old}");
        assert!(old.contains("review"), "{old}");
        let empty = render(&json!({}), None, &opts(25, true), &header());
        assert!(!empty.contains("null"), "{empty}");
        assert!(empty.contains("daemon unknown"), "{empty}");
        assert!(!empty.contains("## "), "no section without data:\n{empty}");
        // Values of the wrong type are skipped as well.
        let odd = json!({ "sessions": "x", "repos": 3, "modes": [1, null], "holdout": [], "rules": [{}], "packs": {} });
        let out = render(&odd, Some(&json!({})), &opts(25, false), &header());
        assert!(!out.contains("null"), "{out}");
    }

    #[test]
    fn redact_removes_tasks_and_home_paths_everywhere() {
        let mut status = current();
        let mut w = whatif();
        redact(&mut status, Some(&mut w), Some(HOME));
        let text = render(&status, Some(&w), &opts(25, true), &header());
        let json = json_text(&status, Some(&w), true).unwrap();
        for out in [&text, &json] {
            for secret in [
                "tester",
                "widget factory",
                "flaky checkout",
                "/srv/scratch",
                "gateway.example.test",
                "aaaa1111",
                "bbbb2222",
            ] {
                assert!(!out.contains(secret), "`{secret}` left in:\n{out}");
            }
        }
        assert!(text.contains("Redacted: task texts"), "{text}");
        // Labels follow the table (most input first) and are the same in every section.
        assert!(text.contains("session 1: 60 requests"), "long note:\n{text}");
        assert!(text.contains("- session 1 (60 requests"), "what-if:\n{text}");
        assert!(text.contains("session 2  "), "table:\n{text}");
        let table = &text[text.find("## Sessions").unwrap()..text.find("Long sessions:").unwrap()];
        assert!(
            table.find("session 1").unwrap() < table.find("session 2").unwrap(),
            "{table}"
        );
        // Paths become their last component, in the failed folder's error and the bulky warning too.
        assert!(
            text.contains("failed: cannot read main.rs: permission denied"),
            "{text}"
        );
        assert!(text.contains("Add /blobs/ to .gitignore"), "{text}");
        // Folder names are labels, in graph directories too.
        assert!(!text.contains("demo-app") && !json.contains("demo-app"), "{text}");
        assert!(text.contains("folder 1"), "{text}");
        assert!(text.contains("Settings error: cannot parse daemon.json"), "{text}");
        // Numbers are kept.
        assert!(text.contains("1,234,567") && text.contains("9,600,000"), "{text}");
        assert!(json.contains("\"redacted\": true"), "{json}");
    }

    #[test]
    fn sessions_option_limits_rows_and_says_how_many_are_left_out() {
        let out = render(&current(), None, &opts(1, false), &header());
        let table = &out[out.find("## Sessions").unwrap()..out.find("Long sessions:").unwrap()];
        assert!(table.contains("Investigate the flaky checkout test  "), "{table}");
        assert!(!table.contains("Rename the widget factory"), "{table}");
        assert!(table.contains("2 of 3 sessions left out"), "{table}");
        let all = render(&current(), None, &opts(25, false), &header());
        assert!(all.contains("0 of 3 sessions left out"), "{all}");
    }

    #[test]
    fn json_round_trips_with_the_whatif_under_its_key() {
        let status = current();
        let out = json_text(&status, Some(&whatif()), false).unwrap();
        let mut back: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(back[WHATIF_KEY], whatif());
        back.as_object_mut().unwrap().remove(WHATIF_KEY);
        assert_eq!(back, status);
        let plain: Value = serde_json::from_str(&json_text(&status, None, false).unwrap()).unwrap();
        assert_eq!(plain, status);
    }

    #[test]
    fn what_argus_wrap_shortened_has_a_card_once_there_is_some() {
        let with = |wrapped: Value| {
            let mut out = String::new();
            write_cards(&mut out, &json!({ "wrapped": wrapped }));
            out
        };
        let out = with(json!({ "commands": 1200, "tokens_before": 2_000_000, "tokens_after": 500_000, "opened": 14 }));
        assert!(
            out.contains("Shortened before Codex  1,500,000  1,200 outputs, 75% smaller"),
            "{out}"
        );
        assert!(out.contains("whole output opened 14 times"), "{out}");
        assert_eq!(with(json!({ "commands": 0, "tokens_before": 0 })), "");
        assert_eq!(with(Value::Null), "");
    }

    #[test]
    fn helpers_format_like_the_page() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(-1234567), "-1,234,567");
        assert_eq!(pct(Some(1.0), Some(3.0)), "33%");
        assert_eq!(pct(Some(1.0), Some(0.0)), DASH);
        assert_eq!(rate(Some(0.1234)), "12.3%");
        assert_eq!(size(52_428_800.0), "50 MB");
        assert_eq!(size(512.0), "512 B");
        assert_eq!(
            clean_task("Use [$skill](/a/b/SKILL.md) and [@file](x.rs)\nnow [not](a)"),
            "Use $skill and @file now [not](a)"
        );
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, None));
        assert_eq!(utc_parts(1_767_225_600), (2026, 1, 1, 0, 0, None));
    }

    #[test]
    fn redaction_of_free_text_paths() {
        let r = Redactor {
            labels: HashMap::new(),
            roots: vec!["/srv/My Work/app".into(), "/srv/code/app".into()],
            home: Some(HOME.into()),
            names: Vec::new(),
        };
        assert_eq!(r.text("see /Users/tester/a/b.rs:12."), "see b.rs:12.");
        assert_eq!(r.text("home is /Users/tester, done"), "home is ~, done");
        assert_eq!(r.text("in /home/someone/x/y"), "in y");
        assert_eq!(r.text("at /srv/code/app/src/lib.rs"), "at lib.rs");
        assert_eq!(r.text("at /srv/My Work/app now"), "at app now");
        assert_eq!(r.text("/tmp/other stays"), "/tmp/other stays");
        assert_eq!(r.string("/srv/elsewhere/tool", Some("root")), "tool");
        assert_eq!(r.string("vendor/blobs", Some("path")), "vendor/blobs");
        let named = Redactor {
            labels: HashMap::new(),
            roots: Vec::new(),
            home: None,
            names: vec![
                ("Acme - Core".into(), "folder 2".into()),
                ("Acme---Core".into(), "folder 2".into()),
                ("acme-be".into(), "folder 1".into()),
            ],
        };
        assert_eq!(
            named.string("fix the acme login", Some("original")),
            "(prompt redacted)"
        );
        assert_eq!(named.string("You are ...", Some("sent")), "(prompt redacted)");
        assert_eq!(named.string("acme-be", Some("root")), "folder 1");
        assert_eq!(named.string("acme-be-008fd02f", Some("dir")), "folder 1-008fd02f");
        assert_eq!(named.string("Acme---Core-c749553b", Some("dir")), "folder 2-c749553b");
        assert_eq!(named.string("in Acme - Core today", None), "in folder 2 today");
        assert_eq!(named.string("acme-bed stays", None), "acme-bed stays");
        assert_eq!(graph_dir_name("acme-be-008fd02f"), "acme-be");
        assert_eq!(graph_dir_name("plain"), "");
        assert_eq!(inner_last("svc-acme/vendor"), "vendor");
        assert_eq!(inner_last("/svc-acme/vendor/"), "/vendor/");
        assert_eq!(shareable_url("http://127.0.0.1:8787"), "http://127.0.0.1:8787");
        assert_eq!(
            shareable_url("http://build-box.internal:8787"),
            "(daemon address redacted)"
        );
    }
}
