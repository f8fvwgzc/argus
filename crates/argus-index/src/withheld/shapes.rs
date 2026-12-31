//! What a text looks like: keys of known services, private keys, and letters that a dice gave.

use std::ops::Range;

/// How the keys of known services start, how many letters and digits follow at least, and which signs
/// can be among them.
const SHAPES: &[(&str, usize, &[u8])] = &[
    ("sk_live_", 16, b""),
    ("sk_test_", 16, b""),
    ("rk_live_", 16, b""),
    ("rk_test_", 16, b""),
    ("whsec_", 20, b""),
    ("sk-", 24, b"-_"),
    ("ghp_", 30, b""),
    ("gho_", 30, b""),
    ("ghu_", 30, b""),
    ("ghs_", 30, b""),
    ("ghr_", 30, b""),
    ("github_pat_", 40, b"_"),
    ("glpat-", 20, b"-_"),
    ("xoxa-", 24, b"-"),
    ("xoxb-", 24, b"-"),
    ("xoxp-", 24, b"-"),
    ("xoxr-", 24, b"-"),
    ("xoxs-", 24, b"-"),
    ("xapp-", 24, b"-"),
    ("AKIA", 16, b""),
    ("ASIA", 16, b""),
    ("AIza", 30, b"-_"),
    ("ya29.", 24, b"-_"),
    ("npm_", 30, b""),
    ("pypi-", 50, b"-_"),
    ("hf_", 30, b""),
    ("SG.", 50, b"-_."),
    ("dop_v1_", 40, b""),
    ("shpat_", 30, b""),
    ("shpss_", 30, b""),
    ("gsk_", 40, b""),
    ("lin_api_", 30, b""),
    ("figd_", 30, b"-_"),
    ("tvly-", 24, b"-"),
    ("xai-", 40, b""),
    ("r8_", 30, b""),
    ("sbp_", 30, b""),
    ("django-insecure-", 40, b"!@#$%^&*(-_=+)"),
    ("eyJ", 60, b"-_."),
    ("hooks.slack.com/services/", 24, b"/"),
    ("discord.com/api/webhooks/", 40, b"-_/"),
];

/// For each letter that a shape starts with, a bit for every letter that can come next.
const SECOND: [u128; 128] = {
    let mut second = [0; 128];
    let mut nth = 0;
    while nth < SHAPES.len() {
        let start = SHAPES[nth].0.as_bytes();
        second[start[0] as usize] |= 1 << start[1];
        nth += 1;
    }
    second
};

/// Whether a shape starts with these two letters. Nearly every word of a text ends here.
fn starts_a_shape(first: u8, second: u8) -> bool {
    first.is_ascii() && second.is_ascii() && (SECOND[usize::from(first)] >> second) & 1 == 1
}

/// What a key has in it that somebody typed to show how one looks: `sk-ant-FAKE-0123456789`. Among
/// letters that a dice gave they are as good as never found.
const MADE_UP: &[&str] = &[
    "example",
    "sample",
    "fake",
    "dummy",
    "test",
    "your",
    "placeholder",
    "redacted",
    "canary",
    "sentinel",
    "fixture",
    "secret",
    "1234",
    "abcd",
    "0000",
    "xxxx",
];

/// The keys of known services in a text, by their shape. A place for one (`sk_live_xxxxxxxx`,
/// `sk-your-key`) is none: a key has digits, and many different letters.
pub(super) fn known_keys(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    // How far a key was looked for without one, and how many bytes were read for that.
    let mut looked = 0;
    let mut read = 0;
    while at + 1 < bytes.len() {
        let is_word = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        if !is_word || !starts_a_shape(bytes[at], bytes[at + 1]) {
            at += 1;
            continue;
        }
        let mut near = 0;
        let found = SHAPES.iter().find_map(|shape| key_end(&bytes[at..], shape, &mut near));
        if let Some(length) = found {
            out.push(at..at + length);
            at += length;
            continue;
        }
        read = if at < looked { read + near } else { near };
        looked = looked.max(at + near);
        if read > READ_AGAIN {
            // One word in which a key begins again and again: nobody reads that, and to look at
            // each of them would take minutes.
            out.push(at..looked);
            (at, read) = (looked, 0);
            continue;
        }
        at += 1;
    }
    out
}

/// So many bytes of one word are read for keys that begin in it and are none.
const READ_AGAIN: usize = 4 * LONGEST_KEY;

/// `read`: how many bytes were looked at.
fn key_end(text: &[u8], (start, least, signs): &(&str, usize, &[u8]), read: &mut usize) -> Option<usize> {
    let rest = text.strip_prefix(start.as_bytes())?;
    let is_part = |b: &u8| b.is_ascii_alphanumeric() || signs.contains(b);
    // A run that is longer than any key is none, and is not read to its end from each place in it.
    let near = &rest[..rest.len().min(LONGEST_KEY + 1)];
    let length = near.iter().position(|b| !is_part(b)).unwrap_or(near.len());
    *read = (*read).max(start.len() + length);
    if length > LONGEST_KEY {
        return None;
    }
    // The point at the end of a sentence is no part of the key.
    let length = rest[..length].iter().rposition(u8::is_ascii_alphanumeric)? + 1;
    let body = &rest[..length];
    let mut seen = [false; 256];
    body.iter().for_each(|b| seen[*b as usize] = true);
    let is_mixed = body.iter().any(u8::is_ascii_digit) && seen.iter().filter(|s| **s).count() >= 8;
    let fits = match *start {
        // A class can start like this too: `sk-circle-fade-delay-3`.
        "sk-" => body.iter().any(u8::is_ascii_uppercase) && body.iter().any(u8::is_ascii_lowercase),
        "AKIA" | "ASIA" => length == 16 && !body.iter().any(u8::is_ascii_lowercase),
        // A signed token has three parts with a point between them, and the last one is long.
        "eyJ" => {
            let mut parts = body.split(|b| *b == b'.');
            parts.clone().count() >= 3 && parts.nth(2).is_some_and(|signature| signature.len() >= 40)
        }
        _ => true,
    };
    (length >= *least && is_mixed && fits && !is_made_up(body)).then_some(start.len() + length)
}

fn is_made_up(key: &[u8]) -> bool {
    let key = String::from_utf8_lossy(key).to_ascii_lowercase();
    MADE_UP.iter().any(|part| key.contains(part))
}

/// Whether a word is made of letters and digits as a dice gives them. Names change from small to
/// large letters now and then, a random text at every second letter. Hashes and ids, which stand in
/// many files and are no secret, are plain.
pub(super) fn is_random(word: &str) -> bool {
    let is_named_hash = ["sha1", "sha256", "sha384", "sha512"]
        .iter()
        .any(|hash| word.starts_with(hash));
    !is_named_hash
        && word.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| {
            let is_hash =
                matches!(run.len(), 24 | 32 | 40 | 56 | 64 | 96 | 128) && run.bytes().all(|b| b.is_ascii_hexdigit());
            let has_digit = run.bytes().any(|b| b.is_ascii_digit());
            let has_both = run.bytes().any(|b| b.is_ascii_uppercase()) && run.bytes().any(|b| b.is_ascii_lowercase());
            let is_mixed = match (has_both, has_digit) {
                (true, true) => pieces(run) * 16 > run.len() * 5,
                (true, false) => pieces(run) * 5 > run.len() * 2,
                (false, true) => pieces(run) > 5.max(run.len() / 5),
                (false, false) => false,
            };
            run.len() >= 20 && !is_hash && is_mixed
        })
}

/// Of how many words a name without blanks is made: 5 of `Is64BitOperatingSystem`.
pub(super) fn pieces(name: &str) -> usize {
    let bytes = name.as_bytes();
    let starts = |at: &usize| {
        let (before, this) = (bytes[at - 1], bytes[*at]);
        let is_next_small = bytes.get(at + 1).is_some_and(u8::is_ascii_lowercase);
        before.is_ascii_digit() != this.is_ascii_digit()
            || this.is_ascii_uppercase() && (before.is_ascii_lowercase() || is_next_small)
    };
    1 + (1..bytes.len()).filter(starts).count()
}

/// No private key is longer.
const LONGEST_KEY: usize = 16_000;
/// The letters of a line of a key at least, but for the last one.
const KEY_LINE: usize = 16;

/// The keys in a text that are written between `-----BEGIN PRIVATE KEY-----` and its end. The first
/// line alone, as code that looks for a key has it, is none, and a public key may be known.
pub(super) fn written_keys(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find("-----BEGIN ") {
        let begin = from + found + "-----BEGIN ".len();
        from = begin;
        let Some(label) = text[begin..].find("-----").filter(|end| {
            let label = &text[begin..begin + end];
            label.contains(" KEY") && !label.contains("PUBLIC")
        }) else {
            continue;
        };
        let start = begin + label + "-----".len();
        let Some(lines) = lines_of_key(&text[start..]) else {
            continue;
        };
        // An end that is far away, or behind the start of another key, is not the one of this.
        let near = &text[start..text.floor_char_boundary(start + LONGEST_KEY + "-----END".len())];
        let ended = near
            .find("-----END")
            .filter(|end| *end < LONGEST_KEY && !near[..*end].contains("-----BEGIN "));
        let end = start + ended.unwrap_or(lines);
        out.push(start..end);
        from = end;
    }
    out
}

/// Where the lines of a key end that starts here: long runs of letters and digits with line breaks
/// between them, which can be written as `\n`. `None` when no such line follows.
fn lines_of_key(text: &str) -> Option<usize> {
    let mut end = None;
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(is_between_lines);
        while let Some(more) = rest.strip_prefix("\\n").or_else(|| rest.strip_prefix("\\r")) {
            rest = more.trim_start_matches(is_between_lines);
        }
        // A key with a password of its own says so first.
        let is_head = rest.starts_with("Proc-Type:") || rest.starts_with("DEK-Info:");
        let is_letter = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
        let length = match is_head {
            true => rest.find(['\n', '\\']).unwrap_or(rest.len()),
            false => rest.bytes().take_while(is_letter).count(),
        };
        if !is_head && length < KEY_LINE {
            return end;
        }
        rest = &rest[length..];
        end = Some(text.len() - rest.len());
    }
}

fn is_between_lines(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '+' | ',')
}
