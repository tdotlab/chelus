LOCAL_PATH := $(call my-dir)
include $(CLEAR_VARS)
LOCAL_MODULE := libtermux
LOCAL_SRC_FILES := termux.c
# Android 15 and later can use 16 KB memory pages.
LOCAL_LDFLAGS := -Wl,-z,max-page-size=16384 -Wl,--gc-sections -Wl,--build-id=none
include $(BUILD_SHARED_LIBRARY)
