# Argus.app

The native macOS app for the local Argus proxy: a menu-bar status item with a Toolbox-style
panel, and a main window with everything the web page at the daemon's address shows (numbers,
sessions, rules, savings, cache, folders, replay, prompts, settings), plus the chats with Codex,
the views of each project, the issue board and the code reviews. It is written in Rust with [GPUI](https://www.gpui.rs) and gpui-component. The design is in
[DESIGN.md](DESIGN.md); the user guide is [docs/DESKTOP.md](../docs/DESKTOP.md).

This folder is its own Cargo workspace pinned to Rust 1.100.1 (`rust-toolchain.toml`), so the
~420 GPUI crates never enter the root build.

## Build and run

```sh
cd desktop
cargo build                      # debug build
cargo run                        # menu-bar item + main window, talks to http://127.0.0.1:8787
cargo test                       # unit tests (temp dirs only, no network but 127.0.0.1:9)
cargo clippy --all-targets -- -D warnings
scripts/bundle-macos.sh          # release build -> dist/Argus.app (ad-hoc signed)
```

Useful environment variables while developing:

| Variable | Effect |
|---|---|
| `ARGUS_DAEMON=http://127.0.0.1:8890` | talk to another daemon (loopback addresses only) |
| `ARGUS_NO_WINDOW=1` | start in the menu bar only |
| `ARGUS_PANEL=menu` | a left click on the status item opens the menu instead of the panel |
| `ARGUS_DESKTOP_SELFTEST=panel` | click the status item after 3 s and log where the panel opened |
| `ARGUS_LOG=debug` | log every poll and command on stderr |
| `ARGUS_DESKTOP_FIXTURES=1` | debug builds only: answer every Projects call from `fixtures/projects/*.json` (another folder with `ARGUS_DESKTOP_FIXTURES_DIR`); release builds ignore it |
| `ARGUS_DESKTOP_SELFTEST=projects` | open the most recent project and walk its views, one log line per view |
| `ARGUS_DESKTOP_SELFTEST=replay` | run one replay after 2 s (refused against the default daemon on 8787) |

Run a development copy with a temporary `HOME` so it never touches your preferences:
`cargo build && HOME=$(mktemp -d) target/debug/argus-desktop`.

## Architecture

0. `main.rs` only calls `argus_desktop::app::run()`; `lib.rs` declares the modules; `log.rs` prints counts and timings to stderr.
1. `app.rs` starts gpui as a menu-bar (Accessory) app with `QuitMode::Explicit`; opening the main window switches to Regular, closing it switches back.
2. `tray.rs` owns the `NSStatusItem` (objc2). AppKit callbacks only send a `TrayCommand` into a channel; a gpui task applies it.
3. `panel.rs` is a 360 px `WindowKind::PopUp` placed under the status item; it closes when it loses focus.
4. `state.rs` holds `AppState`: status every 3 s (always), projects every 5 s while the window is visible, last good snapshot, selection, seen-marks, prefs in `~/.argus/desktop.json`.
5. Polls and every API call run on the background executor; a poll whose bytes did not change does not re-render anything.
6. `api/` is a blocking `ureq` client for `127.0.0.1` only: `/health` decides the prefix (`/argus/api`, or `/lge/api` for older daemons); every field of every type has a default.
7. `cli.rs` runs the `argus` CLI by absolute path with `--json` for start/stop, Codex and updates; the app never edits launchd or Codex files itself.
8. `ui/shell.rs` is the window: `ui/sidebar.rs`, the list column and the page, and the message card; `ui/parts.rs` has the parts every page is built of, `ui/search.rs` the ⌘K panel; each section is a view entity created on first use (pattern in `ui/mod.rs`).
9. `ui/widgets.rs` has the shared pieces and the web page's formatters, ported with the same output.
10. The app never opens a LadybugDB file: all data comes from the daemon over HTTP.
11. `ui/chat.rs` draws every conversation (Codex sessions, issues, reviews); `ui/board/` and `ui/reviewer/` are the issue board and the code review agent's pages.
12. `ui/chats/` is the Chat page: `data.rs` asks the daemon, `follow.rs` keeps the open chat up to date, `question.rs` is the card for what Codex asks, `start.rs` begins a new chat. The contract with the daemon is section 14 of DESIGN.md.
13. `ui/projects/` holds the project views; `data.rs` fetches the selected project once for all of them, `fixtures.rs` is the debug-only fixture switch.
