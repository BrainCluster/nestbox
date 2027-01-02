#!/usr/bin/env python3
"""Nestbox build and on-device test driver.

    python tools/nb.py doctor
    python tools/nb.py build [--target-sdk N] [--no-apk]
    python tools/nb.py install [--target-sdk N]
    python tools/nb.py test <program> [--mode shell|app|both] [--abi arm64|arm32|both]
                                      [--target-sdk N] [--service] [--timeout S] [-- args...]
    python tools/nb.py logcat | shell | root <command>

Test programs are the binaries of runtime/nb-testbins. They print TAP.
"shell" mode runs them from /data/local/tmp as the adb shell user.
"app" mode runs them inside the installed debug app's sandbox.
"""
from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUNTIME = ROOT / "runtime"
JNILIBS = ROOT / "app" / "src" / "main" / "jniLibs" / "arm64-v8a"
BASE_PKG = "org.nestbox.app"
DEVICE_TMP = "/data/local/tmp/nb"
NDK_API = "29"

# Rust target triple and the suffix its binaries get inside the APK. The app is
# a 64-bit app, so its nativeLibraryDir is the arm64 one; 32-bit programs are
# shipped next to the 64-bit ones under a different name.
ABIS = {
    "arm64": ("aarch64-linux-android", "arm64-v8a", ""),
    "arm32": ("armv7-linux-androideabi", "armeabi-v7a", "_32"),
}


def die(msg: str) -> "NoReturn":
    print(f"nb: {msg}", file=sys.stderr)
    sys.exit(2)


# --------------------------------------------------------------------------
# Tool discovery
# --------------------------------------------------------------------------

def sdk_root() -> Path:
    for var in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        if os.environ.get(var):
            return Path(os.environ[var])
    lp = ROOT / "local.properties"
    if lp.exists():
        for line in lp.read_text().splitlines():
            if line.startswith("sdk.dir="):
                return Path(line.split("=", 1)[1].replace("\\:", ":").replace("\\\\", "\\"))
    die("Android SDK not found: set ANDROID_HOME or sdk.dir in local.properties")


def ndk_root() -> Path:
    if os.environ.get("ANDROID_NDK_HOME"):
        return Path(os.environ["ANDROID_NDK_HOME"])
    ndks = sorted((sdk_root() / "ndk").glob("*"))
    if not ndks:
        die("no NDK under the SDK; install one with sdkmanager")
    return ndks[-1]


def adb_path() -> str:
    exe = "adb.exe" if os.name == "nt" else "adb"
    p = sdk_root() / "platform-tools" / exe
    return str(p) if p.exists() else (shutil.which("adb") or die("adb not found"))


def tool_env() -> dict:
    env = dict(os.environ)
    env["ANDROID_NDK_HOME"] = str(ndk_root())
    env["ANDROID_HOME"] = str(sdk_root())
    cargo_bin = Path.home() / ".cargo" / "bin"
    env["PATH"] = str(cargo_bin) + os.pathsep + env.get("PATH", "")
    # Stops Git Bash on Windows from rewriting /data/... arguments.
    env["MSYS_NO_PATHCONV"] = "1"
    return env


def run(cmd, cwd=None, check=True, capture=False, timeout=None, env=None):
    env = {**tool_env(), **(env or {})}
    # Windows resolves the program with the parent's PATH, not the child's.
    cmd = [shutil.which(str(cmd[0]), path=env["PATH"]) or str(cmd[0]), *map(str, cmd[1:])]
    r = subprocess.run(cmd, cwd=cwd, env=env, text=True, timeout=timeout,
                       stdout=subprocess.PIPE if capture else None,
                       stderr=subprocess.STDOUT if capture else None,
                       encoding="utf-8", errors="replace")
    if check and r.returncode != 0:
        if capture:
            print(r.stdout)
        die(f"command failed ({r.returncode}): {' '.join(map(str, cmd))}")
    return r


def adb(*args, check=True, capture=True, timeout=None) -> str:
    r = run([adb_path(), *args], check=check, capture=capture, timeout=timeout)
    return (r.stdout or "").replace("\r\n", "\n")


def sh(command: str, check=True, timeout=None) -> str:
    return adb("shell", command, check=check, timeout=timeout)


def root(command: str, check=True, timeout=None) -> str:
    quoted = command.replace("'", "'\\''")
    return sh(f"su -c '{quoted}'", check=check, timeout=timeout)


def pkg_name(target_sdk: int | None) -> str:
    return BASE_PKG if target_sdk is None else f"{BASE_PKG}.t{target_sdk}"


# --------------------------------------------------------------------------
# doctor
# --------------------------------------------------------------------------

def cmd_doctor(_args) -> int:
    print(f"sdk          {sdk_root()}")
    print(f"ndk          {ndk_root()}")
    env = tool_env()
    for tool in ("cargo", "cargo-ndk"):
        print(f"{tool:<12} {shutil.which(tool, path=env['PATH']) or 'MISSING'}")
    devices = [l for l in adb("devices").splitlines()[1:] if l.strip()]
    if not devices:
        print("device       NONE CONNECTED")
        return 1
    props = {
        "model": "getprop ro.product.model",
        "android": "getprop ro.build.version.release",
        "sdk": "getprop ro.build.version.sdk",
        "abis": "getprop ro.product.cpu.abilist",
        "page size": "getconf PAGE_SIZE",
        "kernel": "uname -r",
        "selinux": "getenforce",
        "phantom max": "device_config get activity_manager max_phantom_processes",
        "free /data": "df -h /data | tail -1 | awk '{print $4}'",
    }
    for name, c in props.items():
        print(f"{name:<12} {sh(c, check=False).strip()}")
    r = sh("su -c id", check=False).strip()
    print(f"{'root':<12} {'yes' if 'uid=0' in r else 'NO (' + r + ')'}")
    return 0


# --------------------------------------------------------------------------
# build / install
# --------------------------------------------------------------------------

def is_elf(p: Path) -> bool:
    try:
        with open(p, "rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def built_programs(abi: str) -> dict[str, Path]:
    triple = ABIS[abi][0]
    out = RUNTIME / "target" / triple / "release"
    return {p.name: p for p in out.iterdir()
            if p.is_file() and p.suffix == "" and is_elf(p)} if out.exists() else {}


def lib_name(program: str, abi: str) -> str:
    return f"lib{program.replace('-', '_')}{ABIS[abi][2]}.so"


def rust_flags() -> dict:
    """Reproducible native programs (card R8, docs/specs/release.md): the
    machine's paths (the checkout, Cargo's registry) are written as fixed
    ones into panic messages. These flags replace runtime/.cargo/config.toml's
    per-target ones, so they repeat them."""
    cargo_home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    flags = ["-C", "link-arg=-Wl,-z,max-page-size=16384",
             f"--remap-path-prefix={ROOT}=/nestbox",
             f"--remap-path-prefix={cargo_home}=/cargo"]
    return {"CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}


def build_runtime() -> None:
    targets = []
    for _triple, ndk_abi, _ in ABIS.values():
        targets += ["-t", ndk_abi]
    run(["cargo", "ndk", *targets, "--platform", NDK_API, "build", "--release"], cwd=RUNTIME, env=rust_flags())

    if JNILIBS.exists():
        shutil.rmtree(JNILIBS)
    JNILIBS.mkdir(parents=True)
    for abi in ABIS:
        for name, path in built_programs(abi).items():
            shutil.copyfile(path, JNILIBS / lib_name(name, abi))
    # A library for the guest, not a program (docs/specs/audio.md section 2.3).
    alsa = "libnb_tinyalsa.so"
    shutil.copyfile(RUNTIME / "target" / ABIS["arm64"][0] / "release" / alsa, JNILIBS / alsa)
    shutil.copyfile(build_a32(), JNILIBS / "libnb_a32.so")
    for lib in build_swiftshader():
        # SwiftShader's EGL on Android looks for its OpenGL ES 1 library as
        # libGLESv1_CM_swiftshader.so; CMake names it libGLES_CM_swiftshader.so.
        name = lib.name.removesuffix(".stripped").replace("libGLES_CM_", "libGLESv1_CM_")
        shutil.copyfile(lib, JNILIBS / name)
    for lib in build_angle():
        shutil.copyfile(lib, JNILIBS / lib.name)
    print(f"packaged {len(list(JNILIBS.iterdir()))} native programs into {JNILIBS}")


A32_DIR = RUNTIME / "nb-a32"


def build_a32() -> Path:
    """nb-a32 (cards Y0-Y10, docs/specs/arm32-translation.md): C++ with
    Dynarmic, built with the SDK's CMake and the NDK, stripped. Source paths
    are mapped to fixed ones, as for the Rust programs (card R8)."""
    dyn = A32_DIR / "third_party" / "dynarmic"
    if not (dyn / "CMakeLists.txt").exists():
        die("nb-a32's submodules are missing: git submodule update --init")
    # Nestbox's changes to Dynarmic, applied to the pinned checkout once.
    # A series: a patch may change lines next to an earlier one's, so only
    # the newest applied one reverses cleanly. The newest that reverses marks
    # how far the series is applied; the rest are applied after it.
    patches = sorted((A32_DIR / "dynarmic-patches").glob("*.patch"))
    done = 0
    for i in range(len(patches), 0, -1):
        if subprocess.run(["git", "-C", str(dyn), "apply", "--reverse", "--check", str(patches[i - 1])],
                          capture_output=True).returncode == 0:
            done = i
            break
    for patch in patches[done:]:
        run(["git", "-C", str(dyn), "apply", str(patch)], cwd=ROOT)
    exe = ".exe" if os.name == "nt" else ""
    cmake_bin = sdk_root() / "cmake" / "3.31.6" / "bin"
    ndk = ndk_root()
    out = ROOT / "build" / "a32-cmake"
    prefix_map = f"-ffile-prefix-map={ROOT}=/nestbox"
    if not (out / "build.ninja").exists():
        run([str(cmake_bin / f"cmake{exe}"), "-S", str(A32_DIR), "-B", str(out), "-G", "Ninja",
             f"-DCMAKE_MAKE_PROGRAM={cmake_bin / f'ninja{exe}'}",
             f"-DCMAKE_TOOLCHAIN_FILE={ndk / 'build' / 'cmake' / 'android.toolchain.cmake'}",
             "-DANDROID_ABI=arm64-v8a", f"-DANDROID_PLATFORM=android-{NDK_API}", "-DANDROID_STL=c++_static",
             "-DCMAKE_BUILD_TYPE=Release", f"-DCMAKE_CXX_FLAGS={prefix_map}", f"-DCMAKE_C_FLAGS={prefix_map}",
             f"-DNB_DYNARMIC_DIR={A32_DIR / 'third_party' / 'dynarmic'}",
             f"-DBoost_INCLUDE_DIR={A32_DIR / 'third_party' / 'ext-boost'}"], cwd=ROOT)
    run([str(cmake_bin / f"cmake{exe}"), "--build", str(out), "--target", "nb-a32"], cwd=ROOT)
    host = "windows-x86_64" if os.name == "nt" else "linux-x86_64"
    strip = ndk / "toolchains" / "llvm" / "prebuilt" / host / "bin" / f"llvm-strip{exe}"
    stripped = out / "nb-a32.stripped"
    run([str(strip), "-o", str(stripped), str(out / "nb-a32")], cwd=ROOT)
    return stripped


# SwiftShader (card G15, renderer/README.md): the CPU's OpenGL ES for the
# renderer when the phone's GPU cannot run it, and for Android 8 and later,
# whose surfaceflinger needs OpenGL ES 2, when the virtual phone renders in
# software. The last version with its OpenGL ES 1 and 2 libraries (March
# 2021; it removed them in April 2021). Its JIT is LLVM 10, which has arm64.
SWIFTSHADER_URL = "https://swiftshader.googlesource.com/SwiftShader"
SWIFTSHADER_COMMIT = "4c0f888d7ef87a06dc7e6f01c3a9341aa8a826bf"
SWIFTSHADER_LIBS = ("libEGL_swiftshader.so", "libGLESv2_swiftshader.so", "libGLES_CM_swiftshader.so")


def build_swiftshader() -> list[Path]:
    """SwiftShader's EGL and OpenGL ES libraries for arm64, built with the
    SDK's CMake and the NDK from the pinned commit plus Nestbox's patches
    (renderer/swiftshader-patches), stripped. The first build takes a while
    (LLVM); later ones are incremental."""
    src = ROOT / "build" / "ext" / "swiftshader"
    if not (src / "CMakeLists.txt").exists():
        src.parent.mkdir(parents=True, exist_ok=True)
        run(["git", "clone", "-q", "--filter=blob:none", "--no-checkout", SWIFTSHADER_URL, str(src)], cwd=ROOT)
    head = subprocess.run(["git", "-C", str(src), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    if head != SWIFTSHADER_COMMIT:
        run(["git", "-C", str(src), "-c", "advice.detachedHead=false", "checkout", "-q", "-f", SWIFTSHADER_COMMIT],
            cwd=ROOT)
    for patch in sorted((ROOT / "renderer" / "swiftshader-patches").glob("*.patch")):
        if subprocess.run(["git", "-C", str(src), "apply", "--reverse", "--check", str(patch)],
                          capture_output=True).returncode != 0:
            run(["git", "-C", str(src), "apply", str(patch)], cwd=ROOT)
    exe = ".exe" if os.name == "nt" else ""
    cmake_bin = sdk_root() / "cmake" / "3.31.6" / "bin"
    ndk = ndk_root()
    out = ROOT / "build" / "ss-arm64"
    prefix_map = f"-ffile-prefix-map={ROOT}=/nestbox"
    if not (out / "build.ninja").exists():
        run([str(cmake_bin / f"cmake{exe}"), "-S", str(src), "-B", str(out), "-G", "Ninja",
             f"-DCMAKE_MAKE_PROGRAM={cmake_bin / f'ninja{exe}'}",
             f"-DCMAKE_TOOLCHAIN_FILE={ndk / 'build' / 'cmake' / 'android.toolchain.cmake'}",
             "-DANDROID_ABI=arm64-v8a", "-DANDROID_PLATFORM=android-29", "-DCMAKE_BUILD_TYPE=Release",
             f"-DCMAKE_CXX_FLAGS={prefix_map}", f"-DCMAKE_C_FLAGS={prefix_map}",
             "-DCMAKE_SHARED_LINKER_FLAGS=-landroid -llog",
             "-DSWIFTSHADER_BUILD_VULKAN=OFF", "-DSWIFTSHADER_BUILD_TESTS=OFF", "-DSWIFTSHADER_BUILD_PVR=OFF",
             "-DSWIFTSHADER_WARNINGS_AS_ERRORS=OFF", "-DREACTOR_BACKEND=LLVM"], cwd=ROOT)
    run([str(cmake_bin / f"cmake{exe}"), "--build", str(out), "--target", "libEGL", "libGLESv2", "libGLES_CM"],
        cwd=ROOT)
    host = "windows-x86_64" if os.name == "nt" else "linux-x86_64"
    strip = ndk / "toolchains" / "llvm" / "prebuilt" / host / "bin" / f"llvm-strip{exe}"
    libs = []
    for name in SWIFTSHADER_LIBS:
        stripped = out / f"{name}.stripped"
        run([str(strip), "-o", str(stripped), str(out / name)], cwd=ROOT)
        libs.append(stripped)
    return libs


# ANGLE (docs/specs/display-input.md 9.1, renderer/README.md): on a Mali GPU
# with an Android 12+ guest the renderer draws through ANGLE on Vulkan
# instead of the phone's OpenGL ES driver, which draws the guest's layers
# wrongly there. Built from a pinned ANGLE revision; ANGLE's Android build
# needs depot_tools (gclient, gn, autoninja) and so Linux.
ANGLE_URL = "https://chromium.googlesource.com/angle/angle.git"
ANGLE_COMMIT = "1166eec4c0b125e9e945196acfc549983ef72b18"
ANGLE_LIBS = ("libEGL_angle.so", "libGLESv2_angle.so", "libGLESv1_CM_angle.so")
ANGLE_GN_ARGS = ('target_os="android" target_cpu="arm64" is_component_build=false '
                 'is_debug=false angle_enable_vulkan=true')


def angle_stamp() -> str:
    """What the libraries in build/angle-arm64 were built from: the commit
    and the GN arguments. A cached build with another stamp is not used."""
    return f"{ANGLE_COMMIT}\n{ANGLE_GN_ARGS}\n"


def angle_cache_key() -> str:
    """The CI cache key for build/angle-arm64: from angle_stamp(), hashed
    because a cache key cannot hold the GN arguments' quotes and spaces."""
    return "angle-" + hashlib.sha256(angle_stamp().encode()).hexdigest()[:24]


def build_angle() -> list[Path]:
    """ANGLE's EGL and OpenGL ES libraries for arm64, built from the pinned
    ANGLE commit and its DEPS on Vulkan, stripped. `fetch angle` puts the
    source in build/ext/angle, then gclient sync gets the revision's
    dependencies and GN/Ninja build libEGL, libGLESv2 and libGLESv1_CM
    (output names lib*_angle.so on Android). Needs Linux and depot_tools;
    the first build takes a while, later ones are incremental."""
    src = ROOT / "build" / "ext" / "angle"
    out = src / "out" / "Android"
    final = ROOT / "build" / "angle-arm64"
    cached = [final / name for name in ANGLE_LIBS]
    stamp = final / "stamp"
    if all(p.is_file() for p in cached) and stamp.is_file() and stamp.read_text(encoding="utf-8") == angle_stamp():
        return cached
    if sys.platform != "linux":
        # A Linux build leaves the stripped libraries here; other hosts can
        # still package them into an APK, but cannot build ANGLE themselves.
        if all(p.is_file() for p in cached):
            print("nb: ANGLE libraries in build/angle-arm64 were built from another ANGLE commit or GN "
                  "arguments; rebuild them on Linux. The APK will use the phone's GL driver",
                  file=sys.stderr)
            return []
        print("nb: ANGLE libraries not built: ANGLE's Android build needs Linux with depot_tools; "
              "the APK will use the phone's GL driver", file=sys.stderr)
        return []
    for tool in ("gclient", "gn", "autoninja"):
        if not shutil.which(tool):
            die(f"{tool} not found: install depot_tools and add it to PATH")
    if not (src / ".gclient").exists():
        src.mkdir(parents=True, exist_ok=True)
        run(["fetch", "angle"], cwd=src)
        with open(src / ".gclient", "a", encoding="utf-8") as f:
            f.write("target_os = ['android']\n")
    head = subprocess.run(["git", "-C", str(src), "rev-parse", "HEAD"],
                          capture_output=True, text=True).stdout.strip()
    # The checkout is checked at every build, not only when build.ninja is
    # missing: changing ANGLE_COMMIT must not build the old revision.
    synced = False
    if head != ANGLE_COMMIT:
        # A previous source checkout may itself be shallow. Fetch the target
        # before checkout so changing ANGLE_COMMIT works without deleting it.
        run(["git", "-C", str(src), "fetch", "--depth", "1", "origin", ANGLE_COMMIT], cwd=ROOT)
        run(["git", "-C", str(src), "-c", "advice.detachedHead=false", "checkout", "-q", "-f", ANGLE_COMMIT],
            cwd=ROOT)
        run(["gclient", "sync", "-D", "--no-history", "--shallow"], cwd=src)
        synced = True
    elif not (out / "build.ninja").exists():
        run(["gclient", "sync", "-D", "--no-history", "--shallow"], cwd=src)
        synced = True
    # gn gen remembers nothing about the arguments in build.ninja, so keep
    # what the directory was generated with: another ANGLE_GN_ARGS runs
    # gn gen again (Ninja then rebuilds what changed).
    args = out / "nb-args.txt"
    if (synced or not (out / "build.ninja").exists() or not args.is_file()
            or args.read_text(encoding="utf-8") != ANGLE_GN_ARGS + "\n"):
        run(["gn", "gen", str(out), f"--args={ANGLE_GN_ARGS}"], cwd=src)
        out.mkdir(parents=True, exist_ok=True)
        args.write_text(ANGLE_GN_ARGS + "\n", encoding="utf-8")
    run(["autoninja", "-C", str(out), "libEGL", "libGLESv2", "libGLESv1_CM"], cwd=src)
    strip = next(iter(sorted((src / "third_party" / "android_toolchain" / "ndk").rglob("llvm-strip"))), None)
    final.mkdir(parents=True, exist_ok=True)
    libs = []
    for name in ANGLE_LIBS:
        dst = final / name
        if strip:
            run([str(strip), "--strip-unneeded", "-o", str(dst), str(out / name)], cwd=ROOT)
        else:
            shutil.copyfile(out / name, dst)
        libs.append(dst)
    stamp.write_text(angle_stamp(), encoding="utf-8")
    return libs


def gradlew() -> str:
    return str(ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew"))


def cmd_build(args) -> int:
    build_runtime()
    if not args.no_apk:
        cmd = [gradlew(), "assembleDebug", "-q"]
        if args.target_sdk:
            cmd.append(f"-PnbTargetSdk={args.target_sdk}")
        run(cmd, cwd=ROOT)
        print(f"apk: {apk_path()}")
    return 0


def apk_path() -> Path:
    return ROOT / "app" / "build" / "outputs" / "apk" / "debug" / "app-debug.apk"


def install_apk(*flags: str) -> str:
    """`adb install -r -g`, or without -g where the phone refuses it: HyperOS
    lets adb grant runtime permissions only with its "USB debugging (Security
    settings)" switch on. The app then asks for them itself."""
    apk = flags[-1]
    out = adb("install", "-r", "-g", *flags, check=False)
    if "INSTALL_GRANT_RUNTIME_PERMISSIONS" in out:
        print("nb: the phone refuses -g; installing without granting permissions")
        out = adb("install", "-r", *flags[:-1], apk, check=False)
    return out


def cmd_install(args) -> int:
    # --bypass-low-target-sdk-block lets spike S1 install old target SDK builds.
    out = install_apk("--bypass-low-target-sdk-block", str(apk_path()))
    print(out.strip())
    return 0 if "Success" in out else 1


def cmd_instrument(args) -> int:
    """Runs the app's instrumentation tests (app/src/androidTest) on the
    phone. Never use Gradle's connectedAndroidTest for this: it uninstalls
    the app afterwards, which deletes every container. Here both APKs are
    installed with `adb install -r`, which keeps the app's data."""
    gradlew = ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew")
    run([str(gradlew), "-q", ":app:assembleDebug", ":app:assembleDebugAndroidTest"], cwd=ROOT)
    test_apk = ROOT / "app" / "build" / "outputs" / "apk" / "androidTest" / "debug" / "app-debug-androidTest.apk"
    for apk in (apk_path(), test_apk):
        out = install_apk("-t", str(apk))
        if "Success" not in out:
            print(out.strip())
            return 1
    cmd = ["shell", "am", "instrument", "-w", "-r"]
    if args.cls:
        cmd += ["-e", "class", args.cls]
    for kv in args.arg or []:
        key, _, value = kv.partition("=")
        cmd += ["-e", key, value]
    out = adb(*cmd, f"{BASE_PKG}.test/androidx.test.runner.AndroidJUnitRunner", check=False,
              timeout=args.timeout)
    # `am instrument -r` prints one status block per test start and end:
    # INSTRUMENTATION_STATUS: key=value lines, then
    # INSTRUMENTATION_STATUS_CODE: 1 (start), 0 (pass), -2 (fail), -1 (error), -3 (ignored),
    # -4 (an assumption failed: skipped, as JUnit counts it).
    tests, failures, fields = 0, [], {}
    for line in out.splitlines():
        m = re.match(r"INSTRUMENTATION_STATUS: (\w+)=(.*)", line)
        if m:
            key = m.group(1)
            fields[key] = m.group(2)
            continue
        m = re.match(r"INSTRUMENTATION_STATUS_CODE: (-?\d+)", line)
        if m:
            code = m.group(1)
            if code != "1":
                tests += 1
                name = f"{fields.get('class', '?').rsplit('.', 1)[-1]}.{fields.get('test', '?')}"
                skipped = code in ("-3", "-4")
                word = "ok" if code == "0" or skipped else "not ok"
                print(f"{word} {tests} - {name}{' # SKIP' if skipped else ''}")
                if word == "not ok":
                    failures.append(name)
            fields = {}
        elif fields.get("stack") is not None and not line.startswith("INSTRUMENTATION"):
            if len(fields["stack"]) < 1500:
                fields["stack"] += "\n" + line
    if failures:
        # The stack traces are in the raw output.
        print(out[-4000:])
    ok = "OK (" in out and not failures
    print(f"=== instrument: {'PASS' if ok else 'FAIL'} {tests} tests, {len(failures)} failed")
    if not ok and tests == 0:
        print(out[-3000:])
    return 0 if ok else 1


# --------------------------------------------------------------------------
# test
# --------------------------------------------------------------------------

def parse_tap(text: str) -> tuple[int, int, bool]:
    """Returns (passed, failed, plan_ok)."""
    passed = len(re.findall(r"^ok \d+", text, re.M))
    failed = len(re.findall(r"^not ok \d+", text, re.M))
    m = re.search(r"^1\.\.(\d+)", text, re.M)
    return passed, failed, bool(m) and int(m.group(1)) == passed + failed


def report(label: str, text: str, exit_code) -> bool:
    passed, failed, plan_ok = parse_tap(text)
    ok = failed == 0 and plan_ok and str(exit_code) == "0"
    print(f"--- {label}")
    print(text.rstrip())
    why = "" if ok else f" (exit={exit_code}, plan_ok={plan_ok})"
    print(f"=== {label}: {'PASS' if ok else 'FAIL'} {passed} ok, {failed} not ok{why}")
    return ok


def run_shell_mode(program: str, abi: str, extra: list[str], timeout: int):
    src = built_programs(abi).get(program) or die(f"{program} ({abi}) not built")
    dst = f"{DEVICE_TMP}/{program}{ABIS[abi][2]}"
    sh(f"mkdir -p {DEVICE_TMP}")
    adb("push", str(src), dst)
    out = sh(f"chmod 755 {dst}; cd {DEVICE_TMP}; NB_DATA_DIR={DEVICE_TMP} NB_NATIVE_DIR={DEVICE_TMP} "
             f"{dst} {' '.join(extra)} 2>&1; echo NB_EXIT=$?", check=False, timeout=timeout)
    m = re.search(r"NB_EXIT=(\d+)\s*$", out)
    return out[: m.start()] if m else out, m.group(1) if m else "?"


def app_exec(bin_file: str, extra: list[str], timeout: int, target_sdk: int | None = None,
             service: bool = False, tag: str = "run"):
    """Runs a packaged native program inside the app sandbox via the debug
    test runner. Returns (output, exit code string)."""
    pkg = pkg_name(target_sdk)
    if pkg not in sh("pm list packages " + pkg):
        die(f"{pkg} is not installed; run build and install first")
    run_id = f"{tag}-{int(time.time() * 1000)}"
    comp = f"{pkg}/{BASE_PKG}.TestRunner{'Service' if service else 'Activity'}"
    start = "start-foreground-service" if service else "start"
    cmd = f"am {start} -n {comp} --es bin {bin_file} --es id {run_id}"
    if extra:
        if any(" " in a or "'" in a for a in extra):
            die("arguments with spaces or quotes cannot be passed through the test runner")
        cmd += " --es args '" + " ".join(extra) + "'"
    started = sh(cmd)
    if "Activity not started" in started:
        die("the test runner did not start (Android brought an existing task "
            "to the front instead): " + started.strip())
    deadline = time.time() + timeout
    base = f"files/test-out/{run_id}"
    while time.time() < deadline:
        code = sh(f"run-as {pkg} cat {base}.exit 2>/dev/null", check=False).strip()
        if code:
            return sh(f"run-as {pkg} cat {base}.out", check=False), code
        time.sleep(0.5)
    return sh(f"run-as {pkg} cat {base}.out", check=False) + "\n# nb: timed out\n", "timeout"


def run_app_mode(program: str, abi: str, extra: list[str], timeout: int,
                 target_sdk: int | None, service: bool):
    return app_exec(lib_name(program, abi), extra, timeout, target_sdk, service,
                    tag=f"{program}{ABIS[abi][2]}")


# --------------------------------------------------------------------------
# guest (development container inside the app sandbox)
# --------------------------------------------------------------------------

# The container the guest commands work on: main, or NB_CONTAINER (the id
# of another virtual phone, e.g. one made from a ROM package).
CONTAINER_ID = os.environ.get("NB_CONTAINER", "main")
CONTAINER = f"containers/{CONTAINER_ID}"


def native_dir(pkg: str) -> str:
    apk = sh(f"pm path {pkg}").strip().splitlines()[0].replace("package:", "")
    return apk.rsplit("/", 1)[0] + "/lib/arm64"


def cmd_guest_setup(args) -> int:
    """Copies the rootfs tar into the app and extracts it as the app."""
    pkg = pkg_name(None)
    tar = f"{DEVICE_TMP}/rootfs-{args.api}.tar"
    if "No such file" in sh(f"ls {tar}", check=False):
        die(f"{tar} missing on the phone; run: nb.py rootfs fetch|import")
    # Only `main` is replaced: other containers are the user's (card K4).
    # Another one (NB_CONTAINER) is made only when it does not exist yet.
    if CONTAINER_ID != "main" and "No such file" not in sh(f"run-as {pkg} ls -d files/{CONTAINER}", check=False):
        die(f"{CONTAINER} exists; guest setup replaces only main")
    print("copying rootfs into the app ...")
    sh(f"run-as {pkg} sh -c 'mkdir -p files; chmod -R u+rwx files/containers/main 2>/dev/null; "
       + ("rm -rf files/containers/main; " if CONTAINER_ID == "main" else "")
       + f"cat > files/rootfs.tar' < {tar}", timeout=600)
    print("extracting inside the app sandbox ...")
    out, code = app_exec("libnb_run.so", ["extract", "rootfs.tar", CONTAINER], 600, tag="extract")
    print(out.strip())
    sh(f"run-as {pkg} rm files/rootfs.tar")
    # The image's profile (card E0), as a ROM manifest would give it. Without
    # one the container boots with the Android 7.1 emulator profile.
    # A build's rootfs is named after its API level too (nbox-28, aosp-28).
    prof = GUEST_PROFILES.get(args.api) or GUEST_PROFILES.get(args.api.rsplit("-", 1)[-1])
    # Android 7.1 has none: the supervisor's default (profile::Rom::legacy),
    # written out so that the manifest can carry `abis`.
    prof = prof or {"android_api": 25, "profile": ["goldfish"], "env": {},
                    "boot_props": {"ro.hardware": "ranchu", "ro.kernel.qemu": "1"}}
    if code == "0":
        # The code it contains, as a ROM's manifest says (the app translates
        # 32-bit code on phones without AArch32, card Y7).
        prof = dict(prof, abis=container_abis(pkg))
        tmp = ROOTFS_DIR / "rom-profile.json"
        tmp.write_text(json.dumps(prof, indent=2) + "\n", encoding="utf-8", newline="\n")
        adb("push", str(tmp), f"{DEVICE_TMP}/rom-profile.json")
        sh(f"run-as {pkg} sh -c 'cat > files/{CONTAINER}/rom.json' < {DEVICE_TMP}/rom-profile.json")
        print(f"profile: {', '.join(prof['profile'])}")
    return 0 if code == "0" else 1


def container_abis(pkg: str) -> list[str]:
    """The ABIs of the system extracted into `main`: arm64-v8a with
    a libc in /system/lib64, armeabi-v7a with one in /system/lib (Android 15
    has that folder for other files; container-layout.md section 3, `abis`)."""
    out = sh(f"run-as {pkg} ls -d files/{CONTAINER}/root/system/lib64/libc.so files/{CONTAINER}/root/system/lib/libc.so",
             check=False)
    abis = [abi for d, abi in (("lib64", "arm64-v8a"), ("lib", "armeabi-v7a"))
            if re.search(rf"/system/{d}/libc\.so$", out, re.M)]
    return abis or ["arm64-v8a"]


# What `guest setup` gives `main` for images that are not Android 7.1: the
# profile part of a ROM manifest (container-layout.md section 2.1).
GUEST_PROFILES = {
    # Android 4.4 (card E4): the emulator's older goldfish board. Binder
    # protocol 7 and /dev/log come from the version, not the profile. The
    # image is built for one CPU (no memory barriers): "uniprocessor".
    "19": {
        "android_api": 19,
        "profile": ["goldfish", "uniprocessor"],
        "env": {},
        # The emulator gave Dalvik its heap sizes at boot (qemu-props); the
        # image has none, and Dalvik's 16 MiB default is too small for the
        # launcher. These are AOSP's phone-xhdpi values.
        "boot_props": {
            "ro.kernel.qemu": "1",
            "ro.hardware": "goldfish",
            "dalvik.vm.heapstartsize": "8m",
            "dalvik.vm.heapgrowthlimit": "96m",
            "dalvik.vm.heapsize": "256m",
            "dalvik.vm.heaptargetutilization": "0.75",
            "dalvik.vm.heapminfree": "512k",
            "dalvik.vm.heapmaxfree": "8m",
            # Zygote's GL preload would open a renderer connection that
            # every app inherits (see nbox4_arm.mk).
            "ro.zygote.disable_gl_preload": "1",
        },
    },
    # Nestbox's own Android 4.4 ROM (card E4, rom-build.md section 10):
    # built for several CPUs, with the ranchu name and its own heap sizes.
    "nbox-19": {
        "android_api": 19,
        "profile": ["goldfish"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu"},
    },
    # Android 5.1 (card E5): the emulator's ranchu board, like 7.1.
    "22": {
        "android_api": 22,
        "profile": ["goldfish"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu"},
    },
    "28": {
        "android_api": 28,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        # Codec2 (the image prefers it: debug.stagefright.ccodec=4) needs
        # /dev/ion, which the sandbox does not have: its users crashed.
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "0"},
    },
    # Android 11 (card E11): as Android 9, with its APEX modules flattened
    # (unpack_super_images): init bind-mounts them instead of apexd.
    "30": {
        "android_api": 30,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        # The first API level below 28 tells bpfloader and netd that the
        # kernel has no BPF for them (an app cannot load BPF programs), and
        # bpfloader, which reboots the guest when it fails, does nothing.
        # App data isolation would have the zygote mount a tmpfs over
        # /data/user and /data/data in each app and link /data/user/0 again,
        # which the sandbox cannot; the app then aborts.
        # The image sets ro.hardware.egl in its "on boot" action, after init
        # has started surfaceflinger: when surfaceflinger loaded its EGL
        # first, it took ANGLE, which cannot run here, and aborted.
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "0",
                       "ro.apex.updatable": "false", "ro.product.first_api_level": "27",
                       "persist.zygote.app_data_isolation": "false", "ro.hardware.egl": "emulation"},
    },
    # Android 12 (card E11): as Android 11.
    "31": {
        "android_api": 31,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "0",
                       "ro.apex.updatable": "false", "ro.product.first_api_level": "27",
                       "persist.zygote.app_data_isolation": "false", "ro.hardware.egl": "emulation"},
    },
    # Android 13 (card E11): as Android 12.
    "33": {
        "android_api": 33,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "0",
                       "ro.apex.updatable": "false", "ro.product.first_api_level": "27",
                       "persist.zygote.app_data_isolation": "false", "ro.hardware.egl": "emulation"},
    },
    # Android 14 (card E11): as Android 13, but its apexd mounts the modules
    # itself (nb_shim::loopdev): init no longer knows flattened ones.
    "34": {
        "android_api": 34,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "4",
                       "ro.product.first_api_level": "27",
                       "persist.zygote.app_data_isolation": "false", "ro.hardware.egl": "emulation"},
    },
    # Android 15 (card E11): as Android 14.
    "35": {
        "android_api": 35,
        "profile": ["goldfish", "hwbinder"],
        "env": {},
        "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu", "debug.stagefright.ccodec": "4",
                       "ro.product.first_api_level": "27",
                       "persist.zygote.app_data_isolation": "false", "ro.hardware.egl": "emulation"},
    },
}


def cmd_guest_run(args) -> int:
    """Runs a guest command inside the real app sandbox (no terminal)."""
    extra = ["run", CONTAINER] + (["--trace"] if args.trace else []) + ["--"] + args.command
    out, code = app_exec("libnb_run.so", extra, args.timeout, tag="guest")
    print(out, end="")
    print(f"=== exit {code}")
    return 0 if code == "0" else 1


VM_SERVICE = f"{BASE_PKG}.VmService"

_has_root: bool | None = None


def has_root() -> bool:
    global _has_root
    if _has_root is None:
        _has_root = "uid=0" in sh("su -c id 2>/dev/null", check=False)
    return _has_root


# The slots' services (VmSlots, card P5): a virtual phone runs in any of them.
VM_SLOTS = [VM_SERVICE, f"{BASE_PKG}.VmService1", f"{BASE_PKG}.VmService2"]


def vm_service(pkg: str, action: str, check=True) -> None:
    """Sends START, STOP, SHOT or SENSORS to the app's VmService. It is not exported:
    with root directly, otherwise through the debug build's test runner
    activity, which passes it on (phones without root). START goes to slot
    0; the others to every slot, and only the one running the container
    acts on them."""
    if has_root():
        for service in (VM_SLOTS[:1] if action == "START" else VM_SLOTS):
            root(f"am start-foreground-service -n {pkg}/{service} -a {BASE_PKG}.{action} "
                 f"--es container {CONTAINER_ID}", check=check)
    else:
        sh(f"am start -W -n {pkg}/{BASE_PKG}.TestRunnerActivity --es vm {action} "
           f"--es container {CONTAINER_ID}", check=check)


def guest_stop(pkg: str) -> None:
    """Stops a running guest: asks its supervisor to shut it down, then makes
    sure nothing is left."""
    # A guest started by the app's own service (GPU mode).
    vm_service(pkg, "STOP", check=False)
    # The brackets keep pkill from matching (and killing) this very shell.
    sh(f"run-as {pkg} sh -c 'pkill -TERM -f \"libnb_ru[n].so run .*--boot\"; sleep 1; "
       f"pkill -9 -f libnb_[lra]'", check=False)


def set_translate32(pkg: str, on: bool) -> None:
    """The container's "Translate 32-bit code" setting (card Y7,
    settings-logs.md), which the app's VmService reads: container.json is
    patched from the PC, keeping its other fields."""
    path = f"files/{CONTAINER}/container.json"
    text = sh(f"run-as {pkg} cat {path}", check=False).strip()
    try:
        j = json.loads(text) if text.startswith("{") else {}
    except ValueError:
        j = {}
    if not j:
        j = {"version": 1, "id": CONTAINER.rsplit("/", 1)[1], "created": int(time.time() * 1000)}
    j.setdefault("settings", {})["translate32"] = on
    local = ROOT / "build" / "container.json"
    local.parent.mkdir(exist_ok=True)
    local.write_text(json.dumps(j, indent=2) + "\n", encoding="utf-8")
    tmp = f"{DEVICE_TMP}/container.json"
    adb("push", str(local), tmp)
    sh(f"run-as {pkg} sh -c 'cat > {path}.tmp && mv {path}.tmp {path}' < {tmp}; rm -f {tmp}")


def ensure_renderer(pkg: str, cpu: bool) -> None:
    """The container's renderer switch (`renderer-cpu`, card G15) set as
    asked, and the app's :vm process ended if its renderer runs on the
    other one: the renderer keeps what it started on for the life of the
    process, and another container's boot may have chosen it. What it
    started on is in its log line "rendering with ..."."""
    sh(f"run-as {pkg} {'touch' if cpu else 'rm -f'} files/{CONTAINER}/renderer-cpu", check=False)
    pid = sh(f"pidof {pkg}:vm", check=False).strip()
    if not pid.isdigit():
        return
    now = ""
    for line in adb("logcat", "-d", "--pid", pid, "-s", "Nestbox:I", check=False).splitlines():
        if "rendering with the GPU" in line:
            now = "gpu"
        elif "rendering with the CPU" in line:
            now = "cpu"
    if now != ("cpu" if cpu else "gpu"):
        vm_service(pkg, "STOP", check=False)
        time.sleep(2)
        sh(f"run-as {pkg} sh -c 'kill {pid} 2>/dev/null'", check=False)
        time.sleep(1)


def guest_start(pkg: str, flags: list[str], seconds: int, gpu: bool = False, translate32: bool = False,
                cpu: bool = False) -> None:
    """Boots the guest's init under a supervisor inside the app's foreground
    service and gives it `seconds` to come up.

    With `gpu` the app's own VmService starts it, with the GPU renderer in
    the app's process; `flags` are then ignored, and `translate32` becomes
    the container's setting. Without, it is nb-run's `--translate32`."""
    guest_stop(pkg)
    sh(f"run-as {pkg} rm -f files/{CONTAINER}/log/kmsg.log", check=False)
    if gpu:
        ensure_renderer(pkg, cpu)
        set_translate32(pkg, translate32)
        vm_service(pkg, "START")
        time.sleep(seconds)
        return
    comp = f"{pkg}/{BASE_PKG}.TestRunnerService"
    extra = ["run", CONTAINER, "--boot"] + flags + (["--translate32"] if translate32 else []) +         ["--", "/init", "--second-stage"]
    sh(f"am start-foreground-service -n {comp} --es bin libnb_run.so --es id boot "
       f"--es args '{' '.join(extra)}'")
    time.sleep(seconds)


def cmd_guest_stop(_args) -> int:
    guest_stop(pkg_name(None))
    return 0


def cmd_guest_test(args) -> int:
    """Pushes tools/guest/<suite>.sh into the container and runs it there.
    With --boot the suite runs inside a freshly booted guest."""
    pkg = pkg_name(None)
    script = ROOT / "tools" / "guest" / f"{args.suite}.sh"
    if not script.exists():
        die(f"no such suite: {script}")
    tmp = f"{DEVICE_TMP}/{args.suite}.sh"
    adb("push", str(script), tmp)
    dst = f"files/{CONTAINER}/root/data/{args.suite}.sh"
    sh(f"run-as {pkg} sh -c 'cat > {dst}' < {tmp}")
    if args.gpu and not args.boot:
        die("--gpu goes with --boot")
    if args.boot:
        guest_start(pkg, [], args.boot, gpu=args.gpu, translate32=args.translate32)
    out, code = app_exec("libnb_run.so", ["run", CONTAINER, "--", "/system/bin/sh", f"/data/{args.suite}.sh"],
                         args.timeout, tag=args.suite, service=True)
    if args.boot:
        guest_stop(pkg)
    return 0 if report(f"guest {args.suite} [app]", out, code) else 1


def push_guest_file(pkg: str, local: Path, guest_path: str) -> None:
    """Copies a file from the PC to a path inside the container's root."""
    tmp = f"{DEVICE_TMP}/push.tmp"
    adb("push", str(local), tmp)
    sh(f"run-as {pkg} sh -c 'cat > files/{CONTAINER}/root{guest_path}' < {tmp}")


def cmd_guest_script(args) -> int:
    """Runs any shell script from the PC inside the guest and prints its
    output. For diagnostics; test suites use `guest test`."""
    pkg = pkg_name(None)
    push_guest_file(pkg, Path(args.file), "/data/script.sh")
    out, code = app_exec("libnb_run.so", ["run", CONTAINER, "--", "/system/bin/sh", "/data/script.sh"],
                         args.timeout, tag="script", service=True)
    sys.stdout.buffer.write(out.encode("utf-8", "replace"))
    print(f"=== exit {code}")
    return 0 if code == "0" else 1


def cmd_guest_cprog(args) -> int:
    """Builds tools/guest/<name>.c as a static arm64 program, copies it into
    the container and runs it there under the shim; it prints TAP (card H4's
    h4.c). No boot needed. A program whose source says "nb: dynamic <flags>"
    is linked with those against the guest's own libraries and runs in the
    guest that is running."""
    exe = ".exe" if os.name == "nt" else ""
    host = "windows-x86_64" if os.name == "nt" else "linux-x86_64"
    clang = ndk_root() / "toolchains" / "llvm" / "prebuilt" / host / "bin" / f"clang{exe}"
    src = ROOT / "tools" / "guest" / f"{args.name}.c"
    if not src.exists():
        die(f"no such program: {src}")
    out = ROOT / "build" / "guest-cprog"
    out.mkdir(parents=True, exist_ok=True)
    target = ["--target=armv7a-linux-androideabi29", "-mthumb"] if args.arm32 else ["--target=aarch64-linux-android29"]
    dynamic = re.search(r"nb: dynamic (.*)", src.read_text(encoding="utf-8"))
    link = dynamic[1].split() if dynamic else ["-static"]
    run([str(clang), *target, "-O2", "-Wall",
         "-o", str(out / args.name), str(src), *link], cwd=ROOT)
    pkg = pkg_name(None)
    push_guest_file(pkg, out / args.name, f"/data/{args.name}")
    sh(f"run-as {pkg} chmod 755 files/{CONTAINER}/root/data/{args.name}")
    if dynamic:
        text = guest_sh(f"/data/{args.name}; echo exit=$?", args.timeout)
        code = re.search(r"^exit=(\d+)", text, re.M)
        return 0 if report(f"guest {args.name} [guest]", text, int(code[1]) if code else 1) else 1
    text, code = app_exec("libnb_run.so", ["run", CONTAINER, "--", f"/data/{args.name}"],
                          args.timeout, tag=args.name, service=True)
    return 0 if report(f"guest {args.name} [app]", text, code) else 1


FB_W, FB_H = 720, 1280  # set by guest_frame from the guest's screen


def guest_display() -> tuple[int, int, int]:
    """The running (or last booted) guest's screen: width, height, dpi. The
    supervisor writes it next to init.pid (card K8); 720x1280@320 before."""
    text = sh(f"run-as {pkg_name(None)} cat files/{CONTAINER}/display", check=False).strip()
    m = re.fullmatch(r"(\d+)x(\d+)@(\d+)", text)
    return (int(m[1]), int(m[2]), int(m[3])) if m else (720, 1280, 320)


def guest_frame() -> bytes:
    """The guest's front buffer as RGBX bytes, or b"" when nothing is running.
    Reads surfaceflinger's framebuffer memfd through /proc, which needs root
    on the phone; the app gets the picture from the supervisor instead.
    Sets FB_W and FB_H to the guest's screen size."""
    global FB_W, FB_H
    FB_W, FB_H, _ = guest_display()
    raw_path = f"{DEVICE_TMP}/fb.raw"
    root("P=$(pgrep -f 'libnb_loader.so [0-9]+:/system/bin/surfaceflinger' | head -1); "
         f"rm -f {raw_path}; for f in /proc/$P/fd/*; do case $(readlink $f) in "
         f"/memfd:nb-fb0*) cat $f > {raw_path}; chmod 644 {raw_path}; break;; esac; done", check=False)
    local = ROOT / "build" / "fb.raw"
    local.parent.mkdir(exist_ok=True)
    local.unlink(missing_ok=True)
    adb("pull", raw_path, str(local), check=False)
    if not local.exists():
        return b""
    raw = local.read_bytes()
    local.unlink()
    size = FB_W * FB_H * 4
    # Two screens, rounded up to a page; then the trailer page
    # (nb_abi::devipc::Display::smem_len).
    smem = (2 * size + 4095) // 4096 * 4096
    if len(raw) < smem + 4:
        return b""
    # The page after the two screens holds the y offset of the front one.
    yoff = struct.unpack_from("<I", raw, smem)[0]
    start = min(yoff, FB_H) * FB_W * 4
    return raw[start:start + size]


def screen_rgbx() -> bytes:
    """What the running guest shows, as RGBX bytes; sets FB_W and FB_H.
    In software mode from surfaceflinger's framebuffer (guest_frame); in GPU
    mode the picture is in the app's GPU memory, so from the guest's own
    screencap, which surfaceflinger renders and reads back through the
    renderer (card G11)."""
    global FB_W, FB_H
    gpu = "gl" in sh(f"run-as {pkg_name(None)} ls files/{CONTAINER}/run", check=False).split()
    if not gpu:
        return guest_frame()
    frame, w, h = renderer_shot()
    if not frame:
        frame, w, h = guest_screencap()
    if frame:
        FB_W, FB_H = w, h
    return frame


def renderer_shot() -> tuple[bytes, int, int]:
    """The frame the guest posts next, read back by the app's renderer (the
    VmService's SHOT action, debuggable builds): RGBX bytes, width, height;
    (b"", 0, 0) if none came. Unlike the guest's screencap it works where
    the guest's gralloc cannot read a buffer back (Android 9 and later)."""
    pkg = pkg_name(None)
    path = f"files/{CONTAINER}/renderer-shot.raw"
    sh(f"run-as {pkg} rm -f {path}", check=False)
    vm_service(pkg, "SHOT", check=False)
    deadline = time.time() + 10
    size = 0
    while time.time() < deadline:
        out = sh(f"run-as {pkg} stat -c %s {path} 2>/dev/null", check=False).strip()
        if out.isdigit() and int(out) > 12 and int(out) == size:
            break
        size = int(out) if out.isdigit() else 0
        time.sleep(0.5)
    else:
        return b"", 0, 0
    tmp = f"{DEVICE_TMP}/shot.raw"
    sh(f"run-as {pkg} cat {path} > {tmp}", check=False)
    local = ROOT / "build" / "shot.raw"
    local.unlink(missing_ok=True)
    adb("pull", tmp, str(local), check=False)
    if not local.exists():
        return b"", 0, 0
    raw = local.read_bytes()
    local.unlink()
    # The third word is the emulator's row direction (-1); a guest color
    # buffer holds the screen top row first, as the rows come here.
    w, h, _ydir = struct.unpack_from("<iii", raw)
    body = raw[12:12 + w * h * 4]
    if w <= 0 or h <= 0 or len(body) != w * h * 4:
        return b"", 0, 0
    return body, w, h


def write_png(path: Path, rgbx: bytes) -> None:
    rgb = bytearray(FB_W * FB_H * 3)
    for c in range(3):
        rgb[c::3] = rgbx[c::4]
    stride = FB_W * 3
    rows = b"".join(b"\x00" + rgb[y * stride:(y + 1) * stride] for y in range(FB_H))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    path.write_bytes(b"\x89PNG\r\n\x1a\n"
                     + chunk(b"IHDR", struct.pack(">IIBBBBB", FB_W, FB_H, 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def cmd_guest_screenshot(args) -> int:
    """Saves what the guest currently shows as a PNG on the PC."""
    frame = screen_rgbx()
    if not frame:
        die("no picture: is the guest running (software mode also needs adb root)?")
    out = Path(args.out)
    write_png(out, frame)
    colours = len(set(frame[i:i + 3] for i in range(0, len(frame), 4 * 251)))
    print(f"{out}: {FB_W}x{FB_H}, {colours} distinct colours in a sample of {len(frame) // (4 * 251)} pixels")
    return 0 if colours > 1 else 1


def cmd_guest_input(args) -> int:
    """Sends touch or key input to the running guest, the way the app's
    display does (nb-run input)."""
    extra = ["input", CONTAINER, args.guest_cmd] + [str(v) for v in args.values]
    out, code = app_exec("libnb_run.so", extra, 30, tag="input", service=True)
    print(out, end="")
    return 0 if code == "0" else 1


def cmd_guest_fps(args) -> int:
    """Counts the guest's page flips over some seconds."""
    out, code = app_exec("libnb_run.so", ["fbinfo", CONTAINER, str(args.seconds)], args.seconds + 30, tag="fps", service=True)
    print(out, end="")
    return 0 if code == "0" else 1


def guest_sh(command: str, timeout: int = 60) -> str:
    """Output of one shell command line run in the guest."""
    pkg = pkg_name(None)
    tmp = f"{DEVICE_TMP}/cmd.sh"
    local = ROOT / "build" / "cmd.sh"
    local.parent.mkdir(exist_ok=True)
    local.write_text(command + "\n", encoding="utf-8", newline="\n")
    adb("push", str(local), tmp)
    sh(f"run-as {pkg} sh -c 'cat > files/{CONTAINER}/root/data/cmd.sh' < {tmp}")
    out, _ = app_exec("libnb_run.so", ["run", CONTAINER, "--", "/system/bin/sh", "/data/cmd.sh"],
                      timeout, tag="cmd", service=True)
    return out


def guest_input(*words) -> None:
    app_exec("libnb_run.so", ["input", CONTAINER] + [str(w) for w in words], 30, tag="input", service=True)


# Settings' Display page: SubSettings on 4.4 and from Android 10 on.
DISPLAY_PAGE = "DisplaySettingsActivity|SubSettings"
# Its first page, not .Settings$...; Android 13 writes "}" after the name.
SETTINGS_PAGE = "settings/.Settings |settings/.Settings}"


def guest_window_focus() -> str:
    """The guest's line naming the window with the focus; Android 10 moved it
    from the list of windows to the list of displays."""
    return guest_sh("{ dumpsys window windows; dumpsys window displays; } | grep mCurrentFocus")


def guest_ui_dump() -> str:
    """The guest's screen as uiautomator sees it (XML). It needs
    EXTERNAL_STORAGE, which adb's shell would have set."""
    dump = ("EXTERNAL_STORAGE=/sdcard uiautomator dump /data/local/tmp/nb-ui.xml >/dev/null; "
            "cat /data/local/tmp/nb-ui.xml; rm -f /data/local/tmp/nb-ui.xml")
    ui = guest_sh(dump, 90)
    if "null root node" in ui:
        # Android 9 tells the apps that accessibility is on before it tells
        # them which events it wants: one that is quick drops the event that
        # names the active window, and every dump of that window fails. The
        # focus going to the shade and back while the dump waits sends it
        # again.
        ui = guest_sh("(sleep 0.6; cmd statusbar expand-notifications; sleep 0.3; "
                      f"cmd statusbar collapse) >/dev/null 2>&1 & {dump}; wait", 90)
    return ui


def close_old_app_notice() -> None:
    """Android 14 tells of an app made for Android 8.1 or older, as the test
    app is, in a window over whatever is in front."""
    for _ in range(4):
        time.sleep(0.5)
        if "DeprecatedTargetSdkVersionDialog" in guest_sh("dumpsys window | grep mCurrentFocus"):
            guest_sh("input keyevent 4")


def guest_find_row(text: str) -> tuple[int, int] | None:
    """The centre of the row with `text` in the list in front, which is
    scrolled down until the row shows: where it is depends on the ROM's
    settings and on the screen's size."""
    w, h, _ = guest_display()
    for _ in range(8):
        ui = guest_ui_dump()
        if "<node" not in ui:
            # The screen was still changing.
            time.sleep(1)
            continue
        m = re.search(rf'text="{re.escape(text)}"[^>]*?bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', ui)
        if m:
            y = (int(m[2]) + int(m[4])) // 2
            # Not one half under the navigation bar, nor one that is not on
            # the screen yet (Android 12 lists it with empty bounds).
            if int(m[4]) > int(m[2]) and y < h * 9 // 10:
                return (int(m[1]) + int(m[3])) // 2, y
        # Slowly, so that the list does not run on.
        guest_input("swipe", w // 2, h * 3 // 4, w // 2, h * 2 // 5, 1200)
        time.sleep(1)
    return None


def cmd_guest_uitest(args) -> int:
    """M4 checks that need input from outside: drives a booted guest through
    the supervisor's host socket (what the app's display uses) and checks
    what the guest did. Output is TAP."""
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    def focused() -> str:
        return guest_sh(FOCUSED_SH)

    def wait_focus(what: str, seconds: int = 8) -> bool:
        deadline = time.time() + seconds
        while time.time() < deadline:
            f = focused()
            if any(w in f for w in what.split("|")):
                return True
        return False

    # The launcher by the window that has the focus: Launcher3 from 5.1,
    # Launcher2 on 4.4, whose mFocusedActivity stays on the app left.
    def wait_launcher(seconds: int = 8) -> bool:
        deadline = time.time() + seconds
        while time.time() < deadline:
            if re.search(r"launcher[23]", guest_window_focus()):
                return True
            time.sleep(0.3)
        return False

    wait_launcher(60)
    # A fresh instance, so that the list is at its top.
    guest_sh("am force-stop com.android.settings; am start -W -n com.android.settings/.Settings")
    check("settings opens", wait_focus(SETTINGS_PAGE))
    row = guest_find_row("Display")
    print(f"# the Display row at {row}")
    if row:
        guest_input("tap", *row)
    check("a tap opens the row under it (Display)", row is not None and wait_focus(DISPLAY_PAGE))
    # The activity is focused before its window is; a key sent in between
    # is dropped by the guest ("no window focus").
    for _ in range(10):
        if re.search(DISPLAY_PAGE, guest_window_focus()):
            break
        time.sleep(0.5)
    time.sleep(0.5)
    guest_input("key", 158)
    check("the Back key returns", wait_focus(SETTINGS_PAGE))

    # Frames while a list scrolls: flips counted during two long swipes.
    # Gestures are given for 720x1280 and scaled to the guest's screen.
    dw, dh, _ = guest_display()
    def sx(x: int) -> int:
        return x * dw // 720
    def sy(y: int) -> int:
        return y * dh // 1280
    pkg = pkg_name(None)
    before = app_exec("libnb_run.so", ["fbinfo", CONTAINER], 30, tag="fps", service=True)[0]
    start = time.time()
    guest_input("swipe", sx(360), sy(1100), sx(360), sy(300), 1500)
    guest_input("swipe", sx(360), sy(300), sx(360), sy(1100), 1500)
    elapsed = time.time() - start
    after = app_exec("libnb_run.so", ["fbinfo", CONTAINER], 30, tag="fps", service=True)[0]
    m0, m1 = re.search(r"frames (\d+)", before), re.search(r"frames (\d+)", after)
    flips = int(m1.group(1)) - int(m0.group(1)) if m0 and m1 else 0
    # The swipes themselves last 3 s; the rest of `elapsed` is start-up of
    # the two commands, during which the list coasts or stands still.
    print(f"# {flips} flips in {elapsed:.1f} s around 3 s of scrolling = at least {flips / elapsed:.0f} per second")
    check("scrolling produces frames (more than 60 flips)", flips > 60)

    guest_input("key", 172)
    check("the Home key shows the launcher", wait_launcher())
    if "launcher2" in guest_window_focus():
        # Launcher2 (4.4): the drawer opens from the dock's Apps button and
        # has an Apps and a Widgets tab.
        m = re.search(r'content-desc="Apps"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', guest_ui_dump())
        if m:
            guest_input("tap", (int(m.group(1)) + int(m.group(3))) // 2, (int(m.group(2)) + int(m.group(4))) // 2)
        time.sleep(1.5)
        check("the Apps button opens the app drawer", 'text="Widgets"' in guest_ui_dump())
        guest_input("key", 172)
        time.sleep(1)
        check("Home closes the drawer", wait_launcher() and 'text="Widgets"' not in guest_ui_dump())
        print(f"1..{len(results)}")
        okc = sum(results)
        print(f"=== guest uitest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
        return 0 if okc == len(results) else 1
    time.sleep(1)
    home = screen_rgbx()
    guest_input("swipe", sx(360), sy(1180), sx(360), sy(300), 300)
    time.sleep(1)
    frame = screen_rgbx()
    if frame:
        # The app drawer is a near-white page; the home screen a wallpaper
        # (light or dark, but coloured). Android 14's has the wallpaper's tint.
        floor = 205 if int(guest_sh("getprop ro.build.version.sdk").strip() or 0) >= 34 else 225
        px = [frame[i:i + 3] for i in range(0, len(frame) - 3, 4 * 997)]
        white = sum(1 for c in px if min(c) > floor) / max(1, len(px))
        print(f"# {white:.0%} of sampled pixels are near white")
        check("a swipe up from the dock opens the app drawer", white > 0.6)
    else:
        print("# no screenshot (software mode needs adb root): drawer check skipped")
    guest_input("key", 172)
    closed = wait_launcher()
    if home and frame:
        # The same window as the drawer: the picture tells (but for the
        # clock and, on some versions, a page a little to the side).
        time.sleep(1.5)
        now = screen_rgbx()

        def alike(a: bytes, b: bytes) -> float:
            at = range(0, min(len(a), len(b)) - 3, 4 * 997)
            return sum(1 for i in at if all(abs(a[i + k] - b[i + k]) < 24 for k in range(3))) / max(1, len(at))
        back, drawer = alike(home, now), alike(home, frame)
        print(f"# {back:.0%} of sampled pixels as before the drawer opened, {drawer:.0%} while it was open")
        closed = closed and back > 0.85 and drawer < 0.6
    check("Home closes the drawer", closed)
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest uitest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_displaytest(args) -> int:
    """Card K8 against a booted guest, at whatever screen it was started
    with: the guest's display, density, touch axes and framebuffer match
    it, and a tap lands on the control under it (located with uiautomator,
    so the check works at any size). TAP output."""
    w, h, dpi = guest_display()
    print(f"# guest screen {w}x{h} at {dpi} dpi")
    results = []

    def check(name: str, good: bool, detail: str = "") -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")
        if not good and detail:
            print("# " + detail.strip().replace("\n", "\n# "))

    def focused() -> str:
        return guest_sh(FOCUSED_SH)

    def wait_focus(what: str, seconds: int = 10) -> bool:
        deadline = time.time() + seconds
        while time.time() < deadline:
            f = focused()
            if any(w in f for w in what.split("|")):
                return True
        return False

    size = guest_sh("wm size")
    check("the guest's display is the container's size", f"Physical size: {w}x{h}" in size, size)
    density = guest_sh("wm density")
    check("the guest's density is the container's", f"Physical density: {dpi}" in density, density)
    axes = guest_sh("dumpsys input | grep -A2 'Raw Touch Axes'")
    check("the touch screen spans the display",
          f"X: min=0, max={w - 1}," in axes and f"Y: min=0, max={h - 1}," in axes, axes)
    frame = screen_rgbx()
    colours = len(set(frame[i:i + 3] for i in range(0, len(frame), 4 * 251))) if frame else 0
    check("the screen holds a picture of that size", len(frame) == w * h * 4 and colours > 1,
          f"{len(frame)} bytes, {colours} colours")

    # A tap where uiautomator says the "Display" row of Settings is.
    close_old_app_notice()
    guest_sh("am force-stop com.android.settings; am start -W -n com.android.settings/.Settings")
    check("settings opens", wait_focus(SETTINGS_PAGE))
    time.sleep(1)
    row = guest_find_row("Display")
    check("uiautomator finds the Display row", row is not None)
    if row:
        print(f"# tapping the Display row at {row[0]},{row[1]}")
        guest_input("tap", *row)
        check("the tap opens it", wait_focus(DISPLAY_PAGE))
    guest_input("key", 172)
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest displaytest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


# Guest shell: the line naming the activity in front. Android 7.1 has
# mFocusedActivity; Android 9 dropped it, its resumed activity is the one.
FOCUSED_SH = ("{ d=$(dumpsys activity activities); echo \"$d\" | grep mFocusedActivity "
              "|| echo \"$d\" | grep ResumedActivity; }")
HELLO_APK = ROOT / "testapps" / "hello" / "build" / "outputs" / "apk" / "release" / "hello-release.apk"
HELLO_PKG = "org.nestbox.test.hello"


def cmd_guest_installtest(args) -> int:
    """Card X2 against a running guest: installs testapps/hello the way a
    file manager's "Open with" does, then checks that the guest has it,
    can start it, and shares files through /sdcard/Shared. TAP output."""
    # Always: Gradle does nothing when the test app is up to date.
    run([str(ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew")), "-q", ":testapps:hello:assembleRelease"],
        cwd=ROOT)
    pkg = pkg_name(None)
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    guest_sh(f"sh /system/bin/pm uninstall {HELLO_PKG}")
    shared = f"/sdcard/Android/data/{pkg}/files/Shared"
    adb("push", str(HELLO_APK), f"{shared}/hello.apk")
    adb("logcat", "-c")
    # NEW_TASK | CLEAR_TASK: a fresh install dialog even if one is open.
    sh(f"am start -f 0x10008000 -a android.intent.action.VIEW -d file://{shared}/hello.apk "
       f"-t application/vnd.android.package-archive -n {pkg}/{BASE_PKG}.InstallActivity")
    line, answer = "", []
    for _ in range(90):
        log = adb("logcat", "-d", "-s", "Nestbox:I").splitlines()
        i = next((i for i, ln in enumerate(log) if "pm install" in ln), None)
        if i is not None:
            # pm's whole output: Android 5 prints a "pkg:" line before
            # "Success", which logcat shows as a line of its own.
            line, answer = log[i], log[i:i + 3]
            break
        time.sleep(1)
    print(f"# {line.split('Nestbox : ', 1)[-1].strip() if line else 'no answer from the installer'}")
    check("the app reports a successful install", any(ln.rstrip().endswith("Success") for ln in answer))
    listed = guest_sh(f"sh /system/bin/pm list packages {HELLO_PKG}")
    check("the guest's package manager lists it", f"package:{HELLO_PKG}" in listed)
    launcher = guest_sh("sh /system/bin/am start -W -n " + HELLO_PKG + "/.HelloActivity | grep Status; sleep 1; "
                        + FOCUSED_SH)
    check("it starts in the guest", "Status: ok" in launcher and HELLO_PKG in launcher)
    shared_out = guest_sh("cd /sdcard/Shared && ls && echo from-guest > guest-note.txt && cat guest-note.txt")
    check("the guest sees the phone's files in /sdcard/Shared", "hello.apk" in shared_out)
    check("the guest can write there", "from-guest" in shared_out)
    check("the phone sees what the guest wrote",
          sh(f"cat {shared}/guest-note.txt", check=False).strip() == "from-guest")
    sh(f"rm -f {shared}/guest-note.txt {shared}/hello.apk", check=False)
    guest_sh(f"sh /system/bin/am force-stop {HELLO_PKG}; input keyevent 3")
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest installtest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def guest_screencap() -> tuple[bytes, int, int]:
    """The guest's screen through its own `screencap` (raw: width, height,
    format, then RGBA), as RGBX bytes, width, height; (b"", 0, 0) if none."""
    pkg = pkg_name(None)
    guest_sh("screencap /data/local/tmp/nb-cap.raw")
    raw_path = f"{DEVICE_TMP}/cap.raw"
    sh(f"run-as {pkg} cat files/{CONTAINER}/root/data/local/tmp/nb-cap.raw > {raw_path}", check=False)
    local = ROOT / "build" / "cap.raw"
    local.unlink(missing_ok=True)
    adb("pull", raw_path, str(local), check=False)
    guest_sh("rm -f /data/local/tmp/nb-cap.raw")
    if not local.exists() or local.stat().st_size < 12:
        return b"", 0, 0
    raw = local.read_bytes()
    w, h, _fmt = struct.unpack_from("<III", raw)
    # Android 7.1's header is 12 bytes; later versions add a colour space word.
    body = raw[len(raw) - w * h * 4:]
    return (body, w, h) if w and h and len(raw) >= 12 + w * h * 4 else (b"", 0, 0)


HELLO32_APK = ROOT / "testapps" / "hello32" / "build" / "outputs" / "apk" / "release" / "hello32-release.apk"
HELLO32_PKG = "org.nestbox.test.hello32"


def cmd_guest_app32test(_args) -> int:
    """Card Y8 against a running guest (Android 5 or later, booted with
    --translate32 on a phone with AArch32, or on a 64-bit-only phone):
    installs testapps/hello32, whose code is armeabi-v7a only, starts it
    and checks that it runs as a 32-bit app, that its native code answers,
    and that its GLES2 frames reach the screen. TAP output."""
    run([gradlew(), "-q", ":testapps:hello32:assembleRelease"], cwd=ROOT)
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    pkg = pkg_name(None)
    push_guest_file(pkg, HELLO32_APK, "/data/local/tmp/hello32.apk")
    out = guest_sh("sh /system/bin/pm install -r /data/local/tmp/hello32.apk; rm /data/local/tmp/hello32.apk", 180)
    check("it installs", "Success" in out)
    abi = guest_sh(f"dumpsys package {HELLO32_PKG} | grep -i cpuabi")
    print(f"# {' '.join(abi.split())}")
    check("the package manager gives it the 32-bit ABI", "primaryCpuAbi=armeabi-v7a" in abi)
    guest_sh("logcat -c")
    started = guest_sh(f"sh /system/bin/am start -W -n {HELLO32_PKG}/.Hello32Activity | grep Status", 120)
    check("it starts", "Status: ok" in started)
    log = ""
    for _ in range(30):
        log = guest_sh("logcat -d -s hello32:I")
        if "drew 60 frames" in log:
            break
        time.sleep(2)
    info = next((ln.split("native: ", 1)[1].strip() for ln in log.splitlines() if "native: " in ln), "")
    print(f"# native: {info or 'nothing logged'}")
    check("its native code is 32-bit ARM", "abi=armeabi-v7a pointer=4" in info)
    check("its floating point code computes right", "basel=1.643935" in info)
    check("it draws 60 frames", "drew 60 frames" in log)
    ps = guest_sh(f"ps | grep {HELLO32_PKG}")
    pid = ps.split()[1] if ps.split() else ""
    host = ""
    if pid.isdigit():
        # Root where the phone has it; else the app's own user, which
        # runs the guest's processes (the F6).
        host = root(f"cat /proc/{pid}/cmdline | tr '\\0' ' '", check=False)
        if "libnb" not in host:
            host = sh(f"run-as {pkg_name(None)} sh -c \"cat /proc/{pid}/cmdline | tr '\\\\0' ' '\"", check=False)
    # The guest pid is the host pid (one kernel); on a translating phone the
    # process is nb-a32's.
    print(f"# host: {host[:120].strip()}")
    check("it runs in the 32-bit zygote's child", "libnb_loader_32.so" in host)
    # Software rendering: surfaceflinger's framebuffer. With the GPU (GLES2
    # needs it): the guest's own screencap, read back through the renderer.
    frame, w, h = guest_frame(), FB_W, FB_H
    if not frame:
        frame, w, h = guest_screencap()
    if frame:
        def px(x: int, y: int) -> tuple:
            i = (y * w + x) * 4
            return tuple(frame[i:i + 3])
        mid, side = px(w // 2, h // 2), px(w // 10, h // 2)
        print(f"# screen {w}x{h}: middle {mid}, side {side}")
        check("its triangle is on the screen (white)", all(c > 230 for c in mid))
        check("its background colour is on the screen",
              all(abs(a - b) <= 8 for a, b in zip(side, (26, 153, 77))))
    else:
        check("the guest's screen can be read (software rendering, adb root)", False)
    guest_sh(f"sh /system/bin/am force-stop {HELLO32_PKG}; input keyevent 3")
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest app32test: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_app32bench(_args) -> int:
    """Card Y9 against a running GPU guest: testapps/hello32's cold start
    (`am start -W`, five times) and its frame time with a fixed per-frame
    load, for comparing a translated guest with a native one."""
    run([gradlew(), "-q", ":testapps:hello32:assembleRelease"], cwd=ROOT)
    pkg = pkg_name(None)
    push_guest_file(pkg, HELLO32_APK, "/data/local/tmp/hello32.apk")
    guest_sh("sh /system/bin/pm install -r /data/local/tmp/hello32.apk; rm /data/local/tmp/hello32.apk", 180)
    times = []
    for _ in range(5):
        out = guest_sh(f"sh /system/bin/am force-stop {HELLO32_PKG}; sleep 2; "
                       f"sh /system/bin/am start -W -n {HELLO32_PKG}/.Hello32Activity | grep TotalTime", 120)
        m = re.search(r"TotalTime: (\d+)", out)
        if m:
            times.append(int(m[1]))
    print(f"cold start (ms): {times}  median {sorted(times)[len(times) // 2] if times else '-'}")
    # Frame time: a launch logs it once it has drawn 180 frames (the cold
    # starts above are stopped before that). One launch varies by about 10%
    # (17.3-19.0 ms on the F6 in one boot), so five launches and the median.
    pat = re.compile(r"frames 60-179: ([\d.]+) ms per frame, work ([\d.]+) ms")
    guest_sh("logcat -c")
    frames: list[tuple[float, float]] = []
    for _ in range(5):
        guest_sh(f"sh /system/bin/am force-stop {HELLO32_PKG}; sleep 1; "
                 f"sh /system/bin/am start -W -n {HELLO32_PKG}/.Hello32Activity >/dev/null", 120)
        for _ in range(20):
            found = [(float(m[1]), float(m[2])) for m in pat.finditer(guest_sh("logcat -d -s hello32:I"))]
            if len(found) > len(frames):
                frames = found
                break
            time.sleep(1)
    line = ""
    if frames:
        per = sorted(f[0] for f in frames)
        work = sorted(f[1] for f in frames)
        line = (f"{per[len(per) // 2]:.2f} ms per frame, work {work[len(work) // 2]:.2f} ms "
                f"(median of {len(frames)}; per frame {per[0]:.2f}-{per[-1]:.2f})")
    print(f"frames: {line or 'none logged'}")
    guest_sh(f"sh /system/bin/am force-stop {HELLO32_PKG}; input keyevent 3")
    return 0 if times and line else 1


def cmd_guest_audiotest(_args) -> int:
    """Cards X1 and R6 against a running guest with testapps/hello
    installed (run installtest first). Plays a 3 s 440 Hz tone: checks that
    it takes real time (the guest's mixer is paced in both modes) and, when
    the app's player is connected (GPU mode, started by VmService), that the
    phone receives the tone at the right pitch. Then records 3 s at two
    formats: checks that it takes real time and delivers every frame, and
    with the app's test tone (`guest boot --gpu --mic-tone HZ`) that the
    guest hears it at the right pitch; otherwise that it hears silence.
    TAP output."""
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    pkg = pkg_name(None)
    player = "audio" in sh(f"run-as {pkg} ls files/{CONTAINER}/run", check=False).split() and \
        "gl" in sh(f"run-as {pkg} ls files/{CONTAINER}/run", check=False).split()
    # No head or tail in Android 5.1's toolbox: lines are picked here.
    hal = "\n".join(guest_sh("dumpsys media.audio_flinger | grep -E 'Output thread|Sample rate'").splitlines()[:2])
    check("the guest's mixer has an output", "Output thread" in hal)
    adb("logcat", "-c")
    # Media at full volume for the tone, put back after: the default differs
    # between versions (7.1: 11 of 15, which the level check was made for;
    # 9: 5 of 15, which leaves the tone at about a twentieth). Android 13
    # has no `media`.
    media = ("if [ -e /system/bin/media ]; then sh /system/bin/media volume --stream 3 {0}; "
             "else cmd media_session volume --stream 3 {0}; fi")
    vol = re.search(r"volume is (\d+)", guest_sh(media.format("--get")))
    guest_sh(media.format("--set 15"))
    out = guest_sh(
        f"sh /system/bin/am start -W -n {HELLO_PKG}/.ToneActivity --ei seconds 3 | grep Status; "
        "t0=$(date +%s); while " + FOCUSED_SH + " | grep -q ToneActivity "
        "&& [ $(($(date +%s) - t0)) -lt 20 ]; do sleep 0.2; done; echo elapsed $(($(date +%s) - t0))", 60)
    m = re.search(r"elapsed (\d+)", out)
    elapsed = int(m.group(1)) if m else -1
    print(f"# the 3 s tone played for about {elapsed} s")
    check("the tone starts", "Status: ok" in out)
    check("playing takes real time (2 to 6 s)", 2 <= elapsed <= 6)
    if vol:
        guest_sh(media.format(f"--set {vol.group(1)}"))
    if player:
        levels = [ln for ln in adb("logcat", "-d", "-s", "NestboxAudio:D").splitlines() if "audio:" in ln]
        tones = []
        for ln in levels:
            m = re.search(r"peak (\d+), about (\d+) Hz", ln)
            if m and int(m.group(1)) > 2000:
                tones.append(int(m.group(2)))
        print(f"# seconds with sound on the phone: {len(tones)}, pitch {tones}")
        check("the phone plays the guest's sound", len(tones) >= 2)
        check("at the right pitch (430 to 450 Hz)", any(430 <= hz <= 450 for hz in tones))
    else:
        print("# no player connected (software-mode boot): phone-side checks skipped")

    # Recording (card R6).
    hal = guest_sh("getprop ro.hardware.audio.primary").strip() or "goldfish"
    files = sh(f"run-as {pkg} ls files/{CONTAINER}", check=False).split()
    tone = 0
    # Nestbox's HAL and, from Android 11, its tinyalsa record from the app;
    # the SDK images' /dev/eac HAL hears silence.
    api = int(guest_sh("getprop ro.build.version.sdk").strip() or 0)
    if player and (hal == "nbox" or api >= 30) and "mic-test-tone" in files:
        t = sh(f"run-as {pkg} cat files/{CONTAINER}/mic-test-tone", check=False).strip()
        tone = int(t) if t.isdigit() else 0
    print(f"# audio HAL {hal}; microphone: {f'test tone {tone} Hz' if tone else 'silence expected'}")
    guest_sh(f"pm grant {HELLO_PKG} android.permission.RECORD_AUDIO")
    for rate, channels in [(48000, 1), (16000, 2)]:
        guest_sh("logcat -c")
        adb("logcat", "-c")
        guest_sh(
            f"sh /system/bin/am start -W -n {HELLO_PKG}/.RecordActivity --ei seconds 3 --ei rate {rate} "
            f"--ei channels {channels} | grep Status; t0=$(date +%s); "
            "while ! logcat -d -s NestboxRecord:* | grep -q result: && [ $(($(date +%s) - t0)) -lt 20 ]; "
            "do sleep 0.3; done", 60)
        res = (guest_sh("logcat -d -s NestboxRecord:* | grep result:").strip().splitlines() or [""])[-1]
        print(f"# {res[res.find('result:'):] if 'result:' in res else 'no result'}")
        m = re.search(r"result: (\d+) frames at \d+ Hz, \d+ ch, in (\d+) ms, peak (\d+), about (\d+) Hz", res)
        frames, ms, peak, hz = (int(x) for x in m.groups()) if m else (0, 0, 0, 0)
        what = f"{rate // 1000} kHz {'stereo' if channels == 2 else 'mono'}"
        check(f"recording {what} delivers every frame", frames >= 3 * rate)
        check(f"recording {what} takes real time (2.5 to 6 s)", 2500 <= ms <= 6000)
        if tone:
            check(f"recording {what} hears the test tone (within 3%)", peak > 2000 and abs(hz - tone) <= tone * 0.03)
            phone = adb("logcat", "-d", "-s", "NestboxAudio:I")
            # nbox opens the microphone as the app asked; the other HALs in
            # their audio policy's own format, which AudioFlinger converts.
            opened = re.findall(r"guest records at (\d+ Hz, \d+ channels)", phone)
            print(f"# the microphone was opened at {opened[-1] if opened else '(nothing)'}")
            check(f"the app recorded at {rate} Hz, {channels} channels" if hal == "nbox" else "the app recorded",
                  f"{rate} Hz, {channels} channels" in opened if hal == "nbox" else bool(opened))
        else:
            check(f"recording {what} hears silence", m is not None and peak == 0)
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest audiotest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_sensortest(_args) -> int:
    """Card D5 against a running guest with testapps/hello installed (run
    installtest first), started by the app (`guest boot --gpu`) with its
    display shown and the phone lying still. Checks that the guest lists
    the phone's accelerometer and magnetic field sensor (and gyroscope,
    where the guest's HAL has one), that a guest app gets readings at the
    rate it asked for with the values of a phone at rest and fresh
    timestamps, and that the phone stops listening when the app is done.
    TAP output."""
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    api = int(guest_sh("getprop ro.build.version.sdk").strip() or 0)
    own = guest_sh("getprop ro.product.name").strip().startswith("nbox")
    # Google's images up to 7.1 have the emulator's first HAL, without a
    # gyroscope (sensors.md).
    gyro = own or api >= 26
    listed = guest_sh("dumpsys sensorservice")
    for ln in listed.splitlines():
        if re.search(r"(?i)accelerometer|gyroscope|magnetic", ln):
            print("# " + ln.strip()[:160])
    check("the guest lists an accelerometer", re.search(r"(?i)accelerometer", listed) is not None)
    check("the guest lists a magnetic field sensor", re.search(r"(?i)magnetic", listed) is not None)
    if gyro:
        check("the guest lists a gyroscope", re.search(r"(?i)gyroscope", listed) is not None)
    shown = "DisplayActivity" in sh("dumpsys window | grep mCurrentFocus", check=False)
    if not shown:
        print("# the phone does not show the guest's display: no readings will come")
    adb("logcat", "-c")
    guest_sh("logcat -c")
    guest_sh(
        f"sh /system/bin/am start -W -n {HELLO_PKG}/.SensorActivity --ei seconds 3 | grep Status; t0=$(date +%s); "
        "while ! logcat -d -s NestboxSensor:* | grep -q 'result: done' && [ $(($(date +%s) - t0)) -lt 20 ]; "
        "do sleep 0.3; done", 60)
    res = guest_sh("logcat -d -s NestboxSensor:* | grep result:")
    got = {}
    for ln in res.splitlines():
        m = re.search(r"result: (\w+) (\d+) events, (\d+) Hz, mean \S+ \S+ \S+, magnitude ([\d.]+), "
                      r"age (-?\d+) ms, range ([\d.]+)", ln)
        if m:
            got[m.group(1)] = (int(m.group(2)), int(m.group(3)), float(m.group(4)), int(m.group(5)),
                               float(m.group(6)))
        if "result:" in ln:
            print("# " + ln[ln.find("result:"):])
    # SENSOR_DELAY_GAME asks for 50 Hz; the phone may deliver a little less.
    want = [("accelerometer", 8.5, 11.0), ("magnetic", 10.0, 150.0)]
    if gyro:
        want.append(("gyroscope", 0.0, 0.3))
    for name, lo, hi in want:
        n, hz, mag, age, rng = got.get(name, (0, 0, 0.0, -1, 0.0))
        check(f"{name}: readings at 25 Hz or more", hz >= 25)
        check(f"{name}: a phone at rest ({lo} to {hi})", n > 0 and lo <= mag <= hi)
        check(f"{name}: fresh timestamps (0 to 200 ms old)", n > 0 and 0 <= age <= 200)
        if own and name == "accelerometer":
            # The emulator's HAL claims 2.8 m/s²; Nestbox's the phone's 16 g.
            check("accelerometer: a range of at least 2 g", rng >= 19.6)
    time.sleep(1)
    phone = adb("logcat", "-d", "-s", "NestboxSensors:I")
    check("the phone listened while the guest app did", "guest sensors accel" in phone)
    # After it, at most the accelerometer: the guest's window manager may
    # keep it for auto-rotation, as on a phone.
    last = phone.rstrip().splitlines()[-1] if phone.strip() else ""
    check("and stopped what it added after",
          last.endswith("guest sensors off") or last.split("guest sensors ")[-1].startswith("accel every"))
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest sensortest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_additionstest(_args) -> int:
    """Card R7 against a running guest of Nestbox's own ROM: the network
    agent is the ROM's, no telephony or Bluetooth, the boot animation and
    the home screen's default icons, and su: hidden unless the guest was
    booted with root for apps (`guest boot --su`, or the setting), and
    then usable by an app's uid. TAP output."""
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    # Android 4.4 has no network agent: its framework finds Ethernet
    # (card E4; the e4 suite checks it).
    if guest_sh("getprop ro.build.version.sdk").strip() == "19":
        print("# Android 4.4: no network agent (Ethernet, checked by e4)")
    else:
        net = guest_sh("pm path org.nestbox.guest.net; getprop ro.nestbox.guest_net").split()
        check("the network agent is built into the ROM",
              "package:/system/priv-app/NestboxNet/NestboxNet.apk" in net and "rom" in net)
    pkgs = set(guest_sh("pm list packages").replace("package:", "").split())
    gone = ["com.android.phone", "com.android.dialer", "com.android.messaging",
            "com.android.cellbroadcastreceiver", "com.android.carrierconfig", "com.android.smspush",
            "com.android.bluetooth", "com.android.bluetoothmidiservice", "com.android.nfc"]
    left = [p for p in gone if p in pkgs]
    print(f"# telephony, Bluetooth and NFC packages left: {left}")
    check("no telephony, Bluetooth or NFC packages", not left)
    procs = guest_sh("ps")
    check("no radio daemon", "rild" not in procs)
    feats = guest_sh("pm list features")
    check("no telephony or Bluetooth features",
          "android.hardware.telephony" not in feats and "android.hardware.bluetooth" not in feats)
    check("the boot animation is Nestbox's",
          guest_sh("ls -l /system/media/bootanimation.zip").startswith("-rw"))
    fav = guest_sh("content query --uri content://com.android.launcher3.settings/favorites "
                   "--projection container:intent 2>&1")
    if "container=" not in fav:
        # Android 5.1's ROM has Launcher2 (card E5).
        fav = guest_sh("content query --uri content://com.android.launcher2.settings/favorites "
                       "--projection container:intent 2>&1")
    hotseat = [ln for ln in fav.splitlines() if "container=-101" in ln]
    print(f"# hotseat: {len(hotseat)} icons")
    check("the home screen has Nestbox's hotseat (Settings, no Phone)",
          any("android.settings.SETTINGS" in ln or "com.android.settings" in ln for ln in hotseat)
          and not any("dialer" in ln.lower() or "DIAL" in ln for ln in hotseat))
    su_on = "androidboot.nestbox.su=1" in guest_sh("cat /proc/cmdline")
    present = guest_sh("ls /system/xbin/su 2>&1").strip() == "/system/xbin/su"
    if su_on:
        print("# booted with root for apps")
        check("su is there", present)
        out = guest_sh("/system/xbin/su 10050 /system/xbin/su 0 /system/bin/id 2>&1").strip()
        print(f"# an app's uid runs su: {out}")
        check("an app's uid becomes root with su", out.startswith("uid=0(root)"))
    else:
        print("# booted without root for apps")
        check("su is hidden", not present)
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest additionstest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_boottime(args) -> int:
    """Cold boot as the user sees it (card R7): stops the guest, starts it
    through the app's VmService (GPU mode) and reads the service's log from
    "starting guest" to "running" (it polls the guest every 2 s). Leaves the
    guest running."""
    pkg = pkg_name(None)
    times = []
    for i in range(args.runs):
        guest_stop(pkg)
        time.sleep(3)
        adb("logcat", "-c")
        vm_service(pkg, "START")
        t = {}
        deadline = time.time() + args.timeout
        while time.time() < deadline and "run" not in t:
            time.sleep(1)
            for ln in adb("logcat", "-d", "-v", "epoch", "-s", "Nestbox:I").splitlines():
                m = re.match(r"\s*(\d+\.\d+)", ln)
                if not m:
                    continue
                if "starting guest" in ln:
                    t.setdefault("start", float(m.group(1)))
                if ": running" in ln:
                    t.setdefault("run", float(m.group(1)))
        if len(t) == 2:
            times.append(t["run"] - t["start"])
            print(f"run {i + 1}: {times[-1]:.1f} s")
        else:
            print(f"run {i + 1}: not running after {args.timeout} s")
    if times:
        print(f"=== guest boottime: {len(times)} runs, median {sorted(times)[len(times) // 2]:.1f} s, "
              f"max {max(times):.1f} s")
    return 0 if len(times) == args.runs else 1


def syscall_names(abi: str) -> dict[int, str]:
    """Number to name, from runtime/nb-abi's tables (first name wins)."""
    src = (RUNTIME / "nb-abi" / "src" / ("nr_arm64.rs" if abi == "arm64" else "nr_arm.rs")).read_text()
    names: dict[int, str] = {}
    for m in re.finditer(r"pub const (\w+): u32 = (\d+);", src):
        names.setdefault(int(m.group(2)), m.group(1).lower())
    return names


def read_stats(container: str) -> dict[str, list[tuple[int, int]]] | None:
    """The container's syscall statistics (card R4, nb_abi::Stats): for
    "trap"/"fast" x "arm64"/"arm32", (count, nr) pairs, largest first."""
    pkg = pkg_name(None)
    tmp = f"{DEVICE_TMP}/stats.bin"
    sh(f"run-as {pkg} cat files/containers/{container}/run/stats > {tmp}", check=False)
    local = ROOT / "build" / "stats.bin"
    local.parent.mkdir(exist_ok=True)
    local.unlink(missing_ok=True)
    adb("pull", tmp, str(local), check=False)
    sh(f"rm -f {tmp}", check=False)
    if not local.exists() or local.stat().st_size < 16:
        return None
    raw = local.read_bytes()
    local.unlink()
    magic, version = struct.unpack_from("<II", raw)
    if magic != 0x4E425354 or version != 1:
        return None
    n = 512
    out = {}
    for k, kind in enumerate(("trap", "fast")):
        for a, abi in enumerate(("arm64", "arm32")):
            off = 16 + (k * 2 + a) * n * 8
            vals = struct.unpack_from(f"<{n}Q", raw, off)
            out[f"{kind} {abi}"] = sorted(((v, i) for i, v in enumerate(vals) if v), reverse=True)
    return out


def cmd_guest_stats(args) -> int:
    """Syscalls that reached the shim since the container's boot (card R4):
    traps and entry-table calls, by ABI, the most frequent first."""
    st = read_stats(args.container)
    if st is None:
        die("no statistics: boot the container with this version of the runtime")
    for key, rows in st.items():
        total = sum(v for v, _ in rows)
        names = syscall_names(key.split()[1])
        print(f"{key}: {total}")
        for v, i in rows[:args.top]:
            print(f"  {v:9d} {100 * v / max(1, total):5.1f}%  {names.get(i, str(i))}")
    traps = sum(v for k, rows in st.items() if k.startswith("trap") for v, _ in rows)
    fast = sum(v for k, rows in st.items() if k.startswith("fast") for v, _ in rows)
    print(f"=== guest stats: {traps} traps, {fast} fast calls"
          f" ({100 * fast / max(1, traps + fast):.1f}% of shim calls without a trap)")
    return 0


def cmd_guest_keytest(_args) -> int:
    """Card X3 against a running guest with testapps/hello installed (run
    installtest first): types into a guest text field through the keyboard,
    pastes text the host set on the guest's clipboard, and copies the field
    back out. When the app's display has the phone's focus, also types
    through it with the phone's `input text`. TAP output."""
    results = []

    def check(name: str, good: bool) -> None:
        results.append(good)
        print(f"{'ok' if good else 'not ok'} {len(results)} - {name}")

    def field() -> str:
        lines = [ln for ln in guest_sh("logcat -d -s NestboxText:I").splitlines() if "text: [" in ln]
        return lines[-1].split("text: [", 1)[1].rsplit("]", 1)[0] if lines else ""

    def wait_field(want: str, seconds: int = 8) -> bool:
        deadline = time.time() + seconds
        while time.time() < deadline:
            if field() == want:
                return True
            time.sleep(0.5)
        print(f"# field: [{field()}], wanted [{want}]")
        return False

    def clip(*words) -> str:
        out, _ = app_exec("libnb_run.so", ["clip", CONTAINER] + list(words), 30, tag="clip", service=True)
        return out.strip()

    guest_sh("logcat -c; sh /system/bin/am start -W -f 0x10008000 -n "
             f"{HELLO_PKG}/.TextActivity | grep Status")
    close_old_app_notice()
    for _ in range(20):
        if "TextActivity" in guest_sh("dumpsys window windows | grep mCurrentFocus"):
            break
        time.sleep(0.5)
    typed = "Hello,World!1@x"
    guest_input("text", typed)
    check("typed text arrives in the field", wait_field(typed))
    guest_input("key", 14)  # Backspace
    check("Backspace deletes", wait_field(typed[:-1]))

    pasted = "Pasted_from_host_é✓"
    clip("set", pasted)
    check("the host can set the guest's clipboard", clip("get") == pasted)
    guest_input("key", 29, 47)  # Ctrl+V
    # Android 4.4's TextView puts a space between a paste and the word
    # before it (prepareSpacesAroundPaste; gone in 5.0).
    sep = " " if int(guest_sh("getprop ro.build.version.sdk").strip() or 0) < 21 else ""
    check("Ctrl+V pastes it, non-ASCII included", wait_field(typed[:-1] + sep + pasted))

    clip("set", "before_the_copy")
    guest_input("key", 29, 30)  # Ctrl+A
    guest_input("key", 29, 46)  # Ctrl+C
    time.sleep(1)
    copied = clip("get")
    print(f"# host clipboard after the copy: [{copied}]")
    check("Ctrl+C in the guest reaches the host", copied == typed[:-1] + sep + pasted)

    pkg = pkg_name(None)
    if "DisplayActivity" in sh("dumpsys window | grep mCurrentFocus", check=False) and \
            "gl" in sh(f"run-as {pkg} ls files/{CONTAINER}/run", check=False).split():
        adb("logcat", "-c")
        guest_input("key", 29, 30)
        guest_input("key", 14)  # an empty field
        sh("input text Phone_keys_42")
        check("the phone's keys type through the display", wait_field("Phone_keys_42"))
        guest_input("key", 29, 30)
        guest_input("key", 29, 46)
        time.sleep(1)
        log = adb("logcat", "-d", "-s", "NestboxClip:I")
        check("a guest copy becomes the phone's clipboard", "the guest copied 13 characters" in log)
        # Copy on the phone (another activity takes the focus and gives it
        # back), then paste in the guest.
        sh(f"am start -W -n {pkg}/{BASE_PKG}.TestRunnerActivity --es setclip From_the_phone_7")
        guest_input("key", 29, 30)
        guest_input("key", 14)
        time.sleep(2)
        guest_input("key", 29, 47)
        check("the phone's clipboard pastes in the guest", wait_field("From_the_phone_7"))
    else:
        print("# the app's display does not have the phone's focus: phone-side checks skipped")
    print(f"1..{len(results)}")
    okc = sum(results)
    print(f"=== guest keytest: {'PASS' if okc == len(results) else 'FAIL'} {okc} ok, {len(results) - okc} not ok")
    return 0 if okc == len(results) else 1


def cmd_guest_boot(args) -> int:
    """Starts the guest's init in the app sandbox, waits, shows the guest
    kernel log and running guest processes, then stops everything."""
    pkg = pkg_name(None)
    log = f"files/{CONTAINER}/log/kmsg.log"
    flags = (["--trace"] if args.trace else []) + (["--trace-binder"] if args.trace_binder else []) + \
        (["--su"] if args.su else [])
    if args.su and args.gpu:
        die("--su is for software boots; with --gpu the app reads the virtual phone's setting")
    if args.display:
        if args.gpu:
            die("--display is for software boots; the app's service takes the screen from container.json")
        flags += ["--display", args.display]
    # The app's test tone in place of the microphone (debuggable builds,
    # audio.md); read when VmService starts the guest.
    tone = f"files/{CONTAINER}/mic-test-tone"
    if args.mic_tone:
        if not args.gpu:
            die("--mic-tone needs --gpu: the app's VmService serves the microphone")
        sh(f"echo {args.mic_tone} > /data/local/tmp/nb-mic-tone; "
           f"run-as {pkg} sh -c 'cat > {tone}' < /data/local/tmp/nb-mic-tone; rm -f /data/local/tmp/nb-mic-tone")
    else:
        sh(f"run-as {pkg} rm -f {tone}", check=False)
    # With --gpu the app's VmService reads this switch (debuggable builds).
    trace = f"files/{CONTAINER}/trace-binder"
    if args.gpu and args.trace_binder:
        sh(f"run-as {pkg} touch {trace}")
    else:
        sh(f"run-as {pkg} rm -f {trace}", check=False)
    # The renderer on the CPU (SwiftShader, card G15) instead of the GPU. The
    # renderer keeps what it started on for the life of the app's :vm
    # process, so that process is ended when the choice changes.
    if args.cpu_renderer and not args.gpu:
        die("--cpu-renderer goes with --gpu")
    guest_start(pkg, flags, args.seconds, gpu=args.gpu, translate32=args.translate32, cpu=args.cpu_renderer)
    print("--- guest processes")
    # Translated processes (card Y8) run as libnb_a32.so with the loader as its first argument.
    print(root("ps -A -o PID,PPID,S,ARGS | grep libnb_loader | grep -v grep | "
               "sed -E 's#[^ ]*libnb_a32\\.so ##; s#[^ ]*libnb_loader(_32)?\\.so [0-9a-z]+:##' | cut -c1-150",
               check=False).rstrip())
    print("--- kmsg.log")
    out = sh(f"run-as {pkg} cat {log}", check=False)
    lines = out.splitlines()
    print("\n".join(lines if args.all else lines[-args.lines:]))
    print("--- runner output")
    print(sh(f"run-as {pkg} cat files/test-out/boot.out", check=False).rstrip()[-args.out:])
    if not args.keep:
        guest_stop(pkg)
    return 0


def cmd_guest_sh(_args) -> int:
    """Interactive guest shell. Uses run-as, so the SELinux domain is
    runas_app rather than untrusted_app; use `guest run` for faithful tests."""
    pkg = pkg_name(None)
    nd = native_dir(pkg)
    return run([adb_path(), "shell", "-t", f"run-as {pkg} {nd}/libnb_run.so run files/{CONTAINER} "
                f"-- /system/bin/sh"], check=False).returncode


A32_TESTS = ["t_files", "t_signals", "t_threads", "t_proc", "t_selfmod", "t_acqrel", "t_cond", "t_fpmode",
             "t_excl", "t_swp", "t_crc32", "t_share"]
# Built for ARMv8 AArch32 (load-acquire, store-release, CRC32); the others for ARMv7.
A32_V8 = {"t_acqrel", "t_crc32"}
# Behaviour a real CPU does not define (code changed without cacheflush,
# card Y10): run under nb-a32 only, which must pass every check.
A32_TRANSLATED_ONLY = {"t_selfmod"}
A32_DEV = "/data/local/tmp/a32t"


def cmd_a32_test(args) -> int:
    """Card Y3 (docs/specs/arm32-translation.md section 5): 32-bit test
    programs, each run natively and under nb-a32 (inside its zone filter)
    on a phone with AArch32; the outputs and exit codes must match. `extra`
    narrows it to some programs."""
    exe = ".exe" if os.name == "nt" else ""
    host = "windows-x86_64" if os.name == "nt" else "linux-x86_64"
    clang = ndk_root() / "toolchains" / "llvm" / "prebuilt" / host / "bin" / f"clang{exe}"
    out = ROOT / "build" / "a32-tests"
    out.mkdir(parents=True, exist_ok=True)
    names = args.extra or A32_TESTS
    for n in names:
        arch = "armv8a" if n in A32_V8 else "armv7a"
        run([str(clang), f"--target={arch}-linux-androideabi29", "-mthumb", "-O2", "-static", "-Wall",
             "-o", str(out / n), str(A32_DIR / "tests" / f"{n}.c")], cwd=ROOT)
    a32 = build_a32()
    sh(f"rm -rf {A32_DEV}; mkdir -p {A32_DEV}")
    adb("push", str(a32), f"{A32_DEV}/nb-a32")
    adb("push", str(ROOT / "tools" / "a32-guard.sh"), f"{A32_DEV}/a32-guard.sh")
    for n in names:
        adb("push", str(out / n), f"{A32_DEV}/{n}")
    sh(f"chmod 755 {A32_DEV}/*")
    # A 64-bit-only phone (the F6) runs no 32-bit code itself: translated
    # runs only, checked by their own FAIL lines and exit status.
    host32 = "armeabi-v7a" in sh("getprop ro.product.cpu.abilist", check=False)
    if not host32:
        print("# 64-bit-only phone: translated runs only")
    all_ok = True
    for n in names:
        runs = {}
        # The zone filter shows that nb-a32 makes its syscalls from its zone
        # only; t_proc runs native programs, which that filter would kill (in
        # a container the shim's filter allows them).
        zone = "" if n == "t_proc" else "--seccomp "
        modes = [("native", ""), ("translated", f"{A32_DEV}/nb-a32 {zone}")]
        if n in A32_TRANSLATED_ONLY or not host32:
            modes = modes[1:]
        for mode, prefix in modes:
            # Under a watchdog (tools/a32-guard.sh): a runaway program must
            # not exhaust the phone's memory, which panics its kernel.
            limit = max(10, args.timeout - 15)
            text = sh(f"cd {A32_DEV} && rm -rf tdir && sh {A32_DEV}/a32-guard.sh {limit} "
                      f"{prefix}./{n} {A32_DEV}/tdir 2>&1; echo \"exit=$?\"",
                      check=False, timeout=args.timeout)
            runs[mode] = text.replace("\r", "").strip().splitlines()
        if n in A32_TRANSLATED_ONLY or not host32:
            runs["native"] = runs["translated"]
            for ln in runs["translated"]:
                if ln.startswith("#"):
                    print(ln)
        same = runs["native"] == runs["translated"]
        fails = [ln for ln in runs["translated"] if ln.endswith(" FAIL")]
        ok = same and not fails and runs["native"][-1:] == ["exit=0"]
        all_ok &= ok
        only = " (translated only)" if n in A32_TRANSLATED_ONLY else ""
        print(f"{'ok' if ok else 'not ok'} - {n} ({len(runs['native'])} lines){only}")
        if not ok:
            import difflib
            for ln in difflib.unified_diff(runs["native"], runs["translated"], "native", "translated", lineterm=""):
                print(f"#   {ln}")
            for ln in fails:
                print(f"#   translated: {ln}")
    print(f"=== a32: {'PASS' if all_ok else 'FAIL'}")
    return 0 if all_ok else 1


def cmd_a32_bench(args) -> int:
    """Card Y9: the CPU benchmarks (bench/bench.c, and bench/mix.c for what
    apps spend time on) and the syscall one (bench/syscall.c), each natively as 32-bit and under nb-a32 (inside its
    zone filter, under tools/a32-guard.sh), side by side."""
    exe = ".exe" if os.name == "nt" else ""
    host = "windows-x86_64" if os.name == "nt" else "linux-x86_64"
    clang = ndk_root() / "toolchains" / "llvm" / "prebuilt" / host / "bin" / f"clang{exe}"
    out = ROOT / "build" / "a32-tests"
    out.mkdir(parents=True, exist_ok=True)
    names = ["bench", "mix", "syscall", "pingpong"]
    for n in names:
        flags = ["-ffast-math"] if n == "mix" else []  # NEON for its vector loop
        run([str(clang), "--target=armv7a-linux-androideabi29", "-mthumb", "-O2", *flags, "-static", "-Wall",
             "-o", str(out / f"b_{n}"), str(A32_DIR / "bench" / f"{n}.c")], cwd=ROOT)
    a32 = build_a32()
    sh(f"mkdir -p {A32_DEV}")
    adb("push", str(a32), f"{A32_DEV}/nb-a32")
    adb("push", str(ROOT / "tools" / "a32-guard.sh"), f"{A32_DEV}/a32-guard.sh")
    for n in names:
        adb("push", str(out / f"b_{n}"), f"{A32_DEV}/b_{n}")
    sh(f"chmod 755 {A32_DEV}/*")
    for n in names:
        cols = {}
        for mode, prefix in (("native", ""), ("translated", f"{A32_DEV}/nb-a32 --seccomp ")):
            text = sh(f"cd {A32_DEV} && sh a32-guard.sh 120 {prefix}./b_{n} 2>&1", check=False, timeout=150)
            cols[mode] = [ln for ln in text.replace("\r", "").splitlines() if ln.strip()]
        print(f"--- {n}: native | translated")
        for a, b in itertools.zip_longest(cols["native"], cols["translated"], fillvalue=""):
            print(f"{a:<44} | {b}")
    return 0


def cmd_test(args) -> int:
    if args.program == "a32":
        return cmd_a32_test(args)
    if args.program == "a32bench":
        return cmd_a32_bench(args)
    modes = ["shell", "app"] if args.mode == "both" else [args.mode]
    abis = list(ABIS) if args.abi == "both" else [args.abi]
    all_ok = True
    for mode in modes:
        for abi in abis:
            if mode == "shell":
                text, code = run_shell_mode(args.program, abi, args.extra, args.timeout)
            else:
                text, code = run_app_mode(args.program, abi, args.extra, args.timeout,
                                          args.target_sdk, args.service)
            label = f"{args.program} [{mode}/{abi}" + \
                    (f"/t{args.target_sdk}]" if args.target_sdk and mode == "app" else "]")
            all_ok &= report(label, text, code)
    return 0 if all_ok else 1


# --------------------------------------------------------------------------
# rootfs (development images, never redistributed)
# --------------------------------------------------------------------------

# AOSP emulator system images from Google's SDK repository. They are under the
# Android SDK licence: usable locally for development, not redistributable.
SYS_IMG_URL = "https://dl.google.com/android/repository/sys-img/android/{name}.zip"
SYS_IMAGES = {
    # Android 4.4 (card E4): 32-bit only, goldfish board.
    "19": ("armeabi-v7a-19_r05", "armeabi-v7a"),
    # Android 5.1 (card E5).
    "22": ("arm64-v8a-22_r02", "arm64-v8a"),
    "25": ("arm64-v8a-25_r02", "arm64-v8a"),
    # Android 9 (card E9): system-as-root, with a vendor partition; both
    # images are GPT disks of one partition.
    "28": ("arm64-v8a-28_r02", "arm64-v8a"),
    # Android 11 (card E11).
    "30": ("arm64-v8a-30_r02", "arm64-v8a"),
    # Android 12 (card E11).
    "31": ("arm64-v8a-31_r03", "arm64-v8a"),
    # Android 13 (card E11).
    "33": ("arm64-v8a-33_r02", "arm64-v8a"),
    # Android 14 (card E11): 64-bit programs only.
    "34": ("arm64-v8a-34_r04", "arm64-v8a"),
    # Android 15 (card E11).
    "35": ("arm64-v8a-35_r02", "arm64-v8a"),
}
ROOTFS_DIR = ROOT / "rootfs"


SIGN_KEY = Path.home() / ".nestbox" / "rom-signing.key"
NB_SIGN = ROOT / "tools" / "nb-sign" / "target" / "release" / ("nb-sign.exe" if os.name == "nt" else "nb-sign")
ROM_OUT = ROOT / "build" / "roms"


def cmd_rom_pack(args) -> int:
    """Makes a ROM package (.nbrom, container-layout.md section 3) from a
    rootfs tar: compresses it with zstd, writes the manifest, signs it with
    the key in ~/.nestbox (unless --unsigned) and bundles the three. The
    development image is under the Android SDK licence: such packages are
    for this phone only, never for publishing."""
    import hashlib
    import json
    import tarfile
    from compression import zstd

    build = None
    if args.from_build:
        # Nestbox's own ROM: guest/build.sh package made the archive and
        # rootfs.json on the build machine (rom-build.md section 5).
        bdir = Path(args.from_build)
        src = bdir / "rootfs.tar.zst"
        if not src.exists() or not (bdir / "rootfs.json").exists():
            die(f"{bdir} needs rootfs.tar.zst and rootfs.json from guest/build.sh package")
        info = json.loads((bdir / "rootfs.json").read_text(encoding="utf-8"))
        args.api = info["android_api"]
        abis = info["abis"]
        # nbox-7-1-arm64 for 7.1.2, nbox-9-arm64 for 9 (card E9),
        # nbox-4-4-arm for the 32-bit 4.4 (card E4).
        arch = "arm64" if "arm64-v8a" in abis else "arm"
        args.id = args.id or "nbox-" + "-".join(info["android_version"].split(".")[:2]) + "-" + arch
        args.name = args.name or f"Android {info['android_version']} (Nestbox)"
        # The build's time (UTC), so that a later build compares greater
        # (rompkg.rs: it replaces the installed one, card R8).
        day = time.strftime("%Y.%m.%d.%H%M", time.gmtime(info["date_utc"]))
        build = {"version": day, "fingerprint": info["fingerprint"],
                 "id": info["build_id"], "type": info["build_type"], "date_utc": info["date_utc"]}
    else:
        src = Path(args.rootfs) if args.rootfs else ROOTFS_DIR / f"rootfs-{args.api}.tar"
        if not src.exists():
            die(f"{src} missing; run: nb.py rootfs fetch {args.api}")
        abis = ["arm64-v8a"]
        version = {"25": "7-1", "28": "9"}.get(str(args.api), str(args.api))
        args.id = args.id or f"aosp-{version}-dev"
        args.name = args.name or f"Android {version.replace('-', '.')} (emulator image, development)"
    # The version's profile (card E0), as `guest setup` gives it; 7.1's
    # is the one every ROM had before.
    prof = (build and GUEST_PROFILES.get(f"nbox-{args.api}")) or GUEST_PROFILES.get(str(args.api), {
        "profile": ["goldfish"], "env": {}, "boot_props": {"ro.kernel.qemu": "1", "ro.hardware": "ranchu"}})
    # The importer's rule (rompkg.rs valid_id).
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,31}", args.id):
        die(f"bad ROM id {args.id!r}: lowercase letters, digits and -, at most 32")
    work = ROM_OUT / args.id
    work.mkdir(parents=True, exist_ok=True)
    rootfs = work / "rootfs.tar.zst"
    if src.name.endswith(".zst"):
        shutil.copyfile(src, rootfs)
    elif not rootfs.exists() or rootfs.stat().st_mtime < src.stat().st_mtime:
        print(f"compressing {src.name} ...")
        with open(src, "rb") as fin, zstd.open(rootfs, "wb", level=args.level) as fout:
            shutil.copyfileobj(fin, fout, 1 << 20)
    h = hashlib.sha256()
    with open(rootfs, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    manifest = {
        "version": 1,
        "id": args.id,
        "name": args.name,
        "android_api": args.api,
        "abis": abis,
        "profile": prof["profile"],
        "rootfs": {"file": "rootfs.tar.zst", "size": rootfs.stat().st_size, "sha256": h.hexdigest()},
        "init": ["/init"],
        "env": prof["env"],
        "boot_props": prof["boot_props"],
        "min_app_version": 1,
    }
    if build:
        manifest["build"] = build
    mpath = work / "rom.json"
    mpath.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n")
    sig = work / "rom.json.minisig"
    sig.unlink(missing_ok=True)
    if not args.unsigned:
        if not SIGN_KEY.exists():
            die(f"no signing key at {SIGN_KEY}; use --unsigned or make one with nb-sign keygen")
        if not NB_SIGN.exists():
            run(["cargo", "build", "--release", "--manifest-path", str(ROOT / "tools" / "nb-sign" / "Cargo.toml")])
        run([str(NB_SIGN), "sign", str(SIGN_KEY), str(mpath)])
    out = ROM_OUT / f"{args.id}.nbrom"
    # Fixed order: manifest, signature, payload (rompkg.rs).
    with tarfile.open(out, "w", format=tarfile.USTAR_FORMAT) as t:
        for p in (mpath, sig, rootfs):
            if p.exists():
                t.add(p, arcname=p.name)
    print(f"{out} ({out.stat().st_size // (1 << 20)} MiB, {'unsigned' if args.unsigned else 'signed'})")
    if args.push:
        adb("push", str(out), f"{DEVICE_TMP}/{out.name}")
        print(f"pushed to {DEVICE_TMP}/{out.name}")
    return 0


def cmd_rom_test(args) -> int:
    """Card R3's check: imports a package through the app (K5:
    RomImportTest), then makes a virtual phone from it, boots it and deletes
    it (VmJobsTest). The package is copied into the app's files for the
    test and removed afterwards; the imported ROM stays installed."""
    import json
    import tarfile

    pkg_file = Path(args.package)
    with tarfile.open(pkg_file) as t:
        man = json.load(t.extractfile("rom.json"))
    rom_id = man["id"]
    rom_version = man.get("build", {}).get("version", "")
    pkg = pkg_name(None)
    staged = "rom-test.nbrom"
    print(f"copying {pkg_file.name} ({pkg_file.stat().st_size >> 20} MiB) into the app ...")
    adb("push", str(pkg_file), f"{DEVICE_TMP}/{staged}", capture=False)
    sh(f"run-as {pkg} sh -c 'cat > files/{staged}' < {DEVICE_TMP}/{staged}", timeout=600)
    sh(f"rm {DEVICE_TMP}/{staged}")
    code = 0
    try:
        for cls in ("RomImportTest", "VmJobsTest"):
            ns = argparse.Namespace(cls=f"{BASE_PKG}.{cls}", timeout=args.timeout,
                                    arg=[f"rom_file={staged}", f"rom_id={rom_id}"]
                                    # A development image has no build version.
                                    + ([f"rom_version={rom_version}"] if rom_version else []))
            code = cmd_instrument(ns)
            if code:
                break
    finally:
        sh(f"run-as {pkg} rm -f files/{staged}", check=False)
    return code


def cmd_rootfs_fetch(args) -> int:
    """Download an emulator image and turn it into a rootfs tar.

    The ext4 image is unpacked on the phone (root, loop mount) because that
    preserves owners, modes and symlinks, which Windows cannot. Result:
    rootfs/rootfs-<api>.tar on the PC and the same file in DEVICE_TMP.
    """
    import urllib.request
    import zipfile

    api = args.api
    if api not in SYS_IMAGES:
        die(f"no image known for API {api}; known: {', '.join(SYS_IMAGES)}")
    name, subdir = SYS_IMAGES[api]
    dl = ROOTFS_DIR / "dl"
    dl.mkdir(parents=True, exist_ok=True)
    zpath = dl / f"{name}.zip"
    if not zpath.exists():
        print(f"downloading {name}.zip ...")
        urllib.request.urlretrieve(SYS_IMG_URL.format(name=name), zpath)
    with zipfile.ZipFile(zpath) as z:
        with z.open(f"{subdir}/system.img") as f:
            head = f.read(1 << 20)
        if head[512:520] == b"EFI PART" and b"s\x00u\x00p\x00e\x00r\x00" in head:
            unpack_super_images(z, subdir, dl / name, api)
            return 0
        if f"{subdir}/vendor.img" in z.namelist():
            unpack_sar_images(z, subdir, dl / name, api)
            return 0
    # A folder per image: the zips all hold a folder named after the ABI,
    # and a system.img already there was taken for the next image's.
    img_dir = dl / name / subdir
    if not (img_dir / "system.img").exists():
        with zipfile.ZipFile(zpath) as z:
            z.extractall(dl / name)

    unpack_images(img_dir, api)
    return 0


def cmd_rootfs_import(args) -> int:
    """Turns a ROM build into rootfs/rootfs-<name>.tar on the PC and the
    phone: from rootfs.tar.zst (guest/build.sh package) when DIR has it,
    else from system.img and ramdisk.img through the phone, the same way
    as `rootfs fetch`."""
    img_dir = Path(args.dir)
    if (img_dir / "rootfs.tar.zst").exists():
        from compression import zstd
        out = ROOTFS_DIR / f"rootfs-{args.name}.tar"
        ROOTFS_DIR.mkdir(parents=True, exist_ok=True)
        with zstd.open(img_dir / "rootfs.tar.zst") as fin, open(out, "wb") as fout:
            shutil.copyfileobj(fin, fout, 1 << 22)
        write_manifest(out)
        adb("push", str(out), f"{DEVICE_TMP}/rootfs-{args.name}.tar", capture=False)
        return 0
    for f in ("system.img", "ramdisk.img"):
        if not (img_dir / f).exists():
            die(f"{img_dir / f} missing")
    unpack_images(img_dir, args.name)
    return 0


def unpack_images(img_dir: Path, name: str) -> None:
    """system.img and ramdisk.img to rootfs/rootfs-<name>.tar, through the
    phone: the ext4 image is loop-mounted there as root, which preserves
    owners, modes and symlinks (Windows cannot)."""
    dev = f"{DEVICE_TMP}/img{name}"
    stage = f"{DEVICE_TMP}/stage{name}"
    tar = f"{DEVICE_TMP}/rootfs-{name}.tar"
    sh(f"mkdir -p {dev}")
    for f in ("system.img", "ramdisk.img"):
        print(f"pushing {f} ...")
        adb("push", str(img_dir / f), f"{dev}/{f}", capture=False)
    print("unpacking on device ...")
    script = (
        f"set -e; umount {stage}/system 2>/dev/null || true; rm -rf {stage}; mkdir -p {stage}; cd {stage}; "
        f"gzip -dc {dev}/ramdisk.img | cpio -i 2>/dev/null; mkdir -p system; "
        f"mount -t ext4 -o loop,ro {dev}/system.img {stage}/system; "
        f"tar -cf {tar} -C {stage} .; "
        f"umount {stage}/system; rm -rf {stage} {dev}; chmod 644 {tar}; ls -la {tar}"
    )
    print(root(script, timeout=1800))
    out = ROOTFS_DIR / f"rootfs-{name}.tar"
    ROOTFS_DIR.mkdir(parents=True, exist_ok=True)
    adb("pull", tar, str(out), capture=False)
    write_manifest(out)


def gpt_partition(head: bytes) -> tuple[int, int]:
    """Offset and size of the only partition of a GPT disk image, from its
    first MiB (the emulator's images from API 28 on)."""
    import struct

    if head[512:520] != b"EFI PART":
        die("not a GPT disk image")
    entries_lba, count, size = struct.unpack("<QII", head[512 + 72:512 + 88])
    first = last = 0
    for i in range(count):
        e = head[entries_lba * 512 + i * size:entries_lba * 512 + (i + 1) * size]
        if len(e) < 48:
            break
        f, l = struct.unpack("<QQ", e[32:48])
        if f:
            if first:
                die("more than one partition in the image")
            first, last = f, l
    if not first:
        die("no partition in the image")
    return first * 512, (last - first + 1) * 512


def unpack_sar_images(z, subdir: str, out_dir: Path, name: str) -> None:
    """A system-as-root image with a vendor partition (Android 9 and later)
    to rootfs/rootfs-<name>.tar: the system partition is the root, and the
    vendor partition is mounted on its /vendor. The partitions are cut out
    of the GPT disk images on the PC and loop-mounted on the phone as root,
    which preserves owners, modes and symlinks."""
    out_dir.mkdir(parents=True, exist_ok=True)
    dev = f"{DEVICE_TMP}/img{name}"
    sh(f"mkdir -p {dev}")
    for part in ("system", "vendor"):
        ext = out_dir / f"{part}.ext4"
        if not ext.exists():
            print(f"cutting the {part} partition out of {part}.img ...")
            with z.open(f"{subdir}/{part}.img") as f:
                head = f.read(1 << 20)
                off, size = gpt_partition(head)
                buf = head[off:]
                left = size - len(buf)
                with open(ext.with_suffix(".tmp"), "wb") as o:
                    if off > len(head):
                        f.read(off - len(head))
                        buf = b""
                        left = size
                    o.write(buf)
                    while left > 0:
                        chunk = f.read(min(left, 1 << 22))
                        if not chunk:
                            die(f"{part}.img ends early")
                        o.write(chunk)
                        left -= len(chunk)
            ext.with_suffix(".tmp").replace(ext)
        print(f"pushing {part}.ext4 ...")
        adb("push", str(ext), f"{dev}/{part}.ext4", capture=False)
    stage = f"{DEVICE_TMP}/stage{name}"
    tar = f"{DEVICE_TMP}/rootfs-{name}.tar"
    print("unpacking on device ...")
    script = (
        f"set -e; umount {stage}/vendor 2>/dev/null || true; umount {stage} 2>/dev/null || true; "
        f"rm -rf {stage}; mkdir -p {stage}; "
        f"mount -t ext4 -o loop,ro {dev}/system.ext4 {stage}; "
        f"[ -d {stage}/vendor ] || {{ echo 'no /vendor directory in the system image'; exit 1; }}; "
        f"mount -t ext4 -o loop,ro {dev}/vendor.ext4 {stage}/vendor; "
        f"tar -cf {tar} -C {stage} .; "
        f"umount {stage}/vendor; umount {stage}; rm -rf {stage} {dev}; chmod 644 {tar}; ls -la {tar}"
    )
    print(root(script, timeout=1800))
    out = ROOTFS_DIR / f"rootfs-{name}.tar"
    ROOTFS_DIR.mkdir(parents=True, exist_ok=True)
    adb("pull", tar, str(out), capture=False)
    write_manifest(out)


def gpt_partitions(f) -> dict[str, tuple[int, int]]:
    """Name to (offset, size) of every partition of a GPT disk image."""
    import struct

    f.seek(0)
    head = f.read(1 << 20)
    if head[512:520] != b"EFI PART":
        die("not a GPT disk image")
    lba, count, size = struct.unpack("<QII", head[512 + 72:512 + 88])
    out = {}
    for i in range(count):
        e = head[lba * 512 + i * size:lba * 512 + (i + 1) * size]
        if len(e) < 128:
            break
        first, last = struct.unpack("<QQ", e[32:48])
        if first:
            out[e[56:128].decode("utf-16-le").rstrip("\x00")] = (first * 512, (last - first + 1) * 512)
    return out


def super_partitions(f, base: int) -> dict[str, list[tuple[int, int]]]:
    """The logical partitions of an Android `super` partition at `base`
    (dynamic partitions, Android 10 and later; liblp's metadata format, as
    lpunpack reads it): name to its linear extents, (offset, size) in
    bytes from the start of the image."""
    import struct

    # The geometry follows 4 KiB reserved bytes; the first metadata slot
    # follows the geometry's two copies.
    f.seek(base + 4096)
    g = f.read(4096)
    if struct.unpack("<I", g[:4])[0] != 0x616C4467:
        die("no dynamic partition geometry in the super partition")
    max_size = struct.unpack("<I", g[40:44])[0]
    f.seek(base + 3 * 4096)
    h = f.read(max_size)
    magic, _major, _minor, hsize = struct.unpack("<IHHI", h[:12])
    if magic != 0x414C5030:
        die("no dynamic partition metadata in the super partition")
    tables_size = struct.unpack("<I", h[44:48])[0]
    descs = struct.unpack("<12I", h[80:128])
    t = h[hsize:hsize + tables_size]

    def table(i: int) -> list[bytes]:
        off, n, sz = descs[3 * i:3 * i + 3]
        return [t[off + k * sz:off + (k + 1) * sz] for k in range(n)]

    extents = table(1)
    out = {}
    for p in table(0):
        name = p[:36].rstrip(b"\x00").decode()
        first, num = struct.unpack("<II", p[40:48])
        parts = []
        for e in extents[first:first + num]:
            sectors, kind, sector, _source = struct.unpack("<QIQI", e[:24])
            if kind != 0:
                die(f"partition {name}: extent type {kind} is not linear")
            parts.append((base + sector * 512, sectors * 512))
        out[name] = parts
    return out


def unpack_super_images(z, subdir: str, out_dir: Path, name: str) -> None:
    """An image with dynamic partitions (the emulator's from Android 11 on:
    system.img is a GPT disk with a `super` partition holding system,
    system_ext, product and vendor) to rootfs/rootfs-<name>.tar: system is
    the root and the others are mounted where Android mounts them, then
    unpacked on the phone as root as in unpack_sar_images."""
    out_dir.mkdir(parents=True, exist_ok=True)
    disk = out_dir / subdir / "system.img"
    if not disk.exists():
        print("unzipping system.img ...")
        z.extract(f"{subdir}/system.img", out_dir)
    dev = f"{DEVICE_TMP}/img{name}"
    sh(f"mkdir -p {dev}")
    with open(disk, "rb") as f:
        logical = super_partitions(f, gpt_partitions(f)["super"][0])
        if "system" not in logical:
            die("no system partition in super")
        # Kernel modules (Android 14, EROFS): the guest has no kernel.
        logical = {p: e for p, e in logical.items() if not p.endswith("_dlkm")}
        for part, extents in logical.items():
            ext = out_dir / f"{part}.ext4"
            if not ext.exists():
                print(f"cutting the {part} partition out of super ...")
                with open(ext.with_suffix(".tmp"), "wb") as o:
                    for off, size in extents:
                        f.seek(off)
                        while size > 0:
                            chunk = f.read(min(size, 1 << 22))
                            if not chunk:
                                die(f"system.img ends early in {part}")
                            o.write(chunk)
                            size -= len(chunk)
                ext.with_suffix(".tmp").replace(ext)
            with open(ext, "rb") as e:
                e.seek(1080)
                if e.read(2) != b"\x53\xef":
                    die(f"{part} is not ext4")
            print(f"pushing {part}.ext4 ...")
            adb("push", str(ext), f"{dev}/{part}.ext4", capture=False)
    stage = f"{DEVICE_TMP}/stage{name}"
    tar = f"{DEVICE_TMP}/rootfs-{name}.tar"
    others = [p for p in logical if p != "system"]
    # Each on its own directory in the root (Android 11 mounts vendor,
    # product and system_ext there; the root's /system/<name> links to it).
    mounts = "".join(
        f"[ -d {stage}/{p} ] || {{ echo 'no /{p} directory in the system image'; exit 1; }}; "
        f"mount -t ext4 -o loop,ro {dev}/{p}.ext4 {stage}/{p}; "
        for p in others
    )
    unmounts = "".join(f"umount {stage}/{p} 2>/dev/null || true; " for p in others)
    # APEX (card E11): the sandbox has no loop devices for apexd, so each
    # /system/apex/<file>.apex is unpacked into /apex/<name>, its name from
    # apex_manifest.pb (field 1; com.android.art.debug.apex holds
    # com.android.art; Android 12's compressed .capex files hold the .apex as
    # their original_apex member). They are there before init starts, and
    # /system/apex is left empty: init's bind mounts (flattened APEX, ro.apex.updatable
    # false, which the profile sets) would become symlinks in the shim, and
    # the linker checks a library's real path against /apex/<name>.
    # /system/apex/<name> keeps only the module's apex_manifest.pb: init
    # lists such directories as the active modules in
    # /apex/apex-info-list.xml (its bind mount onto the full /apex/<name> is a
    # no-op in the shim). Android 12's linkerconfig takes public libraries
    # only from modules listed there as being in /system/apex; ART's
    # namespace is visible to libnativeloader only then (zygote aborted).
    flat = f"{DEVICE_TMP}/flat{name}"
    pay = f"{DEVICE_TMP}/apexpay{name}"
    # Android 14 (from init's removal of flattened modules on) runs the real
    # apexd, which mounts the files itself through the shim's loop devices
    # (nb_shim::loopdev): they stay, a compressed one as the .apex in it,
    # which apexd would otherwise unpack to /data. /bootstrap-apex is /apex's
    # content before apexd's second stage; there is one /apex here.
    keep = name.isdigit() and int(name) >= 34
    dirs = ("system/apex", "system_ext/apex", "product/apex", "vendor/apex") if keep else ("system/apex",)
    files = " ".join(f"{flat}/{d}/*.{ext}" for d in dirs for ext in ("apex", "capex"))
    done = ('case $a in *.capex) cp $s ${a%.capex}.apex; chown 0:0 ${a%.capex}.apex; '
            'chmod 644 ${a%.capex}.apex; rm -f $a;; esac; ' if keep else
            f"rm -f $a; mkdir -p {flat}/system/apex/$n; cp $d/apex_manifest.pb {flat}/system/apex/$n/; ")
    last = f"rm -rf {flat}/bootstrap-apex; ln -s /apex {flat}/bootstrap-apex; " if keep else ""
    flatten = (
        f"cp -a {stage}/. {flat}/; "
        f"for a in {files}; do "
        f"[ -f $a ] || continue; "
        f"rm -rf {pay}; mkdir -p {pay}/mnt; s=$a; "
        f"case $a in *.capex) unzip -q -o $a original_apex -d {pay}; s={pay}/original_apex;; esac; "
        f"unzip -q -o $s apex_payload.img apex_manifest.pb -d {pay}; "
        f"[ $(od -An -tx1 -N1 {pay}/apex_manifest.pb | tr -d ' ') = 0a ] || {{ echo \"$a: no name in apex_manifest.pb\"; exit 1; }}; "
        f"len=$(od -An -tu1 -j1 -N1 {pay}/apex_manifest.pb | tr -d ' '); "
        f"n=$(dd if={pay}/apex_manifest.pb bs=1 skip=2 count=$len 2>/dev/null); d={flat}/apex/$n; mkdir -p $d; "
        f"mount -t ext4 -o loop,ro {pay}/apex_payload.img {pay}/mnt; "
        f"cp -a {pay}/mnt/. $d/; umount {pay}/mnt; "
        f"[ -f $d/apex_manifest.pb ] || cp {pay}/apex_manifest.pb $d/; "
        f"rm -rf $d/lost+found; chown 0:0 $d; chmod 755 $d; "
        f"{done}"
        f"echo apex $n; done; rm -rf {pay}; {last}"
    )
    print("unpacking on device ...")
    script = (
        f"set -e; {unmounts}umount {stage} 2>/dev/null || true; "
        f"rm -rf {stage} {flat}; mkdir -p {stage} {flat}; "
        f"mount -t ext4 -o loop,ro {dev}/system.ext4 {stage}; {mounts}"
        f"{flatten}"
        f"tar -cf {tar} -C {flat} .; "
        f"{unmounts}umount {stage}; rm -rf {stage} {flat} {dev}; chmod 644 {tar}; ls -la {tar}"
    )
    print(root(script, timeout=1800))
    out = ROOTFS_DIR / f"rootfs-{name}.tar"
    ROOTFS_DIR.mkdir(parents=True, exist_ok=True)
    adb("pull", tar, str(out), capture=False)
    write_manifest(out)


def write_manifest(tar_path: Path) -> None:
    """One line per entry: type mode uid gid path [-> link target]."""
    import tarfile

    kinds = {tarfile.REGTYPE: "f", tarfile.AREGTYPE: "f", tarfile.DIRTYPE: "d",
             tarfile.SYMTYPE: "l", tarfile.LNKTYPE: "h", tarfile.CHRTYPE: "c",
             tarfile.BLKTYPE: "b", tarfile.FIFOTYPE: "p"}
    counts: dict[str, int] = {}
    out = tar_path.with_suffix(".manifest.txt")
    with tarfile.open(tar_path) as t, open(out, "w", encoding="utf-8", newline="\n") as m:
        for e in t:
            k = kinds.get(e.type, "?")
            counts[k] = counts.get(k, 0) + 1
            link = f" -> {e.linkname}" if k in "lh" else ""
            m.write(f"{k} {e.mode:04o} {e.uid} {e.gid} {e.name}{link}\n")
    print(f"manifest: {out}  entries by type: {counts}")


# --------------------------------------------------------------------------
# licences (card K7)
# --------------------------------------------------------------------------

LICENCE_ASSETS = ROOT / "app" / "src" / "main" / "assets" / "licences"
# The Rust programs packaged into the APK (cmd_build).
SHIPPED_CRATES = ["nb-supervisor", "nb-loader", "nb-shim"]
LICENCE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)", re.I)


def rust_components() -> list[dict]:
    """Crates linked into the shipped programs: no build-time-only crates."""
    pkgs = []
    for p in SHIPPED_CRATES:
        pkgs += ["-p", p]
    out = run(["cargo", "tree", "-e", "normal,no-proc-macro", "--target", ABIS["arm64"][0],
               "--prefix", "none", "-f", "{p}\t{l}", *pkgs],
              cwd=RUNTIME, capture=True).stdout
    registry = Path.home() / ".cargo" / "registry" / "src"
    seen, comps = set(), []
    for line in out.splitlines():
        if "\t" not in line:
            continue
        spec, lic = line.split("\t", 1)
        parts = spec.split()
        name, ver = parts[0], parts[1].lstrip("v")
        if name.startswith("nb-") or (name, ver) in seen:
            continue
        seen.add((name, ver))
        src = next(iter(registry.glob(f"*/{name}-{ver}")), None)
        files = sorted(f for f in src.iterdir() if f.is_file() and LICENCE_FILE.match(f.name)) if src else []
        if not files:
            die(f"no licence file in the source of crate {name} {ver}")
        comps.append({"name": name, "version": ver, "licence": lic.replace(" (*)", "").strip(),
                      "origin": "Rust crate", "files": files})
    return comps


def gradle_pom(group: str, artifact: str, version: str) -> Path | None:
    base = Path.home() / ".gradle" / "caches" / "modules-2" / "files-2.1" / group / artifact / version
    return next(iter(base.glob(f"*/{artifact}-{version}.pom")), None)


def pom_licences(pom: Path) -> tuple[list[str], str]:
    """The licence names in a POM, following parents; and its packaging."""
    import xml.etree.ElementTree as ET
    root_el = ET.parse(pom).getroot()
    # BouncyCastle's POM has no XML namespace; drop namespaces so both kinds
    # take the same paths.
    for el in root_el.iter():
        if isinstance(el.tag, str) and "}" in el.tag:
            el.tag = el.tag.split("}", 1)[1]
    packaging = root_el.findtext("packaging", "jar")
    names = [l.findtext("name", "").strip() for l in root_el.findall("licenses/license")]
    parent = root_el.find("parent")
    if not names and parent is not None:
        pp = gradle_pom(parent.findtext("groupId", ""), parent.findtext("artifactId", ""),
                        parent.findtext("version", ""))
        if pp:
            names = pom_licences(pp)[0]
    return names, packaging


def java_components() -> list[dict]:
    """The libraries in the release APK, from Gradle's resolved classpath."""
    gradlew = ROOT / ("gradlew.bat" if os.name == "nt" else "gradlew")
    out = run([str(gradlew), "-q", ":app:dependencies", "--configuration", "releaseRuntimeClasspath"],
              cwd=ROOT, capture=True).stdout
    found = {}
    # A version can be a range ("[1.81,1.82) -> 1.81"), as bcutil's is.
    for m in re.finditer(r"--- ([\w.\-]+):([\w.\-]+):([^\s(]+)(?: -> ([\w.\-]+))?", out):
        group, artifact, version = m.group(1), m.group(2), m.group(4) or m.group(3)
        found[(group, artifact)] = version
    comps = []
    for (group, artifact), version in sorted(found.items()):
        pom = gradle_pom(group, artifact, version)
        if pom is None:
            die(f"no POM for {group}:{artifact}:{version} in the Gradle cache")
        names, packaging = pom_licences(pom)
        if packaging == "pom":
            continue  # a BOM: no code
        if not names:
            die(f"no licence in the POM of {group}:{artifact}:{version}")
        comps.append({"name": f"{group}:{artifact}", "version": version, "licence": " / ".join(names),
                      "origin": "Android library"})
    return comps


def cmd_licences(_args) -> int:
    """Writes the app's licences screen data: every third-party component in the APK."""
    rust = rust_components()
    java = java_components()
    # The canonical Apache-2.0 text, from a crate that ships it.
    apache = next(f for c in rust for f in c["files"] if f.name.upper().startswith("LICENSE-APACHE"))

    texts: dict[str, str] = {}   # sha1 -> asset name

    def add_text(path: Path) -> str:
        data = path.read_bytes().replace(b"\r\n", b"\n")
        key = hashlib.sha1(data).hexdigest()[:12]
        if key not in texts:
            texts[key] = f"{key}.txt"
            (LICENCE_ASSETS / texts[key]).write_bytes(data)
        return texts[key]

    if LICENCE_ASSETS.exists():
        shutil.rmtree(LICENCE_ASSETS)
    LICENCE_ASSETS.mkdir(parents=True)
    components = [{
        "name": "Nestbox", "version": "", "licence": "GPL-3.0-or-later", "origin": "this app",
        "texts": [add_text(ROOT / "LICENSE")],
    }, {
        "name": "Android emulator OpenGL renderer (emugl)", "version": "emu-2.0-release",
        "licence": "Apache-2.0", "origin": "C++, renderer/emugl",
        "texts": [add_text(apache)],
    }]
    # SwiftShader (card G15) and the LLVM it contains: SwiftShader's text
    # from the pinned checkout that `nb.py build` makes; LLVM's copy there
    # has no licence file, so LLVM 10's is kept in tools/licences.
    extra = ROOT / "tools" / "licences"
    ss = ROOT / "build" / "ext" / "swiftshader"
    if not (ss / "LICENSE.txt").exists():
        die("SwiftShader's source is missing: run nb.py build first")
    components += [{
        "name": "SwiftShader", "version": SWIFTSHADER_COMMIT[:12],
        "licence": "Apache-2.0", "origin": "C++, OpenGL ES on the CPU (renderer)",
        "texts": [add_text(ss / "LICENSE.txt")],
    }, {
        "name": "LLVM (in SwiftShader)", "version": "10.0",
        "licence": "Apache-2.0 WITH LLVM-exception", "origin": "C++, SwiftShader's JIT",
        "texts": [add_text(extra / "LLVM-10.0.LICENSE.TXT")],
    }]
    # ANGLE (renderer/README.md) and the third-party code compiled into its
    # three libraries. The texts are from ANGLE's pinned revision and its
    # DEPS' revisions (the Android build compiles abseil-cpp, SPIRV-Tools and
    # SPIRV-Headers, libc++, libc++abi, libunwind, zlib, cpu_features,
    # VulkanMemoryAllocator, volk, xxHash, and embeds the Granite etc_decoder
    # and FidelityFX SPD shaders). They are kept in tools/licences because the
    # source checkout is git-ignored.
    for name, version, licence, origin, text in [
        ("ANGLE", ANGLE_COMMIT[:12], "BSD-3-Clause",
         "C++, OpenGL ES and EGL on Vulkan (renderer)", "ANGLE.LICENSE"),
        ("abseil-cpp (in ANGLE)", "cc230bcfdbc1", "Apache-2.0",
         "C++, ANGLE's Vulkan backend", "ANGLE-abseil-cpp.LICENSE"),
        ("SPIRV-Tools (in ANGLE)", "ada1771a9f7a", "Apache-2.0",
         "C++, ANGLE's shader compiler", "ANGLE-SPIRV-Tools.LICENSE"),
        ("SPIRV-Headers (in ANGLE)", "0e710677989b", "MIT / Apache-2.0",
         "C++, ANGLE's shader compiler", ("ANGLE-SPIRV-Headers.LICENSE", "ANGLE-SPIRV-Headers-Apache.LICENSE")),
        ("Vulkan-Headers (in ANGLE)", "78c359741d85", "Apache-2.0",
         "C++, ANGLE's Vulkan backend", "ANGLE-Vulkan-Headers.LICENSE"),
        ("libc++ (in ANGLE)", "4f05e20cbe1d", "Apache-2.0 WITH LLVM-exception",
         "C++, ANGLE's C++ standard library", "ANGLE-libcxx.LICENSE"),
        ("libc++abi (in ANGLE)", "94c5d7a8edc0", "Apache-2.0 WITH LLVM-exception",
         "C++, ANGLE's C++ standard library", "ANGLE-libcxxabi.LICENSE"),
        ("libunwind (in ANGLE)", "e2e6f2a67e94", "Apache-2.0 WITH LLVM-exception",
         "C++, ANGLE's unwinder", "ANGLE-libunwind.LICENSE"),
        ("zlib (in ANGLE)", "788cb3c270e8", "Zlib",
         "C++, ANGLE's Vulkan backend", "ANGLE-zlib.LICENSE"),
        ("cpu_features (in ANGLE)", "936b9ab5515d", "Apache-2.0",
         "C++, ANGLE's Vulkan backend", "ANGLE-cpu_features.LICENSE"),
        ("VulkanMemoryAllocator (in ANGLE)", "56300b29fbfc", "MIT",
         "C++, ANGLE's Vulkan backend", "ANGLE-VulkanMemoryAllocator.LICENSE"),
        ("volk (in ANGLE)", "1ee0b6642ecb", "MIT",
         "C++, ANGLE's Vulkan loader", "ANGLE-volk.LICENSE"),
        ("xxHash (in ANGLE)", "0.8.2", "BSD-2-Clause",
         "C++, ANGLE's common library", "ANGLE-xxHash.LICENSE"),
        ("Granite etc_decoder (in ANGLE)", "cbc9cc966d2b", "MIT",
         "C++, ANGLE's Vulkan shaders", "ANGLE-etc_decoder.LICENSE"),
        ("FidelityFX SPD (in ANGLE)", "1.0", "MIT",
         "C++, ANGLE's Vulkan shaders", "ANGLE-ffx_spd.LICENSE"),
    ]:
        components.append({"name": name, "version": version, "licence": licence, "origin": origin,
                           "texts": [add_text(extra / t) for t in
                                     (text if isinstance(text, tuple) else (text,))]})
    # nb-a32's translator (card Y0) and what it compiles in: its libraries
    # (fmt, mcl) and header-only ones (oaknut, robin-map, Boost).
    tp = A32_DIR / "third_party"
    dyn = tp / "dynarmic"
    if not (dyn / "LICENSE.txt").exists():
        die("Dynarmic's source is missing: git submodule update --init")
    dyn_version = git("-C", str(dyn), "rev-parse", "--short=12", "HEAD")
    for name, version, licence, origin, path in [
        ("Dynarmic", dyn_version, "0BSD", "C++, 32-bit ARM translation (nb-a32), with Nestbox's patches", dyn / "LICENSE.txt"),
        ("fmt (in Dynarmic)", "", "MIT", "C++, nb-a32", dyn / "externals" / "fmt" / "LICENSE.rst"),
        ("mcl (in Dynarmic)", "", "MIT", "C++, nb-a32", dyn / "externals" / "mcl" / "LICENSE"),
        ("oaknut (in Dynarmic)", "", "MIT", "C++, nb-a32's arm64 assembler", dyn / "externals" / "oaknut" / "LICENSE"),
        ("robin-map (in Dynarmic)", "", "MIT", "C++, nb-a32", dyn / "externals" / "robin-map" / "LICENSE"),
        ("Boost (headers)", "", "BSL-1.0", "C++, nb-a32", tp / "ext-boost" / "LICENSE_1_0.txt"),
    ]:
        components.append({"name": name, "version": version, "licence": licence, "origin": origin,
                           "texts": [add_text(path)]})
    for c in rust:
        components.append({k: c[k] for k in ("name", "version", "licence", "origin")}
                          | {"texts": [add_text(f) for f in c["files"]]})
    extra = ROOT / "tools" / "licences"
    for c in java:
        if "Apache" in c["licence"]:
            files = [apache]
        elif "Bouncy Castle" in c["licence"]:
            # MIT-style text from bouncycastle.org (bcprov/bcutil/bcpkix).
            files = [extra / "BouncyCastle.LICENSE"]
        elif c["name"].startswith("dev.rikka.shizuku:"):
            # MIT: its own copyright notice, kept in the repository.
            files = [extra / "Shizuku-API.LICENSE"]
        else:
            die(f"no licence text for {c['name']} ({c['licence']}); add one under tools/licences/")
        components.append(c | {"texts": [add_text(f) for f in files]})
    # Vendored from pinned source in third_party/: Gradle reports these as
    # project modules, not as group:artifact dependencies.
    components.append({
        "name": "libadb-android (vendored)", "version": "3.1.1",
        "licence": "GPL-3.0-or-later OR Apache-2.0",
        "origin": "Java, ADB client for Wireless debugging (third_party/libadb)",
        "texts": [add_text(ROOT / "third_party" / "libadb" / "COPYING"),
                  add_text(ROOT / "third_party" / "libadb" / "LICENSES" / "Apache-2.0")],
    })
    components.append({
        "name": "spake2-java (vendored)", "version": "2.2.1",
        "licence": "LGPL-3.0",
        "origin": "Java and C, SPAKE2 for Wireless debugging (third_party/spake2)",
        "texts": [add_text(ROOT / "third_party" / "spake2" / "LICENSE")],
    })
    (LICENCE_ASSETS / "index.json").write_text(json.dumps({"components": components}, indent=1) + "\n",
                                               encoding="utf-8")
    print(f"{len(components)} components, {len(texts)} licence texts -> {LICENCE_ASSETS}")
    return 0


# --------------------------------------------------------------------------
# misc
# --------------------------------------------------------------------------

def cmd_logcat(_args) -> int:
    return run([adb_path(), "logcat", "-v", "threadtime"], check=False).returncode


def cmd_shell(_args) -> int:
    return run([adb_path(), "shell"], check=False).returncode


def cmd_root(args) -> int:
    print(root(" ".join(args.command), check=False), end="")
    return 0


# --- Releases (card R8, docs/specs/release.md) ---

GITHUB_REPO = "BrainCluster/nestbox"
APK_KEY = Path.home() / ".nestbox" / "apk-release.p12"
APK_KEY_PASS = Path.home() / ".nestbox" / "apk-release.pass"
APK_KEY_ALIAS = "nestbox"
APK_CERT_SHA256 = ROOT / "keys" / "apk-signing.sha256"
ROM_PUB = ROOT / "keys" / "rom-signing.pub"
RELEASE_OUT = ROOT / "build" / "release"
# The release's ROM, under a name without a version, so that
# releases/latest/download/<name> always finds the newest (Updates.kt).
RELEASE_ROM = "nbox-7-1-arm64"
# Nestbox's other ROMs, attached too (from 0.2.0), with the AOSP tag each is
# built from (guest/build.sh, rom-build.md).
RELEASE_EXTRA_ROMS = {
    "nbox-4-4-arm": "android-4.4.4_r2",
    "nbox-5-1-arm64": "android-5.1.1_r38",
    "nbox-9-arm64": "android-9.0.0_r61",
    # From 0.2.2 (rom-build.md section 11).
    "nbox-11-arm64": "android-11.0.0_r48",
    "nbox-12-arm64": "android-12.0.0_r34",
    "nbox-13-arm64": "android-13.0.0_r84",
    # From 0.7.4 (rom-build.md section 12).
    "nbox-14-arm64": "android-security-14.0.0_r32",
    "nbox-15-arm64": "android-security-15.0.0_r20",
}


def app_version() -> tuple[str, int]:
    g = (ROOT / "app" / "build.gradle.kts").read_text(encoding="utf-8")
    name = re.search(r'versionName = "([^"]+)"', g)
    code = re.search(r"versionCode = (\d+)", g)
    if not name or not code:
        die("app/build.gradle.kts: versionName or versionCode not found")
    return name.group(1), int(code.group(1))


def version_code(name: str) -> int:
    """The rule app/build.gradle.kts follows: 1.2.3 is 10203."""
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", name)
    if not m or int(m.group(2)) > 99 or int(m.group(3)) > 99:
        die(f"bad version {name!r}: MAJOR.MINOR.PATCH, minor and patch below 100")
    return int(m.group(1)) * 10000 + int(m.group(2)) * 100 + int(m.group(3))


def checked_version(want: str | None) -> str:
    name, code = app_version()
    if want and want.removeprefix("v") != name:
        die(f"the app is version {name} (app/build.gradle.kts), not {want}")
    if code != version_code(name):
        die(f"versionCode {code} does not follow versionName {name}: it should be {version_code(name)}")
    return name


def build_tool(name: str) -> str:
    bt = sorted((sdk_root() / "build-tools").iterdir(), key=lambda p: [int(x) for x in re.findall(r"\d+", p.name)])
    if not bt:
        die("no Android build-tools installed")
    return str(bt[-1] / (name + (".bat" if os.name == "nt" else "")))


def zip_parts(data: bytes) -> tuple[int, int, int]:
    """Central directory offset and size, and the end record's offset."""
    eocd = data.rfind(b"PK\x05\x06", max(0, len(data) - 65557))
    if eocd < 0:
        raise ValueError("not a zip file")
    cd_size, cd_off = struct.unpack_from("<II", data, eocd + 12)
    if cd_off + cd_size != eocd:
        raise ValueError("zip comment or zip64: not an APK this tool knows")
    return cd_off, cd_size, eocd


def apk_matches(signed: bytes, unsigned: bytes) -> str | None:
    """None if `signed` is `unsigned` with an APK signing block (v2/v3)
    inserted before its central directory and nothing else changed: the
    check F-Droid makes of a reproducible build (apksigcopier). Otherwise
    what differs."""
    try:
        su, ss, se = zip_parts(unsigned)
        gu, gs, ge = zip_parts(signed)
    except ValueError as e:
        return str(e)
    if signed[:su] != unsigned[:su]:
        n = next(i for i in range(su) if i >= len(signed) or signed[i] != unsigned[i])
        return f"the entries differ from byte {n}"
    if not signed[su:gu].endswith(b"APK Sig Block 42"):
        return "no APK signing block between the entries and the central directory"
    if signed[gu:gu + gs] != unsigned[su:su + ss]:
        return "the central directories differ"
    eu, eg = bytearray(unsigned[se:]), bytearray(signed[ge:])
    eu[16:20] = eg[16:20] = b"\0\0\0\0"
    if eu != eg:
        return "the end records differ"
    return None


def release_apk_unsigned() -> Path:
    return ROOT / "app" / "build" / "outputs" / "apk" / "release" / "app-release-unsigned.apk"


def cmd_release_build(args) -> int:
    """The unsigned release APK, as CI builds it from a tag (and as F-Droid
    would): build/release/<version>/nestbox-<version>-unsigned.apk."""
    v = checked_version(args.version)
    build_runtime()
    # No build cache: every output comes from this checkout.
    run([gradlew(), ":app:clean", ":app:assembleRelease", "-q", "--no-build-cache", "--no-configuration-cache"], cwd=ROOT)
    out = RELEASE_OUT / v
    out.mkdir(parents=True, exist_ok=True)
    dst = out / f"nestbox-{v}-unsigned.apk"
    shutil.copyfile(release_apk_unsigned(), dst)
    print(f"{dst} ({dst.stat().st_size // (1 << 20)} MiB) sha256 {hashlib.sha256(dst.read_bytes()).hexdigest()}")
    return 0


def git(*a, check=True) -> str:
    r = subprocess.run(["git", *a], cwd=ROOT, text=True, capture_output=True)
    if check and r.returncode != 0:
        die(f"git {' '.join(a)}: {r.stderr.strip()}")
    return r.stdout.strip()


def rom_package_info(path: Path) -> dict:
    """Checks a .nbrom's signature with the project key; returns its rom.json."""
    import tarfile
    import tempfile
    with tarfile.open(path) as t, tempfile.TemporaryDirectory() as d:
        names = t.getnames()
        if names[:2] != ["rom.json", "rom.json.minisig"]:
            die(f"{path.name} is not signed (entries {names})")
        for n in names[:2]:
            Path(d, n).write_bytes(t.extractfile(n).read())
        if not NB_SIGN.exists():
            run(["cargo", "build", "--release", "--manifest-path", str(ROOT / "tools" / "nb-sign" / "Cargo.toml")])
        r = run([str(NB_SIGN), "verify", str(ROM_PUB), str(Path(d, "rom.json"))], check=False, capture=True)
        if r.returncode != 0:
            die(f"{path.name}: the signature does not verify with {ROM_PUB.name}: {r.stdout.strip()}")
        return {"manifest": json.loads(Path(d, "rom.json").read_text(encoding="utf-8")),
                "manifest_bytes": Path(d, "rom.json").read_bytes()}


def cmd_release_tag(args) -> int:
    """Tags HEAD as v<version> (locally). Pushing the tag starts CI's
    release build; this command only prints how."""
    v = checked_version(args.version)
    # Changes inside a submodule's checkout do not count: the build applies
    # Nestbox's patches to Dynarmic's there (nb-a32), and CI does the same.
    if git("status", "--porcelain", "--ignore-submodules=dirty"):
        die("the working tree has changes: commit them first")
    rom = ROM_OUT / f"{RELEASE_ROM}.nbrom"
    if not rom.exists():
        die(f"{rom} missing: nb.py rom pack --from-build build/nbox")
    info = rom_package_info(rom)["manifest"]
    for extra in RELEASE_EXTRA_ROMS:
        if not (ROM_OUT / f"{extra}.nbrom").exists():
            die(f"{ROM_OUT / f'{extra}.nbrom'} missing: nb.py rom pack --from-build <its build>")
        rom_package_info(ROM_OUT / f"{extra}.nbrom")
    tag = f"v{v}"
    if git("tag", "--list", tag):
        die(f"{tag} exists already")
    git("tag", "-a", tag, "-m", f"Nestbox {v}")
    print(f"tagged {git('rev-parse', '--short', 'HEAD')} as {tag}; ROM {info['id']} build {info.get('build', {}).get('version')}")
    print(f"next: git push origin {tag}   (CI builds the APK into a draft release)")
    print(f"then: python tools/nb.py release finish {v} --publish")
    return 0


def gh(*a, capture=True) -> str:
    if not shutil.which("gh"):
        die("the GitHub CLI (gh) is needed: https://cli.github.com, then gh auth login")
    r = subprocess.run(["gh", *a, "-R", GITHUB_REPO], cwd=ROOT, text=True,
                       capture_output=capture, encoding="utf-8", errors="replace")
    if r.returncode != 0:
        die(f"gh {' '.join(a)} failed: {(r.stderr or '').strip()}")
    return (r.stdout or "").strip()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for blk in iter(lambda: f.read(1 << 20), b""):
            h.update(blk)
    return h.hexdigest()


def cmd_release_finish(args) -> int:
    """Signs CI's unsigned APK on this PC (the key never leaves it), checks
    it is that build plus a signature, adds the signed ROM, the checksums
    and the notes, and with --publish uploads them and publishes the
    draft release."""
    v = checked_version(args.version)
    tag = f"v{v}"
    out = RELEASE_OUT / v
    out.mkdir(parents=True, exist_ok=True)
    unsigned = out / f"nestbox-{v}-unsigned.apk"
    if args.apk:
        if Path(args.apk).resolve() != unsigned.resolve():
            shutil.copyfile(args.apk, unsigned)
    else:
        unsigned.unlink(missing_ok=True)
        gh("release", "download", tag, "-p", unsigned.name, "-D", str(out))
    for f in (APK_KEY, APK_KEY_PASS):
        if not f.exists():
            die(f"{f} missing: the APK signing key (release.md section 3)")

    apk = out / f"nestbox-{v}.apk"
    apk.unlink(missing_ok=True)
    run([build_tool("apksigner"), "sign", "--ks", APK_KEY, "--ks-pass", f"file:{APK_KEY_PASS}",
         "--ks-key-alias", APK_KEY_ALIAS, "--alignment-preserved", "--v1-signing-enabled", "false",
         "--out", apk, unsigned])
    Path(str(apk) + ".idsig").unlink(missing_ok=True)
    certs = run([build_tool("apksigner"), "verify", "--print-certs", apk], capture=True).stdout
    m = re.search(r"Signer #1 certificate SHA-256 digest: ([0-9a-f]{64})", certs)
    want = APK_CERT_SHA256.read_text(encoding="utf-8").strip()
    if not m or m.group(1) != want:
        die(f"signed with {m.group(1) if m else '?'}, not the key in {APK_CERT_SHA256.name} ({want})")
    diff = apk_matches(apk.read_bytes(), unsigned.read_bytes())
    if diff:
        die(f"the signed APK is not the unsigned build plus a signature: {diff}")
    print(f"signed {apk.name}: certificate {want[:16]}..., otherwise the unsigned build byte for byte")

    rom_src = Path(args.rom) if args.rom else ROM_OUT / f"{RELEASE_ROM}.nbrom"
    info = rom_package_info(rom_src)
    man = info["manifest"]
    if man["id"] != RELEASE_ROM:
        die(f"{rom_src.name} is ROM {man['id']}, the release carries {RELEASE_ROM}")
    rom = out / f"{RELEASE_ROM}.nbrom"
    if rom_src.resolve() != rom.resolve():
        shutil.copyfile(rom_src, rom)
    (out / f"{RELEASE_ROM}.json").write_bytes(info["manifest_bytes"])

    assets = [apk, rom, out / f"{RELEASE_ROM}.json"]
    # The other ROMs: package and manifest each, checked like the first.
    extras = []
    for rid, rtag in RELEASE_EXTRA_ROMS.items():
        src = ROM_OUT / f"{rid}.nbrom"
        xinfo = rom_package_info(src)
        if xinfo["manifest"]["id"] != rid:
            die(f"{src.name} is ROM {xinfo['manifest']['id']}, not {rid}")
        dst = out / f"{rid}.nbrom"
        if src.resolve() != dst.resolve():
            shutil.copyfile(src, dst)
        (out / f"{rid}.json").write_bytes(xinfo["manifest_bytes"])
        assets += [dst, out / f"{rid}.json"]
        extras.append((rid, rtag, xinfo["manifest"]))
    sums = out / "SHA256SUMS"
    with open(sums, "w", encoding="utf-8", newline="\n") as f:
        for a in assets:
            f.write(f"{sha256_file(a)}  {a.name}\n")
    assets.append(sums)

    commit = git("rev-list", "-n", "1", tag, check=False) or git("rev-parse", "HEAD")
    b = man.get("build", {})
    aosp = re.search(r'AOSP_TAG:-([A-Za-z0-9_.-]+)', (ROOT / "guest" / "build.sh").read_text(encoding="utf-8"))
    notes = out / "NOTES.md"
    # What changed, for the people who update: docs/releases/<version>.md.
    changes = ROOT / "docs" / "releases" / f"{v}.md"
    news = changes.read_text(encoding="utf-8").strip() + "\n\n## Files\n\n" if changes.exists() else ""
    extra_rows = "".join(
        f"| `{rid}.nbrom` | {m['name']}, build {m.get('build', {}).get('version', '?')}: "
        f"in the app, **Import ROM...** (the downloaded file) or **Download ROM...** (its address) |\n"
        f"| `{rid}.json` | its signed manifest |\n" for rid, _, m in extras)
    extra_src = "".join(
        f"- {m['name']}: AOSP `{rtag}` (fingerprint `{m.get('build', {}).get('fingerprint', '?')}`)\n"
        for _, rtag, m in extras)
    notes.write_text(news + f"""Nestbox {v}.

| File | What |
|---|---|
| `{apk.name}` | the app (Android 10 or later, arm64) |
| `{rom.name}` | {man['name']}, build {b.get('version', '?')}: in the app, **Download ROM...** |
| `{RELEASE_ROM}.json` | the ROM's signed manifest, which the app's update check reads |
{extra_rows}| `SHA256SUMS` | checksums of the above |

The APK's signing certificate has the SHA-256 fingerprint
`{want}` (`keys/apk-signing.sha256`).
The ROMs are signed with the project key in `keys/rom-signing.pub`; the app
checks that signature and the archive's checksum before it installs a ROM.

The APK is built by CI from tag `{tag}` (commit `{commit[:12]}`) and can be rebuilt
from source byte for byte, apart from its signature: `python tools/nb.py release verify {v}`
(docs/specs/release.md).

The ROMs are built from AOSP with the patches and device files under `guest/`, each as at
the release it first came with (docs/specs/release.md lists them):

- {man['name']}: AOSP `{aosp.group(1) if aosp else '?'}` (fingerprint `{b.get('fingerprint', '?')}`)
{extra_src}""", encoding="utf-8", newline="\n")
    print(f"release {tag} ready in {out}:")
    for a in assets:
        print(f"  {a.name} ({a.stat().st_size:,} bytes)")

    if args.publish:
        gh("release", "upload", tag, *map(str, assets), "--clobber", capture=False)
        gh("release", "delete-asset", tag, unsigned.name, "--yes")
        gh("release", "edit", tag, "--title", f"Nestbox {v}", "--notes-file", str(notes),
           "--draft=false", "--latest")
        print(f"published: https://github.com/{GITHUB_REPO}/releases/tag/{tag}")
    else:
        print("not published (--publish uploads these and publishes the draft)")
    return 0


def cmd_release_verify(args) -> int:
    """Rebuilds the APK from this checkout (or takes --unsigned) and checks
    the published one is that build plus a signature."""
    v = checked_version(args.version)
    out = RELEASE_OUT / v
    if args.unsigned:
        unsigned = Path(args.unsigned)
    else:
        cmd_release_build(argparse.Namespace(version=v))
        unsigned = out / f"nestbox-{v}-unsigned.apk"
    if args.signed:
        signed = Path(args.signed)
    else:
        import urllib.request
        out.mkdir(parents=True, exist_ok=True)
        signed = out / f"nestbox-{v}.published.apk"
        url = f"https://github.com/{GITHUB_REPO}/releases/download/v{v}/nestbox-{v}.apk"
        print(f"downloading {url}")
        with urllib.request.urlopen(url, timeout=120) as r, open(signed, "wb") as f:
            shutil.copyfileobj(r, f)
    diff = apk_matches(signed.read_bytes(), unsigned.read_bytes())
    if diff:
        print(f"not reproduced: {diff}")
        return 1
    print(f"reproduced: {signed.name} is {unsigned.name} plus a signature")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(prog="nb.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("doctor").set_defaults(fn=cmd_doctor)

    b = sub.add_parser("build")
    b.add_argument("--target-sdk", type=int)
    b.add_argument("--no-apk", action="store_true")
    b.set_defaults(fn=cmd_build)

    i = sub.add_parser("install")
    i.set_defaults(fn=cmd_install)

    ins = sub.add_parser("instrument", help="app instrumentation tests; keeps the app's data")
    ins.add_argument("--class", dest="cls", help="one test class, e.g. org.nestbox.app.IpcRoundTripTest")
    ins.add_argument("--timeout", type=int, default=900)
    ins.add_argument("--arg", action="append", metavar="KEY=VALUE", help="test argument (-e)")
    ins.set_defaults(fn=cmd_instrument)

    t = sub.add_parser("test")
    t.add_argument("program")
    t.add_argument("--mode", choices=["shell", "app", "both"], default="both")
    t.add_argument("--abi", choices=["arm64", "arm32", "both"], default="both")
    t.add_argument("--target-sdk", type=int)
    t.add_argument("--service", action="store_true",
                   help="run through the foreground service (long tests)")
    t.add_argument("--timeout", type=int, default=60)
    t.add_argument("extra", nargs="*", help="arguments for the program (after --)")
    t.set_defaults(fn=cmd_test)

    rf = sub.add_parser("rootfs")
    rfsub = rf.add_subparsers(dest="rootfs_cmd", required=True)
    f = rfsub.add_parser("fetch")
    f.add_argument("api")
    f.set_defaults(fn=cmd_rootfs_fetch)
    ri = rfsub.add_parser("import", help="rootfs tar from a ROM build (rootfs.tar.zst, or system.img and ramdisk.img)")
    ri.add_argument("dir", help="directory with rootfs.tar.zst (build.sh package), or system.img and ramdisk.img")
    ri.add_argument("--name", default="nbox-25", help="result: rootfs/rootfs-<name>.tar")
    ri.set_defaults(fn=cmd_rootfs_import)

    rm = sub.add_parser("rom")
    rmsub = rm.add_subparsers(dest="rom_cmd", required=True)
    rp = rmsub.add_parser("pack", help="make a signed .nbrom from a ROM build or a development rootfs tar")
    rp.add_argument("--api", type=int, default=25)
    rp.add_argument("--rootfs", help="rootfs tar (default: rootfs/rootfs-<api>.tar)")
    rp.add_argument("--from-build", metavar="DIR",
                    help="own ROM: rootfs.tar.zst and rootfs.json from guest/build.sh package")
    rp.add_argument("--id", help="lowercase letters, digits and -, at most 32; default: nbox-<version>-arm64 (--from-build), aosp-<version>-dev")
    rp.add_argument("--name")
    rp.add_argument("--level", type=int, default=9, help="zstd level")
    rp.add_argument("--unsigned", action="store_true")
    rp.add_argument("--push", action="store_true", help=f"copy it to {DEVICE_TMP} on the phone")
    rp.set_defaults(fn=cmd_rom_pack)
    rt = rmsub.add_parser("test", help="import a package through the app and boot a virtual phone from it")
    rt.add_argument("package", help=".nbrom file")
    rt.add_argument("--timeout", type=int, default=1200)
    rt.set_defaults(fn=cmd_rom_test)

    rel = sub.add_parser("release", help="releases (docs/specs/release.md)")
    relsub = rel.add_subparsers(dest="release_cmd", required=True)
    rb = relsub.add_parser("build", help="the unsigned release APK, as CI builds it")
    rb.add_argument("version", nargs="?", help="check the app is this version")
    rb.set_defaults(fn=cmd_release_build)
    rtg = relsub.add_parser("tag", help="tag HEAD as v<version> (not pushed)")
    rtg.add_argument("version")
    rtg.set_defaults(fn=cmd_release_tag)
    rfi = relsub.add_parser("finish", help="sign CI's APK on this PC, add the ROM and checksums")
    rfi.add_argument("version")
    rfi.add_argument("--apk", help="the unsigned APK (default: download it from the draft release)")
    rfi.add_argument("--rom", help=f"the ROM package (default: build/roms/{RELEASE_ROM}.nbrom)")
    rfi.add_argument("--publish", action="store_true", help="upload and publish the draft release")
    rfi.set_defaults(fn=cmd_release_finish)
    rve = relsub.add_parser("verify", help="rebuild the APK and compare it with the published one")
    rve.add_argument("version")
    rve.add_argument("--unsigned", help="an unsigned build to compare (default: build it now)")
    rve.add_argument("--signed", help="the signed APK (default: download the published one)")
    rve.set_defaults(fn=cmd_release_verify)

    g = sub.add_parser("guest")
    gsub = g.add_subparsers(dest="guest_cmd", required=True)
    gs = gsub.add_parser("setup")
    gs.add_argument("--rootfs", "--api", dest="api", default="25",
                    help="rootfs name: rootfs-<name>.tar (25: emulator image, nbox-25: own ROM)")
    gs.set_defaults(fn=cmd_guest_setup)
    gr = gsub.add_parser("run")
    gr.add_argument("--trace", action="store_true")
    gr.add_argument("--timeout", type=int, default=120)
    gr.add_argument("command", nargs="+")
    gr.set_defaults(fn=cmd_guest_run)
    gt = gsub.add_parser("test")
    gt.add_argument("suite")
    gt.add_argument("--timeout", type=int, default=300)
    gt.add_argument("--boot", type=int, nargs="?", const=14, default=0, metavar="SECONDS",
                    help="boot the guest first and stop it afterwards (default wait: 14 s)")
    gt.add_argument("--gpu", action="store_true",
                    help="with --boot: boot through the app's service with GPU rendering (Android 9 needs it)")
    gt.add_argument("--translate32", action="store_true",
                    help="with --boot: run the guest's 32-bit code under nb-a32 (card Y8)")
    gt.set_defaults(fn=cmd_guest_test)
    gsub.add_parser("stop").set_defaults(fn=cmd_guest_stop)
    for name, usage in (("tap", "X Y"), ("swipe", "X1 Y1 X2 Y2 [MS]"), ("key", "LINUX_KEY_CODE")):
        gi = gsub.add_parser(name, help=usage)
        gi.add_argument("values", nargs="+", type=int, metavar="N")
        gi.set_defaults(fn=cmd_guest_input)
    gf = gsub.add_parser("fps")
    gf.add_argument("seconds", nargs="?", type=int, default=5)
    gf.set_defaults(fn=cmd_guest_fps)
    gsub.add_parser("uitest").set_defaults(fn=cmd_guest_uitest)
    gsub.add_parser("installtest").set_defaults(fn=cmd_guest_installtest)
    gsub.add_parser("audiotest").set_defaults(fn=cmd_guest_audiotest)
    gsub.add_parser("sensortest").set_defaults(fn=cmd_guest_sensortest)
    gsub.add_parser("keytest").set_defaults(fn=cmd_guest_keytest)
    gsub.add_parser("app32test").set_defaults(fn=cmd_guest_app32test)
    gsub.add_parser("app32bench").set_defaults(fn=cmd_guest_app32bench)
    gss = gsub.add_parser("screenshot")
    gss.add_argument("out", nargs="?", default="guest.png")
    gss.set_defaults(fn=cmd_guest_screenshot)
    gsc = gsub.add_parser("script")
    gsc.add_argument("file")
    gsc.add_argument("--timeout", type=int, default=120)
    gsc.set_defaults(fn=cmd_guest_script)
    gcp = gsub.add_parser("cprog", help="build tools/guest/<name>.c and run it in the guest")
    gcp.add_argument("name")
    gcp.add_argument("--timeout", type=int, default=60)
    gcp.add_argument("--arm32", action="store_true", help="build it for 32-bit ARM")
    gcp.set_defaults(fn=cmd_guest_cprog)
    gb = gsub.add_parser("boot")
    gb.add_argument("--seconds", type=int, default=10)
    gb.add_argument("--lines", type=int, default=60)
    gb.add_argument("--all", action="store_true")
    gb.add_argument("--trace", action="store_true")
    gb.add_argument("--out", type=int, default=3000, help="characters of runner output to show")
    gb.add_argument("--trace-binder", action="store_true", help="log every binder transaction")
    gb.add_argument("--cpu-renderer", action="store_true",
                    help="with --gpu: the renderer draws with SwiftShader on the CPU (card G15)")
    gb.add_argument("--keep", action="store_true", help="leave the guest running")
    gb.add_argument("--gpu", action="store_true",
                    help="start through the app's VmService with GPU rendering (needs adb root)")
    gb.add_argument("--display", metavar="WxH@DPI", help="the guest's screen, e.g. 1080x1920@420 (card K8)")
    gb.add_argument("--su", action="store_true", help="apps in the guest may use su (card R7)")
    gb.add_argument("--mic-tone", type=int, metavar="HZ",
                    help="with --gpu: the app sends a test tone as the guest's microphone (audiotest)")
    gb.add_argument("--translate32", action="store_true",
                    help="run the guest's 32-bit code under nb-a32 (card Y8); with --gpu the container's setting")
    gb.set_defaults(fn=cmd_guest_boot)
    gsub.add_parser("displaytest").set_defaults(fn=cmd_guest_displaytest)
    gsub.add_parser("additionstest").set_defaults(fn=cmd_guest_additionstest)
    gbt = gsub.add_parser("boottime")
    gbt.add_argument("--runs", type=int, default=3)
    gbt.add_argument("--timeout", type=int, default=120, help="seconds per boot")
    gbt.set_defaults(fn=cmd_guest_boottime)
    gstat = gsub.add_parser("stats", help="syscalls that reached the shim since boot (traps, fast calls)")
    gstat.add_argument("--container", default="main")
    gstat.add_argument("--top", type=int, default=25)
    gstat.set_defaults(fn=cmd_guest_stats)
    gsub.add_parser("sh").set_defaults(fn=cmd_guest_sh)

    sub.add_parser("licences", help="regenerate the app's licences screen data").set_defaults(fn=cmd_licences)
    sub.add_parser("logcat").set_defaults(fn=cmd_logcat)
    sub.add_parser("shell").set_defaults(fn=cmd_shell)
    r = sub.add_parser("root")
    r.add_argument("command", nargs="+")
    r.set_defaults(fn=cmd_root)

    args = ap.parse_args()
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
