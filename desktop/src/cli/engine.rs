//! The `argus` that an app from the .dmg brings, next to the installed one.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use super::{command, is_executable_file, locate_in};

/// The `argus` that this app brings, next to the installed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    /// `Contents/Helpers/argus`.
    pub helper: PathBuf,
    /// What is installed under the home folder; a version that cannot be read is empty.
    pub installed: Option<String>,
    /// The installed one was built from other code than the helper, or lost the signature of its
    /// maker, whatever its version says.
    pub other_build: bool,
    /// The app runs from the disk image or from the read-only copy macOS makes of a downloaded app
    /// that was not moved: it is gone after a restart.
    pub from_image: bool,
}

impl Engine {
    /// The version of the app and of its helper: scripts/build-dmg.sh refuses two versions.
    pub const VERSION: &str = env!("CARGO_PKG_VERSION");

    /// What the app whose executable is `exe` brings, or `None` when it has no helper. Blocks.
    pub fn find(exe: &Path, home: Option<&Path>) -> Option<Self> {
        let helper = exe.parent()?.with_file_name("Helpers").join("argus");
        if !is_executable_file(&helper) {
            return None;
        }
        let installed = locate_in(None, home).ok();
        let other_build = installed
            .as_deref()
            .is_some_and(|cli| is_other_build(cli, &helper) || is_signed_otherwise(cli, &helper));
        Some(Self {
            helper,
            installed: installed.map(|cli| version_of(&cli)),
            other_build,
            from_image: exe.starts_with("/Volumes") || exe.iter().any(|part| part == "AppTranslocation"),
        })
    }

    /// No engine is installed, an older one, or another build of the same version.
    pub fn is_wanted(&self) -> bool {
        let Some(installed) = self.installed.as_deref().map(version_number) else {
            return true;
        };
        let own = version_number(Self::VERSION);
        installed < own || (installed == own && self.other_build)
    }

    /// The installed one is newer, and stays.
    pub fn is_outdated(&self) -> bool {
        let installed = self.installed.as_deref();
        installed.is_some_and(|version| version_number(version) > version_number(Self::VERSION))
    }
}

/// How long `<cli> --version` may take.
const VERSION_WAIT: Duration = Duration::from_secs(20);

/// The last word of `<cli> --version` (`argus 0.1.0`), empty when it does not run.
fn version_of(cli: &Path) -> String {
    let text = first_words(cli, VERSION_WAIT).unwrap_or_default();
    text.split_whitespace().last().unwrap_or_default().to_string()
}

/// What `<cli> --version` prints, or `None` when it does not start or does not end in time.
///
/// In a thread of its own, because starting a program returns only when macOS has let it start,
/// and it can hold one whose signature it does not like for good. Such a thread is left behind.
fn first_words(cli: &Path, wait: Duration) -> Option<String> {
    let (answer, answered) = mpsc::channel();
    let mut asked = command(cli);
    std::thread::spawn(move || answer.send(asked.arg("--version").output()));
    let output = answered.recv_timeout(wait).ok()?.ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Whether two programs were built from other code. Those without an id count as the same.
fn is_other_build(one: &Path, other: &Path) -> bool {
    let ids = build_id(one).zip(build_id(other));
    ids.is_some_and(|(one, other)| one != other)
}

/// Whether the helper says who made it and the installed one does not say the same: the update of
/// Argus 0.4.0 puts an anonymous signature in place of the one that a release came with.
fn is_signed_otherwise(installed: &Path, helper: &Path) -> bool {
    team_of(helper).is_some_and(|maker| team_of(installed) != Some(maker))
}

/// The team in the signature of a program, or `None` when it names nobody.
fn team_of(program: &Path) -> Option<String> {
    let mut codesign = command(Path::new("/usr/bin/codesign"));
    let shown = codesign.arg("-dv").arg(program).output().ok()?;
    team_in(&String::from_utf8_lossy(&shown.stderr)).map(str::to_string)
}

/// The team in what `codesign -dv` prints.
fn team_in(shown: &str) -> Option<&str> {
    let team = shown.lines().find_map(|line| line.strip_prefix("TeamIdentifier="))?;
    (team != "not set").then_some(team)
}

/// `0.1.0` as numbers to compare; what is not a number counts as 0.
fn version_number(version: &str) -> [u64; 3] {
    let mut parts = version.split(['.', '-', '+']).map(|part| part.parse().unwrap_or(0));
    [(); 3].map(|()| parts.next().unwrap_or(0))
}

/// The id that the linker makes from the code (`LC_UUID` of a 64-bit Mach-O file). Signing and
/// `strip` keep it, so the `argus` of `argus update` and of the .dmg of one release have the same.
fn build_id(binary: &Path) -> Option<[u8; 16]> {
    const MACH_O_64: u32 = 0xfeed_facf;
    const LC_UUID: u32 = 0x1b;
    let number = |bytes: &[u8], at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let mut file = File::open(binary).ok()?;
    let mut header = [0; 32];
    file.read_exact(&mut header).ok()?;
    if number(&header, 0)? != MACH_O_64 {
        return None;
    }
    let mut commands = Vec::new();
    file.take(number(&header, 20)?.into()).read_to_end(&mut commands).ok()?;
    let mut rest = commands.as_slice();
    loop {
        let (kind, size) = (number(rest, 0)?, number(rest, 4)? as usize);
        if kind == LC_UUID {
            return rest.get(8..24)?.try_into().ok();
        }
        rest = rest.get(size.max(8)..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{make_executable, make_script, temp_dir};
    use super::*;

    #[test]
    fn the_engine_of_the_app_is_wanted_until_it_is_installed() {
        let home = temp_dir("engine");
        let exe = home.join("Argus.app/Contents/MacOS/Argus");
        assert_eq!(Engine::find(&exe, Some(&home)), None, "a bundle without the helper");

        let helper = home.join("Argus.app/Contents/Helpers/argus");
        make_executable(&helper);
        let find = || Engine::find(&exe, Some(&home)).unwrap();
        let first = find();
        assert_eq!((&first.helper, first.installed.as_deref()), (&helper, None));
        assert!(first.is_wanted() && !first.from_image);

        for (version, wanted, outdated) in [
            ("0.0.21", true, false),
            (Engine::VERSION, false, false),
            ("99.0.0", false, true),
        ] {
            let say = format!("echo argus {version}");
            make_script(&home.join(".local/bin/argus"), &say);
            let mut engine = find();
            assert_eq!(engine.installed.as_deref(), Some(version));
            let is = |engine: &Engine| (engine.is_wanted(), engine.is_outdated());
            assert_eq!(is(&engine), (wanted, outdated), "{version}");
            // An older build of the same version is replaced, a newer version never.
            engine.other_build = true;
            assert_eq!(is(&engine), (!outdated, outdated), "{version}");
        }
        make_script(&home.join(".local/bin/argus"), "exit 1");
        assert!(find().is_wanted(), "one that does not run is replaced");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_program_that_does_not_answer_is_not_waited_for() {
        let home = temp_dir("silent");
        let cli = home.join("argus");
        make_script(&cli, "sleep 5; echo argus 1.2.3");
        assert_eq!(first_words(&cli, Duration::from_millis(50)), None);
        make_script(&cli, "echo argus 1.2.3");
        assert_eq!(version_of(&cli), "1.2.3");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn another_build_is_noticed_and_another_signature_is_not() {
        let home = temp_dir("build");
        let (helper, installed) = (home.join("helper"), home.join("installed"));
        make_executable(&helper);
        make_executable(&installed);
        assert!(!is_other_build(&installed, &helper), "no id to compare");

        // Two builds: this test, and the same with another id. They are only read: macOS can hold a
        // program that was changed after it was signed for good when it is started.
        let build = std::env::current_exe().unwrap();
        let id = build_id(&build).expect("the linker gives an id");
        let mut bytes = std::fs::read(&build).unwrap();
        std::fs::write(&helper, &bytes).unwrap();
        bytes.push(0);
        std::fs::write(&installed, &bytes).unwrap();
        assert!(
            !is_other_build(&installed, &helper),
            "only bytes after the code differ, as with a signature"
        );
        let at = bytes.windows(16).position(|part| part == id).unwrap();
        bytes[at] ^= 1;
        std::fs::write(&installed, &bytes).unwrap();
        assert!(is_other_build(&installed, &helper));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_signature_names_its_maker_or_nobody() {
        let shown =
            |signature: &str| format!("Executable=/tmp/argus\nIdentifier=x\n{signature}\nSealed Resources=none\n");
        assert_eq!(team_in(&shown("TeamIdentifier=ABCDE12345")), Some("ABCDE12345"));
        assert_eq!(team_in(&shown("Signature=adhoc\nTeamIdentifier=not set")), None);
        assert_eq!(team_in("/tmp/argus: code object is not signed at all\n"), None);
    }

    #[test]
    fn an_app_that_was_not_moved_is_noticed() {
        let root = temp_dir("image");
        let moved = root.join("AppTranslocation/1234/d/Argus.app/Contents");
        make_executable(&moved.join("Helpers/argus"));
        assert!(Engine::find(&moved.join("MacOS/Argus"), None).unwrap().from_image);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(version_number("0.9.0") < version_number("0.10.0"));
        assert!(version_number("1.0") == version_number("1.0.0"));
        assert!(version_number("") < version_number("0.0.1"));
    }
}
