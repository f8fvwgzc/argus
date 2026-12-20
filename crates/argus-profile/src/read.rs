//! From the bytes of a file to a [`Profile`].

mod cpuprofile;
mod firefox;
mod folded;
mod pprof;
mod speedscope;

use crate::profile::{Format, Profile, MAX_BYTES};
use anyhow::{anyhow, bail, ensure, Result};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;
use std::borrow::Cow;
use std::io::Read;

/// Reads a profile of any known format; the content says which one it is.
pub fn read(bytes: &[u8]) -> Result<Profile> {
    read_with_symbols(bytes, None)
}

/// As [`read`], with the `.syms.json` file that samply writes beside a recording
/// (`samply record --unstable-presymbolicate`). Other formats do not use it.
pub fn read_with_symbols(bytes: &[u8], symbols: Option<&[u8]>) -> Result<Profile> {
    let bytes = unpack(bytes)?;
    match sniff(&bytes)? {
        Format::Folded => folded::read(&bytes),
        Format::Speedscope => speedscope::read(&bytes),
        Format::CpuProfile => cpuprofile::read(&bytes),
        Format::Pprof => pprof::read(&bytes),
        Format::Firefox => firefox::read(&bytes, symbols),
    }
}

/// The format of a file by its content, packed with gzip or not.
pub fn format_of(bytes: &[u8]) -> Result<Format> {
    sniff(&unpack(bytes)?)
}

/// Reads collapsed stacks: one `a;b;c 12` per line.
pub fn folded(bytes: &[u8]) -> Result<Profile> {
    folded::read(&unpack(bytes)?)
}

/// Reads a speedscope file, sampled or evented.
pub fn speedscope(bytes: &[u8]) -> Result<Profile> {
    speedscope::read(&unpack(bytes)?)
}

/// Reads a `.cpuprofile` of V8.
pub fn cpuprofile(bytes: &[u8]) -> Result<Profile> {
    cpuprofile::read(&unpack(bytes)?)
}

/// Reads a pprof file, gzipped or not.
pub fn pprof(bytes: &[u8]) -> Result<Profile> {
    pprof::read(&unpack(bytes)?)
}

/// Reads a processed profile of the Firefox Profiler or of samply, with samply's
/// `.syms.json` when there is one.
pub fn firefox(bytes: &[u8], symbols: Option<&[u8]>) -> Result<Profile> {
    firefox::read(&unpack(bytes)?, symbols)
}

const GZIP: &[u8] = b"\x1f\x8b";

/// The bytes without gzip. Never holds more than [`MAX_BYTES`] and one, however
/// much the file unpacks to.
fn unpack(bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    let limit = MAX_BYTES >> 20;
    ensure!(!bytes.is_empty(), "The file is empty.");
    ensure!(bytes.len() <= MAX_BYTES, "The file is larger than {limit} MB.");
    if !bytes.starts_with(GZIP) {
        return Ok(Cow::Borrowed(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)));
    }
    let mut unpacked = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut unpacked)
        .map_err(|e| anyhow!("The gzip file is cut off or damaged: {e}."))?;
    ensure!(
        unpacked.len() <= MAX_BYTES,
        "The file is larger than {limit} MB unpacked."
    );
    ensure!(!unpacked.is_empty(), "The gzip file is empty.");
    Ok(Cow::Owned(unpacked))
}

/// The keys at the top of the JSON files a profiler writes. Their values are skipped.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Keys {
    nodes: Option<IgnoredAny>,
    shared: Option<IgnoredAny>,
    profiles: Option<IgnoredAny>,
    threads: Option<IgnoredAny>,
    meta: Option<IgnoredAny>,
    /// V8's heap profile: one tree, no samples.
    head: Option<IgnoredAny>,
    #[serde(rename = "traceEvents")]
    trace_events: Option<IgnoredAny>,
}

const KNOWN: &str = "folded stacks, speedscope, V8 .cpuprofile, pprof, and Firefox Profiler or samply JSON";

/// How files begin that hold a profile this crate does not read, and what to do instead.
const OTHERS: &[(&[u8], &str)] = &[
    (b"PERFILE2", "This is a perf.data file. Turn it into folded stacks first: `perf script | stackcollapse-perf.pl`."),
    (b"FLR\0", "This is a Java Flight Recorder file. Turn it into folded stacks first, or record with async-profiler's `collapsed` output."),
    (b"Analysis of sampling", "This is a text report of macOS `sample`. Record with samply instead."),
    (b"heap profile:", "This is Go's old text format. Write it anew first: `go tool pprof -proto <program> <file>`."),
    (b"<?xml", "This is a drawing or another XML file, not a recording. Import the file the drawing was made from."),
    (b"<svg", "This is a drawing, not a recording. Import the file the drawing was made from."),
    (b"<!DOCTYPE", "This is a web page, not a recording. Import the file the page was made from."),
];

fn sniff(bytes: &[u8]) -> Result<Format> {
    for (start, sentence) in OTHERS {
        ensure!(!bytes.starts_with(start), "{sentence}");
    }
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let body = &bytes[start..];
    ensure!(!body.is_empty(), "The file is empty.");
    // Python's marshal format writes a dictionary as `{` and marks its first key with a high bit.
    ensure!(
        !(body[0] == b'{' && body.get(1).is_some_and(|b| *b >= 0x80)),
        "This looks like the output of Python's cProfile. It holds pairs of caller and callee and no stacks, so no flame graph can be made from it. Record with py-spy instead."
    );
    if body[0] == b'{' {
        let keys: Keys = json(body)?;
        return Ok(match keys {
            Keys { meta: Some(_), threads: Some(_), .. } => Format::Firefox,
            Keys { shared: Some(_), profiles: Some(_), .. } => Format::Speedscope,
            Keys { nodes: Some(_), .. } => Format::CpuProfile,
            Keys { head: Some(_), .. } => bail!("This is a V8 heap profile. It shows the memory that is still held, not the time; it is not read yet."),
            Keys { trace_events: Some(_), .. } => bail!("This is a Chrome trace. Save the CPU profile from the JavaScript Profiler, or record with `node --cpu-prof`."),
            _ => bail!("This JSON file is not a profile of a known format. Known are {KNOWN}."),
        });
    }
    if folded::looks_folded(bytes) {
        return Ok(Format::Folded);
    }
    if pprof::looks_like(bytes) {
        return Ok(Format::Pprof);
    }
    if body[0] == b'[' && json::<IgnoredAny>(body).is_ok() {
        bail!("This JSON file holds a list, like a Chrome trace. Save a CPU profile instead, or record with `node --cpu-prof`.");
    }
    bail!("This file is not a profile of a known format, or it is cut off. Known are {KNOWN}.")
}

fn json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| {
        if e.is_data() {
            anyhow!("The JSON file does not have the expected form: {e}.")
        } else {
            anyhow!("The JSON file is cut off or damaged: {e}.")
        }
    })
}

/// A line or column as the model keeps it. Zero, negative and absurd numbers mean "not known".
fn line(number: i64) -> Option<u32> {
    u32::try_from(number).ok().filter(|n| *n > 0)
}
