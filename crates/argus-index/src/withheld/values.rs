//! What a value says by itself: that it is a number, a word, or only the name of another value.

use super::names::{is_one_of, key, tells_of_secret, Says};
use super::shapes::pieces;
use super::NOT_SHOWN;
use argus_core::split_words;
use std::ops::Range;

/// Yes and no, nothing, a type, a permission: no secret, whatever its key is called.
const HARMLESS: &str = "~ null nil none true false yes no on off read write inherit required optional string str text \
    integer int number boolean bool object array error warn ignore bearer basic include omit \\n %s %v %d {} []";
/// What the settings of an installation say most often and is no secret either.
const COMMON: &str = "info debug warning trace fatal critical notice verbose silent information all any auto default \
    local dev development test testing staging stage prod production always never public private internal external http \
    https tcp udp json utf-8 utc latest ifnotpresent clusterip nodeport loadbalancer * oauth oauth2 oidc saml jwt \
    plain sha256 sha512 hs256 rs256 es256 bcrypt argon2";

pub(super) fn is_harmless(value: &str) -> bool {
    let whole = |start, end| value.len() > 2 && value.starts_with(start) && value.ends_with(end);
    let mut letters = value.chars();
    let first = letters.next();
    value == NOT_SHOWN
        // Nothing, a bracket that opens, `*****`, `xxx`.
        || value.len() < 6 && !value.contains(char::is_alphanumeric)
        || matches!(first, Some('*' | 'x' | '.')) && letters.all(|c| Some(c) == first)
        || value.len() < 10 && is_one_of(HARMLESS, &value.to_ascii_lowercase())
        // A place for a value: `<your password>`, `%DB_PASSWORD%`, `@db.password@`.
        || whole('<', '>') && !value[1..].contains('<')
        || (whole('%', '%') || whole('@', '@')) && value[1..value.len() - 1].bytes().all(is_name_byte)
        || is_placeholder(value)
        || is_name_of_variable(value)
}

/// What an example has in the place of a value: `your-api-key-here`, `CHANGEME`, `sk-xxxx`.
fn is_placeholder(value: &str) -> bool {
    const FIRST: &str = "your change changeme replace insert dummy example placeholder todo";
    let words = split_words(value);
    let Some(first) = words.first() else { return false };
    let small = value.to_ascii_lowercase();
    small.contains("xxxx")
        || small.len() < 13 && small.ends_with("xxx")
        || is_wordy(value) && (is_one_of(FIRST, first) || first == "my" && tells_of_secret(value))
}

pub(super) fn is_common(value: &str) -> bool {
    value.len() < 13 && is_one_of(COMMON, &value.to_ascii_lowercase())
}

/// The name of a variable that holds a secret: `password_env: DB_PASSWORD`.
fn is_name_of_variable(value: &str) -> bool {
    let is_part = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    // Digits stand behind a letter or two: `S3_SECRET_KEY`.
    let is_word = |word: &str| word.len() < 5 || !word.contains(|c: char| c.is_ascii_digit());
    value.contains('_') && value.bytes().all(is_part) && value.split('_').all(is_word) && key(value) != Says::Nothing
}

/// Words with blanks between them, at least three.
pub(super) fn is_sentence(value: &str) -> bool {
    value.trim().matches(' ').count() > 1 && value.split_whitespace().all(is_wordy)
}

/// Whether an entry of `secrets: [db_password]` is the name of a secret that is written elsewhere.
pub(super) fn is_name_of_secret(list: &str, value: &str) -> bool {
    let is_name = value.bytes().all(|b| is_name_byte(b) && !b.is_ascii_digit());
    list.eq_ignore_ascii_case("secrets") && is_name && key(value) != Says::Nothing
}

/// Where a store of secrets keeps one, and how code asks for it.
const STORES: &[&str] = &["op://", "vault:", "ssm://", "sm://", "arn:aws:", "ref+", "%env("];
const HOLDERS: &[&str] = &[
    "os.environ",
    "os.getenv(",
    "process.env",
    "import.meta.env",
    "Deno.env",
    "System.getenv(",
    "env::var(",
    "getenv(",
    "env(",
    "env.",
    "secrets.",
    "var.",
    "local.",
    "data.",
    "module.",
    "inputs.",
    "steps.",
    "random_password.",
];

/// Whether a value only says where the secret is: `/run/secrets/db`, `vault:shop/db#password`,
/// `process.env.API_KEY`, `var.db_password`, `read_key(`.
pub(super) fn is_elsewhere(value: &str) -> bool {
    let is_code = |c: char| c.is_ascii_alphanumeric() || "_.[]()\"'!?:*-".contains(c);
    is_path(value) && value.matches('/').count() > 1
        || is_file(value)
        || value.ends_with('(') && value.trim_end_matches('(').bytes().all(is_name_byte) && is_wordy(value)
        || STORES.iter().any(|store| value.starts_with(store)) && !value.contains(char::is_whitespace)
        || HOLDERS.iter().any(|holder| value.starts_with(holder)) && value.chars().all(is_code) && is_wordy(value)
}

/// `/etc/shop/config`, `./data`, `~/.ssh`.
pub(super) fn is_path(value: &str) -> bool {
    let starts = ["/", "./", "../", "~/", "classpath:", "file:"];
    starts.iter().any(|start| value.starts_with(start)) && !value.contains(char::is_whitespace) && is_wordy(value)
}

/// `deploy/account.json`, `secrets/tls.key`.
fn is_file(value: &str) -> bool {
    const ENDINGS: &str = "json pem key crt cer p12 pfx jks txt env yaml yml toml xml conf ini js ts py rb sh";
    let ending = value.rsplit_once('.').map_or("", |(_, ending)| ending);
    value.contains('/') && !value.contains(char::is_whitespace) && is_one_of(ENDINGS, ending) && is_wordy(value)
}

/// How many tokens a model may use, in a list of settings that is not about keys: `tokens: 4096`.
pub(super) fn is_count(name: &str, value: &str) -> bool {
    super::names::is_tokens(name) && value.len() < 13 && is_measure(value)
}

pub(super) fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// Letters that go with a number: units, and the names of steps in a version.
const UNITS: &str = "ms s m h d w y us ns min sec k g t kb mb gb tb kib mib gib ki mi gi ti px em rem vh vw pt hz khz \
    mhz ghz x cpu am pm z alpha beta rc pre post dev snapshot release final ga alpine slim bullseye bookworm buster \
    jammy noble lts latest jre jdk";

/// A number, with or without a unit, a version, a mapping of ports, a date: `8080`, `30s`, `^1.2.3`,
/// `5432:5432`, `16-alpine`.
pub(super) fn is_measure(value: &str) -> bool {
    let number = value.trim_start_matches(['^', '~', '<', '>', '=', ' ', 'v', '+', '-', '.']);
    let is_sign = |c: char| matches!(c, '.' | ',' | ':' | '_' | '-' | '+' | '*' | '/' | '%' | ' ');
    value.len() <= 40
        && number.starts_with(|c: char| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_alphanumeric() || is_sign(c))
        && number
            .split(|c: char| !c.is_ascii_alphabetic())
            .all(|letters| letters.is_empty() || is_one_of(UNITS, &letters.to_ascii_lowercase()))
}

/// Whether people wrote it: words, short numbers, and names like `s3`. What a machine makes has digits
/// between its letters, or a large letter at every second place.
pub(super) fn is_wordy(value: &str) -> bool {
    value.len() <= 200
        && value.split(|c: char| !c.is_alphanumeric()).all(|run| {
            let letters = run.chars().count();
            match run.contains(|c: char| c.is_ascii_digit()) {
                true => letters <= 4,
                false => letters <= 20 && (letters < 8 || pieces(run) * 3 <= letters),
            }
        })
}

/// Where the path of an address starts, behind `https://host`.
pub(super) fn path_of(address: &str) -> Option<usize> {
    let host = address.find("://")? + "://".len();
    Some(address[host..].find('/').map_or(address.len(), |path| host + path + 1))
}

/// `NAME=value`, `--option=value`: the name, and where the value starts.
pub(super) fn assignment(text: &str) -> Option<(&str, usize)> {
    // Only what can be a name is read: this is asked at every blank of a line.
    let sign = text.bytes().position(|b| !is_name_byte(b))?;
    let name = &text[..sign];
    let bare = name.trim_start_matches('-');
    let is_name = bare.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && bare.bytes().all(is_name_byte);
    let value = text[sign..].strip_prefix('=')?;
    (is_name && !value.is_empty() && !value.starts_with(['=', '>', '~'])).then_some((name, sign + 1))
}

/// `--password`, whose value is the next word.
pub(super) fn is_option(word: &str) -> bool {
    word.starts_with("--") && word.bytes().all(is_name_byte) && key(word) == Says::Secret
}

/// Where the password is in the word behind an option of a command: `curl -u name:password`,
/// `docker login -p password`, `mysql -ppassword`.
pub(super) fn account(option: &str, before: &str, word: &str) -> Range<usize> {
    let is_of = |commands: &[&str]| {
        let near = &before[before.floor_char_boundary(before.len().saturating_sub(LONGEST_COMMAND))..];
        let last = commands.iter().filter_map(|name| near.rfind(name)).max();
        last.is_some_and(|start| !has_ended(&near[start..]))
    };
    let start = match option {
        // `date -u +%H:%M` and `docker run --user 1000:1000` have none.
        "-u" | "--user" if is_of(&["curl", "wget"]) => word.find(':').map(|colon| colon + 1),
        "-p" if is_of(&[" login ", "sshpass "]) => Some(0),
        _ if word.starts_with("-p") && is_of(&["mysql", "mariadb"]) => Some(2),
        _ => None,
    };
    let start = start.filter(|start| !is_measure(&word[*start..])).unwrap_or(word.len());
    start..word.len()
}

/// `-u` in front of the next line, or of the next entry of a list: `["curl", "-u", "`.
pub(super) fn last_word(before: &str) -> &str {
    let near = &before[before.floor_char_boundary(before.len().saturating_sub(100))..];
    let is_between = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '\\');
    let word = near.trim_end_matches(|c: char| is_between(c) || c == '-');
    word.rsplit(is_between).next().unwrap_or(word)
}

/// The name of a command is looked for so far in front of its option.
const LONGEST_COMMAND: usize = 2000;

/// Whether another command begins somewhere in this text, which starts with one. A command goes
/// on behind a backslash, and where the next line starts with an option, an address or a quote.
fn has_ended(command: &str) -> bool {
    let mut chars = command.char_indices().peekable();
    let mut quote = None;
    let mut last = ' ';
    while let Some((at, c)) = chars.next() {
        let rest = &command[at + c.len_utf8()..];
        match c {
            '\\' if quote != Some('\'') => {
                // The end of a line can be two characters.
                let is_two = chars.next().is_some_and(|(_, c)| c == '\r');
                chars.next_if(|(_, c)| is_two && *c == '\n');
            }
            '"' | '\'' if quote.is_none() => quote = Some(c),
            c if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '#' if last.is_whitespace() => while chars.next_if(|(_, c)| *c != '\n').is_some() {},
            '\n' => {
                let next = rest.trim_start();
                // In a list each part has a line: `- mysql`, `- -phunter2`.
                let option = next.strip_prefix("- ").unwrap_or(next);
                let is_new = !option.is_empty() && !option.starts_with(['-', '"', '\'']) && !option.starts_with("http");
                if is_new {
                    return true;
                }
            }
            ';' | '|' => return true,
            // `?page=1&size=20`
            '&' if last.is_whitespace() || rest.starts_with(['&', ' ', '\n']) => return true,
            _ => {}
        }
        last = c;
    }
    false
}

/// The variables of a text.
#[derive(Debug, Default, PartialEq)]
pub(super) struct References {
    /// Each from its first sign to its last: `${DB_PASSWORD:-hunter2}`.
    pub whole: Vec<Range<usize>>,
    /// What only names a value: `${DB_PASSWORD:-` and `}`.
    pub known: Vec<Range<usize>>,
    /// What stands in for one that is not set, behind its name: `DB_PASSWORD` and `hunter2`.
    pub defaults: Vec<(Range<usize>, Range<usize>)>,
}

/// No reference is longer. Without an end for it every bracket would be looked for in the whole text.
pub(super) const LONGEST_REFERENCE: usize = 500;

/// `${NAME}`, `$NAME`, `$(command)`, `{{ .Values.name }}`, `#{name}`, `{name}`, `{env:NAME}` and
/// [`NOT_SHOWN`].
pub(super) fn references(text: &str) -> References {
    let mut out = References::default();
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text[at..text.floor_char_boundary(at + LONGEST_REFERENCE)];
        let end = match bytes[at] {
            b'<' if rest.starts_with(NOT_SHOWN) => Some(NOT_SHOWN.len()),
            b'$' | b'#' if rest[1..].starts_with('{') => closing(rest, 1, b'{', b'}'),
            b'$' if rest[1..].starts_with('(') => closing(rest, 1, b'(', b')'),
            b'$' => variable_end(rest),
            b'{' if rest.starts_with("{{") => rest.find("}}").map(|end| end + 2),
            b'{' => rest
                .find('}')
                .filter(|end| *end > 1 && rest[1..*end].bytes().all(|b| is_name_byte(b) || b == b':'))
                .map(|end| end + 1),
            _ => None,
        };
        let Some(end) = end else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let mut from = at;
        for (name, default) in defaults(&rest[..end]) {
            let default = at + default.start..at + default.end;
            out.known.push(from..default.start);
            from = default.end;
            out.defaults.push((at + name.start..at + name.end, default));
        }
        out.known.push(from..at + end);
        out.whole.push(at..at + end);
        at += end;
    }
    out
}

/// The end of the bracket that opens at `from`.
fn closing(text: &str, from: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate().skip(from) {
        depth += i32::from(byte == open) - i32::from(byte == close);
        if depth == 0 {
            return Some(at + 1);
        }
    }
    None
}

/// `$DB_PASSWORD`. In `$ecret` the sign is a part of the password.
fn variable_end(text: &str) -> Option<usize> {
    let name = &text[1..];
    let end = name
        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(name.len());
    let is_name = end > 1 && !name.starts_with(|c: char| c.is_ascii_digit());
    let goes_on = name[end..].starts_with(|c: char| c.is_alphanumeric());
    (is_name && !goes_on).then_some(end + 1)
}

/// `$manifest.archive`, `$env:TOKEN`, `$out`: in the commands of a script this is a variable.
pub(super) fn is_script_variable(value: &str) -> bool {
    let name = value.strip_prefix('$').unwrap_or("");
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| is_name_byte(b) || b == b':')
        && is_wordy(name)
}

/// The texts in one reference that are used when it has no value: `${A:-text}`, `${A:text}`,
/// `{{ .a | default "text" }}`, `${{ secrets.A || 'text' }}`. In `${A:?text}` it is what the user is told.
fn defaults(reference: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out = Vec::new();
    if let Some(inner) = reference.strip_prefix("${").filter(|inner| !inner.starts_with('{')) {
        let name = inner
            .find(|c: char| !(c.is_ascii() && is_name_byte(c as u8)))
            .unwrap_or(inner.len());
        let shell = inner[..name]
            .find('-')
            .filter(|at| inner[..*at].bytes().all(|b| !b.is_ascii_lowercase()));
        let is_told = inner[name..].starts_with(":?");
        if inner[name..].starts_with(':') && !is_told {
            let sign = usize::from(inner[name + 1..].starts_with(['-', '=', '+']));
            out.push((2..2 + name, 2 + name + 1 + sign..reference.len() - 1));
        } else if let Some(dash) = shell {
            out.push((2..2 + dash, 2 + dash + 1..reference.len() - 1));
        }
        return out;
    }
    let mut from = 0;
    while let Some(found) = reference[from..].find(['"', '\'']) {
        let open = from + found;
        let quote = &reference[open..open + 1];
        let Some(length) = reference[open + 1..].find(quote) else {
            break;
        };
        let end = open + 1 + length;
        let before = reference[..open].trim_end_matches([' ', '(', ',']);
        if let Some(before) = before.strip_suffix("default").or_else(|| before.strip_suffix("||")) {
            // `.a | default "text"`, `default "text" .a`
            let name = last_name(before.trim_end_matches([' ', '|']));
            let behind = end + 1 + reference[end + 1..].find(|c: char| c != ' ').unwrap_or(0);
            let first = reference[behind..].bytes().take_while(|b| is_name_byte(*b)).count();
            out.push((
                if name.is_empty() { behind..behind + first } else { name },
                open + 1..end,
            ));
        }
        from = end + 1;
    }
    out
}

/// Where the name at the end of a text stands.
fn last_name(text: &str) -> Range<usize> {
    let length = text.bytes().rev().take_while(|b| is_name_byte(*b)).count();
    text.len() - length..text.len()
}

/// The end of the word that starts at `from`. A variable is a part of it, also with blanks in it:
/// `${{ secrets.TOKEN }}`.
pub(super) fn end_of_word(
    text: &str,
    from: usize,
    variables: &[Range<usize>],
    is_end: impl Fn(usize, char) -> bool,
) -> usize {
    let mut end = from;
    while let Some(c) = text[end..].chars().next() {
        let next = variables.partition_point(|variable| variable.end <= end);
        match variables
            .get(next)
            .filter(|variable| (from..=end).contains(&variable.start))
        {
            Some(variable) => end = variable.end,
            None if is_end(end, c) => break,
            None => end += c.len_utf8(),
        }
    }
    end
}

/// The password in what follows `://`: `shop:hunter2@db:5432/shop`, or a token that stands in the
/// place of the name.
pub(super) fn password_of(address: &str, variables: &[Range<usize>]) -> Option<Range<usize>> {
    let is_known = |at: &usize| {
        let next = variables.partition_point(|variable| variable.end <= *at);
        variables.get(next).is_some_and(|variable| variable.contains(at))
    };
    let find = |signs: &[char], text: &str| text.match_indices(signs).map(|(at, _)| at).find(|at| !is_known(at));
    let find_last = |text: &str| text.rmatch_indices('@').map(|(at, _)| at).find(|at| !is_known(at));
    let host = find(&['/', '?', '#'], address).unwrap_or(address.len());
    let at_sign = find_last(&address[..host]).or_else(|| {
        // A password with a slash in it. After a port (`db:5432/@shop`) there is none.
        let colon = find(&[':'], &address[..host])?;
        let is_port = address[colon + 1..host].bytes().all(|b| b.is_ascii_digit());
        (!is_port).then(|| find_last(address))?
    })?;
    let Some(colon) = find(&[':'], &address[..at_sign]) else {
        return (!is_wordy(&address[..at_sign])).then_some(0..at_sign);
    };
    (colon + 1 < at_sign).then_some(colon + 1..at_sign)
}
