# Nestbox's audio HAL (card R6, docs/specs/audio.md); the 5.1 device's, for
# 4.4 (card E4): popcount() for the 5.0 channel helpers, and 4.4's way to
# install into hw/. Named after the hardware: Android 4.4 finds a HAL by
# ro.hardware, board or platform only (ro.hardware.audio.primary came with
# 5.0), and fell back to AOSP's stub, audio.primary.default.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_MODULE := audio.primary.ranchu
LOCAL_MODULE_PATH := $(TARGET_OUT_SHARED_LIBRARIES)/hw
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := audio_hw.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_CFLAGS := -std=gnu99 -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
