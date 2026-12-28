//! The services of a monorepo, as the sidebar and the lists of conversations use them (DESIGN.md
//! section 4, "services"). A service is a folder inside the project; an issue and a session hold
//! its path. The sidebar's "Services" rows narrow the board and the conversations of the chosen
//! project to one of them ([`AppState::set_service`]); the lists of Sessions and Live then say so
//! in one quiet line that also shows all again ([`only_line`]). Chats have no service.

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};
use gpui_component::h_flex;

use crate::api::board::Issue;
use crate::api::projects::Service;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::parts;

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

/// The open issues of each of a project's services, in the order of `services`.
pub fn open_issues(issues: &[Issue], project: &str, services: &[Service]) -> Vec<usize> {
    let open = |service: &Service| {
        issues
            .iter()
            .filter(|i| i.project_id == project && i.is_open() && i.service == service.path)
            .count()
    };
    services.iter().map(open).collect()
}

/// The service the chosen project is narrowed to: its path and its name. None while every
/// project is shown: a service belongs to one project. A service that is not listed any more
/// keeps narrowing under its path, as the board does, until the user shows all again.
pub fn chosen(state: &AppState) -> Option<(String, SharedString)> {
    let path = state.place.service.clone().filter(|path| !path.is_empty())?;
    state.chosen_project()?;
    let name = match state.current_project() {
        Some(project) => project.service_name(&path).to_string(),
        None => path.clone(),
    };
    Some((path, name.into()))
}

/// What the line over a narrowed list says.
pub fn only_words(name: &str) -> String {
    format!("Only sessions of {name}")
}

/// The quiet line in the head of a list of sessions while the project is narrowed to a service:
/// which one, and "Show all". Nothing while all are shown.
pub fn only_line(state: &Entity<AppState>, name: Option<&SharedString>, p: &Palette) -> Option<AnyElement> {
    let name = name?;
    let (app, ink) = (state.clone(), p.accent_hover);
    Some(
        h_flex()
            .w_full()
            .flex_none()
            .px(parts::LIST_INSET)
            .pb(theme::SM)
            .gap(theme::SM)
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(div().min_w_0().truncate().child(only_words(name)))
            .child(
                div()
                    .id("service-show-all")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(p.accent)
                    .hover(move |s| s.text_color(ink))
                    .child("Show all")
                    .on_click(move |_, _, cx| app.update(cx, |s, cx| s.set_service(None, cx))),
            )
            .into_any_element(),
    )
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

    #[test]
    fn a_service_counts_its_open_issues() {
        let issue = |project: &str, service: &str, status: &str| Issue {
            project_id: project.into(),
            service: service.into(),
            status: status.into(),
            ..Default::default()
        };
        let issues = [
            issue("p1", "apps/api", "todo"),
            issue("p1", "apps/api", "in_progress"),
            issue("p1", "apps/api", "done"),
            issue("p1", "apps/web", "canceled"),
            issue("p1", "", "todo"),
            issue("p2", "apps/api", "todo"),
        ];
        let services = ["apps/api", "apps/web", "packages/ui"].map(|path| Service {
            name: path.rsplit('/').next().unwrap_or(path).into(),
            path: path.into(),
        });
        assert_eq!(open_issues(&issues, "p1", &services), [2, 0, 0]);
        assert_eq!(open_issues(&issues, "p2", &services), [1, 0, 0]);
        assert_eq!(open_issues(&issues, "p1", &[]), Vec::<usize>::new());
        assert_eq!(only_words("api"), "Only sessions of api");
    }
}
