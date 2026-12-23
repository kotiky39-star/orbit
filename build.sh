#!/usr/bin/env bash
# Android build entry point for the packaging owner. No keys are generated.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
fail() { printf '%s\n' "$*" >&2; exit 1; }
: "${ANDROID_HOME:=${ANDROID_SDK_ROOT:-}}"
: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
: "${ANDROID_NDK_ROOT:=${ANDROID_NDK_HOME:-}}"
: "${ANDROID_NDK_ROOT:?Set ANDROID_NDK_ROOT to the selected NDK}"
: "${JAVA_HOME:?Set JAVA_HOME to the JDK}"
: "${SHTAB_KEYSTORE:?Set SHTAB_KEYSTORE to the existing release keystore}"
: "${SHTAB_STORE_PASS_FILE:?Set SHTAB_STORE_PASS_FILE to a private password file outside the repository}"
: "${SHTAB_KEY_PASS_FILE:=$SHTAB_STORE_PASS_FILE}"
: "${SHTAB_KEY_ALIAS:=shtab}"
BT="$ANDROID_HOME/build-tools/${BUILD_TOOLS_VERSION:-34.0.0}"
export ANDROID_HOME ANDROID_NDK_ROOT ANDROID_SDK_ROOT="$ANDROID_HOME"
export ANDROID_JAR="$ANDROID_HOME/platforms/android-34/android.jar"
export PATH="$JAVA_HOME/bin:$PATH"
shopt -s nullglob
ndk_hosts=("$ANDROID_NDK_ROOT"/toolchains/llvm/prebuilt/*/bin)
(( ${#ndk_hosts[@]} == 1 )) || fail "Could not select an unambiguous NDK host toolchain"
NDKBIN="${ndk_hosts[0]}"
STRIP="$NDKBIN/llvm-strip"
export CC_aarch64_linux_android="$NDKBIN/aarch64-linux-android26-clang"
export CC_armv7_linux_androideabi="$NDKBIN/armv7a-linux-androideabi26-clang"
export AR_aarch64_linux_android="$NDKBIN/llvm-ar" AR_armv7_linux_androideabi="$NDKBIN/llvm-ar"
export RANLIB_aarch64_linux_android="$NDKBIN/llvm-ranlib" RANLIB_armv7_linux_androideabi="$NDKBIN/llvm-ranlib"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$CC_armv7_linux_androideabi"
for item in "$SHTAB_KEYSTORE" "$SHTAB_STORE_PASS_FILE" "$SHTAB_KEY_PASS_FILE" "$ANDROID_JAR"; do
  [[ -f "$item" && -r "$item" ]] || fail "An input file is missing or unreadable: $item"
done
for item in "$STRIP" "$CC_aarch64_linux_android" "$BT/aapt2" "$BT/d8" "$BT/zipalign" "$BT/apksigner" "$JAVA_HOME/bin/javac"; do
  [[ -x "$item" ]] || fail "Required tool missing: $item"
done
command -v cargo >/dev/null || fail "cargo is not on PATH"
command -v zip >/dev/null || fail "zip is not on PATH"

echo "== rust: arm64 =="
cargo build --locked --release --lib --target aarch64-linux-android
# v1 собираем только под arm64 (телефон Максима), чтобы не удваивать
# время компиляции Slint. FULL=1 добавляет armv7 для старых телефонов.
if [ "${FULL:-0}" = "1" ]; then
  echo "== rust: armv7 =="
  cargo build --locked --release --lib --target armv7-linux-androideabi
fi

BUILD="$(mktemp -d "$PWD/.orbit-build.XXXXXXXX")"
trap 'rm -rf -- "$BUILD"' EXIT
LIBTARGET="${CARGO_TARGET_DIR:-target}"
mkdir -p "$BUILD/lib/arm64-v8a"
cp "$LIBTARGET/aarch64-linux-android/release/libshtab.so" "$BUILD/lib/arm64-v8a/"
"$STRIP" "$BUILD/lib/arm64-v8a/libshtab.so"
if [ "${FULL:-0}" = "1" ]; then
  mkdir -p "$BUILD/lib/armeabi-v7a"
  cp "$LIBTARGET/armv7-linux-androideabi/release/libshtab.so" "$BUILD/lib/armeabi-v7a/"
  "$STRIP" "$BUILD/lib/armeabi-v7a/libshtab.so"
fi

# Use the actual NDK C++ runtime, never an implementation masquerading as
# a private libc++ symbol. Fail before packaging if the runtime is too old.
stage_cxx_runtime() {
  local abi="$1" triple="$2" lib="$BUILD/lib/$1/libshtab.so"
  local cxx="${NDKBIN%/bin}/sysroot/usr/lib/$triple/libc++_shared.so"
  [[ -f "$cxx" ]] || fail "No libc++_shared.so for $abi"
  "$NDKBIN/llvm-nm" -D --undefined-only -j "$lib" > "$BUILD/required-$abi"
  "$NDKBIN/llvm-nm" -D --defined-only -j "$cxx" > "$BUILD/provided-$abi"
  local symbol
  while IFS= read -r symbol; do
    [[ "$symbol" == *St6__ndk1* ]] || continue
    [ "$symbol" = "_ZNSt6__ndk113__hash_memoryEPKvm" ] && continue
    grep -Fxq -- "$symbol" "$BUILD/provided-$abi" || fail "Incompatible NDK libc++ for $abi: lacks $symbol. Use an NDK compatible with the locked Slint/Skia build."
  done < "$BUILD/required-$abi"
  cp "$cxx" "$BUILD/lib/$abi/libc++_shared.so"
}
stage_cxx_runtime arm64-v8a aarch64-linux-android
if [[ "${FULL:-0}" == 1 ]]; then stage_cxx_runtime armeabi-v7a arm-linux-androideabi; fi

echo "== resources =="
"$BT/aapt2" compile --dir android/res -o "$BUILD/compiled.zip"
mkdir -p "$BUILD/gen"
"$BT/aapt2" link -I "$ANDROID_JAR" \
  --manifest android/AndroidManifest.xml \
  --java "$BUILD/gen" \
  -o "$BUILD/unsigned.apk" \
  "$BUILD/compiled.zip"

echo "== java (updater) =="
mkdir -p "$BUILD/classes" "$BUILD/dex"
find android/src "$BUILD/gen" -name '*.java' > "$BUILD/sources.txt"
"$JAVA_HOME/bin/javac" -source 8 -target 8 -encoding UTF-8 \
  -bootclasspath "$ANDROID_JAR" \
  -d "$BUILD/classes" @"$BUILD/sources.txt"
mapfile -d '' classes < <(find "$BUILD/classes" -name '*.class' -print0)
"$BT/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$BUILD/dex" "${classes[@]}"

echo "== package =="
cp "$BUILD/unsigned.apk" "$BUILD/with-libs.apk"
(cd "$BUILD" && zip -q -0 -r with-libs.apk lib)
(cd "$BUILD/dex" && zip -q ../with-libs.apk classes.dex)
"$BT/zipalign" -p -f 4 "$BUILD/with-libs.apk" "$BUILD/aligned.apk"

echo "== sign =="
"$BT/apksigner" sign \
  --ks "$SHTAB_KEYSTORE" --ks-key-alias "$SHTAB_KEY_ALIAS" \
  --ks-pass "file:$SHTAB_STORE_PASS_FILE" --key-pass "file:$SHTAB_KEY_PASS_FILE" \
  --out "$BUILD/signed.apk" "$BUILD/aligned.apk"
"$BT/apksigner" verify --verbose "$BUILD/signed.apk"
"$BT/aapt2" dump badging "$BUILD/signed.apk" | sed -n '1,8p'
mv -- "$BUILD/signed.apk" shtab.apk
ls -lh shtab.apk
