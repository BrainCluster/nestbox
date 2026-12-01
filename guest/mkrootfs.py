#!/usr/bin/env python3
"""Packs a ROM build into Nestbox's root file system archive (card R3,
docs/specs/rom-build.md section 5).

    mkrootfs.py PRODUCT_OUT FS_CONFIG OUT_DIR

PRODUCT_OUT is out/target/product/<device> after `make`; FS_CONFIG the host
tool out/host/linux-x86/bin/fs_config (`make fs_config`). Writes to OUT_DIR:

- rootfs.tar: the ramdisk (PRODUCT_OUT/root) with PRODUCT_OUT/system at
  /system and, where the build has a vendor partition (Android 8 and
  later), PRODUCT_OUT/vendor at /vendor, as a pax tar for container-layout.md section 3.1. Owners, groups
  and modes come from fs_config, the table system.img and the ramdisk are
  made with; every entry gets the build's time; entries are sorted, so the
  same build gives the same archive.
- rootfs.json: what the ROM manifest needs from the build (API level,
  ABIs, fingerprint, version, time).

File capabilities (fs_config's third column) are not stored: Nestbox
emulates capabilities and does not read them (syscalls.md section 6).
Runs with the build machine's Python 3.8; no packages needed.
"""

import json
import os
import stat
import subprocess
import sys
import tarfile


def build_props(path):
    props = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                props[k] = v
    return props


def walk(top, prefix):
    """(guest path without leading slash, host path) for everything under
    top, directories before their contents, sorted."""
    out = []
    for dirpath, dirnames, filenames in os.walk(top):
        dirnames.sort()
        rel = os.path.relpath(dirpath, top)
        rel = "" if rel == "." else rel
        for name in sorted(dirnames + filenames):
            guest = "/".join(p for p in (prefix, rel, name) if p)
            out.append((guest, os.path.join(dirpath, name)))
    return out


def fs_config(tool, product_out, entries, api):
    """fs_config's (uid, gid, mode) for each (guest path, is_dir)."""
    query = "".join(p + ("/" if d else "") + "\n" for p, d in entries)
    # The product's own config files (-D) came with Android 7.0; before,
    # the table is compiled into the tool (Android 5.1, card E5).
    args = [tool, "-D", product_out] if api >= 24 else [tool]
    res = subprocess.run(args, input=query.encode(),
                         stdout=subprocess.PIPE, check=True)
    lines = res.stdout.decode().splitlines()
    if len(lines) != len(entries):
        sys.exit("mkrootfs: fs_config answered %d lines for %d paths" % (len(lines), len(entries)))
    meta = {}
    for (path, _), line in zip(entries, lines):
        f = line.split()
        if f[0] != path:
            sys.exit("mkrootfs: fs_config answered %r for %r" % (f[0], path))
        meta[path] = (int(f[1]), int(f[2]), int(f[3], 8))
    return meta


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    product_out, tool, out_dir = sys.argv[1:]
    root = os.path.join(product_out, "root")
    system = os.path.join(product_out, "system")
    props = build_props(os.path.join(system, "build.prop"))
    mtime = int(props["ro.build.date.utc"])

    # The ramdisk's own "system" is an empty mount point; the system
    # partition's files go there. The same for "vendor" with a vendor
    # partition (Android 8 and later; 7.1's "vendor" is a link into
    # /system and stays).
    parts = ["system"]
    vendor = os.path.join(product_out, "vendor")
    if os.path.isdir(vendor) and not os.path.islink(vendor) and os.listdir(vendor):
        parts.append("vendor")
    paths = [p for p in walk(root, "") if p[0].split("/")[0] not in parts]
    for part in parts:
        paths.append((part, os.path.join(product_out, part)))
        paths += walk(os.path.join(product_out, part), part)
    paths.sort(key=lambda p: p[0].split("/"))

    # Links too: system.img gives them fs_config's owner and group.
    queries = [(g, stat.S_ISDIR(os.lstat(h).st_mode)) for g, h in paths]
    meta = fs_config(tool, product_out, queries, int(props["ro.build.version.sdk"]))

    os.makedirs(out_dir, exist_ok=True)
    tar_path = os.path.join(out_dir, "rootfs.tar")
    counts = {"files": 0, "dirs": 0, "links": 0}
    with tarfile.open(tar_path, "w", format=tarfile.PAX_FORMAT) as t:
        for guest, host in [(".", root)] + [("./" + g, h) for g, h in paths]:
            st = os.lstat(host)
            ti = tarfile.TarInfo(guest)
            ti.mtime = mtime
            ti.uname = ti.gname = ""
            if guest == ".":
                ti.type, ti.uid, ti.gid, ti.mode = tarfile.DIRTYPE, 0, 0, 0o755
                t.addfile(ti)
                continue
            if stat.S_ISLNK(st.st_mode):
                ti.type, ti.mode = tarfile.SYMTYPE, 0o777
                ti.uid, ti.gid = meta[guest[2:]][:2]
                ti.linkname = os.readlink(host)
                t.addfile(ti)
                counts["links"] += 1
                continue
            ti.uid, ti.gid, ti.mode = meta[guest[2:]]
            if stat.S_ISDIR(st.st_mode):
                ti.type = tarfile.DIRTYPE
                t.addfile(ti)
                counts["dirs"] += 1
            elif stat.S_ISREG(st.st_mode):
                ti.size = st.st_size
                with open(host, "rb") as f:
                    t.addfile(ti, f)
                counts["files"] += 1
            else:
                sys.exit("mkrootfs: unsupported file type: " + host)

    abis = props.get("ro.product.cpu.abilist", "").split(",")
    # Android 4.4 has no list yet, only the primary and secondary ABI.
    if not any(abis):
        abis = [props.get("ro.product.cpu.abi", ""), props.get("ro.product.cpu.abi2", "")]
    info = {
        "android_api": int(props["ro.build.version.sdk"]),
        "android_version": props["ro.build.version.release"],
        "abis": [a for a in abis if a],
        "fingerprint": props["ro.build.fingerprint"],
        "build_id": props["ro.build.id"],
        "build_type": props["ro.build.type"],
        "date_utc": mtime,
        "entries": counts,
    }
    with open(os.path.join(out_dir, "rootfs.json"), "w", encoding="utf-8") as f:
        json.dump(info, f, indent=2)
        f.write("\n")
    print("rootfs.tar: %(files)d files, %(dirs)d directories, %(links)d symlinks" % counts)


if __name__ == "__main__":
    main()
