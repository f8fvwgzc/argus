//! What an agent changes: a new file, a whole one, a part of one, another name, or none any more.

use super::disk::No;
use super::paths::{is_same_text, may_change, may_make, path, shown};
use super::repository::{above, Kind};
use super::text::{count, lines_of, number, stays_hidden, Known, Seen, MARK, MAX_READ};
use super::tools::Args;
use super::{Hands, Mask};
use crate::commit::holds_key;
use std::sync::PoisonError;

/// Bytes of a file that is written.
const MAX_WRITTEN: usize = 1 << 20;
/// Lines that are told where a text is.
const PLACES: usize = 10;
/// Lines of a text that is looked for once more without its blanks.
const COMPARED: usize = 100;

const TOO_LARGE: &str = "The file would be larger than 1 MB, and such a file is not written here.";
const HIDDEN: &str = "a value that is not shown would be seen then";

/// Where the line breaks of a text are plain ones, and where each line begins in both forms.
struct Flat {
    text: String,
    starts: Vec<usize>,
    /// The same in the text as it is on the disk.
    real: Vec<usize>,
}

impl Flat {
    fn of(seen: &Seen) -> Flat {
        let mut flat = Flat {
            text: String::with_capacity(seen.shown.len()),
            starts: Vec::new(),
            real: Vec::new(),
        };
        let mut at = 0;
        let mut lines = seen.shown.split('\n').zip(seen.text.split('\n')).peekable();
        while let Some((shown, is)) = lines.next() {
            flat.starts.push(flat.text.len());
            flat.real.push(at);
            at += is.len() + 1;
            if lines.peek().is_some() {
                flat.text.push_str(shown.strip_suffix('\r').unwrap_or(shown));
                flat.text.push('\n');
            } else {
                flat.text.push_str(shown);
            }
        }
        flat
    }

    /// The line, from 0, in which the byte `at` is.
    fn line(&self, at: usize) -> usize {
        self.starts.partition_point(|start| *start <= at) - 1
    }

    /// Where the byte `at` is on the disk, when its line is shown as it is.
    fn on_disk(&self, at: usize) -> usize {
        let line = self.line(at);
        self.real[line] + at - self.starts[line]
    }
}

/// `4, 9 and 20`, and how many there are more.
fn places(lines: &[usize]) -> String {
    let named: Vec<String> = lines.iter().take(PLACES).map(|line| number(line + 1)).collect();
    let more = lines.len().saturating_sub(PLACES);
    match (&named[..], more) {
        ([one], 0) => format!("line {one}"),
        ([first @ .., last], 0) => format!("lines {} and {last}", first.join(", ")),
        (named, more) => format!("lines {} and {} more", named.join(", "), number(more)),
    }
}

/// By how much the lines behind a change have other numbers now: who has read them need not read
/// them again for that.
fn moved(old: &str, new: &str) -> String {
    let breaks = |text: &str| text.matches('\n').count();
    match (breaks(old), breaks(new)) {
        (old, new) if old == new => String::new(),
        (old, new) if old < new => format!(", and the lines below moved by +{}", number(new - old)),
        (old, new) => format!(", and the lines below moved by -{}", number(old - new)),
    }
}

/// Why `old` is not in the text, in words that lead to the right one.
fn not_there(flat: &str, old: &str, name: &str) -> String {
    let wanted: Vec<&str> = old.trim_matches('\n').split('\n').map(str::trim).collect();
    let is_numbered = |line: &&str| {
        let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
        digits.len() < line.len() && (digits.is_empty() || digits.starts_with(['\t', ' ', ':']))
    };
    if wanted.iter().all(is_numbered) {
        return format!("`old` is not in {name}. Leave out the numbers of the lines that read_file puts before them.");
    }
    let lines: Vec<&str> = flat.split('\n').map(str::trim).collect();
    let some = &wanted[..wanted.len().min(COMPARED)];
    if let Some(at) = lines.windows(some.len()).position(|here| here == some) {
        return format!(
            "`old` is not in {name} exactly like that, but from line {} on only the blanks are other ones. Copy the \
             text from there with its blanks.",
            number(at + 1)
        );
    }
    let first = wanted.iter().find(|line| !line.is_empty());
    let first = first.and_then(|first| lines.iter().position(|line| line == first));
    match first.filter(|_| wanted.len() > 1) {
        Some(at) => format!(
            "`old` is not in {name}. Its first line is there, on line {}, but what follows is another text. Read the \
             file from there again.",
            number(at + 1)
        ),
        None => format!("`old` is not in {name}. Read the file again and copy the text exactly."),
    }
}

impl Hands {
    /// `path` is written now: what the turn did and what the agent knows of the file. Its
    /// `known` text is `None` when it does not know all of it.
    fn changed(&self, path: &str, bytes: usize, is_new: bool, known: Option<Known>) {
        let mut turn = self.turn();
        turn.changes += 1;
        turn.bytes += bytes as u64;
        turn.touched.insert(path.to_string());
        if is_new {
            turn.made.insert(path.to_string());
        }
        match known {
            Some(known) => _ = turn.known.insert(path.to_string(), known),
            None => _ = turn.known.remove(path),
        }
    }

    /// The path for a file that is not there yet, as it will be written.
    fn new_path(&self, given: &str) -> Result<String, String> {
        let mut path = path(given)?;
        if path.is_empty() {
            return Err("Give the path of a file, for example src/app.ts.".into());
        }
        may_make(&path)?;
        let tracked = self.or_failed(self.tracked())?;
        // Where git has a link or another repository, nothing is made below it, also when it is
        // not on the disk.
        for one in std::iter::once(path.as_str()).chain(above(&path)) {
            match tracked.files.get(one) {
                Some(Kind::Link) => return Err(self.why_not(No::Link, one)),
                Some(Kind::Repository) => return Err(self.why_not(No::Repository, one)),
                _ => {}
            }
        }
        // `src` and `Src` are one folder on this Mac and two in git and on other computers.
        let known = above(&path).find_map(|folder| {
            let written = self.written(&tracked, folder);
            let written = written.filter(|written| self.is_folder(&tracked, written))?;
            Some((folder.to_string(), written))
        });
        if let Some((folder, written)) = known {
            if !is_same_text(&folder, &written) && !self.is_folder(&tracked, &folder) {
                return Err(format!(
                    "The folder {} is written {} here. Use that name.",
                    shown(&folder),
                    shown(&written)
                ));
            }
            if !self.is_folder(&tracked, &folder) {
                path.replace_range(..folder.len(), &written);
            }
        }
        // Git on a Mac does not see that a file has other capitals now, so nobody would get it.
        if let Some(written) = self.written(&tracked, &path).filter(|written| *written != path) {
            if !is_same_text(&written, &path) {
                return Err(format!(
                    "{} and {} are the same file on many computers. Use the first or another name.",
                    shown(&written),
                    shown(&path)
                ));
            }
            path = written;
        }
        let name = shown(&path);
        self.root.is_free(&path).map_err(|no| match no {
            No::Taken => format!(
                "There is a file {name} already that git does not track and that you did not make, so it is not \
                 shown. Use another name."
            ),
            no => self.why_not(no, &path),
        })?;
        let ignored = self.or_failed(self.ignored(&[&path]))?;
        if !ignored.is_empty() {
            return Err(format!(
                "Git ignores {name}, so it would never get to the others. Use another name or folder."
            ));
        }
        Ok(path)
    }

    /// Whether the file is one that git tracks or this turn made, and is on the disk.
    fn is_here(&self, path: &str) -> bool {
        self.root.file(path).is_ok()
    }

    pub(super) fn write_file(&self, args: &Args, mask: Mask) -> Result<String, String> {
        let text = args.must("text")?;
        if text.len() > MAX_WRITTEN {
            return Err(TOO_LARGE.into());
        }
        if text.contains('\0') {
            return Err("`text` has a NUL sign in it. Only text files are written here.".into());
        }
        let given = args.must("path")?;
        let _one_at_a_time = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let found = self.find(given).ok().filter(|path| self.is_here(path));
        let Some(path) = found else {
            let path = self.new_path(given)?;
            let is_new = !self.or_failed(self.tracked())?.files.contains_key(&path);
            let write = self.root.write(&path, text.as_bytes(), None);
            write.map_err(|no| self.why_not(no, &path))?;
            self.changed(&path, text.len(), is_new, Some(Known::whole(text)));
            return Ok(format!(
                "Made {} with {}.",
                shown(&path),
                count(lines_of(text).len(), "line")
            ));
        };
        may_change(&path)?;
        let name = shown(&path);
        let seen = self.see(&path, mask)?;
        self.may_replace(&seen)?;
        // The agent is not told of these two, so it cannot have meant to change them.
        let mut text = text.replace("\r\n", "\n");
        let breaks = seen.text.matches('\n').count();
        if breaks > 0 && breaks == seen.text.matches("\r\n").count() {
            text = text.replace('\n', "\r\n");
        }
        if seen.text.starts_with(MARK) && !text.starts_with(MARK) {
            text.insert(0, MARK);
        }
        if text == seen.text {
            return Ok(format!("{name} has this text already. Nothing is changed."));
        }
        if text.len() > MAX_WRITTEN {
            return Err(TOO_LARGE.into());
        }
        let write = self.root.write(&path, text.as_bytes(), Some(seen.mode));
        write.map_err(|no| self.why_not(no, &path))?;
        self.changed(&path, text.len(), false, Some(Known::whole(&text)));
        Ok(format!(
            "Replaced {name}. It has {} now.",
            count(lines_of(&text).len(), "line")
        ))
    }

    /// An error unless the agent knows all that it is about to throw away.
    fn may_replace(&self, seen: &Seen) -> Result<(), String> {
        let name = shown(&seen.path);
        if !seen.is_text {
            return Err(format!("{name} is not UTF-8, so it cannot be changed here."));
        }
        let turn = self.turn();
        let known = turn.known.get(&seen.path);
        if known.is_some_and(|known| known.whole && known.id == seen.id()) {
            return Ok(());
        }
        if seen.hides() {
            return Err(format!(
                "Some values in {name} are not shown, and they would be lost. Change it with edit_file."
            ));
        }
        Err(match known {
            None => format!(
                "There is a file {name} already. Read it to its end with read_file first, or change a part of it with \
                 edit_file."
            ),
            Some(known) if known.id != seen.id() => {
                format!("{name} has changed since you read it. Read it again first, or use edit_file.")
            }
            Some(known) => {
                let from = known.missing(lines_of(&seen.shown).len()).unwrap_or(1);
                format!(
                    "You have not read all of {name}: go on with read_file and `from` {from} first, or use edit_file."
                )
            }
        })
    }

    pub(super) fn edit_file(&self, args: &Args, mask: Mask) -> Result<String, String> {
        let plain = |text: &str| text.replace("\r\n", "\n");
        let (old, new) = (plain(args.must("old")?), plain(args.must("new")?));
        let all = args.flag("all")?;
        if old.is_empty() {
            return Err("`old` is empty. Give the text to replace. For a new file use write_file.".into());
        }
        if old == new {
            return Err("`old` and `new` are the same, so there is nothing to change.".into());
        }
        if new.contains('\0') {
            return Err("`new` has a NUL sign in it. Only text files are written here.".into());
        }
        let _one_at_a_time = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.find(args.must("path")?)?;
        may_change(&path)?;
        let name = shown(&path);
        let seen = self.see(&path, mask)?;
        if !seen.is_text {
            return Err(format!("{name} is not UTF-8, so it cannot be changed here."));
        }
        let Some(hidden) = seen.hidden() else {
            return Err(format!(
                "Some values in {name} are not shown, and it cannot be changed here."
            ));
        };

        let flat = Flat::of(&seen);
        let found: Vec<usize> = flat.text.match_indices(&old).map(|(at, _)| at).collect();
        let Some(first) = found.first().copied() else {
            return Err(not_there(&flat.text, &old, &name));
        };
        // `aa` is in `aaa` twice.
        let step = old.chars().next().map_or(1, char::len_utf8);
        let second = flat.text[first + step..].find(&old).map(|at| at + first + step);
        let lines: Vec<usize> = match &found[..] {
            [first] => [Some(*first), second]
                .into_iter()
                .flatten()
                .map(|at| flat.line(at))
                .collect(),
            found => found.iter().map(|at| flat.line(*at)).collect(),
        };
        if !all && lines.len() > 1 {
            return Err(format!(
                "`old` is in {name} {} times, on {}. Give more of the text around it, or set `all` to change every \
                 place.",
                number(lines.len()),
                places(&lines)
            ));
        }
        let mut text = String::with_capacity(seen.text.len());
        let mut from = 0;
        let windows = seen.text.split_once('\n').is_some_and(|(line, _)| line.ends_with('\r'));
        for at in &found {
            let end = at + old.len();
            let (top, last) = (flat.line(*at), flat.line(end - 1));
            if let Some(line) = (top..=last).find(|line| hidden[*line]) {
                return Err(format!(
                    "Line {} of {name} has a value that is not shown, so this line cannot be changed here. Leave it out \
                     of `old`.",
                    number(line + 1)
                ));
            }
            let (start, end) = (flat.on_disk(*at), flat.on_disk(end - 1) + 1);
            // A Windows line break has a second sign, before the one that was found.
            let end = match old.ends_with('\n') {
                true => flat.real[last + 1],
                false => end,
            };
            let was = &seen.text[start..end];
            let windows = was.contains("\r\n") || windows && !was.contains('\n');
            text.push_str(&seen.text[from..start]);
            match windows {
                true => text.push_str(&new.replace('\n', "\r\n")),
                false => text.push_str(&new),
            }
            from = end;
            if text.len() > MAX_WRITTEN {
                return Err(TOO_LARGE.into());
            }
        }
        text.push_str(&seen.text[from..]);
        if text.len() > MAX_WRITTEN {
            return Err(TOO_LARGE.into());
        }
        if seen.hides() && !stays_hidden((&seen.text, &seen.shown), (&text, &mask(&path, &text))) {
            return Err(format!(
                "This change cannot be made in {name}: {HIDDEN}. Leave the lines around it as they are."
            ));
        }
        let write = self.root.write(&path, text.as_bytes(), Some(seen.mode));
        write.map_err(|no| self.why_not(no, &path))?;
        let knew = self.turn().known.get(&path).cloned();
        let knew = knew.filter(|known| known.whole && known.id == seen.id());
        self.changed(&path, text.len(), false, knew.map(|_| Known::whole(&text)));
        let now = count(lines_of(&text).len(), "line");
        Ok(match found.len() {
            1 => format!(
                "Changed {name} from line {} on. It has {now} now{}.",
                number(lines[0] + 1),
                moved(&old, &new)
            ),
            n => format!(
                "Changed {name} in {} places, on {}. It has {now} now.",
                number(n),
                places(&lines)
            ),
        })
    }

    pub(super) fn delete_file(&self, args: &Args) -> Result<String, String> {
        let _one_at_a_time = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.find(args.must("path")?)?;
        may_change(&path)?;
        self.root.remove(&path).map_err(|no| self.why_not(no, &path))?;
        self.changed(&path, 0, false, None);
        self.turn().made.remove(&path);
        Ok(format!("Deleted {}.", shown(&path)))
    }

    pub(super) fn move_file(&self, args: &Args, mask: Mask) -> Result<String, String> {
        let _one_at_a_time = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let from = self.find(args.must("from")?)?;
        may_change(&from)?;
        let (raw, _) = self.root.read(&from, MAX_READ).map_err(|no| self.why_not(no, &from))?;
        let given = args.must("to")?;
        if path(given).is_ok_and(|to| is_same_text(&to, &from)) {
            return Err("`from` and `to` are the same.".into());
        }
        let to = match path(given).and_then(|to| self.find(&to)) {
            Ok(to) if self.is_here(&to) => {
                return Err(format!(
                    "There is a file {} already. Use another name, or delete it first.",
                    shown(&to)
                ))
            }
            _ => self.new_path(given)?,
        };
        // What is hidden in a file depends on its name too.
        if let Some(raw) = raw.filter(|raw| !raw.contains(&0)) {
            let text = String::from_utf8_lossy(&raw);
            let shows = (&*text, &*mask(&from, &text));
            if holds_key(&from, &raw) || !stays_hidden(shows, (&text, &mask(&to, &text))) {
                return Err(format!(
                    "{} cannot get this name: {HIDDEN}. Leave it where it is, or ask a person who has the repository.",
                    shown(&from)
                ));
            }
        }
        let is_new = !self.or_failed(self.tracked())?.files.contains_key(&to);
        self.root.rename(&from, &to).map_err(|no| self.why_not(no, &from))?;
        let known = {
            let mut turn = self.turn();
            turn.made.remove(&from);
            turn.touched.remove(&from);
            turn.known.remove(&from)
        };
        self.changed(&to, 0, is_new, known);
        Ok(format!("Moved {} to {}.", shown(&from), shown(&to)))
    }
}

impl Known {
    /// Of a text that the agent wrote itself.
    fn whole(text: &str) -> Known {
        Known {
            id: argus_core::stable_id(&[text]),
            whole: true,
            read: Vec::new(),
        }
    }
}
