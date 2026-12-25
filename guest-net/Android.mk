# NestboxNet in Nestbox's ROM (card R7): the same sources as the Gradle
# build, which packages it into the host app for other ROMs (GuestFiles.kt).
# guest/build.sh copies this directory to packages/apps/NestboxNet.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_PACKAGE_NAME := NestboxNet
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := $(call all-java-files-under, src/main/java)
# Android 11 and later only; NetApp loads them by name.
ifneq ($(filter 1% 20 21 22 23 24 25 26 27 28 29,$(PLATFORM_SDK_VERSION)),)
LOCAL_SRC_FILES := $(filter-out %/AgentR.java %/MediaWatch.java,$(LOCAL_SRC_FILES))
endif
LOCAL_MANIFEST_FILE := src/main/AndroidManifest.xml
LOCAL_PRIVILEGED_MODULE := true
LOCAL_CERTIFICATE := platform
LOCAL_PROGUARD_ENABLED := disabled
# No LOCAL_SDK_VERSION: it uses the hidden NetworkAgent API. Android 9
# wants that said (Android 7.1 ignores the variable).
LOCAL_PRIVATE_PLATFORM_APIS := true

# What a virtual phone without a radio does not need (card R7, rom-build.md
# section 7). Make cannot take packages out of the product it inherits;
# an override is how AOSP replaces one package with another.
LOCAL_OVERRIDES_PACKAGES := \
    TeleService \
    WAPPushManager \
    Bluetooth \
    BluetoothMidiService \
    NfcNci

include $(BUILD_PACKAGE)
