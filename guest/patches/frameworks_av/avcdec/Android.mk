LOCAL_PATH := $(call my-dir)
include $(CLEAR_VARS)

LOCAL_MODULE := libstagefright_soft_avcdec
LOCAL_MODULE_TAGS := optional

LOCAL_SRC_FILES := SoftAVCDec.cpp
LOCAL_STATIC_LIBRARIES := libavcdec

LOCAL_C_INCLUDES := \
	$(TOP)/external/libavc/decoder \
	$(TOP)/external/libavc/common \
	$(TOP)/frameworks/av/media/libstagefright/include \
	$(TOP)/frameworks/native/include/media/openmax

LOCAL_SHARED_LIBRARIES := \
	libstagefright libstagefright_omx libstagefright_foundation libutils liblog

LOCAL_LDFLAGS := -Wl,-Bsymbolic

ifeq ($(PLATFORM_SDK_VERSION),19)
LOCAL_CFLAGS += -DNB_API19
endif

include $(BUILD_SHARED_LIBRARY)
