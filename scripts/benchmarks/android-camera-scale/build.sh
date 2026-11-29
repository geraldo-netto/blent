#!/bin/sh
# Build the standalone measurement service into a new directory.
set -eu
out=${1:?usage: build.sh NEW_ABSOLUTE_DIRECTORY}
case "$out" in /*) ;; *) exit 2 ;; esac
mkdir "$out"
mkdir "$out/classes" "$out/dex"
sdk=${ANDROID_HOME:?set ANDROID_HOME to the installed SDK}
tools="$sdk/build-tools/${BLENT_BUILD_TOOLS:-36.0.0}"
platform="$sdk/platforms/android-34/android.jar"
src=$(dirname "$0")
javac --release 8 -classpath "$platform" -d "$out/classes" "$src"/*.java "$src/../../../android/app/src/main/java/com/blent/camera/CameraScale.java"
jar cf "$out/classes.jar" -C "$out/classes" .
"$tools/d8" --min-api 30 --lib "$platform" --output "$out/dex" "$out/classes.jar"
"$tools/aapt2" link --manifest "$src/AndroidManifest.xml" -I "$platform" -o "$out/base.apk"
(cd "$out/dex" && zip -q -j "$out/base.apk" classes.dex)
"$tools/zipalign" -f 4 "$out/base.apk" "$out/aligned.apk"
"$tools/apksigner" sign --ks "${BLENT_DEBUG_KEYSTORE:-$HOME/.android/debug.keystore}" --ks-pass pass:android --out "$out/probe.apk" "$out/aligned.apk"
"$tools/apksigner" verify "$out/probe.apk"
