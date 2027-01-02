//! Which skills fit a message, told from its words: no model is asked. A word counts more the fewer
//! skills use it, and most in a skill's name. Three wrong names cost more than a missing one, as the
//! model may read their files: what is not clear is left out.

use crate::{Choices, Skill, State};
use std::collections::{BTreeMap, BTreeSet};

/// Skills named behind one message at most.
pub const MOST: usize = 3;
/// Of a description, so much is searched and so much is told.
const SEARCHED: usize = 700;
const TOLD: usize = 180;
/// Of a message, so much is read: what follows is pasted.
const MESSAGE: usize = 4000;
/// What the words of a message must reach together, as a share of the rarest word there is.
const CLEAR: f32 = 1.5;
/// A skill is left out when it fits less than this share of the best one.
const NEAR_BEST: f32 = 0.55;

/// Words that say nothing about the kind of work: of any request, and of any description.
const COMMON: &str = "a about above add after again agent ai all allow already also always an and another any anything apply are \
around as ask at available avoid back base be because been before below best better between both build but by call can \
case change check clean clear code codex come common complete comprehensive configure contain could create current data \
default define detail develop developer did different do doc document does done dont down each easy edit enable end \
ensure error etc even every everything example exist expert explain feature few file final find finish first fix follow \
for from full function general generate get give go good great guide had handle has have help here high how i if \
implement implementation important improve in include inside instead into is issue it its just keep kind know last \
later left less let level like line list little local long look lot low made main make manage many me mean mention \
message missing mode more most move much must my name need never new next nice no not now number of off ok okay old on \
once one only open option or order other our out over own page part pattern people place please point possible practice \
problem project proper provide put question quick read ready really reference related repo repository request require \
result return right run same save say see seem set setting setup several should show simple since skill small so some \
something sort specific start state step still stop such support sure system take task tell text than thank that the \
their them then there these they thing think this those through time to together too tool top trigger true try turn two \
type under understand until up update us use user using very via view want was way we well were what when where whether \
which while who why will with within without word work would write wrong yes yet you your";

/// Skills ready to be searched.
#[derive(Debug, Default)]
pub struct Index {
    pub skills: Vec<Skill>,
    words: Vec<Words>,
    /// How much a word counts.
    weight: BTreeMap<String, f32>,
    rarest: f32,
    /// Claude Code's skills are in it.
    pub(crate) claude: bool,
}

#[derive(Debug)]
struct Words {
    name: BTreeSet<String>,
    about: BTreeSet<String>,
}

impl Index {
    pub fn new(skills: Vec<Skill>) -> Index {
        let words: Vec<Words> = skills
            .iter()
            .map(|skill| Words {
                name: words(&skill.name),
                about: words(begin(&skill.about, SEARCHED)),
            })
            .collect();
        let mut used: BTreeMap<String, usize> = BTreeMap::new();
        for of in &words {
            for word in of.name.union(&of.about) {
                *used.entry(word.clone()).or_default() += 1;
            }
        }
        // With a handful of skills every word is rare: count as if there were some more.
        let all = skills.len().max(20) as f32;
        let weigh = |skills: usize| (1. + all / skills as f32).ln();
        Index {
            weight: used.into_iter().map(|(word, n)| (word, weigh(n))).collect(),
            rarest: weigh(1),
            claude: false,
            skills,
            words,
        }
    }

    fn sum<'a>(&self, words: impl Iterator<Item = &'a String>) -> f32 {
        words.map(|word| self.weight.get(word).copied().unwrap_or(0.)).sum()
    }

    /// How well skill `ix` fits a message with these words. `None`: not at all.
    fn score(&self, ix: usize, asked: &BTreeSet<String>) -> Option<f32> {
        let of = &self.words[ix];
        let named = self.sum(of.name.intersection(asked));
        let whole_name = self.sum(of.name.iter());
        let told: Vec<&String> = of
            .about
            .intersection(asked)
            .filter(|word| !of.name.contains(*word))
            .collect();
        let about = self.sum(told.iter().copied());
        let share = if whole_name > 0. { named / whole_name } else { 0. };
        // The whole name is in the message, or most of a longer one, or half of it and the
        // description speaks of the same, or the description alone speaks of three things in it.
        let words = of.name.intersection(asked).count();
        let clear = (share > 0.99 && named + about > self.rarest * 0.5)
            || (share >= 0.6 && words >= 2)
            || (share >= 0.45 && !told.is_empty() && named + about > self.rarest * CLEAR * 0.8)
            || (told.len() >= 3 && about > self.rarest * CLEAR);
        clear.then_some(named * (1. + share) + about)
    }
}

/// The skills for a message, the best first. Those the person always wants come with the `first`
/// message of a conversation, before the others.
pub fn fitting<'a>(index: &'a Index, choices: &Choices, text: &str, first: bool) -> Vec<&'a Skill> {
    let text = begin(text, MESSAGE);
    let asked = words(text);
    let mut always = Vec::new();
    let mut scored = Vec::new();
    for (ix, skill) in index.skills.iter().enumerate() {
        // `$name` in the message: Codex gives the model the whole skill itself.
        let state = choices.of(&skill.name);
        if state == State::Off || text.contains(&format!("${}", skill.name)) {
            continue;
        }
        if state == State::Always {
            if first {
                always.push(skill);
            }
            continue;
        }
        if let Some(score) = index.score(ix, &asked).filter(|_| !skill.only_by_name) {
            scored.push((score, ix));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let best = scored.first().map_or(0., |(score, _)| *score);
    let near = scored.into_iter().filter(|(score, _)| *score >= best * NEAR_BEST);
    always
        .into_iter()
        .chain(near.take(MOST).map(|(_, ix)| &index.skills[ix]))
        .collect()
}

const BEGIN: &str = "<skills_that_may_fit>";
const END: &str = "</skills_that_may_fit>";

/// A message without the skills behind it.
pub fn before_block(sent: &str) -> &str {
    let at = sent.ends_with(END).then(|| sent.rfind(BEGIN)).flatten();
    at.map_or(sent, |at| sent[..at].trim_end())
}

/// What is put behind a message. `None` for no skill.
pub fn block(skills: &[&Skill]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let lines: Vec<String> = skills
        .iter()
        .map(|skill| {
            format!(
                "- {}: {} (file: {})",
                skill.name,
                short(&skill.about),
                skill.path.display()
            )
        })
        .collect();
    Some(format!(
        "{BEGIN}\nSkills on this computer that may fit this request. Does one fit? Then read its file \
         before you start, and follow it. Else go on without them.\n{}\n{END}",
        lines.join("\n")
    ))
}

/// Of a skill's text so much is told to a model that cannot open its file.
const WHOLE: usize = 12_000;

/// What is put behind a message for a model that cannot open the file of `skill`, which says
/// `told`.
pub fn text_of(skill: &Skill, told: &str) -> String {
    let cut = begin(told.trim(), WHOLE);
    let rest = if cut.len() < told.trim().len() {
        "\n[The rest is left out.]"
    } else {
        ""
    };
    let told = cut.replace(BEGIN, "").replace(END, "");
    format!(
        "{BEGIN}\nA skill on this computer that may fit this request: {}. Follow it where it fits. Files it names \
         beside itself cannot be read here.\n\n{told}{rest}\n{END}",
        skill.name
    )
}

/// Whether `listed`, a list of skills as Codex writes it, names `skill` with what it is for.
/// Codex leaves the descriptions out first when its list gets too long.
pub fn is_listed(skill: &Skill, listed: &str) -> bool {
    let about = begin(&skill.about, 24);
    !about.is_empty()
        && listed
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("- "))
            .filter_map(|line| line.strip_prefix(skill.name.as_str()))
            .any(|rest| rest.starts_with(':') && rest.contains(about))
}

/// The first `most` bytes of `text`, or a few less.
fn begin(text: &str, most: usize) -> &str {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A description in one short line, cut behind a word.
fn short(about: &str) -> String {
    // Its own tags cannot end the block around it.
    let about = about.replace(['<', '>'], "");
    let cut = begin(&about, TOLD);
    if cut.len() == about.len() {
        return about.trim_end_matches('.').to_string();
    }
    let end = cut.rfind(' ').unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end_matches([',', '.', ';', ':', ' ']))
}

/// The words of a text that say something, each in its plain form.
fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() > 1)
        .map(|word| stem(&word.to_lowercase()))
        .filter(|word| !is_common(word))
        .collect()
}

fn is_common(word: &str) -> bool {
    use std::sync::LazyLock;
    static WORDS: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
        COMMON
            .split_whitespace()
            .flat_map(|word| [word.to_string(), stem(word)])
            .collect()
    });
    WORDS.contains(word) || word.chars().all(|c| c.is_ascii_digit())
}

/// A word without the ending of its plural or its tense: `deployments` and `deploying` are both
/// `deploy` for this search. Rough, and the same on both sides.
fn stem(word: &str) -> String {
    if !word.is_ascii() || word.len() < 5 {
        let plural = word.len() == 4 && word.ends_with('s') && !word.ends_with("ss") && word.is_ascii();
        return if plural {
            word[..3].to_string()
        } else {
            word.to_string()
        };
    }
    let mut word = word;
    for (ending, keep) in [("ies", 2), ("ses", 4), ("s", 3)] {
        if word.ends_with(ending) && !word.ends_with("ss") && !word.ends_with("us") && !word.ends_with("is") {
            if word.len() - ending.len() >= keep {
                word = match ending {
                    "ies" => return format!("{}y", &word[..word.len() - 3]),
                    "ses" => &word[..word.len() - 1],
                    _ => &word[..word.len() - 1],
                };
            }
            break;
        }
    }
    for ending in [
        "ization", "ations", "ation", "ments", "ment", "ings", "ing", "ers", "er", "ed", "ion", "e",
    ] {
        if let Some(rest) = word.strip_suffix(ending).filter(|rest| rest.len() >= 4) {
            let bytes = rest.as_bytes();
            let doubled =
                bytes[bytes.len() - 1] == bytes[bytes.len() - 2] && !rest.ends_with("ss") && !rest.ends_with("ll");
            return if doubled {
                rest[..rest.len() - 1].to_string()
            } else {
                rest.to_string()
            };
        }
    }
    word.to_string()
}
