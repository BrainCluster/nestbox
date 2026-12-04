# Nestbox's sensors HAL (card D5, docs/specs/sensors.md): the phone's
# accelerometer, gyroscope and magnetometer from the supervisor's
# qemud:sensors service. Shared by Nestbox's 4.4, 5.1 and 7.1 ROMs:
# guest/build.sh copies it into the device tree as sensors/.
#
# Android 4.4 finds a HAL by the hardware's name only: sensors.ranchu. From
# 5.0 the HAL has its own name, chosen with ro.hardware.sensors=nbox (as the
# audio HAL), and the emulator's sensors.ranchu in the 7.1 tree stays out.
LOCAL_PATH := $(call my-dir)

include $(CLEAR_VARS)

ifneq ($(filter 19 20,$(PLATFORM_SDK_VERSION)),)
LOCAL_MODULE := sensors.ranchu
LOCAL_MODULE_PATH := $(TARGET_OUT_SHARED_LIBRARIES)/hw
else
LOCAL_MODULE := sensors.nbox
LOCAL_MODULE_RELATIVE_PATH := hw
endif
LOCAL_MODULE_TAGS := optional
LOCAL_SRC_FILES := sensors_nbox.c
LOCAL_SHARED_LIBRARIES := libcutils liblog
LOCAL_CFLAGS := -std=gnu99 -Wall -Werror -Wno-unused-parameter

include $(BUILD_SHARED_LIBRARY)
