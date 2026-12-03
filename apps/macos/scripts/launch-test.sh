#!/usr/bin/env bash
# Launch TwoLibrary.app the way Finder does, then check that it is still
# running and has an on-screen window. Prints crash reports on failure.
#   apps/macos/scripts/launch-test.sh /path/to/TwoLibrary.app
set -uo pipefail
APP="$1"
export TWOLIBRARY_HOME="$(mktemp -d)/data"
rm -f ~/Library/Logs/DiagnosticReports/TwoLibrary* 2>/dev/null
open -n "$APP" --env TWOLIBRARY_HOME="$TWOLIBRARY_HOME" || { echo "open failed"; exit 1; }
sleep 20
PID="$(pgrep -x TwoLibrary | head -1)"
if [[ -z "$PID" ]]; then
  echo "::error::TwoLibrary is not running 20 s after launch"
  ls -la ~/Library/Logs/DiagnosticReports/ 2>/dev/null | tail -5
  for f in ~/Library/Logs/DiagnosticReports/TwoLibrary*; do [[ -f "$f" ]] && head -120 "$f"; done
  log show --last 2m --predicate 'process == "TwoLibrary"' --style compact 2>/dev/null | tail -40
  exit 1
fi
cat > /tmp/windows.swift <<'SWIFT'
import CoreGraphics
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let mine = list.filter { ($0[kCGWindowOwnerName as String] as? String) == "TwoLibrary" && ($0[kCGWindowLayer as String] as? Int) == 0 }
print(mine.count)
SWIFT
WINDOWS="$(swift /tmp/windows.swift 2>/dev/null || echo 0)"
echo "TwoLibrary pid $PID, on-screen windows: $WINDOWS"
kill "$PID" 2>/dev/null
if [[ "$WINDOWS" -lt 1 ]]; then
  echo "::error::TwoLibrary is running but shows no window"
  exit 1
fi
echo "launch test passed"
