# Nestbox's Android 5.1 virtual phone (card E5): the emulator's arm64 board
# (arm64 with arm32 as second ABI, the goldfish GL libraries). Only the
# files of system.img and the ramdisk are used, as a root file system
# (guest/mkrootfs.py).

include build/target/board/generic_arm64/BoardConfig.mk

# Room for Nestbox's additions.
BOARD_SYSTEMIMAGE_PARTITION_SIZE := 1610612736

# The HALs of AOSP 5.1's emulator are named for goldfish only (no *.ranchu
# copies yet), and Nestbox boots every ROM as ranchu: the board platform
# is the name libhardware tries after ro.hardware and ro.product.board.
TARGET_BOARD_PLATFORM := goldfish
