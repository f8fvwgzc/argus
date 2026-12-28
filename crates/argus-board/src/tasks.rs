//! The tasks of a plan. A plan ends with a section `## Tasks`: per task a line
//! `N. <title>`, where it changes files a next line `Files: a/b.rs, c/d.rs`, and then a
//! few lines that say what to do and how to check it (the PLAN instructions in `prompt`
//! ask for this form). They are read from there when a plan run is saved, and written
//! for the model that works on them.

use crate::model::{detail_of, one_line, PlanTask, FILES_MAX, TASKS_MAX, TITLE_MAX};

/// The tasks in the last `Tasks` section of `plan`; none without the section.
///
/// Under a task, a line of files is its files and every other line is its detail, until
/// the next task or the next heading. A line that is not set in and stands behind an empty
/// line is not: there the words to the developer begin that some models add, and nothing
/// behind them is detail either.
///
/// A line that is set in deeper than the line of its task, by two spaces or more or by a
/// tab, is never a task and never a heading, whatever it begins with: the lines under a
/// task may be a numbered list, or a command with a `#` line above it. One space more is
/// no such line: a list whose numbers drift by a space is still a list of tasks.
pub(crate) fn parse(plan: &str) -> Vec<PlanTask> {
    let lines: Vec<&str> = plan.lines().collect();
    let Some(head) = lines.iter().rposition(|line| heading(line).is_some_and(is_tasks)) else {
        return Vec::new();
    };
    let mut tasks: Vec<PlanTask> = Vec::new();
    // The detail of the last task, whether it still takes lines, and whether an empty
    // line was the last one read.
    let mut detail: Vec<&str> = Vec::new();
    let (mut open, mut gap) = (false, false);
    // How far the line of the last task is set in.
    let mut depth = 0;
    for line in &lines[head + 1..] {
        let under = !tasks.is_empty() && is_under(line, depth);
        if !under && heading(line).is_some() {
            break;
        }
        if let Some(title) = numbered(line).filter(|_| !under) {
            if tasks.len() == TASKS_MAX {
                break;
            }
            keep_detail(&mut tasks, &mut detail);
            tasks.push(PlanTask {
                title,
                ..PlanTask::default()
            });
            (open, gap) = (true, false);
            depth = set_in(line);
            continue;
        }
        let Some(task) = tasks.last_mut() else {
            continue;
        };
        if line.trim().is_empty() {
            gap = true;
        } else if let Some(files) = files(line) {
            for file in files {
                if task.files.len() < FILES_MAX && !task.files.contains(&file) {
                    task.files.push(file);
                }
            }
        } else if open {
            if gap && !line.starts_with([' ', '\t']) {
                open = false;
                continue;
            }
            if gap && !detail.is_empty() {
                detail.push("");
            }
            gap = false;
            detail.push(line.trim());
        }
    }
    keep_detail(&mut tasks, &mut detail);
    tasks
}

/// Whether a line stands under a task whose line is set in by `depth`: it is set in by
/// two more spaces at least, or deeper with a tab.
fn is_under(line: &str, depth: usize) -> bool {
    let by = set_in(line);
    by >= depth + 2 || (by > depth && line[..by].contains('\t'))
}

/// How far a line is set in: the spaces and tabs before its first word.
fn set_in(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Give the lines in `detail` to the last task, and empty it.
fn keep_detail(tasks: &mut [PlanTask], detail: &mut Vec<&str>) {
    if let Some(task) = tasks.last_mut() {
        task.detail = detail_of(&detail.join("\n"));
    }
    detail.clear();
}

/// The tasks of a plan that was changed by hand, where it said `was` before and the
/// issue had the tasks `before`.
///
/// The list is the developer's as much as the plan's: titles, files and details are
/// changed in the list alone (by hand, or by a proposal that was accepted), and the text
/// of the plan keeps its old wording then. So the text decides only where it was changed:
///
/// - The section of tasks reads as it did (another part of the plan was changed): the
///   list stays as it is, whole. An issue without a list gets the one of the plan: an
///   older engine drops the tasks of an issue it writes.
/// - A task whose title stands keeps its mark and stays left out when it was; each task
///   of `before` gives that once, in the order of the list. Its files and its detail are
///   the ones the list has, each unless the plan says another thing of it than it did:
///   the newer of the two hands wins.
/// - A task that the plan words as before, at whose place the list has a task under a
///   title the plan never had, was given that title in the list: it stays whole. This
///   needs a list as long as the one the plan named, or places say nothing.
/// - Every other task is new, as the plan words it.
pub(crate) fn read_again(plan: &str, was: &str, before: &[PlanTask]) -> Vec<PlanTask> {
    let (mut tasks, said) = (parse(plan), parse(was));
    if !tasks.is_empty() && !before.is_empty() && tasks == said {
        return before.to_vec();
    }
    let mut left: Vec<Option<&PlanTask>> = before.iter().map(Some).collect();
    let mut unsaid: Vec<Option<&PlanTask>> = said.iter().map(Some).collect();
    // Tasks of the plan without a task of their title in the list, which the plan words
    // as before: their place in `tasks` and in `said`.
    let mut as_before: Vec<(usize, usize)> = Vec::new();
    for (n, task) in tasks.iter_mut().enumerate() {
        let said = take(&mut unsaid, &task.title);
        let Some((_, kept)) = take(&mut left, &task.title) else {
            as_before.extend(said.filter(|(_, said)| **said == *task).map(|(at, _)| (n, at)));
            continue;
        };
        (task.done, task.skip) = (kept.done, kept.skip);
        // A task the plan did not name before has what the plan gives it now, if anything.
        let (other_files, other_lines) = match said {
            Some((_, said)) => (said.files != task.files, said.detail != task.detail),
            None => (!task.files.is_empty(), !task.detail.is_empty()),
        };
        if !other_files {
            task.files.clone_from(&kept.files);
        }
        if !other_lines {
            task.detail.clone_from(&kept.detail);
        }
    }
    if said.len() == before.len() {
        for (n, at) in as_before {
            let never_said = |kept: &&PlanTask| !said.iter().any(|said| said.title == kept.title);
            if let Some(kept) = left[at].filter(never_said) {
                left[at] = None;
                tasks[n] = kept.clone();
            }
        }
    }
    tasks
}

/// Take the first task with `title` that is still in `from`: its place, and the task.
fn take<'a>(from: &mut [Option<&'a PlanTask>], title: &str) -> Option<(usize, &'a PlanTask)> {
    let at = from
        .iter()
        .position(|task| task.is_some_and(|task| task.title == title))?;
    Some((at, from[at].take()?))
}

/// The place of the first task that is chosen for the work and not done.
pub(crate) fn next(tasks: &[PlanTask]) -> Option<usize> {
    tasks.iter().position(PlanTask::waits)
}

/// The words of a Markdown heading.
fn heading(line: &str) -> Option<&str> {
    let line = line.trim();
    let words = line.trim_start_matches('#');
    let marks = line.len() - words.len();
    ((1..=6).contains(&marks) && words.starts_with(' ')).then(|| words.trim())
}

fn is_tasks(words: &str) -> bool {
    let words = words.trim_matches(|c| matches!(c, '*' | '_' | ':' | ' '));
    words.eq_ignore_ascii_case("tasks")
}

/// The title in `3. <title>`. A line set in by more than three spaces is none; whether a
/// line that is set in less belongs to the task above it is for [`parse`] to say, which
/// knows how far that task is set in.
fn numbered(line: &str) -> Option<String> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = line.trim();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if indent > 3 || !(1..=3).contains(&digits) {
        return None;
    }
    let rest = rest[digits..].strip_prefix(['.', ')'])?;
    if !rest.starts_with(' ') {
        return None;
    }
    let mut title = rest.trim();
    // A box to tick, as some models write a list of things to do.
    for mark in ["[ ]", "[x]", "[X]"] {
        title = title.strip_prefix(mark).map_or(title, str::trim_start);
    }
    Some(plain_title(title)).filter(|title| !title.is_empty())
}

/// What stands behind `label:` on a line. The line may be an item of a list, and its
/// label may be set in bold.
fn labelled<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let line = line.trim();
    let line = ["- ", "* "]
        .iter()
        .find_map(|item| line.strip_prefix(item))
        .unwrap_or(line);
    let line = line.trim_start();
    let bold = ["**", "__"]
        .into_iter()
        .find(|mark| line.starts_with(mark))
        .unwrap_or("");
    let line = &line[bold.len()..];
    let found = line
        .get(..label.len())
        .filter(|found| found.eq_ignore_ascii_case(label))?;
    // `**Files**: a` and `**Files:** a`.
    let rest = &line[found.len()..];
    let rest = rest.strip_prefix(bold).unwrap_or(rest).strip_prefix(':')?;
    Some(rest.strip_prefix(bold).unwrap_or(rest).trim())
}

/// The paths in `Files: a/b.rs, c/d.rs`; none in `Files: none`.
fn files(line: &str) -> Option<Vec<String>> {
    let rest = labelled(line, "files")?;
    if rest.eq_ignore_ascii_case("none") || rest == "-" {
        return Some(Vec::new());
    }
    let path = |part: &str| part.trim().trim_matches('`').trim().to_string();
    Some(rest.split(',').map(path).filter(|path| !path.is_empty()).collect())
}

/// The tasks as a model is given them to work on: their number, title and files, which
/// of them are done, and which the developer left out. `whole`: with their details, for
/// a run that does all of them; a run that is given one task at a time gets the detail
/// with the task. A list without details and without a task left out is the one 0.6.0
/// wrote.
pub(crate) fn written(tasks: &[PlanTask], whole: bool) -> String {
    let mut lines = vec!["<tasks>".to_string()];
    for (n, task) in tasks.iter().enumerate() {
        lines.extend(lines_of(n, task, whole));
    }
    lines.push("</tasks>".to_string());
    lines.join("\n")
}

/// The task at the place `n` alone, as a run is given it that does only this one.
pub(crate) fn one(n: usize, task: &PlanTask) -> String {
    let mut lines = vec!["<task>".to_string()];
    lines.extend(lines_of(n, task, true));
    lines.push("</task>".to_string());
    lines.join("\n")
}

fn lines_of(n: usize, task: &PlanTask, with_detail: bool) -> Vec<String> {
    let mark = match (task.done, task.skip) {
        (true, _) => " (done)",
        (false, true) => " (left out)",
        (false, false) => "",
    };
    let mut lines = vec![format!("{}. {}{mark}", n + 1, task.title)];
    if !task.files.is_empty() {
        lines.push(format!("   Files: {}", task.files.join(", ")));
    }
    if with_detail {
        let set_in = |line: &str| format!("   {line}").trim_end().to_string();
        lines.extend(task.detail.lines().map(set_in));
    }
    lines
}

/// The task a model wrote in place of `was`, from its answer in the form the refine
/// prompt asks for: a line `Title: …`, a line `Files: a, b` or `Files: none`, then the
/// lines of the detail. What stands before the title is passed over, and so are the
/// marks of a code block around it. Without a line of files the task keeps its files.
/// `None` when the answer has no title: then it is in no form that can be used.
pub(crate) fn rewritten(answer: &str, was: &PlanTask) -> Option<PlanTask> {
    let mut title: Option<String> = None;
    let mut named: Option<Vec<String>> = None;
    let mut detail: Vec<&str> = Vec::new();
    for line in answer.lines() {
        let text = line.trim();
        if text.starts_with("```") {
            continue;
        }
        if title.is_none() {
            title = labelled(line, "title")
                .map(plain_title)
                .filter(|title| !title.is_empty());
        } else if let (None, Some(found)) = (&named, files(line)) {
            named = Some(found);
        } else {
            detail.push(labelled(line, "detail").unwrap_or(text));
        }
    }
    let mut files: Vec<String> = Vec::new();
    for file in named.unwrap_or_else(|| was.files.clone()) {
        if files.len() < FILES_MAX && !files.contains(&file) {
            files.push(file);
        }
    }
    Some(PlanTask {
        title: title?,
        files,
        detail: detail_of(&detail.join("\n")),
        ..was.clone()
    })
}

/// A title on one line, without the marks a model sets around it.
fn plain_title(text: &str) -> String {
    let mut title = text.trim();
    for mark in ["**", "__", "`"] {
        let inner = title.strip_prefix(mark).and_then(|t| t.strip_suffix(mark));
        title = inner.filter(|inner| !inner.contains(mark)).unwrap_or(title);
    }
    let title: String = one_line(title).chars().take(TITLE_MAX).collect();
    title.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DETAIL_MAX;

    fn task(title: &str, files: &[&str]) -> PlanTask {
        PlanTask {
            title: title.into(),
            files: files.iter().map(|f| f.to_string()).collect(),
            ..PlanTask::default()
        }
    }

    fn with_detail(title: &str, files: &[&str], detail: &str) -> PlanTask {
        PlanTask {
            detail: detail.into(),
            ..task(title, files)
        }
    }

    #[test]
    fn a_plan_without_the_section_has_no_tasks() {
        assert_eq!(parse(""), []);
        assert_eq!(parse("# Goal\n\n## Steps\n1. Read the cache\n2. Fix it\n"), []);
        // The word alone is no heading, and a heading with more words is another one.
        assert_eq!(parse("Tasks\n1. Read the cache\n"), []);
        assert_eq!(parse("## Tasks of the team\n1. Read the cache\n"), []);
        assert_eq!(parse("## Tasks\n\nNone are needed.\n"), []);
    }

    #[test]
    fn tasks_are_read_with_and_without_their_files() {
        let plan = "# Goal\nKeep entries.\n\n## Steps\n1. Not a task\n\n## Tasks\n\
                    1. Keep the entry in `Cache::put`\n   Files: src/cache.rs, src/lib.rs\n\
                    2. Say so in the guide\n\
                    3. Test it\n   Files: tests/cache.rs\n";
        assert_eq!(
            parse(plan),
            [
                task("Keep the entry in `Cache::put`", &["src/cache.rs", "src/lib.rs"]),
                task("Say so in the guide", &[]),
                task("Test it", &["tests/cache.rs"]),
            ]
        );
    }

    #[test]
    fn the_form_is_read_as_models_write_it() {
        let plan = "### tasks:\n\n\
                    1) **Keep the entry**\n\n   - **Files:** `src/cache.rs`, src/cache.rs,`src/lib.rs`\n   It is lost today.\n\
                    2. [ ] Test   it\n   files: none\n     7. A step inside the second task\n\
                    3.No space, no task\n\
                    12. `cargo test`\n   Files: a.rs\n   **Files**: __init__.py\n\
                    # Risks\n4. Not a task\n   Files: c.rs\n";
        // What stands under a task beside its files is its detail, also a list inside it
        // and a line that only looks like a task.
        assert_eq!(
            parse(plan),
            [
                with_detail("Keep the entry", &["src/cache.rs", "src/lib.rs"], "It is lost today."),
                with_detail("Test it", &[], "7. A step inside the second task\n3.No space, no task"),
                task("cargo test", &["a.rs", "__init__.py"]),
            ]
        );
        // The last section counts: a plan may quote the form before it.
        let twice = "## Tasks\n1. Old\n\n## Notes\nx\n\n## Tasks\n1. New\n";
        assert_eq!(parse(twice), [task("New", &[])]);
        // A line of files without a task above it belongs to nothing.
        assert_eq!(parse("## Tasks\nFiles: a.rs\n1. One\n"), [task("One", &[])]);
    }

    #[test]
    fn the_lines_under_a_task_are_its_detail() {
        // The form the plan is asked for: the files, then what to do and how to check it.
        let plan = "## Tasks\n\
                    1. Keep the entry in `Cache::put`\n   Files: src/cache.rs\n   \
                    Change `put` so that it keeps what it is given.\n   Check: `cargo test cache`.\n\
                    2. Say so in the guide\n   Add a line to docs/guide.md.\n   Files: docs/guide.md\n   Read it once.\n\
                    3. Test it\n";
        assert_eq!(
            parse(plan),
            [
                with_detail(
                    "Keep the entry in `Cache::put`",
                    &["src/cache.rs"],
                    "Change `put` so that it keeps what it is given.\nCheck: `cargo test cache`."
                ),
                // The line of files may stand between the lines of detail.
                with_detail(
                    "Say so in the guide",
                    &["docs/guide.md"],
                    "Add a line to docs/guide.md.\nRead it once."
                ),
                task("Test it", &[]),
            ]
        );
        // An empty line inside a detail that goes on set in stays one empty line; a line
        // that is not set in behind an empty line ends the detail, and so does all after it.
        let plan = "## Tasks\n1. One\n\n   - First.\n\n\n   - Second.\nStill the second.\n\n\
                    Tell me when to start.\n   Not a detail either.\n   Files: a.rs\n\
                    2. Two\nDirectly under it.\n\n## Notes\n   Not of a task.\n";
        assert_eq!(
            parse(plan),
            [
                with_detail("One", &["a.rs"], "- First.\n\n- Second.\nStill the second."),
                with_detail("Two", &[], "Directly under it."),
            ]
        );
        // A detail has only so many characters, cut between two of them.
        let long = format!("## Tasks\n1. One\n   {}\n", "ü".repeat(DETAIL_MAX + 7));
        assert_eq!(parse(&long)[0].detail, "ü".repeat(DETAIL_MAX));
        // Lines before the first task belong to nothing.
        assert_eq!(parse("## Tasks\nIn this order:\n1. One\n"), [task("One", &[])]);
    }

    #[test]
    fn a_plan_changed_by_hand_keeps_what_the_developer_gave_its_tasks() {
        let was = "## Tasks\n1. One\n   Old lines.\n2. Two\n3. Three\n   Third.\n";
        let mut before = parse(was);
        before[0].detail = "The developer's own.".into();
        (before[0].done, before[1].skip) = (true, true);
        before[1].detail = "Added by hand.".into();
        // Another part of the plan changed: marks, left out and the details stay.
        let same = format!("# Goal\nMore.\n\n{was}");
        assert_eq!(read_again(&same, was, &before), before);
        // The lines under a task changed in the plan: they are the newer ones. A task
        // that is worded anew is a new one.
        let edited = "## Tasks\n1. One\n   New lines.\n2. Two\n3. Third\n   Third.\n";
        let now = read_again(edited, was, &before);
        assert_eq!(
            now,
            [
                PlanTask {
                    done: true,
                    ..with_detail("One", &[], "New lines.")
                },
                PlanTask {
                    skip: true,
                    ..with_detail("Two", &[], "Added by hand.")
                },
                with_detail("Third", &[], "Third."),
            ]
        );
        // Lines that were taken out of the plan are gone from the task.
        let bare = "## Tasks\n1. One\n2. Two\n";
        assert_eq!(read_again(bare, edited, &now)[0].detail, "");
        assert_eq!(read_again(bare, edited, &now)[1].detail, "Added by hand.");
        // Each task of before gives its marks once.
        let twice = "## Tasks\n1. One\n2. One\n";
        let marks: Vec<bool> = read_again(twice, bare, &now).iter().map(|t| t.done).collect();
        assert_eq!(marks, [true, false]);
    }

    #[test]
    fn a_line_set_in_under_a_task_is_neither_a_task_nor_a_heading() {
        // The lines under a task as a numbered list, set in like the line of files.
        let listed = "## Tasks\n1. Keep the entry\n   Files: src/cache.rs\n   1. Change put.\n   \
                      2. Check: cargo test cache.\n2. Test it\n   Run it.";
        let tasks = [
            with_detail(
                "Keep the entry",
                &["src/cache.rs"],
                "1. Change put.\n2. Check: cargo test cache.",
            ),
            with_detail("Test it", &[], "Run it."),
        ];
        assert_eq!(parse(listed), tasks);
        // The same with `1)`, with a tab in front, and set in by two spaces only.
        let round = parse(&listed.replace("   1. ", "   1) ").replace("   2. ", "   2) "));
        assert_eq!((round.len(), &round[1]), (2, &tasks[1]));
        assert_eq!(round[0].detail, "1) Change put.\n2) Check: cargo test cache.");
        assert_eq!(parse(&listed.replace("   ", "\t")), tasks);
        assert_eq!(parse(&listed.replace("   ", "  ")), tasks);
        // A command with a `#` line above it: the line is no heading, the section goes on.
        let command = "## Tasks\n1. Keep the entry\n   Change put. Check with:\n   # from the folder of the crate\n   \
                       cargo test cache\n2. Test it\n3. Say so";
        assert_eq!(
            parse(command),
            [
                with_detail(
                    "Keep the entry",
                    &[],
                    "Change put. Check with:\n# from the folder of the crate\ncargo test cache"
                ),
                task("Test it", &[]),
                task("Say so", &[]),
            ]
        );
        // Tasks that are all set in stay tasks, and a heading at their depth ends the section.
        let set_in = "## Tasks\n  1. One\n     1. A step.\n  2. Two\n  ## Notes\n  3. Not a task";
        assert_eq!(parse(set_in), [with_detail("One", &[], "1. A step."), task("Two", &[])]);
        // A line that is set in less than the task above it is a task again.
        assert_eq!(
            parse("## Tasks\n  1. One\n2. Two\n  3. Under two"),
            [task("One", &[]), with_detail("Two", &[], "3. Under two"),]
        );
        // Numbers that drift by one space are tasks still, as they were in 0.6.0, and a
        // heading that drifts so ends the section.
        assert_eq!(
            parse("## Tasks\n1. One\n 2. Two\n 3. Three\n ## Notes\n4. Not a task"),
            [task("One", &[]), task("Two", &[]), task("Three", &[])]
        );
        // Behind the closing words of a model a set-in numbered line opens no task either.
        let closed = "## Tasks\n1. One\n   Do it.\n\nThat is all. In short:\n   1. Do it.\n";
        assert_eq!(parse(closed), [with_detail("One", &[], "Do it.")]);
        // What is written for the work is read as the same tasks, also such a detail.
        let text = written(&tasks, true)
            .replace("<tasks>", "## Tasks")
            .replace("</tasks>", "");
        assert_eq!(parse(&text), tasks);
    }

    #[test]
    fn a_plan_changed_by_hand_keeps_what_the_list_alone_changed() {
        let was = "# Goal\nKeep entries.\n\n## Tasks\n1. Keep the entry\n   Files: src/cache.rs\n   Change put.\n\
                   2. Test it\n   Files: tests/cache.rs\n   Run it.\n3. Say so\n";
        // A proposal was accepted for the second task: title, files and detail are others
        // in the list, and it is ticked. The first got other files by hand, the third is
        // left out. The text of the plan still has the old wording.
        let mut before = parse(was);
        before[0].files = vec!["src/store.rs".into()];
        before[1] = PlanTask {
            done: true,
            ..with_detail("Test the cache with two entries", &["tests/two.rs"], "Add a test.")
        };
        before[2].skip = true;
        // Another part of the plan changed: the list stays as it is, whole.
        let goal = was.replace("Keep entries.", "Keep all entries.");
        assert_eq!(read_again(&goal, was, &before), before);

        // The section changed elsewhere (a fourth task): what the text did not change
        // stays, also the task that has its title from the list alone.
        let more = format!("{was}4. Measure it\n   Twice.\n");
        let mut now = before.clone();
        now.push(with_detail("Measure it", &[], "Twice."));
        assert_eq!(read_again(&more, was, &before), now);
        // The plan names other files for a task: the newer hand wins, for the files alone.
        let files = was.replace("Files: src/cache.rs", "Files: src/cache.rs, src/lib.rs");
        let read = read_again(&files, was, &before);
        assert_eq!(
            read[0],
            with_detail("Keep the entry", &["src/cache.rs", "src/lib.rs"], "Change put.")
        );
        assert_eq!(read[1..], before[1..]);
        // The plan words the task anew that has another title in the list: it is a new one.
        let reworded = was.replace("2. Test it", "2. Test it twice");
        let read = read_again(&reworded, was, &before);
        assert_eq!(read[1], with_detail("Test it twice", &["tests/cache.rs"], "Run it."));
        assert_eq!(
            (read[0].clone(), read[2].clone()),
            (before[0].clone(), before[2].clone())
        );

        // Places say nothing once the list is sorted or shorter: a task under a title the
        // plan had is never taken for another one, and one without its like is new.
        let sorted = [before[2].clone(), before[0].clone(), before[1].clone()];
        let read = read_again(&more, was, &sorted);
        assert_eq!(read[0], before[0]);
        assert_eq!(read[1], with_detail("Test it", &["tests/cache.rs"], "Run it."));
        assert_eq!(read[2], before[2]);
        let short = read_again(&more, was, &before[..2]);
        assert_eq!(short[1], with_detail("Test it", &["tests/cache.rs"], "Run it."));
        // A task the developer took out of the text is gone, and no other comes in its place.
        let listed = [before[1].clone(), before[0].clone(), before[2].clone()];
        let without = was.replace("1. Keep the entry\n   Files: src/cache.rs\n   Change put.\n", "");
        let read = read_again(&without, was, &listed);
        assert_eq!(
            read,
            [
                with_detail("Test it", &["tests/cache.rs"], "Run it."),
                before[2].clone()
            ]
        );
        // A plan without the section has no tasks, as ever.
        assert_eq!(read_again("# Goal\nKeep all.", "# Goal\nKeep them.", &before), []);
        // An issue that lost its list (an older engine wrote it) gets the one of the plan.
        assert_eq!(read_again(&goal, was, &[]), parse(was));
    }

    #[test]
    fn the_next_task_is_the_first_that_is_chosen_and_not_done() {
        let mut tasks = vec![task("One", &[]), task("Two", &[]), task("Three", &[])];
        assert_eq!(next(&tasks), Some(0));
        (tasks[0].done, tasks[1].skip) = (true, true);
        assert_eq!(next(&tasks), Some(2));
        tasks[2].done = true;
        assert_eq!(next(&tasks), None);
        assert_eq!(next(&[]), None);
    }

    #[test]
    fn a_rewritten_task_is_read_from_the_answer() {
        let was = PlanTask {
            done: false,
            skip: true,
            ..with_detail("Test it", &["tests/cache.rs"], "Run it.")
        };
        let answer = "Title: Test the cache with two entries\nFiles: tests/cache.rs, src/cache.rs\n\
                      Add a test with two entries.\nCheck: `cargo test cache`.\n";
        let new = rewritten(answer, &was).unwrap();
        assert_eq!(
            new,
            PlanTask {
                skip: true,
                ..with_detail(
                    "Test the cache with two entries",
                    &["tests/cache.rs", "src/cache.rs"],
                    "Add a test with two entries.\nCheck: `cargo test cache`."
                )
            }
        );
        // As models write it: words before it, a code block, bold labels, a list.
        let loose = "Here is the task:\n\n```\n- **Title:** `Test it twice`\n- **Files:** none\n\
                     Detail: Run it twice.\n\n  Then once more.\n```\n";
        assert_eq!(
            rewritten(loose, &was).unwrap(),
            PlanTask {
                skip: true,
                ..with_detail("Test it twice", &[], "Run it twice.\n\nThen once more.")
            }
        );
        // Without a line of files the task keeps its files; a second one is detail.
        let kept = rewritten("title: Test it\nRun it.\nFiles: a.rs\nFiles: b.rs", &was).unwrap();
        assert_eq!(
            (kept.files.as_slice(), kept.detail.as_str()),
            (&["a.rs".to_string()][..], "Run it.\nFiles: b.rs")
        );
        assert_eq!(rewritten("Title: Test it", &was).unwrap().files, was.files);
        // Too long is cut, and an answer without a title is none.
        let long = format!("Title: {}\n{}", "ü".repeat(TITLE_MAX + 5), "x".repeat(DETAIL_MAX + 5));
        let cut = rewritten(&long, &was).unwrap();
        assert_eq!((cut.title.chars().count(), cut.detail.len()), (TITLE_MAX, DETAIL_MAX));
        for none in [
            "",
            "I would split it in two.",
            "Title:\nFiles: a.rs",
            "Files: a.rs\nDo it.",
        ] {
            assert_eq!(rewritten(none, &was), None, "{none}");
        }
    }

    #[test]
    fn a_plan_has_only_so_many_tasks_and_files() {
        let many: String = (1..=TASKS_MAX + 5).map(|n| format!("{n}. Task {n}\n")).collect();
        let tasks = parse(&format!("## Tasks\n{many}"));
        assert_eq!(tasks.len(), TASKS_MAX);
        assert_eq!(tasks[TASKS_MAX - 1].title, format!("Task {TASKS_MAX}"));
        let files: Vec<String> = (0..FILES_MAX + 5).map(|n| format!("f{n}.rs")).collect();
        let tasks = parse(&format!(
            "## Tasks\n1. {}\n   Files: {}\n",
            "ü".repeat(TITLE_MAX + 9),
            files.join(", ")
        ));
        assert_eq!(tasks[0].title.chars().count(), TITLE_MAX);
        assert_eq!(tasks[0].files.len(), FILES_MAX);
    }

    #[test]
    fn tasks_are_written_for_the_work() {
        let mut tasks = vec![
            task("Keep the entry", &["src/cache.rs", "src/lib.rs"]),
            task("Test it", &[]),
        ];
        tasks[1].done = true;
        let plain = "<tasks>\n1. Keep the entry\n   Files: src/cache.rs, src/lib.rs\n2. Test it (done)\n</tasks>";
        // Without details and with every task chosen it is what 0.6.0 wrote, in both forms.
        assert_eq!(written(&tasks, true), plain);
        assert_eq!(written(&tasks, false), plain);
        // What is written is read as the same tasks, but for the marks.
        tasks[1].done = false;
        tasks[0].detail = "Change `put`.\n\nCheck: `cargo test`.".into();
        tasks[1].detail = "Run it.".into();
        let whole = written(&tasks, true);
        assert_eq!(
            whole,
            "<tasks>\n1. Keep the entry\n   Files: src/cache.rs, src/lib.rs\n   Change `put`.\n\n   \
             Check: `cargo test`.\n2. Test it\n   Run it.\n</tasks>"
        );
        let text = whole.replace("<tasks>", "## Tasks").replace("</tasks>", "");
        assert_eq!(parse(&text), tasks);
        // A task that is left out says so, unless it is done; the short form has no details.
        (tasks[0].skip, tasks[1].skip, tasks[1].done) = (true, true, true);
        assert_eq!(
            written(&tasks, false),
            "<tasks>\n1. Keep the entry (left out)\n   Files: src/cache.rs, src/lib.rs\n2. Test it (done)\n</tasks>"
        );
        // One task alone, as a run is given it that does only this one.
        assert_eq!(
            one(0, &tasks[0]),
            "<task>\n1. Keep the entry (left out)\n   Files: src/cache.rs, src/lib.rs\n   Change `put`.\n\n   \
             Check: `cargo test`.\n</task>"
        );
        assert_eq!(one(6, &task("Say so", &[])), "<task>\n7. Say so\n</task>");
    }
}
