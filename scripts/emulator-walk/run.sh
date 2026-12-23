#!/usr/bin/env bash
# Runs one part of the walk on a booted emulator.
# Usage: run.sh <apk> <dev_server test binary> <part>
set -u
APK=$(realpath "$1"); BIN=$(realpath "$2"); PART=$3
HERE=$(cd "$(dirname "$0")" && pwd)
W=$(mktemp -d)
export EMU_SERIAL=${EMU_SERIAL:-emulator-5554}
export WALK_SHOTS=${WALK_SHOTS:-$PWD/walk-out/shots}
export WALK_DEV_BIN="$BIN"
MANY=0; [ "$PART" = many ] && MANY=2000
python3 "$HERE/make_media.py" "$W/media" "$MANY"
mkdir -p "$W/dev" walk-out
ANYLEAP_DEV_PORT=7710 ANYLEAP_DEV_SECONDS=3000 ANYLEAP_DEV_DIR="$W/dev" RUST_MIN_STACK=8388608 \
  "$BIN" phone_link::dev_server::dev_server --ignored --nocapture --exact > "$W/dev.log" 2>&1 &
DEV=$!
sleep 5
if ! kill -0 $DEV 2>/dev/null; then cp "$W/dev.log" walk-out/dev-server.log; cat "$W/dev.log"; echo 'FAIL stand-in-pc did not start'; exit 1; fi
python3 -u "$HERE/walk.py" "$APK" "$W/dev" "$W/dev.log" "$W/media" "$PART"
CODE=$?
kill $DEV 2>/dev/null
cp "$W/dev.log" walk-out/dev-server.log
adb -s "$EMU_SERIAL" logcat -d -s AnyLeapFiles:* AnyLeapShare:* > walk-out/app-files-log.txt 2>&1
adb -s "$EMU_SERIAL" logcat -d | grep -E 'walk.sender|ShareActivity|WalkSender|AnyLeapShare' > walk-out/share-log.txt 2>&1
exit $CODE
