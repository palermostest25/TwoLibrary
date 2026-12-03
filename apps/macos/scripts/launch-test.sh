#!/usr/bin/env bash
# End-to-end launch test of TwoLibrary.app on a CI Mac:
#  1. mount a FAT32 stick image holding a real OneLibrary export
#     (v1vendi/onelibrary sample, CC-BY audio),
#  2. open the app the way Finder does, on the USB page,
#  3. check it is running with a window, print a window screenshot as base64
#     into the log (between TL-SHOT markers) and any crash report.
#   apps/macos/scripts/launch-test.sh /path/to/TwoLibrary.app
set -uo pipefail
APP="$1"
WORK="$(mktemp -d)"
export TWOLIBRARY_HOME="$WORK/data"

if git clone -q --depth 1 https://github.com/v1vendi/onelibrary "$WORK/onelibrary"; then
  hdiutil create -quiet -size 64m -fs "MS-DOS FAT32" -volname DJSTICK -layout MBRSPUD "$WORK/stick.dmg"
  hdiutil attach -quiet "$WORK/stick.dmg"
  cp -R "$WORK/onelibrary/viewer/sample/Contents" "$WORK/onelibrary/viewer/sample/PIONEER" /Volumes/DJSTICK/
  echo "mounted test stick:"; ls -R /Volumes/DJSTICK | head -20
fi

rm -f ~/Library/Logs/DiagnosticReports/TwoLibrary* 2>/dev/null
open -n "$APP" --env TWOLIBRARY_HOME="$TWOLIBRARY_HOME" --env TWOLIBRARY_START_PANE=usb || { echo "open failed"; exit 1; }
sleep 30
PID="$(pgrep -x TwoLibrary | head -1)"
if [[ -z "$PID" ]]; then
  echo "::error::TwoLibrary is not running 30 s after launch"
  for f in ~/Library/Logs/DiagnosticReports/TwoLibrary*; do [[ -f "$f" ]] && head -150 "$f"; done
  log show --last 3m --predicate 'process == "TwoLibrary"' --style compact 2>/dev/null | tail -60
  exit 1
fi
cat > "$WORK/windows.swift" <<'SWIFT'
import CoreGraphics
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerName as String] as? String) == "TwoLibrary" && (w[kCGWindowLayer as String] as? Int) == 0 {
    print(w[kCGWindowNumber as String] as? Int ?? 0)
}
SWIFT
IDS="$(swift "$WORK/windows.swift" 2>/dev/null)"
COUNT="$(echo "$IDS" | grep -c '[0-9]')"
echo "TwoLibrary pid $PID, on-screen windows: $COUNT"
FIRST="$(echo "$IDS" | head -1)"
if [[ -n "$FIRST" ]]; then
  screencapture -x -o -l "$FIRST" "$WORK/window.png" && {
    echo "TL-SHOT-BEGIN"; base64 -i "$WORK/window.png" | fold -w 76; echo "TL-SHOT-END"; }
fi
kill "$PID" 2>/dev/null
hdiutil detach -quiet /Volumes/DJSTICK 2>/dev/null
if [[ "$COUNT" -lt 1 ]]; then
  echo "::error::TwoLibrary is running but shows no window"
  exit 1
fi
echo "launch test passed"
