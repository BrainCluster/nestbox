#!/usr/bin/env python3
"""Packs a ROM build into Nestbox's root file system archive (card R3,
docs/specs/rom-build.md section 5).

    mkrootfs.py PRODUCT_OUT FS_CONFIG OUT_DIR

PRODUCT_OUT is out/target/product/<device> after `make`; FS_CONFIG the host
tool out/host/linux-x86/bin/fs_config (`make fs_config`). Writes to OUT_DIR:

- rootfs.tar: the ramdisk (PRODUCT_OUT/root) with PRODUCT_OUT/system at
  /system and, where the build has a vendor partition (Android 8 and
  later), PRODUCT_OUT/vendor at /vendor (and product, system_ext and odm
  at theirs from Android 11; APEX modules at /apex/<name>, see
  flatten_apex and unpack_apex), as a pax tar for container-layout.md
  section 3.1. Owners, groups
  and modes come from fs_config, the table system.img and the ramdisk are
  made with; every entry gets the build's time; entries are sorted, so the
  same build gives the same archive.
- rootfs.json: what the ROM manifest needs from the build (API level,
  ABIs, fingerprint, version, time).

File capabilities (fs_config's third column) are not stored: Nestbox
emulates capabilities and does not read them (syscalls.md section 6).
Runs with the build machine's Python 3.8; no packages needed.
"""

import io
import json
import os
import shutil
import stat
import subprocess
import sys
import tarfile
import zipfile

import slimapex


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


def apex_name(data, where):
    """The module's name: field 1 of apex_manifest.pb (a short string)."""
    if len(data) < 2 or data[0] != 0x0A or data[1] >= 0x80 or len(data) < 2 + data[1]:
        sys.exit("mkrootfs: no name in " + where)
    return data[2:2 + data[1]].decode()


def flatten_apex(paths, meta):
    """Android 10 and later: the APEX modules, built flattened
    (TARGET_FLATTEN_APEX, as directories /system/apex/<module>), go to
    /apex/<name>, their name from apex_manifest.pb (com.android.art.release
    holds com.android.art). The sandbox has no loop devices for apexd and
    init's bind mounts would be symlinks in the shim, while the linker
    checks a library's real path against /apex/<name>. /system/apex/<name>
    keeps only apex_manifest.pb: init lists such directories as the active
    modules in /apex/apex-info-list.xml. The same layout nb.py makes from
    Google's images (unpack_super_images)."""
    modules = {}
    for guest, host in paths:
        p = guest.split("/")
        if len(p) == 3 and p[:2] == ["system", "apex"]:
            if not os.path.isdir(host) or os.path.islink(host):
                sys.exit("mkrootfs: %s is not a flattened module; build with TARGET_FLATTEN_APEX" % guest)
            manifest = os.path.join(host, "apex_manifest.pb")
            with open(manifest, "rb") as f:
                modules[p[2]] = apex_name(f.read(), manifest)
    if not modules:
        return paths, meta
    if len(set(modules.values())) != len(modules):
        sys.exit("mkrootfs: two APEX modules with one name: %r" % modules)
    out = []
    for guest, host in paths:
        p = guest.split("/")
        if len(p) >= 3 and p[:2] == ["system", "apex"]:
            name = modules[p[2]]
            new = "/".join(["apex", name] + p[3:])
            out.append((new, host))
            meta[new] = (0, 0, 0o755) if len(p) == 3 else meta[guest]
            if len(p) == 3:
                out.append(("system/apex/" + name, host))
                meta["system/apex/" + name] = (0, 0, 0o755)
            elif p[3:] == ["apex_manifest.pb"]:
                out.append(("system/apex/%s/apex_manifest.pb" % name, host))
                meta["system/apex/%s/apex_manifest.pb" % name] = meta[guest]
            continue
        out.append((guest, host))
    if not any(g == "apex" for g, _ in out):
        sys.exit("mkrootfs: no /apex directory in the root")
    print("mkrootfs: %d APEX modules at /apex" % len(modules))
    return out, meta


def image_entries(debugfs, image, top=""):
    """(path, mode with type, uid, gid) of everything in an ext4 image."""
    res = subprocess.run([debugfs, "-R", "ls -l -p /" + top, image],
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    for line in res.stdout.decode().splitlines():
        # /inode/mode/uid/gid/name/size/
        f = line.split("/")
        if len(f) < 7 or f[5] in (".", "..") or (not top and f[5] == "lost+found"):
            continue
        path, mode = (top + "/" + f[5]).lstrip("/"), int(f[2], 8)
        yield path, mode, int(f[3]), int(f[4])
        if stat.S_ISDIR(mode):
            yield from image_entries(debugfs, image, path)


def unpack_apex(paths, meta, debugfs, work):
    """Android 14 and later: the APEX modules are built as .apex files only,
    and apexd wants to find those. Each module's content goes to
    /apex/<name>, where the shim shows it when apexd mounts the file
    (syscalls.md section 22), and the file loses its content (slimapex).
    /bootstrap-apex, what /apex holds before apexd's second stage, is a link
    to the one /apex. The layout nb.py makes from Google's image, but for
    the files' size."""
    out, seen = [], set()
    for guest, host in paths:
        p = guest.split("/")
        if p[0] == "bootstrap-apex":
            continue
        if len(p) != 3 or p[1] != "apex" or not p[2].endswith((".apex", ".capex")):
            out.append((guest, host))
            continue
        with open(host, "rb") as f:
            data = f.read()
        if p[2].endswith(".capex"):
            data = zipfile.ZipFile(io.BytesIO(data)).read("original_apex")
        module = zipfile.ZipFile(io.BytesIO(data))
        name = apex_name(module.read("apex_manifest.pb"), host)
        if name in seen:
            sys.exit("mkrootfs: two APEX modules with one name: " + name)
        seen.add(name)

        top = os.path.join(work, "apex", name)
        os.makedirs(top)
        image = os.path.join(work, "payload.img")
        with open(image, "wb") as f:
            f.write(module.read("apex_payload.img"))
        subprocess.run([debugfs, "-R", "rdump / " + top, image],
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        out.append(("apex/" + name, top))
        meta["apex/" + name] = (0, 0, 0o755)
        for path, mode, uid, gid in image_entries(debugfs, image):
            there = os.path.join(top, path)
            if not os.path.lexists(there) or stat.S_IFMT(os.lstat(there).st_mode) != stat.S_IFMT(mode):
                sys.exit("mkrootfs: %s: %s was not unpacked" % (host, path))
            out.append(("apex/%s/%s" % (name, path), there))
            meta["apex/%s/%s" % (name, path)] = (uid, gid, stat.S_IMODE(mode))
        os.remove(image)

        new = "/".join(p[:2] + [p[2].rsplit(".", 1)[0] + ".apex"])
        small = os.path.join(work, new)
        os.makedirs(os.path.dirname(small), exist_ok=True)
        with open(small, "wb") as f:
            f.write(slimapex.slim(data))
        out.append((new, small))
        meta[new] = meta[guest]
    if not seen:
        sys.exit("mkrootfs: no .apex files")
    if not any(g == "apex" for g, _ in out):
        sys.exit("mkrootfs: no /apex directory in the root")
    link = os.path.join(work, "bootstrap-apex")
    os.symlink("/apex", link)
    out.append(("bootstrap-apex", link))
    meta["bootstrap-apex"] = (0, 0, 0o777)
    print("mkrootfs: %d APEX modules unpacked to /apex" % len(seen))
    return out, meta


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
    # Android 11 and later also have product, system_ext (and maybe odm)
    # partitions, mounted at their own directories in the root.
    parts = ["system"]
    for name in ("vendor", "product", "system_ext", "odm"):
        d = os.path.join(product_out, name)
        if os.path.isdir(d) and not os.path.islink(d) and os.listdir(d):
            parts.append(name)
    paths = [p for p in walk(root, "") if p[0].split("/")[0] not in parts]
    for part in parts:
        paths.append((part, os.path.join(product_out, part)))
        paths += walk(os.path.join(product_out, part), part)

    # Links too: system.img gives them fs_config's owner and group.
    queries = [(g, stat.S_ISDIR(os.lstat(h).st_mode)) for g, h in paths]
    api = int(props["ro.build.version.sdk"])
    meta = fs_config(tool, product_out, queries, api)

    os.makedirs(out_dir, exist_ok=True)
    work = os.path.join(out_dir, "work")
    if api >= 34:
        os.makedirs(work)
        paths, meta = unpack_apex(paths, meta, os.path.join(os.path.dirname(tool), "debugfs_static"), work)
    else:
        paths, meta = flatten_apex(paths, meta)
    paths.sort(key=lambda p: p[0].split("/"))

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

    shutil.rmtree(work, ignore_errors=True)

    # Android 12 and later: under ro.system. only.
    abis = (props.get("ro.product.cpu.abilist") or props.get("ro.system.product.cpu.abilist", "")).split(",")
    # Android 4.4 has no list yet, only the primary and secondary ABI.
    if not any(abis):
        abis = [props.get("ro.product.cpu.abi", ""), props.get("ro.product.cpu.abi2", "")]
    info = {
        "android_api": int(props["ro.build.version.sdk"]),
        "android_version": props["ro.build.version.release"],
        "abis": [a for a in abis if a],
        # Android 11 and later keep only the partition's own fingerprint.
        "fingerprint": props.get("ro.build.fingerprint") or props["ro.system.build.fingerprint"],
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
