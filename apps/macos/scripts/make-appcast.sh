#!/usr/bin/env bash
# Write the Sparkle appcast (update feed) for one macOS DMG.
#
#   SPARKLE_ED_PRIVATE_KEY="$(cat key.pem)" \
#     apps/macos/scripts/make-appcast.sh DMG TAG BUILD_NUMBER OUT.xml
#
# The DMG is signed with the Ed25519 private key (PEM, from the
# SPARKLE_ED_PRIVATE_KEY secret); the app checks it against SUPublicEDKey in
# Info.plist before installing. This is the signature Sparkle's sign_update
# makes, done with openssl so it runs on any OS. BUILD_NUMBER must be the
# CFBundleVersion of the app inside the DMG (Sparkle compares it).
set -euo pipefail
DMG="$1"; TAG="$2"; BUILD="$3"; OUT="$4"
REPO="${GITHUB_REPOSITORY:-palermostest25/TwoLibrary}"
: "${SPARKLE_ED_PRIVATE_KEY:?set SPARKLE_ED_PRIVATE_KEY to the PEM private key}"

KEY="$(mktemp)"
trap 'rm -f "$KEY"' EXIT
chmod 600 "$KEY"
printf '%s\n' "$SPARKLE_ED_PRIVATE_KEY" > "$KEY"

NAME="$(basename "$DMG")"
LENGTH="$(wc -c < "$DMG" | tr -d ' ')"
SIG="$(openssl pkeyutl -sign -inkey "$KEY" -rawin -in "$DMG" | base64 | tr -d '\n')"
VERSION="${TAG#v}"
DATE="$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')"

cat > "$OUT" <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>TwoLibrary</title>
    <link>https://github.com/$REPO/releases</link>
    <item>
      <title>TwoLibrary $VERSION</title>
      <pubDate>$DATE</pubDate>
      <sparkle:version>$BUILD</sparkle:version>
      <sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>13.0</sparkle:minimumSystemVersion>
      <sparkle:releaseNotesLink>https://github.com/$REPO/releases/tag/$TAG</sparkle:releaseNotesLink>
      <enclosure url="https://github.com/$REPO/releases/download/$TAG/$NAME" length="$LENGTH" type="application/octet-stream" sparkle:edSignature="$SIG"/>
    </item>
  </channel>
</rss>
XML
echo "Wrote $OUT for $NAME (build $BUILD)"
