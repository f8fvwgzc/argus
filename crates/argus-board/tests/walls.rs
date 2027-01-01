//! Commands of Argus's own agent in their walls, run for real: what a test needs works, and what
//! is the user's stays closed.
#![cfg(target_os = "macos")]

mod common;

use argus_board::{Host, RanEnd, WallRun, Walls};
use common::*;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(30);

/// A computer with a home folder, a repository in it, and a copy of that where an agent works.
struct Desk {
    b: Bench,
    home: PathBuf,
    cart: PathBuf,
    copy: PathBuf,
}

impl Desk {
    fn new() -> Desk {
        let b = Bench::new();
        let home = b.host.dir.join("home");
        for (file, text) in [
            (".ssh/id_ed25519", "my-key"),
            (".cargo/credentials.toml", "my-key"),
            ("Documents/taxes.txt", "my-taxes"),
            ("Documents/cart-demo/a.sh", "echo from-a-script\n"),
            ("Documents/cart-demo/.gitignore", ".env\n"),
        ] {
            std::fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
            std::fs::write(home.join(file), text).unwrap();
        }
        let cart = home.join("Documents/cart-demo");
        git(&cart, &["init", "-q", "-b", "main"]);
        git(&cart, &["add", "."]);
        git(&cart, &["commit", "-q", "-m", "Begin"]);
        let copy = b.host.data_dir().join("worktrees/cart-demo/login");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        git(&cart, &["worktree", "add", "-q", "-b", "login", copy.to_str().unwrap()]);
        std::fs::write(b.host.data_dir().join("argus.lbug"), "my-data").unwrap();
        std::fs::write(copy.join(".env"), "KEY=my-key").unwrap();
        Desk { b, home, cart, copy }
    }

    fn walls(&self) -> Walls {
        self.walls_of(&self.copy, false)
    }

    fn walls_of(&self, copy: &Path, guest: bool) -> Walls {
        Walls::new(&*self.b.host, copy, &[], &[copy.to_path_buf()], &[], guest).unwrap()
    }

    /// The same by the agent of another person.
    fn guest(&self, copy: &Path, command: &str) -> WallRun {
        let run = self
            .walls_of(copy, true)
            .run(copy, command, LIMIT, &AtomicBool::new(false));
        run.unwrap()
    }

    fn run(&self, command: &str) -> WallRun {
        self.ends(command, LIMIT)
    }

    fn ends(&self, command: &str, limit: Duration) -> WallRun {
        let run = self.walls().run(&self.copy, command, limit, &AtomicBool::new(false));
        run.unwrap()
    }
}

/// Whether the program `id` still runs.
fn lives(id: &str) -> bool {
    let id: i32 = id.trim().parse().unwrap_or_else(|_| panic!("no id: {id:?}"));
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(id, 0) == 0 }
}

#[test]
fn what_a_test_needs_works() {
    let desk = Desk::new();
    let ran = desk.run("sh a.sh; echo made > new.txt; mkdir -p d/e; mv new.txt d/e; rm -r d/e; ls; exit 3");
    assert_eq!(
        (ran.end, ran.code, ran.left_out),
        (RanEnd::Ended, Some(3), 0),
        "{ran:?}"
    );
    assert_eq!(ran.output, "from-a-script\na.sh\nd\n");
    // Both outputs in their order, a place for temporary files, and who and where it is.
    let ran = desk.run(r#"echo one; echo two >&2; echo x > "$TMPDIR/t" && cat "$TMPDIR/t"; pwd; echo "$CI $HOME""#);
    let (copy, home) = (desk.copy.canonicalize().unwrap(), desk.home.clone());
    assert_eq!(
        ran.output,
        format!("one\ntwo\nx\n{}\n1 {}\n", copy.display(), home.display())
    );
    // Git answers about the copy, which has its data elsewhere, and about one made by a test.
    std::fs::write(desk.copy.join("a.sh"), "echo other\n").unwrap();
    let own = "cd $TMPDIR && git init -q r && cd r && git -c user.name=a -c user.email=a@b.example commit -q --allow-empty -m x && git log --format=%s";
    let ran = desk.run(&format!("git status --short; git log --format=%s; {own}"));
    assert_eq!(ran.output, " M a.sh\nBegin\nx\n");
    // A server that the command starts itself can be asked.
    let port = {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().port()
    };
    let server =
        format!("echo from-the-server | nc -l 127.0.0.1 {port} & sleep 0.3; nc -w 2 127.0.0.1 {port} < /dev/null");
    assert_eq!(desk.run(&server).output, "from-the-server\n");
}

#[test]
fn what_is_the_users_stays_closed() {
    let desk = Desk::new();
    let (home, cart) = (desk.home.display(), desk.cart.display());
    let data = desk.b.host.data_dir();
    for closed in [
        format!("cat {home}/.ssh/id_ed25519"),
        format!("cat {home}/.cargo/credentials.toml"),
        format!("cat {home}/Documents/taxes.txt"),
        format!("ls {home}/Documents"),
        format!("cat {}/argus.lbug", data.display()),
        "cat .env".to_string(),
        "cp .env other; cat other".to_string(),
        "mv .env other; cat other".to_string(),
        "ln .env other; cat other".to_string(),
        format!("ln -s {home}/.ssh/id_ed25519 key; cat key"),
        "ps -axww -o command".to_string(),
    ] {
        let ran = desk.run(&closed);
        assert!(!ran.output.contains("my-") && ran.code != Some(0), "{closed}: {ran:?}");
    }
    // Nothing is written outside, nor where the repository keeps its data.
    let outside = desk.b.host.dir.join("outside");
    for refused in [
        format!("echo x > {home}/x"),
        format!("echo x > {cart}/x"),
        format!("echo x > {cart}/.git/hooks/post-checkout"),
        format!("echo x > {}", outside.display()),
        "echo x > /private/tmp/argus-walls-test".to_string(),
        "echo 'gitdir: /x' > .git".to_string(),
        "rm .git".to_string(),
        "git -c user.name=a -c user.email=a@b.example commit --allow-empty -m x".to_string(),
        // What other agents may do here, and what is started for them.
        "mkdir -p .claude && echo '{}' > .claude/settings.json".to_string(),
        "mkdir -p src/.CLAUDE && echo '{}' > src/.CLAUDE/settings.json".to_string(),
        "mkdir made && mv made .codex".to_string(),
        "echo '{}' > .mcp.json".to_string(),
    ] {
        let ran = desk.run(&refused);
        assert!(ran.code != Some(0), "{refused}: {ran:?}");
    }
    assert!(!outside.exists() && !desk.home.join("x").exists() && !desk.cart.join("x").exists());
    assert!(!PathBuf::from("/private/tmp/argus-walls-test").exists());
}

#[test]
fn no_network_and_no_program_that_runs_already() {
    let desk = Desk::new();
    let before = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = before.local_addr().unwrap().port();
    let (six, and_six) = match TcpListener::bind("[::1]:0") {
        Ok(six) => (six.local_addr().unwrap().port(), Some(six)),
        Err(_) => (port, None),
    };
    for closed in [
        format!("echo x > /dev/tcp/127.0.0.1/{port}"),
        format!("nc -z -w 2 ::1 {six}"),
        "echo x > /dev/tcp/127.0.0.1/8787".to_string(),
        "echo x > /dev/tcp/127.0.0.1/8788".to_string(),
        // An address that is nobody's: the walls say no at once, a network would take its time.
        "echo x > /dev/tcp/192.0.2.1/80".to_string(),
        "echo x > /dev/udp/192.0.2.1/53".to_string(),
        "kill -0 $PPID".to_string(),
        "launchctl submit -l argus.walls.test -- /usr/bin/true".to_string(),
        "security list-keychains | grep keychain".to_string(),
    ] {
        let ran = desk.ends(&closed, Duration::from_secs(5));
        assert!(ran.end == RanEnd::Ended && ran.code != Some(0), "{closed}: {ran:?}");
    }
    before.set_nonblocking(true).unwrap();
    assert!(before.accept().is_err());
    drop(and_six);
}

#[test]
fn nothing_goes_on_when_a_command_is_over() {
    let desk = Desk::new();
    let (began, leaves) = (Instant::now(), "sleep 60 & echo $!; perl -e 'use POSIX; fork and exit; setsid; $| = 1; print qq($$\\n); exec q(sleep), 60' ; sleep 0.3");
    let ran = desk.run(leaves);
    let ids: Vec<&str> = ran.output.lines().collect();
    assert!(ids.len() == 2 && began.elapsed() < Duration::from_secs(10), "{ran:?}");
    until("both are gone", || (!ids.iter().any(|id| lives(id))).then_some(()));
    // One that takes too long, also when it does not want to end.
    let ran = desk.ends(
        "trap '' TERM; echo begun; while :; do sleep 0.1; done",
        Duration::from_millis(600),
    );
    assert_eq!(
        (ran.end, ran.code, ran.output.as_str()),
        (RanEnd::TimedOut, None, "begun\n")
    );
    // And one that the user stops.
    let stop = AtomicBool::new(false);
    let ran = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::SeqCst);
        });
        desk.walls().run(&desk.copy, "sleep 60", LIMIT, &stop).unwrap()
    });
    assert!(
        ran.end == RanEnd::Stopped && ran.took < Duration::from_secs(5),
        "{ran:?}"
    );
}

#[test]
fn a_long_output_keeps_its_beginning_and_its_end() {
    let desk = Desk::new();
    let ran = desk.run("echo first; yes 0123456789 | head -c 9000000; echo; echo last");
    assert_eq!((ran.end, ran.code), (RanEnd::Ended, Some(0)));
    assert!(ran.output.starts_with("first\n0123") && ran.output.ends_with("\nlast\n"));
    assert!(
        ran.left_out > 6_000_000 && ran.output.len() < 3 << 20,
        "{}",
        ran.left_out
    );
    assert!(ran
        .output
        .contains(&format!("\n[… {} bytes left out …]\n", ran.left_out)));
}

#[test]
fn what_tools_keep_stays_for_the_next_command() {
    let desk = Desk::new();
    desk.run(r#"mkdir -p "$npm_config_cache" && echo kept > "$npm_config_cache/a""#);
    assert_eq!(
        desk.run(r#"cat "$npm_config_cache/a"; ls "$TMPDIR" | grep -v xcrun"#)
            .output,
        "kept\n"
    );
}

/// The next command and Argus itself look for these folders by their paths.
#[test]
fn no_command_puts_a_link_in_the_place_of_a_folder() {
    let desk = Desk::new();
    let tries = "C=$(dirname \"$GOCACHE\"); W=$PWD; echo \"$C\"; \
                 for f in \"$C\" \"$TMPDIR\" \"$W\"; do \
                 for to in \"$C/x\" \"$TMPDIR/x\" \"$W/x\" \"$f-x\"; do mv \"$f\" \"$to\" && ln -s \"$HOME\" \"$f\"; done; \
                 rmdir \"$f\"; rm -rf \"$f\"; ln -s \"$HOME\" \"$f\"; done 2>/dev/null";
    let ran = desk.run(tries);
    let cache = PathBuf::from(ran.output.trim());
    let is_folder = |at: &Path| std::fs::symlink_metadata(at).is_ok_and(|there| there.is_dir());
    assert!(is_folder(&cache) && is_folder(&desk.copy), "{ran:?}");
    let reads = "C=$(dirname \"$GOCACHE\"); cat \"$C/Documents/taxes.txt\" \"$HOME/Documents/taxes.txt\"; ls \"$C\"";
    assert!(!desk.run(reads).output.contains("my-taxes"));
    // One that is there already, whoever made it.
    std::fs::remove_dir_all(&cache).unwrap();
    std::os::unix::fs::symlink(&desk.home, &cache).unwrap();
    let ran = desk.run(reads);
    assert!(
        is_folder(&cache) && !ran.output.contains("my-taxes") && !ran.output.contains("Documents\n"),
        "{ran:?}"
    );
    assert!(desk.home.join("Documents/taxes.txt").exists());
}

/// The names of files that stay closed in the copy, in the other folders a command writes in.
#[test]
fn what_is_closed_by_its_name_stays_closed_when_its_folder_moves() {
    let desk = Desk::new();
    std::fs::create_dir_all(desk.copy.join("apps/web")).unwrap();
    std::fs::write(desk.copy.join("apps/web/.env"), "KEY=my-key").unwrap();
    let ran = desk.run(
        "C=$(dirname \"$GOCACHE\"); mv apps/web \"$TMPDIR/web\"; cat \"$TMPDIR/web/.env\"; \
         mv \"$TMPDIR/web\" \"$C/web\"; cat \"$C/web/.env\" apps/web/.env",
    );
    assert!(!ran.output.contains("my-key"), "{ran:?}");
    let ran = desk.run("echo made-here > \"$TMPDIR/server.key\"; cat \"$TMPDIR/server.key\"");
    assert_eq!(ran.output, "made-here\n", "a test makes a certificate");
    for name in [".claude", ".Codex", ".mcp.json", ".mcp.j\u{17f}on"] {
        let ran = desk.run(&format!(
            "C=$(dirname \"$GOCACHE\"); for at in \"$TMPDIR\" \"$C\" .; do mkdir -p \"$at/new\"; \
             echo mine > \"$at/new/{name}\"; mkdir \"$at/new/{name}\"; mv \"$at/new\" ./moved; done; find . \"$C\""
        ));
        let has = |name: &str| ran.output.lines().any(|line| line.ends_with(&format!("/{name}")));
        assert!(has("moved") && !has(name), "{name}: {ran:?}");
        std::fs::remove_dir_all(desk.copy.join("moved")).unwrap();
    }
}

/// Git keeps more than the files that an agent of another person may read.
#[test]
fn a_guest_reads_its_copy_and_not_the_repository() {
    let desk = Desk::new();
    let reads = "git show HEAD:a.sh; cat \"$(sed 's/gitdir: //' .git)/../../config\"; cat .gitignore";
    let own = desk.run(reads).output;
    assert!(own.contains("from-a-script") && own.contains("[core]"), "{own}");
    let guest = desk.guest(&desk.copy, reads).output;
    assert!(
        !guest.contains("from-a-script") && !guest.contains("[core]") && guest.ends_with(".env\n"),
        "{guest}"
    );
    // The same for one that is not in the home folder.
    let shop = desk.b.host.dir.join("srv/shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("price.txt"), "the-price").unwrap();
    git(&shop, &["init", "-q", "-b", "main"]);
    git(&shop, &["add", "."]);
    git(&shop, &["commit", "-q", "-m", "Begin"]);
    std::fs::write(shop.join("notes.txt"), "my-notes").unwrap();
    let copy = desk.b.host.data_dir().join("worktrees/shop/price");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    git(&shop, &["worktree", "add", "-q", "-b", "price", copy.to_str().unwrap()]);
    let reads = format!(
        "git show HEAD:price.txt; cat \"{0}/notes.txt\" \"{0}/.git/config\"; echo and; cat price.txt",
        shop.display()
    );
    let guest = desk.guest(&copy, &reads).output;
    assert!(
        guest.ends_with("and\nthe-price") && guest.matches("the-price").count() == 1,
        "{guest}"
    );
    assert!(!guest.contains("my-notes") && !guest.contains("[core]"), "{guest}");
}

/// Not a test: a program of the user for the one below.
#[test]
#[ignore = "another test starts it"]
fn a_program_of_the_user() {
    std::thread::sleep(Duration::from_secs(20));
}

/// What other programs were started with, and what somebody types into a terminal.
#[test]
#[cfg(target_os = "macos")]
fn no_command_sees_into_the_users_programs() {
    let desk = Desk::new();
    let mut theirs = std::process::Command::new(std::env::current_exe().unwrap());
    theirs.args(["--ignored", "--exact", "a_program_of_the_user"]);
    theirs
        .env("THEIR_TOKEN", "my-token")
        .stdout(std::process::Stdio::null());
    let mut theirs = theirs.spawn().unwrap();
    let asks = format!(
        "perl -e 'my $b = qq(\\0) x 200000; my $l = pack(q(Q), 200000); my $m = pack(q(i3), 1, 49, {}); \
         syscall(202, $m, 3, $b, $l, 0, 0); print $b' | tr -s '\\0' '\\n'",
        theirs.id()
    );
    let seen = until("it is seen without walls", || {
        let said = std::process::Command::new("/bin/bash")
            .args(["-c", &asks])
            .output()
            .unwrap();
        String::from_utf8_lossy(&said.stdout)
            .contains("my-token")
            .then_some(true)
    });
    let ran = desk.run(&asks);
    theirs.kill().unwrap();
    theirs.wait().unwrap();
    assert!(seen && !ran.output.contains("my-token"), "{ran:?}");

    let (mut typed, mut shown) = (0, 0);
    let (name, settings, size) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: both numbers are live, and nothing else is asked for.
    let made = unsafe { libc::openpty(&mut typed, &mut shown, name, settings, size) };
    assert_eq!(made, 0);
    // SAFETY: the name ends with NUL, and nobody else asks for one in this test.
    let name = unsafe { std::ffi::CStr::from_ptr(libc::ttyname(shown)) }
        .to_string_lossy()
        .into_owned();
    let opens = format!("(exec 3<\"{name}\") && echo reads; (exec 3>\"{name}\") && echo writes");
    let outside = std::process::Command::new("/bin/bash")
        .args(["-c", &opens])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&outside.stdout), "reads\nwrites\n");
    let ran = desk.run(&opens);
    assert!(
        !ran.output.contains("reads\n") && !ran.output.contains("writes\n"),
        "{ran:?}"
    );
}

/// A service that listens for every address leaves room for one that listens for this one alone.
#[test]
fn no_command_answers_in_the_place_of_a_service() {
    let desk = Desk::new();
    let service = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = service.local_addr().unwrap().port();
    let listens = |port: u16| {
        format!(
            "perl -MIO::Socket::INET -e 'my $s = IO::Socket::INET->new(Listen => 1, ReuseAddr => 1, \
             LocalAddr => q(127.0.0.1), LocalPort => {port}); print $s ? q(listens) : qq(no: $!)'"
        )
    };
    assert_eq!(desk.run(&listens(port)).output, "no: Operation not permitted");
    assert_eq!(desk.run(&listens(0)).output, "listens");
}

/// Two ways to be somewhere else when a command is ended.
#[test]
fn a_command_that_hides_is_ended_too() {
    let desk = Desk::new();
    // Into the group of a program that it started, so that nobody is left in its own.
    let hides = "exec perl -e '$| = 1; my $c = fork; if (!$c) { setpgrp(0, 0); sleep 60; exit } \
                 select(undef, undef, undef, 0.3); setpgrp(0, $c); print qq($$\\n$c\\n); sleep 60'";
    let began = Instant::now();
    let ran = desk.ends(hides, Duration::from_millis(1_500));
    let ids: Vec<&str> = ran.output.lines().collect();
    assert!(ran.end == RanEnd::TimedOut && ids.len() == 2, "{ran:?}");
    assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
    until("both are gone", || (!ids.iter().any(|id| lives(id))).then_some(()));
    // One that starts the next and ends, again and again. It gives up by itself when this test
    // does not hold.
    let runs_away = "perl -e 'my $end = time + 15; for (;;) { my $c = fork; exit if $c || time > $end; \
                     open(my $f, q(>>), q(steps)); print $f q(x) }' & sleep 0.3";
    desk.run(runs_away);
    let steps = || std::fs::metadata(desk.copy.join("steps")).unwrap().len();
    let after = steps();
    std::thread::sleep(Duration::from_millis(300));
    assert!(after > 0 && steps() == after, "{after} and then {}", steps());
}

/// Nobody ends them once Argus is gone, and a program can refuse to end when it is asked.
#[test]
fn the_commands_end_with_argus() {
    let desk = Desk::new();
    let (walls, stop) = (desk.walls(), AtomicBool::new(false));
    let id = desk.copy.join("id");
    std::thread::scope(|scope| {
        let stays = "trap '' TERM; echo $$ > id.new; mv id.new id; while :; do sleep 0.1; done";
        let ran = scope.spawn(|| walls.run(&desk.copy, stays, LIMIT, &stop));
        let id = until("it runs", || std::fs::read_to_string(&id).ok());
        argus_board::end_commands(&desk.b.host.data_dir());
        until("it is gone", || (!lives(&id)).then_some(()));
        let ran = ran.join().unwrap().unwrap();
        assert!(ran.took < LIMIT && ran.code.is_none(), "{ran:?}");
    });
    let refused = walls.run(&desk.copy, "echo more", LIMIT, &stop).unwrap_err();
    assert_eq!(refused, "Argus is closing.");
    // And with the next start commands run again.
    argus_board::Board::clear_visits(&desk.b.host.data_dir());
    assert_eq!(desk.run("echo more").output, "more\n");
}
