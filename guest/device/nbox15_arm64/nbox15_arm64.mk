# Nestbox's Android 15 virtual phone: AOSP 15's 64-bit emulator phone
# (sdk_phone64_arm64, the product Google's emulator image is built from and
# which Nestbox boots with its Android 15 profile), without the SDK's
# add-ons, under Nestbox's name and with its boot animation.

PRODUCT_USE_DYNAMIC_PARTITIONS := true

# As sdk_phone64_arm64 sets for itself.
PRODUCT_ENFORCE_ARTIFACT_PATH_REQUIREMENTS := relaxed

# The emulator's disk image, which is built but not used: twice the size that
# sdk_phone64_arm64 gives it, in which this phone does not fit.
BOARD_EMULATOR_DYNAMIC_PARTITIONS_SIZE := $(shell expr 3072 \* 1048576 )
BOARD_SUPER_PARTITION_SIZE := $(shell expr $(BOARD_EMULATOR_DYNAMIC_PARTITIONS_SIZE) + 8388608 )

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit_only.mk)
$(call inherit-product, device/generic/goldfish/board/emu64a/details.mk)
$(call inherit-product, device/generic/goldfish/product/phone.mk)

LOCAL_PATH := device/nestbox/nbox15_arm64

# The boot animation (guest/build.sh draws it); Android 10 and later look
# in /product/media first.
PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:$(TARGET_COPY_OUT_PRODUCT)/media/bootanimation.zip

PRODUCT_NAME := nbox15_arm64
PRODUCT_DEVICE := nbox15_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
PRODUCT_BROKEN_VERIFY_USES_LIBRARIES := true
