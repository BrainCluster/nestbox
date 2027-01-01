#!/usr/bin/env python3
"""Runs many APKs, one at a time, in a virtual phone and reports what went
wrong: installs, starts, watches, taps at random, leaves and returns,
uninstalls. For finding Nestbox's bugs with other people's apps.

    NB_CONTAINER=games-4-4 python tools/gametest.py selftest
    NB_CONTAINER=games-4-4 python tools/gametest.py run --apks DIR --list games.csv --round 1 --out RESULTS
    python tools/gametest.py report --out RESULTS

The list is a CSV with the columns `file` (relative to DIR) and `rounds`
(numbers), and the facts `package`, `activity`, `min_sdk`. A file may be a
folder with the parts of an app in several APKs. A run continues
where it stopped: apps with a result.json are skipped. The guest must be one
made for tests: apps are installed and removed in it.
"""
import argparse
import collections
import csv
import json
import re
import struct
import subprocess
import sys
import threading
import time
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import nb  # noqa: E402

GAME_APK = "/data/local/tmp/game.apk"
SHOTS = ["5s", "15s", "30s", "tapped", "home", "back-again"]
MIN_FREE_KB = 700_000  # the phone's free memory below which the app is stopped
SCREEN_ONE_COLOUR = 0.985

# Everything about one app, in the guest's own shell (Android 4.4's has no
# head, wc or timeout). Marks go to a file, so that a hang shows where.
SCRIPT = r"""
cd /data/local/tmp
P='@PKG@'; A='@ACT@'
mark() { echo "$1" >> marks; }
# The PC takes the picture from Nestbox's renderer (the guest's screencap is
# black with the GPU): the next frame, so the screen is drawn again until then.
shot() {
  echo $1 > want; i=0
  while [ -e want -a $i -lt 24 ]; do service call SurfaceFlinger 1004 > /dev/null; sleep 0.25; i=$((i+1)); done
  rm -f want
}
# Android 14's dump no longer has the count, but its statistics have.
flips() {
  f=$(dumpsys SurfaceFlinger | grep -m 1 flips=)
  [ -n "$f" ] || f=$(dumpsys SurfaceFlinger --timestats -dump 2> /dev/null | grep -m 1 totalFrames | sed 's/.* = /flips=/')
  echo "$f"
}
focus() { dumpsys activity activities | grep -m 1 -E 'mFocusedActivity|mResumedActivity|topResumedActivity'; }
servers() { ps | grep -E ' (system_server|/system/bin/surfaceflinger|/system/bin/mediaserver|zygote)$'; }
# An earlier app's "has stopped" would stay on top of this one.
i=0
while [ $i -lt 8 ] && dumpsys window windows | grep mCurrentFocus | grep -q -E 'Application Error|Not Responding'; do
  input keyevent 66; i=$((i+1))
done
dumpsys SurfaceFlinger --timestats -enable > /dev/null 2>&1
input keyevent 3; sleep 1
mark "servers-before: $(servers | while read u p r; do echo -n "$p "; done)"
mark "start"
# In the background: it waits for ever for an app that shows no window.
# With a launcher's action: some apps crash without one.
am start -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$P/$A" > am.txt 2>&1 &
sleep 6; shot 0;
mark "am: $(grep -E 'Status|TotalTime|Error|Exception' am.txt | while read l; do echo -n "$l; "; done)"; mark "focus-5s: $(focus)"
sleep 8; shot 1
mark "flips-a: $EPOCHREALTIME $(flips)"
sleep 14
mark "flips-b: $EPOCHREALTIME $(flips)"
shot 2; mark "focus-30s: $(focus)"
mark "monkey"
monkey -p "$P" --pct-touch 65 --pct-motion 25 --pct-trackball 0 --pct-nav 5 --pct-majornav 5 --pct-syskeys 0 \
  --pct-appswitch 0 --pct-flip 0 --pct-anyevent 0 -s 42 --throttle 120 110 > monkey.txt 2>&1
sleep 1; shot 3; mark "focus-tapped: $(focus)"
input keyevent 3; sleep 2; shot 4; mark "focus-home: $(focus)"
am start -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$P/$A" > /dev/null 2>&1
sleep 4; shot 5; mark "focus-back: $(focus)"
input keyevent 4; sleep 1
mark "servers-after: $(servers | while read u p r; do echo -n "$p "; done)"
am force-stop "$P"
kill %1 2> /dev/null
mark "done"
"""


# --------------------------------------------------------------------------
# The phone and the guest
# --------------------------------------------------------------------------

def base() -> str:
    return f"files/{nb.CONTAINER}"


def cat(path: str) -> bytes:
    """A file of the container, whole."""
    r = subprocess.run([nb.adb_path(), "exec-out", f"run-as {nb.pkg_name(None)} cat {base()}/{path} 2>/dev/null"],
                       capture_output=True, timeout=120)
    return r.stdout


def size(path: str) -> int:
    out = nb.sh(f"run-as {nb.pkg_name(None)} stat -c %s {base()}/{path} 2>/dev/null", check=False).strip()
    return int(out) if out.isdigit() else 0


def tail(path: str, start: int) -> str:
    """What was added to a log since it was `start` bytes long."""
    if size(path) < start:
        start = 0
    r = subprocess.run([nb.adb_path(), "exec-out",
                        f"run-as {nb.pkg_name(None)} tail -c +{start + 1} {base()}/{path} 2>/dev/null"],
                       capture_output=True, timeout=120)
    return r.stdout.decode("utf-8", "replace")


def mem_free_kb() -> int:
    m = re.search(r"MemAvailable:\s+(\d+)", nb.sh("cat /proc/meminfo", check=False))
    return int(m[1]) if m else 0


def guest_pids() -> list[tuple[str, str]]:
    """The guest's processes, seen from the phone: id and name."""
    out = nb.sh(f"run-as {nb.pkg_name(None)} ps -A -o PID,ARGS", check=False)
    found = []
    for line in out.splitlines():
        m = re.search(r"^\s*(\d+)\s.*?libnb_loader\S*\s+\S+\s+(.*)", line)
        if m:
            found.append((m[1], m[2].strip()[:80]))
    return found


def kill_guest(pids: list[str]) -> None:
    """Kills by id: the phone's pkill -f also kills nb-run, and with it the guest."""
    if pids:
        nb.sh(f"run-as {nb.pkg_name(None)} kill -9 {' '.join(pids)}", check=False)


def guest_processes() -> collections.Counter:
    """How many processes of each name the guest has."""
    return collections.Counter(name for _, name in guest_pids())


def host_state() -> dict:
    """What a leak would make grow."""
    p = nb.pkg_name(None)
    vm = nb.sh(f"pidof {p}:vm", check=False).split()
    st = {"free_mb": mem_free_kb() >> 10}
    if vm:
        st["vm_fds"] = int(nb.sh(f"run-as {p} ls /proc/{vm[0]}/fd 2>/dev/null | wc -l", check=False).strip() or 0)
        rss = re.search(r"VmRSS:\s+(\d+)", nb.sh(f"cat /proc/{vm[0]}/status 2>/dev/null", check=False))
        st["vm_rss_mb"] = int(rss[1]) >> 10 if rss else 0
        if nb.has_root():
            g = nb.root(f"cat /sys/class/kgsl/kgsl/proc/{vm[0]}/gpumem_mapped 2>/dev/null", check=False).strip()
            st["gpu_mb"] = int(g) >> 20 if g.isdigit() else -1
    return st


def booted() -> bool:
    return nb.guest_sh("getprop sys.boot_completed", 20).strip().endswith("1")


def boot(translate32: bool, cpu: bool) -> None:
    nb.guest_start(nb.pkg_name(None), [], 12, gpu=True, translate32=translate32, cpu=cpu)
    for _ in range(60):
        if booted():
            time.sleep(12)
            # No lock screen, and a screen that stays on.
            nb.guest_sh("mkdir -p /data/local/tmp; chmod 777 /data/local/tmp; input keyevent 82; input keyevent 3")
            # The phone's motion sensors, which otherwise need the display:
            # some games wait for a first reading.
            nb.vm_service(nb.pkg_name(None), "SENSORS", check=False)
            return
        time.sleep(3)
    nb.die("the guest does not boot")


class Watchdog(threading.Thread):
    """Stops the app under test when the phone runs out of memory: a runaway
    program must never exhaust it (it panics the F3's kernel)."""

    def __init__(self):
        super().__init__(daemon=True)
        self.pkg, self.low, self.min_free = "", False, 1 << 30

    def run(self):
        while True:
            time.sleep(2)
            try:
                free = mem_free_kb()
            except SystemExit:
                continue
            if not free:
                continue
            self.min_free = min(self.min_free, free)
            if free < MIN_FREE_KB and self.pkg:
                self.low = True
                kill_guest([pid for pid, name in guest_pids() if name.startswith(self.pkg)])


# --------------------------------------------------------------------------
# Pictures
# --------------------------------------------------------------------------

def read_shot(raw: bytes, step: int):
    """A raw picture at 1/step size: (width, height, rows of RGB)."""
    if len(raw) < 12:
        return None
    w, h, _ = struct.unpack_from("<III", raw)
    body = memoryview(raw)[len(raw) - w * h * 4:] if w and h and len(raw) >= 12 + w * h * 4 else None
    if body is None:
        return None
    rows = []
    for y in range(step // 2, h, step):
        line = bytes(body[y * w * 4:(y + 1) * w * 4])
        px = bytearray(3 * len(line[0::4 * step]))
        for c in range(3):
            px[c::3] = line[c::4 * step]
        rows.append(bytes(px))
    return len(rows[0]) // 3, len(rows), rows


def png(path: Path, w: int, h: int, rows: list) -> None:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(b"".join(b"\0" + r for r in rows), 6)) + chunk(b"IEND", b""))


def png_rows(path: Path):
    """Reads back what png() wrote."""
    b = path.read_bytes()
    w, h = struct.unpack_from(">II", b, 16)
    n = struct.unpack_from(">I", b, 33)[0]
    d = zlib.decompress(b[41:41 + n])
    return w, h, [d[y * (w * 3 + 1) + 1:(y + 1) * (w * 3 + 1)] for y in range(h)]


def take_shots(stop: threading.Event, raws: dict) -> None:
    """Takes a picture whenever the guest's script asks for one."""
    p, want = nb.pkg_name(None), f"{base()}/root/data/local/tmp/want"
    raw = f"{base()}/renderer-shot.raw"
    start = (f"am start-foreground-service -n {p}/{nb.VM_SERVICE} -a {nb.BASE_PKG}.SHOT "
             f"--es container {nb.CONTAINER_ID}")
    while not stop.is_set():
        i = nb.sh(f"run-as {p} cat {want} 2>/dev/null", check=False).strip()
        if not i.isdigit():
            time.sleep(0.2)
            continue
        nb.sh(f"run-as {p} rm -f {raw}; su -c '{start}'", check=False)
        last = 0
        for _ in range(20):
            n = size("renderer-shot.raw")
            if n > 12 and n == last:
                raws[int(i)] = cat("renderer-shot.raw")
                break
            last = n
            time.sleep(0.15)
        nb.sh(f"run-as {p} rm -f {want}", check=False)


def one_colour(shot) -> tuple:
    """The commonest colour's share of the picture without the status and
    navigation bars, and that colour."""
    w, h, rows = shot
    c = collections.Counter()
    for r in rows[h // 20: h - h // 12]:
        c.update(zip(r[0::3], r[1::3], r[2::3]))
    (rgb, n), = c.most_common(1)
    return n / max(1, sum(c.values())), rgb


def differs(a, b) -> float:
    """The share of pixels that differ clearly, without the status bar."""
    if a[:2] != b[:2]:
        return 1.0
    n = t = 0
    for ra, rb in zip(a[2][a[1] // 20:], b[2][a[1] // 20:]):
        t += a[0]
        if ra != rb:
            n += sum(abs(x - y) > 24 for x, y in zip(ra[1::3], rb[1::3]))
    return n / max(1, t)


# --------------------------------------------------------------------------
# One app
# --------------------------------------------------------------------------

LINE = re.compile(r"^\s*([\d.]+)\s+(\d+)\s+([VDIWEF])/([^:]*?)\s*: ?(.*)$")


def expected(app: dict, api: int) -> str:
    """What Android should answer to the install: "" for success, else the
    reason; from the file alone."""
    if app.get("problem") in ("broken file", "manifest unreadable"):
        return "unreadable"
    if app.get("min_sdk", "").isdigit() and int(app["min_sdk"]) > api:
        return "too new"
    return ""


def findings(pkg: str, log: str, marks: dict, shots: list, monkey: str, gl: list, tombs: str) -> list:
    """(kind, details) of everything that looks wrong."""
    out = []
    reports, cur, died = {}, None, []
    lib, audio, native = collections.Counter(), collections.Counter(), {}
    head = None
    for raw in log.splitlines():
        m = LINE.match(raw)
        if m:
            _, pid, level, tag, msg = head = m.groups()
        elif head:  # a further line of the message
            _, pid, level, tag, _ = head
            msg = raw
        else:
            continue
        if tag == "AndroidRuntime" and level in "EF":
            if "FATAL EXCEPTION" in msg:
                reports[pid] = cur = {"process": "?", "lines": []}
            elif pid in reports:
                cur = reports[pid]
                if msg.startswith("Process: "):
                    cur["process"] = msg[9:].split(",")[0]
                elif len(cur["lines"]) < 60:
                    cur["lines"].append(msg.strip())
        elif "Fatal signal" in msg:
            native[pid] = msg.strip()
        elif tag == "ActivityManager":
            if msg.startswith("ANR in "):
                out.append(("hang" if pkg in msg else "system hang", msg[7:].split()[0]))
            d = re.match(r"Process (\S+) \(pid (\d+)\) has died", msg)
            if d and d[1].split(":")[0] == pkg:
                died.append(d[2])
        if re.search(r"UnsatisfiedLinkError|Cannot load library|dlopen failed|cannot locate symbol|link_image", msg):
            lib[re.sub(r"0x[0-9a-f]+|\d{3,}", "#", msg.strip())[:200]] += 1
        elif "Should have subtitle controller" in msg:
            pass  # Android 4.4 says it for every MediaPlayer
        elif level in "EF" and tag in ("AudioTrack", "AudioFlinger", "AudioSystem", "SoundPool", "MediaPlayer",
                                       "libOpenSLES", "AudioRecord", "AudioPolicyManagerBase", "MediaPlayerService"):
            audio[f"{tag}: " + re.sub(r"0x[0-9a-f]+|\d{2,}", "#", msg.strip())[:120]] += 1
    for r in reports.values():
        causes = [x for x in r["lines"] if x.startswith("Caused by:")] or r["lines"][:1]
        at = next((x for x in r["lines"][r["lines"].index(causes[-1]) + 1:] if x.startswith("at ")), "") if causes else ""
        text = f"{(causes or ['?'])[-1]} {at}"[:400]
        out.append(("java crash" if r["process"].split(":")[0] == pkg else "other app crash", r["process"] + ": " + text
                    if r["process"].split(":")[0] != pkg else text))
    for t in tombs.split("*** *** *** *** ***")[1:]:
        name = re.search(r">>> (.*?) <<<", t)
        if not name:
            continue
        sig = re.search(r"^signal .*", t, re.M)
        frames = re.findall(r"#\d+\s+pc (\w+)\s+(\S+)", t.split("stack:")[0])[:6]
        where = " ".join(f"{f.rsplit('/', 1)[-1]}+{int(pc, 16):x}" for pc, f in frames)
        mine = name[1].split(":")[0] == pkg
        out.append(("native crash" if mine else "other native crash",
                    ("" if mine else name[1] + ": ") + f"{sig[0] if sig else '?'} | {where}"))
    if native and not any(k.endswith("native crash") for k, _ in out):
        out += [("native crash", v) for v in native.values()]
    if "not responding" in monkey.lower() and not any(k == "hang" for k, _ in out):
        out.append(("hang", "monkey: not responding"))
    am = marks.get("am", "")
    if "Error" in am or "Exception" in am:
        out.append(("does not start", am[:200]))
    if "done" not in marks:
        out.append(("test stuck", "after " + (list(marks) or ["nothing"])[-1]))
    crashed = any(k in ("java crash", "native crash", "hang") for k, _ in out)
    in_front = [pkg + "/" in marks.get(f"focus-{x}", "") for x in ("5s", "30s", "tapped", "back")]
    if not crashed and "done" in marks and not in_front[1]:
        out.append(("closed itself", ("process died; " if died else "") + "in front at the start, but not after 30 s"
                    if in_front[0] else "never in front: " + marks.get("focus-5s", "")[:120]))
    s = dict(zip(SHOTS, shots))
    if s.get("30s") and in_front[1]:
        share, rgb = one_colour(s["30s"])
        if share > SCREEN_ONE_COLOUR:
            out.append(("blank screen", f"{100 * share:.1f}% is #{rgb[0]:02x}{rgb[1]:02x}{rgb[2]:02x} after 30 s"))
        elif s.get("tapped") and in_front[2]:
            if differs(s["15s"], s["30s"]) < 0.0005 and differs(s["30s"], s["tapped"]) < 0.0005:
                out.append(("nothing moves", "same picture at 15 s, 30 s and after the taps"))
            if s.get("back-again") and in_front[3] and one_colour(s["tapped"])[0] < 0.9 \
                    and one_colour(s["back-again"])[0] > SCREEN_ONE_COLOUR:
                out.append(("blank after returning", "Home, then the app again: one colour"))
    b, a = marks.get("servers-before", "").split(), marks.get("servers-after", "").split()
    # A process that was just forked still has its parent's name: only an id
    # that is gone means a restart.
    if a and set(b) - set(a):
        out.append(("system restarted", f"{b} -> {a}"))
    out += [("library error", f"{k} (x{n})") for k, n in lib.most_common(4)]
    out += [("audio error", f"{k} (x{n})") for k, n in audio.most_common(3)]
    c = collections.Counter(re.sub(r"0x[0-9a-f]+", "#", re.sub(r"\b\d{2,}\b", "#", x)) for x in gl)
    out += [("GL error", f"{k[:200]} (x{n})") for k, n in c.most_common(6)]
    return out


def fps(marks: dict) -> float:
    v = []
    for k in ("flips-a", "flips-b"):
        m = re.match(r"(\d+\.\d+) .*flips=(\d+)", marks.get(k, ""))
        if not m:
            return -1
        v.append((float(m[1]), int(m[2])))
    return round((v[1][1] - v[0][1]) / max(0.1, v[1][0] - v[0][0]), 1)


def guest_log(since: str) -> str:
    """The guest's log since a time (guest_time), in the form of Nestbox's
    logcat.txt, which only Android 4.4 has: later versions keep their log
    in logd, whose `logcat -c` the guest's shell may not use."""
    out = []
    for ln in nb.guest_sh("logcat -d -v threadtime", 60).replace("\r", "").splitlines():
        m = re.match(r"(\d\d-\d\d \d\d:\d\d:([\d.]+))\s+(\d+)\s+\d+ ([VDIWEF]) (.*?)\s*: ?(.*)", ln)
        if m and m[1] >= since:
            out.append(f"{m[2]} {m[3]} {m[4]}/{m[5]}: {m[6]}")
    return "\n".join(out)


def guest_time() -> str:
    return nb.guest_sh("date '+%m-%d %H:%M:%S'").strip()[-14:]


def install(app: dict, apk: Path, api: int) -> str:
    """Installs an APK, or a folder of an app's split APKs. Android's answer."""
    # Granted at once, so that no question covers the app.
    opts = "-r -d" + (" -g" if api >= 23 else "")
    if api >= 34:
        opts += " --bypass-low-target-sdk-block"
    if not apk.is_dir():
        nb.push_guest_file(nb.pkg_name(None), apk, GAME_APK)
        ans = nb.guest_sh(f"chmod 644 {GAME_APK}; sh /system/bin/pm install {opts} -f {GAME_APK} 2>&1; "
                          f"rm -f {GAME_APK}", 240).strip()
    else:
        ans = nb.guest_sh(f"sh /system/bin/pm install-create {opts} 2>&1", 60)
        sid = re.search(r"\[(\d+)\]", ans)
        if not sid:
            return ans.strip()
        for i, part in enumerate(sorted(apk.glob("*.apk"))):
            nb.push_guest_file(nb.pkg_name(None), part, GAME_APK)
            ans = nb.guest_sh(f"chmod 644 {GAME_APK}; sh /system/bin/pm install-write -S {part.stat().st_size} "
                              f"{sid[1]} {i}.apk {GAME_APK} 2>&1; rm -f {GAME_APK}", 240).strip()
            if "Success" not in ans:
                return ans
        ans = nb.guest_sh(f"sh /system/bin/pm install-commit {sid[1]} 2>&1", 240).strip()
    if "Success" in ans and api >= 29:
        # Android asks about an old app's permissions before its first start.
        nb.guest_sh(f"for p in $(dumpsys package {app['package']} | grep REVIEW_REQUIRED | sed 's/:.*//'); do "
                    f"pm clear-permission-flags {app['package']} $p review-required; done", 60)
    return ans


def run_app(app: dict, apk: Path, out: Path, api: int, dog: Watchdog) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    t0 = time.time()
    pkg, act = app["package"], app["activity"]
    res = {"file": app["file"], "package": pkg, "found": []}
    log0, tomb0 = size("log/logcat.txt"), set(nb.sh(
        f"run-as {nb.pkg_name(None)} ls {base()}/root/data/tombstones 2>/dev/null", check=False).split())
    kmsg0, a320 = size("log/kmsg.log"), size("log/a32.log")
    procs0 = guest_processes()
    nb.adb("logcat", "-c", check=False)
    since = guest_time() if api >= 21 else ""
    dog.pkg, dog.low, dog.min_free = pkg, False, 1 << 30

    nb.guest_sh("rm -f /data/local/tmp/marks /data/local/tmp/want")
    ans = install(app, apk, api)
    res["install_s"] = round(time.time() - t0, 1)
    ok = "Success" in ans
    want = expected(app, api)
    if not ok:
        res["install"] = ans.splitlines()[-1][:200] if ans else "no answer"
        res["found"].append(("refused as expected" if want else "install failed", res["install"]))
        if re.search(r"Broken pipe|Can't find service|Aborted|timed out", ans):
            res["found"].append(("system restarted", "during the installation"))
    elif want:
        res["found"].append(("installed, not expected", want))
    if ok:
        script = SCRIPT.replace("@PKG@", pkg).replace("@ACT@", act)
        raws, stop = {}, threading.Event()
        eye = threading.Thread(target=take_shots, args=(stop, raws), daemon=True)
        eye.start()
        nb.guest_sh(script, 180)
        stop.set()
        eye.join(15)
        marks = {}
        for line in cat("root/data/local/tmp/marks").decode("utf-8", "replace").splitlines():
            k, _, v = line.partition(":")
            marks[k.strip()] = v.strip()
        monkey = cat("root/data/local/tmp/monkey.txt").decode("utf-8", "replace")
        shots = []
        for i, name in enumerate(SHOTS):
            shot = read_shot(raws.get(i, b""), 3)
            shots.append(shot)
            if shot:
                png(out / f"{i}-{name}.png", *shot)
        log = guest_log(since) if api >= 21 else tail("log/logcat.txt", log0)
        host = nb.adb("logcat", "-d", "-v", "brief", check=False)
        gl = [ln.split("): ", 1)[-1] for ln in host.splitlines() if re.match(r"[EWF]/NestboxGL", ln)]
        tombs = ""
        for t in sorted(set(nb.sh(f"run-as {nb.pkg_name(None)} ls {base()}/root/data/tombstones 2>/dev/null",
                                  check=False).split()) - tomb0):
            tombs += cat(f"root/data/tombstones/{t}").decode("utf-8", "replace")
        (out / "logcat.txt").write_text(log, encoding="utf-8")
        (out / "host.txt").write_text("\n".join(ln for ln in host.splitlines() if "estbox" in ln), encoding="utf-8")
        (out / "monkey.txt").write_text(monkey, encoding="utf-8")
        for name, text in (("kmsg.txt", tail("log/kmsg.log", kmsg0)), ("a32.txt", tail("log/a32.log", a320)),
                           ("tombstones.txt", tombs)):
            if text.strip():
                (out / name).write_text(text, encoding="utf-8")
        res["found"] += findings(pkg, log, marks, shots, monkey, gl, tombs)
        res["marks"], res["fps"] = marks, fps(marks)
        m = re.search(r"TotalTime: (\d+)", marks.get("am", ""))
        res["start_ms"] = int(m[1]) if m else -1
        gone = nb.guest_sh(f"am force-stop {pkg}; sh /system/bin/pm uninstall {pkg}; "
                           f"rm -f /data/local/tmp/marks /data/tombstones/*; ls -d /data/data/{pkg}", 90)
        if "Success" not in gone:
            res["found"].append(("uninstall failed", gone.strip()[:200]))
        elif re.search(rf"^/data/data/{re.escape(pkg)}\s*$", gone, re.M):
            res["found"].append(("data left behind", pkg))
        time.sleep(1)
        left = guest_processes() - procs0
        # The app's, and programs. Other apps' processes come and go on their own.
        # Android 14 starts its artd when an app is installed and leaves it running.
        mine = [p for p in left if pkg in p or p.startswith("/") and "app_process" not in p
                and not p.endswith("/artd")]
        # After a restart of the system its services are new, not left behind.
        if mine and not any(f[0] == "system restarted" for f in res["found"]):
            res["found"].append(("processes left behind", ", ".join(mine)[:200]))
            # What every process of the app waits for: do_freezer_trap is Android's doing.
            (out / "left.txt").write_text(nb.sh(f"run-as {nb.pkg_name(None)} ps -A -T -o PID,TID,PPID,ELAPSED,S,WCHAN,CMD,ARGS",
                                                check=False), encoding="utf-8")
            kill_guest([pid for pid, name in guest_pids() if name in mine])
    if dog.low:
        # It did not close itself: the watchdog stopped it.
        res["found"] = [f for f in res["found"] if f[0] != "closed itself"]
        res["found"].append(("phone memory low", f"{dog.min_free >> 10} MB free: the app was stopped"))
    dog.pkg = ""
    res["min_free_mb"] = dog.min_free >> 10
    res["host"] = host_state()
    res["seconds"] = round(time.time() - t0, 1)
    (out / "result.json").write_text(json.dumps(res, indent=1, ensure_ascii=False), encoding="utf-8")
    return res


BAD = {"install failed", "installed, not expected", "java crash", "native crash", "hang", "does not start",
       "closed itself", "blank screen", "nothing moves", "blank after returning", "system restarted", "test stuck",
       "other app crash", "other native crash", "system hang", "uninstall failed", "data left behind",
       "processes left behind", "phone memory low"}


def folder(name: str) -> str:
    return re.sub(r"[^A-Za-z0-9._()-]+", "_", re.sub(r"\.apk$", "", name, flags=re.I))[:90]


def show(i: int, n: int, res: dict) -> None:
    kinds = list(dict.fromkeys(k for k, _ in res["found"]))
    print(f"[{i}/{n}] {'BAD ' if BAD & set(kinds) else 'ok  '} {res['file'][:60]} {res['seconds']:.0f} s, "
          f"{res.get('fps', -1)} fps: {', '.join(kinds) or '-'}", flush=True)


def cmd_run(args) -> int:
    with open(args.list, encoding="utf-8-sig", newline="") as f:
        apps = [r for r in csv.DictReader(f)]
    if args.round:
        apps = [a for a in apps if args.round in a["rounds"].split()]
    if args.only:
        apps = [a for a in apps if any(o.lower() in a["file"].lower() for o in args.only)]
    apps = [a for a in apps if a["package"] and a["activity"]]
    out = Path(args.out)
    todo = [a for a in apps if args.again or not (out / folder(a["file"]) / "result.json").exists()]
    todo = todo[:args.limit or None]
    print(f"{len(apps)} apps, {len(todo)} to do", flush=True)
    dog = Watchdog()
    dog.start()
    boot(args.translate32, args.cpu_renderer)
    api = int(nb.guest_sh("getprop ro.build.version.sdk").split()[-1])
    since = 0
    for i, app in enumerate(todo, 1):
        if since >= args.reboot_every:
            boot(args.translate32, args.cpu_renderer)
            since = 0
        since += 1
        try:
            res = run_app(app, Path(args.apks) / app["file"], out / folder(app["file"]), api, dog)
        except (subprocess.TimeoutExpired, OSError, SystemExit) as e:
            print(f"[{i}/{len(todo)}] runner error on {app['file']}: {e!r}", flush=True)
            since = 1 << 30
            continue
        show(i, len(todo), res)
        if {k for k, _ in res["found"]} & {"system restarted", "test stuck", "system hang", "phone memory low"} \
                or res.get("install") == "no answer":
            since = 1 << 30  # a fresh guest for the next one
    nb.guest_stop(nb.pkg_name(None))
    return 0


# --------------------------------------------------------------------------
# Does it notice?
# --------------------------------------------------------------------------

MISBEHAVE = nb.ROOT / "testapps" / "misbehave" / "build" / "outputs" / "apk" / "release" / "misbehave-release.apk"
SELFTEST = {"good": None, "crash": "java crash", "native": "native crash", "exit": "closed itself",
            "hang": "hang", "black": "blank screen", "leak": "processes left behind",
            "gl1names": None, "gl2names": None, "gl1fbo": None, "gl2fbo": None,
            "gl1arrays": None, "gl2arrays": None,
            "gl1empty": None, "gl2empty": None, "gl2limits": None}


def cmd_selftest(args) -> int:
    nb.run([str(nb.ROOT / ("gradlew.bat" if sys.platform == "win32" else "gradlew")), "-q",
            ":testapps:misbehave:assembleRelease"], cwd=nb.ROOT)
    dog = Watchdog()
    dog.start()
    if not args.no_boot:
        boot(args.translate32, args.cpu_renderer)
    api = int(nb.guest_sh("getprop ro.build.version.sdk").split()[-1])
    bad = 0
    for i, (mode, want) in enumerate(SELFTEST.items(), 1):
        if args.mode and mode not in args.mode:
            continue
        nb.guest_sh(f"echo {mode} > /data/local/tmp/misbehave; chmod 644 /data/local/tmp/misbehave")
        app = {"file": mode, "package": "org.nestbox.test.misbehave",
               "activity": "org.nestbox.test.misbehave.MisbehaveActivity"}
        res = run_app(app, MISBEHAVE, Path(args.out) / f"selftest-{mode}", api, dog)
        kinds = {k for k, _ in res["found"]} & BAD
        good = want in kinds if want else not kinds
        bad += not good
        print(f"{'ok' if good else 'not ok'} {i} - {mode}: {', '.join(sorted(kinds)) or 'nothing wrong'} "
              f"({res['seconds']:.0f} s, {res.get('fps')} fps)", flush=True)
    print(f"=== gametest selftest: {'PASS' if not bad else 'FAIL'}")
    return 1 if bad else 0


# --------------------------------------------------------------------------
# Report
# --------------------------------------------------------------------------

FONT = {"0": "75557", "1": "26227", "2": "71747", "3": "71717", "4": "55711", "5": "74717", "6": "74757",
        "7": "71122", "8": "75757", "9": "75717"}


def sheet(path: Path, cells: list, cols: int) -> None:
    """A picture of pictures; each cell (number, PNG path) with its number."""
    tw, th = 120, 214
    rows_out = []
    for r in range(0, len(cells), cols):
        band = [bytearray(b"\x30" * (cols * (tw + 4) * 3)) for _ in range(th + 4)]
        for c, (num, p) in enumerate(cells[r:r + cols]):
            x0 = c * (tw + 4)
            if p and p.exists():
                w, h, rows = png_rows(p)
                for y in range(th):
                    src = rows[y * h // th]
                    for ch in range(3):
                        band[y][x0 * 3 + ch:(x0 + tw) * 3 + ch:3] = bytes(src[(x * w // tw) * 3 + ch] for x in range(tw))
            for d, digit in enumerate(str(num)):
                for fy, bits in enumerate(FONT[digit]):
                    for fx in range(3):
                        on = int(bits) >> (2 - fx) & 1
                        for yy in range(3):
                            for xx in range(3):
                                q = (x0 + 2 + d * 12 + fx * 3 + xx) * 3
                                band[2 + fy * 3 + yy][q:q + 3] = b"\xff\xff\x00" if on else b"\0\0\0"
        rows_out += [bytes(b) for b in band]
    png(path, cols * (tw + 4), len(rows_out), rows_out)


def cmd_report(args) -> int:
    """Groups what was found by cause, and makes contact sheets of the
    pictures at 30 s and after the taps."""
    out = Path(args.out)
    rs = [(p.parent, json.loads(p.read_text(encoding="utf-8"))) for p in sorted(out.glob("*/result.json"))
          if not p.parent.name.startswith("selftest")]
    groups = collections.defaultdict(list)
    for i, (_, r) in enumerate(rs, 1):
        for k, d in r["found"]:
            key = re.sub(r"\(x\d+\)|0x[0-9a-f]+|\b\d{3,}\b|@\w+", "", d).replace(r["package"], "PKG")[:170]
            if i not in groups[(k, key)]:
                groups[(k, key)].append(i)
    bad = sum(bool(BAD & {k for k, _ in r["found"]}) for _, r in rs)
    lines = [f"{len(rs)} apps, {bad} with something wrong; median {sorted(r['seconds'] for _, r in rs)[len(rs) // 2]} s each", ""]
    kinds = collections.Counter(k for _, r in rs for k in {k for k, _ in r["found"]})
    lines += [f"{n:5d}  {k}" for k, n in kinds.most_common()] + [""]
    for (k, key), v in sorted(groups.items(), key=lambda x: (x[0][0] not in BAD, -len(x[1]), x[0])):
        lines.append(f"{len(v):4d} x {k}: {key}\n         {' '.join(map(str, v[:25]))}")
    lines += ["", *(f"{i:4d}  {r['file']}  fps {r.get('fps')}  start {r.get('start_ms')} ms" for i, (_, r) in enumerate(rs, 1))]
    (out / "report.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    n = args.per_sheet
    for s in range(0, len(rs), n):
        cells = []
        for j, (d, _) in enumerate(rs[s:s + n]):
            cells += [(s + j + 1, d / "2-30s.png"), (s + j + 1, d / "3-tapped.png")]
        sheet(out / f"sheet-{s // n + 1:03d}.png", cells, 10)
    print("\n".join(lines[:args.lines]))
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(required=True)
    r = sub.add_parser("run")
    r.add_argument("--apks", required=True)
    r.add_argument("--list", required=True)
    r.add_argument("--round")
    r.add_argument("--only", nargs="*")
    r.add_argument("--limit", type=int)
    r.add_argument("--again", action="store_true", help="also apps that have a result")
    r.add_argument("--reboot-every", type=int, default=100)
    r.set_defaults(fn=cmd_run)
    s = sub.add_parser("selftest", help="does it notice an app that misbehaves?")
    s.add_argument("--no-boot", action="store_true")
    s.add_argument("--mode", nargs="*", choices=list(SELFTEST))
    s.set_defaults(fn=cmd_selftest)
    for p in (r, s):
        p.add_argument("--translate32", action="store_true")
        p.add_argument("--cpu-renderer", action="store_true")
    q = sub.add_parser("report")
    q.add_argument("--per-sheet", type=int, default=25)
    q.add_argument("--lines", type=int, default=80)
    q.set_defaults(fn=cmd_report)
    for p in (r, s, q):
        p.add_argument("--out", default=str(nb.ROOT / "build" / "games" / "results"))
    args = ap.parse_args()
    if args.fn is not cmd_report and nb.CONTAINER_ID == "main":
        nb.die("set NB_CONTAINER to a virtual phone made for this")
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
