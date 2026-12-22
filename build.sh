#!/usr/bin/env bash
# Сборка «Штаба»: Rust + Slint (NativeActivity, без WebView и без Java-кода).
# Тулчейны общие с остальными проектами Максима, второй не ставим:
#   Rust  ~/workspace/rust-toolchain
#   Android SDK/NDK/JDK  ~/workspace/android-toolchain
set -euo pipefail
cd "$(dirname "$0")"

export RUSTUP_HOME="$HOME/workspace/rust-toolchain/rustup"
export CARGO_HOME="$HOME/workspace/rust-toolchain/cargo"
TOOLCHAIN="$HOME/workspace/android-toolchain"
export JAVA_HOME="$TOOLCHAIN/jdk"
export ANDROID_NDK_ROOT="$TOOLCHAIN/ndk"
export ANDROID_HOME="$TOOLCHAIN/sdk"
export ANDROID_SDK_ROOT="$TOOLCHAIN/sdk"
export ANDROID_JAR="$TOOLCHAIN/sdk/platforms/android-34/android.jar"
export PATH="$CARGO_HOME/bin:$JAVA_HOME/bin:$PATH"
BT="$TOOLCHAIN/sdk/build-tools/34.0.0"
ANDROID_JAR="$TOOLCHAIN/sdk/platforms/android-34/android.jar"
STRIP="$TOOLCHAIN/ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip"
NDKBIN="$TOOLCHAIN/ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
# cc-крейты (ring для rustls) ищут компилятор по этим переменным,
# иначе падают с "failed to find tool aarch64-linux-android-clang".
export CC_aarch64_linux_android="$NDKBIN/aarch64-linux-android26-clang"
export AR_aarch64_linux_android="$NDKBIN/llvm-ar"
export RANLIB_aarch64_linux_android="$NDKBIN/llvm-ranlib"
export CC_armv7_linux_androideabi="$NDKBIN/armv7a-linux-androideabi26-clang"
export AR_armv7_linux_androideabi="$NDKBIN/llvm-ar"
export RANLIB_armv7_linux_androideabi="$NDKBIN/llvm-ranlib"

echo "== rust: arm64 =="
cargo build --release --lib --target aarch64-linux-android
# v1 собираем только под arm64 (телефон Максима), чтобы не удваивать
# время компиляции Slint. FULL=1 добавляет armv7 для старых телефонов.
if [ "${FULL:-0}" = "1" ]; then
  echo "== rust: armv7 =="
  cargo build --release --lib --target armv7-linux-androideabi
fi

BUILD=build
rm -rf "$BUILD"
mkdir -p "$BUILD/lib/arm64-v8a" signing
cp target/aarch64-linux-android/release/libshtab.so "$BUILD/lib/arm64-v8a/"
"$STRIP" "$BUILD/lib/arm64-v8a/libshtab.so"
if [ "${FULL:-0}" = "1" ]; then
  mkdir -p "$BUILD/lib/armeabi-v7a"
  cp target/armv7-linux-androideabi/release/libshtab.so "$BUILD/lib/armeabi-v7a/"
  "$STRIP" "$BUILD/lib/armeabi-v7a/libshtab.so"
fi

echo "== resources =="
"$BT/aapt2" compile --dir android/res -o "$BUILD/compiled.zip"
"$BT/aapt2" link -I "$ANDROID_JAR" \
  --manifest android/AndroidManifest.xml \
  -o "$BUILD/unsigned.apk" \
  "$BUILD/compiled.zip"

echo "== java (updater) =="
mkdir -p "$BUILD/classes" "$BUILD/dex"
find android/src -name '*.java' > "$BUILD/sources.txt"
"$JAVA_HOME/bin/javac" -source 8 -target 8 -encoding UTF-8 \
  -bootclasspath "$ANDROID_JAR" \
  -d "$BUILD/classes" @"$BUILD/sources.txt"
"$BT/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$BUILD/dex" \
  $(find "$BUILD/classes" -name '*.class')

echo "== package =="
cp "$BUILD/unsigned.apk" "$BUILD/with-libs.apk"
(cd "$BUILD" && zip -q -0 -r with-libs.apk lib)
(cd "$BUILD/dex" && zip -q ../with-libs.apk classes.dex)
"$BT/zipalign" -p -f 4 "$BUILD/with-libs.apk" "$BUILD/aligned.apk"

if [ ! -f signing/password.txt ]; then
  head -c 24 /dev/urandom | base64 | tr -d '/+=' > signing/password.txt
  chmod 600 signing/password.txt
fi
PASS="$(cat signing/password.txt)"
if [ ! -f signing/shtab.keystore ]; then
  echo "== keystore =="
  "$JAVA_HOME/bin/keytool" -genkeypair -v \
    -keystore signing/shtab.keystore -alias shtab \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -storepass "$PASS" -keypass "$PASS" \
    -dname "CN=Shtab, O=Maxim, C=RU"
fi

echo "== sign =="
"$BT/apksigner" sign \
  --ks signing/shtab.keystore --ks-key-alias shtab \
  --ks-pass "pass:$PASS" --key-pass "pass:$PASS" \
  --out shtab.apk "$BUILD/aligned.apk"
"$BT/apksigner" verify --verbose shtab.apk
"$BT/aapt2" dump badging shtab.apk | sed -n '1,8p'
ls -lh shtab.apk
