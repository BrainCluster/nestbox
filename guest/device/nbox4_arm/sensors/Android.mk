# Nestbox's sensors HAL (card D5, docs/specs/sensors.md): the phone's
# accelerometer, gyroscope and magnetometer from the supervisor's
# qemud:sensors service. Named after the hardware, as the audio HAL: 4.4
# finds a HAL by ro.hardware.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

LOCAL_MODULE := sensors.ranchu
LOCAL_MODULE_PATH := $(TARGET_OUT_SHARED_LIBRARIES)/hw
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := sensors_nbox.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_CFLAGS := -std=gnu99 -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
