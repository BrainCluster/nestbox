# Nestbox's Android 13 virtual phone: the emulator's arm64 board, as in
# Google's emulator image, which Nestbox boots. Only the files of the
# partitions are used, as a root file system (guest/mkrootfs.py). APEX
# modules are built flattened (guest/build.sh sets
# OVERRIDE_TARGET_FLATTEN_APEX): the sandbox has no loop devices for apexd.

include build/make/target/board/emulator_arm64/BoardConfig.mk

# The 32-bit side for ARMv7-A with NEON, as Nestbox's older ROMs: on phones
# without 32-bit support nb-a32 runs it, and Dynarmic's Thumb decoder lacks
# ARMv8's load-acquire and store-release forms (LDAB, LDAEX...), which an
# armv8-a build uses (the 32-bit linker's first LDAB stopped Android 11's
# boot on an illegal instruction).
TARGET_2ND_ARCH_VARIANT := armv7-a-neon
TARGET_2ND_CPU_VARIANT := cortex-a15
