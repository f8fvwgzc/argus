//! The header over a session that is read: where it belongs, its title, its model, tokens, folder
//! and dates. The Projects and the Live section show the same one.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClipboardItem, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::h_flex;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::tooltip::Tooltip;

use super::projects::sessions::{client_icon, session_title};
use super::projects::style;
use super::{icons, parts, widgets};
use crate::api::projects::{CodexSession, LiveSession, TokenUse};
use crate::state::AppState;
use crate::theme::{self, Palette};

/// What the header says about a session.
#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub id: SharedString,
    pub title: SharedString,
    pub project: Option<(SharedString, SharedString)>,
    pub client: String,
    pub cwd: String,
    pub branch: Option<String>,
    pub status: String,
    pub model: String,
    pub effort: Option<String>,
    pub turns: i64,
    pub tokens: TokenUse,
    pub context_fill: Option<f64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl SessionInfo {
    /// `project` is used where the answer does not name it.
    pub fn of_session(s: &CodexSession, project: Option<(SharedString, SharedString)>) -> Self {
        let own = (!s.project_id.is_empty()).then(|| (s.project_id.clone().into(), s.project.clone().into()));
        Self {
            id: s.id.clone().into(),
            title: session_title(&s.title),
            project: own.or(project),
            client: s.client.clone(),
            cwd: s.cwd.clone(),
            branch: s.branch.clone().filter(|b| !b.is_empty()),
            status: s.status.clone(),
            model: s.model.clone(),
            effort: s.effort.clone().filter(|e| !e.is_empty()),
            turns: s.turns,
            tokens: s.tokens.clone(),
            context_fill: s.context_fill,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }

    pub fn of_live(s: &LiveSession) -> Self {
        Self {
            id: s.id.clone().into(),
            title: session_title(&s.title),
            project: s
                .project_id
                .clone()
                .zip(s.project.clone())
                .map(|(id, name)| (id.into(), name.into())),
            status: s.status.clone(),
            model: s.model.clone(),
            turns: s.turns,
            tokens: s.tokens.clone(),
            context_fill: s.context_fill,
            created_at: s.started_at,
            updated_at: s.updated_at,
            ..Self::default()
        }
    }

    /// The facts after the model: "12 turns · 1.8M in · 96% cached · 21K out · 45% reasoning".
    fn facts(&self) -> String {
        let mut facts = Vec::new();
        match self.turns {
            ..=0 => {}
            1 => facts.push("1 turn".to_string()),
            n => facts.push(format!("{n} turns")),
        }
        facts.extend(token_facts(&self.tokens));
        facts.join(" · ")
    }
}

/// "1.8M in", "96% cached", "21K out", "45% reasoning".
pub fn token_facts(t: &TokenUse) -> Vec<String> {
    if t.input <= 0 {
        return Vec::new();
    }
    let mut facts = vec![
        format!("{} in", style::compact(t.input)),
        format!("{} cached", widgets::pct(t.cached, t.input)),
        format!("{} out", style::compact(t.output)),
    ];
    if t.output > 0 {
        facts.push(format!("{} reasoning", widgets::pct(t.reasoning, t.output)));
    }
    facts
}

/// How full the context window is: a short bar and the percentage.
pub fn context_bar(fill: f64, p: &Palette) -> AnyElement {
    let fill = fill.clamp(0., 1.) as f32;
    h_flex()
        .flex_none()
        .gap(theme::ICON_GAP)
        .child(
            div().w(px(48.)).h(px(4.)).rounded_full().bg(p.muted).child(
                div()
                    .h_full()
                    .w(relative(fill))
                    .rounded_full()
                    .bg(if fill > 0.85 { p.warn } else { p.accent }),
            ),
        )
        .child(format!("{:.0}% context", fill * 100.))
        .into_any_element()
}

/// The badge of a project; a click opens the project.
pub fn project_badge(id: SharedString, name: SharedString, state: &Entity<AppState>, p: &Palette) -> AnyElement {
    let state = state.clone();
    div()
        .id("reader-project")
        .min_w_0()
        .cursor_pointer()
        .tooltip(|window, cx| Tooltip::new("Open the project").build(window, cx))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_project(id.clone(), cx)))
        .child(parts::badge(name, p))
        .into_any_element()
}

/// A branch with its icon.
pub fn branch(name: impl Into<SharedString>) -> AnyElement {
    parts::meta_item(icons::git_branch(), name)
}

/// The header of a session.
pub fn session_header(info: &SessionInfo, state: &Entity<AppState>, p: &Palette) -> AnyElement {
    let mut lead = vec![
        client_icon(&info.client).size(px(15.)).flex_none().into_any_element(),
        div().flex_none().child("Codex").into_any_element(),
    ];
    if let Some((id, name)) = info.project.clone() {
        lead.push(project_badge(id, name, state, p));
    }
    if let Some(name) = &info.branch {
        lead.push(branch(name.clone()));
    }
    if style::is_live_status(&info.status) || matches!(info.status.as_str(), "failed" | "interrupted") {
        lead.push(style::status_word("reader-state", &info.status, p));
    }

    let (id, cwd) = (info.id.clone(), info.cwd.clone());
    let menu = parts::icon_button("reader-menu", icons::more(), "More")
        .dropdown_menu(move |menu, _, _| {
            let copy = |label: &'static str, text: String| {
                PopupMenuItem::new(label)
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
            };
            let mut menu = menu;
            if !cwd.is_empty() {
                let folder = PathBuf::from(&cwd);
                menu = menu
                    .item(PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&folder)))
                    .item(copy("Copy path", cwd.clone()));
            }
            menu.item(copy("Copy resume command", format!("codex resume {id}")))
                .item(copy("Copy session id", id.to_string()))
        })
        .into_any_element();

    let mut meta = Vec::new();
    let facts = info.facts();
    if !info.model.is_empty() || !facts.is_empty() {
        let model = match &info.effort {
            Some(effort) => format!("{} {effort}", info.model),
            None => info.model.clone(),
        };
        meta.push(
            h_flex()
                .min_w_0()
                .gap(theme::SM)
                .children((!info.model.is_empty()).then(|| parts::outline_badge(model, p.model)))
                .child(div().min_w_0().truncate().child(facts))
                .children(info.context_fill.map(|fill| context_bar(fill, p)))
                .into_any_element(),
        );
    }
    if !info.cwd.is_empty() {
        meta.push(parts::meta_item(icons::folder(), style::tilde(&info.cwd)));
    }
    let mut dates = Vec::new();
    if info.created_at > 0 {
        dates.push(format!("Created {}", widgets::when_long(info.created_at)));
    }
    if info.updated_at > 0 {
        dates.push(format!("Updated {}", widgets::when_long(info.updated_at)));
    }
    if !dates.is_empty() {
        meta.push(parts::meta_item(icons::calendar(), dates.join(" · ")));
    }

    parts::ReaderHeader {
        id: "session-header",
        lead,
        actions: vec![menu],
        title: parts::reader_title(info.title.clone()),
        meta,
    }
    .build(p)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_are_shares_where_shares_matter() {
        let info = SessionInfo {
            turns: 12,
            tokens: TokenUse {
                input: 1_840_000,
                cached: 1_766_400,
                output: 21_000,
                reasoning: 9_450,
                total: 1_861_000,
            },
            ..Default::default()
        };
        assert_eq!(
            info.facts(),
            "12 turns · 1.8M in · 96% cached · 21K out · 45% reasoning"
        );
        assert!(token_facts(&TokenUse::default()).is_empty());
        assert_eq!(SessionInfo::default().facts(), "");
    }

    #[test]
    fn the_project_comes_from_the_answer_first() {
        let outside = Some(("p1".into(), "list".into()));
        let named = CodexSession {
            project_id: "p2".into(),
            project: "shop".into(),
            ..Default::default()
        };
        assert_eq!(
            SessionInfo::of_session(&named, outside.clone()).project,
            Some(("p2".into(), "shop".into()))
        );
        assert_eq!(
            SessionInfo::of_session(&CodexSession::default(), outside.clone()).project,
            outside
        );
    }
}
