# Nestbox's virtual phone (docs/specs/rom-build.md section 4): an arm64
# guest with arm32 as second ABI that runs in a container on the phone's
# own kernel. No boot loader, kernel, recovery or partitions of its own:
# only system.img and the ramdisk's files are used, as a root file system.

TARGET_NO_BOOTLOADER := true
TARGET_NO_KERNEL := true
TARGET_NO_RECOVERY := true

TARGET_ARCH := arm64
TARGET_ARCH_VARIANT := armv8-a
TARGET_CPU_VARIANT := generic
TARGET_CPU_ABI := arm64-v8a

TARGET_2ND_ARCH := arm
TARGET_2ND_ARCH_VARIANT := armv7-a-neon
TARGET_2ND_CPU_VARIANT := cortex-a15
TARGET_2ND_CPU_ABI := armeabi-v7a
TARGET_2ND_CPU_ABI2 := armeabi

TARGET_USES_64_BIT_BINDER := true
USE_CAMERA_STUB := true

# Compile the framework ahead of time: the first boot has no time for it.
WITH_DEXPREOPT := true

# The guest renders through the emulator's GL pipe (Nestbox's renderer)
# or in software into the framebuffer device.
BUILD_EMULATOR_OPENGL := true
USE_OPENGL_RENDERER := true

# system.img only carries the files to the PC, where they become the
# ROM's root file system archive (card R3).
TARGET_USERIMAGES_USE_EXT4 := true
BOARD_SYSTEMIMAGE_PARTITION_SIZE := 1879048192
BOARD_USERDATAIMAGE_PARTITION_SIZE := 576716800
BOARD_CACHEIMAGE_PARTITION_SIZE := 69206016
BOARD_CACHEIMAGE_FILE_SYSTEM_TYPE := ext4
BOARD_FLASH_BLOCK_SIZE := 512
TARGET_USERIMAGES_SPARSE_EXT_DISABLED := true

# The emulator's policy labels its devices and daemons. Nestbox runs the
# guest permissive (androidboot.selinux=permissive, a fake selinuxfs), but
# init still loads a policy.
BOARD_SEPOLICY_DIRS += build/target/board/generic/sepolicy

# The guest has no sync fences: SurfaceFlinger keeps following its vsync
# ticks while frames are shown, which come from the phone's display
# (guest/patches/frameworks_native/vsync.py).
TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK := true
