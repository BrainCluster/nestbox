// Nestbox (not from upstream): the order of drawing between GL contexts,
// kept by the GPU instead of by waiting for it (display-input.md section 9.7).
#ifndef NB_FRAME_FENCE_H
#define NB_FRAME_FENCE_H

#include <EGL/egl.h>

// Submits what the current context drew and leaves a fence behind it, for
// every other context to wait for. False without fences on this driver (or
// in this context): the caller must then wait for the GPU itself.
bool nbFencePublish();

// Makes the GPU finish the other contexts' published drawing before what the
// current context draws from now on. Cheap when there is nothing new.
void nbFenceWait();

// |context| is about to be destroyed; its handle may come back as another's.
void nbFenceForget(EGLContext context);

#endif
