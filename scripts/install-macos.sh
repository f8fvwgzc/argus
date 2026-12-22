#!/usr/bin/env bash
# Install Argus on macOS: build it, put it on PATH, start the daemon, and
# optionally connect Codex, start Argus at login and install the desktop app.
# Safe to run again, and over an install from before the rename (lge): its
# daemon is stopped, its LaunchAgent removed, and ~/.lge moved to ~/.argus (a
# link stays at ~/.lge).
#
#   scripts/install-macos.sh                      build, install, start
#   scripts/install-macos.sh --connect-codex      also point Codex at Argus
#   scripts/install-macos.sh --autostart          also start Argus at login
#   scripts/install-macos.sh --desktop            also build Argus.app into ~/Applications
#   scripts/install-macos.sh --uninstall          undo everything (keeps ~/.argus)
#
# Options:
#   --port N          port of the daemon (default 8787)
#   --workspace DIR   only folders under DIR may be indexed (repeatable; default: any folder)
#   --force           replace an openai_base_url that points somewhere else
#   --purge           with --uninstall: also delete ~/.argus and ~/.lge (graphs, usage log)
#                     and the outputs of commands that argus wrap kept
#
# A LaunchAgent installed earlier (--autostart) is kept, with this run's port.
# The checkout this runs from is recorded, so `argus update` can build the next release here.
set -euo pipefail

PORT=8787
WORKSPACES=()
CONNECT=0
AUTOSTART=0
DESKTOP=0
UNINSTALL=0
FORCE=0
PURGE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --port) PORT="$2"; shift 2 ;;
    --workspace) WORKSPACES+=("$2"); shift 2 ;;
    --connect-codex) CONNECT=1; shift ;;
    --autostart) AUTOSTART=1; shift ;;
    --desktop) DESKTOP=1; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    --force) FORCE=1; shift ;;
    --purge) PURGE=1; shift ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done

REPO="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="$HOME/.local/bin"
BIN="$BIN_DIR/argus"
# The name before 0.1.0: a link to argus, so old scripts and MCP registrations keep working.
OLD_BIN="$BIN_DIR/lge"
DATA="$HOME/.argus"
OLD_DATA="$HOME/.lge"
CODEX_CONFIG="${CODEX_HOME:-$HOME/.codex}/config.toml"
CODEX_HOOKS="${CODEX_HOME:-$HOME/.codex}/hooks.json"
BACKUP="$CODEX_CONFIG.before-argus"
# Written by installs before the rename; it holds the config from before any proxy, so it is kept.
OLD_BACKUP="$CODEX_CONFIG.before-lge"
LABEL="io.github.f8fvwgzc.argus.daemon"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
OLD_LABEL="dev.lge.daemon"
OLD_PLIST="$HOME/Library/LaunchAgents/$OLD_LABEL.plist"
URL="http://127.0.0.1:$PORT"
MARK="# Model requests go through the local Argus proxy. Remove this line to stop."
OLD_MARK="# Model requests go through the local lge proxy. Remove this line to stop."
# Under the marker, the line `argus codex connect --force` replaced; disconnecting puts it back.
REPLACED="# Argus replaced: "
APPS="$HOME/Applications"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# The backup of the Codex config to mention or keep: the one from before lge when it exists.
backup_in_use() {
  if [ -f "$OLD_BACKUP" ]; then echo "$OLD_BACKUP"; else echo "$BACKUP"; fi
}

# Whether the installed argus has the control commands (`argus daemon`, `argus codex`): an
# install from before 0.1.0 does not.
has_control() {
  [ -x "$BIN" ] && "$BIN" codex --help >/dev/null 2>&1
}

stop_daemon() {
  for label in "$LABEL" "$OLD_LABEL"; do
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
  done
  pkill -f "$BIN serve" 2>/dev/null || true
  pkill -f "$OLD_BIN serve" 2>/dev/null || true
  pkill -f "target/release/argus serve" 2>/dev/null || true
  pkill -f "target/release/lge serve" 2>/dev/null || true
  # Wait until they are gone: the data folder moves only when no process has it open.
  for _ in $(seq 1 20); do
    pgrep -f "(argus|lge) serve" >/dev/null 2>&1 || break
    sleep 0.25
  done
}

# The LaunchAgent of an install from before the rename.
remove_old_agent() {
  if [ -f "$OLD_PLIST" ]; then
    say "Removing the old LaunchAgent ($OLD_LABEL)"
    launchctl bootout "gui/$(id -u)/$OLD_LABEL" 2>/dev/null || true
    rm -f "$OLD_PLIST"
  fi
}

# For an installed argus from before 0.1.0, which has no `argus codex disconnect`, or when it
# fails. Removes only the lines Argus writes (under either name): the marker, Argus's line and
# the blank line after them; or the marker, the line `connect --force` replaced, kept in a
# comment, and Argus's line, which give that line back. Everything else stays byte for byte.
remove_codex_line() {
  [ -f "$CODEX_CONFIG" ] || return 0
  /usr/bin/python3 - "$CODEX_CONFIG" "$MARK" "$OLD_MARK" "$REPLACED" <<'PY'
import sys
path, marks, kept = sys.argv[1], set(sys.argv[2:4]), sys.argv[4]
with open(path, encoding="utf-8", newline="") as f:
    text = f.read()
bom = "\ufeff" if text.startswith("\ufeff") else ""
lines = text[len(bom):].splitlines(keepends=True)
def bare(line):
    return line.rstrip("\r\n")
def argus(line):
    return line.startswith("openai_base_url") and "127.0.0.1" in line
out, i = [], 0
while i < len(lines):
    line = lines[i]
    i += 1
    if bare(line) not in marks:
        out.append(line)
        continue
    after = lines[i:i + 2]
    if len(after) == 2 and bare(after[0]).startswith(kept) and argus(after[1]):
        old = bare(after[0])[len(kept):]
        if old.lstrip().lstrip("\"'").startswith("openai_base_url"):
            out.append(old + after[1][len(bare(after[1])):])
        i += 2
    elif after and argus(after[0]):
        i += 1
        if i < len(lines) and lines[i].strip() == "":
            i += 1
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(bom + "".join(out))
PY
}

# ---- uninstall ----------------------------------------------------------------
if [ "$UNINSTALL" = 1 ]; then
  say "Stopping Argus"
  stop_daemon
  rm -f "$PLIST"
  remove_old_agent
  say "Removing the Argus line from $CODEX_CONFIG"
  if has_control; then
    # With a config.toml that cannot be read, the hook in hooks.json still goes. The first line
    # says what was done, and which hooks of the person's Codex wants to have trusted again.
    if SAID="$("$BIN" codex disconnect --port "$PORT")"; then
      echo "    ${SAID%%$'\n'*}"
    else
      remove_codex_line
      "$BIN" codex wrap off >/dev/null 2>&1 || true
    fi
  else
    remove_codex_line
  fi
  # The binary goes away: a registration by command (`argus init --register`) would break too.
  if command -v codex >/dev/null 2>&1; then
    codex mcp remove local_graph >/dev/null 2>&1 || true
  fi
  rm -f "$BIN"
  # The old name: the link this script makes, or the binary of an install before the rename.
  rm -f "$OLD_BIN"
  if [ "$PURGE" = 1 ]; then
    say "Deleting $DATA and $OLD_DATA"
    rm -rf "$DATA"
    rm -rf "$OLD_DATA"
    rm -rf "/tmp/argus-$(id -u)" "${TMPDIR:-/tmp}/argus-$(id -u)"
  fi
  if grep -Eq "argus[\"'\\\\]* hook codex" "$CODEX_HOOKS" 2>/dev/null; then
    say "Codex no longer sends its requests through Argus, but Argus's hook is still in its hooks"
    echo "    $CODEX_HOOKS could not be changed. Take out the entry that runs \"argus hook codex\" yourself; without Argus it does nothing."
  else
    say "Done. Codex no longer sends its requests through Argus."
  fi
  KEPT="$(backup_in_use)"
  [ -f "$KEPT" ] && echo "    Your config from before Argus is still at $KEPT"
  [ -d "$APPS/Argus.app" ] && echo "    The desktop app stays at $APPS/Argus.app; move it to the Trash to remove it"
  exit 0
fi

# ---- prerequisites --------------------------------------------------------------
[ "$(uname -s)" = "Darwin" ] || fail "this script is for macOS; on Linux use Docker (see README)"

if ! xcode-select -p >/dev/null 2>&1; then
  fail "the Xcode Command Line Tools are missing. Run:  xcode-select --install  and run this script again"
fi

if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null 2>&1; then
  say "Installing Rust with rustup (https://rustup.rs)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  export PATH="$HOME/.cargo/bin:$PATH"
fi
RUST_VERSION="$(rustc --version | awk '{print $2}')"
if [ "$(printf '%s\n1.94.1\n' "$RUST_VERSION" | sort -V | head -1)" != "1.94.1" ]; then
  say "Rust $RUST_VERSION is older than 1.94.1; updating"
  rustup update stable
fi

# LadybugDB links against OpenSSL. Homebrew keeps OpenSSL 3 outside the default
# search paths, so the build is told where it is.
if [ -z "${OPENSSL_DIR:-}" ]; then
  if command -v brew >/dev/null 2>&1; then
    if ! brew --prefix --installed openssl@3 >/dev/null 2>&1; then
      say "Installing OpenSSL 3 with Homebrew"
      brew install openssl@3
    fi
    OPENSSL_DIR="$(brew --prefix openssl@3)"
    export OPENSSL_DIR
  else
    fail "OpenSSL 3 is needed. Install Homebrew (https://brew.sh) and run this script again, or set OPENSSL_DIR"
  fi
fi

# ---- build and install ------------------------------------------------------------
say "Building Argus (the first build takes a few minutes)"
(cd "$REPO" && cargo build --release -p argus-cli)
mkdir -p "$BIN_DIR"
stop_daemon
remove_old_agent
# Copy to a new file and rename it into place. Copying over the old binary keeps
# its inode, and macOS on Apple Silicon then checks the new code against the old
# file's cached signature and kills it on start ("Killed: 9").
cp "$REPO/target/release/argus" "$BIN.new"
codesign --force --sign - "$BIN.new" 2>/dev/null || true
mv -f "$BIN.new" "$BIN"
# The old name, as a link. The binary an install before the rename put there is kept beside it,
# to go back to:  argus daemon stop; mv -f ~/.local/bin/lge.prev ~/.local/bin/lge; lge serve
if [ -f "$OLD_BIN" ] && [ ! -L "$OLD_BIN" ]; then
  mv -f "$OLD_BIN" "$OLD_BIN.prev"
fi
ln -sfn argus "$OLD_BIN"
say "Installed $BIN (and $OLD_BIN, a link to it)"
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "    $BIN_DIR is not on your PATH. Add this to ~/.zshrc:  export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
esac

# ---- the data folder ------------------------------------------------------------------
# Before anything is written to ~/.argus: move ~/.lge there (one rename, then a link at
# ~/.lge). Refused while a process still has files there open; then ~/.lge stays in use.
if [ -d "$OLD_DATA" ] && [ ! -L "$OLD_DATA" ]; then
  say "Moving $OLD_DATA to $DATA"
  "$BIN" migrate --port "$PORT" || echo "    $OLD_DATA stays where it is and is used; run  argus migrate  later"
fi
# Where the daemon will read its data (as `argus serve` decides): ~/.lge while it is still a
# folder of its own and ~/.argus holds no daemon data.
if [ -d "$OLD_DATA" ] && [ ! -L "$OLD_DATA" ] \
  && [ ! -f "$DATA/daemon.json" ] && [ ! -e "$DATA/usage.lbug" ] && [ ! -d "$DATA/graphs" ]; then
  DATA="$OLD_DATA"
fi
mkdir -p "$DATA"
# The checkout this was built from: `argus update` builds the next release here when no
# prebuilt one fits.
printf '%s\n' "$REPO" > "$DATA/source_dir"

say "Installing the full-text search extension (needs network once)"
"$BIN" --db "$DATA/setup/graph.lbug" setup || echo "    skipped: search falls back to substring matching"

# ---- start the daemon ---------------------------------------------------------------
# `argus daemon` waits until the daemon answers, and says why when it does not (a port in use
# by another program, such as Headroom: run again with --port 8788).
DAEMON_ARGS=(--port "$PORT")
for dir in ${WORKSPACES[@]+"${WORKSPACES[@]}"}; do DAEMON_ARGS+=(--workspace "$dir"); done

if [ "$AUTOSTART" = 1 ] || [ -f "$PLIST" ]; then
  say "Starting Argus at login ($PLIST)"
  "$BIN" daemon install "${DAEMON_ARGS[@]}" || fail "Argus did not start; see $DATA/serve.log"
else
  say "Starting Argus in the background (it stops at logout; use --autostart to keep it)"
  # restart, not start: a daemon the stop above did not catch (another copy) is replaced.
  "$BIN" daemon restart "${DAEMON_ARGS[@]}" || fail "Argus did not start; see $DATA/serve.log"
fi
curl -s -m 2 "$URL/health" | grep -q '"ok":true' || fail "Argus did not start; see $DATA/serve.log"
say "Argus is running: $URL"

# ---- connect Codex --------------------------------------------------------------------
if [ "$CONNECT" = 1 ]; then
  # Writes the marker comment and openai_base_url at the top of the file (with --force, where
  # the replaced line was, kept in a comment that disconnect turns back into the line), after a
  # one-time backup (a backup from before the rename is kept and used), and registers the graph
  # tools with `codex mcp add`. Refuses another address without --force. When another provider
  # or a company setting decides where Codex's requests go, the line would have no effect: it
  # refuses, says why, and the rest of the install goes on.
  CODEX_ARGS=(--port "$PORT")
  [ "$FORCE" = 1 ] && CODEX_ARGS+=(--force)
  if ! "$BIN" codex connect "${CODEX_ARGS[@]}"; then
    CODEX_STATE="$("$BIN" codex status --port "$PORT" --json 2>/dev/null || true)"
    case "$CODEX_STATE" in
      *'"blocked":'*) say "Codex was not connected: its own settings send its requests elsewhere (see above). The rest of the install goes on." ;;
      *) fail "Codex was not connected; the reason is above" ;;
    esac
  fi
fi

# ---- the desktop app --------------------------------------------------------------------
if [ "$DESKTOP" = 1 ]; then
  [ -f "$REPO/desktop/scripts/bundle-macos.sh" ] || fail "no desktop/ folder in $REPO"
  # desktop/ pins its own Rust (rust-toolchain.toml); install it before the build needs it.
  TOOLCHAIN="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$REPO/desktop/rust-toolchain.toml" 2>/dev/null | head -1)"
  if [ -n "$TOOLCHAIN" ] && command -v rustup >/dev/null 2>&1; then
    rustup toolchain install "$TOOLCHAIN" --profile minimal
  fi
  say "Building the desktop app (desktop/, release; the first build takes a while)"
  bash "$REPO/desktop/scripts/bundle-macos.sh"
  mkdir -p "$APPS"
  # Staged beside the old bundle and swapped in: never copied over a signed one in place.
  rm -rf "$APPS/Argus.app.new"
  ditto "$REPO/desktop/dist/Argus.app" "$APPS/Argus.app.new"
  rm -rf "$APPS/Argus.app"
  mv "$APPS/Argus.app.new" "$APPS/Argus.app"
  say "Installed $APPS/Argus.app"
  if pgrep -f "Argus.app/Contents/MacOS/Argus" >/dev/null 2>&1; then
    echo "    Argus.app is running: quit it from its menu-bar icon and open it again to use the new one"
  else
    echo "    Open it with:  open \"$APPS/Argus.app\""
  fi
fi

cat <<EOF

Next:
  1. Open $URL  ->  add the folders of your projects (or just start Codex in a git repository).
  2. Use Codex as usual. Each session's input, cached, output and reasoning tokens show on the page.
  3. Log of every model request: $DATA/serve.log
  4. From the command line: argus daemon status, argus codex status, argus update check

Undo everything:  $REPO/scripts/install-macos.sh --uninstall
EOF
