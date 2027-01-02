//! Codex's own list of skills, in its config.toml: `[skills] include_instructions`. Codex gives
//! the list 2% of the window. With more skills than that it leaves out what they are for and
//! says so in every conversation. Off, neither the list nor that note is there, `$name` still
//! works for every skill, and Argus names the skills that fit a message ([`argus_skills`]).

use super::codex::{Codex, CodexStatus};
use super::codex_wrap::Switch;
use super::Outcome;
use toml_edit::{DocumentMut, Item, TableLike};

const MARK: &str =
    "# Argus names the skills that fit a message. `argus codex skills on` lets Codex list them all again.";
const KEY: &str = "include_instructions";

/// The lines Argus puts at the end of a config without `[skills]`.
fn block() -> String {
    format!("\n{MARK}\n[skills]\n{KEY} = false\n")
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.parse().map_err(|e| format!("it is not valid TOML: {e}"))
}

/// The table `skills`, written with a header or in one line.
fn table(doc: &mut DocumentMut) -> Result<Option<&mut dyn TableLike>, String> {
    match doc.get_mut("skills") {
        None | Some(Item::None) => Ok(None),
        Some(item) => item
            .as_table_like_mut()
            .map(Some)
            .ok_or("`skills` in it is not a table".into()),
    }
}

/// Runs `change` on the text without what an editor of Windows puts around it, and puts that back.
fn plain(text: &str, change: impl FnOnce(&str) -> Result<String, String>) -> Result<String, String> {
    let (bom, rest) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let crlf = rest.contains("\r\n");
    let new = change(&rest.replace("\r\n", "\n"))?;
    Ok(format!("{bom}{}", if crlf { new.replace('\n', "\r\n") } else { new }))
}

/// `text` with Codex's list off.
fn without_list(text: &str) -> Result<String, String> {
    plain(text, |text| {
        let mut doc = parse(text)?;
        // `[[skills.config]]` alone makes no header for it.
        let header = !doc
            .get("skills")
            .and_then(Item::as_table)
            .is_some_and(|skills| skills.is_implicit());
        match table(&mut doc)?.filter(|_| header) {
            None => {
                let end = if text.is_empty() || text.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                return Ok(format!("{text}{end}{}", block()));
            }
            Some(skills) if skills.get(KEY).and_then(Item::as_bool) == Some(false) => return Ok(text.to_string()),
            Some(skills) => skills.insert(KEY, toml_edit::value(false)),
        };
        // In a table of one line there is no room for the remark.
        let skills = doc["skills"].as_table_mut();
        if let Some(mut key) = skills.and_then(|skills| skills.key_mut(KEY)) {
            key.leaf_decor_mut().set_prefix(format!("{MARK}\n"));
        }
        Ok(doc.to_string())
    })
}

/// `text` with Codex's list as it is without a setting: on.
fn with_list(text: &str) -> Result<String, String> {
    plain(text, |text| {
        // As it was written: the lines go as they came.
        if let Some((before, after)) = text.split_once(&block()) {
            if after.is_empty() || after.starts_with(['\n', '[']) {
                return Ok(format!("{before}{after}"));
            }
        }
        let mut doc = parse(text)?;
        match table(&mut doc)? {
            Some(skills) if skills.get(KEY).and_then(Item::as_bool) == Some(false) => {
                skills.remove(KEY);
                Ok(doc.to_string())
            }
            _ => Ok(text.to_string()),
        }
    })
}

/// The config without Argus's switch, when it was Argus that wrote it.
pub(super) fn put_back(text: &str) -> Option<String> {
    let ours = text.contains(MARK);
    ours.then(|| with_list(text).ok()).flatten()
}

impl Codex<'_> {
    /// `argus codex skills on|off`.
    pub fn skills(&self, switch: Switch) -> Outcome<CodexStatus> {
        let text = self.read_text()?;
        let new = match switch {
            Switch::On => with_list(&text),
            Switch::Off => without_list(&text),
        };
        let new = new.map_err(|e| self.fail(e))?;
        let changed = new != text;
        if changed {
            self.back_up(&text, false)?;
            self.write(&new)?;
        }
        let mut status = self.status()?;
        let now = match (switch, changed) {
            (Switch::On, true) => "Codex lists its skills itself again",
            (Switch::On, false) => "Codex lists its skills itself already",
            (Switch::Off, true) => "Codex does not list its skills any more; $name still works for each of them",
            (Switch::Off, false) => "Codex does not list its skills already",
        };
        status.message = Some(match changed {
            true => format!("{now}. It counts in new conversations of Codex"),
            false => now.to_string(),
        });
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off and on again, and what Codex reads in between.
    fn there_and_back(text: &str) -> (String, String) {
        let off = without_list(text).unwrap();
        let table: toml_edit::DocumentMut = off.trim_start_matches('\u{feff}').parse().unwrap();
        assert_eq!(table["skills"][KEY].as_bool(), Some(false), "{off}");
        assert_eq!(without_list(&off).unwrap(), off, "twice is once");
        let on = with_list(&off).unwrap();
        (off, on)
    }

    #[test]
    fn the_file_is_as_before_when_the_list_is_back() {
        for text in [
            "",
            "model = \"x\"\n",
            "model = \"x\"\r\n[features]\r\na = true\r\n",
            "\u{feff}model = \"x\"\n",
            "[[skills.config]]\nname = \"pdf\"\nenabled = false\n\n[features]\na = true\n",
            "[skills]\nmax_context_tokens = 9000\n\n# mine\n[features]\na = true # yes\n",
        ] {
            let (off, on) = there_and_back(text);
            assert_eq!(on, text, "{off}");
            assert_eq!(put_back(&off).as_deref(), Some(text));
        }
        // Without an end of the last line it gets one.
        assert_eq!(there_and_back("a = 1").1, "a = 1\n");
    }

    #[test]
    fn a_setting_of_the_persons_own_is_found() {
        assert_eq!(
            with_list("[skills]\ninclude_instructions = false\n").unwrap(),
            "[skills]\n"
        );
        assert_eq!(put_back("[skills]\ninclude_instructions = false\n"), None);
        let (off, _) = there_and_back("[skills]\ninclude_instructions = true\n");
        assert!(!off.contains("true"), "{off}");
        there_and_back("skills = { max_context_tokens = 5 }\n");
        // Lines someone wrote under Argus's own.
        let (off, _) = there_and_back("a = 1\n");
        let more = format!("{off}max_context_tokens = 5\n");
        let on = with_list(&more).unwrap();
        assert!(
            on.contains("[skills]\nmax_context_tokens = 5\n") && !on.contains(KEY),
            "{on}"
        );
        assert!(without_list("skills = 3").is_err() && without_list("= ").is_err());
    }
}
