# Nestbox's Android 14 virtual phone: AOSP 14's 64-bit emulator phone
# (sdk_phone64_arm64, the product Google's emulator image is built from and
# which Nestbox boots with its Android 14 profile), without the SDK's
# add-ons, under Nestbox's name and with its boot animation.

PRODUCT_USE_DYNAMIC_PARTITIONS := true

# As sdk_phone64_arm64 sets for itself.
PRODUCT_ENFORCE_ARTIFACT_PATH_REQUIREMENTS := relaxed

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit_only.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/generic_system.mk)

$(call inherit-product, $(SRC_TARGET_DIR)/product/handheld_system_ext.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/telephony_system_ext.mk)

$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_product.mk)

$(call inherit-product, device/generic/goldfish/arm64-vendor.mk)
$(call inherit-product, device/generic/goldfish/64bitonly/product/emulator64_vendor.mk)
$(call inherit-product, device/generic/goldfish/emulator64_arm64/device.mk)

# The GPS service that reads the emulator's qemud:gps pipe: arm64-vendor.mk
# turns it off (EMULATOR_VENDOR_NO_GNSS).
PRODUCT_PACKAGES += android.hardware.gnss-service.ranchu

LOCAL_PATH := device/nestbox/nbox14_arm64

# The boot animation (guest/build.sh draws it); Android 10 and later look
# in /product/media first.
PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:$(TARGET_COPY_OUT_PRODUCT)/media/bootanimation.zip

PRODUCT_NAME := nbox14_arm64
PRODUCT_DEVICE := nbox14_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
PRODUCT_BROKEN_VERIFY_USES_LIBRARIES := true
