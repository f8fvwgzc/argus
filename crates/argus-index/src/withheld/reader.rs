//! Reads YAML, TOML, JSON and `NAME=value` as far as it takes to know which text is the value of which
//! key. It is no parser and reports no faults: a file that is half written, or a part of one, has
//! values too. Where it is not sure how far a value goes, it goes too far.

use super::names::{self, Says};
use super::{shapes, values, Form, Settings};
use std::cell::Cell;
use std::ops::Range;

/// What the keys above a value say about it.
#[derive(Debug, Clone, Copy, Default)]
struct Place<'a> {
    /// The key of the secret that the value is a part of: `credentials`, `db_password`.
    secret: Option<&'a str>,
    /// Below a webhook, whose address is its key.
    is_webhook: bool,
    /// The keys are names of packages or scripts and say nothing.
    has_names: bool,
    /// The keys are names of jobs or types and say nothing about what is below them.
    has_parts: bool,
}

/// A mapping or a list that is being read.
#[derive(Debug, Default)]
struct Open<'a> {
    /// The column of its key or of its dash, in YAML.
    column: usize,
    is_list: bool,
    /// The key it is the value of, which is the key of every value in a list, and where that key stands.
    key: &'a str,
    place: Place<'a>,
    /// Where the keys in it stand.
    inner: Place<'a>,
    /// `name: DB_PASSWORD` says what the `value` next to it is.
    name: Option<&'a str>,
    /// Values that came before their name.
    nameless: Vec<Range<usize>>,
    /// The value before was `--password`.
    after_option: bool,
}

pub(super) struct Reader<'a> {
    text: &'a str,
    settings: Settings,
    /// The part that is read now is a Kubernetes `Secret`, whose `data` is one.
    is_secret: bool,
    /// How many files this one is in, see [`Reader::nested`].
    depth: usize,
    hidden: Vec<Range<usize>>,
    /// Where the line was looked for last, and where it ends.
    line: Cell<(usize, usize)>,
}

/// A file in a file in a file: deeper ones are not read and not shown.
const MAX_DEPTH: usize = 3;
/// So often a text is read again on the average, and so many bytes in any case. Each `=` in one
/// long word begins a value that goes to the end of the word: somebody can write a file for which
/// that never ends.
const AGAIN: usize = 4;
const AGAIN_LEAST: usize = 64 * 1024;
/// Of a longer key with points in it only the end says something.
const LONGEST_PATH: usize = 400;

impl<'a> Reader<'a> {
    /// What of `text` is not shown, in no order. The ranges can overlap.
    pub(super) fn read(text: &'a str, settings: Settings) -> Vec<Range<usize>> {
        Reader::read_at(0, text, settings)
    }

    fn read_at(depth: usize, text: &'a str, settings: Settings) -> Vec<Range<usize>> {
        let mut hidden = shapes::written_keys(text);
        hidden.extend(shapes::known_keys(text));
        let mut reader = Reader {
            text,
            settings,
            is_secret: false,
            depth,
            hidden,
            line: Cell::new((1, 0)),
        };
        match settings.form {
            Form::Yaml => reader.yaml(),
            Form::Toml => reader.toml(),
            Form::Json => reader.json(),
            Form::Lines => reader.lines(),
            Form::Tags => reader.inside(0..text.len()),
            Form::Sealed => reader.hidden.push(reader.trimmed(0..text.len())),
            Form::Schema => reader.schema(),
            Form::Text => {}
        }
        reader.hidden
    }

    fn of(&self, at: &Range<usize>) -> &'a str {
        &self.text[at.clone()]
    }

    fn trimmed(&self, at: Range<usize>) -> Range<usize> {
        let text = self.of(&at);
        let start = at.start + text.len() - text.trim_start().len();
        start..(at.start + text.trim_end().len()).max(start)
    }

    fn line_end(&self, at: usize) -> usize {
        // Many settings on one line ask for its end again and again.
        let (from, end) = self.line.get();
        if (from..=end).contains(&at) {
            return end;
        }
        let end = self.text[at..].find('\n').map_or(self.text.len(), |end| at + end);
        self.line.set((at, end));
        end
    }

    /// The first character from `at` to `end` that is no blank.
    fn after_blanks(&self, at: usize, end: usize) -> usize {
        let text = &self.text[at..end];
        at + text.len() - text.trim_start().len()
    }

    // ---- values -----------------------------------------------------------

    fn below(&self, place: Place<'a>, key: &'a str) -> Place<'a> {
        let says_nothing = place.has_names || place.has_parts || self.settings.quiet;
        let is_secret = !says_nothing && names::has_secrets(key)
            // `data:` of a Kubernetes `Secret`
            || self.is_secret && matches!(key, "data" | "stringData");
        let is_done = |above: &str| names::is_tokens(above) || names::is_explanation(key);
        Place {
            secret: match is_secret {
                true => Some(key),
                false => place.secret.filter(|above| !is_done(above)),
            },
            is_webhook: place.is_webhook || names::is_webhook(key),
            has_names: names::has_names(key),
            has_parts: names::has_parts(key),
        }
    }

    fn open(&self, key: &'a str, place: Place<'a>, is_list: bool) -> Open<'a> {
        Open {
            key,
            place,
            inner: self.below(place, key),
            is_list,
            ..Open::default()
        }
    }

    /// Values whose name never came.
    fn close(&mut self, done: Open<'a>) {
        for value in done.nameless {
            self.value(value, "value", done.inner);
        }
    }

    /// A value in a mapping. In `{ name: DB_PASSWORD, value: ... }` the name says what the value is.
    fn member(&mut self, around: &mut Open<'a>, key: &'a str, at: Range<usize>) {
        let is = |names: &[&str]| names.iter().any(|name| key.eq_ignore_ascii_case(name));
        if is_value(key) {
            return match around.name {
                Some(name) => self.value(at, name, around.inner),
                None => around.nameless.push(at),
            };
        }
        if is(&["name", "key", "parameterKey"]) {
            let name = self.of(&at).trim();
            around.name = Some(name);
            for value in std::mem::take(&mut around.nameless) {
                self.value(value, name, around.inner);
            }
            // `- name: LOG_LEVEL` is a key that is written as a value.
            if name.contains('_') && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
                return;
            }
        }
        self.value(at, key, around.inner);
    }

    /// A value in a list, or one alone on its line below a key.
    fn item(&mut self, around: &mut Open<'a>, at: Range<usize>) {
        let text = self.of(&at).trim();
        let is_value = std::mem::replace(&mut around.after_option, values::is_option(text)) && !text.starts_with('-');
        match is_value {
            true => self.leave_out(at, "password", Place::default()),
            false if names::is_pass(around.key) => self.value(at, "", around.place),
            false => self.value(at, around.key, around.place),
        }
    }

    fn says(&self, key: &str, place: Place) -> Says {
        // Also `url` and `host` in the data of a Kubernetes `Secret`.
        if matches!(place.secret, Some("data" | "stringData")) {
            return Says::Secret;
        }
        if place.has_names || self.settings.quiet {
            return Says::Nothing;
        }
        match names::key(key) {
            Says::Nothing | Says::Maybe if place.secret.is_some() && names::is_about(key) => Says::About,
            Says::Nothing | Says::Maybe if place.secret.is_some() => Says::Secret,
            says => says,
        }
    }

    /// Leaves out the whole of a value, or what in it looks like a secret.
    fn value(&mut self, at: Range<usize>, key: &'a str, place: Place<'a>) {
        let mut at = self.trimmed(at);
        let (mut key, mut place) = match place.has_names || names::is_text(key) {
            true => (key, place),
            false => self.path(key, place),
        };
        if self.says(key, place) != Says::Secret && !place.has_names {
            // `- POSTGRES_PASSWORD=...` in a list, `--api-key=...` in a command.
            if let Some((name, value)) = values::assignment(self.of(&at)) {
                (key, place) = self.path(name, Place::default());
                at = self.unquoted(at.start + value..at.end);
                at = self.without_command(at, key);
            }
        }
        if self.may_be_shown(self.of(&at), key, place) {
            return self.inside(at);
        }
        // Of the address of a webhook the host may be known.
        let host = (place.is_webhook || names::is_webhook(key))
            .then(|| values::path_of(self.of(&at)))
            .flatten();
        self.leave_out(at.start + host.unwrap_or(0)..at.end, key, place);
    }

    /// `TOKEN_LIMIT=3 node server.js`: a command follows. Behind the name of a secret all of it can be
    /// the secret, up to the next name: `ENV API_KEY=abc PORT=80`.
    fn without_command(&mut self, at: Range<usize>, key: &str) -> Range<usize> {
        if self.settings.strict {
            return at;
        }
        let text = self.of(&at);
        let is_secret = self.says(key, Place::default()) == Says::Secret;
        let is_end = |at: usize, c: char| c == ' ' && (!is_secret || values::assignment(&text[at + 1..]).is_some());
        let variables = values::references(text).whole;
        let end = at.start + values::end_of_word(text, 0, &variables, is_end);
        self.inside(end..at.end);
        at.start..end
    }

    fn unquoted(&self, at: Range<usize>) -> Range<usize> {
        let text = self.of(&at);
        let is_quoted = text.len() > 1 && ['"', '\''].iter().any(|q| text.starts_with(*q) && text.ends_with(*q));
        match is_quoted {
            true => at.start + 1..at.end - 1,
            false => at,
        }
    }

    fn may_be_shown(&self, value: &str, key: &str, place: Place) -> bool {
        if values::is_harmless(value) || values::is_elsewhere(value) {
            return true;
        }
        let strict = self.settings.strict;
        let is_measure = values::is_measure(value);
        let is_wordy = values::is_wordy(value);
        // `dev:hunter` is a name and a password.
        let is_pair = value.split([':', '/']).filter(|part| !part.is_empty()).count() > 1;
        match self.says(key, place) {
            // `tokens: { input: 5 }`
            Says::Secret if place.secret.is_some_and(|above| values::is_count(above, value)) => true,
            Says::Secret if !strict && names::is_pass(key) && values::is_sentence(value) => true,
            Says::Secret => values::is_count(key, value) || !strict && values::is_name_of_secret(key, value),
            Says::Maybe if values::is_common(value) => true,
            Says::Maybe if strict => is_measure && value.len() < 7,
            Says::Maybe => is_measure && value.len() < 13 || is_wordy && (!is_pair || names::is_key(key)),
            Says::About | Says::Nothing if is_measure => true,
            _ if value.contains("://") && (place.is_webhook || names::is_webhook(key)) => {
                !strict && values::path_of(value).is_some_and(|path| values::is_wordy(&value[path..]))
            }
            Says::About => !strict || values::is_common(value) || is_wordy && !is_pair,
            Says::Nothing => !strict || values::is_common(value) || values::is_path(value),
        }
    }

    /// Leaves out a value but for the variables in it: of `${DB_USER}:hunter2` the second half.
    fn leave_out(&mut self, at: Range<usize>, key: &'a str, place: Place<'a>) {
        let mut parts = vec![self.trimmed(at)];
        while let Some(part) = parts.pop() {
            let references = values::references(self.of(&part));
            if references.known.is_empty() {
                // In the commands of a script `$out` is a variable.
                let is_known = self.depth > 0 && values::is_script_variable(self.of(&part));
                self.hidden.extend((!is_known).then_some(part));
                continue;
            }
            let ends = references.known.iter().map(|known| known.end);
            let starts = references.known.iter().map(|known| known.start);
            let between = std::iter::once(0).chain(ends).zip(starts.chain([part.len()]));
            for gap in between.map(|(from, to)| from..to) {
                let text = part.start + gap.start..part.start + gap.end;
                let words = self.of(&text).trim();
                // `api_key=` in front of a variable is the name of an argument.
                let is_name = words
                    .strip_suffix('=')
                    .is_some_and(|name| name.bytes().all(values::is_name_byte));
                let nth = references
                    .defaults
                    .partition_point(|(_, default)| default.start < gap.start);
                let default = references.defaults[nth..]
                    .iter()
                    .take_while(|(_, of)| of.start == gap.start);
                if let Some((name, _)) = default.into_iter().find(|(_, default)| *default == gap) {
                    let name = &self.of(&part)[name.clone()];
                    let is_shown = self.may_be_shown(words, name, Place::default());
                    if !is_shown || !self.may_be_shown(words, key, place) {
                        parts.push(text);
                    }
                } else if !is_name && words.contains(char::is_alphanumeric) && !self.may_be_shown(words, key, place) {
                    self.hidden.push(text);
                }
            }
        }
    }

    // ---- inside of a value that is shown ----------------------------------

    fn inside(&mut self, at: Range<usize>) {
        let references = values::references(self.of(&at));
        for (name, default) in references.defaults {
            let name = &self.of(&at)[name];
            let default = at.start + default.start..at.start + default.end;
            if !self.may_be_shown(self.of(&default).trim(), name, Place::default()) {
                self.leave_out(default, name, Place::default());
            }
        }
        self.passwords_in_addresses(&at, &references.whole);
        self.assigned(&at, &references.whole);
        self.words(&at);
    }

    /// `postgres://shop:...@db:5432/shop`
    fn passwords_in_addresses(&mut self, at: &Range<usize>, variables: &[Range<usize>]) {
        let text = self.of(at);
        for (sign, _) in text.match_indices("://") {
            let start = sign + "://".len();
            let is_end = |at: usize, c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|') || text[at..].starts_with("://")
            };
            let end = values::end_of_word(text, start, variables, is_end);
            let first = variables.partition_point(|variable| variable.start < start);
            let inside = variables[first..].iter().take_while(|variable| variable.end <= end);
            let inside: Vec<Range<usize>> = inside.map(|v| v.start - start..v.end - start).collect();
            let Some(password) = values::password_of(&text[start..end], &inside) else {
                continue;
            };
            let password = at.start + start + password.start..at.start + start + password.end;
            if !self.may_be_shown(self.of(&password), "password", Place::default()) {
                self.leave_out(password, "password", Place::default());
            }
        }
    }

    /// The values that are written into one text: `Server=db;Password=...`, `?access_token=...`,
    /// `"password": "..."`, `<password>...</password>`.
    fn assigned(&mut self, at: &Range<usize>, variables: &[Range<usize>]) {
        let text = self.of(at);
        let most = text.len() * AGAIN + AGAIN_LEAST;
        let mut read = 0;
        // Everything in front of it is left out already. A word in it ends no later than it does.
        let mut done = 0;
        let is_word = |sign: usize| {
            let next = text.as_bytes().get(sign + 1);
            next.is_some_and(|b| !matches!(b, b'"' | b'\'' | b'\\' | b' ' | b'\t'))
        };
        let ends_at = |end: usize| {
            let next = variables.partition_point(|variable| variable.end <= end);
            variables.get(next).is_none_or(|variable| variable.start >= end)
        };
        for (sign, byte) in text
            .bytes()
            .enumerate()
            .filter(|(_, b)| matches!(b, b'=' | b':' | b'>'))
        {
            if sign + 1 < done && byte != b'>' && is_word(sign) {
                continue;
            }
            let Some(name) = name_before(text, sign).filter(|name| names::key(name) > Says::About) else {
                continue;
            };
            let Some(value) = value_behind(text, sign, variables) else {
                continue;
            };
            let word = &text[value.clone()];
            read += word.len();
            if read > most {
                self.hidden.push(at.start + value.start..at.start + value.end);
                done = if ends_at(value.end) { value.end } else { done };
                continue;
            }
            // "Your token: a text of 20 letters" is a sentence.
            let goes_on = || text[value.end..].starts_with(' ') && text[value.end..].trim_start().len() > 1;
            let is_sentence = byte == b':' && values::is_wordy(word) && goes_on();
            // `--- PASS: TestLogin`
            let is_result = byte == b':' && name.eq_ignore_ascii_case("pass");
            if !is_sentence && !is_result && !self.may_be_shown(word, name, Place::default()) {
                self.leave_out(at.start + value.start..at.start + value.end, name, Place::default());
                let is_whole =
                    |last: &Range<usize>| last.start <= at.start + value.start && last.end >= at.start + value.end;
                if self.hidden.last().is_some_and(is_whole) && ends_at(value.end) {
                    done = value.end;
                }
            }
        }
    }

    /// `CREATE USER shop PASSWORD '...'`, and addresses with a password in them.
    fn schema(&mut self) {
        let whole = 0..self.text.len();
        self.passwords_in_addresses(&whole, &[]);
        self.accounts(&whole);
    }

    /// The text in quotes behind `PASSWORD` and `IDENTIFIED BY`, which make an account of a database.
    fn accounts(&mut self, at: &Range<usize>) {
        let text = self.of(at);
        let is_blank = |c: char| c.is_ascii_whitespace();
        for (open, _) in text.match_indices('\'') {
            let before = text[..open].trim_end_matches(is_blank);
            let is = |end: &str| {
                let start = before.len().checked_sub(end.len());
                start
                    .and_then(|start| before.get(start..))
                    .is_some_and(|word| word.eq_ignore_ascii_case(end))
            };
            let is_account = before.len() < open && (is(" password") || is(" identified by"));
            if let Some(length) = text[open + 1..].find('\'').filter(|length| is_account && *length > 0) {
                let start = at.start + open + 1;
                self.leave_out(start..start + length, "password", Place::default());
            }
        }
    }

    /// The word behind `--password` and `Bearer`, and letters that a dice gave.
    fn words(&mut self, at: &Range<usize>) {
        let text = self.of(at);
        self.accounts(at);
        let mut from = 0;
        let mut before = ["", ""];
        while let Some(start) = text[from..].find(|c| !is_word_end(c)).map(|start| from + start) {
            let end = text[start..].find(is_word_end).map_or(text.len(), |end| start + end);
            let word = &text[start..end];
            // A variable follows, or a sentence goes on: `Bearer ${TOKEN}`, `Bearer (a token)`.
            let is_next = !text[from..start].contains(['{', '<', '(']) && !word.starts_with('$');
            // A command can go over several lines or be a list, and each part is a value for itself here.
            let option = match before[1] {
                "" => values::last_word(&self.text[..at.start]),
                option => option,
            };
            let account = values::account(option, &self.text[..at.start + start], word);
            let secret = match before[1] {
                _ if !is_next => 0..0,
                _ if !account.is_empty() => account,
                _ if word.starts_with('-') => 0..0,
                scheme if ["bearer", "basic"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) => 0..token_length(word),
                // `--secret id=npm,src=.npmrc`
                option if values::is_option(option) && !word.starts_with("id=") => 0..word.len(),
                name if self.is_bare(name, &text[..start], word) => {
                    let quote = text[..start].chars().next_back().filter(|c| matches!(c, '"' | '\''));
                    0..quote.and_then(|quote| text[start..].find(quote)).unwrap_or(word.len())
                }
                _ => 0..0,
            };
            match secret.is_empty() || values::is_harmless(&text[start + secret.start..start + secret.end]) {
                true => self.random(at.start + start, word),
                false => {
                    let secret = at.start + start + secret.start..at.start + start + secret.end;
                    self.leave_out(secret, "password", Place::default());
                }
            }
            before = [before[1], word];
            from = end;
        }
    }

    /// Whether the word behind this name is its value and not shown: `requirepass value`,
    /// `storePassword "value"`.
    fn is_bare(&self, name: &str, before: &str, word: &str) -> bool {
        let is_quoted = before.ends_with(['"', '\'']) && before[..before.len() - 1].ends_with(' ');
        // `proxy_pass http://backend`
        let is_name = name.bytes().all(values::is_name_byte) && !name.eq_ignore_ascii_case("proxy_pass");
        (self.settings.bare || is_quoted)
            && is_name
            && names::key(name) > Says::About
            && !self.may_be_shown(word, name, Place::default())
    }

    /// Leaves out a word that a dice gave. Of an address only the part of the path that is one.
    fn random(&mut self, start: usize, word: &str) {
        let is_address = word.contains("://");
        let mut from = 0;
        for line in word.split("-----") {
            for part in line.split_inclusive(|c: char| is_address && matches!(c, '/' | '?' | '&' | '=')) {
                if shapes::is_random(part) {
                    let length = part.trim_end_matches(['/', '?', '&', '=']).len();
                    self.hidden.push(start + from..start + from + length);
                }
                from += part.len();
            }
            from += "-----".len();
        }
    }

    /// What is behind a value on its line, a comment or nothing. Gives the end of the line.
    fn rest_of_line(&mut self, at: usize) -> usize {
        let end = self.line_end(at);
        self.comment(at..end);
        end
    }

    /// `# password: hunter2` is a setting that was taken out for a while.
    fn comment(&mut self, at: Range<usize>) {
        let text = self.of(&at);
        let start = at.start + text.len() - text.trim_start_matches(['#', ';', '!', '-', ' ', '\t']).len();
        if let Some((key, value)) = self.pair(start, at.end) {
            let text = self.of(&value);
            let variables = values::references(text).whole;
            let is_whole = variables.first().is_some_and(|variable| *variable == (0..text.len()));
            let is_setting = is_whole || !text.contains(char::is_whitespace) || text.starts_with(['"', '\'', '[']);
            // `NOTE: ...` is written for a reader.
            let is_strict = self.settings.strict && key.starts_with(|c: char| c.is_ascii_lowercase());
            if is_setting && (is_strict || names::key(key) > Says::About) {
                return self.value(self.unquoted(value), key, Place::default());
            }
        }
        self.inside(at);
    }

    // ---- NAME=value -------------------------------------------------------

    fn lines(&mut self) {
        let mut at = 0;
        // `variable "db_password" {` says what the `default` in it is.
        let mut block = "";
        // Where a line stands: below `[tokens]`, and in the maps and lists that are open there.
        let mut section = Place::default();
        let mut open: Vec<Place<'a>> = Vec::new();
        while at < self.text.len() {
            let end = self.line_end(at);
            let line = self.text[at..end].trim_end();
            match line.strip_suffix('{') {
                Some(opens) => block = opens.rsplit('"').nth(1).unwrap_or(block),
                None if line == "}" => block = "",
                None => {}
            }
            let line = line.trim_start();
            if let Some(name) = name_of_section(line) {
                section = self.below(Place::default(), name);
                open.clear();
            } else if line.starts_with(['}', ']']) {
                open.pop();
            }
            let place = open.last().copied().unwrap_or(section);
            if let Some(opens) = line.strip_suffix(['{', '[']) {
                // `secrets = {`
                let name = opens.trim_end().strip_suffix(['=', ':']).map(str::trim);
                open.push(match name.filter(|name| name.bytes().all(values::is_name_byte)) {
                    Some("default" | "value") if !block.is_empty() => self.below(place, block),
                    Some(name) => self.below(place, name),
                    None => place,
                });
            }
            at = self.line(self.after_blanks(at, end), end, block, place) + 1;
        }
    }

    /// One line, and the lines its value goes over. Gives the end of the last one.
    fn line(&mut self, start: usize, mut end: usize, block: &'a str, place: Place<'a>) -> usize {
        if self.text[start..end].starts_with(['#', '!', ';']) {
            self.comment(start..end);
            return end;
        }
        let Some((key, value)) = self.pair(start, end) else {
            // In `.env` a line without a name goes on with the value above it.
            match self.settings.strict && !self.text[start..end].starts_with('[') {
                true => self.leave_out(start..end, "", Place::default()),
                false if place.secret.is_some() => self.entries(start..end, place),
                false => self.inside(start..end),
            }
            return end;
        };
        let key = match key {
            "default" | "value" if !block.is_empty() => block,
            _ => key,
        };
        let mut value = value;
        if self.text[value.clone()].starts_with(['"', '\'']) {
            let (content, behind) = self.quoted(value.start);
            // Without an end on this line only a value that is not shown goes on to the next ones.
            if behind <= end || !self.may_be_shown(self.of(&value), key, place) {
                end = self.rest_of_line(behind);
                value = content;
            }
        } else {
            while self.text[..end].trim_end_matches('\r').ends_with('\\') && end < self.text.len() {
                end = self.line_end(end + 1);
                value.end = end;
            }
        }
        // A map or a list opens here, and its values follow.
        if matches!(self.of(&value), "{" | "[") {
            return end;
        }
        let is_secret = self.says(key, place) == Says::Secret;
        if (self.depth > 0 || is_secret) && self.text[..value.start].ends_with('=') {
            value = self.without_command(value, key);
        }
        self.value(value, key, place);
        end
    }

    /// The texts in quotes on a line of a list: `"...",` below `tokens = [`.
    fn entries(&mut self, at: Range<usize>, place: Place<'a>) {
        let mut from = at.start;
        while let Some(open) = self.text[from..at.end].find(['"', '\'']) {
            let (content, behind) = self.quoted(from + open);
            let content = content.start..content.end.min(at.end);
            self.value(content, place.secret.unwrap_or(""), place);
            from = behind.min(at.end);
        }
    }

    /// `NAME=value`, `name: value`, `export NAME=value`, `ENV NAME value`: the name and where the
    /// value is.
    fn pair(&self, start: usize, end: usize) -> Option<(&'a str, Range<usize>)> {
        let mut from = start;
        let mut takes_blank = false;
        for word in ["export", "set", "setx", "setenv", "ENV", "ARG", "-"] {
            let rest = self.text[from..end].strip_prefix(word);
            if rest.is_some_and(|rest| rest.starts_with([' ', '\t'])) {
                from = self.after_blanks(from + word.len(), end);
                takes_blank = matches!(word, "ENV" | "setenv" | "setx");
            }
        }
        let line = &self.text[from..end];
        let length = line.find(|c: char| c.is_whitespace() || matches!(c, '=' | ':'))?;
        let key = line[..length].trim_matches(['"', '\'']);
        let is_name = |b: u8| values::is_name_byte(b) || b"$@[]/\"'".contains(&b);
        // `//registry.internal/:_authToken=...`
        if !key.bytes().all(is_name) || key.contains('/') && !line[length..].starts_with(['=', ' ']) {
            return None;
        }
        let behind = line[length..].trim_start();
        // `NAME := value`, `NAME ?= value`
        let sign = behind.trim_start_matches([':', '?', '+']);
        let value = match (sign.strip_prefix('='), behind.strip_prefix(':')) {
            (Some(value), _) if !value.starts_with(['=', '>', '~']) => value,
            (None, Some(value)) if !value.starts_with("//") => value,
            (None, None) if takes_blank => behind,
            _ => return None,
        };
        let start = self.after_blanks(end - value.len(), end);
        (!key.is_empty()).then(|| (key, self.trimmed(start..end)))
    }

    /// The last part of a key with points in it, and where it stands: `spring.datasource.password`.
    fn path(&self, key: &'a str, place: Place<'a>) -> (&'a str, Place<'a>) {
        // A list has one key for all its values, and it is read for each.
        let key = names::end_of(key, LONGEST_PATH);
        let mut parts = Vec::new();
        let mut from = 0;
        let mut quote = None;
        for (at, c) in key.char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                None if matches!(c, '"' | '\'') => quote = Some(c),
                None if c == '.' => {
                    parts.push(&key[from..at]);
                    from = at + 1;
                }
                _ => {}
            }
        }
        parts.push(&key[from..]);
        let mut parts = parts.into_iter().map(|part| part.trim().trim_matches(['"', '\'']));
        let last = parts.next_back().unwrap_or(key);
        (last, parts.fold(place, |place, part| self.below(place, part)))
    }

    // ---- JSON, and the values of TOML -------------------------------------

    fn json(&mut self) {
        self.is_secret = is_secret_kind(self.text);
        // A schema says which values there can be, and has none.
        let head = &self.text[..self.text.floor_char_boundary(1000)];
        self.settings.quiet |= head.contains("json-schema.org/");
        let mut top = Open::default();
        let mut at = 0;
        while at < self.text.len() {
            at = self.flow(at, None, &mut top);
        }
        self.close(top);
    }

    /// Reads one value as JSON, TOML and the short form of YAML write it, over as many lines as it
    /// has, and gives the offset behind it. `around` is what the value stands in.
    fn flow(&mut self, mut at: usize, mut key: Option<&'a str>, around: &mut Open<'a>) -> usize {
        let mut open: Vec<Open<'a>> = Vec::new();
        loop {
            at = self.skip(at);
            let Some(byte) = self.text.as_bytes().get(at) else {
                break;
            };
            let within = open.last_mut().unwrap_or(&mut *around);
            match byte {
                b'{' | b'[' => {
                    let (key, place) = match key.take() {
                        Some(key) => (key, within.inner),
                        None => (within.key, within.place),
                    };
                    open.push(self.open(key, place, *byte == b'['));
                    at += 1;
                    continue;
                }
                b'}' | b']' => {
                    at += 1;
                    if let Some(done) = open.pop() {
                        self.close(done);
                    }
                }
                b',' => {
                    at += 1;
                    key = None;
                }
                _ => {
                    let is_key = key.is_none() && !within.is_list;
                    let (content, behind) = self.token(at, is_key);
                    at = behind;
                    let sign = self.text[at..].trim_start_matches([' ', '\t']);
                    if is_key && sign.starts_with([':', '=']) {
                        key = Some(self.of(&content));
                        at = self.text.len() - sign.len() + 1;
                        continue;
                    }
                    match key.take() {
                        Some(key) => self.member(within, key, content),
                        None => self.item(within, content),
                    }
                }
            }
            if open.is_empty() {
                return at;
            }
        }
        while let Some(done) = open.pop() {
            self.close(done);
        }
        at
    }

    /// The offset behind blanks, line breaks and comments.
    fn skip(&mut self, mut at: usize) -> usize {
        loop {
            at = self.after_blanks(at, self.text.len());
            let rest = &self.text[at..];
            let is_json = self.settings.form == Form::Json;
            let end = if !is_json && rest.starts_with('#') || is_json && rest.starts_with("//") {
                self.line_end(at)
            } else if is_json && rest.starts_with("/*") {
                rest.find("*/").map_or(self.text.len(), |end| at + end + 2)
            } else if rest.starts_with('\u{feff}') {
                at + '\u{feff}'.len_utf8()
            } else {
                return at;
            };
            self.comment(at..end);
            at = end;
        }
    }

    /// A text in quotes, or a word, and the offset behind it. At least one character is read.
    fn token(&self, at: usize, is_key: bool) -> (Range<usize>, usize) {
        let rest = &self.text[at..];
        if rest.starts_with(['"', '\'']) {
            return self.quoted(at);
        }
        let is_json = self.settings.form == Form::Json;
        let is_comment = |i: usize| match is_json {
            true => rest[i..].starts_with("//"),
            false => rest[i..].starts_with('#') && rest[..i].ends_with([' ', '\t']),
        };
        // In YAML a text without quotes goes on in the next line.
        let goes_on = self.settings.form == Form::Yaml && !is_key;
        let is_end = |(i, c): (usize, char)| match c {
            ',' | '}' | ']' => true,
            '\n' => !goes_on,
            ':' | '=' => is_key,
            '/' | '#' => is_comment(i),
            _ => false,
        };
        let end = rest
            .char_indices()
            .skip(1)
            .find(|at| is_end(*at))
            .map_or(rest.len(), |(i, _)| i);
        (self.trimmed(at..at + end), at + end)
    }

    /// What is between the quotes that open at `at`, and the offset behind them.
    fn quoted(&self, at: usize) -> (Range<usize>, usize) {
        let bytes = self.text.as_bytes();
        let quote = bytes[at];
        let form = self.settings.form;
        let three = &self.text[at..at + self.text[at..].bytes().take(3).take_while(|b| *b == quote).count()];
        if form == Form::Toml && three.len() == 3 {
            let start = at + 3;
            let end = self.text[start..]
                .find(three)
                .map_or(self.text.len(), |end| start + end);
            return (start..end, (end + 3).min(self.text.len()));
        }
        // Only YAML and `.env` have quotes that go over lines.
        let one_line = matches!(form, Form::Json | Form::Toml);
        let has_escapes = quote == b'"' || form == Form::Json;
        let mut i = at + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if has_escapes => i += 1,
                // `'it''s'`
                b if b == quote && quote == b'\'' && form == Form::Yaml && bytes.get(i + 1) == Some(&quote) => i += 1,
                b if b == quote => return (at + 1..i, i + 1),
                b'\n' if one_line => return (at + 1..i, i),
                _ => {}
            }
            i += 1;
        }
        (at + 1..bytes.len(), bytes.len())
    }

    // ---- TOML -------------------------------------------------------------

    fn toml(&mut self) {
        let mut table = Open::default();
        let mut at = self.skip(0);
        while at < self.text.len() {
            let end = self.line_end(at);
            let line = &self.text[at..end];
            if line.starts_with('[') {
                let header = line.split(" #").next().unwrap_or(line);
                let (key, place) = self.path(header.trim().trim_matches(['[', ']']), Place::default());
                let next = self.open(key, place, false);
                self.close(std::mem::replace(&mut table, next));
                at = end;
            } else if let Some(sign) = line.find('=') {
                let (key, place) = self.path(&line[..sign], table.inner);
                // `owner.name = ...` is a mapping of its own.
                let mut owner = line[..sign].contains('.').then(|| Open {
                    inner: place,
                    ..Open::default()
                });
                at = self.flow(at + sign + 1, Some(key), owner.as_mut().unwrap_or(&mut table));
                if let Some(owner) = owner {
                    self.close(owner);
                }
            } else {
                self.inside(at..end);
                at = end;
            }
            at = self.skip(at);
        }
        self.close(table);
    }

    // ---- YAML -------------------------------------------------------------

    fn yaml(&mut self) {
        let strict = self.settings.strict;
        self.start_document(0, strict);
        let mut open = vec![Open::default()];
        let mut at = 0;
        while at < self.text.len() {
            let end = self.line_end(at);
            let line = &self.text[at..end];
            if line.starts_with("---") || line.starts_with("...") {
                self.close_from(&mut open, 1);
                let done = std::mem::take(&mut open[0]);
                self.close(done);
                self.start_document(end, strict);
                at = end + 1;
                continue;
            }
            at = self.yaml_line(at, end, &mut open) + 1;
        }
        self.close_from(&mut open, 0);
    }

    /// Looks at one of the documents of a file. A `secrets.yaml` can be a manifest of Kubernetes, which
    /// has its secrets below `data`, and tells its kind and its name.
    fn start_document(&mut self, from: usize, strict: bool) {
        let rest = &self.text[from..];
        let is_end = |at: &usize| rest[at + 1..].starts_with("---") || rest[at + 1..].starts_with("...");
        let end = rest.match_indices('\n').map(|(at, _)| at).find(is_end);
        let document = &rest[..end.unwrap_or(rest.len())];
        self.is_secret = is_secret_kind(document);
        self.settings.strict = strict && !document.lines().any(|line| line.starts_with("apiVersion:"));
    }

    fn close_from(&mut self, open: &mut Vec<Open<'a>>, first: usize) {
        for done in open.split_off(first.min(open.len())).into_iter().rev() {
            self.close(done);
        }
    }

    /// One line, and the lines its value goes over. Gives the end of the last one. `open` starts with
    /// the file itself, and each entry stands deeper than the one before.
    fn yaml_line(&mut self, start: usize, end: usize, open: &mut Vec<Open<'a>>) -> usize {
        let mut at = self.after_blanks(start, end);
        let rest = &self.text[at..end];
        if rest.starts_with('#') {
            self.comment(at..end);
            return end;
        }
        // A blank line, a line of a template (`{{- if .Values.tls }}`), `%YAML 1.2`
        if rest.is_empty() || rest.starts_with("{{") || rest.starts_with("{%") || rest.starts_with('%') {
            self.inside(at..end);
            return end;
        }
        // Each dash opens an entry: `- a`, `- - a`.
        while self.text[at..end].starts_with('-') && self.text[at + 1..end].trim_start().len() < end - at - 1
            || &self.text[at..end] == "-"
        {
            let column = at - start;
            let keep = 1 + open[1..].partition_point(|o| o.column < column || o.column == column && !o.is_list);
            self.close_from(open, keep);
            let list = &open[keep - 1];
            let entry = Open {
                column,
                ..self.open(list.key, list.place, true)
            };
            open.push(entry);
            at = self.after_blanks(at + 1, end);
            if at == end {
                return end;
            }
        }
        let column = at - start;
        let Some((key, behind)) = self.yaml_key(at, end) else {
            let keep = 1 + open.iter().skip(1).take_while(|o| o.column < column).count();
            self.close_from(open, keep);
            // The entry of a dash is done with its value, and what is said of options is said of the list.
            let is_entry = open.len() > 1 && open.last().is_some_and(|o| o.is_list);
            let depth = open.last().map_or(0, |o| o.column);
            if is_entry {
                open.pop();
            }
            let around = open.last_mut().expect("the file itself is never closed");
            return self.yaml_value(at, end, depth, None, around);
        };
        let keep = 1 + open.iter().skip(1).take_while(|o| o.column < column).count();
        self.close_from(open, keep);
        let around = open.last_mut().expect("the file itself is never closed");
        let value = self.after_blanks(behind, end);
        if self.text[value..end].is_empty() || self.text[value..end].starts_with('#') {
            self.comment(value..end);
            let mut next = self.open(key, around.inner, false);
            next.column = column;
            open.push(next);
            return end;
        }
        self.yaml_value(value, end, column, Some(key), around)
    }

    /// The key at the start of a line, and the offset behind its colon.
    fn yaml_key(&self, start: usize, end: usize) -> Option<(&'a str, usize)> {
        let line = &self.text[start..end];
        if line.starts_with(['{', '[', '|', '>', '#']) {
            return None;
        }
        let is_colon =
            |at: usize| line[at..].starts_with(':') && line[at + 1..].chars().next().is_none_or(char::is_whitespace);
        if line.starts_with(['"', '\'']) {
            let close = line[1..].find(&line[..1])? + 1;
            let colon = close + 1 + line[close + 1..].len() - line[close + 1..].trim_start().len();
            return is_colon(colon).then_some((&line[1..close], start + colon + 1));
        }
        let comment = line.find(" #").unwrap_or(line.len());
        let colon = line[..comment]
            .match_indices(':')
            .map(|(at, _)| at)
            .find(|at| is_colon(*at))?;
        Some((line[..colon].trim_end(), start + colon + 1))
    }

    /// The value that starts at `at`, of `key` or of a list. `column` is that of the key or the dash:
    /// what stands deeper in the next lines goes on with the value.
    fn yaml_value(
        &mut self,
        mut at: usize,
        end: usize,
        column: usize,
        key: Option<&'a str>,
        around: &mut Open<'a>,
    ) -> usize {
        // `&anchor`, `!!binary`
        let mut tag = "";
        while self.text[at..end].starts_with(['&', '!']) {
            let word = self.text[at..end]
                .find(char::is_whitespace)
                .map_or(end, |blank| at + blank);
            tag = &self.text[at..word];
            at = self.after_blanks(word, end);
        }
        let rest = &self.text[at..end];
        // `!Ref DbPassword`, `!secret db_password`: the name of a value.
        let is_named = matches!(tag, "!Ref" | "!GetAtt" | "!ImportValue" | "!secret" | "!env" | "!ENV");
        if is_named && rest.trim_end().bytes().all(values::is_name_byte) {
            return end;
        }
        let is_template = rest.starts_with("{{") || rest.starts_with("{%");
        if rest.starts_with(['{', '[']) && !is_template {
            let behind = self.flow(at, key, around);
            return self.rest_of_line(behind);
        }
        // `*anchor`
        if rest
            .trim_end()
            .strip_prefix('*')
            .is_some_and(|name| name.bytes().all(values::is_name_byte))
        {
            return end;
        }
        if rest.starts_with(['|', '>']) {
            let (block, end) = self.deeper_lines(end, column);
            let name = match (key, around.name) {
                (Some(key), Some(name)) if is_value(key) => name,
                (Some(key), None) if is_value(key) => {
                    around.nameless.push(block);
                    return end;
                }
                _ => key.unwrap_or(around.key),
            };
            let place = if key.is_some() { around.inner } else { around.place };
            let is_file = self.says(name, place) != Says::Secret && Settings::of(name).form.has_keys();
            match is_file || self.may_be_shown(self.of(&block).trim(), name, place) {
                true => self.nested(block, name),
                false => self.leave_out(block, name, place),
            }
            return end;
        }
        let (content, last) = match rest.starts_with(['"', '\'']) {
            true => {
                let (content, behind) = self.quoted(at);
                (content, self.rest_of_line(behind))
            }
            false => {
                let comment = rest.find(" #").map_or(end, |comment| at + comment);
                self.comment(comment..end);
                let last = self.goes_on(end, column);
                (at..if last == end { comment } else { last }, last)
            }
        };
        match key {
            Some(key) => self.member(around, key, content),
            None => self.item(around, content),
        }
        last
    }

    /// The end of the last line that goes on with a text without quotes.
    fn goes_on(&self, mut end: usize, column: usize) -> usize {
        while end < self.text.len() {
            let start = end + 1;
            let next = self.line_end(start);
            let first = self.after_blanks(start, next);
            let line = &self.text[first..next];
            let is_other = line.is_empty()
                || first - start <= column
                || line.starts_with(['#', '-'])
                || line.starts_with("{{")
                || self.yaml_key(first, next).is_some();
            if is_other {
                break;
            }
            end = next;
        }
        end
    }

    /// The lines below `end` that stand deeper than `column`, blank ones between them too.
    fn deeper_lines(&self, mut end: usize, column: usize) -> (Range<usize>, usize) {
        let start = (end + 1).min(self.text.len());
        let mut last = end;
        while end < self.text.len() {
            let next = self.line_end(end + 1);
            let line = &self.text[end + 1..next];
            let depth = line.len() - line.trim_start().len();
            if !line.trim().is_empty() {
                if depth <= column {
                    break;
                }
                last = next;
            }
            end = next;
        }
        (start.min(last)..last, last)
    }

    /// A file in a file, as `application.yml: |` of a ConfigMap has it, or the commands of `run: |`.
    fn nested(&mut self, at: Range<usize>, name: &str) {
        if self.depth == MAX_DEPTH {
            let block = self.trimmed(at);
            return self.hidden.push(block);
        }
        let mut settings = Settings::of(name);
        settings.strict |= self.settings.strict;
        if settings.form == Form::Text {
            settings.form = Form::Lines;
        }
        let hidden = Reader::read_at(self.depth + 1, self.of(&at), settings);
        self.hidden.extend(
            hidden
                .into_iter()
                .map(|part| at.start + part.start..at.start + part.end),
        );
    }
}

/// Whether the `name` beside this key says what its value is: `- name: DB_PASSWORD`.
fn is_value(key: &str) -> bool {
    ["value", "parameterValue"].iter().any(|k| key.eq_ignore_ascii_case(k))
}

/// `tokens` of the line `[tokens]`. A test of a script (`[ -f key ]`) is none.
fn name_of_section(line: &str) -> Option<&str> {
    let name = line.strip_prefix('[')?.strip_suffix(']')?;
    let is_name = !name.is_empty()
        && name
            .bytes()
            .all(|b| values::is_name_byte(b) || matches!(b, b'"' | b' '));
    (is_name && !name.starts_with([' ', '-'])).then_some(name)
}

/// Whether a manifest of Kubernetes is `kind: Secret`.
fn is_secret_kind(manifest: &str) -> bool {
    manifest.match_indices("kind").any(|(at, word)| {
        let kind = manifest[at + word.len()..].trim_start_matches(['"', '\'', ':', ' ', '\t']);
        kind.strip_prefix("Secret")
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

/// How long the token is that a word behind `Bearer` starts with, 0 when it is the next word of a
/// sentence: `Basic Security: ...`.
fn token_length(word: &str) -> usize {
    let is_part = |b: &u8| b.is_ascii_alphanumeric() || b"-_.~+/=".contains(b);
    let length = word.bytes().take_while(|b| is_part(b)).count();
    let token = word[..length].trim_end_matches('.');
    let is_word = token.bytes().all(|b| b.is_ascii_alphabetic()) && shapes::pieces(token) < 3;
    if token.len() < 8 || is_word {
        return 0;
    }
    length
}

fn is_word_end(c: char) -> bool {
    c.is_whitespace() || "\"'`,;|()[]{}<>".contains(c)
}

/// The name that stands right in front of a sign, with nothing but the end of its quotes between
/// them: `Password=`, `"password":`, `\"password\":`, `config["password"] =`.
fn name_before(text: &str, sign: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    if bytes[sign] == b'>' {
        return name_of_tag(text, sign);
    }
    let is_quote = |b: &&u8| matches!(b, b'"' | b'\'' | b'\\' | b' ' | b']');
    let end = sign - bytes[..sign].iter().rev().take_while(is_quote).count();
    let start = bytes[..end]
        .iter()
        .rposition(|b| !values::is_name_byte(*b))
        .map_or(0, |at| at + 1);
    // `a == b` and `a != b` compare.
    let compares = sign > 0 && matches!(bytes[sign - 1], b'=' | b'!' | b'<' | b'>');
    let name = Some(&text[start..end]).filter(|name| !name.is_empty() && !compares)?;
    match name {
        "value" => name_of_tag(text, sign).or(Some(name)),
        _ => Some(name),
    }
}

/// What the tag that is open at `sign` tells about: `<password>`, `<add key="password" value=`.
fn name_of_tag(text: &str, sign: usize) -> Option<&str> {
    let from = text.floor_char_boundary(sign.saturating_sub(values::LONGEST_REFERENCE));
    let tag = &text[from..sign];
    let tag = &tag[tag.rfind('<')? + 1..];
    let attribute = ["name=\"", "key=\""].iter().find_map(|start| tag.split_once(start));
    match attribute {
        Some((_, rest)) => rest.split('"').next(),
        None => Some(tag).filter(|tag| tag.bytes().all(values::is_name_byte)),
    }
}

/// What stands behind a sign: the text in quotes, or what goes up to the next blank or separator.
/// `variables` are those of the text.
fn value_behind(text: &str, sign: usize, variables: &[Range<usize>]) -> Option<Range<usize>> {
    let byte = text.as_bytes()[sign];
    let behind = &text[sign + 1..];
    if byte == b'>' {
        let end = behind.find('<').filter(|end| behind[*end..].starts_with("</"))?;
        return (end > 0).then_some(sign + 1..sign + 1 + end);
    }
    if behind.starts_with(['=', '>', '~']) || behind.starts_with("//") {
        return None;
    }
    let start = text.len() - behind.trim_start_matches([' ', '\t', '\\']).len();
    let rest = &text[start..];
    // What was left out before stays as it is.
    if rest.starts_with(super::NOT_SHOWN) {
        return None;
    }
    if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let content = &rest[1..];
        let length = content.find([quote, '\\']).unwrap_or(content.len());
        // In `read -p "Token: " TOKEN` the quote is the end of a text.
        return (!content.starts_with([' ', '\n'])).then_some(start + 1..start + 1 + length);
    }
    // `PASSWORD= make test` gives it no value, and `arn:aws:secret:shop` is one word.
    if (start > sign + 1) == (byte == b'=') {
        return None;
    }
    let is_end = |at: usize, c: char| {
        c.is_whitespace()
            || matches!(c, '"' | '\'' | '`' | '\\' | '<' | '|')
            || matches!(c, '&' | ';' | ',') && is_next_name(&text[at + 1..])
    };
    let end = values::end_of_word(text, start, variables, is_end);
    // `f(token=None):`, but not the end of `${TOKEN}`
    let last = variables.partition_point(|variable| variable.end <= end);
    let last = last.checked_sub(1).map_or(0, |at| variables[at].end);
    let is_closing = |c: char| matches!(c, '}' | ')' | ']' | ':');
    Some(start..text[..end].trim_end_matches(is_closing).len().max(last).max(start))
}

/// Whether a value ends at the separator in front of `rest`: `Password=a;b;Server=db` goes on once.
fn is_next_name(rest: &str) -> bool {
    let word = &rest[..rest
        .find(|c: char| is_word_end(c) || matches!(c, '&' | '\\'))
        .unwrap_or(rest.len())];
    word.is_empty() || word.contains(['=', ':'])
}
