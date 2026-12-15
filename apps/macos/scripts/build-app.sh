#!/usr/bin/env bash
# Build TwoLibrary.app and a DMG on macOS.
#
#   apps/macos/scripts/build-app.sh            # host architecture
#   ARCHS="arm64 x86_64" apps/macos/...        # universal
#
# Signing is optional: set MACOS_SIGN_IDENTITY to a "Developer ID
# Application" identity to sign with the hardened runtime; set
# MACOS_NOTARY_PROFILE (a notarytool keychain profile) to notarize. Without
# them the app is ad-hoc signed and Gatekeeper will ask the user to confirm.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
APPDIR="$ROOT/apps/macos"
OUT="$ROOT/dist"
BUILD="$ROOT/target/macos-app"
VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | cut -d'"' -f2)"
BUILD_NO="${BUILD_NUMBER:-$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)}"
ARCHS="${ARCHS:-$(uname -m)}"

rm -rf "$BUILD" && mkdir -p "$BUILD/lib" "$OUT"
libs=(); clis=(); swift_arch=()
for a in $ARCHS; do
  case "$a" in
    arm64|aarch64) t=aarch64-apple-darwin; sa=arm64 ;;
    x86_64) t=x86_64-apple-darwin; sa=x86_64 ;;
    *) echo "unknown arch $a" >&2; exit 1 ;;
  esac
  rustup target add "$t" >/dev/null 2>&1 || true
  MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --manifest-path "$ROOT/Cargo.toml" --release --locked --target "$t" -p twolibrary-bridge -p twolibrary-cli
  libs+=("$ROOT/target/$t/release/libtwolibrary_bridge.a")
  clis+=("$ROOT/target/$t/release/twolibrary")
  swift_arch+=(--arch "$sa")
done
lipo -create "${libs[@]}" -output "$BUILD/lib/libtwolibrary_bridge.a"
lipo -create "${clis[@]}" -output "$BUILD/twolibrary"

(cd "$APPDIR" && swift build -c release "${swift_arch[@]}" -Xlinker -L"$BUILD/lib" --scratch-path "$BUILD/swift")
BIN="$(cd "$APPDIR" && swift build -c release "${swift_arch[@]}" -Xlinker -L"$BUILD/lib" --scratch-path "$BUILD/swift" --show-bin-path)/TwoLibrary"

APP="$BUILD/TwoLibrary.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin"
cp "$BIN" "$APP/Contents/MacOS/TwoLibrary"
cp "$BUILD/twolibrary" "$APP/Contents/Resources/bin/twolibrary"
sed -e "s/__VERSION__/$VERSION/" -e "s/__BUILD__/$BUILD_NO/" "$APPDIR/Resources/Info.plist" > "$APP/Contents/Info.plist"
cp "$ROOT/LICENSE" "$ROOT/THIRD_PARTY_NOTICES.md" "$APP/Contents/Resources/"
cp "$APPDIR/Resources/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

# Sparkle (updates). The app is not sandboxed, so its XPC services are not
# needed; leaving them out keeps signing simple.
SPARKLE="$(find "$BUILD/swift/artifacts" -type d -path '*Sparkle.xcframework/macos-*/Sparkle.framework' -prune 2>/dev/null | head -1 || true)"
if [[ -z "$SPARKLE" ]]; then echo "Sparkle.framework not found under $BUILD/swift/artifacts" >&2; exit 1; fi
mkdir -p "$APP/Contents/Frameworks"
ditto "$SPARKLE" "$APP/Contents/Frameworks/Sparkle.framework"
rm -rf "$APP/Contents/Frameworks/Sparkle.framework/Versions/B/XPCServices" "$APP/Contents/Frameworks/Sparkle.framework/XPCServices"
echo "$BUILD_NO" > "$OUT/TwoLibrary-macos-build.txt"

# Sign inside out: Sparkle's helpers, the framework, the CLI, then the app.
FW="$APP/Contents/Frameworks/Sparkle.framework"
SIGN_INNER=("$FW/Versions/B/Autoupdate" "$FW/Versions/B/Updater.app" "$FW" "$APP/Contents/Resources/bin/twolibrary")
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  for f in "${SIGN_INNER[@]}"; do codesign --force --options runtime --timestamp -s "$MACOS_SIGN_IDENTITY" "$f"; done
  codesign --force --options runtime --timestamp -s "$MACOS_SIGN_IDENTITY" "$APP"
else
  for f in "${SIGN_INNER[@]}"; do codesign --force -s - "$f"; done
  codesign --force -s - "$APP"
fi
codesign --verify --strict "$APP"

STAGE="$BUILD/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
cp "$ROOT/docs/INSTALL-macOS.txt" "$STAGE/Read Me.txt"
DMG="$OUT/TwoLibrary-$VERSION-macos-$(echo $ARCHS | tr ' ' '-').dmg"
rm -f "$DMG"
hdiutil create -volname "TwoLibrary $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then codesign -s "$MACOS_SIGN_IDENTITY" --timestamp "$DMG"; fi
if [[ -n "${MACOS_NOTARY_PROFILE:-}" ]]; then
  xcrun notarytool submit "$DMG" --keychain-profile "$MACOS_NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
fi
(cd "$OUT" && shasum -a 256 "$(basename "$DMG")" > "$(basename "$DMG").sha256")
echo "Built $DMG"
