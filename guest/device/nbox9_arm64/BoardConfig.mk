# Nestbox's Android 9 virtual phone (card E9): the emulator's arm64 board
# (generic_arm64: system-as-root, a vendor partition, the goldfish HALs),
# whose devices Nestbox serves. Only the files of system.img and
# vendor.img are used, as a root file system (guest/mkrootfs.py).

include build/make/target/board/generic_arm64/BoardConfig.mk

# Room for Nestbox's additions: the emulator's sizes are nearly full.
BOARD_SYSTEMIMAGE_PARTITION_SIZE := 2147483648
BOARD_VENDORIMAGE_PARTITION_SIZE := 209715200

# Compile the framework ahead of time: the first boot has no time for it.
WITH_DEXPREOPT := true
