//! The services of a monorepo, as the sidebar and the lists of conversations use them (DESIGN.md
//! section 4, "services"). A service is a folder inside a repository; an issue and a session hold
//! its path. The rows under the repository in the sidebar narrow the issues and the conversations to
//! one of them ([`AppState::choose`]); the head of the project says which. Chats have no service.

use gpui::SharedString;

use crate::state::AppState;

/// What a click on the row of a service leaves chosen: that service, or none after a second
/// click on the one that is chosen already.
pub fn toggled(now: Option<&str>, clicked: &str) -> Option<String> {
    (now != Some(clicked) && !clicked.is_empty()).then(|| clicked.to_string())
}

/// Whether something that lies in `service` (a path; empty: at the root, beside the services)
/// is listed while `chosen` is the service the project is narrowed to. The engine names the
/// deepest service of a folder, so only the same path counts.
pub fn takes(chosen: Option<&str>, service: &str) -> bool {
    chosen.is_none_or(|path| path == service)
}

/// The service that is chosen: its path and its name. None while every project is shown: a
/// service belongs to one. One that is not listed any more is not chosen any more either.
pub fn chosen(state: &AppState) -> Option<(String, SharedString)> {
    let path = state.place.service.clone().filter(|path| !path.is_empty())?;
    state.chosen_project()?;
    let name = match state.scoped_project() {
        Some(project) => project.service_name(&path).to_string(),
        None => path.clone(),
    };
    Some((path, name.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_click_on_a_service_shows_all_again() {
        assert_eq!(toggled(None, "apps/api").as_deref(), Some("apps/api"));
        assert_eq!(toggled(Some("apps/web"), "apps/api").as_deref(), Some("apps/api"));
        assert_eq!(toggled(Some("apps/api"), "apps/api"), None);
        assert_eq!(toggled(None, ""), None, "the root is no service");
    }

    #[test]
    fn a_narrowed_list_takes_only_what_lies_in_the_service() {
        assert!(takes(None, "apps/api") && takes(None, ""), "nothing is chosen: all");
        assert!(takes(Some("apps/api"), "apps/api"));
        assert!(!takes(Some("apps/api"), "apps/web"));
        assert!(!takes(Some("apps/api"), ""), "a session at the root is of no service");
        // A service inside another one is its own: the engine names the deepest.
        assert!(!takes(Some("apps"), "apps/api"));
    }
}
