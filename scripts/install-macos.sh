#!/usr/bin/env bash
# Install Argus on macOS: build it, put it on PATH, start the daemon, and
# optionally connect Codex, start Argus at login and install the desktop app.
# Safe to run again, and over an install from before the rename (lge). The
# argus that was built does the exchange (`argus install`): it runs once before
# the old one is stopped, keeps its port, its folders and its start at login,
# moves ~/.lge to ~/.argus (a link stays at ~/.lge), and brings the old one
# back when it does not start itself.
#
#   scripts/install-macos.sh                      build, install, start
#   scripts/install-macos.sh --connect-codex      also point Codex at Argus
#   scripts/install-macos.sh --autostart          also start Argus at login
#   scripts/install-macos.sh --desktop            also build Argus.app into ~/Applications
#   scripts/install-macos.sh --uninstall          undo everything (keeps ~/.argus)
#
# Options:
#   --port N          port of the daemon (default: the one in Codex's config or of the daemon's
#                     last start, else 8787)
#   --workspace DIR   only folders under DIR may be indexed (repeatable; default: those of the
#                     running daemon or of its start at login, at first any folder;
#                     --workspace / allows any again)
#   --force           replace an openai_base_url that points somewhere else
#   --purge           with --uninstall: also delete ~/.argus and ~/.lge (graphs, usage log, issues,
#                     reviews and workspaces, the worktrees of chats and issues and the copies of
#                     workspace branches), the outputs of commands that Argus kept and the pictures
#                     pasted into chats. Worktrees and copies with work that is not committed stay,
#                     and the script names them
#
# A LaunchAgent installed earlier (--autostart), lge's too, is kept, with this run's port.
# To go back to lge:  argus daemon uninstall; argus daemon stop
#   mv ~/.lge/graphs ~/.lge/graphs.argus    # lge cannot read them; keep them, they hold stored facts
#   mv -f ~/.local/bin/lge.prev ~/.local/bin/lge; lge serve --port N [--workspace DIR]
# The checkout this runs from is recorded, so `argus update` can build the next release here.
set -euo pipefail

PORT=""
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
    -h|--help) sed -n '2,/^set /p' "$0" | sed '$d'; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done
case "$PORT" in
  *[!0-9]*) echo "--port needs a number: $PORT" >&2; exit 2 ;;
esac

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
MARK="# Model requests go through the local Argus proxy. Remove this line to stop."
OLD_MARK="# Model requests go through the local lge proxy. Remove this line to stop."
# Under the marker, the line `argus codex connect --force` replaced; disconnecting puts it back.
REPLACED="# Argus replaced: "
APPS="$HOME/Applications"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# Whether version $1 is before version $2.
older() {
  [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -1)" != "$2" ]
}

# What the daemon on a port says about itself. Argus answers at lge's address too; lge would pass
# one that it does not know on to OpenAI. Never through a company's proxy.
status_on() {
  curl -sf -m 10 --noproxy '*' "http://127.0.0.1:$1/lge/api/status" 2>/dev/null
}

# The port of this Mac that Codex's config names: "ours 8787" in the line under Argus's or lge's
# comment, "theirs 8787" in one that a person wrote.
line_of_codex() {
  [ -f "$CODEX_CONFIG" ] || return 0
  # Byte by byte: in Terminal's locale awk would not find the byte order mark.
  LC_ALL=C awk -v mark="$MARK" -v old="$OLD_MARK" -v replaced="$REPLACED" '
    NR == 1 { sub(/^\357\273\277/, "") }
    { sub(/\r$/, "") }
    /^[ \t]*\[/ { exit }
    /^[ \t]*openai_base_url[ \t]*=/ && match($0, /:\/\/(127\.0\.0\.1|localhost):[0-9]+/) {
      port = substr($0, RSTART, RLENGTH); sub(/.*:/, "", port)
      print (ours ? "ours" : "theirs"), port; exit
    }
    $0 == mark || $0 == old { ours = 1; next }
    index($0, replaced) != 1 { ours = 0 }' "$CODEX_CONFIG"
}

# Whether no program listens on a port (curl's exit code 7). One that does may not speak HTTP.
nobody_on() {
  local code=0
  curl -s -o /dev/null -m 5 --noproxy '*' "http://127.0.0.1:$1/" || code=$?
  [ "$code" = 7 ]
}

# The daemon's port in Codex's config: in Argus's own line, or in one that a person wrote, when
# Argus or lge answers there (it could be another proxy).
port_of_codex() {
  local line
  line="$(line_of_codex)"
  case "$line" in
    "ours "*) echo "${line#* }" ;;
    "theirs "*) if status_on "${line#* }" | grep '"upstream_chatgpt"' >/dev/null; then echo "${line#* }"; fi ;;
  esac
}

# Codex has no model when the daemon starts on another port than the one in its config. Without
# such a line, `argus` itself knows where the daemon ran last.
CODEX_PORT="$(port_of_codex)"
[ -n "$PORT" ] || PORT="$CODEX_PORT"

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
  # One that was started by its name in a terminal.
  pkill -f "^(argus|lge) serve" 2>/dev/null || true
  # Wait until they are gone, before --purge deletes the data they have open.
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

# The worktrees that Argus made for chats and issues, and the copies of workspace branches, that hold
# work which is nowhere else, one a line: changes that are not committed, or commits on no branch. One
# git cannot read counts as well.
unsaved_worktrees() {
  local DIR
  for DIR in "$DATA"/worktrees/*/*/; do
    [ -d "$DIR" ] || continue
    if ! git -C "$DIR" symbolic-ref -q HEAD >/dev/null 2>&1 \
      || [ -n "$(git --no-optional-locks -c core.fsmonitor=false -C "$DIR" status --porcelain 2>&1)" ]; then
      echo "${DIR%/}"
    fi
  done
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
    if SAID="$("$BIN" codex disconnect ${PORT:+--port "$PORT"})"; then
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
  UNSAVED=""
  if [ "$PURGE" = 1 ]; then
    say "Deleting $DATA and $OLD_DATA"
    UNSAVED="$(unsaved_worktrees)"
    if [ -n "$UNSAVED" ]; then
      find "$DATA/" -mindepth 1 -maxdepth 1 ! -name worktrees -exec rm -rf {} +
    else
      rm -rf "$DATA"
    fi
    rm -rf "$OLD_DATA"
    rm -rf "/tmp/argus-$(id -u)" "${TMPDIR:-/tmp}/argus-$(id -u)" "$HOME/Library/Caches/io.github.f8fvwgzc.argus"
  fi
  ALL_GONE=1
  # A line that a person wrote stays, and the one from before Argus comes back: either can name the
  # port of an engine that is gone now.
  LEFT="$(line_of_codex)"
  LEFT="${LEFT#* }"
  if [ -n "$LEFT" ] && nobody_on "$LEFT"; then
    ALL_GONE=0
    say "Codex has no model yet: its config still names port $LEFT, where nothing answers now"
    echo "    Delete the line that starts with openai_base_url in $CODEX_CONFIG, then quit Codex and open it again."
  fi
  if grep -Eq "argus[\"'\\\\]* hook codex" "$CODEX_HOOKS" 2>/dev/null; then
    ALL_GONE=0
    say "Argus's hook is still in Codex's hooks"
    echo "    $CODEX_HOOKS could not be changed. Take out the entry that runs \"argus hook codex\" yourself; without Argus it does nothing."
  fi
  [ "$ALL_GONE" = 0 ] || say "Done. Codex no longer sends its requests through Argus."
  if [ -n "$UNSAVED" ]; then
    say "Not deleted: $DATA/worktrees"
    echo "    Changes that are not committed, or commits on no branch, are in"
    printf '%s\n' "$UNSAVED" | sed 's/^/      /'
    echo "    Save what you need of it, then delete the folder yourself."
  fi
  for KEPT in "$BIN.prev" "$OLD_BIN.prev"; do
    [ -f "$KEPT" ] && echo "    The program from before stays at $KEPT; delete it when you do not need it"
  done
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
# desktop/ pins its own Rust (rust-toolchain.toml), which rustup installs; another Rust has to be
# new enough.
NEEDED=1.94.1
if [ "$DESKTOP" = 1 ]; then
  [ -f "$REPO/desktop/scripts/bundle-macos.sh" ] || fail "no desktop/ folder in $REPO"
  TOOLCHAIN="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$REPO/desktop/rust-toolchain.toml")"
  command -v rustup >/dev/null 2>&1 || NEEDED="$TOOLCHAIN"
fi
RUST_VERSION="$(rustc --version | awk '{print $2}')"
if older "$RUST_VERSION" "$NEEDED"; then
  command -v rustup >/dev/null 2>&1 \
    || fail "Rust $RUST_VERSION is older than $NEEDED. Update it the way it was installed (Homebrew: brew upgrade rust) and run this script again"
  say "Rust $RUST_VERSION is older than $NEEDED; updating"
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
(cd "$REPO" && cargo build --release -p argus-cli --target-dir target)
NEW="$REPO/target/release/argus"
"$NEW" --version >/dev/null \
  || fail "the Argus just built does not run on this Mac, so nothing was changed. On a company's Mac a rule can refuse such programs: ask its IT"

say "Installing and starting it (full-text search needs the network once)"
INSTALL_ARGS=()
[ -z "$PORT" ] || INSTALL_ARGS+=(--port "$PORT")
[ "$AUTOSTART" = 1 ] || INSTALL_ARGS+=(--no-login-item)
for dir in ${WORKSPACES[@]+"${WORKSPACES[@]}"}; do INSTALL_ARGS+=(--workspace "$dir"); done
if ! "$NEW" install ${INSTALL_ARGS[@]+"${INSTALL_ARGS[@]}"}; then
  case "$("$NEW" daemon status --json ${CODEX_PORT:+--port "$CODEX_PORT"} 2>/dev/null)" in
    *'"running":true'*) fail "Argus was not installed; the reason is above" ;;
    *) fail "Argus was not installed; the reason is above. A Codex that is connected to it has no model until it runs. To use Codex without it:  $NEW codex disconnect" ;;
  esac
fi
URL="$("$BIN" daemon status --json ${PORT:+--port "$PORT"} | sed -n 's/.*"url":"\([^"]*\)".*/\1/p')"
PORT="${URL##*:}"
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "    $BIN_DIR is not on your PATH. Add this to ~/.zshrc:  export PATH=\"\$HOME/.local/bin:\$PATH\"" ;;
esac

# Where the daemon reads its data (as `argus serve` decides): ~/.lge while it is still a folder of
# its own and ~/.argus holds no daemon data.
if [ -d "$OLD_DATA" ] && [ ! -L "$OLD_DATA" ] \
  && [ ! -f "$DATA/daemon.json" ] && [ ! -e "$DATA/usage.lbug" ] && [ ! -d "$DATA/graphs" ]; then
  DATA="$OLD_DATA"
fi
# The checkout this was built from: `argus update` builds the next release here when no
# prebuilt one fits.
mkdir -p "$DATA"
printf '%s\n' "$REPO" > "$DATA/source_dir"

# ---- connect Codex --------------------------------------------------------------------
# Codex's config names another port, where Argus was until now: that is no address to keep. (Another
# Argus, one in Docker for example, may go on there.)
ELSEWHERE=0
[ "${CODEX_PORT:-$PORT}" = "$PORT" ] || status_on "$CODEX_PORT" >/dev/null || ELSEWHERE=1
if [ "$CONNECT" = 1 ]; then
  # Writes the marker comment and openai_base_url at the top of the file (with --force, where
  # the replaced line was, kept in a comment that disconnect turns back into the line), after a
  # one-time backup (a backup from before the rename is kept and used), and registers the graph
  # tools with `codex mcp add`. Refuses another address without --force. When another provider
  # or a company setting decides where Codex's requests go, the line would have no effect: it
  # refuses, says why, and the rest of the install goes on.
  CODEX_ARGS=(--port "$PORT")
  [ "$FORCE$ELSEWHERE" = 00 ] || CODEX_ARGS+=(--force)
  if ! "$BIN" codex connect "${CODEX_ARGS[@]}"; then
    CODEX_STATE="$("$BIN" codex status --port "$PORT" --json 2>/dev/null || true)"
    case "$CODEX_STATE" in
      *'"blocked":'*) say "Codex was not connected: its own settings send its requests elsewhere (see above). The rest of the install goes on." ;;
      *) fail "Codex was not connected; the reason is above. Argus runs: $URL" ;;
    esac
  fi
elif [ "$ELSEWHERE" = 1 ]; then
  say "Codex's config names another port, where Argus does not run now. To point Codex here:"
  echo "    $BIN codex connect --port $PORT --force"
fi

# ---- the desktop app --------------------------------------------------------------------
if [ "$DESKTOP" = 1 ]; then
  no_app() { fail "the desktop app was not built; the reason is above. Argus itself is installed and runs: $URL"; }
  if command -v rustup >/dev/null 2>&1; then
    rustup toolchain install "$TOOLCHAIN" --profile minimal || no_app
  fi
  say "Building the desktop app (desktop/, release; the first build takes a while)"
  bash "$REPO/desktop/scripts/bundle-macos.sh" || no_app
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
