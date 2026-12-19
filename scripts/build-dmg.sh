#!/usr/bin/env bash
# Build dist/Argus-<version>-arm64.dmg: Argus.app with the daemon inside, and a link to
# Applications. A Mac that installs from it needs neither Homebrew nor Rust. No Xcode is needed
# here either, only the Command Line Tools and Rust.
#
#   scripts/build-dmg.sh
#
# It writes only inside target/ and dist/. The first run takes a while: it builds OpenSSL
# (scripts/openssl-static), the daemon and the app in target folders of their own, so the normal
# builds stay as they are.
#
# The signature is ad hoc, and on another Mac macOS then asks before it opens the app. To give
# the .dmg to others without that question, set both:
#   ARGUS_SIGN_IDENTITY    "Developer ID Application: …", from your keychain
#   ARGUS_NOTARY_PROFILE   a profile of `xcrun notarytool store-credentials`
set -euo pipefail

case "${1:-}" in
  "") ;;
  -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
  *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
esac

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = "Darwin" ] || fail "the .dmg is built on a Mac"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/ s/^version = "\(.*\)"$/\1/p' "$REPO/Cargo.toml" | head -1)"
APP_VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$REPO/desktop/Cargo.toml" | head -1)"
[ -n "$VERSION" ] || fail "could not read the workspace version from Cargo.toml"
[ "$APP_VERSION" = "$VERSION" ] || fail "desktop/Cargo.toml says $APP_VERSION, the workspace $VERSION"
if [ -n "${ARGUS_NOTARY_PROFILE:-}" ] && [ -z "${ARGUS_SIGN_IDENTITY:-}" ]; then
  fail "ARGUS_NOTARY_PROFILE needs ARGUS_SIGN_IDENTITY: Apple notarizes only what a Developer ID signed"
fi

WORK="$REPO/target/dmg"
IMAGE="$WORK/image"
DMG="$REPO/dist/Argus-$VERSION-$(uname -m).dmg"
mkdir -p "$WORK" "$REPO/dist"

# LadybugDB's prebuilt library needs this macOS (it uses std::to_chars for floating point).
export MACOSX_DEPLOYMENT_TARGET=13.3
# Published binaries must not carry this Mac's home folder: panic locations point into ~/.cargo,
# and LadybugDB's C++ bridge names its source files.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~"

# ---- the daemon ------------------------------------------------------------------------
say "Building OpenSSL as static libraries"
cargo run --quiet --release --manifest-path "$REPO/scripts/openssl-static/Cargo.toml" \
  --target-dir "$REPO/target/openssl-static/cargo" -- "$REPO/target/openssl-static" > "$WORK/openssl.log" 2>&1 \
  || fail "OpenSSL was not built; see $WORK/openssl.log"

say "Building argus $VERSION (release)"
(cd "$REPO" && OPENSSL_DIR="$REPO/target/openssl-static/install" CXXFLAGS="-ffile-prefix-map=$HOME=~" \
  cargo build --release -p argus-cli --target-dir "$WORK")
rm -f "$WORK/argus"
cp "$WORK/release/argus" "$WORK/argus"
# Local symbols only: LadybugDB's extensions link against the exported ones.
strip -x "$WORK/argus" 2>/dev/null
FOREIGN="$(otool -L "$WORK/argus" | tail -n +2 | awk '{ print $1 }' | grep -v -E '^(/usr/lib/|/System/Library/)' || true)"
[ -z "$FOREIGN" ] || fail "argus links libraries that other Macs do not have: $FOREIGN"

# ---- the app ---------------------------------------------------------------------------
rm -rf "$IMAGE"
CARGO_TARGET_DIR="$WORK/desktop" bash "$REPO/desktop/scripts/bundle-macos.sh" --helper "$WORK/argus" --out "$IMAGE"
for FILE in "$IMAGE/Argus.app/Contents/MacOS/Argus" "$IMAGE/Argus.app/Contents/Helpers/argus"; do
  ! grep -qaF "$HOME" "$FILE" || fail "$FILE contains the path of your home folder"
done
ln -s /Applications "$IMAGE/Applications"

# ---- the image -------------------------------------------------------------------------
say "Making $DMG"
hdiutil create -quiet -ov -volname Argus -srcfolder "$IMAGE" -fs HFS+ -format ULMO "$DMG"
if [ -n "${ARGUS_SIGN_IDENTITY:-}" ]; then
  codesign --force --timestamp --sign "$ARGUS_SIGN_IDENTITY" "$DMG"
fi
if [ -n "${ARGUS_NOTARY_PROFILE:-}" ]; then
  say "Notarizing (Apple usually answers within minutes)"
  xcrun notarytool submit "$DMG" --keychain-profile "$ARGUS_NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
fi

say "Checking it"
hdiutil verify -quiet "$DMG"
MOUNT="$WORK/mount"
mkdir -p "$MOUNT"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$MOUNT" "$DMG"
trap 'hdiutil detach -quiet "$MOUNT"' EXIT
codesign --verify --deep --strict "$MOUNT/Argus.app"
SAYS="$("$MOUNT/Argus.app/Contents/Helpers/argus" --version)"
[ "$SAYS" = "argus $VERSION" ] || fail "the daemon in the image says $SAYS, not argus $VERSION"

say "Built $DMG"
echo "    $(stat -f %z "$DMG" | awk '{ printf "%.1f MB", $1 / 1000000 }'), SHA-256 $(shasum -a 256 "$DMG" | cut -d' ' -f1)"
if [ -z "${ARGUS_NOTARY_PROFILE:-}" ]; then
  echo "    Not notarized: on another Mac, open Argus once, then choose Open Anyway in System Settings > Privacy & Security."
fi
