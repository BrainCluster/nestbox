# Nestbox's Android 4.4 virtual phone (card E4): the emulator's 32-bit
# board (Android 4.4 has no 64-bit ABI), built for several CPUs. Google's
# 4.4 images are built for one (no memory barriers), so Nestbox has to keep
# them on one CPU; this ROM runs on all of the phone's (rom-build.md
# section 10). Only the files of system.img and the ramdisk are used, as a
# root file system (guest/mkrootfs.py).

include build/target/board/generic/BoardConfig.mk

# NEON and the barriers: the phone's cores are real ARMv8 cores running
# 32-bit code, not an emulator.
TARGET_ARCH_VARIANT := armv7-a-neon
TARGET_CPU_VARIANT := cortex-a15
TARGET_CPU_SMP := true

# Room for Nestbox's additions.
BOARD_SYSTEMIMAGE_PARTITION_SIZE := 1610612736

# The emulator's HALs are named for goldfish, and Nestbox boots every own
# ROM as ranchu: the board platform is the name libhardware tries after
# ro.hardware and ro.product.board.
TARGET_BOARD_PLATFORM := goldfish

# The guest has no sync fences: SurfaceFlinger keeps following its vsync
# ticks while frames are shown, which come from the phone's display
# (guest/patches/frameworks_native/vsync.py).
TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK := true
