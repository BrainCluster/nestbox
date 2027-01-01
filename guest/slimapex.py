#!/usr/bin/env python3
"""Makes an .apex file small (Android 14, docs/specs/rom-build.md section 12).

    slimapex.py IN.apex OUT.apex

Android 14's apexd wants the .apex file of every module, but Nestbox's guest
gets the module's content unpacked at /apex/<name>: the shim's loop devices
never read the file system inside (syscalls.md section 22). What apexd does
read of it is the start, for its type, and the signed description at its end
(AVB: the vbmeta block and the footer that says where it is), which it checks
against the public key in the file. The output keeps those, byte for byte,
and leaves out the rest; the footer, which no signature covers, gives the new
places.

The other entries and the APK signing block, from which the package manager
takes the module's certificate, stay as they are. The signature no longer
fits the file: nothing checks that for the modules of the system.

Runs with Python 3.8; no packages needed.
"""

import struct
import sys
import zlib

PAYLOAD = b"apex_payload.img"
BLOCK = 4096
FOOTER = struct.Struct(">4sIIQQQ28x")
SIG_MAGIC = b"APK Sig Block 42"


def slim_payload(img):
    """The start, the vbmeta block and a footer for them."""
    magic, major, minor, _, at, size = FOOTER.unpack(img[-FOOTER.size:])
    if magic != b"AVBf" or at + size > len(img) or img[at:at + 4] != b"AVB0":
        raise ValueError("no AVB footer in the payload")
    meta = img[at:at + size]
    meta += b"\0" * (-len(meta) % BLOCK)
    foot = FOOTER.pack(magic, major, minor, BLOCK, BLOCK, size)
    return img[:BLOCK] + meta + b"\0" * (BLOCK - len(foot)) + foot


def slim(data):
    """The bytes of an .apex file with a slim payload."""
    eocd = data.rfind(b"PK\5\6")
    if eocd < 0:
        raise ValueError("not a zip")
    count, cd_size, cd_at = struct.unpack("<HII", data[eocd + 10:eocd + 20])
    block = b""
    if data[cd_at - 16:cd_at] == SIG_MAGIC:
        size = struct.unpack("<Q", data[cd_at - 24:cd_at - 16])[0] + 8
        block = data[cd_at - size:cd_at]
    entries_end = cd_at - len(block)

    entries = []  # (local header offset, central record)
    p = cd_at
    for _ in range(count):
        if data[p:p + 4] != b"PK\1\2":
            raise ValueError("damaged directory")
        n, x, c = struct.unpack("<HHH", data[p + 28:p + 34])
        end = p + 46 + n + x + c
        entries.append((struct.unpack("<I", data[p + 42:p + 46])[0], data[p:end]))
        p = end
    entries.sort(key=lambda e: e[0])

    out, records, found = bytearray(), [], False
    for i, (at, rec) in enumerate(entries):
        end = entries[i + 1][0] if i + 1 < len(entries) else entries_end
        entry, new = data[at:end], len(out)
        name = rec[46:46 + struct.unpack("<H", rec[28:30])[0]]
        rec = bytearray(rec)
        if name == PAYLOAD:
            n, x = struct.unpack("<HH", entry[26:30])
            method, size = struct.unpack("<H", rec[10:12])[0], struct.unpack("<I", rec[24:28])[0]
            if method != 0:
                raise ValueError("compressed payload")
            head = bytearray(entry[:30 + n + x])
            # The payload stays on a block boundary if it was on one.
            if (at + len(head)) % BLOCK == 0 and (new + len(head)) % BLOCK != 0:
                raise ValueError("the payload would move off its block")
            img = slim_payload(entry[len(head):len(head) + size])
            sums = struct.pack("<III", zlib.crc32(img), len(img), len(img))
            # Without a data descriptor behind the entry.
            flags = struct.pack("<H", struct.unpack("<H", rec[8:10])[0] & ~8)
            head[6:8], head[14:26] = flags, sums
            rec[8:10], rec[16:28] = flags, sums
            entry, found = bytes(head) + img, True
        rec[42:46] = struct.pack("<I", new)
        out += entry
        records.append(bytes(rec))
    if not found:
        raise ValueError("no " + PAYLOAD.decode())
    out += block
    cd_new = len(out)
    out += b"".join(records)
    tail = bytearray(data[eocd:])
    tail[12:20] = struct.pack("<II", len(out) - cd_new, cd_new)
    return bytes(out + tail)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    with open(sys.argv[1], "rb") as f:
        data = f.read()
    try:
        small = slim(data)
    except ValueError as e:
        sys.exit("slimapex: %s: %s" % (sys.argv[1], e))
    with open(sys.argv[2], "wb") as f:
        f.write(small)


if __name__ == "__main__":
    main()
