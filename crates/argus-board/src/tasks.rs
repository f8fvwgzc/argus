//! The tasks of a plan. A plan ends with a section `## Tasks`: per task a line
//! `N. <title>` and, where it changes files, a next line `Files: a/b.rs, c/d.rs`
//! (the PLAN instructions in `prompt` ask for this form). They are read from there
//! when a plan run is saved, and written for the model that works on them.

use crate::model::{one_line, PlanTask, FILES_MAX, TASKS_MAX, TITLE_MAX};

/// The tasks in the last `Tasks` section of `plan`; none without the section.
pub(crate) fn parse(plan: &str) -> Vec<PlanTask> {
    let lines: Vec<&str> = plan.lines().collect();
    let Some(head) = lines.iter().rposition(|line| heading(line).is_some_and(is_tasks)) else {
        return Vec::new();
    };
    let mut tasks: Vec<PlanTask> = Vec::new();
    for line in &lines[head + 1..] {
        if heading(line).is_some() {
            break;
        }
        if let Some(title) = numbered(line) {
            if tasks.len() == TASKS_MAX {
                break;
            }
            tasks.push(PlanTask {
                title,
                ..PlanTask::default()
            });
        } else if let (Some(files), Some(task)) = (files(line), tasks.last_mut()) {
            for file in files {
                if task.files.len() < FILES_MAX && !task.files.contains(&file) {
                    task.files.push(file);
                }
            }
        }
    }
    tasks
}

/// The tasks of a plan that was changed by hand. A task whose title stands as it
/// did keeps its mark; each mark of `before` is given once, in the order of the list.
pub(crate) fn read_again(plan: &str, before: &[PlanTask]) -> Vec<PlanTask> {
    let mut left: Vec<&PlanTask> = before.iter().filter(|task| task.done).collect();
    let mut tasks = parse(plan);
    for task in &mut tasks {
        if let Some(at) = left.iter().position(|was| was.title == task.title) {
            left.remove(at);
            task.done = true;
        }
    }
    tasks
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

/// The title in `3. <title>`. A line set in by more than three spaces belongs to
/// the task above it.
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
    for mark in ["**", "__", "`"] {
        let inner = title.strip_prefix(mark).and_then(|t| t.strip_suffix(mark));
        title = inner.filter(|inner| !inner.contains(mark)).unwrap_or(title);
    }
    let title: String = one_line(title).chars().take(TITLE_MAX).collect();
    Some(title.trim_end().to_string()).filter(|title| !title.is_empty())
}

/// The paths in `Files: a/b.rs, c/d.rs`; none in `Files: none`. The line may be an
/// item of a list, and its label may be set in bold.
fn files(line: &str) -> Option<Vec<String>> {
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
    let label = line.get(..5).filter(|label| label.eq_ignore_ascii_case("files"))?;
    // `**Files**: a` and `**Files:** a`.
    let rest = &line[label.len()..];
    let rest = rest.strip_prefix(bold).unwrap_or(rest).strip_prefix(':')?;
    let rest = rest.strip_prefix(bold).unwrap_or(rest).trim();
    if rest.eq_ignore_ascii_case("none") || rest == "-" {
        return Some(Vec::new());
    }
    let path = |part: &str| part.trim().trim_matches('`').trim().to_string();
    Some(rest.split(',').map(path).filter(|path| !path.is_empty()).collect())
}

/// The tasks as a model is given them to work on: their number, title and files,
/// and which of them are done.
pub(crate) fn written(tasks: &[PlanTask]) -> String {
    let mut lines = vec!["<tasks>".to_string()];
    for (n, task) in tasks.iter().enumerate() {
        let done = if task.done { " (done)" } else { "" };
        lines.push(format!("{}. {}{done}", n + 1, task.title));
        if !task.files.is_empty() {
            lines.push(format!("   Files: {}", task.files.join(", ")));
        }
    }
    lines.push("</tasks>".to_string());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(title: &str, files: &[&str]) -> PlanTask {
        PlanTask {
            title: title.into(),
            files: files.iter().map(|f| f.to_string()).collect(),
            done: false,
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
        assert_eq!(
            parse(plan),
            [
                task("Keep the entry", &["src/cache.rs", "src/lib.rs"]),
                task("Test it", &[]),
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
        assert_eq!(
            written(&tasks),
            "<tasks>\n1. Keep the entry\n   Files: src/cache.rs, src/lib.rs\n2. Test it (done)\n</tasks>"
        );
        // What is written is read as the same tasks, but for the marks.
        tasks[1].done = false;
        let text = written(&tasks).replace("<tasks>", "## Tasks").replace("</tasks>", "");
        assert_eq!(parse(&text), tasks);
    }
}
