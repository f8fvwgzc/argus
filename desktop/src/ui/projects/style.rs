//! Shared pieces of the project views: the size and spacing tokens of DESIGN.md section 2 they
//! use, colour roles on top of [`Palette`], live state dots with words, compact numbers and
//! durations.
//!
//! Colour roles go through the functions here (not raw palette fields in every view) so the
//! views follow `theme.rs` when its palette grows the DESIGN.md roles.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement as _,
    Pixels, SharedString, Styled as _, Window, div, px,
};
use gpui_component::h_flex;

use crate::api::projects::{TokenUse, session_status};
use crate::app::app_state;
use crate::theme::{self, Palette};
pub use crate::ui::icons;
use crate::ui::parts::sidebar_width;
use crate::ui::widgets::{self, DotState};

/// Spacing scale (4 px base).
pub mod sp {
    use gpui::{Pixels, px};

    pub const S1: Pixels = px(2.);
    pub const S2: Pixels = px(4.);
    pub const S3: Pixels = px(6.);
    pub const S4: Pixels = px(8.);
    pub const S5: Pixels = px(12.);
}

/// Width a project's page has for its content, beside the rail, the sidebar and the list.
pub fn page_width(window: &Window, cx: &App) -> f32 {
    let list = if app_state(cx).read(cx).shows_list() {
        theme::LIST_WIDTH
    } else {
        Pixels::ZERO
    };
    (window.viewport_size().width - sidebar_width(cx) - list - theme::XXL * 2.).as_f32()
}

/// Two-line worktree rows.
pub const WORKTREE_ROW: Pixels = px(48.);
/// Diff lines.
pub const DIFF_ROW: Pixels = px(20.);
/// Review file rows.
pub const FILE_ROW: Pixels = px(28.);
/// Dots in tables and lists.
pub const DOT: Pixels = px(6.);
/// Icons in dense table cells and pills.
pub const ICON_DENSE: Pixels = px(12.);
/// Icons in buttons, nav and inputs.
pub const ICON: Pixels = px(14.);
/// Controls in toolbars and filters.
pub const CONTROL_SMALL: Pixels = px(28.);
/// Radius of controls.
pub const RADIUS_CONTROL: Pixels = theme::RADIUS_BUTTON;
/// The working pulse: 1.6 s.
pub const PULSE: Duration = Duration::from_millis(1600);

/// Success (exit code 0, additions).
pub fn success(p: &Palette) -> Hsla {
    p.success
}

/// Info (finished, unseen; renames).
pub fn info(p: &Palette) -> Hsla {
    p.accent
}

/// `color` at another opacity.
pub fn alpha(color: Hsla, a: f32) -> Hsla {
    Hsla { a, ..color }
}

/// Live state of a session, worktree or project, as a dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    /// Accent, pulsing.
    Working,
    /// Warning.
    NeedsYou,
    /// Info.
    Finished,
    /// Hollow.
    Idle,
    /// Danger.
    Failed,
    /// Tertiary, solid.
    Muted,
}

impl From<DotState> for Live {
    fn from(state: DotState) -> Self {
        match state {
            DotState::Working => Self::Working,
            DotState::NeedsYou => Self::NeedsYou,
            DotState::Finished | DotState::Up => Self::Finished,
            DotState::Idle => Self::Idle,
            DotState::Down => Self::Failed,
            DotState::Unknown => Self::Muted,
        }
    }
}

/// Dot and word of a session status (`session_status`).
pub fn session_live(status: &str) -> (Live, &'static str) {
    match status {
        session_status::RUNNING => (Live::Working, "running"),
        session_status::WAITING => (Live::NeedsYou, "waiting"),
        session_status::STALLED => (Live::NeedsYou, "stalled"),
        session_status::IDLE => (Live::Idle, "idle"),
        session_status::DONE => (Live::Finished, "done"),
        session_status::FAILED => (Live::Failed, "failed"),
        session_status::INTERRUPTED => (Live::Muted, "interrupted"),
        session_status::ARCHIVED => (Live::Idle, "archived"),
        _ => (Live::Muted, "unknown"),
    }
}

/// True for statuses that can still change (worth polling).
pub fn is_live_status(status: &str) -> bool {
    matches!(
        status,
        session_status::RUNNING | session_status::WAITING | session_status::STALLED
    )
}

/// A state dot of `size`; `Working` pulses (only while it is drawn).
pub fn dot(id: impl Into<ElementId>, live: Live, size: Pixels, p: &Palette) -> AnyElement {
    let base = div().flex_none().size(size).rounded_full();
    match live {
        Live::Working => base
            .bg(p.accent)
            .with_animation(
                id,
                Animation::new(PULSE)
                    .repeat()
                    .with_easing(gpui::pulsating_between(0.35, 1.0)),
                |dot, t| dot.opacity(t),
            )
            .into_any_element(),
        Live::NeedsYou => base.bg(p.warn).into_any_element(),
        Live::Finished => base.bg(info(p)).into_any_element(),
        Live::Failed => base.bg(p.bad).into_any_element(),
        Live::Muted => base.bg(p.dim).into_any_element(),
        Live::Idle => base.border_1().border_color(p.dim).into_any_element(),
    }
}

/// Status as "dot + word" (DESIGN.md: never a filled badge).
pub fn status_word(id: impl Into<ElementId>, status: &str, p: &Palette) -> AnyElement {
    let (live, word) = session_live(status);
    h_flex()
        .flex_none()
        .gap(sp::S3)
        .child(dot(id, live, DOT, p))
        .child(
            div()
                .text_size(theme::LABEL)
                .text_color(if live == Live::Idle || live == Live::Muted {
                    p.dim
                } else {
                    p.ink
                })
                .child(word),
        )
        .into_any_element()
}

/// A small outlined chip (client, model, agent, refs).
pub fn chip(text: impl Into<SharedString>, color: Hsla) -> gpui::Div {
    div()
        .flex_none()
        .px(sp::S3)
        .rounded_full()
        .border_1()
        .border_color(alpha(color, 0.45))
        .text_size(theme::LABEL)
        .text_color(color)
        .whitespace_nowrap()
        .child(text.into())
}

/// The agent chip for commits and worktrees attributed to Codex.
pub fn agent_chip(agent: &str, p: &Palette) -> AnyElement {
    let label = match agent {
        "codex" => "Codex".to_string(),
        other => other.to_string(),
    };
    h_flex()
        .flex_none()
        .gap(sp::S1)
        .px(sp::S3)
        .rounded_full()
        .bg(p.accent_soft)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.accent)
        .child(icons::dense_kit(gpui_component::IconName::Bot).size(ICON_DENSE))
        .child(label)
        .into_any_element()
}

/// Compact count: `950`, `9.5K`, `12K`, `4.1M`.
pub fn compact(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let a = n.unsigned_abs() as f64;
    let (value, unit) = if a >= 1e9 {
        (a / 1e9, "B")
    } else if a >= 1e6 {
        (a / 1e6, "M")
    } else if a >= 1e3 {
        (a / 1e3, "K")
    } else {
        return n.to_string();
    };
    if value < 10. {
        let text = widgets::to_fixed(value, 1);
        format!("{sign}{}{unit}", text.trim_end_matches(".0"))
    } else {
        format!("{sign}{}{unit}", widgets::to_fixed(value, 0))
    }
}

/// Duration of a command or turn: `820 ms`, `5.3 s`, `42 s`, `2 min 5 s`, `1 h 3 min`.
pub fn duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1000 {
        return format!("{ms} ms");
    }
    let s = ms as f64 / 1000.;
    if s < 10. {
        return format!("{} s", widgets::to_fixed(s, 1));
    }
    let secs = ms / 1000;
    if secs < 60 {
        return format!("{secs} s");
    }
    if secs < 3600 {
        let rest = secs % 60;
        return if rest == 0 {
            format!("{} min", secs / 60)
        } else {
            format!("{} min {rest} s", secs / 60)
        };
    }
    format!("{} h {} min", secs / 3600, (secs % 3600) / 60)
}

/// Local wall-clock time of a millisecond timestamp: `15:04:05`.
pub fn clock(at_ms: i64) -> String {
    if at_ms <= 0 {
        return widgets::UNKNOWN.into();
    }
    match widgets::local_time((at_ms / 1000) as f64) {
        Some(t) => format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second),
        None => widgets::UNKNOWN.into(),
    }
}

/// Short local date of Unix seconds: `12/17 15:04` (this year) or `12/17/2025`.
pub fn short_date(seconds: i64, now: i64) -> String {
    if seconds <= 0 {
        return widgets::UNKNOWN.into();
    }
    let (Some(t), Some(today)) = (widgets::local_time(seconds as f64), widgets::local_time(now as f64)) else {
        return widgets::UNKNOWN.into();
    };
    if t.year == today.year {
        format!("{}/{} {:02}:{:02}", t.month, t.day, t.hour, t.minute)
    } else {
        format!("{}/{}/{}", t.month, t.day, t.year)
    }
}

/// Token use as chips text: `in 1.8M · cached 1.6M · out 21K · thinking 9.8K`.
pub fn token_parts(t: &TokenUse) -> Vec<(&'static str, String)> {
    let mut parts = vec![("in", compact(t.input))];
    if t.cached > 0 {
        parts.push(("cached", compact(t.cached)));
    }
    parts.push(("out", compact(t.output)));
    if t.reasoning > 0 {
        parts.push(("thinking", compact(t.reasoning)));
    }
    parts
}

/// Short sha.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Last path component.
pub fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// The folder of a file with its last slash, and its name. A folder keeps the slash that says so.
pub fn in_folder(path: &str) -> (&str, &str) {
    let folder = path.trim_end_matches('/').rfind('/').map_or(0, |slash| slash + 1);
    path.split_at(folder)
}

/// The name of a file, then its folder: where the room is narrow, the folder is cut and not the name. Its
/// owner gives the whole path as a tooltip.
pub fn file_name(path: &str, p: &Palette) -> Div {
    let (folder, name) = in_folder(path);
    h_flex()
        .min_w_0()
        .child(div().flex_none().max_w_full().truncate().child(name.to_string()))
        .when(!folder.is_empty(), |s| {
            s.child(
                div()
                    .min_w_0()
                    .pl(sp::S2)
                    .truncate()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(folder.to_string()),
            )
        })
}

/// `~/…` for paths under `$HOME`.
pub fn tilde(path: &str) -> String {
    match crate::cli::home_dir().and_then(|home| home.to_str().map(str::to_string)) {
        Some(home) if !home.is_empty() => match path.strip_prefix(&home) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
            _ => path.to_string(),
        },
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_counts() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(950), "950");
        assert_eq!(compact(1_000), "1K");
        assert_eq!(compact(9_540), "9.5K");
        assert_eq!(compact(21_400), "21K");
        assert_eq!(compact(1_840_000), "1.8M");
        assert_eq!(compact(-12_000), "-12K");
        assert_eq!(compact(5_000_000_000), "5B");
    }

    #[test]
    fn durations_are_short() {
        assert_eq!(duration(41), "41 ms");
        assert_eq!(duration(5321), "5.3 s");
        assert_eq!(duration(42_000), "42 s");
        assert_eq!(duration(125_000), "2 min 5 s");
        assert_eq!(duration(120_000), "2 min");
        assert_eq!(duration(3_780_000), "1 h 3 min");
        assert_eq!(duration(-5), "0 ms");
    }

    #[test]
    fn statuses_map_to_dots() {
        assert_eq!(session_live("running"), (Live::Working, "running"));
        assert_eq!(session_live("waiting").0, Live::NeedsYou);
        assert_eq!(session_live("failed").0, Live::Failed);
        assert_eq!(session_live("whatever"), (Live::Muted, "unknown"));
        assert!(is_live_status("stalled"));
        assert!(!is_live_status("done"));
    }

    #[test]
    fn names_and_shas() {
        assert_eq!(short_sha("0123456789"), "0123456");
        assert_eq!(short_sha("abc"), "abc");
        assert_eq!(base_name("/a/b/wt/"), "wt");
        assert_eq!(base_name("wt"), "wt");
        assert_eq!(in_folder("src/ui/chat.rs"), ("src/ui/", "chat.rs"));
        assert_eq!(in_folder("/chat.rs"), ("/", "chat.rs"));
        assert_eq!(in_folder("chat.rs"), ("", "chat.rs"));
        assert_eq!(in_folder("docs/new/"), ("docs/", "new/"), "a new folder has a name too");
        assert_eq!(in_folder("/"), ("", "/"));
        let parts = token_parts(&TokenUse {
            input: 1_840_000,
            cached: 0,
            output: 900,
            reasoning: 0,
            total: 0,
        });
        assert_eq!(parts, vec![("in", "1.8M".to_string()), ("out", "900".to_string())]);
    }
}
