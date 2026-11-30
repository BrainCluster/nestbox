# Nestbox's audio HAL (card R6, docs/specs/audio.md); the 7.1 device's, for 5.1 (card E5).
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_MODULE := audio.primary.nbox
LOCAL_MODULE_RELATIVE_PATH := hw
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := audio_hw.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_CFLAGS := -std=gnu99 -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
