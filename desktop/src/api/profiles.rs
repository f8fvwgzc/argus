//! Wire types and paths of recorded profiles (DESIGN.md section 13), tolerant like [`super::models`].
//!
//! The app draws the flame graph itself from every call of a profile (`GET profiles/<id>/calls`), so
//! that zooming needs no second question. Nothing here starts a profiler.

use super::encode_component;
use super::models::wire;

wire! {
    /// `GET profiles?repo=<folder>`, the newest recording first.
    pub struct ProfilesResponse {
        /// How many the daemon keeps of one folder.
        pub kept: i64,
        pub profiles: Vec<ProfileHead>,
    }

    /// What a list shows of a profile. Times are milliseconds since 1970.
    pub struct ProfileHead {
        pub id: String,
        pub title: String,
        pub file: String,
        pub format: String,
        pub recorded_at: Option<i64>,
        /// The profile does not say when it was recorded: it is the time its file was last written.
        pub time_of_file: bool,
        pub imported_at: i64,
        pub samples: i64,
        /// False: it counts stretches of time, not samples.
        pub sampled: bool,
        /// `"samples" | "nanoseconds" | "bytes" | "count"`.
        pub unit: String,
        pub measure: String,
        pub total: f64,
        /// The part that ended in the project's own code or in what that called, 0 to 1.
        pub own_share: f64,
        /// How much of that is tied to a function.
        pub tied_share: Option<f64>,
        pub notes: Vec<String>,
    }

    /// `GET profiles/<id>/calls`.
    pub struct Calls {
        pub profile: ProfileHead,
        /// The functions were compared with the code as it is now.
        pub compared: bool,
        pub functions: Vec<Function>,
        /// Function, caller and own weight; callers first, and the first call is the root and its own
        /// caller.
        pub calls: Vec<(u32, u32, f64)>,
        /// The measured functions of the project, the heaviest first.
        pub symbols: Vec<Symbol>,
    }

    pub struct Function {
        pub name: String,
        /// `"own" | "library" | "unknown"`.
        pub place: String,
        /// In the project's folder, for its own code.
        pub path: Option<String>,
        pub line: Option<i64>,
    }

    /// A function of the project and the weight it has in the profile.
    pub struct Symbol {
        pub name: String,
        pub qualified_name: String,
        pub path: String,
        pub start_line: i64,
        pub end_line: i64,
        /// Its text since the recording: `"same" | "maybe" | "changed" | "gone" | "unknown"`.
        pub change: String,
        /// Weight of its own lines.
        pub own: f64,
        /// The same with the library code it calls itself.
        pub here: f64,
        /// Everything that ran while it was on the stack.
        pub total: f64,
        pub callers: Vec<Share>,
        pub lines: Vec<LineShare>,
    }

    pub struct Share {
        pub name: String,
        pub weight: f64,
    }

    pub struct LineShare {
        pub line: i64,
        pub weight: f64,
        pub text: String,
    }

    /// `GET profiles/<id>/hot`: the very text Codex gets, or why it gets none.
    pub struct Hot {
        pub text: Option<String>,
        pub tokens: i64,
        pub reason: Option<String>,
        /// The setting: `"off" | "shadow" | "trial" | "on"`.
        pub profile_notes: String,
        /// "Add graph context" is on.
        pub packs: bool,
        /// The title of the newer profile that a message about speed hears of
        /// instead of this one.
        pub told_instead: Option<String>,
    }

    /// `POST profiles/import`.
    pub struct Imported {
        pub profile: ProfileHead,
        /// Older ones that gave way.
        pub dropped: i64,
    }

    /// `DELETE profiles/<id>`.
    pub struct Deleted {
        pub deleted: bool,
    }
}

/// `profiles/import`, a POST with `{"path", "repo"}`.
pub const IMPORT: &str = "profiles/import";

/// `profiles?repo=<folder>`.
pub fn profiles_path(folder: &str) -> String {
    format!("profiles?repo={}", encode_component(folder))
}

/// `profiles/<id>`, for `DELETE`.
pub fn profile_path(id: &str) -> String {
    format!("profiles/{}", encode_component(id))
}

/// `profiles/<id>/calls?repo=<folder>`.
pub fn calls_path(id: &str, folder: &str) -> String {
    format!("{}/calls?repo={}", profile_path(id), encode_component(folder))
}

/// `profiles/<id>/hot?repo=<folder>`.
pub fn hot_path(id: &str, folder: &str) -> String {
    format!("{}/hot?repo={}", profile_path(id), encode_component(folder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;
    use serde_json::json;

    #[test]
    fn the_calls_of_the_contract_are_read() {
        let calls: Calls = from_value(&json!({
            "profile": {"id": "p1", "title": "import", "recorded_at": 1_734_400_000_000_i64, "samples": 300,
                        "sampled": true, "unit": "nanoseconds", "total": 300, "own_share": 0.8, "tied_share": null},
            "compared": true,
            "functions": [{"name": "(all)", "place": "unknown"},
                          {"name": "total", "place": "own", "path": "shop/prices.py", "line": 6, "symbol": 0}],
            "calls": [[0, 0, 0.0], [1, 0, 300]],
            "symbols": [{"name": "total", "path": "shop/prices.py", "start_line": 6, "end_line": 10,
                         "change": "same", "own": 300.0, "here": 300.0, "total": 300.0,
                         "callers": [], "lines": [{"line": 9, "weight": 300.0, "text": "result += 1"}]}]}));
        assert_eq!(calls.calls, [(0, 0, 0.0), (1, 0, 300.0)]);
        assert_eq!(calls.functions[1].path.as_deref(), Some("shop/prices.py"));
        assert_eq!((calls.profile.total, calls.profile.tied_share), (300.0, None));
        assert_eq!(calls.symbols[0].lines[0].line, 9);
    }

    #[test]
    fn a_folder_of_any_name_fits_into_a_path() {
        assert_eq!(profiles_path("/a b/c&d"), "profiles?repo=%2Fa%20b%2Fc%26d");
        assert_eq!(calls_path("p1", "/a"), "profiles/p1/calls?repo=%2Fa");
        assert_eq!(hot_path("p1", "/a"), "profiles/p1/hot?repo=%2Fa");
    }
}
