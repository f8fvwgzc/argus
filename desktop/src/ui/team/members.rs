//! What the admin of a workspace may do with a member, in words: which members can be changed,
//! what the roles are, and what removing one means. The page of the people (`people_page.rs`)
//! draws them.

use crate::api::team::{self, Member, Workspace};

/// What the roles are, for the admin and for everybody else.
pub const FOR_ADMIN: &str = "A viewer reads. A participant also writes, asks agents and works in the branches. Only \
                             you invite, admit and remove.";
pub const FOR_OTHERS: &str = "A viewer reads. A participant also writes, asks agents and works in the branches. Only \
                              the admin changes a role or removes a member.";
/// What removing a member means. Only this computer, the admin's, cuts the member off at once:
/// every other member's computer learns of it from this one, the next time the two are
/// connected.
pub const REMOVE_TEXT: &str = "This computer cuts them off at once. Each other member's computer does so when it next \
                               hears from this computer: keep the team link on here until every member was online once. \
                               What they fetched before stays with them. An open invite ends too.";

/// Whether the admin can change this member: everybody but the admin's own computer.
pub fn can_change(workspace: &Workspace, member: &Member) -> bool {
    workspace.is_admin() && !member.me && member.role != team::ADMIN && member.id != workspace.admin
}

/// The question before a member is removed.
pub fn remove_title(member: &str, workspace: &str) -> String {
    let member = match member.trim() {
        "" => "this member",
        name => name,
    };
    match workspace.trim() {
        "" => format!("Remove {member}?"),
        workspace => format!("Remove {member} from {workspace}?"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, role: &str, me: bool) -> Member {
        Member {
            id: id.into(),
            role: role.into(),
            me,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_admin_changes_a_member_and_never_the_admin() {
        let admin = Workspace {
            role: team::ADMIN.into(),
            admin: "a".into(),
            me: "a".into(),
            ..Default::default()
        };
        assert!(can_change(&admin, &member("b", team::PARTICIPANT, false)));
        assert!(can_change(&admin, &member("c", team::VIEWER, false)));
        assert!(!can_change(&admin, &member("a", team::ADMIN, true)));
        // Whatever the answer says of the role: the admin's computer is never changed.
        assert!(!can_change(&admin, &member("a", team::VIEWER, false)));
        assert!(!can_change(&admin, &member("d", team::ADMIN, false)));
        let participant = Workspace {
            role: team::PARTICIPANT.into(),
            admin: "a".into(),
            me: "b".into(),
            ..Default::default()
        };
        assert!(!can_change(&participant, &member("c", team::VIEWER, false)));
    }

    #[test]
    fn the_question_names_who_goes_and_from_where() {
        assert_eq!(remove_title("Tomo", "cart-demo"), "Remove Tomo from cart-demo?");
        assert_eq!(remove_title("Tomo", " "), "Remove Tomo?");
        assert_eq!(remove_title(" ", "cart-demo"), "Remove this member from cart-demo?");
        // Only the admin's computer cuts off at once: the others when they hear from it.
        assert!(REMOVE_TEXT.starts_with("This computer cuts them off at once."));
        assert!(REMOVE_TEXT.contains(
            "Each other member's computer does so when it next hears from this computer: keep the team link on"
        ));
        assert!(REMOVE_TEXT.ends_with("What they fetched before stays with them. An open invite ends too."));
        assert!(FOR_ADMIN.contains("Only you") && FOR_OTHERS.contains("Only the admin"));
    }
}
