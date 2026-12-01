# Nestbox's audio HAL (card R6, docs/specs/audio.md); the 5.1 device's, for
# 4.4 (card E4): popcount() for the 5.0 channel helpers, and 4.4's way to
# install into hw/.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_MODULE := audio.primary.nbox
LOCAL_MODULE_PATH := $(TARGET_OUT_SHARED_LIBRARIES)/hw
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := audio_hw.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_CFLAGS := -std=gnu99 -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
