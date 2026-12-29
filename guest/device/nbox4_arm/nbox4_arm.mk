# Nestbox's Android 4.4 virtual phone (card E4): AOSP 4.4 for the
# emulator (aosp_arm) built for several CPUs, with the emulator's GL
# libraries, whose pipe Nestbox serves, and Nestbox's own audio HAL
# (audio/, card R6) and sensors HAL (sensors/, guest/hal/sensors, card
# D5). The hardware name is "ranchu", the name Nestbox boots every own ROM
# with.
#
# Like the 5.1 ROM: no telephony, Bluetooth or NFC, no camera, qemud or
# emulator setup script. 4.4's aosp_base.mk chain lists TeleService,
# Bluetooth and WAPPushManager itself, and 4.4's build cannot take inherited
# packages out: nbox4_base.mk and nbox4_no_telephony.mk are copies of it
# without them.
# GL: gralloc.goldfish when the guest renders through Nestbox's renderer,
# else it loads gralloc.default itself (software, into the framebuffer).
# The home screen is Launcher2, as in the SDK image.
#
# The network: Android 4.4 has no NetworkAgent, so NestboxNet (API 21)
# cannot run here. The framework overlay lists Ethernet instead, and
# EthernetDataTracker gives eth0 Nestbox's configuration without DHCP
# (guest/patches/frameworks_base/ethernet44.py).

$(call inherit-product, device/nestbox/nbox4_arm/nbox4_base.mk)

LOCAL_PATH := device/nestbox/nbox4_arm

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
    audio.primary.ranchu \
    sensors.ranchu \
    libstagefright_soft_avcdec

# Android 4.4 loads the audio HAL by the hardware's name (ranchu, see
# audio/Android.mk); the property only tells tools which HAL it is, as on
# the later ROMs.
PRODUCT_PROPERTY_OVERRIDES += ro.hardware.audio.primary=nbox

# No GL in zygote: preloading loads libEGL_emulation, which opens a
# renderer connection on zygote's main thread and keeps it in that
# thread's TLS. Every app would inherit it, and all apps' UI threads would
# then share one connection, their commands and replies mixed
# (EGL_BAD_ALLOC, EGL_BAD_CONTEXT, failing shaders, crashes).
PRODUCT_PROPERTY_OVERRIDES += ro.zygote.disable_gl_preload=1

PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/init.ranchu.rc:root/init.ranchu.rc \
    $(LOCAL_PATH)/fstab.ranchu:root/fstab.ranchu \
    $(LOCAL_PATH)/audio_policy.conf:system/etc/audio_policy.conf \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:system/media/bootanimation.zip \
    $(LOCAL_PATH)/nbox_core_hardware.xml:system/etc/permissions/nbox_core_hardware.xml \
    device/generic/goldfish/ueventd.goldfish.rc:root/ueventd.ranchu.rc \
    device/generic/goldfish/camera/media_profiles.xml:system/etc/media_profiles.xml \
    device/generic/goldfish/camera/media_codecs.xml:system/etc/media_codecs.xml

# No voice or SMS, Ethernet as the network, and the home screen's default
# icons (card R7). Added to, not set: WebView's overlay (its strings for
# framework-res) comes from aosp_base.mk, and := dropped it.
PRODUCT_PACKAGE_OVERLAYS += $(LOCAL_PATH)/overlay

# The guest's screen is 720x1280 at 320 dpi by default (xhdpi).
$(call inherit-product, frameworks/native/build/phone-xhdpi-1024-dalvik-heap.mk)

PRODUCT_NAME := nbox4_arm
PRODUCT_DEVICE := nbox4_arm
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone
