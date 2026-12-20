//! The way back of a migration: the part of a file, or the file, that undoes it.

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Way {
    Forward,
    Back,
}

/// Comments that divide a migration, as their tools read them, in lower case.
const FORWARD: &[&str] = &[
    "+goose up",
    "+migrate up",
    "+micrate up",
    "migrate:up",
    "rambler up",
    "!ups",
];
const BACK: &[&str] = &[
    "+goose down",
    "+migrate down",
    "+micrate down",
    "migrate:down",
    "rambler down",
    "!downs",
    "@undo",
    "//@undo",
];

/// Comments that only divide it when nothing else stands in them: node-pg-migrate,
/// sqlite for Node.js, tern.
const FORWARD_ALONE: &[&str] = &["up", "up migration"];
const BACK_ALONE: &[&str] = &["down", "down migration", "create above / drop below"];

/// What a comment line (with its `--` or `#`) opens.
pub(super) fn way(comment: &str, liquibase: bool) -> Option<Way> {
    let note = comment.trim_start_matches(['-', '#', ' ', '\t']);
    let note = note.trim_end_matches(['-', ' ', '\t', '\r', '=', '*']);
    // Every mark is short; a long comment is not looked at.
    let start: String = note.chars().take(32).collect::<String>().to_ascii_lowercase();
    let opens = |marks: &[&str]| {
        marks.iter().any(|m| {
            start
                .strip_prefix(m)
                .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric()))
        })
    };
    if opens(BACK) || BACK_ALONE.contains(&start.as_str()) || liquibase && start == "rollback" {
        Some(Way::Back)
    } else if opens(FORWARD) || FORWARD_ALONE.contains(&start.as_str()) || liquibase && start.starts_with("changeset ")
    {
        Some(Way::Forward)
    } else {
        None
    }
}

/// Whether a file is nothing but a way back, by its name: `x.down.sql`,
/// `down.sql`, Flyway's `U1__x.sql`, `x.undo.y.sql`, a folder `undo/`.
pub(crate) fn is_way_back(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let (folders, file) = lower.rsplit_once('/').unwrap_or(("", &lower));
    let back = |part: &str| matches!(part, "down" | "undo" | "rollback" | "rollbacks" | "revert");
    if folders.split('/').any(back) {
        return true;
    }
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if stem.split('.').any(back) {
        return true;
    }
    // Behind a name, a word of its own: `0001_orders_down`, not `undo_log`.
    if stem.rsplit_once(['_', '-']).is_some_and(|(_, last)| back(last)) {
        return true;
    }
    // Flyway: U, the version, two underscores.
    stem.strip_prefix('u')
        .and_then(|rest| rest.split_once("__"))
        .is_some_and(|(version, _)| {
            version.starts_with(|c: char| c.is_ascii_digit())
                && version.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'_'))
        })
}
