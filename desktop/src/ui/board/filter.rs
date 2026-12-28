//! What narrows the board: words that stand in an issue, the service it is about, and three
//! facts about it. The app alone knows the filter and keeps it while it runs; the engine is asked
//! for the same board whatever is set. What is typed is the user's text: never logged.

use crate::api::board::Issue;

/// The filter of the board, without the service: that one is `Place::service`, which the
/// sidebar sets too.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    /// Words that stand in the title or in the text of an issue, or `#12`, its number.
    pub text: String,
    /// Only issues with a plan or with tasks.
    pub has_plan: bool,
    /// Only issues a model works on now.
    pub running: bool,
    /// Only issues that link a context.
    pub with_context: bool,
}

/// One of the three facts an issue can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    HasPlan,
    Running,
    WithContext,
}

impl Fact {
    pub const ALL: [Fact; 3] = [Fact::HasPlan, Fact::Running, Fact::WithContext];

    /// The words on its button.
    pub fn label(self) -> &'static str {
        match self {
            Fact::HasPlan => "Has a plan",
            Fact::Running => "Running",
            Fact::WithContext => "With context",
        }
    }
}

/// The issue has a plan: its text, or tasks.
pub fn has_plan(issue: &Issue) -> bool {
    !issue.plan.trim().is_empty() || !issue.tasks.is_empty()
}

impl Filter {
    pub fn is(&self, fact: Fact) -> bool {
        match fact {
            Fact::HasPlan => self.has_plan,
            Fact::Running => self.running,
            Fact::WithContext => self.with_context,
        }
    }

    pub fn toggle(&mut self, fact: Fact) {
        let on = match fact {
            Fact::HasPlan => &mut self.has_plan,
            Fact::Running => &mut self.running,
            Fact::WithContext => &mut self.with_context,
        };
        *on = !*on;
    }

    /// Something is set: issues can be hidden. `service` is the service the board is narrowed to.
    pub fn is_on(&self, service: Option<&str>) -> bool {
        !self.text.trim().is_empty() || self.has_plan || self.running || self.with_context || service.is_some()
    }

    /// The issue is shown with this filter and this service (its path; `None`: every service).
    pub fn shows(&self, issue: &Issue, service: Option<&str>) -> bool {
        if service.is_some_and(|path| issue.service != path) {
            return false;
        }
        if (self.has_plan && !has_plan(issue))
            || (self.running && !issue.is_running())
            || (self.with_context && issue.contexts.is_empty())
        {
            return false;
        }
        let mut words = self.text.split_whitespace().peekable();
        if words.peek().is_none() {
            return true;
        }
        let (title, body) = (issue.title.to_lowercase(), issue.body.to_lowercase());
        let number = format!("#{}", issue.number);
        words.all(|word| {
            let word = word.to_lowercase();
            word == number || title.contains(&word) || body.contains(&word)
        })
    }

    /// How many of these issues the filter shows, and how many there are. Counted over the
    /// cards the columns hold, done and canceled ones too: what the line says is what is seen.
    pub fn shown_of<'a>(&self, issues: impl IntoIterator<Item = &'a Issue>, service: Option<&str>) -> (usize, usize) {
        issues.into_iter().fold((0, 0), |(shown, all), issue| {
            (shown + usize::from(self.shows(issue, service)), all + 1)
        })
    }
}

/// The quiet line beside "Clear": how many of the board's issues the filter shows.
pub fn showing_words((shown, all): (usize, usize)) -> String {
    let issues = if all == 1 { "issue" } else { "issues" };
    format!("Showing {shown} of {all} {issues}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::{IssueRun, PlanTask};

    fn issue(number: i64, title: &str) -> Issue {
        Issue {
            id: format!("i{number}"),
            number,
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_set_shows_every_issue() {
        let filter = Filter::default();
        assert!(!filter.is_on(None));
        assert!(filter.shows(&issue(1, "Fix the cache"), None));
        assert_eq!(filter.shown_of(&[issue(1, "a"), issue(2, "b")], None), (2, 2));
        // Spaces alone are no words.
        let spaces = Filter {
            text: "   ".into(),
            ..Default::default()
        };
        assert!(!spaces.is_on(None) && spaces.shows(&issue(1, "a"), None));
    }

    #[test]
    fn every_word_must_stand_in_the_title_or_the_text_whatever_the_letters_case() {
        let mut one = issue(12, "Charge the saved Card");
        one.body = "At checkout, with the token of the provider.".into();
        let typed = |text: &str| Filter {
            text: text.into(),
            ..Default::default()
        };
        assert!(typed("card").shows(&one, None));
        assert!(
            typed("CHARGE token").shows(&one, None),
            "one word in the title, one in the text"
        );
        assert!(!typed("card refund").shows(&one, None), "one word is nowhere");
        assert!(typed("#12").shows(&one, None), "its number");
        assert!(!typed("#1").shows(&one, None), "not a part of the number");
        assert!(typed("  saved   ").is_on(None));
    }

    #[test]
    fn the_three_facts_and_the_service_each_hide_what_does_not_have_them() {
        let plain = issue(1, "No plan");
        let mut planned = issue(2, "Plan text");
        planned.plan = "First this.".into();
        let mut tasked = issue(3, "Tasks");
        tasked.tasks = vec![PlanTask::default()];
        let mut running = issue(4, "Running");
        running.run = IssueRun {
            state: "running".into(),
            ..Default::default()
        };
        let mut linked = issue(5, "Linked");
        linked.contexts = vec!["c1".into()];
        linked.service = "apps/api".into();
        let all = [plain, planned, tasked, running, linked];
        let shown = |filter: &Filter, service: Option<&str>| -> Vec<i64> {
            all.iter()
                .filter(|i| filter.shows(i, service))
                .map(|i| i.number)
                .collect()
        };
        let with = |fact: Fact| {
            let mut filter = Filter::default();
            filter.toggle(fact);
            assert!(filter.is(fact) && filter.is_on(None));
            filter
        };
        assert_eq!(shown(&with(Fact::HasPlan), None), [2, 3]);
        assert_eq!(shown(&with(Fact::Running), None), [4]);
        assert_eq!(shown(&with(Fact::WithContext), None), [5]);
        // The service is the path an issue holds; an issue without one is of no service.
        let none = Filter::default();
        assert!(none.is_on(Some("apps/api")));
        assert_eq!(shown(&none, Some("apps/api")), [5]);
        assert_eq!(shown(&none, Some("apps/web")), [] as [i64; 0]);
        assert_eq!(none.shown_of(&all, Some("apps/api")), (1, 5));
        // Two at once: both must hold.
        let mut both = with(Fact::WithContext);
        both.toggle(Fact::Running);
        assert_eq!(shown(&both, None), [] as [i64; 0]);
        both.toggle(Fact::Running);
        assert_eq!(shown(&both, None), [5], "a second click takes it away");
    }

    #[test]
    fn the_line_counts_what_is_shown_of_what_the_columns_hold() {
        assert_eq!(showing_words((3, 20)), "Showing 3 of 20 issues");
        assert_eq!(showing_words((20, 20)), "Showing 20 of 20 issues");
        assert_eq!(showing_words((0, 1)), "Showing 0 of 1 issue");
        assert_eq!(showing_words((0, 0)), "Showing 0 of 0 issues");
        // Done and canceled issues stand in columns too: they count on both sides.
        let mut done = issue(1, "Shipped");
        done.status = "done".into();
        let mut canceled = issue(2, "Dropped");
        canceled.status = "canceled".into();
        let open = issue(3, "Open card");
        let typed = Filter {
            text: "card".into(),
            ..Default::default()
        };
        assert_eq!(typed.shown_of(&[done, canceled, open], None), (1, 3));
    }
}
