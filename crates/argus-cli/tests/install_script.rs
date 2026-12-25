//! `scripts/install-macos.sh`: what it hands to the engine that it built (`argus install`, whose own
//! tests are in `src/control/install.rs`), and what it says when a step fails. The script runs as it
//! is, in a home folder of its own; what it would build, stop or start are stand-ins that write down
//! how they were called.

#![cfg(target_os = "macos")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MARK: &str = "# Model requests go through the local Argus proxy. Remove this line to stop.";
const OLD_MARK: &str = "# Model requests go through the local lge proxy. Remove this line to stop.";

/// Writes its name and each of its arguments into `calls`.
const NOTED: &str = r#"#!/bin/sh
{ printf '%s' "${0##*/}"; [ $# = 0 ] || printf ' [%s]' "$@"; echo; } >> "$HOME/calls"
"#;

/// The argus that the script builds: it "runs" on the port it was installed with, as the real one
/// does, and says so.
const ARGUS: &str = r#"case "$1 $2" in
  install*)
    cp "$0" "$HOME/.local/bin/argus"; echo 8787 > "$HOME/port"
    while [ $# -gt 0 ]; do [ "$1" = --port ] && echo "$2" > "$HOME/port"; shift; done ;;
  "daemon status") echo "{\"ok\":true,\"running\":true,\"url\":\"http://127.0.0.1:$(cat "$HOME/port")\",\"pid\":1}" ;;
esac
"#;

/// A curl that finds lge or Argus at every address.
const ENGINE_ANSWERS: &str = r#"#!/bin/sh
{ printf '%s' "${0##*/}"; printf ' [%s]' "$@"; echo; } >> "$HOME/calls"
echo '{"ok":true,"upstream_chatgpt":"u"}'
"#;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        let home = Home {
            dir: tempfile::tempdir().unwrap(),
        };
        for name in ["cargo", "launchctl", "pkill", "codex", "xcode-select", "rustup"] {
            home.program(&format!("bin/{name}"), NOTED);
        }
        // Nothing is left running once it was stopped.
        home.program("bin/pgrep", "#!/bin/sh\nexit 1\n");
        home.program("bin/rustc", "#!/bin/sh\necho 'rustc 1.199.0 (0000000 2026-01-01)'\n");
        home.program("bin/curl", NOTED);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-macos.sh");
        home.program(
            "checkout/scripts/install-macos.sh",
            &std::fs::read_to_string(script).unwrap(),
        );
        home.write(
            "checkout/desktop/rust-toolchain.toml",
            "[toolchain]\nchannel = \"1.100.1\"\n",
        );
        let bundle = format!("{NOTED}mkdir -p \"$(dirname \"$0\")/../dist/Argus.app\"\n");
        home.program("checkout/desktop/scripts/bundle-macos.sh", &bundle);
        home.argus(ARGUS);
        std::fs::create_dir_all(home.path(".local/bin")).unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn program(&self, name: &str, text: &str) {
        self.write(name, text);
        std::fs::set_permissions(self.path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the argus that the script builds does.
    fn argus(&self, does: &str) {
        self.program("checkout/target/release/argus", &format!("{NOTED}{does}"));
    }

    fn run_with(&self, shell: &str, args: &[&str]) -> Output {
        Command::new(shell)
            .arg(self.path("checkout/scripts/install-macos.sh"))
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("OPENSSL_DIR", self.dir.path())
            // As in Terminal.
            .env("LANG", "en_US.UTF-8")
            .env("PATH", format!("{}:/usr/bin:/bin", self.path("bin").display()))
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with("/bin/bash", args)
    }

    fn calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.path("calls")).unwrap_or_default();
        calls.lines().map(str::to_string).collect()
    }

    /// Runs the script to its end and gives back how the new argus was asked to install itself.
    fn installed(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{out:?}");
        let mut calls = self.calls().into_iter().filter(|c| c.starts_with("argus [install]"));
        let call = calls.next().unwrap_or_else(|| panic!("{out:?}"));
        assert_eq!(calls.next(), None);
        call
    }

    fn has(&self, call: &str) -> bool {
        self.calls().iter().any(|c| c == call)
    }
}

/// What a script that failed said last.
fn why(out: &Output) -> String {
    assert!(!out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn a_first_install_leaves_the_port_to_argus_and_does_not_start_at_login() {
    // `sh` too: the README names no shell, and people type it.
    for shell in ["/bin/bash", "/bin/sh"] {
        let home = Home::new();
        let out = home.run_with(shell, &["--connect-codex"]);
        assert!(out.status.success(), "{out:?}");
        assert!(home.has("argus [install] [--no-login-item]"), "{:?}", home.calls());
        assert!(
            home.has("argus [codex] [connect] [--port] [8787]"),
            "{:?}",
            home.calls()
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("Open http://127.0.0.1:8787 "));
        // `argus update` builds the next release in this checkout.
        let source = std::fs::read_to_string(home.path(".argus/source_dir")).unwrap();
        let checkout = home.path("checkout").canonicalize().unwrap();
        assert_eq!(Path::new(source.trim_end()).canonicalize().unwrap(), checkout);
    }
}

#[test]
fn the_options_reach_argus() {
    let home = Home::new();
    let install = home.installed(&[
        "--autostart",
        "--port",
        "8788",
        "--workspace",
        "/w x",
        "--workspace",
        "/y",
    ]);
    assert_eq!(
        install,
        "argus [install] [--port] [8788] [--workspace] [/w x] [--workspace] [/y]"
    );
    assert!(home.has("cargo [build] [--release] [-p] [argus-cli] [--target-dir] [target]"));
    let out = home.run(&["--port", "87x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(why(&out).contains("--port needs a number: 87x"));
}

#[test]
fn the_port_in_codexs_config_is_kept() {
    let line = "openai_base_url = \"http://127.0.0.1:8788/v1\"";
    for config in [
        format!("{OLD_MARK}\n{line}\n\nmodel = \"m\"\n"),
        format!("\u{feff}{MARK}\n{line}\n"),
        format!("model = \"m\"\r\n{MARK}\r\nopenai_base_url = 'http://localhost:8788/v1/'\r\n"),
        // `argus codex connect --force` keeps the line it replaced between the two.
        format!("{MARK}\n# Argus replaced: openai_base_url = \"https://gw.example:9999/v1\"\n{line}\n"),
    ] {
        let home = Home::new();
        home.write(".codex/config.toml", &config);
        let install = home.installed(&["--connect-codex"]);
        assert_eq!(
            install, "argus [install] [--port] [8788] [--no-login-item]",
            "{config:?}"
        );
        assert!(home.has("argus [codex] [connect] [--port] [8788]"), "{config:?}");
    }
    // A line that a person wrote, as the README says, while lge or Argus answers there.
    for config in [format!("model = \"m\"\n{line}\n"), format!("\u{feff}{line}\n")] {
        let home = Home::new();
        home.write(".codex/config.toml", &config);
        home.program("bin/curl", ENGINE_ANSWERS);
        assert!(home.installed(&[]).contains("[--port] [8788]"), "{config:?}");
        // lge passes an address that it does not know on to OpenAI, and a proxy is not asked.
        let asked: Vec<String> = home.calls().into_iter().filter(|c| c.starts_with("curl ")).collect();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(
            asked[0].contains("[--noproxy] [*]") && asked[0].ends_with("[http://127.0.0.1:8788/lge/api/status]"),
            "{asked:?}"
        );
    }
    // The port that is asked for wins.
    let home = Home::new();
    home.write(".codex/config.toml", &format!("{OLD_MARK}\n{line}\n"));
    assert!(home.installed(&["--port", "8790"]).contains("[--port] [8790]"));
}

#[test]
fn an_address_that_argus_did_not_write_says_nothing_about_its_port() {
    for config in [
        // Another proxy on this Mac.
        "openai_base_url = \"http://127.0.0.1:9000/v1\"\n".to_string(),
        // The same below what is left of a removed line of Argus.
        format!("{MARK}\n\nopenai_base_url = \"http://127.0.0.1:9000/v1\"\n"),
        // Argus's comment without its line, and the address of something else further down.
        format!("{MARK}\nmodel = \"m\"\n\n[model_providers.x]\nbase_url = \"http://127.0.0.1:9000/v1\"\n"),
        format!("{MARK}\nopenai_base_url = \"https://gw.example:9000/v1\"\n"),
    ] {
        let home = Home::new();
        home.write(".codex/config.toml", &config);
        assert_eq!(home.installed(&[]), "argus [install] [--no-login-item]", "{config:?}");
    }
}

#[test]
fn a_codex_that_asks_at_another_port_is_named_or_connected_again() {
    let line = "openai_base_url = \"http://127.0.0.1:8788/v1\"";
    // The engine that answers there ends with the install, or it is another one that goes on.
    let ends = "grep -q '^argus .install' \"$HOME/calls\" && exit 7\necho '{";
    let ends = ENGINE_ANSWERS.replace("echo '{", ends);
    for (curl, moved) in [(ends.as_str(), true), (ENGINE_ANSWERS, false)] {
        // Argus's own line, and one that a person wrote.
        for config in [format!("{MARK}\n{line}\n"), format!("{line}\n")] {
            for (option, connects) in [("--autostart", false), ("--connect-codex", true)] {
                let home = Home::new();
                home.write(".codex/config.toml", &config);
                home.program("bin/curl", curl);
                let out = home.run(&["--port", "8790", option]);
                assert!(out.status.success(), "{out:?}");
                let said = String::from_utf8_lossy(&out.stdout);
                let named = said.contains("codex connect --port 8790 --force");
                assert_eq!(named, moved && !connects, "{config:?}: {said}");
                let force = if moved { " [--force]" } else { "" };
                let connected = home.has(&format!("argus [codex] [connect] [--port] [8790]{force}"));
                assert_eq!(connected, connects, "{config:?}: {:?}", home.calls());
            }
        }
    }
}

#[test]
fn a_build_that_fails_installs_nothing() {
    let home = Home::new();
    // The argus of an earlier build is still there.
    home.program("bin/cargo", "#!/bin/sh\nexit 101\n");
    let out = home.run(&[]);
    assert!(!out.status.success(), "{out:?}");
    let calls = home.calls();
    assert!(!calls.iter().any(|c| c.starts_with("argus ")), "{calls:?}");
}

#[test]
fn a_program_that_may_not_run_here_changes_nothing() {
    let home = Home::new();
    home.program("checkout/target/release/argus", "#!/bin/sh\nkill -9 $$\n");
    let said = why(&home.run(&[]));
    assert!(
        said.contains("nothing was changed") && said.contains("ask its IT"),
        "{said}"
    );
    let calls = home.calls();
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("pkill") || c.starts_with("launchctl")),
        "{calls:?}"
    );
}

#[test]
fn a_failed_install_says_how_codex_gets_its_model_back() {
    let home = Home::new();
    let fails = |running: bool| {
        format!("[ \"$1\" != install ] || exit 1\n[ \"$1\" != daemon ] || echo '{{\"running\":{running}}}'\n")
    };
    home.argus(&fails(false));
    let said = why(&home.run(&[]));
    assert!(
        said.contains("checkout/target/release/argus codex disconnect"),
        "{said}"
    );
    // The old one came back. It is asked for at the port where Codex asks.
    home.argus(&fails(true));
    let line = "openai_base_url = \"http://127.0.0.1:8788/v1\"";
    home.write(".codex/config.toml", &format!("{MARK}\n{line}\n"));
    let said = why(&home.run(&["--port", "8790"]));
    assert!(said.contains("not installed") && !said.contains("disconnect"), "{said}");
    assert!(home.has("argus [daemon] [status] [--json] [--port] [8788]"));
}

#[test]
fn an_old_rust_without_rustup_is_said_before_anything_is_built() {
    let home = Home::new();
    std::fs::remove_file(home.path("bin/rustup")).unwrap();
    for (rust, args, needed) in [
        ("1.90.0", vec![], Some("1.94.1")),
        ("1.95.0", vec![], None),
        // Argus.app needs a newer one.
        ("1.95.0", vec!["--desktop"], Some("1.100.1")),
    ] {
        home.program(
            "bin/rustc",
            &format!("#!/bin/sh\necho 'rustc {rust} (0000000 2026-01-01)'\n"),
        );
        let out = home.run(&args);
        match needed {
            None => assert!(out.status.success(), "{out:?}"),
            Some(needed) => {
                let said = why(&out);
                let words = format!("Rust {rust} is older than {needed}");
                assert!(said.contains(&words) && said.contains("brew upgrade rust"), "{said}");
            }
        }
    }
    let built = home.calls().iter().filter(|c| c.starts_with("cargo")).count();
    assert_eq!(built, 1, "{:?}", home.calls());
}

#[test]
fn an_app_that_cannot_be_built_leaves_the_engine_installed() {
    let home = Home::new();
    home.installed(&["--desktop"]);
    assert!(home.has("rustup [toolchain] [install] [1.100.1] [--profile] [minimal]"));
    assert!(home.path("Applications/Argus.app").is_dir());
    home.program("checkout/desktop/scripts/bundle-macos.sh", "#!/bin/sh\nexit 1\n");
    let said = why(&home.run(&["--desktop"]));
    assert!(
        said.contains("Argus itself is installed and runs: http://127.0.0.1:8787"),
        "{said}"
    );
}

#[test]
fn an_uninstall_takes_the_line_out_whatever_its_port() {
    let home = Home::new();
    home.installed(&[]);
    let out = home.run(&["--uninstall"]);
    assert!(out.status.success(), "{out:?}");
    assert!(home.has("argus [codex] [disconnect]"), "{:?}", home.calls());
    assert!(!home.path(".local/bin/argus").exists());
}

/// `--purge` deletes all that Argus kept, but no work of the person's that is nowhere else.
#[test]
fn a_purge_leaves_work_that_is_not_committed() {
    let home = Home::new();
    // The script deletes `/tmp/argus-<number of the user>`: here not that of whoever runs the tests.
    home.program("bin/id", "#!/bin/sh\necho of-a-test\n");
    let git = |dir: &str, args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=dev", "-c", "user.email=dev@example.com", "-C"])
            .arg(home.path(dir))
            .args(args)
            .env("HOME", home.dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    home.write("shop/a.txt", "one\n");
    git("shop", &["init", "-q", "-b", "main"]);
    git("shop", &["add", "-A"]);
    git("shop", &["commit", "-q", "-m", "one"]);
    let keep = || {
        home.write(".argus/usage.lbug", "x");
        home.write("Library/Caches/io.github.f8fvwgzc.argus/pictures/a.png", "x");
    };
    let purge = || {
        let out = home.run(&["--uninstall", "--purge"]);
        assert!(out.status.success(), "{out:?}");
        assert!(!home.path("Library/Caches/io.github.f8fvwgzc.argus").exists());
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    for (name, branch) in [("chat-clean", "argus/clean"), ("chat-open work", "argus/open")] {
        let at = home.path(".argus/worktrees/shop").join(name);
        git("shop", &["worktree", "add", "-q", "-b", branch, at.to_str().unwrap()]);
    }

    keep();
    home.write(".argus/worktrees/shop/chat-open work/b.txt", "two\n");
    let said = purge();
    let left: Vec<_> = std::fs::read_dir(home.path(".argus")).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(home.path(".argus/worktrees/shop/chat-open work/b.txt").exists());
    assert!(
        said.contains("Not deleted: ") && said.contains("/shop/chat-open work\n") && !said.contains("chat-clean"),
        "{said}"
    );

    // Commits on no branch are nowhere else either.
    keep();
    git(".argus/worktrees/shop/chat-open work", &["checkout", "-q", "--detach"]);
    git(".argus/worktrees/shop/chat-open work", &["add", "-A"]);
    git(".argus/worktrees/shop/chat-open work", &["commit", "-q", "-m", "two"]);
    assert!(purge().contains("/shop/chat-open work\n"));

    keep();
    git(
        ".argus/worktrees/shop/chat-open work",
        &["checkout", "-q", "-B", "argus/open"],
    );
    assert!(!purge().contains("Not deleted"));
    assert!(!home.path(".argus").exists());
}

#[test]
fn an_uninstall_says_whether_codex_has_a_model() {
    let line = "openai_base_url = \"http://127.0.0.1:8788/v1\"";
    let uninstalled = |config: String, argus: Option<&str>| {
        let home = Home::new();
        home.write(".codex/config.toml", &config);
        home.program("bin/curl", "#!/bin/sh\nexit 7\n");
        if let Some(does) = argus {
            home.program(".local/bin/argus", &format!("{NOTED}{does}"));
        }
        let out = home.run(&["--uninstall"]);
        assert!(out.status.success(), "{out:?}");
        assert!(home.has("pkill [-f] [^(argus|lge) serve]"), "{:?}", home.calls());
        let left = std::fs::read_to_string(home.path(".codex/config.toml")).unwrap();
        (left, String::from_utf8_lossy(&out.stdout).to_string())
    };
    // Without an argus, as when only lge was installed, and with one that cannot do it.
    let fails = "[ \"$1 $2\" != \"codex disconnect\" ] || exit 1\n";
    for argus in [None, Some(fails)] {
        let (left, said) = uninstalled(format!("{OLD_MARK}\n{line}\n\nmodel = \"m\"\n"), argus);
        assert_eq!(left, "model = \"m\"\n");
        assert!(said.contains("Done. ") && !said.contains("no model"), "{said}");
    }
    // The line that a person wrote stays, and nothing answers there any more.
    let (left, said) = uninstalled(format!("{line}\n"), None);
    assert_eq!(left, format!("{line}\n"));
    assert!(
        said.contains("port 8788, where nothing answers now") && !said.contains("Done. "),
        "{said}"
    );
}
