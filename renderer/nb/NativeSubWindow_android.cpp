// Nestbox: the "sub-window" is the Surface the app hands over.
#include "NativeSubWindow.h"

EGLNativeWindowType createSubWindow(FBNativeWindowType p_window, int, int, int, int,
                                    SubWindowRepaintCallback, void*) {
    return (EGLNativeWindowType)p_window;
}

void destroySubWindow(EGLNativeWindowType) {}

int moveSubWindow(FBNativeWindowType, EGLNativeWindowType, int, int, int, int) {
    return 1;
}
