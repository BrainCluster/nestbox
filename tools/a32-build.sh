#!/bin/bash
# Card Y0: builds runtime/nb-a32 (submodules: git submodule update --init) for arm64 Android with the NDK.
set -e
cd "$(dirname "$0")/.."
SDK=/c/Users/BrainCluster/Android/Sdk
NDK=$SDK/ndk/29.0.14206865
CM=$SDK/cmake/3.31.6/bin
OUT=build/a32-cmake
for p in runtime/nb-a32/dynarmic-patches/*.patch; do
  git -C runtime/nb-a32/third_party/dynarmic apply --reverse --check "$PWD/$p" 2>/dev/null ||
    git -C runtime/nb-a32/third_party/dynarmic apply "$PWD/$p"
done
"$CM/cmake.exe" -S runtime/nb-a32 -B $OUT -G Ninja \
  -DCMAKE_MAKE_PROGRAM="$CM/ninja.exe" \
  -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-29 -DANDROID_STL=c++_static \
  -DCMAKE_BUILD_TYPE=Release \
  -DNB_DYNARMIC_DIR="$PWD/runtime/nb-a32/third_party/dynarmic" \
  -DBoost_INCLUDE_DIR="$PWD/runtime/nb-a32/third_party/ext-boost" > $OUT.configure.log 2>&1 || { tail -30 $OUT.configure.log; exit 1; }
"$CM/cmake.exe" --build $OUT --target nb-a32 -j 16 2>&1 | grep -E "error|Error|warning: unused|FAILED|Linking" | head -40
ls -la $OUT/nb-a32
