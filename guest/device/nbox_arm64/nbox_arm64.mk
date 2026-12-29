# Nestbox's virtual phone: AOSP 7.1 with the emulator's (goldfish) HALs,
# whose devices Nestbox serves: the GL and qemud pipe, the framebuffer; and
# Nestbox's own audio HAL (audio/, card R6) and sensors HAL (sensors/,
# guest/hal/sensors, card D5). Android's hardware name stays
# "ranchu", the name Nestbox boots every ROM with (androidboot.hardware=
# ranchu), so init reads this device's init.ranchu.rc and fstab.ranchu.
#
# Unlike the emulator: Nestbox's sensors HAL, not the emulator's (no
# gyroscope, a 2.8 m/s^2 accelerometer); no qemud, qemu-props or
# emulator setup script, no mounts; and (card R7) no telephony, Bluetooth
# or NFC: aosp_base rather than aosp_base_telephony, and NestboxNet
# overrides what core.mk still brings (guest-net/Android.mk).

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_base.mk)

# Launcher3, as in the SDK's emulator images (it replaces core.mk's Launcher2).
PRODUCT_PACKAGES += Launcher3

# Nestbox's guest additions (card R7): the network agent (W3), which the
# host app otherwise copies in before every boot (GuestFiles.kt reads the
# property and leaves the ROM's own copy alone).
PRODUCT_PACKAGES += NestboxNet
PRODUCT_PROPERTY_OVERRIDES += ro.nestbox.guest_net=rom

PRODUCT_PACKAGES += \
    egl.cfg \
    gralloc.goldfish \
    gralloc.ranchu \
    libGLESv1_CM_emulation \
    lib_renderControl_enc \
    libEGL_emulation \
    libGLES_android \
    libGLESv2_enc \
    libOpenglSystemCommon \
    libGLESv2_emulation \
    libGLESv1_enc \
    camera.goldfish \
    camera.goldfish.jpeg \
    camera.ranchu \
    camera.ranchu.jpeg \
    lights.goldfish \
    gps.goldfish \
    gps.ranchu \
    fingerprint.goldfish \
    fingerprint.ranchu \
    fingerprintd \
    audio.primary.nbox \
    sensors.nbox \
    vibrator.goldfish \
    power.goldfish

LOCAL_PATH := device/nestbox/nbox_arm64

# The hardware name stays ranchu; the audio and sensors HALs are chosen by
# their own names.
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

# Nestbox's own (card R7): the home screen's default icons, no voice or
# SMS. The emulator's: no lock screen; the on-screen keyboard also with a
# hardware keyboard.
PRODUCT_PACKAGE_OVERLAYS := $(LOCAL_PATH)/overlay device/generic/goldfish/overlay

# Apps' memory, as the emulator's phones with this much RAM have it: the
# tablet settings allow 48 MB, too little for a phone's dense screen (5.1's
# home screen ran out of it at its first start).
$(call inherit-product, frameworks/native/build/phone-xhdpi-1024-dalvik-heap.mk)

PRODUCT_NAME := nbox_arm64
PRODUCT_DEVICE := nbox_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
