//! Wire types of the skills on this computer, tolerant like [`super::models`].

use super::models::wire;

wire! {
    /// `GET skills`, and the answer to `POST skills`, which changes what is done with them.
    pub struct Skills {
        /// Argus names the skills that fit a message.
        pub on: bool,
        /// The skills of Claude Code count too.
        pub claude: bool,
        /// Codex sends its own list of them in every conversation.
        pub codex_list: bool,
        pub skills: Vec<Skill>,
    }

    pub struct Skill {
        pub name: String,
        pub about: String,
        pub path: String,
        /// `repository`, `yours`, `plugin`, `codex`, `company`, `claude`.
        pub source: String,
        /// `auto`, `always`, `off`.
        pub state: String,
        pub only_by_name: bool,
    }
}

impl Skill {
    pub fn source_label(&self) -> &'static str {
        match self.source.as_str() {
            "repository" => "Repository",
            "plugin" => "Plugin",
            "codex" => "Codex",
            "company" => "Company",
            "claude" => "Claude Code",
            _ => "Yours",
        }
    }

    /// Whether `words` are in its name or in what it is for.
    pub fn is_about(&self, words: &str) -> bool {
        let text = format!("{} {}", self.name, self.about).to_lowercase();
        words.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}
