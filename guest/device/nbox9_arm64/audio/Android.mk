# Nestbox's audio HAL (card R6, docs/specs/audio.md), the same source as the
# Android 7.1 ROM's; on Android 9 a vendor module, which the audio HAL
# service (android.hardware.audio@2.0-service) loads.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_MODULE := audio.primary.nbox
LOCAL_MODULE_RELATIVE_PATH := hw
LOCAL_MODULE_TAGS := optional
LOCAL_VENDOR_MODULE := true
LOCAL_SRC_FILES := audio_hw.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_HEADER_LIBRARIES := libhardware_headers libaudio_system_headers
LOCAL_CFLAGS := -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
