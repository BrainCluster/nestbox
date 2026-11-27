# Building the guest ROM

Status: card R1 done 2026-11-26: stock `aosp_arm64-eng` builds in 21
minutes on 32 vCPUs (30 GB of source, 56 GB `out/`, 13 GB ccache).
Code: `guest/build.sh`.

## 1. Build machine

Android 7.1.2 builds on Linux, here Ubuntu 18.04 x86-64:

| Need | Amount |
|---|---|
| Disk | 300 GB (measured: shallow source checkout 30 GB, `out/` 56 GB, ccache 13 GB; room for the `nbox_arm64` build next to it) |
| RAM | 64 GB for 32 parallel jobs; 16 GB is the floor |
| CPU | as many cores as possible; `JOBS` defaults to all |

Any Ubuntu 18.04 machine, VM or container works. The project's builds run
on a rented cloud machine (a RunPod CPU pod: 32 vCPU, 64 GB, 300 GB of local
disk). Its disk is cleared when it stops, so a work period starts with
`setup` and `sync` (about an hour) and the machine is removed afterwards.

Network storage (NFS, SMB) for the tree is a bad idea: the build reads and
stats hundreds of thousands of small files. Block storage (iSCSI, a
loop-mounted image file) is fine.

## 2. Steps

```
sudo guest/build.sh setup     # once per machine: packages, OpenJDK 8, repo, user "build"
guest/build.sh sync           # as "build": AOSP $AOSP_TAG into $AOSP (default /aosp)
guest/build.sh build          # as "build": lunch aosp_arm64-eng, make
```

`setup` makes Ubuntu 18.04 fit for 7.1: the packages AOSP lists for 18.04,
OpenJDK 8 for the Jack compiler, Python 2 for the build scripts and Python
3.8 for `repo`. It also takes `TLSv1` out of OpenJDK's disabled TLS
versions when present, since Jack talks to its server over it. `build` sets
`LC_ALL=C` (7.1's prebuilt flex and bison abort otherwise), ccache (50 GB,
in the tree) and a 6 GB heap for the Jack server.

## 3. What leaves the build machine

Only the built system: card R3 turns it into a root file system archive,
which is copied to the PC. The ROM is signed on the PC with `nb.py rom pack`;
the signing key never goes to the build machine (container-layout.md
section 3.0).
