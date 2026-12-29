# Nestbox's Android 9 virtual phone (card E9): AOSP 9 for the emulator
# (aosp_arm64) with the emulator's (goldfish) HALs, whose devices Nestbox
# serves: the GL and qemud pipes, /dev/eac. The hardware name stays
# "ranchu", the name Nestbox boots every ROM with.
#
# Unlike aosp_arm64: no telephony (aosp_base rather than
# aosp_base_telephony, no CarrierConfig, no radio library), no StrongBox
# test keymaster (its service also answers as keymaster 4.0 "default",
# which the device manifest does not list: keystore aborted on it), no
# SwiftShader (Android 9 builds it for x86 and 32-bit ARM only), and no
# camera: the goldfish camera HALs build only for the stock emulator
# devices, and the camera provider without them restarted every 5 s while
# cameraserver waited for it (manifest.xml is goldfish's without it).

# Apps' memory as the emulator's phones with this much RAM have it
# (phone-xhdpi-1024-dalvik-heap.mk). generic_arm64's device.mk brings the
# tablet settings, 48 MB an app. The first value of a property counts and an
# inherited file's values stand where it is inherited: so this is above them.
PRODUCT_PROPERTY_OVERRIDES += \
    dalvik.vm.heapstartsize=8m \
    dalvik.vm.heapgrowthlimit=96m \
    dalvik.vm.heapsize=256m \
    dalvik.vm.heaptargetutilization=0.75 \
    dalvik.vm.heapminfree=512k \
    dalvik.vm.heapmaxfree=8m

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_base.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/board/generic_arm64/device.mk)

PRODUCT_COPY_FILES += \
    system/core/rootdir/init.zygote32_64.rc:root/init.zygote32_64.rc \
    device/generic/goldfish/fstab.ranchu.arm:$(TARGET_COPY_OUT_VENDOR)/etc/fstab.ranchu

# build/make/target/product/emulator.mk of android-9.0.0_r61, less the
# above.
PRODUCT_PACKAGES += \
    egl.cfg \
    gralloc.goldfish \
    gralloc.goldfish.default \
    gralloc.ranchu \
    libGLESv1_CM_emulation \
    lib_renderControl_enc \
    libEGL_emulation \
    libGLES_android \
    libGLESv2_enc \
    libOpenglSystemCommon \
    libGLESv2_emulation \
    libGLESv1_enc \
    qemu-props \
    gatekeeper.ranchu \
    lights.goldfish \
    gps.goldfish \
    gps.ranchu \
    fingerprint.goldfish \
    sensors.goldfish \
    audio.primary.goldfish \
    audio.primary.goldfish_legacy \
    android.hardware.audio@2.0-service \
    android.hardware.wifi@1.0-service \
    vibrator.goldfish \
    power.goldfish \
    power.ranchu \
    fingerprint.ranchu \
    android.hardware.biometrics.fingerprint@2.1-service \
    sensors.ranchu \
    android.hardware.graphics.composer@2.1-impl \
    android.hardware.graphics.composer@2.1-service \
    android.hardware.graphics.allocator@2.0-service \
    android.hardware.graphics.allocator@2.0-impl \
    android.hardware.graphics.mapper@2.0-impl \
    hwcomposer.goldfish \
    hwcomposer.ranchu \
    sh_vendor \
    vintf \
    toybox_vendor \
    audio.r_submix.default \
    local_time.default \
    SdkSetup

PRODUCT_PACKAGES += \
    android.hardware.audio@2.0-impl \
    android.hardware.audio.effect@2.0-impl \
    android.hardware.broadcastradio@1.1-service \
    android.hardware.broadcastradio@1.0-impl \
    android.hardware.soundtrigger@2.0-impl \
    android.hardware.keymaster@3.0-impl \
    android.hardware.keymaster@3.0-service \
    android.hardware.gnss@1.0-service \
    android.hardware.gnss@1.0-impl \
    android.hardware.sensors@1.0-impl \
    android.hardware.sensors@1.0-service \
    android.hardware.drm@1.0-service \
    android.hardware.drm@1.0-impl \
    android.hardware.power@1.0-service \
    android.hardware.power@1.0-impl \
    android.hardware.gatekeeper@1.0-impl \
    android.hardware.gatekeeper@1.0-service \
    vndk-sp

PRODUCT_PACKAGES += \
    createns \
    dhcpclient \
    dhcpserver \
    execns \
    hostapd \
    ip \
    ipv6proxy \
    iw \
    wificond \
    wpa_supplicant

PRODUCT_COPY_FILES += \
    device/generic/goldfish/init.ranchu-core.sh:$(TARGET_COPY_OUT_VENDOR)/bin/init.ranchu-core.sh \
    device/generic/goldfish/init.ranchu-net.sh:$(TARGET_COPY_OUT_VENDOR)/bin/init.ranchu-net.sh \
    device/generic/goldfish/wifi/init.wifi.sh:$(TARGET_COPY_OUT_VENDOR)/bin/init.wifi.sh \
    device/generic/goldfish/init.ranchu.rc:$(TARGET_COPY_OUT_VENDOR)/etc/init/hw/init.ranchu.rc \
    device/generic/goldfish/ueventd.ranchu.rc:$(TARGET_COPY_OUT_VENDOR)/ueventd.rc \
    device/generic/goldfish/input/goldfish_rotary.idc:$(TARGET_COPY_OUT_VENDOR)/usr/idc/goldfish_rotary.idc \
    $(LOCAL_PATH)/manifest.xml:$(TARGET_COPY_OUT_VENDOR)/manifest.xml \
    device/generic/goldfish/data/etc/permissions/privapp-permissions-goldfish.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/privapp-permissions-goldfish.xml \
    device/generic/goldfish/data/etc/config.ini:config.ini \
    device/generic/goldfish/wifi/simulated_hostapd.conf:$(TARGET_COPY_OUT_VENDOR)/etc/simulated_hostapd.conf \
    device/generic/goldfish/wifi/wpa_supplicant.conf:$(TARGET_COPY_OUT_VENDOR)/etc/wifi/wpa_supplicant.conf \
    device/generic/goldfish/wifi/WifiConfigStore.xml:data/misc/wifi/WifiConfigStore.xml \
    device/generic/goldfish/camera/media_profiles.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_profiles_V1_0.xml \
    frameworks/av/media/libstagefright/data/media_codecs_google_audio.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_codecs_google_audio.xml \
    frameworks/av/media/libstagefright/data/media_codecs_google_telephony.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_codecs_google_telephony.xml \
    device/generic/goldfish/camera/media_codecs_google_video.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_codecs_google_video.xml \
    device/generic/goldfish/camera/media_codecs.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_codecs.xml \
    device/generic/goldfish/camera/media_codecs_performance.xml:$(TARGET_COPY_OUT_VENDOR)/etc/media_codecs_performance.xml \
    frameworks/native/data/etc/android.hardware.touchscreen.multitouch.jazzhand.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.hardware.touchscreen.multitouch.jazzhand.xml \
    frameworks/native/data/etc/android.software.autofill.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.software.autofill.xml \
    frameworks/av/media/libeffects/data/audio_effects.conf:$(TARGET_COPY_OUT_VENDOR)/etc/audio_effects.conf \
    device/generic/goldfish/audio_policy.conf:$(TARGET_COPY_OUT_VENDOR)/etc/audio_policy.conf

LOCAL_PATH := device/nestbox/nbox9_arm64

# Nestbox's guest additions (card R7), as in the Android 7.1 ROM: the
# network agent (W3; the host app leaves the ROM's own copy alone), the
# features of a phone without radio, camera or sensors (Ethernet; Wi-Fi
# too, unlike 7.1: without the feature system_server starts no Wi-Fi
# service, and Android 9's SystemUI crashes on the missing WifiManager),
# the boot animation (guest/build.sh draws it), and overlays: the
# home screen's default icons, no voice or SMS.
PRODUCT_PACKAGES += NestboxNet
PRODUCT_PROPERTY_OVERRIDES += ro.nestbox.guest_net=rom
PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/nbox_core_hardware.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/nbox_core_hardware.xml \
    frameworks/native/data/etc/android.hardware.ethernet.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.hardware.ethernet.xml \
    frameworks/native/data/etc/android.hardware.wifi.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.hardware.wifi.xml \
    $(LOCAL_PATH)/bootanimation/bootanimation.zip:system/media/bootanimation.zip

PRODUCT_PACKAGE_OVERLAYS := $(LOCAL_PATH)/overlay device/generic/goldfish/overlay
PRODUCT_CHARACTERISTICS := emulator
PRODUCT_FULL_TREBLE_OVERRIDE := true
PRODUCT_COMPATIBLE_PROPERTY_OVERRIDE := true

PRODUCT_SYSTEM_DEFAULT_PROPERTIES += \
    persist.traced.enable=1 \
    ro.com.google.locationfeatures=1 \
    ro.setupwizard.mode=DISABLED

PRODUCT_NAME := nbox9_arm64
PRODUCT_DEVICE := nbox9_arm64
PRODUCT_BRAND := Nestbox
PRODUCT_MANUFACTURER := Nestbox
# Old native games copy the model into 20 bytes, some without a check: keep it short.
PRODUCT_MODEL := Nestbox phone

# Nestbox's audio HAL (card R6): the app's speaker and microphone. Chosen by
# its own name; the emulator's init.ranchu.rc sets the property to
# goldfish later, which does not replace a value from build.prop.
PRODUCT_PACKAGES += audio.primary.nbox
PRODUCT_PROPERTY_OVERRIDES += ro.hardware.audio.primary=nbox
