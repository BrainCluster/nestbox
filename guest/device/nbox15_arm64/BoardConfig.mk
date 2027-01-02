# Nestbox's Android 15 virtual phone: the emulator's 64-bit arm64 board, as in
# Google's emulator image, which Nestbox boots. Only the files of the
# partitions are used, as a root file system (guest/mkrootfs.py), which also
# unpacks the APEX modules.

include device/generic/goldfish/board/emu64a/BoardConfig.mk
