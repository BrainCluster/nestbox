# Nestbox's Android 5.1 virtual phone (card E5): AOSP 5.1 for the emulator
# (aosp_arm64) with the emulator's GL libraries, whose pipe Nestbox serves,
# and Nestbox's own audio HAL (audio/, card R6) and sensors HAL (sensors/,
# guest/hal/sensors, card D5). The hardware name stays
# "ranchu", the name Nestbox boots every ROM with.
#
# Like the 7.1 ROM: no telephony, Bluetooth or NFC (aosp_base rather than
# aosp_base_telephony; NestboxNet overrides what core.mk still brings), no
# camera, qemud or emulator setup script. GL: gralloc.goldfish
# when the guest renders through Nestbox's renderer, else it loads
# gralloc.default itself (software, into the framebuffer). The home screen
# is core.mk's Launcher2, as in the SDK image.

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_base.mk)

PRODUCT_RUNTIMES := runtime_libart_default

LOCAL_PATH := device/nestbox/nbox5_arm64

# Nestbox's guest additions (card R7): the network agent (W3; the host app
# leaves the ROM's own copy alone).
PRODUCT_PACKAGES += NestboxNet
PRODUCT_PROPERTY_OVERRIDES += ro.nestbox.guest_net=rom

PRODUCT_PACKAGES += \
    egl.cfg \
    gralloc.goldfish \
    gralloc.default \
    libGLESv1_CM_emulation \
    lib_renderControl_enc \
    libEGL_emulation \
    libGLES_android \
    libGLESv2_enc \
    libOpenglSystemCommon \
    libGLESv2_emulation \
    libGLESv1_enc \
    lights.goldfish \
    gps.goldfish \
    power.goldfish \
    vibrator.goldfish \
    audio.primary.nbox \
    sensors.nbox \
    libstagefright_soft_avcdec

# The audio and sensors HALs are chosen by their own names.
PRODUCT_PROPERTY_OVERRIDES += ro.hardware.audio.primary=nbox
PRODUCT_PROPERTY_OVERRIDES += ro.hardware.sensors=nbox

PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/init.ranchu.rc:root/init.ranchu.rc \
    $(LOCAL_PATH)/fstab.ranchu:root/fstab.ranchu \
    $(LOCAL_PATH)/audio_policy.conf:system/etc/audio_policy.conf \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:system/media/bootanimation.zip \
    $(LOCAL_PATH)/nbox_core_hardware.xml:system/etc/permissions/nbox_core_hardware.xml \
    device/generic/goldfish/ueventd.ranchu.rc:root/ueventd.ranchu.rc \
    device/generic/goldfish/camera/media_profiles.xml:system/etc/media_profiles.xml \
    device/generic/goldfish/camera/media_codecs.xml:system/etc/media_codecs.xml \
    frameworks/av/media/libstagefright/data/media_codecs_google_audio.xml:system/etc/media_codecs_google_audio.xml \
    frameworks/av/media/libstagefright/data/media_codecs_google_telephony.xml:system/etc/media_codecs_google_telephony.xml \
    frameworks/av/media/libstagefright/data/media_codecs_google_video.xml:system/etc/media_codecs_google_video.xml \
    frameworks/native/data/etc/android.hardware.ethernet.xml:system/etc/permissions/android.hardware.ethernet.xml

# No voice or SMS, and the home screen's default icons (card R7).
PRODUCT_PACKAGE_OVERLAYS := $(LOCAL_PATH)/overlay

# Apps' memory, as the emulator's phones with this much RAM have it: the
# tablet settings allow 48 MB, too little for a phone's dense screen (5.1's
# home screen ran out of it at its first start).
$(call inherit-product, frameworks/native/build/phone-xhdpi-1024-dalvik-heap.mk)

PRODUCT_NAME := nbox5_arm64
PRODUCT_DEVICE := nbox5_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
