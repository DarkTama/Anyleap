#!/usr/bin/env bash
# Builds the test sender app with the SDK's own tools. Usage: build.sh <output.apk> [targetSdk, default 34]
set -euo pipefail
OUT=$(realpath -m "$1")
TARGET=${2:-34}
HERE=$(cd "$(dirname "$0")" && pwd)
BT=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
JAR=$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)/android.jar
W=$(mktemp -d)
"$BT/aapt2" link -o "$W/base.apk" -I "$JAR" --manifest "$HERE/AndroidManifest.xml" --min-sdk-version 29 --target-sdk-version "$TARGET"
mkdir "$W/classes"
javac --release 8 -cp "$JAR" -d "$W/classes" "$HERE/S.java" 2>/dev/null
"$BT/d8" --lib "$JAR" --output "$W" "$W"/classes/test/walk/sender/*.class
(cd "$W" && zip -q -j base.apk classes.dex)
keytool -genkeypair -keystore "$W/k.jks" -storepass walkwalk -keypass walkwalk -alias k -keyalg RSA -keysize 2048 -validity 2 -dname "CN=walk" >/dev/null 2>&1
"$BT/zipalign" -f 4 "$W/base.apk" "$W/aligned.apk"
"$BT/apksigner" sign --ks "$W/k.jks" --ks-pass pass:walkwalk --key-pass pass:walkwalk --out "$OUT" "$W/aligned.apk"
ls -l "$OUT"
