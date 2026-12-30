# Nestbox's Android 9 virtual phone (card E9): the emulator's arm64 board
# (generic_arm64: system-as-root, a vendor partition, the goldfish HALs),
# whose devices Nestbox serves. Only the files of system.img and
# vendor.img are used, as a root file system (guest/mkrootfs.py).

include build/make/target/board/generic_arm64/BoardConfig.mk

# Room for Nestbox's additions: the emulator's sizes are nearly full.
BOARD_SYSTEMIMAGE_PARTITION_SIZE := 2147483648
BOARD_VENDORIMAGE_PARTITION_SIZE := 209715200

# SurfaceFlinger listens to the composer's ticks for as long as frames are
# shown (hwcvsync.py): the composer gives it no present fences to notice a
# drift with.
TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK := true

# Compile the framework ahead of time: the first boot has no time for it.
WITH_DEXPREOPT := true
