#!/usr/bin/env bash
# Builds dist/OxideSend-android.apk for 64-bit and 32-bit phones, on Linux.
# Needs JDK 17+, ANDROID_HOME, and ANDROID_NDK_HOME (27.2.12479018). See android/build.gradle.kts for signing.
set -euo pipefail
cd "$(dirname "$0")/.."

ndk="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
while read -r target abi clang; do
    rustup target add "$target"
    name=${target//-/_}
    export "CC_$name=$ndk/${clang}30-clang" "CXX_$name=$ndk/${clang}30-clang++" "AR_$name=$ndk/llvm-ar"
    export "CARGO_TARGET_${name^^}_LINKER=$ndk/${clang}30-clang"
    cargo build --release --locked -p oxidesend --lib --target "$target"
    install -D "target/$target/release/liboxidesend_app.so" "android/src/main/jniLibs/$abi/liboxidesend_app.so"
done <<'EOF'
aarch64-linux-android arm64-v8a aarch64-linux-android
armv7-linux-androideabi armeabi-v7a armv7a-linux-androideabi
EOF

sh android/gradlew -p android assembleRelease --console=plain
mkdir -p dist
cp android/build/outputs/apk/release/OxideSend-release.apk dist/OxideSend-android.apk
