//! What is changed: by the whole branch, or by this turn.

use super::paths::{path, shown};
use super::repository::Compared;
use super::text::{count, number, room};
use super::tools::Args;
use super::{Hands, Mask};
use crate::commit::looks_secret;
use crate::live::{lines, FileDiff};
use crate::review::FileRow;

/// Files that are named in one answer.
const NAMED: usize = 500;

fn title(row: &FileRow) -> String {
    let what = match row.status.as_str() {
        "A" => "new",
        "D" => "deleted",
        "R" => "moved",
        _ => "changed",
    };
    let from = row.old_path.as_deref().filter(|_| row.status == "R");
    let from = from.map(|from| format!(" from {}", shown(from))).unwrap_or_default();
    format!("{} ({what}{from})", shown(&row.path))
}

/// The lines as a diff has them. False when there is more than has [`room`] in `most`.
fn write(diff: &FileDiff, most: usize, out: &mut String) -> bool {
    if let Some(why) = &diff.not_shown {
        *out += &format!("Its lines are not shown: {why}.\n");
        return true;
    }
    let mut used = 0;
    for hunk in &diff.hunks {
        // Behind the numbers git writes a line from before, without a look at what is in it.
        let numbers = hunk.header.split("@@").nth(1).unwrap_or_default().trim();
        used += room(numbers) + 8;
        if used > most {
            return false;
        }
        *out += &format!("@@ {numbers} @@\n");
        for line in &hunk.lines {
            let sign = match line.kind.as_str() {
                "add" => '+',
                "del" => '-',
                _ => ' ',
            };
            let text = line.text.trim_end_matches('\r');
            used += room(text) + 3;
            if used > most {
                return false;
            }
            out.push(sign);
            *out += text;
            out.push('\n');
        }
    }
    !diff.truncated
}

impl Hands {
    pub(super) fn show_changes(&self, args: &Args, mask: Mask) -> Result<String, String> {
        // A turn that only reads has no changes of its own.
        let is_mine = self.start.is_none() && self.write;
        let usual = if is_mine { "mine" } else { "branch" };
        let of = args.text("of")?.unwrap_or(usual);
        let base = match (of, &self.start) {
            ("branch", Some(start)) => self.or_failed(self.base_of(start))?,
            ("branch", None) if self.own => self.began.clone(),
            ("branch", None) => {
                return Err("There is no branch here: you see the files as the default branch has them.".into())
            }
            ("mine", _) => self.began.clone(),
            _ => return Err("`of` must be branch or mine.".into()),
        };
        let wanted = args
            .text("path")?
            .map(path)
            .transpose()?
            .filter(|path| !path.is_empty());
        let made = self.turn().made.clone();
        let compared = self.or_failed(self.compared(&base, &made))?;
        let whose = match of {
            "branch" if self.own && self.start.is_none() => "What is not committed",
            "branch" => "The branch",
            _ if self.own => "What is not committed",
            _ => "This turn",
        };
        if let Some(wanted) = wanted {
            let is_one = |row: &&FileRow| row.path == wanted || row.old_path.as_ref() == Some(&wanted);
            let Some(row) = compared.rows.iter().find(is_one) else {
                return Err(format!(
                    "{whose} has not changed {}. Without `path` you get the list of the changed files.",
                    shown(&wanted)
                ));
            };
            let mut out = format!("{}\n", title(row));
            if !self.lines(&compared, row, self.answer(), mask, &mut out)? {
                out += "There is more, which has no room here. Read the file with read_file.\n";
            }
            return Ok(out);
        }
        let rows = &compared.rows;
        if rows.is_empty() {
            return Ok(format!("{whose} has changed nothing."));
        }
        let mut out = format!("{whose} has changed {}:\n", count(rows.len(), "file"));
        let mut named = 0;
        for row in rows.iter().take(NAMED) {
            let lines = match row.binary || looks_secret(&row.path) {
                true => String::new(),
                false => format!(
                    " +{} -{}",
                    number(row.additions as usize),
                    number(row.deletions as usize)
                ),
            };
            let row = format!("{}{lines}\n", title(row));
            if room(&out) + room(&row) > self.answer() {
                break;
            }
            named += 1;
            out += &row;
        }
        if rows.len() > named {
            out += &format!("The list is cut: {} more are not in it.\n", number(rows.len() - named));
        }
        // The lines of those that have room, as the next question is for them.
        let mut left = self.answer().saturating_sub(room(&out));
        for (at, row) in rows.iter().enumerate() {
            let mut one = format!("\n{}\n", title(row));
            if !self.lines(&compared, row, left, mask, &mut one)? || room(&one) > left {
                out += &format!(
                    "\nThe lines of {} have no room here. Call show_changes with `path` for each of them.\n",
                    match rows.len() - at {
                        1 => "the last file".to_string(),
                        more => format!("the last {} files", number(more)),
                    }
                );
                break;
            }
            left -= room(&one);
            out += &one;
        }
        Ok(out)
    }

    /// The changed lines of one file. False when there are more than have room.
    fn lines(
        &self,
        compared: &Compared,
        row: &FileRow,
        most: usize,
        mask: Mask,
        out: &mut String,
    ) -> Result<bool, String> {
        // What is hidden can depend on the name, and the text from before had the other one.
        let mask = |text: &str| {
            let now = mask(&row.path, text);
            match &row.old_path {
                Some(old) => mask(old, &now),
                None => now,
            }
        };
        let Compared { git, base, tree, .. } = compared;
        let diff = self.or_failed(lines(git, base, tree, &row.path, &mask))?;
        if diff.hunks.is_empty() && diff.not_shown.is_none() {
            *out += match (row.binary, diff.truncated) {
                (true, _) => "It is not a text file.\n",
                (_, true) => "It is too large to be compared here.\n",
                _ if row.status == "R" => "Its text is the same.\n",
                _ => "No line that can be shown has changed.\n",
            };
            return Ok(true);
        }
        Ok(write(&diff, most, out))
    }
}
