#!/usr/bin/env bash
# Build dist/Argus-<version>-arm64.dmg: Argus.app with the daemon inside, and a link to
# Applications. A Mac that installs from it needs neither Homebrew nor Rust. No Xcode is needed
# here either, only the Command Line Tools and Rust.
#
#   scripts/build-dmg.sh
#   scripts/build-dmg.sh --resume   take the app of the last build and go on with Apple's check
#
# It writes only inside target/ and dist/. The first run takes a while: it builds OpenSSL
# (scripts/openssl-static), the daemon and the app in target folders of their own, so the normal
# builds stay as they are.
#
# The signature is ad hoc, and another Mac then refuses to open the app until its user allows it
# in System Settings. For a .dmg that opens like any other, set both (how to get them: docs/DESKTOP.md,
# "Sign and notarize a release"):
#   ARGUS_SIGN_IDENTITY    "Developer ID Application", or the SHA-1 of the certificate when your
#                          keychain has several of that kind
#   ARGUS_NOTARY_PROFILE   the name you gave to `xcrun notarytool store-credentials`
set -euo pipefail

RESUME=0
case "${1:-}" in
  "") ;;
  --resume) RESUME=1 ;;
  -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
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
SIGN_AS="${ARGUS_SIGN_IDENTITY:-}"
[ "$SIGN_AS" != - ] || SIGN_AS="" # codesign's own word for ad hoc
PROFILE="${ARGUS_NOTARY_PROFILE:-}"

WORK="$REPO/target/dmg"
IMAGE="$WORK/image"
APP="$IMAGE/Argus.app"
DMG="$REPO/dist/Argus-$VERSION-$(uname -m).dmg"
mkdir -p "$WORK" "$REPO/dist"
# app.submission is there from the end of a build on, and empty until the app was sent to Apple.
# Without it there is nothing to --resume: when a new build stops, the one before it must not go out
# in its place.
[ "$RESUME" = 1 ] || rm -f "$WORK/app.submission" "$WORK/dmg.submission"

# ---- what Apple needs, before the long build -------------------------------------------
if [ -n "$PROFILE" ] && [ -z "$SIGN_AS" ]; then
  fail "ARGUS_NOTARY_PROFILE needs ARGUS_SIGN_IDENTITY: Apple notarizes only what a Developer ID signed"
fi
if [ -n "$SIGN_AS" ]; then
  # Lines such as:   1) <SHA-1> "Developer ID Application: <name> (<team>)"
  FOUND="$(security find-identity -v -p codesigning | grep '"' | grep -iF -- "$SIGN_AS" | sort -u -k 2,2 || true)"
  case "$(grep -c '"' <<< "$FOUND" || true)" in
    0) fail "your keychain has no valid certificate that fits ARGUS_SIGN_IDENTITY; what it has, and why that does not count: security find-identity -p codesigning" ;;
    1) ;;
    *) fail "several certificates fit ARGUS_SIGN_IDENTITY; give the SHA-1 of one: security find-identity -v -p codesigning" ;;
  esac
  # codesign gets the SHA-1: a name may fit more certificates than the valid ones.
  SIGN_AS="$(awk '{ print $2 }' <<< "$FOUND")"
  export ARGUS_SIGN_IDENTITY="$SIGN_AS"
fi
if [ -n "$PROFILE" ]; then
  case "$FOUND" in
    *'"Developer ID Application: '*) ;;
    *) fail "Apple notarizes only what a \"Developer ID Application\" certificate signed; ARGUS_SIGN_IDENTITY is one of another kind" ;;
  esac
  xcrun notarytool history --keychain-profile "$PROFILE" > /dev/null \
    || fail "Apple's notary service could not be asked with the profile $PROFILE, for the reason above. To save the sign-in again: xcrun notarytool store-credentials $PROFILE"
fi

# Send a file to Apple's notary service and wait for the answer. Apple usually takes minutes, but the
# first files of an account may take days: what was sent is noted in target/dmg/<name>.submission, and
# --resume waits for it instead of sending the file again.
notarize() { # name file
  local note="$WORK/$1.submission" id answer status
  if [ ! -s "$note" ]; then
    say "Sending $(basename "$2") to Apple"
    answer="$(xcrun notarytool submit "$2" --keychain-profile "$PROFILE" --output-format json)" \
      || fail "$(basename "$2") could not be sent; try again with --resume"
    id="$(plutil -extract id raw -o - - <<< "$answer")" || fail "Apple's answer has no id: $answer"
    printf '%s\n' "$id" > "$note"
  fi
  id="$(cat "$note")"
  say "Waiting for Apple (submission $id)"
  # Only the status counts: notarytool can end without an error also when Apple refuses the file.
  answer="$(xcrun notarytool wait "$id" --keychain-profile "$PROFILE" --timeout 1h --output-format json)" || true
  status="$(plutil -extract status raw -o - - <<< "$answer" 2> /dev/null)" || status=""
  case "$status" in
    Accepted) ;;
    ""|"In Progress") fail "no answer yet; go on later with --resume, or begin again without it" ;;
    *)
      xcrun notarytool log "$id" --keychain-profile "$PROFILE" >&2 || true
      rm -f "$note"
      fail "Apple refused $(basename "$2") ($status), for the reasons above"
      ;;
  esac
}

# Attach Apple's ticket: a Mac then need not ask Apple about the file. The ticket may be there only
# a moment after the answer. A file that has one already stays as it is.
staple() {
  local try
  ! xcrun stapler validate -q "$1" > /dev/null 2>&1 || return 0
  for try in 1 2 3 4 5 6; do
    xcrun stapler staple -q "$1" && return
    [ "$try" = 6 ] || sleep 10
  done
  fail "Apple's ticket for $(basename "$1") could not be attached; try again with --resume"
}

if [ "$RESUME" = 1 ]; then
  [ -n "$PROFILE" ] || fail "--resume goes on with Apple's check: set ARGUS_SIGN_IDENTITY and ARGUS_NOTARY_PROFILE"
  [ -f "$WORK/app.submission" ] || fail "there is no finished build to go on with; run this without --resume"
  BUILT="$(plutil -extract CFBundleShortVersionString raw -o - "$APP/Contents/Info.plist" 2>/dev/null || true)"
  [ "$BUILT" = "$VERSION" ] || fail "the last build is not Argus $VERSION; run this without --resume"
  case "$(codesign -dvv "$APP" 2>&1)" in
    *"Authority=Developer ID Application: "*) ;;
    *) fail "the last build has no Developer ID signature; run this without --resume" ;;
  esac
else
  # LadybugDB's prebuilt library needs this macOS (it uses std::to_chars for floating point).
  export MACOSX_DEPLOYMENT_TARGET=13.3
  # Published binaries must not carry this Mac's home folder: panic locations point into ~/.cargo,
  # and LadybugDB's C++ bridge names its source files.
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~"

  # ---- the daemon ----------------------------------------------------------------------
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

  # ---- the app -------------------------------------------------------------------------
  rm -rf "$IMAGE"
  CARGO_TARGET_DIR="$WORK/desktop" bash "$REPO/desktop/scripts/bundle-macos.sh" --helper "$WORK/argus" --out "$IMAGE"
  for FILE in "$APP/Contents/MacOS/Argus" "$APP/Contents/Helpers/argus"; do
    ! grep -qaF "$HOME" "$FILE" || fail "$FILE contains the path of your home folder"
  done
  ln -s /Applications "$IMAGE/Applications"
  : > "$WORK/app.submission"
fi

# ---- the image -------------------------------------------------------------------------
[ -f "$DMG" ] || rm -f "$WORK/dmg.submission"
if [ ! -s "$WORK/dmg.submission" ]; then
  if [ -n "$PROFILE" ]; then
    # The app gets a ticket of its own: it is then known also on a Mac that cannot reach Apple and
    # got the app without the .dmg.
    ditto -c -k --keepParent "$APP" "$WORK/Argus.zip"
    notarize app "$WORK/Argus.zip"
    staple "$APP"
  fi
  say "Making $DMG"
  hdiutil create -quiet -ov -volname Argus -srcfolder "$IMAGE" -fs HFS+ -format ULMO "$DMG"
  if [ -n "$SIGN_AS" ]; then
    codesign --force --timestamp --sign "$SIGN_AS" "$DMG"
  fi
fi
if [ -n "$PROFILE" ]; then
  notarize dmg "$DMG"
  staple "$DMG"
  rm -f "$WORK/Argus.zip"
fi

say "Checking it"
hdiutil verify -quiet "$DMG"
MOUNT="$WORK/mount"
mkdir -p "$MOUNT"
# Spotlight or a virus scanner can still be reading the image: that must not end a good build.
unmount() { hdiutil detach -quiet "$MOUNT" 2> /dev/null || hdiutil detach -quiet -force "$MOUNT" 2> /dev/null || true; }
unmount
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$MOUNT" "$DMG"
trap unmount EXIT
codesign --verify --deep --strict "$MOUNT/Argus.app"
SAYS="$("$MOUNT/Argus.app/Contents/Helpers/argus" --version)"
[ "$SAYS" = "argus $VERSION" ] || fail "the daemon in the image says $SAYS, not argus $VERSION"
if [ -n "$PROFILE" ]; then
  # What macOS asks on a Mac that downloaded it.
  spctl --assess --type open --context context:primary-signature "$DMG" || fail "macOS would refuse $DMG"
  spctl --assess --type execute "$MOUNT/Argus.app" || fail "macOS would refuse the app in the image"
  xcrun stapler validate -q "$MOUNT/Argus.app" || fail "Apple's ticket of the app in the image could not be checked; try again with --resume"
fi

say "Built $DMG"
echo "    $(stat -f %z "$DMG" | awk '{ printf "%.1f MB", $1 / 1000000 }'), SHA-256 $(shasum -a 256 "$DMG" | cut -d' ' -f1)"
if [ -n "$PROFILE" ]; then
  echo "    Notarized by Apple: it opens on another Mac like any other app."
else
  echo "    Not notarized: on another Mac, open Argus once, then choose Open Anyway in System Settings > Privacy & Security."
fi
