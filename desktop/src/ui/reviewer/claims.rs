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

/// The names that were not found, in pieces with whether a piece is a name.
fn pieces(claims: &Claims) -> Option<Vec<(String, bool)>> {
    let missing = &claims.not_found;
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
    (!missing.is_empty()).then_some(out)
}

/// The same as plain text, for a row of the chat.
pub fn not_found(claims: Option<&Claims>) -> Option<String> {
    let pieces = pieces(claims?)?;
    Some(pieces.into_iter().map(|(text, _)| text).collect())
}

/// One quiet line under a text whose names are not all there. The tooltip has every name and why.
pub fn line(id: &str, claims: Option<&Claims>, p: &Palette, cx: &App) -> Option<AnyElement> {
    let claims = claims?;
    let pieces = pieces(claims)?;
    let all: Vec<String> = claims
        .not_found
        .iter()
        .map(|one| match one.why.as_str() {
            "" => one.text.clone(),
            why => format!("{}: {why}", one.text),
        })
        .collect();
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
    }
    all
}

/// "12 names checked, 1 not found in this version", with what that means.
pub fn checked(review: &AgentReview) -> Option<(String, String)> {
    let all = of_review(review);
    if all.checked == 0 {
        return None;
    }
    let mut text = format!("{} checked", counted(all.checked, "name"));
    if all.not_found > 0 {
        text.push_str(&format!(", {} not found in this version", n(all.not_found)));
    }
    let mut meaning =
        "The files, lines and names in the findings and in the summary, looked up in the version that was reviewed."
            .to_string();
    if all.unknown > 0 {
        meaning.push_str(&format!(" {} more could not be checked.", n(all.unknown)));
    }
    Some((text, meaning))
}

/// "3 of 212 names were not found in the version they are about", over all reviews.
pub fn totals(all: &ClaimTotals) -> Option<String> {
    let names = counted(all.checked, "name");
    match (all.checked, all.not_found) {
        (0, _) => None,
        (_, 0) => Some(format!("{names} checked in all reviews, every one found")),
        (_, 1) => Some(format!("1 of {names} in all reviews was not found")),
        (_, missing) => Some(format!("{} of {names} in all reviews were not found", n(missing))),
    }
}

/// What a row with these claims looks like; another value when the line under it changes.
pub fn look(claims: Option<&Claims>) -> Vec<&str> {
    let missing = claims.into_iter().flat_map(|c| &c.not_found);
    missing.map(|one| one.text.as_str()).collect()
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
