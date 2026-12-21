//! What became of the files, lines and names a review speaks of, once the daemon has looked them up
//! in the version that was reviewed. It is said quietly and as it is: a name that is not there can
//! be a slip of the model, and can be one the text is about to propose.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};

use crate::api::reviewer::{AgentReview, ClaimTotals, Claims};
use crate::theme::{self, Palette};
use crate::ui::prompts::rich_text;
use crate::ui::widgets::{counted, n, wide_tip};

/// What a line about missing names begins with.
const NOT_FOUND: &str = "Not found in this version: ";
/// Names listed in a line; the tooltip has them all.
const MOST: usize = 3;
const ONLY_THE_FIRST: &str = "only the first 40 of a text are";

/// "5 names were not looked at": a long text has more than are checked, and silence about them
/// would read as if they were all there.
fn not_looked_at(count: i64) -> Option<String> {
    let verb = if count == 1 { "was" } else { "were" };
    (count > 0).then(|| format!("{} {verb} not looked at", counted(count, "name")))
}

/// The names that were not found, in pieces with whether a piece is a name.
fn pieces(claims: &Claims) -> Option<Vec<(String, bool)>> {
    let missing = &claims.not_found;
    let rest = not_looked_at(claims.not_looked_at);
    if missing.is_empty() {
        return rest.map(|rest| vec![(rest, false)]);
    }
    let mut out = vec![(NOT_FOUND.to_string(), false)];
    for (ix, one) in missing.iter().take(MOST).enumerate() {
        if ix > 0 {
            out.push((", ".into(), false));
        }
        out.push((one.text.clone(), true));
    }
    if missing.len() > MOST {
        out.push((format!(" and {} more", missing.len() - MOST), false));
    }
    out.extend(rest.map(|rest| (format!("; {rest}"), false)));
    Some(out)
}

/// The same as plain text, for a row of the chat.
pub fn not_found(claims: Option<&Claims>) -> Option<String> {
    let pieces = pieces(claims?)?;
    Some(pieces.into_iter().map(|(text, _)| text).collect())
}

/// One quiet line under a text whose names are not all there, or not all looked at. The tooltip has
/// every name that is missing and why.
pub fn line(id: &str, claims: Option<&Claims>, p: &Palette, cx: &App) -> Option<AnyElement> {
    let claims = claims?;
    let pieces = pieces(claims)?;
    let missing = claims.not_found.iter().map(|one| match one.why.as_str() {
        "" => one.text.clone(),
        why => format!("{}: {why}", one.text),
    });
    let rest = not_looked_at(claims.not_looked_at).map(|rest| format!("{rest}: {ONLY_THE_FIRST}"));
    let all: Vec<String> = missing.chain(rest).collect();
    Some(
        div()
            .id(SharedString::from(format!("claims-{id}")))
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(rich_text(&pieces, p.dim, cx))
            .tooltip(wide_tip(all.join("\n")))
            .into_any_element(),
    )
}

/// The claims of the findings and of the summary of a review together. The answers in the chat are
/// not in it: they come later, and have a line of their own.
fn of_review(review: &AgentReview) -> ClaimTotals {
    let claims = review.findings.iter().filter_map(|f| f.claims.as_ref());
    let mut all = ClaimTotals::default();
    for one in claims.chain(&review.claims) {
        all.checked += one.checked;
        all.confirmed += one.confirmed;
        all.not_found += one.not_found.len() as i64;
        all.unknown += one.unknown;
        all.not_looked_at += one.not_looked_at;
    }
    all
}

/// "12 names checked, 1 not found in this version", with what that means.
pub fn checked(review: &AgentReview) -> Option<(String, String)> {
    let all = of_review(review);
    if all.checked == 0 && all.not_looked_at == 0 {
        return None;
    }
    let mut text = format!("{} checked", counted(all.checked, "name"));
    if all.not_found > 0 {
        text.push_str(&format!(", {} not found in this version", n(all.not_found)));
    }
    if all.not_looked_at > 0 {
        text.push_str(&format!(", {} not looked at", n(all.not_looked_at)));
    }
    let mut meaning =
        "The files, lines and names in the findings and in the summary, looked up in the version that was reviewed."
            .to_string();
    if all.unknown > 0 {
        meaning.push_str(&format!(" {} more could not be checked.", n(all.unknown)));
    }
    if let Some(rest) = not_looked_at(all.not_looked_at) {
        meaning.push_str(&format!(" {rest}: {ONLY_THE_FIRST}."));
    }
    Some((text, meaning))
}

/// "3 of 212 names were not found in the version they are about", over all reviews.
pub fn totals(all: &ClaimTotals) -> Option<String> {
    let names = counted(all.checked, "name");
    let rest = not_looked_at(all.not_looked_at);
    let looked_at = match (all.checked, all.not_found) {
        (0, _) => return rest.map(|rest| format!("{rest} in all reviews")),
        (_, 0) => format!("{names} checked in all reviews, every one found"),
        (_, 1) => format!("1 of {names} in all reviews was not found"),
        (_, missing) => format!("{} of {names} in all reviews were not found", n(missing)),
    };
    Some(rest.map_or(looked_at.clone(), |rest| format!("{looked_at}; {rest}")))
}

/// What a row with these claims looks like; another value when the line under it changes.
pub fn look(claims: Option<&Claims>) -> (Vec<&str>, i64) {
    let missing = claims.into_iter().flat_map(|c| &c.not_found);
    let missing = missing.map(|one| one.text.as_str()).collect();
    (missing, claims.map_or(0, |c| c.not_looked_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::reviewer::{Finding, NotFound};

    fn claims(checked: i64, missing: &[&str], unknown: i64) -> Claims {
        Claims {
            checked,
            confirmed: checked - missing.len() as i64,
            not_found: missing
                .iter()
                .map(|name| NotFound {
                    text: name.to_string(),
                    why: "no file has it".into(),
                    part: "body".into(),
                })
                .collect(),
            unknown,
            not_looked_at: 0,
        }
    }

    #[test]
    fn only_a_missing_name_is_spoken_of() {
        assert_eq!(not_found(None), None, "never looked up");
        assert_eq!(not_found(Some(&claims(6, &[], 2))), None, "all are there");
        assert_eq!(
            not_found(Some(&claims(6, &["grand_total()"], 0))).as_deref(),
            Some("Not found in this version: grand_total()")
        );
        assert_eq!(
            not_found(Some(&claims(9, &["a", "b", "c", "d", "e"], 0))).as_deref(),
            Some("Not found in this version: a, b, c and 2 more")
        );
    }

    #[test]
    fn names_nobody_looked_at_are_spoken_of_too() {
        let left = |missing: &[&str], not_looked_at| Claims {
            not_looked_at,
            ..claims(40, missing, 0)
        };
        assert_eq!(
            not_found(Some(&left(&[], 5))).as_deref(),
            Some("5 names were not looked at")
        );
        assert_eq!(
            not_found(Some(&left(&["a"], 1))).as_deref(),
            Some("Not found in this version: a; 1 name was not looked at")
        );
        assert_ne!(look(Some(&left(&[], 5))), look(Some(&left(&[], 0))));
        let mut review = AgentReview {
            claims: Some(left(&["a"], 5)),
            ..Default::default()
        };
        let (text, meaning) = checked(&review).unwrap();
        assert_eq!(text, "40 names checked, 1 not found in this version, 5 not looked at");
        assert!(
            meaning.ends_with("5 names were not looked at: only the first 40 of a text are."),
            "{meaning}"
        );
        review.claims = Some(Claims {
            not_looked_at: 5,
            ..claims(0, &[], 40)
        });
        assert_eq!(checked(&review).unwrap().0, "0 names checked, 5 not looked at");
        let all = ClaimTotals {
            checked: 40,
            not_looked_at: 5,
            ..Default::default()
        };
        assert_eq!(
            totals(&all).unwrap(),
            "40 names checked in all reviews, every one found; 5 names were not looked at"
        );
    }

    #[test]
    fn the_summary_counts_the_findings_too() {
        let mut review = AgentReview::default();
        assert_eq!(checked(&review), None, "an older daemon looks nothing up");
        review.claims = Some(claims(4, &[], 0));
        assert_eq!(checked(&review).unwrap().0, "4 names checked");
        review.findings = vec![
            Finding {
                claims: Some(claims(8, &["x.rs:900"], 5)),
                ..Default::default()
            },
            Finding::default(),
        ];
        let (text, meaning) = checked(&review).unwrap();
        assert_eq!(text, "12 names checked, 1 not found in this version");
        assert!(meaning.ends_with("5 more could not be checked."), "{meaning}");
    }

    #[test]
    fn all_reviews_together_are_one_line() {
        let all = |checked, not_found| ClaimTotals {
            checked,
            not_found,
            ..Default::default()
        };
        assert_eq!(totals(&all(0, 0)), None);
        assert_eq!(
            totals(&all(212, 3)).unwrap(),
            "3 of 212 names in all reviews were not found"
        );
        assert_eq!(
            totals(&all(1_212, 1)).unwrap(),
            "1 of 1,212 names in all reviews was not found"
        );
        assert_eq!(
            totals(&all(40, 0)).unwrap(),
            "40 names checked in all reviews, every one found"
        );
    }
}
