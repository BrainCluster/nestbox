#!/usr/bin/env python3
"""Nestbox fast path in bionic (card R4, docs/specs/rom-build.md section 6).

    fastpath.py BIONIC_DIR

Copies __nb_svc into libc's syscall wrappers for arm64 and arm and makes
the wrappers below call it instead of trapping into the kernel. Runs on an
unmodified bionic (build.sh resets the wrappers first); refuses to run
twice. Python 3.8, no packages.

The list: the calls Nestbox's shim always traps (TRAPS_A64 / TRAPS_A32 in
runtime/nb-shim/src/trap.rs), plus ioctl and mmap, which it traps for some
arguments only and passes through otherwise. Left out on purpose:
process control (execve, clone, exit, kill, prctl, setuid and the other
set*id calls, capset, unshare, reboot, seccomp, brk) and calls with
special cases in the shim (socket); they keep trapping.

Android 4.4 (card E4; its bionic has libc/arch-arm/syscalls.mk): arm only,
the list ARM44, the helper built with 4.4's asm macros (no CFI: 4.4's
ENTRY opens an ARM EHABI frame instead) and added to syscalls.mk.
"""

import os
import re
import shutil
import sys

ARM64 = """
___close ___faccessat ___fchmod ___fchmodat ___fgetxattr ___fsetxattr __connect
__getcwd __ioctl __openat __rt_sigaction __rt_sigprocmask __statfs bind capget
chdir fchown fchownat fremovexattr fstat64 fstatat64 getegid geteuid getgid
getgroups getpeername getresgid getresuid getsockname getuid getxattr
inotify_add_watch lgetxattr linkat listxattr llistxattr lremovexattr lsetxattr
mkdirat mknodat mmap readlinkat removexattr renameat setxattr symlinkat
truncate unlinkat utimensat
""".split()

ARM = """
___close ___faccessat ___fchmod ___fchmodat ___fgetxattr ___fsetxattr __connect
__getcwd __ioctl __mmap2 __openat __rt_sigaction __rt_sigprocmask __sigaction
__statfs64 bind capget chdir fchown fchownat fremovexattr fstat64 fstatat64
getegid geteuid getgid getgroups getpeername getresgid getresuid getsockname
getuid getxattr inotify_add_watch lgetxattr linkat listxattr llistxattr
lremovexattr lsetxattr mkdirat mknodat readlinkat removexattr renameat
setxattr symlinkat truncate truncate64 unlinkat utimensat
""".split()

# Android 4.4: the same calls under 4.4's names, without the *at calls its
# bionic does not wrap (linkat, mknodat, readlinkat, symlinkat) and with the
# old path calls its libc still makes (open, stat, access, mkdir...). Also
# two the shim traps on 4.4 only and that were most of its traps (card E4,
# guest stats): sigprocmask (the old call with a 32-bit set, translated)
# and mprotect (made executable by Dalvik's JIT; forwarded otherwise).
ARM44 = """
close faccessat fchmod fchmodat fgetxattr fsetxattr connect __getcwd __ioctl
__mmap2 __openat __rt_sigaction __rt_sigprocmask sigaction __statfs64 bind
capget chdir fchown fchownat fremovexattr fstat fstatat getegid geteuid getgid
getgroups getpeername getresgid getresuid getsockname getuid getxattr
inotify_add_watch lgetxattr listxattr llistxattr lremovexattr lsetxattr
mkdirat removexattr renameat setxattr truncate unlinkat utimensat
__open access stat lstat readlink mkdir mknod unlink rmdir rename symlink
link chmod chown lchown sigprocmask mprotect
""".split()

CALL_ARM64 = """\
    stp     x29, x30, [sp, #-16]!
    .cfi_adjust_cfa_offset 16
    .cfi_rel_offset x29, 0
    .cfi_rel_offset x30, 8
    bl      __nb_svc
    ldp     x29, x30, [sp], #16
    .cfi_adjust_cfa_offset -16
    .cfi_restore x29
    .cfi_restore x30
"""

CALL_ARM = """\
    push    {lr}
    .cfi_adjust_cfa_offset 4
    .cfi_rel_offset lr, 0
    bl      __nb_svc
    pop     {lr}
    .cfi_adjust_cfa_offset -4
    .cfi_restore lr
"""

# Android 4.4's wrappers have no CFI to keep up to date.
CALL_ARM44 = "".join(l + "\n" for l in CALL_ARM.splitlines() if ".cfi_" not in l)


# Android 5.1's names for the same wrappers (card E5): libc's own checking
# wrappers came later, so these calls had public names; statfs was
# statfs64 on arm64.
OLDER_NAMES = {
    "___close": "close",
    "___faccessat": "faccessat",
    "___fchmod": "fchmod",
    "___fchmodat": "fchmodat",
    "___fgetxattr": "fgetxattr",
    "___fsetxattr": "fsetxattr",
    "__statfs": "statfs64",
}


def helper44(src, dst):
    """The arm helper for Android 4.4: its headers, no CFI."""
    with open(src) as f:
        text = f.read()
    old = "#include <private/bionic_asm.h>\n"
    if text.count(old) != 1:
        sys.exit("fastpath: %s: include line not found" % src)
    text = text.replace(old, "#include <asm/unistd.h>\n#include <machine/asm.h>\n")
    text = "".join(l for l in text.splitlines(True) if ".cfi_" not in l)
    with open(dst, "w") as f:
        f.write(text)


def patch(bionic, arch, names, trap_re, call, android44=False):
    here = os.path.dirname(os.path.abspath(__file__))
    sysdir = os.path.join(bionic, "libc", "arch-" + arch, "syscalls")
    helper = os.path.join(sysdir, "__nb_svc.S")
    if os.path.exists(helper):
        sys.exit("fastpath: %s exists; reset the wrappers first" % helper)
    src = os.path.join(here, "__nb_svc_%s.S" % arch)
    if android44:
        helper44(src, helper)
        mk = os.path.join(bionic, "libc", "arch-" + arch, "syscalls.mk")
        with open(mk, "a") as f:
            f.write("syscall_src += arch-%s/syscalls/__nb_svc.S\n" % arch)
    else:
        shutil.copyfile(src, helper)
    for name in names:
        path = os.path.join(sysdir, name + ".S")
        if not os.path.exists(path) and name in OLDER_NAMES:
            path = os.path.join(sysdir, OLDER_NAMES[name] + ".S")
        with open(path) as f:
            text = f.read()
        new, n = re.subn(trap_re, call, text)
        if n != 1:
            sys.exit("fastpath: %s: %d trap instructions, expected 1" % (path, n))
        with open(path, "w") as f:
            f.write(new)
    print("fastpath: %s: %d wrappers" % (arch, len(names)))


MARK = "# Nestbox fast path (guest/patches/bionic/fastpath.py)"


def generator_names(names, calls):
    """Android 10 and later name libc's checking wrappers with two
    underscores (___close was __close). Android 14's renameat is renameat2
    with no flags; `calls` is the text of SYSCALLS.TXT."""
    names = [n[1:] if n.startswith("___") else n for n in names]
    if " renameat(" not in calls:
        names = ["renameat2" if n == "renameat" else n for n in names]
    return names


def patch_generator(bionic):
    """Android 10 and later have no stub files in the tree: the build makes
    them with libc/tools/gensyscalls.py (a genrule per architecture). The
    generator is changed to replace the trap of the listed stubs and to emit
    the helper into the same file, so libc's sources stay as they are. The
    added code runs under the generator's Python 2 (Android 11) or 3."""
    here = os.path.dirname(os.path.abspath(__file__))
    gen = os.path.join(bionic, "libc", "tools", "gensyscalls.py")
    with open(gen) as f:
        text = f.read()
    if MARK in text:
        sys.exit("fastpath: %s is patched already; reset it first" % gen)
    with open(os.path.join(bionic, "libc", "SYSCALLS.TXT")) as f:
        calls = f.read()
    helpers = {}
    for arch in ("arm64", "arm"):
        with open(os.path.join(here, "__nb_svc_%s.S" % arch)) as f:
            helper = f.read()
        inc = "#include <private/bionic_asm.h>\n"
        if helper.count(inc) != 1:
            sys.exit("fastpath: __nb_svc_%s.S: include line not found" % arch)
        helpers[arch] = helper.replace(inc, "")
    table = (
        "\n%s\n"
        "NB_NAMES = %r\n"
        "NB_TRAP = %r\n"
        "NB_CALL = %r\n"
        "NB_HELPER = %r\n"
        "\n"
        "def nb_fastpath(arch, syscalls):\n"
        "    key = 'asm-' + arch\n"
        "    want = set(NB_NAMES.get(arch, []))\n"
        "    done = set()\n"
        "    for s in syscalls:\n"
        "        if s['func'] in want and key in s:\n"
        "            new, n = re.subn(NB_TRAP[arch], NB_CALL[arch], s[key])\n"
        "            if n != 1:\n"
        "                raise SystemExit('fastpath: %%s: %%d traps, expected 1' %% (s['func'], n))\n"
        "            s[key] = new\n"
        "            done.add(s['func'])\n"
        "    if want - done:\n"
        "        raise SystemExit('fastpath: no stubs for ' + ' '.join(sorted(want - done)))\n"
        "    return NB_HELPER.get(arch, '')\n"
        "\n"
    ) % (
        MARK,
        {"arm64": generator_names(ARM64, calls), "arm": generator_names(ARM, calls)},
        {"arm64": r"(?m)^    svc     #0\n", "arm": r"(?m)^    swi     #0\n"},
        {"arm64": CALL_ARM64, "arm": CALL_ARM},
        helpers,
    )
    anchor = "\ndef main("
    if text.count(anchor) != 1:
        sys.exit("fastpath: %s: no main()" % gen)
    text = text.replace(anchor, table + anchor)
    # After the include line the generated file starts with: the helper.
    inc = re.compile(r"(?m)^(    )print\(\"#include <private/bionic_asm.h>\\n\"\)\n")
    m = inc.search(text)
    if not m or len(inc.findall(text)) != 1:
        sys.exit("fastpath: %s: include print not found" % gen)
    ind = m.group(1)
    text = (text[:m.end()]
            + "%sprint(nb_fastpath(arch, parser.syscalls))\n" % ind
            + text[m.end():])
    with open(gen, "w") as f:
        f.write(text)
    print("fastpath: gensyscalls.py: arm64 %d, arm %d wrappers" % (len(ARM64), len(ARM)))


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    bionic = sys.argv[1]
    # 4.4 first: it has stub files for arm only, no arm64 directory at all.
    if not os.path.isdir(os.path.join(bionic, "libc", "arch-arm64")):
        patch(bionic, "arm", ARM44, r"(?m)^    swi     #0\n", CALL_ARM44, android44=True)
        return
    if not os.path.isdir(os.path.join(bionic, "libc", "arch-arm64", "syscalls")):
        patch_generator(bionic)
        return
    patch(bionic, "arm64", ARM64, r"(?m)^    svc     #0\n", CALL_ARM64)
    patch(bionic, "arm", ARM, r"(?m)^    swi     #0\n", CALL_ARM)


if __name__ == "__main__":
    main()
