#!/usr/bin/env bash
# Build the macOS release files of Argus and upload them to an existing GitHub release.
#
#   scripts/release-macos.sh v0.1.1               build, package, upload
#   scripts/release-macos.sh v0.1.1 --no-upload   build and package only
#   scripts/release-macos.sh v0.1.1 --upload-only upload the files of the last build, unchanged
#   scripts/release-macos.sh v0.1.1 --resume      Apple's check of the last build had not ended: go on
#                                                 with it, then package and upload (or --no-upload)
#
# Files, in target/release-files/<tag>/ (arch is this Mac's: aarch64 on Apple silicon):
#   Argus-<version>-<arch>.dmg                         the desktop app with the daemon inside
#                                                      (scripts/build-dmg.sh, which can also sign and notarize)
#   argus-cli-v<version>-<arch>-apple-darwin.tar.gz   the same `argus` binary (CLI and daemon) with the licence
#                                                      files: what `argus update apply` downloads and installs
#   SHA256SUMS                                         one line per file; `argus update` checks the
#                                                      archive against it when GitHub gives no digest
#
# The release must exist already (gh release create <tag> ...), and the tag must be the
# workspace version of Cargo.toml with a `v` in front. Uploading replaces files of the same
# name (gh release upload --clobber). Every build gives new checksums: to test or publish a
# checksum first, build with --no-upload and then use --upload-only. The repository is
# f8fvwgzc/argus, or ARGUS_RELEASE_REPO.
set -euo pipefail

TAG=""
UPLOAD=1
BUILD=1
RESUME=""
while [ $# -gt 0 ]; do
  case "$1" in
    --no-upload) UPLOAD=0; shift ;;
    --upload-only) BUILD=0; shift ;;
    --resume) RESUME=--resume; shift ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    -*) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
    *) [ -z "$TAG" ] || { echo "one tag only (see --help)" >&2; exit 2; }; TAG="$1"; shift ;;
  esac
done

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[ -n "$TAG" ] || fail "give the release tag, such as v0.1.1 (see --help)"
[ "$BUILD" = 1 ] || [ "$UPLOAD" = 1 ] || fail "--no-upload and --upload-only leave nothing to do"
[ "$BUILD" = 1 ] || [ -z "$RESUME" ] || fail "--upload-only builds nothing, so there is nothing to --resume"
[ "$(uname -s)" = "Darwin" ] || fail "the macOS release files are built on a Mac"

REPO="$(cd "$(dirname "$0")/.." && pwd)"
GH_REPO="${ARGUS_RELEASE_REPO:-f8fvwgzc/argus}"
VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/ s/^version = "\(.*\)"$/\1/p' "$REPO/Cargo.toml" | head -1)"
[ -n "$VERSION" ] || fail "could not read the workspace version from Cargo.toml"
[ "$TAG" = "v$VERSION" ] || fail "the tag $TAG is not the workspace version v$VERSION"
case "$(uname -m)" in
  arm64|aarch64) ARCH=aarch64 ;;
  x86_64) ARCH=x86_64 ;;
  *) fail "unknown CPU $(uname -m)" ;;
esac

CLI_NAME="argus-cli-v$VERSION-$ARCH-apple-darwin"
DMG="Argus-$VERSION-$(uname -m).dmg"
OUT="$REPO/target/release-files/$TAG"

# A new build is wanted. When it stops, even right below, neither --resume nor --upload-only may take
# the last one for it.
if [ "$BUILD" = 1 ] && [ -z "$RESUME" ]; then
  rm -rf "$OUT" "$REPO/target/dmg/app.submission" "$REPO/target/dmg/dmg.submission"
fi

if [ "$UPLOAD" = 1 ]; then
  command -v gh >/dev/null 2>&1 || fail "the GitHub CLI (gh) is needed to upload; or use --no-upload"
  gh release view "$TAG" --repo "$GH_REPO" >/dev/null || fail "no release $TAG in $GH_REPO: create it first (gh release create $TAG)"
fi

upload() {
  say "Uploading to $GH_REPO release $TAG"
  (cd "$OUT" && gh release upload "$TAG" "$DMG" "$CLI_NAME.tar.gz" SHA256SUMS --repo "$GH_REPO" --clobber)
  say "Done: https://github.com/$GH_REPO/releases/tag/$TAG"
}

if [ "$BUILD" = 0 ]; then
  [ -f "$OUT/SHA256SUMS" ] || fail "no files in $OUT: build them first with --no-upload"
  (cd "$OUT" && shasum -a 256 -c SHA256SUMS) || fail "the files in $OUT do not match SHA256SUMS"
  upload
  exit 0
fi

mkdir -p "$OUT"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/argus-release.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# ---- the disk image ------------------------------------------------------------------
bash "$REPO/scripts/build-dmg.sh" $RESUME
cp "$REPO/dist/$DMG" "$OUT/"

# ---- the CLI -------------------------------------------------------------------------
# The binary of the .dmg, not one of `cargo build`: that needs Homebrew's OpenSSL to start, and
# `argus update` also runs on Macs without it.
mkdir -p "$WORK/$CLI_NAME"
cp "$REPO/target/dmg/image/Argus.app/Contents/Helpers/argus" "$WORK/$CLI_NAME/argus"
cp "$REPO/LICENSE" "$REPO/THIRD_PARTY_NOTICES.md" "$REPO/README.md" "$REPO/CHANGELOG.md" "$WORK/$CLI_NAME/"
# One folder in the archive; `argus update` finds the binary in it. Without the owner options
# every file would carry the login name of the person who built the release.
COPYFILE_DISABLE=1 tar --no-xattrs --uid 0 --gid 0 --uname root --gname wheel \
  -czf "$OUT/$CLI_NAME.tar.gz" -C "$WORK" "$CLI_NAME"
say "Made $OUT/$CLI_NAME.tar.gz"
FILES=("$DMG" "$CLI_NAME.tar.gz")

# ---- checksums and upload --------------------------------------------------------------
(cd "$OUT" && shasum -a 256 "${FILES[@]}" > SHA256SUMS)
cat "$OUT/SHA256SUMS"

if [ "$UPLOAD" = 1 ]; then
  upload
else
  say "Done (not uploaded): $OUT"
fi
