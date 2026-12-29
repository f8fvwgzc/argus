#!/bin/bash
# Builds Argus.app without Xcode or cargo-bundle:
#   release binary + Info.plist + icon (qlmanage, sips, iconutil) + signature.
#
#   scripts/bundle-macos.sh                 desktop/dist/Argus.app (from anywhere)
#
# Options:
#   --helper FILE   put this `argus` into the app as Contents/Helpers/argus, so that the app can
#                   install it (scripts/build-dmg.sh does)
#   --out DIR       where Argus.app goes (default desktop/dist)
#
# It writes only inside desktop/target (or CARGO_TARGET_DIR) and the folder of --out; it does not
# install or launch anything. The signature is ad hoc, or with ARGUS_SIGN_IDENTITY that of your
# Developer ID. It always has the hardened runtime, which Apple asks for: a build tried on this Mac
# runs under the rules of one that is given to others. The bundle is staged next to the old one and
# swapped in at the end: binaries are always copied to a new file, never over an existing signed one
# (macOS on Apple Silicon kills a binary whose inode still carries the old signature).
set -euo pipefail

DESKTOP="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$DESKTOP/dist"
HELPER=""
while [ $# -gt 0 ]; do
  case "$1" in
    --helper) HELPER="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"; shift 2 ;;
    --out) mkdir -p "$2"; DIST="$(cd "$2" && pwd)"; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
done
cd "$DESKTOP"

VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
if [ -z "$VERSION" ]; then
  echo "could not read the version from Cargo.toml" >&2
  exit 1
fi
BUNDLE_ID="io.github.f8fvwgzc.argus"

echo "==> cargo build --release (argus-desktop $VERSION)"
cargo build --release --bin argus-desktop
BIN="${CARGO_TARGET_DIR:-$DESKTOP/target}/release/argus-desktop"

APP="$DIST/Argus.app"
STAGE="$DIST/Argus.app.staging"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/argus-bundle.XXXXXX")"
trap 'rm -rf "$WORK" "$STAGE"' EXIT

rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"
cp "$BIN" "$STAGE/Contents/MacOS/Argus"
# The licence of Argus and the notices of the code and icons it includes.
cp "$DESKTOP/../LICENSE" "$DESKTOP/../THIRD_PARTY_NOTICES.md" "$STAGE/Contents/Resources/"
# The app runs on macOS 12; with the daemon in it, on what the daemon was built for.
MIN_MACOS=12.0
if [ -n "$HELPER" ]; then
  mkdir -p "$STAGE/Contents/Helpers"
  cp "$HELPER" "$STAGE/Contents/Helpers/argus"
  MIN_MACOS="$(otool -l "$HELPER" | awk '$1 == "minos" { v = $2 } END { print v }')"
fi

cat > "$STAGE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleName</key><string>Argus</string>
  <key>CFBundleDisplayName</key><string>Argus</string>
  <key>CFBundleExecutable</key><string>Argus</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>$MIN_MACOS</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT licence</string>
  <key>NSLocalNetworkUsageDescription</key><string>Argus connects to your teammates' computers on this network when the team link is on.</string>
</dict>
</plist>
PLIST
plutil -lint "$STAGE/Contents/Info.plist"

echo "==> icon from assets/icon.svg"
qlmanage -t -s 1024 -o "$WORK" "$DESKTOP/assets/icon.svg" >/dev/null
RENDERED="$WORK/icon.svg.png"
if [ ! -f "$RENDERED" ]; then
  echo "qlmanage did not render assets/icon.svg" >&2
  exit 1
fi
# qlmanage paints a white page behind the SVG; keep only the rounded square.
swift "$DESKTOP/scripts/mask-icon.swift" "$RENDERED" "$WORK/icon-1024.png"
ICONSET="$WORK/AppIcon.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" "$WORK/icon-1024.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$WORK/icon-1024.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$STAGE/Contents/Resources/AppIcon.icns"

echo "==> signature"
SIGN=(--force --options runtime --sign "${ARGUS_SIGN_IDENTITY:--}")
if [ -n "${ARGUS_SIGN_IDENTITY:-}" ]; then
  SIGN+=(--timestamp)
else
  SIGN+=(--timestamp=none)
fi
# From the inside out: the signature of the app covers the one of the helper.
if [ -n "$HELPER" ]; then
  # What the hardened runtime must still let `argus` do: load LadybugDB's full-text extension, which
  # has another signature, and pass DYLD_LIBRARY_PATH and its like on to the commands it runs
  # (`argus wrap`), which macOS would take out of its environment.
  cat > "$WORK/helper.entitlements" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.cs.allow-dyld-environment-variables</key><true/>
  <key>com.apple.security.cs.disable-library-validation</key><true/>
</dict>
</plist>
PLIST
  codesign "${SIGN[@]}" --identifier "$BUNDLE_ID.daemon" --entitlements "$WORK/helper.entitlements" \
    "$STAGE/Contents/Helpers/argus"
fi
codesign "${SIGN[@]}" "$STAGE"
codesign --verify --deep --strict --verbose=2 "$STAGE"

rm -rf "$APP"
mv "$STAGE" "$APP"
codesign --verify --strict "$APP"
echo "built $APP ($VERSION, $(du -sh "$APP" | cut -f1))"
