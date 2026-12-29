# Nestbox's Android 12 virtual phone: AOSP 12's emulator phone
# (sdk_phone_arm64, the product Google's emulator image is built from and
# which Nestbox boots with its Android 12 profile), without the SDK's
# add-ons and smoke tests, under Nestbox's name and with its boot animation.

QEMU_USE_SYSTEM_EXT_PARTITIONS := true
PRODUCT_USE_DYNAMIC_PARTITIONS := true

# As sdk_phone_arm64 sets for itself: the emulator's vendor parts install
# some files outside the paths generic_system.mk allows.
PRODUCT_ENFORCE_ARTIFACT_PATH_REQUIREMENTS := relaxed

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/generic_system.mk)

$(call inherit-product, $(SRC_TARGET_DIR)/product/handheld_system_ext.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/telephony_system_ext.mk)

$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_product.mk)

# The GPS service that reads the emulator's qemud:gps pipe, as in 11 and 13:
# 12's vendor.mk takes AOSP's example instead, which reports a fixed position.
EMULATOR_VENDOR_NO_GNSS := true
PRODUCT_PACKAGES += android.hardware.gnss@2.0-service.ranchu

$(call inherit-product-if-exists, device/generic/goldfish/arm64-vendor.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/emulator_vendor.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/board/emulator_arm64/device.mk)

LOCAL_PATH := device/nestbox/nbox12_arm64

# The boot animation (guest/build.sh draws it); Android 10 and later look
# in /product/media first.
PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:$(TARGET_COPY_OUT_PRODUCT)/media/bootanimation.zip

PRODUCT_NAME := nbox12_arm64
PRODUCT_DEVICE := nbox12_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
PRODUCT_BROKEN_VERIFY_USES_LIBRARIES := true
