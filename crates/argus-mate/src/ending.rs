//! The last lines of an answer. By them, and by nothing else it says, an agent asks Argus
//! for something: to go on in a branch, to open a pull request, or to post nothing. The line
//! stays in the post, so everybody can read what was asked for.

/// What an answer ends with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ending {
    /// Its first or its last line says that there is nothing to add: it is not posted.
    pub nothing: bool,
    pub wish: Option<Wish>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// `Work on: #login in api, web`
    WorkOn {
        branch: String,
        /// It has its `#`. Without one only a branch that exists is meant.
        sign: bool,
        /// As they are written; `None` without `in`.
        repos: Option<Vec<String>>,
    },
    /// `Pull request: Add the login`
    Pull { title: String },
}

const WORK_ON: &str = "work on";
const PULL_REQUEST: &str = "pull request";
const NOTHING: &str = "NOTHING TO ADD";
/// The longest name of a branch that is read, in characters.
const BRANCH_CHARS: usize = 60;
/// The longest title of a pull request, in characters.
const TITLE_CHARS: usize = 100;

/// Read the last lines of `answer`.
pub fn read(answer: &str) -> Ending {
    let wide = same_signs(answer);
    let lines: Vec<&str> = wide
        .lines()
        .filter(|line| !line.trim().is_empty() && !is_fence(line))
        .collect();
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Ending::default();
    };
    let last = bare(last);
    Ending {
        nothing: is_nothing(&bare(first)) || is_nothing(&last),
        wish: work_on(&last).or_else(|| pull(&last)),
    }
}

/// Whether an answer only says which work begins, so that the answer itself is still to come.
pub fn goes_to_work(answer: &str) -> bool {
    matches!(read(answer).wish, Some(Wish::WorkOn { .. }))
}

/// The signs of a Japanese keyboard as those that are read.
fn same_signs(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '＠' | '﹫' => '@',
            '＃' | '﹟' => '#',
            c => c,
        })
        .collect()
}

/// The first or the last line of a block of code.
fn is_fence(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("```") || line.starts_with("~~~")
}

/// A line without what only changes its look: a mark of a list in front, bold, slanted, code.
pub(crate) fn bare(line: &str) -> String {
    let line = without_list_mark(line.trim());
    let line = line.replace('`', "").replace("**", "").replace("__", "");
    line.trim().trim_matches(['*', '_']).trim().to_string()
}

/// `- `, `* `, `+ `, `1. ` and `1) ` taken away.
fn without_list_mark(line: &str) -> &str {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = match digits {
        0 => line.strip_prefix(['-', '*', '+']),
        _ => line[digits..].strip_prefix(['.', ')']),
    };
    match rest.filter(|rest| rest.starts_with(char::is_whitespace)) {
        Some(rest) => rest.trim_start(),
        None => line,
    }
}

fn is_nothing(line: &str) -> bool {
    line.trim_matches(['.', '!', '"', '\'']).eq_ignore_ascii_case(NOTHING)
}

/// What stands behind `key` and a colon, whatever the case of its letters.
fn behind<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.get(..key.len()).filter(|start| start.eq_ignore_ascii_case(key))?;
    let rest = line[start.len()..].trim_start().strip_prefix(':')?.trim();
    (!rest.is_empty()).then_some(rest)
}

fn work_on(line: &str) -> Option<Wish> {
    let rest = behind(line, WORK_ON)?;
    let rest = rest.strip_suffix('.').unwrap_or(rest).trim_end();
    let (name, more) = match rest.split_once(char::is_whitespace) {
        Some((name, more)) => (name, Some(more.trim())),
        None => (rest, None),
    };
    let sign = name.starts_with('#');
    let name = name.strip_prefix('#').unwrap_or(name).trim_end_matches(['.', ',']);
    if !is_branch(name) {
        return None;
    }
    let repos = match more {
        None => None,
        Some(more) => {
            let (word, names) = more.split_once(char::is_whitespace)?;
            if !word.eq_ignore_ascii_case("in") {
                return None;
            }
            Some(list(names)).filter(|names| !names.is_empty())
        }
    };
    // `Work on: #login in` names no repository, and is no line of this kind.
    if more.is_some() && repos.is_none() {
        return None;
    }
    Some(Wish::WorkOn {
        branch: name.to_string(),
        sign,
        repos,
    })
}

/// `api, web`, `api and web`, `api, web, and deploy`.
fn list(names: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in names.split(',') {
        let mut words: Vec<&str> = Vec::new();
        let mut take = |words: &mut Vec<&str>| {
            let name = words.join(" ").trim_end_matches('.').to_string();
            words.clear();
            if !name.is_empty() && !out.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
                out.push(name);
            }
        };
        for word in part.split_whitespace() {
            match word.eq_ignore_ascii_case("and") {
                true => take(&mut words),
                false => words.push(word),
            }
        }
        take(&mut words);
    }
    out
}

/// Whether `name` can be the name of a branch: a letter or a digit first, then letters and
/// digits of any script, `.`, `_`, `/` and `-`, not only digits, and nothing git refuses.
fn is_branch(name: &str) -> bool {
    let small = name.to_ascii_lowercase();
    let mut chars = name.chars();
    chars.next().is_some_and(char::is_alphanumeric)
        && chars.all(|c| c.is_alphanumeric() || "._/-".contains(c))
        && name.chars().count() <= BRANCH_CHARS
        && !name.chars().all(char::is_numeric)
        && !["..", "//", "/.", ".lock/"].iter().any(|bad| small.contains(bad))
        && ![".", "/", "-", ".lock"].iter().any(|bad| small.ends_with(bad))
        && small != "head"
}

fn pull(line: &str) -> Option<Wish> {
    let title: String = behind(line, PULL_REQUEST)?
        .chars()
        .filter(|c| !matches!(c, '@' | '<' | '>') && !c.is_control())
        .collect();
    let title: String = title.trim().chars().take(TITLE_CHARS).collect();
    let title = title.trim().to_string();
    title.contains(char::is_alphanumeric).then_some(Wish::Pull { title })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(branch: &str, repos: Option<&[&str]>) -> Option<Wish> {
        Some(Wish::WorkOn {
            branch: branch.into(),
            sign: true,
            repos: repos.map(|repos| repos.iter().map(|repo| repo.to_string()).collect()),
        })
    }

    #[test]
    fn a_line_that_asks_for_work_is_read_however_it_is_set() {
        for (answer, wish) in [
            (
                "I take the api.\n\nWork on: #fix-login in api",
                work("fix-login", Some(&["api"])),
            ),
            ("Work on: #login in api, web", work("login", Some(&["api", "web"]))),
            (
                "**Work on: `#login` in `api` and `web`**",
                work("login", Some(&["api", "web"])),
            ),
            ("Text\nWork on: #login\n\n", work("login", None)),
            (
                "- Work on: #feature/prices in web",
                work("feature/prices", Some(&["web"])),
            ),
            (
                "Work on: #login in api, billing",
                work("login", Some(&["api", "billing"])),
            ),
            (
                "Work on: #login in api, web, and deploy.",
                work("login", Some(&["api", "web", "deploy"])),
            ),
            ("Work on: ＃login in api", work("login", Some(&["api"]))),
            ("```\nWork on: #login in api\n```", work("login", Some(&["api"]))),
            ("Work on: #login in api, API", work("login", Some(&["api"]))),
            ("Work on: #v2.1 in api\r\n", work("v2.1", Some(&["api"]))),
            ("Work on: #ログイン修正 in api", work("ログイン修正", Some(&["api"]))),
        ] {
            let ending = read(answer);
            assert_eq!(ending.wish, wish, "{answer:?}");
            assert!(!ending.nothing, "{answer:?}");
            assert!(goes_to_work(answer), "{answer:?}");
        }
        // Without its sign it is only a branch that exists: who reads it has to look.
        let Some(Wish::WorkOn { branch, sign, repos }) = read("work on: login in API.").wish else {
            panic!("it was not read");
        };
        assert_eq!(
            (branch.as_str(), sign, repos),
            ("login", false, Some(vec!["API".into()]))
        );
    }

    #[test]
    fn only_the_last_line_asks_for_work() {
        for answer in [
            "Work on: #login in api\nI will tell you when it is done.",
            "I work on #login in api",
            "Work on: #12 in api",
            "Work on: the login",
            "Work on: #login, #prices in api",
            "Work on the api: #login",
            "Work on: #login in",
            "Work on:",
            "Work on: #fix(login) in api",
            "Work on: #../../etc in api",
            "Work on: #-x in api",
            "Work on: #x.lock in api",
            "Work on: #HEAD in api",
            "",
            "\n\n",
        ] {
            assert_eq!(read(answer).wish, None, "{answer:?}");
            assert!(!goes_to_work(answer), "{answer:?}");
        }
        let long = format!("Work on: #{} in api", "a".repeat(61));
        assert_eq!(read(&long).wish, None);
    }

    #[test]
    fn a_line_that_asks_for_a_pull_request_has_a_title() {
        for (answer, title) in [
            (
                "Done.\n\nPull request: Add the login endpoint",
                "Add the login endpoint",
            ),
            ("**Pull request: Login for @bat**", "Login for bat"),
            ("pull request: <b>Login</b>", "bLogin/b"),
        ] {
            assert_eq!(
                read(answer).wish,
                Some(Wish::Pull { title: title.into() }),
                "{answer:?}"
            );
        }
        for answer in [
            "Pull request:",
            "I opened a pull request: see GitHub",
            "Pull request: Login\nIt is a draft.",
            "Pull request: ---",
        ] {
            assert_eq!(read(answer).wish, None, "{answer:?}");
        }
        let long = read(&format!("Pull request: {}", "a".repeat(300)));
        assert_eq!(long.wish, Some(Wish::Pull { title: "a".repeat(100) }));
    }

    #[test]
    fn an_answer_can_say_that_there_is_nothing_to_add() {
        for answer in [
            "NOTHING TO ADD",
            "**Nothing to add.**",
            "Saraa's agent is right.\n\nNOTHING TO ADD",
            "NOTHING TO ADD\nThe answer above has it all.",
            "`NOTHING TO ADD`",
        ] {
            assert!(read(answer).nothing, "{answer:?}");
        }
        for answer in [
            "There is nothing to add to the plan.",
            "I checked it. NOTHING TO ADD here but one thing: the field is `token`.",
            "A\nNOTHING TO ADD\nB",
            "",
        ] {
            assert!(!read(answer).nothing, "{answer:?}");
        }
    }
}
