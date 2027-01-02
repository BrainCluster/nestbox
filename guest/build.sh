#!/bin/bash
# Builds the guest ROM from AOSP (cards R1-R3). Runs on an Ubuntu 18.04
# machine, container or pod with about 300 GB of disk (docs/specs/rom-build.md).
#
#   guest/build.sh setup          as root, once: packages, OpenJDK 8 (7 for
#                                 Android 5, 6 and GNU make 3.82 for Android
#                                 4.4), repo, build user
#   guest/build.sh sync           AOSP $AOSP_TAG into $AOSP (shallow, about 30 GB
#                                 for 7.1; android-9.0.0_r61 for Android 9, card E9;
#                                 android-5.1.1_r38 for Android 5.1, card E5;
#                                 android-4.4.4_r2 for Android 4.4, card E4;
#                                 android-11.0.0_r48, android-12.0.0_r34 and
#                                 android-13.0.0_r84 for Android 11 to 13,
#                                 android-security-14.0.0_r32 for Android 14,
#                                 android-security-15.0.0_r20 for Android 15)
#   guest/build.sh build [TARGET] lunch TARGET (default nbox_arm64-userdebug) and make
#   guest/build.sh package [DEVICE] the built DEVICE (default nbox_arm64) as
#                                 $AOSP/out/nestbox/DEVICE/rootfs.tar.zst and
#                                 rootfs.json, for `nb.py rom pack` on the PC
#
# For a stock target (aosp_*: card R1, and E9's first step) build makes the
# tree as it is. For Nestbox's own (nbox_*, nbox9_*, nbox5_*, nbox4_*,
# nbox11_* to nbox15_*) it first copies Nestbox's device tree (guest/device next to this
# script) into $AOSP/device/nestbox and the guest network app (guest-net
# next to guest/, card R7) into $AOSP/packages/apps/NestboxNet, and applies
# Nestbox's changes to AOSP projects (guest/patches: the bionic fast path,
# card R4; the host clipboard and su, card R7).
#
# Environment: AOSP (default /aosp), AOSP_TAG (default android-7.1.2_r39),
# INSTALLCLEAN=1 (make installclean first, after a change of packages),
# JOBS (default: number of CPUs), SYNC_JOBS (parallel downloads, default 8).
set -euo pipefail

AOSP=${AOSP:-/aosp}
AOSP_TAG=${AOSP_TAG:-android-7.1.2_r39}
JOBS=${JOBS:-$(nproc)}
# Parallel downloads; the source server rate-limits more.
SYNC_JOBS=${SYNC_JOBS:-8}
BUILD_USER=build
JDK7=/opt/jdk7
JDK7_URL=https://cdn.azul.com/zulu/bin/zulu7.56.0.11-ca-jdk7.0.352-linux_x64.tar.gz
JDK6=/opt/jdk6
JDK6_URL=https://cdn.azul.com/zulu/bin/zulu6.22.0.3-jdk6.0.119-linux_x64.tar.gz
MAKE382=/opt/make382
MAKE382_URL=https://ftp.gnu.org/gnu/make/make-3.82.tar.gz
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# Android 7.1's prebuilt flex and bison abort in other locales.
export LC_ALL=C

die() { echo "build.sh: $*" >&2; exit 1; }

setup() {
    [ "$(id -u)" = 0 ] || die "setup runs as root"
    grep -q 'VERSION_ID="18.04"' /etc/os-release || die "setup expects Ubuntu 18.04"
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    # The packages AOSP lists for Ubuntu 18.04, plus OpenJDK 8 (7.1's Jack
    # compiler), Python 2 (7.1's build scripts), 3.8 (the repo tool) and gperf
    # (5.1's WebView).
    apt-get install -y --no-install-recommends \
        git-core gnupg flex bison build-essential zip unzip curl ca-certificates \
        zlib1g-dev gcc-multilib g++-multilib libc6-dev-i386 libncurses5 \
        lib32ncurses5-dev x11proto-core-dev libx11-dev lib32z1-dev libgl1-mesa-dev \
        libxml2-utils xsltproc fontconfig openjdk-8-jdk python python3.8 \
        rsync bc ccache zstd m4 lzop schedtool procps file less sudo locales \
        gperf
    # Jack talks to its server over TLSv1, which some OpenJDK 8 updates
    # disable ("Communication error with Jack server (35)"). The setting can
    # span several lines.
    sed -i -E '/^jdk\.tls\.disabledAlgorithms=/,/[^\\]$/ s/TLSv1(\.1)?, ?//g' \
        /etc/java-8-openjdk/security/java.security
    # Android 5's build insists on Java 7 (card E5), which Ubuntu 18.04
    # does not package: Azul's OpenJDK 7 build, used by build() for 5.x trees.
    if [ ! -x "$JDK7/bin/javac" ]; then
        mkdir -p "$JDK7"
        curl -fsSL "$JDK7_URL" | tar -xz -C "$JDK7" --strip-components=1
        "$JDK7/bin/javac" -version
    fi
    # Android 4.4 (card E4) insists on Java 6 and on GNU make 3.81 or 3.82;
    # Ubuntu 18.04 has neither. make 3.82's glob does not know glibc 2.27's
    # interface version, which only grew since (the usual fix).
    if [ ! -x "$JDK6/bin/javac" ]; then
        mkdir -p "$JDK6"
        curl -fsSL "$JDK6_URL" | tar -xz -C "$JDK6" --strip-components=1
        "$JDK6/bin/javac" -version
    fi
    if [ ! -x "$MAKE382/bin/make" ]; then
        local src
        src=$(mktemp -d)
        curl -fsSL "$MAKE382_URL" | tar -xz -C "$src" --strip-components=1
        sed -i 's/# if _GNU_GLOB_INTERFACE_VERSION == GLOB_INTERFACE_VERSION/# if _GNU_GLOB_INTERFACE_VERSION >= GLOB_INTERFACE_VERSION/' \
            "$src/glob/glob.c"
        (cd "$src" && ./configure --prefix="$MAKE382" >/dev/null && make -j"$(nproc)" >/dev/null && make install >/dev/null)
        rm -rf "$src"
        "$MAKE382/bin/make" --version | head -1
    fi
    curl -fsSL https://storage.googleapis.com/git-repo-downloads/repo -o /usr/local/bin/repo
    chmod 755 /usr/local/bin/repo
    id "$BUILD_USER" >/dev/null 2>&1 || useradd -m -s /bin/bash "$BUILD_USER"
    mkdir -p "$AOSP"
    chown "$BUILD_USER:$BUILD_USER" "$AOSP"
    # git wants to return to the current directory, which root's may not allow.
    cd /
    sudo -H -u "$BUILD_USER" git config --global user.name "Nestbox build"
    sudo -H -u "$BUILD_USER" git config --global user.email "build@localhost"
    sudo -H -u "$BUILD_USER" git config --global color.ui false
    echo "setup done; run sync and build as $BUILD_USER"
}

sync() {
    [ "$(id -un)" = "$BUILD_USER" ] || die "sync runs as $BUILD_USER"
    cd "$AOSP"
    # Without the Mac prebuilts (group "darwin"), which a Linux build never uses.
    python3.8 /usr/local/bin/repo init -u https://android.googlesource.com/platform/manifest \
        -b "$AOSP_TAG" --depth=1 -g default,-darwin
    # googlesource.com answers "429 Too Many Requests" to many parallel
    # fetches: few at a time, and failed fetches retried.
    local attempt
    for attempt in 1 2 3; do
        python3.8 /usr/local/bin/repo sync -c -j"$SYNC_JOBS" --no-tags --no-clone-bundle --retry-fetches=5 \
            && break
        [ "$attempt" = 3 ] && die "sync failed three times; see the errors above"
        echo "sync attempt $attempt failed; again in a minute"
        sleep 60
    done
    echo "$AOSP_TAG" > "$AOSP/.nestbox-tag"
    echo "sync done: $AOSP_TAG in $AOSP ($(du -sh "$AOSP" | cut -f1))"
}

# Nestbox's changes to AOSP's own projects, on a clean copy of the files
# they touch, so that a changed patch never stacks on an older one.
patches() {
    local bionic=$AOSP/bionic
    git -C "$bionic" checkout -q -- libc/arch-arm64/syscalls libc/arch-arm/syscalls
    rm -f "$bionic"/libc/arch-arm64/syscalls/__nb_svc.S "$bionic"/libc/arch-arm/syscalls/__nb_svc.S
    python3.8 "$HERE/patches/bionic/fastpath.py" "$bionic"
    # Undo the emulator audio HAL's rate patch of card R4: since R6 the ROM
    # has its own HAL (device/nestbox/nbox_arm64/audio).
    git -C "$AOSP/device/generic/goldfish" checkout -q -- audio/audio_hw.c
    # The emulator's host clipboard link, from Android 8.0 (card R7).
    git -C "$AOSP/frameworks/base" checkout -q -- \
        services/core/java/com/android/server/clipboard/ClipboardService.java
    python3.8 "$HERE/patches/frameworks_base/clipboard.py" "$AOSP/frameworks/base"
    # su for guest apps behind the virtual phone's setting (card R7).
    git -C "$AOSP/system/extras" checkout -q -- su/su.c
    git -C "$AOSP/system/core" checkout -q -- libcutils/fs_config.c
    python3.8 "$HERE/patches/system/su.py" "$AOSP"
    device_id
    host_vsync
    # eglSwapBuffers after the window is gone.
    git -C "$AOSP/device/generic/goldfish-opengl" checkout -q -- system/egl/egl.cpp \
        system/GLESv1_enc/GLEncoder.cpp system/GLESv2_enc/GL2Encoder.cpp
    python3.8 "$HERE/patches/device_goldfish/swapnull.py" "$AOSP/device/generic/goldfish-opengl/system/egl/egl.cpp"
    encoders "$AOSP/device/generic/goldfish-opengl/system"
    # Music crashed at its start.
    git -C "$AOSP/packages/apps/Music" checkout -q -- src/com/android/music/MediaPlaybackService.java
    python3.8 "$HERE/patches/packages_apps_Music/prefs7.py" "$AOSP/packages/apps/Music"
    no_bluetooth 5
    sound
}

build() {
    [ "$(id -un)" = "$BUILD_USER" ] || die "build runs as $BUILD_USER"
    local target=${1:-nbox_arm64-userdebug}
    case "$target" in
        nbox_*) nestbox_tree ;;
        nbox9_*) nestbox9_tree ;;
        nbox5_*) nestbox5_tree ;;
        nbox4_*) nestbox4_tree ;;
        nbox1[0-9]_*)
            nestbox_new_tree "${target%%-*}"
            # The sandbox has no loop devices for apexd: modules as
            # directories (mkrootfs.py moves them to /apex/<name>). Android
            # 14's init does not know those: its build makes .apex files,
            # which mkrootfs.py unpacks.
            export OVERRIDE_TARGET_FLATTEN_APEX=true OVERRIDE_PRODUCT_COMPRESSED_APEX=false
            case "$target" in nbox14_*|nbox15_*) export OVERRIDE_TARGET_FLATTEN_APEX=false ;; esac
            # Nestbox changes no API; Android 11's test API lint
            # failed on the unchanged tree. Android 15 refuses this.
            case "$target" in nbox15_*) ;; *) export WITHOUT_CHECK_API=true ;; esac ;;
    esac
    cd "$AOSP"
    # Android 5 wants Java 7 (setup installs it).
    case "$(cat .nestbox-tag 2>/dev/null)" in
        android-5.*)
            export PATH=$JDK7/bin:$PATH JAVA_HOME=$JDK7
            python3.8 "$HERE/patches/build_core/java7.py" "$AOSP/build"
            python3.8 "$HERE/patches/build_core/host_as.py" "$AOSP/build" ;;
        # Android 4.4 wants Java 6 (setup installs it) and make 3.81 or
        # 3.82; the system's make 4.1 is used instead (make4.py: 3.82
        # built here crashed). Card E4.
        android-4.*)
            export PATH=$JDK6/bin:$PATH JAVA_HOME=$JDK6
            python3.8 "$HERE/patches/build_core/java7.py" "$AOSP/build" 6
            python3.8 "$HERE/patches/build_core/make4.py" "$AOSP/build" ;;
    esac
    # ccache: in the tree's prebuilts up to Android 9.
    local ccache=prebuilts/misc/linux-x86/ccache/ccache
    if [ -x "$ccache" ]; then
        export USE_CCACHE=1 CCACHE_DIR=$AOSP/.ccache
        "$ccache" -M 50G >/dev/null
    fi
    # The Jack server (Android 7) needs more heap than its default for a
    # full build.
    export JACK_SERVER_VM_ARGUMENTS="-Dfile.encoding=UTF-8 -XX:+TieredCompilation -Xmx6g"
    set +u
    source build/envsetup.sh
    # Android 15 wants the release configuration in the name.
    case "$target" in nbox15_*-*-*) ;; nbox15_*) target=${target%%-*}-ap3a-${target#*-} ;; esac
    lunch "$target"
    set -u
    # make installs and starts the Jack server itself (it reads the heap
    # setting above when it starts the server).
    local t0=$SECONDS
    # fs_config: the host tool `package` reads owners and modes from.
    # INSTALLCLEAN=1 after a change to the product's packages: files of
    # packages taken out stay in out/ otherwise, and end up in the ROM.
    if [ "${INSTALLCLEAN:-0}" = 1 ]; then
        set +u; make installclean; set -u
    fi
    # A fresh build.prop, so every build has its own date: the ROM's
    # version comes from it (rom pack), and the app replaces an installed
    # ROM only with a later one. Android 5.1 kept the first build's.
    rm -f "$AOSP/out/target/product/"*/system/build.prop
    # Android 10 and later copy it from an intermediate one, which is not
    # made again either.
    rm -f "$AOSP/out/target/product/"*/obj/ETC/*_build_prop_intermediates/build.prop
    # envsetup.sh's make wrapper reads unset variables (Android 13: USE_RBE).
    set +u
    local tools=fs_config
    case "$(cat .nestbox-tag 2>/dev/null)" in
        android-security-14.*|android-security-15.*) tools="fs_config debugfs_static" ;;
    esac
    # shellcheck disable=SC2086
    make -j"$JOBS" droid $tools
    set -u
    echo "build done: $target in $(( (SECONDS - t0) / 60 )) min"
}

# One of Nestbox's devices (guest/device/NAME) into the tree, alone: each
# is for one Android version.
device_tree() {
    [ -d "$HERE/device/$1" ] || die "no device tree at $HERE/device/$1"
    mkdir -p "$AOSP/device/nestbox"
    find "$AOSP/device/nestbox" -mindepth 1 -maxdepth 1 ! -name "$1" -exec rm -rf {} +
    rsync -a --delete "$HERE/device/$1/" "$AOSP/device/nestbox/$1/"
}

# A HAL shared by several of Nestbox's devices (guest/hal/NAME) into device
# DEVICE's tree as NAME/: Nestbox's sensors HAL for 4.4, 5.1 and 7.1 (card
# D5; Android 9 has the emulator's).
shared_hal() {
    rsync -a --delete "$HERE/hal/$1/" "$AOSP/device/nestbox/$2/$1/"
}

# Nestbox's Android 7.1 device tree, network app and patches into the tree.
nestbox_tree() {
    device_tree nbox_arm64
    shared_hal sensors nbox_arm64
    bootanimation nbox_arm64
    guest_net
    patches
}

# Nestbox's Android 11 to 15 devices (nbox11_arm64, nbox12_arm64,
# nbox13_arm64, nbox14_arm64, nbox15_arm64): the emulator phone of Google's images, which Nestbox
# boots, with Nestbox's name, boot animation and patches (patches10).
nestbox_new_tree() {
    device_tree "$1"
    bootanimation "$1"
    patches10
}

# The patches for Android 10 and later: the libc fast path (R4) in the
# syscall stub generator (the tree has no stub files any more), su (R7) and
# the phone's frame times: the emulator's composer ticks with them, and
# SurfaceFlinger keeps listening to it.
patches10() {
    local bionic=$AOSP/bionic composer
    git -C "$bionic" checkout -q -- libc/tools/gensyscalls.py
    python3.8 "$HERE/patches/bionic/fastpath.py" "$bionic"
    git -C "$AOSP/system/extras" checkout -q -- su/su.cpp
    git -C "$AOSP/system/core" checkout -q -- libcutils/fs_config.cpp
    python3.8 "$HERE/patches/system/su.py" "$AOSP"
    # Android 11's Settings checks for the adapter itself.
    local gles=device/generic/goldfish-opengl encoder=system/GLESv2_enc/GL2Encoder.cpp
    case "$(cat "$AOSP/.nestbox-tag")" in
        android-security-15.*) gles=hardware/google/gfxstream encoder=guest/GLESv2_enc/GL2Encoder.cpp ;;
    esac
    case "$(cat "$AOSP/.nestbox-tag")" in
        android-12.*|android-13.*|android-security-14.*|android-security-15.*)
            no_bluetooth 12
            # Buffers the GPU wrote, read by mapping.
            git -C "$AOSP/$gles" checkout -q -- "$encoder"
            python3.8 "$HERE/patches/device_goldfish/hostmap.py" "$AOSP/$gles/$encoder" ;;
    esac
    local satellites=gnss/gnss_hw_listener.cpp flinger=Scheduler.cpp
    case "$(cat "$AOSP/.nestbox-tag")" in
        android-11.*) composer=hwc2/EmuHWC2.cpp ;;
        android-12.*) composer=hwc2/Display.cpp ;;
        android-13.*) composer=hwc2/VsyncThread.cpp ;;
        android-security-14.*|android-security-15.*)
            composer=hwc3/VsyncThread.cpp
            satellites=gnss/GnssHwListener.cpp flinger='*Schedule*'
            # Apps made for versions before 6.0 install.
            git -C "$AOSP/frameworks/base" checkout -q -- \
                services/core/java/com/android/server/pm/InstallPackageHelper.java
            python3.8 "$HERE/patches/frameworks_base/oldapps.py" "$AOSP/frameworks/base" ;;
        *) die "no frame times patch for $(cat "$AOSP/.nestbox-tag")" ;;
    esac
    composer=system/$composer
    git -C "$AOSP/device/generic/goldfish-opengl" checkout -q -- "$composer"
    python3.8 "$HERE/patches/device_goldfish/hwcvsync.py" \
        "$AOSP/device/generic/goldfish-opengl/$composer"
    # The satellites of a GPS fix count as used.
    git -C "$AOSP/device/generic/goldfish" checkout -q -- "$satellites"
    python3.8 "$HERE/patches/device_goldfish/satellites.py" \
        "$AOSP/device/generic/goldfish/$satellites"
    # The phone's sensors run only while the guest uses them.
    git -C "$AOSP/device/generic/goldfish" checkout -q -- sensors/multihal_sensors.cpp
    python3.8 "$HERE/patches/device_goldfish/sensoroff.py" \
        "$AOSP/device/generic/goldfish/sensors/multihal_sensors.cpp"
    git -C "$AOSP/frameworks/native" checkout -q -- "services/surfaceflinger/Scheduler/$flinger"
    python3.8 "$HERE/patches/frameworks_native/keeplistening.py" "$AOSP/frameworks/native"
    sound
}

# Nestbox's Android 9 device tree, network app and patches (card E9).
nestbox9_tree() {
    device_tree nbox9_arm64
    bootanimation nbox9_arm64
    guest_net
    patches9
}

# Nestbox's Android 5.1 device tree, network app and patches (card E5).
nestbox5_tree() {
    device_tree nbox5_arm64
    shared_hal sensors nbox5_arm64
    bootanimation nbox5_arm64
    guest_net
    patches5
}

# Nestbox's Android 4.4 device tree and patches (card E4). No NestboxNet:
# it needs API 21 (NetworkAgent). The network is the framework's Ethernet
# tracker instead, given Nestbox's configuration and shown to apps as Wi-Fi
# (ethernet44.py); Wi-Fi and mobile network info is never null
# (connectivity44.py). The GL
# pipe stream reads only what is missing (pipestream44.py), and a GL
# thread's freed state is not used again at its exit (threadinfo44.py).
# GLES 1's glBufferData takes NULL data (bufferdata44.py), vertex arrays
# without data are left out (arrays44.py), games made for Android 1.5 may
# pass ordinary buffers (indirect44.py), and a window that went away gives
# an error, not a crash (swapnull.py, also for 5.1 and 7.1).
# Gralloc gives the CPU buffers the GPU drew: SurfaceFlinger's screenshots
# (gralloc44.py).
# Settings' status screen asks for a phone only where there is mobile data
# (status44.py: the ROM has no TeleService). The 7.1
# patches in their 4.4 forms: the libc fast path (arm only; the helper is
# listed in syscalls.mk), su (the uid check; su is 06755 in 4.4 already) and
# the host clipboard link (the service is in services/java in 4.4).
nestbox4_tree() {
    device_tree nbox4_arm
    shared_hal sensors nbox4_arm
    bootanimation nbox4_arm
    patches4
}

patches4() {
    local bionic=$AOSP/bionic
    git -C "$bionic" checkout -q -- libc/arch-arm/syscalls libc/arch-arm/syscalls.mk
    rm -f "$bionic"/libc/arch-arm/syscalls/__nb_svc.S
    python3.8 "$HERE/patches/bionic/fastpath.py" "$bionic"
    git -C "$AOSP/frameworks/base" checkout -q -- \
        services/java/com/android/server/ClipboardService.java
    python3.8 "$HERE/patches/frameworks_base/clipboard.py" "$AOSP/frameworks/base"
    git -C "$AOSP/system/extras" checkout -q -- su/su.c
    python3.8 "$HERE/patches/system/su.py" "$AOSP"
    git -C "$AOSP/frameworks/base" checkout -q -- core/java/android/net/EthernetDataTracker.java
    python3.8 "$HERE/patches/frameworks_base/ethernet44.py" "$AOSP/frameworks/base"
    git -C "$AOSP/frameworks/base" checkout -q -- services/java/com/android/server/ConnectivityService.java
    python3.8 "$HERE/patches/frameworks_base/connectivity44.py" "$AOSP/frameworks/base"
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/OpenglSystemCommon/QemuPipeStream.cpp
    python3.8 "$HERE/patches/device_goldfish/pipestream44.py" "$AOSP/device/generic/goldfish"
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/OpenglSystemCommon/ThreadInfo.cpp
    python3.8 "$HERE/patches/device_goldfish/threadinfo44.py" "$AOSP/device/generic/goldfish"
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/GLESv1_enc/gl_enc.cpp
    python3.8 "$HERE/patches/device_goldfish/bufferdata44.py" "$AOSP/device/generic/goldfish"
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/gralloc/gralloc.cpp
    python3.8 "$HERE/patches/device_goldfish/gralloc44.py" "$AOSP/device/generic/goldfish"
    git -C "$AOSP/packages/apps/Settings" checkout -q -- \
        src/com/android/settings/deviceinfo/Status.java AndroidManifest.xml
    python3.8 "$HERE/patches/packages_apps_Settings/status44.py" "$AOSP/packages/apps/Settings"
    git -C "$AOSP/frameworks/base" checkout -q -- core/jni/com_google_android_gles_jni_GLImpl.cpp
    python3.8 "$HERE/patches/frameworks_base/indirect44.py" "$AOSP/frameworks/base"
    device_id
    host_vsync
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/shared/OpenglCodecCommon/GLClientState.cpp \
        opengl/system/GLESv1_enc/GLEncoder.cpp opengl/system/GLESv2_enc/GL2Encoder.cpp
    python3.8 "$HERE/patches/device_goldfish/arrays44.py" "$AOSP/device/generic/goldfish"
    encoders "$AOSP/device/generic/goldfish/opengl/system"
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/egl/egl.cpp
    python3.8 "$HERE/patches/device_goldfish/swapnull.py" "$AOSP/device/generic/goldfish/opengl/system/egl/egl.cpp"
    sound
    avc_decoder 4
}

# Sound fixes for all versions: OpenSL ES's end-of-sound callback without the
# player's lock, and two threads writing to one AudioTrack.
sound() {
    git -C "$AOSP/frameworks/av" checkout -q -- 'media/lib*/AudioTrackShared.cpp'
    python3.8 "$HERE/patches/frameworks_av/writers.py" "$AOSP/frameworks/av"
    git -C "$AOSP/frameworks/wilhelm" checkout -q -- src/android/AudioPlayer_to_android.cpp
    python3.8 "$HERE/patches/frameworks_wilhelm/headatend.py" "$AOSP/frameworks/wilhelm"
}

# H.264 Main and High profile for Android 4.4 and 5.1 ($1: 4 or 5): the
# decoder library of Android 7.1.2, fetched once, and Android 6's component.
AVC_TAG=android-7.1.2_r39
AVC_COMMIT=7dd54e1e6705f592813b911e49db874984e3a24a
avc_decoder() {
    local lib=$AOSP/external/libavc
    if [ ! -d "$lib/.git" ]; then
        rm -rf "$lib"
        git clone -q --depth 1 -b "$AVC_TAG" https://android.googlesource.com/platform/external/libavc "$lib"
    fi
    [ "$(git -C "$lib" rev-parse HEAD)" = "$AVC_COMMIT" ] || die "$lib is not $AVC_TAG"
    git -C "$lib" checkout -q -- .
    git -C "$AOSP/frameworks/av" checkout -q -- media/libstagefright/omx
    python3.8 "$HERE/patches/frameworks_av/avcdec.py" "$AOSP" "$1"
}

# SurfaceFlinger's ticks from the phone's display (4.4, 5.1, 7.1).
host_vsync() {
    git -C "$AOSP/frameworks/native" checkout -q -- 'services/surfaceflinger/DisplayHardware/HWComposer*.cpp'
    python3.8 "$HERE/patches/frameworks_native/vsync.py" "$AOSP/frameworks/native"
}

# A device number for apps, without a phone.
device_id() {
    git -C "$AOSP/frameworks/base" checkout -q -- telephony/java/android/telephony/TelephonyManager.java
    python3.8 "$HERE/patches/frameworks_base/deviceid.py" "$AOSP/frameworks/base"
}

# glDrawArrays with a negative count, glDrawElements without indices,
# glDeleteBuffers of a bound buffer:
# the encoders under $1, on files the caller checked out.
encoders() {
    python3.8 "$HERE/patches/device_goldfish/encoders.py" "$1/GLESv1_enc/GLEncoder.cpp" "$1/GLESv2_enc/GL2Encoder.cpp"
}

# Settings' Bluetooth screens without an adapter; $1 as bluetooth.py takes it.
no_bluetooth() {
    git -C "$AOSP/packages/apps/Settings" checkout -q -- \
        src/com/android/settings/bluetooth src/com/android/settings/connecteddevice 2>/dev/null \
        || git -C "$AOSP/packages/apps/Settings" checkout -q -- src/com/android/settings/bluetooth
    python3.8 "$HERE/patches/packages_apps_Settings/bluetooth.py" "$AOSP/packages/apps/Settings" "$1"
}

# Android 5.1's versions of the 7.1 patches: the libc fast path (R4; the
# same list, some wrappers under older names), su (R7; the mode table is a
# header in 5.1) and the host clipboard link (R7; applies unchanged).
patches5() {
    local bionic=$AOSP/bionic
    git -C "$bionic" checkout -q -- libc/arch-arm64/syscalls libc/arch-arm/syscalls
    rm -f "$bionic"/libc/arch-arm64/syscalls/__nb_svc.S "$bionic"/libc/arch-arm/syscalls/__nb_svc.S
    python3.8 "$HERE/patches/bionic/fastpath.py" "$bionic"
    git -C "$AOSP/frameworks/base" checkout -q -- \
        services/core/java/com/android/server/clipboard/ClipboardService.java
    python3.8 "$HERE/patches/frameworks_base/clipboard.py" "$AOSP/frameworks/base"
    git -C "$AOSP/system/extras" checkout -q -- su/su.c
    git -C "$AOSP/system/core" checkout -q -- include/private/android_filesystem_config.h
    python3.8 "$HERE/patches/system/su.py" "$AOSP"
    device_id
    host_vsync
    # eglSwapBuffers after the window is gone.
    git -C "$AOSP/device/generic/goldfish" checkout -q -- opengl/system/egl/egl.cpp \
        opengl/system/GLESv1_enc/GLEncoder.cpp opengl/system/GLESv2_enc/GL2Encoder.cpp
    python3.8 "$HERE/patches/device_goldfish/swapnull.py" "$AOSP/device/generic/goldfish/opengl/system/egl/egl.cpp"
    encoders "$AOSP/device/generic/goldfish/opengl/system"
    no_bluetooth 5
    sound
    avc_decoder 5
}

# Android 9's versions of the 7.1 patches: the libc fast path (R4) and su
# (R7). The host clipboard link is in Android 9 already.
patches9() {
    local bionic=$AOSP/bionic
    git -C "$bionic" checkout -q -- libc/arch-arm64/syscalls libc/arch-arm/syscalls
    rm -f "$bionic"/libc/arch-arm64/syscalls/__nb_svc.S "$bionic"/libc/arch-arm/syscalls/__nb_svc.S
    python3.8 "$HERE/patches/bionic/fastpath.py" "$bionic"
    git -C "$AOSP/system/extras" checkout -q -- su/su.cpp
    git -C "$AOSP/system/core" checkout -q -- libcutils/fs_config.cpp
    python3.8 "$HERE/patches/system/su.py" "$AOSP"
    # The composer's ticks from the phone's display.
    git -C "$AOSP/device/generic/goldfish" checkout -q -- hwcomposer/hwcomposer.cpp
    python3.8 "$HERE/patches/device_goldfish/hwcvsync.py" \
        "$AOSP/device/generic/goldfish/hwcomposer/hwcomposer.cpp"
    # GL contexts destroyed while current went on living on the host.
    git -C "$AOSP/device/generic/goldfish-opengl" checkout -q -- system/egl/egl.cpp
    python3.8 "$HERE/patches/device_goldfish/deadcontext.py" "$AOSP/device/generic/goldfish-opengl/system/egl/egl.cpp"
    # And window surfaces.
    python3.8 "$HERE/patches/device_goldfish/pendingsurface.py" "$AOSP/device/generic/goldfish-opengl/system/egl/egl.cpp"
    no_bluetooth 9
    sound
}

# The boot animation (drawn by the 7.1 device's make.py; the format is the
# same in Android 9) into device NAME.
bootanimation() {
    mkdir -p "$AOSP/device/nestbox/$1/bootanimation"
    python3.8 "$HERE/device/nbox_arm64/bootanimation/make.py" \
        "$AOSP/device/nestbox/$1/bootanimation/bootanimation.zip"
}

# The guest network app (guest-net, card R7) as packages/apps/NestboxNet.
guest_net() {
    local net=$HERE/../guest-net
    [ -f "$net/Android.mk" ] || die "no guest network app at $net"
    mkdir -p "$AOSP/packages/apps/NestboxNet"
    rsync -a --delete --exclude build --exclude '*.kts' "$net/" "$AOSP/packages/apps/NestboxNet/"
    # aapt wants the package in the manifest; Gradle takes it from its
    # namespace and refuses it there.
    sed -i 's|<manifest xmlns:android="http://schemas.android.com/apk/res/android">|<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.nestbox.guest.net" android:versionCode="1" android:versionName="1">|' \
        "$AOSP/packages/apps/NestboxNet/src/main/AndroidManifest.xml"
    grep -q 'package="org.nestbox.guest.net"' "$AOSP/packages/apps/NestboxNet/src/main/AndroidManifest.xml" \
        || die "NestboxNet manifest patch did not apply"
    # Android 5's aapt does not know the direct-boot attribute (Android 7).
    case "$(cat "$AOSP/.nestbox-tag" 2>/dev/null)" in
        android-5.*) sed -i '/android:directBootAware=/d' \
            "$AOSP/packages/apps/NestboxNet/src/main/AndroidManifest.xml" ;;
    esac
}

package() {
    [ "$(id -un)" = "$BUILD_USER" ] || die "package runs as $BUILD_USER"
    local device=${1:-nbox_arm64}
    local product=$AOSP/out/target/product/$device
    local tool=$AOSP/out/host/linux-x86/bin/fs_config
    local out=$AOSP/out/nestbox/$device
    [ -f "$product/system/build.prop" ] || die "no build in $product; run build first"
    [ -x "$tool" ] || die "no $tool; run build first"
    rm -rf "$out"
    python3.8 "$HERE/mkrootfs.py" "$product" "$tool" "$out"
    zstd -q -T0 -19 --rm "$out/rootfs.tar" -o "$out/rootfs.tar.zst"
    echo "package done: $out ($(du -h "$out/rootfs.tar.zst" | cut -f1))"
}

case "${1:-}" in
    setup) setup ;;
    sync) sync ;;
    build) shift; build "$@" ;;
    package) shift; package "$@" ;;
    *) die "usage: build.sh setup | sync | build [TARGET] | package [DEVICE]" ;;
esac
