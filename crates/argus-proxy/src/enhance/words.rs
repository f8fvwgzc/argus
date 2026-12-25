//! What the enhancer does with a request's own words: it leaves out politeness, and reads the
//! rules stated in them.
//!
//! What a person types is what the task is about: a path, a name, a command, data, a text to
//! translate. So only a message of one line loses anything, only whole words, and only where
//! nothing is said with them: a greeting or a "please" that opens a sentence, a "please" or a
//! "thanks" that closes one, swearing. Every other word, space and mark goes out as it was
//! typed, and so does all of a message of several lines, which may hold something pasted. An
//! answer ("yes", "okay, but ...") and a question ("can you ...", "..., right?") say
//! something: they stay.

/// Phrases of thanks, each before those it begins with.
const THANKS: &str = "thanks in advance, thank you in advance, thank you so much, thank you very much, thank you, \
                      thanks a lot, thanks, thx";
const GREETINGS: &str = "hi there, hello there, hey there, hi, hello, hey";
const PLEASE: &str = "please pls plz kindly";
/// What can stand before the first word of a request: an answer, praise, a link.
const BEFORE: &str = "okay ok okey alright great awesome nice perfect cool good yes yeah yep sure right so well now \
                      then also";

/// Work a person asks for, by the verb such a request begins with.
const WORK: &str = "add adjust analyse analyze answer apply build change check clean combine commit compare complete \
                    configure connect continue convert create debug delete deploy describe design document draft draw \
                    drop enable enhance expand explain extend extract figure find finish fix format generate give go \
                    handle help implement improve install integrate investigate keep leave list look make merge \
                    migrate move open optimise optimize organize plan prepare print pull push put read redesign \
                    refactor remove rename replace report resolve review rewrite run search send set show simplify \
                    solve sort split start stop suggest summarize support switch tell test translate try update \
                    upgrade use verify wait work wrap write";

/// Verbs of [`WORK`] that ask for words, or to look at something.
const LOOKS: &str = "analyse analyze answer check compare describe explain find give go help investigate list look \
                     open plan read report review run search show suggest summarize tell translate try verify wait";

/// Words that open a question also without its mark, besides those of [`only_asks`].
const OPENS: &str = "should i, should we, should it, should this, should that, should the, shall i, can i, could i, \
                     may i, am i, have i, have we, have you, has the, will it, will this, will that, will the, \
                     when is, when are, when was, when were, when do, when does, when did, when will, when should, \
                     how do i, how do we, how can i, how can we, how should i, how should we, how to, any idea, \
                     any reason";
/// "How about a dark mode" asks for one.
const SUGGESTS: &str =
    "how about, what about, what if, what i, what we, why don't, why don\u{2019}t, why dont, why not";

/// Words that forbid something, or say that it does not happen.
const NOT: &str = "don't don\u{2019}t dont doesn't doesn\u{2019}t not no never nothing without";

/// Marks that stand behind a word.
const MARKS: [char; 6] = [',', '.', '!', '?', ';', ':'];

/// One word of a line as it was typed, and the space before it.
#[derive(Debug, Clone, Copy)]
struct Word<'a> {
    space: &'a str,
    text: &'a str,
    /// It holds a quoted text or inline code, spaces and all: never read, never left out.
    quoted: bool,
}

impl<'a> Word<'a> {
    fn marks(&self) -> &'a str {
        &self.text[self.text.trim_end_matches(MARKS).len()..]
    }

    fn is(&self, word: &str) -> bool {
        !self.quoted && self.text.trim_end_matches(MARKS).eq_ignore_ascii_case(word)
    }

    fn is_one_of(&self, words: &str) -> bool {
        words.split(' ').any(|word| self.is(word))
    }

    fn ends_sentence(&self) -> bool {
        self.text.ends_with(['.', '!', '?']) && self.text.contains(char::is_alphanumeric)
    }

    /// Something new begins behind it: it has a mark for that, or is nothing but marks (a
    /// bullet), or a picture.
    fn parts(&self) -> bool {
        self.text.ends_with([',', ';', ':']) || !self.text.contains(char::is_alphanumeric) || is_of_a_picture(self.text)
    }

    /// It is the verb of an order to change something.
    fn changes(&self) -> bool {
        self.is_one_of(WORK) && !self.is_one_of(LOOKS)
    }
}

/// Whether a word is one of the two that Codex writes where a picture was pasted:
/// "[Image #1]".
fn is_of_a_picture(word: &str) -> bool {
    let number = word.trim_end_matches(MARKS).strip_prefix('#');
    let number = number.and_then(|number| number.strip_suffix(']'));
    word.eq_ignore_ascii_case("[image")
        || number.is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The length of the quoted text or inline code that `text` begins with, its quotes
/// included. `before`: what stands right before it, if anything.
fn quoted_len(text: &str, before: Option<char>) -> Option<usize> {
    let open = text.chars().next()?;
    if open == '`' {
        // Closed by as many as opened it. Never closed, it is code to the end of the line.
        let ticks = text.len() - text.trim_start_matches('`').len();
        let close = text[ticks..].find(&text[..ticks]);
        return Some(close.map_or(text.len(), |at| at + 2 * ticks));
    }
    let close = match open {
        '"' | '\'' => open,
        '\u{201c}' => '\u{201d}',
        '\u{2018}' => '\u{2019}',
        '\u{ab}' => '\u{bb}',
        _ => return None,
    };
    // An apostrophe stands behind a letter.
    if before.is_some_and(char::is_alphanumeric) {
        return None;
    }
    let ends = |at: usize| !text[at + close.len_utf8()..].starts_with(char::is_alphanumeric);
    text.char_indices()
        .skip(1)
        .find(|(at, c)| *c == close && ends(*at))
        .map(|(at, _)| at + close.len_utf8())
}

/// The words of a line.
fn words_of(line: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut rest = line;
    loop {
        let from = rest.trim_start();
        let space = &rest[..rest.len() - from.len()];
        let (mut len, mut quoted) = (0, false);
        while let Some(c) = from[len..].chars().next().filter(|c| !c.is_whitespace()) {
            let quote = quoted_len(&from[len..], from[..len].chars().last());
            quoted |= quote.is_some();
            len += quote.unwrap_or(c.len_utf8());
        }
        if len == 0 {
            return words;
        }
        words.push(Word {
            space,
            text: &from[..len],
            quoted,
        });
        rest = &from[len..];
    }
}

/// The sentences of a line of words.
fn sentences<'a, 'w>(words: &'w [Word<'a>]) -> impl Iterator<Item = &'w [Word<'a>]> {
    words.split_inclusive(Word::ends_sentence)
}

/// Whether a line reads like something said. Code, data and most of what programs print have
/// marks that prose has not, or stand behind a margin.
fn is_said(line: &str) -> bool {
    const CODE: [char; 10] = ['{', '}', '[', ']', '<', '>', '=', '|', '\\', '$'];
    let is_prose = |word: &Word| {
        !word.text.contains(CODE) && !word.text.starts_with("//") && !word.text.trim_end_matches(';').contains(';')
    };
    let mut words = words_of(line).into_iter();
    !stands_apart(line) && words.all(|word| word.quoted || is_prose(&word) || is_of_a_picture(word.text))
}

/// Whether a whole line is set off as code, data or a heading.
fn stands_apart(line: &str) -> bool {
    let margin = line.starts_with(char::is_whitespace);
    let marked = ["#", "//", "/*", "+", "%"].iter().any(|mark| line.starts_with(mark));
    margin || marked || line.trim_end().ends_with(';')
}

/// The lines of `text` that read like something said and stand outside of a code block, and
/// whether the last block is still open at the end.
fn said_lines(text: &str) -> (Vec<&str>, bool) {
    let is_fence = |line: &str| {
        let marked = |mark: &str| {
            line.trim_start()
                .strip_prefix(mark)
                .is_some_and(|rest| !rest.contains(mark))
        };
        marked("```") || marked("~~~")
    };
    let mut fenced = false;
    let mut said = Vec::new();
    for line in text.split('\n') {
        if is_fence(line) {
            fenced = !fenced;
        } else if !fenced && !line.trim().is_empty() && is_said(line) {
            said.push(line);
        }
    }
    (said, fenced)
}

/// The first paragraph of a message: what a person writes of one in which they pasted
/// something. The rest is somebody else's as often as not, and says other things.
pub(super) fn first_paragraph(text: &str) -> &str {
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() && !text[..end].trim().is_empty() {
            break;
        }
        end += line.len();
    }
    &text[..end]
}

/// Whether a code block of `text` is still open at its end: a template around it would go on
/// inside the block.
pub(super) fn leaves_a_block_open(text: &str) -> bool {
    said_lines(text).1
}

/// The request without politeness and swearing, when it is a message of one line. Of any
/// other only the blank lines around it go.
pub(super) fn clean(text: &str) -> String {
    let text = text.trim_end();
    let line = text.trim_start();
    if line.contains('\n') {
        let blank = &text[..text.len() - line.len()];
        return text[blank.rfind('\n').map_or(0, |at| at + 1)..].to_string();
    }
    let words = words_of(line);
    // "Hello, Anna! is printed twice" is about these words.
    const TELLS: &str = "displayed displays greeting printed prints read reads said says shown shows token translate \
                         word words";
    if !is_said(line) || words.iter().any(|word| word.is_one_of(TELLS)) {
        return line.to_string();
    }
    let mut said = String::new();
    let mut left = words.len();
    // Behind a colon stands what the request is about ("translate this: hello, thanks").
    let mut given = false;
    for sentence in sentences(&words) {
        left -= sentence.len();
        let mut gone = vec![false; sentence.len()];
        if !given {
            polite_start(sentence, said.is_empty(), &mut gone);
        }
        given |= sentence.iter().any(|word| word.text.ends_with(':'));
        if !given {
            gone[polite_end(sentence, left == 0 && !said.is_empty())..].fill(true);
            for (at, gone) in gone.iter_mut().enumerate() {
                *gone |= swears(sentence, at);
            }
        }
        let before = said.len();
        for (word, _) in sentence.iter().zip(&gone).filter(|(_, gone)| !**gone) {
            if !said.is_empty() {
                said.push_str(word.space);
            }
            said.push_str(word.text);
        }
        // What led to the last words goes with them, and what ended the sentence stays.
        if said.len() > before && gone.last() == Some(&true) {
            said.truncate(said.trim_end_matches([',', ';']).len());
            let mut marks = sentence[sentence.len() - 1].marks().chars();
            let mark = marks.find(|mark| matches!(mark, '.' | '!' | '?'));
            if let Some(mark) = mark.filter(|mark| (*mark == '?' || left > 0) && !said.ends_with(['.', '!', '?'])) {
                said.push(mark);
            }
        }
    }
    said
}

/// How many words `words` begins with that are one of `phrases`. Only the last of them may
/// have a mark behind it.
fn phrase(words: &[Word], phrases: &str) -> Option<usize> {
    phrases.split(", ").find_map(|phrase| {
        let n = phrase.split(' ').count();
        let mut each = phrase.split(' ').zip(words).enumerate();
        let fits =
            |(at, (known, word)): (usize, (&str, &Word))| word.is(known) && (at + 1 == n || word.marks().is_empty());
        (words.len() >= n && each.all(fits)).then_some(n)
    })
}

/// How many words `sentence` begins with that only ask for what follows them.
fn asks(sentence: &[Word]) -> Option<usize> {
    let please = |at: usize| {
        let word = sentence.get(at);
        word.is_some_and(|word| word.is_one_of(PLEASE) && matches!(word.marks(), "" | ","))
    };
    let n = if please(0) {
        1
    } else if let Some(n) = phrase(sentence, "i want you to, i need you to") {
        n + usize::from(please(n))
    } else {
        // Without "please", or with a question mark, it may be a question after all.
        let n = phrase(sentence, "can you, could you, would you, will you").filter(|n| please(*n))?;
        let is_question = sentence.last().is_some_and(|word| word.text.ends_with('?'));
        (!is_question).then_some(n + 1)?
    };
    (n < sentence.len()).then_some(n)
}

/// How many words `sentence` begins with that only greet or thank.
fn greets(sentence: &[Word]) -> Option<usize> {
    let n = phrase(sentence, THANKS).or_else(|| phrase(sentence, GREETINGS))?;
    let Some(next) = sentence.get(n) else {
        return Some(n);
    };
    // "hello: permission denied" names a program.
    let marks = sentence[n - 1].marks();
    let marked = !marks.is_empty() && !marks.contains(':') && !next.is("world");
    (marked || asks(&sentence[n..]).is_some()).then_some(n)
}

/// Marks the polite words at the start of `sentence` as `gone`. In the middle of a message a
/// capital opens what the person quotes ("Something went wrong. Please try again."), so
/// only what `first` says goes with one.
fn polite_start(sentence: &[Word], first: bool, gone: &mut [bool]) {
    let mut at = 0;
    while let Some(word) = sentence.get(at) {
        if !first && !word.text.starts_with(char::is_lowercase) {
            return;
        }
        let rest = &sentence[at..];
        if let Some(n) = asks(rest).or_else(|| greets(rest)) {
            gone[at..at + n].fill(true);
            at += n;
        } else if word.is_one_of(BEFORE) && !word.marks().contains('?') {
            at += 1;
        } else {
            return;
        }
    }
}

/// How many words are left of `sentence` without the polite ones it ends with. `last`: it
/// ends the message, and something stands before it.
fn polite_end(sentence: &[Word], last: bool) -> usize {
    /// A "please" behind one of these belongs to the sentence ("a button that says please").
    const HOLD: &str = "a an and are as at be button by called class command display enter field flag for from \
                        function in into is key keyword label like method name named no not of on or print say show \
                        string text the to type value variable with without write";
    let is_mark = |word: &Word| !word.text.contains(char::is_alphanumeric);
    let holds = |word: &Word| word.is_one_of(HOLD) || word.text.starts_with('-') || is_mark(word);
    let mut end = sentence.len();
    loop {
        let closes = |phrases: &str| (0..end).find(|from| phrase(&sentence[*from..end], phrases) == Some(end - from));
        let before = |from: usize| from.checked_sub(1).map(|before| &sentence[before]);
        end = if let Some(from) = closes(THANKS) {
            // "make it print thank you" says what to print, and "split it at the , thanks" where.
            let apart = before(from).map_or(last, |word| word.parts() || end < sentence.len());
            if !apart || before(from).is_some_and(is_mark) {
                return end;
            }
            from
        } else if let Some(from) = closes("please, pls, plz") {
            // With a capital it is a name.
            let is_name = sentence[from].text.starts_with("Pl") && !sentence[0].text.starts_with("Pl");
            if is_name || before(from).is_none_or(holds) {
                return end;
            }
            from
        } else {
            return end;
        }
    }
}

/// Whether the word at `at` only swears.
fn swears(sentence: &[Word], at: usize) -> bool {
    let word = &sentence[at];
    let next = sentence.get(at + 1);
    let before = at.checked_sub(1).map(|before| &sentence[before]);
    if word.is("wtf") {
        // "WTF is this" asks what it is, and "the wtf command" has that name.
        let asks = next.is_some_and(|next| next.is_one_of("is are was were does do did happened"));
        return !asks && (next.is_none() || before.is_none_or(Word::parts));
    }
    if next.is_none_or(|next| next.is_one_of("and as from in is on or to")) || !word.marks().is_empty() {
        return false;
    }
    let of_a_thing =
        |before: &Word| before.is_one_of("this that the these those your my its a") && before.marks().is_empty();
    word.is_one_of("fucking goddamn") || word.is_one_of("stupid idiotic damn") && before.is_some_and(of_a_thing)
}

/// Whether a word only leads up to what a request asks for ("okay can you please ...").
fn leads_up(word: &str) -> bool {
    let word = word.trim_end_matches(MARKS);
    let lists = [
        BEFORE,
        PLEASE,
        "hi hello hey there can could would will you i want need to thank thanks",
    ];
    let mut known = lists.iter().flat_map(|words| words.split(' '));
    known.any(|known| known.eq_ignore_ascii_case(word)) || is_of_a_picture(word)
}

/// The words of a request from the first one on that says what is asked for.
pub(super) fn asked_words(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace().skip_while(|word| leads_up(word))
}

/// Whether a request only wants to know something: it opens with a question, or with a verb that
/// asks for words, and orders nothing beside that. What is pasted below it does not count.
pub(super) fn only_asks(text: &str) -> bool {
    const ASKS: &str = "what what's why which where who how is are was were does did has explain describe translate \
                        summarize summarise";
    const TOO: &str =
        "tell me, do i, do we, do you, wonder how, wonder what, wonder when, wonder where, wonder which, \
                       wonder who, wonder why";
    /// These ask for a look. "See if you can fix it" does not, nor "check if it works and fix it".
    const LOOK: &str = "check if, check whether, see if, see whether, wonder if, wonder whether, show me";
    /// Behind "is" or "does" they report something: "does not work since the update".
    const REPORTED: &str = "always broken missing never no not nothing now still wrong";
    let paragraph = first_paragraph(text);
    // "What does Vec<u8> mean here" has marks of code in it and is asked all the same.
    let first = paragraph.split('\n').find(|line| !line.trim().is_empty());
    let first = first.filter(|line| !stands_apart(line));
    let others = said_lines(paragraph).0.into_iter().filter(|line| Some(*line) != first);
    let (mut opens, mut looks) = (false, false);
    let goes_on = |words: &[Word]| {
        let pairs = words.windows(2);
        pairs.into_iter().any(|pair| pair[0].is("and") && pair[1].changes())
    };
    for (nth, line) in first.into_iter().chain(others).enumerate() {
        let words = words_of(line);
        if nth == 0 {
            let from = words
                .iter()
                .position(|word| !leads_up(word.text))
                .unwrap_or(words.len());
            let first = &words[from..];
            let next = |fits: &dyn Fn(&Word) -> bool| first.get(1).is_some_and(fits);
            let is_code = next(&|word| !word.quoted && !word.text.contains(char::is_alphanumeric));
            opens = first.first().is_some_and(|word| word.is_one_of(ASKS)) && !is_code || phrase(first, TOO).is_some();
            opens &= phrase(first, SUGGESTS).is_none();
            let sentence = sentences(&words).next();
            let reports = first[..first.len().min(1)]
                .iter()
                .any(|word| word.is_one_of("is are was were does did has"))
                && next(&|word| word.is_one_of(REPORTED));
            opens &= !reports || sentence.is_some_and(has_question_mark);
            looks = phrase(first, LOOK).is_some_and(|n| first.get(n).is_some_and(|word| !word.is("you")));
            opens |= looks;
            opens |= sentence.is_some_and(is_a_question);
        }
        if !opens || sentences(&words).any(orders_a_change) || looks && goes_on(&words) {
            return false;
        }
        // "What does this do:" is about what follows.
        if line.trim_end().ends_with(':') {
            break;
        }
    }
    opens
}

/// Whether a sentence that opens with none of the usual words is a question all the same
/// ("should I commit and push it?", "any idea why it fails?"). An order and a request can have
/// the mark of one as well ("fix it, ok?", "can you fix it?").
fn is_a_question(sentence: &[Word]) -> bool {
    /// These ask somebody for something.
    const DEMANDS: &str = "can you, could you, would you, will you, can we, could we, can i have, can i get, \
                           could i have, could i get, would it be possible, i want, i need, we want, we need, let's, \
                           lets";
    let orders = |part: &[Word]| {
        let leads = |word: &Word| {
            let known = [BEFORE, PLEASE, "just maybe wait hi hello hey"];
            known.iter().any(|words| word.is_one_of(words)) || is_of_a_picture(word.text)
        };
        part.iter()
            .find(|word| !leads(word))
            .is_some_and(|word| word.is_one_of(WORK))
    };
    (has_question_mark(sentence) || behind(sentence, OPENS).is_some())
        && behind(sentence, DEMANDS).is_none()
        && behind(sentence, SUGGESTS).is_none()
        && !sentence.split_inclusive(Word::parts).any(orders)
}

fn has_question_mark(sentence: &[Word]) -> bool {
    sentence.last().is_some_and(|word| word.marks().contains('?'))
}

/// Where a sentence goes on behind one of `phrases`, if a clause of it opens with that.
fn behind(sentence: &[Word], phrases: &str) -> Option<usize> {
    (0..sentence.len()).find_map(|at| {
        // "How would you do it" asks nobody to.
        let before = &sentence[clause_start(sentence, at)..at];
        let opens = before.iter().all(|word| leads_up(word.text));
        opens
            .then(|| phrase(&sentence[at..], phrases))
            .flatten()
            .map(|n| at + n)
    })
}

/// Whether a sentence has an order in it to change something ("the login fails, fix it"). A
/// question has one where somebody is asked to do it ("why does it fail and can you fix it?").
fn orders_a_change(sentence: &[Word]) -> bool {
    if !has_question_mark(sentence) {
        return has_an_order(sentence);
    }
    behind(sentence, "can you, could you, would you, will you").is_some_and(|from| {
        let asked = &sentence[from..];
        let verb = asked
            .iter()
            .find(|word| !word.is_one_of("please pls plz kindly just also"));
        verb.is_some_and(Word::changes) || has_an_order(asked)
    })
}

/// Whether an order to change something begins at a word of `sentence`.
fn has_an_order(sentence: &[Word]) -> bool {
    orders_to(sentence, |word| word.changes())
}

/// Whether an order begins at a word of `sentence` that is one of those verbs.
fn orders_to(sentence: &[Word], verb: fn(&Word) -> bool) -> bool {
    (0..sentence.len()).any(|at| {
        let word = &sentence[at];
        let next = |words: &str| sentence.get(at + 1).is_some_and(|word| word.is_one_of(words));
        let begins = match at.checked_sub(1).map(|before| &sentence[before]) {
            None => true,
            Some(before) if before.parts() || before.is_one_of(PLEASE) => true,
            // "How do I add and remove a row" has two verbs, and orders nothing. Nor does
            // "should I commit and push it".
            Some(before) => {
                let part = sentence[..at].iter().rposition(Word::parts).map_or(0, |part| part + 1);
                (before.is_one_of("then just now go") || before.is_one_of("and so but") && next("it them this that"))
                    && behind(&sentence[part..at], OPENS).is_none()
            }
        };
        begins && !next("or") && verb(word)
    })
}

/// Whether something below the question that a message opens with reads like an order: "Why is
/// it slow?", a blank line, "Make it faster.". It can as well be a text that was pasted.
pub(super) fn has_an_order_below(text: &str) -> bool {
    let question = first_paragraph(text);
    let below = said_lines(&text[question.len()..]).0;
    question.trim_end().ends_with('?')
        && below.into_iter().any(|line| {
            let words = words_of(line);
            let first = words.iter().find(|word| !leads_up(word.text));
            first.is_some_and(Word::changes)
        })
}

/// Whether the first paragraph asks to commit, push or merge the work ("the tests pass, commit
/// it", "you can push it now"). Without being asked for, these words are as often about
/// something else: "the job must commit the order twice", "push it onto the stack".
pub(super) fn asks_for_a_commit(text: &str) -> bool {
    /// What a program commits or pushes, and the words that can stand behind it there. "Commit
    /// the transaction handling fix" is about the fix.
    const OTHER: &str = "array buffer channel cursor item items notification notifications offset offsets queue \
                         stack topic transaction transactions vector";
    const BEHIND: &str = "after and as at before but by for from if in into of on once only onto or so then through \
                          to twice until when while with";
    let is_other = |sentence: &[Word]| {
        (0..sentence.len()).any(|at| {
            let next = sentence.get(at + 1);
            sentence[at].is_one_of(OTHER)
                && (!sentence[at].marks().is_empty() || next.is_none_or(|next| next.is_one_of(BEHIND)))
        })
    };
    let merges = |sentence: &[Word], at: usize| {
        let behind = &sentence[at + 1..];
        let names = |word: &Word| word.is_one_of("branch develop main master mr pr pull");
        let is_it = behind.first().is_some_and(|word| word.is_one_of("it this that"));
        behind.iter().take(4).any(names) || is_it && behind[1..].iter().all(|word| leads_up(word.text))
    };
    let asks = |sentence: &[Word]| {
        let asked = |at: usize| {
            let word = &sentence[at];
            (word.is_one_of("commit push") || word.is("merge") && merges(sentence, at)) && is_asked(sentence, at)
        };
        (0..sentence.len()).any(asked) && !is_other(sentence)
    };
    let lines = said_lines(first_paragraph(text)).0;
    lines.into_iter().any(|line| sentences(&words_of(line)).any(asks))
}

/// Whether the first paragraph orders a change besides that ("fix the login and commit it").
pub(super) fn orders_work(text: &str) -> bool {
    let is_work = |word: &Word| word.changes() && !word.is_one_of("commit merge pull push");
    let lines = said_lines(first_paragraph(text)).0;
    lines
        .into_iter()
        .any(|line| sentences(&words_of(line)).any(|sentence| orders_to(sentence, is_work)))
}

/// Whether the verb at `at` is what somebody is asked to do: a clause opens with it, or with
/// words that only lead up to it, or it is joined to an order ("run the tests and commit").
fn is_asked(sentence: &[Word], at: usize) -> bool {
    let part = sentence[..at].iter().rposition(Word::parts).map_or(0, |part| part + 1);
    if sentence[part..at].iter().any(|word| word.is_one_of(NOT)) {
        return false;
    }
    let from = clause_start(sentence, at);
    match behind_asking(&sentence[from..at]) {
        [] if from == part => is_an_order(sentence, from),
        [] => {
            let joined = behind_asking(&sentence[part..from - 1]).first();
            sentence[from - 1].is("so") || joined.is_none_or(|word| word.is_one_of(WORK))
        }
        // "The tests pass now commit it".
        [before @ .., last] => {
            let says_who = |word: &Word| word.is_one_of("he i it she that they we which who you");
            last.is_one_of("now please then") && !before.last().is_some_and(says_who)
        }
    }
}

/// What is left of `words` behind those that only lead up to what is asked for.
fn behind_asking<'a, 'w>(mut words: &'w [Word<'a>]) -> &'w [Word<'a>] {
    const ASKING: &str = "you can, you may, you could, you should, can you, could you, would you, will you, \
                          i want you to, i need you to, we can, we should, let's, let\u{2019}s, lets, feel free to, \
                          it is time to, it's time to, time to, ready to, go ahead";
    while let Some(first) = words.first() {
        let leads =
            is_of_a_picture(first.text) || first.is_one_of(BEFORE) || first.is_one_of(PLEASE) || first.is("just");
        let Some(n) = leads.then_some(1).or_else(|| phrase(words, ASKING)) else {
            break;
        };
        words = &words[n..];
    }
    words
}

/// The words of the first paragraph that say what is asked for, to look for those of git among
/// them: without what is quoted, and without what is forbidden or does not happen ("do not
/// push").
pub(super) fn wanted(text: &str) -> String {
    let mut wanted = String::new();
    for line in said_lines(first_paragraph(text)).0 {
        for sentence in sentences(&words_of(line)) {
            for (at, word) in sentence.iter().enumerate() {
                let mut before = sentence[clause_start(sentence, at)..at].iter();
                if !word.quoted && !before.any(|word| word.is_one_of(NOT)) {
                    wanted.push(' ');
                    wanted.push_str(word.text);
                }
            }
        }
        wanted.push('\n');
    }
    wanted
}

/// The rules stated in passing ("don't touch X", "never push"), each as the clause that
/// holds it, in the order written. A rule that is not found costs nothing, since the request
/// has it as well; one that was never stated, or stands there without its condition,
/// misleads. So only the first paragraph is read, and of that neither what a program says
/// ("WARNING: do not use this ...") nor steps with a number.
pub(super) fn rules(text: &str) -> Vec<String> {
    let mut rules: Vec<String> = Vec::new();
    let mut is_given = false;
    for line in said_lines(first_paragraph(text)).0 {
        let is_point = ["- ", "* ", "\u{2022} "].iter().any(|mark| line.starts_with(mark));
        if is_given && !is_point {
            // "translate this into German:" and the text right below it.
            break;
        }
        let words = words_of(line);
        is_given = line.trim_end().ends_with(':') && !words.iter().any(|word| word.is_one_of(ANNOUNCE_RULES));
        let first = words[0].text;
        let is_step = first.starts_with(|c: char| c.is_ascii_digit()) && first.ends_with(['.', ')']);
        if is_step || first.ends_with(':') && !words[0].is_one_of(ANNOUNCES) && words.len() > 1 {
            continue;
        }
        for sentence in sentences(&words) {
            for rule in rules_in(sentence) {
                if !rules.contains(&rule) {
                    rules.push(rule);
                }
            }
        }
    }
    // A request that is nothing but its rule needs no list.
    let whole = text.trim().trim_end_matches(MARKS);
    rules.retain(|rule| !rule.eq_ignore_ascii_case(whole));
    rules
}

const DONT: &str = "don't, don\u{2019}t, dont, do not";
/// Words with a colon behind them that lead up to what the person says.
const ANNOUNCES: &str = "also and but important note please remember rule rules so";

/// Words of a line with a colon at its end that say that rules stand below it.
const ANNOUNCE_RULES: &str = "constraint constraints important mind note remember requirement requirements rule rules";

/// The rules of one sentence.
fn rules_in(sentence: &[Word]) -> Vec<String> {
    let is_question = sentence.last().is_some_and(|word| word.text.ends_with('?'));
    let mut rules = Vec::new();
    let mut at = 0;
    while at < sentence.len() {
        let rest = &sentence[at..];
        let before = at.checked_sub(1).map(|before| &sentence[before]);
        let is_told = || is_an_order(sentence, at) && (!is_question || orders(&sentence[..at]));
        let (n, from) = if let Some(n) = phrase(rest, DONT) {
            // "Don't know why" and "don't we need it" tell nobody to do a thing.
            const STATES: &str = "believe care get have know like need remember see think understand i they we you";
            let states = rest.get(n).is_some_and(|word| word.is_one_of(STATES));
            (n, (!states && is_told()).then_some(at))
        } else if let Some(n) = phrase(rest, "never") {
            (n, (!rest.get(n).is_some_and(reports) && is_told()).then_some(at))
        } else if let Some(n) = phrase(rest, "i don't want, i don\u{2019}t want, i dont want, i do not want") {
            (n, (!is_question).then_some(at))
        } else if let Some(n) = phrase(rest, "not to") {
            let told = before.is_some_and(|word| word.is_one_of("you told asked try careful sure remember"));
            (n, (told && !is_question).then_some(at))
        } else if let Some(n) = phrase(rest, "no need to") {
            let told = before.is_some_and(|word| word.is_one_of("is there's theres")) || is_an_order(sentence, at);
            (n, (told && !is_question).then_some(at))
        } else if let Some(n) = phrase(rest, "without touching, without changing") {
            (n, Some(at))
        } else if let Some(n) = phrase(rest, "must not, mustn't, should not, shouldn't") {
            // What tells about a thing is no rule: "the check that should not fail".
            const DESCRIBES: &str = "that which who why whether because where how what say says said";
            let clause = clause_start(sentence, at);
            let describes = sentence[clause..at].iter().any(|word| word.is_one_of(DESCRIBES));
            (n, (clause < at && !describes && !is_question).then_some(clause))
        } else {
            at += 1;
            continue;
        };
        let end = end_of_clause(sentence, at + n);
        // "Never commit and push without asking" is no rule against every commit.
        let is_cut = end == at + n + 1 && sentence.get(end).is_some_and(|word| word.is_one_of("and but then"));
        if let Some(from) = from.filter(|_| end > at + n && !is_cut) {
            // What holds only under a condition is told with it, or not at all.
            let from = condition(sentence, at).map_or(from, |condition| condition.min(from));
            if at - from <= 12 {
                rules.push(rule_of(&sentence[from..end], from == at));
            }
        }
        at = end.max(at + n);
    }
    rules
}

/// Whether the word behind "never" tells what has not happened ("never seen this", "never
/// works", "never mind") rather than what must not.
fn reports(word: &Word) -> bool {
    let text = word.text.trim_end_matches(MARKS);
    word.is_one_of("been did done gone got had heard knew mind saw seen was were")
        || text.ends_with("ed")
        || text.ends_with('s') && !text.ends_with("ss")
}

/// Whether `words` ask for something: they begin with its verb, or say what is needed.
fn orders(words: &[Word]) -> bool {
    const NEEDS: &str = "i need, i want, we need, we want, let's, lets, must, should";
    let first = words.iter().find(|word| !leads_up(word.text));
    first.is_some_and(|word| word.is_one_of(WORK)) || (0..words.len()).any(|at| phrase(&words[at..], NEEDS).is_some())
}

/// Where the clause begins that the word at `at` stands in.
fn clause_start(sentence: &[Word], at: usize) -> usize {
    let new = |word: &Word| word.parts() || word.is_one_of("and but so");
    sentence[..at].iter().rposition(new).map_or(0, |before| before + 1)
}

/// Whether a clause that begins at `at` tells someone to do a thing: it opens the sentence, or
/// stands behind a mark, "please", or an order it is joined to ("fix it and don't ..."). Behind
/// anything else it is said about something ("the rows do not match").
fn is_an_order(sentence: &[Word], at: usize) -> bool {
    let Some(before) = at.checked_sub(1) else {
        return true;
    };
    let word = &sentence[before];
    if word.text.ends_with(':') {
        // "The header says: do not edit" tells what something else says.
        return word.is_one_of(ANNOUNCES);
    }
    if word.parts() {
        // "The tests, which are slow, do not finish."
        return !sentence[clause_start(sentence, before)].is_one_of("which who that where");
    }
    if word.is_one_of("and but") {
        let part = sentence[..before]
            .iter()
            .rposition(Word::parts)
            .map_or(0, |part| part + 1);
        let part = &sentence[part..before];
        return part.is_empty() || orders(part) || forbids(part);
    }
    word.is_one_of(PLEASE)
        || (word.is_one_of(BEFORE) || word.is_one_of("just still however therefore maybe"))
            && is_an_order(sentence, before)
}

/// Whether `words` are a rule themselves ("don't push and don't commit").
fn forbids(words: &[Word]) -> bool {
    let from = words.iter().position(|word| !(word.is("but") || leads_up(word.text)));
    from.is_some_and(|from| {
        phrase(&words[from..], DONT)
            .or_else(|| phrase(&words[from..], "never"))
            .is_some()
    })
}

/// Where the condition begins under which the clause at `at` holds, if one stands before it
/// ("if the file exists, don't ...", "on the login page, don't ...").
fn condition(sentence: &[Word], at: usize) -> Option<usize> {
    const UNDER: &str = "if when whenever unless until while once in on at for from with without during before after";
    (0..at).find(|start| sentence[*start].is_one_of(UNDER) && clause_start(sentence, *start) == *start)
}

/// Where the clause ends whose words go on at `from`: before the next thing that is asked
/// for. An enumeration, an exception and a condition belong to it.
fn end_of_clause(sentence: &[Word], from: usize) -> usize {
    // Whether something new begins at `at`.
    let begins = |mut at: usize| {
        while sentence
            .get(at)
            .is_some_and(|word| word.is_one_of("also always just now only please so instead then and"))
        {
            at += 1;
        }
        let subject = |word: &Word| word.is_one_of("do don't don\u{2019}t dont i it let never there they we you");
        sentence
            .get(at)
            .is_none_or(|word| subject(word) || word.is_one_of(WORK))
    };
    // "Don't rename, move or delete files" has three verbs, and is one rule.
    let of_several = || {
        let more = sentence.get(from + 1..).unwrap_or_default();
        let last = more.iter().take_while(|word| word.text.ends_with(',')).count();
        more.get(last + 1).is_some_and(|word| word.is("or"))
    };
    let end = (from..sentence.len()).find_map(|at| {
        let word = &sentence[at];
        if at > from && word.is_one_of("and but then") && begins(at + 1) {
            return Some(at);
        }
        let ends = word.text.ends_with([',', ';']) && begins(at + 1);
        (ends && !(at == from && of_several())).then_some(at + 1)
    });
    end.unwrap_or(sentence.len())
}

/// A clause as a line of its own. `asks`: it opens with the words that make it a rule.
fn rule_of(clause: &[Word], asks: bool) -> String {
    let mut rule = clause[0].text.to_string();
    for word in &clause[1..] {
        rule.push_str(word.space);
        rule.push_str(word.text);
    }
    rule.truncate(rule.trim_end_matches(MARKS).len());
    if !asks {
        return rule;
    }
    // "(told you) not to touch X" is the rule "Do not touch X".
    if let Some(rest) = rule.strip_prefix("not to ") {
        rule = format!("do not {rest}");
    }
    rule[..1].to_uppercase() + &rule[1..]
}

/// A request of several parts: three or more lines or sentences, or long. What stands in it
/// as code or data does not count.
pub(super) fn has_parts(text: &str) -> bool {
    let said = said_lines(text).0;
    let (mut parts, mut long) = (0, 0);
    for line in &said {
        let words = words_of(line);
        long += words.len();
        parts += sentences(&words).filter(|sentence| sentence.len() >= 3).count();
    }
    said.len() >= 3 || parts >= 3 || long >= 45
}
