#!/bin/bash
# Card Y0: pushes the spike to a phone (adb serial $1) and runs its checks.
# Needs tools/a32-build.sh's output, the benchmarks and build/a32-spike/root.
set -e
cd "$(dirname "$0")/.."
export MSYS_NO_PATHCONV=1
A="/c/Users/BrainCluster/Android/Sdk/platform-tools/adb.exe -s $1"
T=/c/Users/BrainCluster/Android/Sdk/ndk/29.0.14206865/toolchains/llvm/prebuilt/windows-x86_64/bin
D=/data/local/tmp/a32
$T/llvm-strip.exe -o build/a32-cmake/nb-a32.stripped build/a32-cmake/nb-a32
$A shell "rm -rf $D && mkdir -p $D"
$A push build/a32-cmake/nb-a32.stripped $D/nb-a32 >/dev/null
$A push build/a32-cmake/bench32 build/a32-cmake/bench64 build/a32-cmake/fptest $D/ >/dev/null
$A push build/a32-spike/root $D/ >/dev/null
$A shell "chmod 755 $D/nb-a32 $D/bench32 $D/bench64 $D/fptest $D/root/system/bin/*; chmod 444 $D/root/dev/__properties__"
$A shell "cd $D
echo '== abi'; getprop ro.product.cpu.abilist; getprop ro.product.model
echo '== native 32-bit (refused on 64-bit-only phones)'; ./fptest > n.txt 2>&1; echo exit=\$?; head -2 n.txt
echo '== translated, under the zone filter'
./nb-a32 --seccomp ./fptest > t.txt 2>/dev/null; echo exit=\$?
cat t.txt
echo '== dynamic 4.4 programs'
./nb-a32 --seccomp --root-owner --root $D/root /system/bin/mksh -c 'echo hello from translated mksh; echo \$((6*7))' 2>/dev/null
./nb-a32 --seccomp --root-owner --root $D/root /system/bin/toolbox ls -l /system/bin 2>/dev/null
echo '== benchmark: translated, then native 32-bit, then native 64-bit'
./nb-a32 --seccomp ./bench32 3 2>/dev/null; ./bench32 3 2>&1 | tail -5; ./bench64 3"
