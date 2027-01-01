# Nestbox's Android 14 virtual phone: the emulator's 64-bit arm64 board, as in
# Google's emulator image, which Nestbox boots. Only the files of the
# partitions are used, as a root file system (guest/mkrootfs.py), which also
# unpacks the APEX modules: Android 14 no longer builds them flattened.

include device/generic/goldfish/emulator64_arm64/BoardConfig.mk
