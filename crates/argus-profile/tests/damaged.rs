//! Files that are cut off, changed or made to do harm: an error with a sentence,
//! or a profile, and never a panic.

use argus_profile::{format_of, layout, map, read, read_with_symbols, Format, MAX_BYTES, MAX_DEPTH, MAX_NODES};
use std::io::Write;
use std::path::Path;

/// One small file of every format, as the tools write them. All of the code in them is invented.
const FILES: &[(&str, Format, &[u8])] = &[
    ("shop.folded", Format::Folded, include_bytes!("fixtures/shop.folded")),
    (
        "shop.speedscope.json",
        Format::Speedscope,
        include_bytes!("fixtures/shop.speedscope.json"),
    ),
    (
        "shop-evented.speedscope.json",
        Format::Speedscope,
        include_bytes!("fixtures/shop-evented.speedscope.json"),
    ),
    (
        "shop.cpuprofile",
        Format::CpuProfile,
        include_bytes!("fixtures/shop.cpuprofile"),
    ),
    ("shop.pprof", Format::Pprof, include_bytes!("fixtures/shop.pprof")),
    (
        "shop.samply.json",
        Format::Firefox,
        include_bytes!("fixtures/shop.samply.json"),
    ),
];
const SYMBOLS: &[u8] = include_bytes!("fixtures/shop.samply.syms.json");

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    out.write_all(bytes).unwrap();
    out.finish().unwrap()
}

fn unpacked(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    match std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(bytes), &mut out) {
        Ok(_) => out,
        Err(_) => bytes.to_vec(),
    }
}

/// Reads, maps and draws. Returns the error as a person sees it.
fn try_all(bytes: &[u8]) -> Result<(), String> {
    let profile = read_with_symbols(bytes, Some(SYMBOLS)).map_err(|e| format!("{e:#}"))?;
    assert!(profile.nodes.len() <= MAX_NODES);
    assert!(profile.nodes.iter().all(|n| n.depth as usize <= MAX_DEPTH));
    assert!(profile.total() > 0.0 && profile.total().is_finite());
    map(&profile, &[], Path::new("/nowhere"));
    layout(&profile, 1000.0);
    Ok(())
}

#[test]
fn every_format_is_found_by_its_content() {
    for (name, format, bytes) in FILES {
        assert_eq!(format_of(bytes).unwrap(), *format, "{name}");
        assert_eq!(format_of(&gzip(&unpacked(bytes))).unwrap(), *format, "{name}, packed");
        assert_eq!(
            read_with_symbols(bytes, Some(SYMBOLS)).unwrap().format,
            *format,
            "{name}"
        );
    }
}

#[test]
fn files_cut_anywhere_are_an_error_or_a_shorter_profile() {
    for (name, format, bytes) in FILES {
        let plain = unpacked(bytes);
        let step = (plain.len() / 400).max(1);
        for end in (0..plain.len()).step_by(step) {
            let result = try_all(&plain[..end]);
            // A list of stacks stays one when it is cut between two lines; JSON never does.
            let may_be_read = matches!(format, Format::Folded | Format::Pprof) || end + 2 >= plain.len();
            match result {
                Ok(()) => assert!(may_be_read, "{name} cut at {end}"),
                Err(e) => assert!(e.ends_with(['.', ')']) && e.len() > 15, "{name} cut at {end}: {e}"),
            }
        }
        let packed = gzip(&plain);
        for end in (2..packed.len()).step_by((packed.len() / 100).max(1)) {
            let error = read(&packed[..end]).unwrap_err().to_string();
            assert!(error.contains("cut off") || error.contains("empty"), "{name}: {error}");
        }
    }
}

/// A generator of numbers that are the same on every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }
}

#[test]
fn changed_files_do_not_panic() {
    let mut numbers = Numbers(0x9e37_79b9_7f4a_7c15);
    let words: &[&[u8]] = &[
        b"-1",
        b"null",
        b"1e308",
        b"99999999999999999999",
        b"[]",
        b"{}",
        b"\"\"",
        b"\\u0000",
        b"<",
        b"\xff\xff",
        b"::",
        b"0",
    ];
    for (name, _, bytes) in FILES {
        let plain = unpacked(bytes);
        for round in 0..1500 {
            let mut changed = plain.clone();
            for _ in 0..=numbers.next(3) {
                let at = numbers.next(changed.len());
                match numbers.next(4) {
                    0 => changed[at] = numbers.next(256) as u8,
                    1 => changed[at] = changed[at].wrapping_add(1),
                    2 => {
                        let end = (at + 1 + numbers.next(8)).min(changed.len());
                        changed.drain(at..end);
                    }
                    _ => {
                        let word = words[numbers.next(words.len())];
                        let end = (at + numbers.next(3)).min(changed.len());
                        changed.splice(at..end, word.iter().copied());
                    }
                }
            }
            if let Err(error) = try_all(&changed) {
                assert!(!error.is_empty(), "{name} round {round}");
            }
        }
    }
}

#[test]
fn files_that_are_no_profile_say_what_they_are() {
    let cases: &[(&[u8], &str)] = &[
        (b"", "The file is empty."),
        (b"  \n ", "The file is empty."),
        (b"PERFILE2\0\0", "perf.data"),
        (b"FLR\0\0\x02", "Java Flight Recorder"),
        (b"{\xe9\x03\0\0\0a.py", "cProfile"),
        (b"<svg width=\"100\">", "drawing"),
        (b"<?xml version=\"1.0\"?><svg/>", "drawing"),
        (b"Analysis of sampling shop (pid 7)", "macOS `sample`"),
        (b"heap profile: 1: 2 [3: 4] @ heap/1", "go tool pprof -proto"),
        (b"{\"traceEvents\":[]}", "Chrome trace"),
        (b"[{\"ph\":\"X\"}]", "Chrome trace"),
        (b"{\"head\":{},\"samples\":[]}", "heap profile"),
        (b"{\"name\":\"shop\"}", "not a profile of a known format"),
        (b"hello world", "not a profile of a known format"),
        (b"\x7fELF\x02\x01", "not a profile of a known format"),
        (b"{\"nodes\":[", "cut off or damaged"),
        (b"\x1f\x8b\x08", "cut off or damaged"),
    ];
    for (bytes, expected) in cases {
        let error = read(bytes).unwrap_err().to_string();
        assert!(error.contains(expected), "{error} / {expected}");
    }
}

#[test]
fn a_file_that_unpacks_to_more_than_the_limit_is_refused() {
    let line = b"main;total 1\n".repeat(1 << 16);
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    while out.get_ref().len() < 1 << 20 && out.total_in_estimate() <= MAX_BYTES + line.len() {
        out.write_all(&line).unwrap();
    }
    let packed = out.finish().unwrap();
    assert!(packed.len() < 4 << 20);
    assert_eq!(
        read(&packed).unwrap_err().to_string(),
        "The file is larger than 64 MB unpacked."
    );
    assert_eq!(
        read(&vec![b'a'; MAX_BYTES + 1]).unwrap_err().to_string(),
        "The file is larger than 64 MB."
    );
}

/// The encoder does not count what it was given.
trait Given {
    fn total_in_estimate(&self) -> usize;
}

impl Given for flate2::write::GzEncoder<Vec<u8>> {
    fn total_in_estimate(&self) -> usize {
        // Repeated lines pack about 200 to 1, so this is never too high.
        self.get_ref().len() * 150
    }
}

#[test]
fn deep_and_wide_files_stay_in_their_limits() {
    let deep = format!("{} 3\nmain 1\n", "walk;".repeat(1_000_000));
    let profile = read(deep.as_bytes()).unwrap();
    assert_eq!((profile.total(), profile.cut), (4.0, 1));
    assert_eq!(profile.nodes.iter().map(|n| n.depth as usize).max(), Some(MAX_DEPTH));
    assert_eq!(layout(&profile, 1000.0).len(), MAX_DEPTH + 2);

    let mut wide = String::new();
    for i in 0..120_000u32 {
        wide.push_str(&format!("main;f{};g{i} {}\n", i % 400, 1 + i % 13));
    }
    let profile = read(wide.as_bytes()).unwrap();
    assert!(profile.nodes.len() <= MAX_NODES && profile.folded > 70_000);
    assert!(profile.notes[0].starts_with(&profile.folded.to_string()));

    // Nested lists in a field that is skipped, in one that is read, and in brackets of a name.
    let nested = format!("{}{}", "[".repeat(500_000), "]".repeat(500_000));
    assert!(read(format!("{{\"nodes\":{nested}}}").as_bytes()).is_err());
    assert!(read(format!("{{\"other\":{nested}}}").as_bytes()).is_err());
    read(format!("{}::f{} 1\n", "<".repeat(300_000), ">".repeat(300_000)).as_bytes()).unwrap();
}

#[test]
fn a_chain_of_calls_as_long_as_the_file_is_read_without_recursion() {
    let mut nodes = String::new();
    for i in 1..60_000 {
        nodes.push_str(&format!(
            r#"{{"id":{i},"callFrame":{{"functionName":"walk","url":"","lineNumber":1}},"children":[{}]}},"#,
            i + 1
        ));
    }
    let text = format!(r#"{{"nodes":[{nodes}{{"id":60000,"callFrame":{{"functionName":"walk"}},"hitCount":7}}]}}"#);
    let profile = read(text.as_bytes()).unwrap();
    assert_eq!((profile.total(), profile.cut), (7.0, 1));
    map(&profile, &[], Path::new("/nowhere"));
}
