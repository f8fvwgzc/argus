//! Whether the settings of a repository name something that git would start, remembered for looks.
//!
//! A look at a worktree comes every few seconds for as long as Argus runs, and to ask for the
//! settings first takes more gits than the look itself. Nearly every repository names nothing.
//! That is what is remembered, and nothing else: where one names a program, it is asked for each
//! time. What a repository names can only stand in its own file `config`, unless that one takes in
//! another file or gives each worktree a file of its own. So it holds until that file changes.
//!
//! What the account's settings name does not matter here: those programs are the user's choice.

use crate::git;
use crate::place::Place;
use anyhow::Result;
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// After this time it is asked again whatever the file looks like.
const HOLDS: Duration = Duration::from_secs(5 * 60);
/// A file that changed less than this ago can change once more and look the same.
const SETTLED: Duration = Duration::from_secs(2);
/// Repositories that are remembered.
const KEPT: usize = 256;

/// What tells one state of a file from the next: which file it is, its size, and when it was
/// written and changed. Nobody can set the last one.
type State = [i64; 7];

/// The repositories whose settings name nothing, by the folder that their worktrees share: the
/// state their file had, and when it was read.
static PLAIN: LazyLock<Mutex<HashMap<PathBuf, (State, Instant)>>> = LazyLock::new(Mutex::default);

fn plain() -> MutexGuard<'static, HashMap<PathBuf, (State, Instant)>> {
    PLAIN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn state_of(file: &Path) -> Option<State> {
    let meta = file.metadata().ok()?;
    Some([
        meta.dev() as i64,
        meta.ino() as i64,
        meta.size() as i64,
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ])
}

/// Whether nobody changed the file in the last moment.
fn is_settled(state: &State) -> bool {
    let changed = UNIX_EPOCH + Duration::from_secs(u64::try_from(state[5]).unwrap_or(0));
    SystemTime::now().duration_since(changed).is_ok_and(|ago| ago > SETTLED)
}

/// Whether the settings of the repository of `place` name nothing that git would start. Git is
/// asked when the file with the settings is another one than the last time.
pub(super) fn names_nothing(place: &Place) -> Result<bool> {
    let file = place.common.join("config");
    let before = state_of(&file);
    let known = plain().get(&place.common).copied();
    if known.is_some_and(|(state, at)| Some(state) == before && at.elapsed() < HOLDS) {
        return Ok(true);
    }
    let args = ["config", "--list", "--show-scope", "--name-only", "-z"];
    let said = git::output(&place.folder, &args, &place.variables())?.good(&args)?;
    let names_nothing = is_plain(&String::from_utf8_lossy(&said));
    let mut all = plain();
    all.remove(&place.common);
    let settled = before.filter(|state| is_settled(state) && state_of(&file).as_ref() == Some(state));
    if let Some(state) = settled.filter(|_| names_nothing) {
        if all.len() >= KEPT {
            all.clear();
        }
        all.insert(place.common.clone(), (state, Instant::now()));
    }
    Ok(names_nothing)
}

/// The same from what git says: the scope and the name of each setting.
fn is_plain(said: &str) -> bool {
    let mut fields = said.split('\0');
    while let (Some(scope), Some(name)) = (fields.next(), fields.next()) {
        // Another file with settings counts like a program: nobody watches that one.
        let is_one = ["filter.", "hook.", "include.", "includeif."]
            .iter()
            .any(|front| name.starts_with(front))
            || name.starts_with("merge.") && name.ends_with(".driver")
            || name == "extensions.worktreeconfig";
        if is_one && matches!(scope, "local" | "worktree") {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quiet::Quiet;

    #[test]
    fn a_look_asks_for_the_settings_once_and_sees_what_is_named_later() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().canonicalize().unwrap().join("cart-demo");
        let copy = repo.with_file_name("copy");
        let run = |args: &[&str]| git::run(&repo, args).unwrap();
        std::fs::create_dir(&repo).unwrap();
        run(&["init", "-q", "-b", "main"]);
        let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
        run(&[&me[..], &["commit", "-q", "--allow-empty", "-m", "First"]].concat());
        run(&["worktree", "add", "-q", "-b", "fix", copy.to_str().unwrap()]);
        let place = Place::of(&repo, &copy).unwrap();
        // How many gits it takes to begin a look, and the filters that it switches off.
        let look = || {
            let before = git::copies::started();
            let quiet = Quiet::for_a_look(&place, Duration::from_secs(60)).unwrap();
            (git::copies::started() - before, quiet.filters().foreign.clone())
        };
        let nothing: Vec<String> = Vec::new();
        // The file is new: it could change once more in this moment.
        assert_eq!(look(), (1, nothing.clone()));
        assert_eq!(look(), (1, nothing.clone()));
        std::thread::sleep(SETTLED + Duration::from_millis(1_100));
        assert_eq!(look(), (1, nothing.clone()));
        assert_eq!(look(), (0, nothing.clone()));

        run(&["config", "filter.mine.clean", "touch started"]);
        assert_eq!(look().1, ["mine"], "it is seen at once");
        std::thread::sleep(SETTLED + Duration::from_millis(1_100));
        assert!(look().0 > 1 && look().0 > 1, "and asked for each time");
        run(&["config", "--unset", "filter.mine.clean"]);
        assert_eq!(look(), (1, nothing));
    }

    #[test]
    fn a_repository_whose_settings_can_stand_elsewhere_is_never_remembered() {
        for name in [
            "include.path",
            "includeif.gitdir:/work/.path",
            "extensions.worktreeconfig",
            "filter.mine.process",
            "hook.lint.command",
            "merge.mine.driver",
        ] {
            assert!(
                !is_plain(&format!("global\0user.name\0local\0core.bare\0local\0{name}\0")),
                "{name}"
            );
            assert!(
                is_plain(&format!("system\0core.bare\0global\0{name}\0local\0merge.ff\0")),
                "{name}"
            );
        }
        assert!(is_plain(""));
    }
}
