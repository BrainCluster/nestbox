/*
* Copyright (C) 2011 The Android Open Source Project
*
* Licensed under the Apache License, Version 2.0 (the "License");
* you may not use this file except in compliance with the License.
* You may obtain a copy of the License at
*
* http://www.apache.org/licenses/LICENSE-2.0
*
* Unless required by applicable law or agreed to in writing, software
* distributed under the License is distributed on an "AS IS" BASIS,
* WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
* See the License for the specific language governing permissions and
* limitations under the License.
*/
#pragma once

#include <map>
#include <vector>
#include <string>

#include <assert.h>
#include <stdint.h>
#include <string.h>

// Convenient class used to hold the common context data shared
// by both the GLESv1 and GLESv2 decoders. This corresponds to
// vertex attribute buffers.
class  GLDecoderContextData {
public:
    // List of supported vertex attribute indices, as they appear in
    // a glVertexAttribPointer() call.
    typedef enum  {
        VERTEX_LOCATION = 0,
        NORMAL_LOCATION = 1,
        COLOR_LOCATION = 2,
        POINTSIZE_LOCATION = 3,
        TEXCOORD0_LOCATION = 4,
        TEXCOORD1_LOCATION = 5,
        TEXCOORD2_LOCATION = 6,
        TEXCOORD3_LOCATION = 7,
        TEXCOORD4_LOCATION = 8,
        TEXCOORD5_LOCATION = 9,
        TEXCOORD6_LOCATION = 10,
        TEXCOORD7_LOCATION = 11,
        MATRIXINDEX_LOCATION = 12,
        WEIGHT_LOCATION = 13,
        LAST_LOCATION = 14
    } PointerDataLocation;

    // Default constructor.
    GLDecoderContextData(int numLocations = kMaxVertexAttributes)
            : mPointerData(),
              mNumLocations(static_cast<unsigned>(numLocations)) {
        mPointerData.resize(mNumLocations);
    }

    // Store |len| bytes from |data| into the buffer associated with
    // vertex attribute index |loc|.
    void storePointerData(unsigned int loc, void *data, size_t len) {
        if (loc < mNumLocations) {
            std::string& ptrData = mPointerData[loc];
            ptrData.assign(reinterpret_cast<char*>(data), len);
        } else {
            // User error, don't do anything here
        }
    }

    // Return pointer to data associated with vertex attribute index |loc|
    void* pointerData(unsigned int loc) const {
        if (loc < mNumLocations) {
            return const_cast<char*>(mPointerData[loc].c_str());
        } else {
            // User error. Return nullptr.
            return nullptr;
        }
    }

    // Nestbox: what is known of each vertex array, to keep the driver from
    // reading memory that is not there. A program may enable an array it
    // never gave data (Android 4.4's encoder then sends none, or a type of
    // garbage), and phones' drivers survive it or take the program down; here
    // the driver runs in the renderer, and the whole virtual phone went.

    // Bytes of one element of |size| values of |type|, 0 if there is no such.
    static size_t elementBytes(int size, unsigned type) {
        if (size < 1 || size > 4) return 0;
        switch (type) {
            case 0x1400: case 0x1401: return size;                // (unsigned) byte
            case 0x1402: case 0x1403: case 0x8D61: return size * 2;  // short, half float
            case 0x1404: case 0x1405: case 0x1406: case 0x140C: return size * 4;
            case 0x8368: case 0x8D9F: return 4;                    // 2_10_10_10
            default: return 0;
        }
    }

    void enableArray(unsigned loc, bool on) {
        if (loc >= kMaxVertexAttributes) return;
        if (on) mEnabled |= bit(loc); else mEnabled &= ~bit(loc);
    }

    // The array's data is the |len| bytes stored for it.
    void setClientArray(unsigned loc, size_t element, size_t len) {
        if (loc >= kMaxVertexAttributes) return;
        mArrays[loc] = Array{0, element, element ? len / element : 0, mArrays[loc].divisor, loc};
        updateInBuffer();
    }

    // The array's data is in buffer object |buffer| (0: nowhere).
    void setBufferArray(unsigned loc, unsigned buffer) {
        if (loc >= kMaxVertexAttributes) return;
        mArrays[loc] = Array{buffer, 0, 0, mArrays[loc].divisor, loc};
        updateInBuffer();
    }

    // OpenGL ES 3.1's way to say the same: arrays read from bindings, and
    // buffers are bound to those. (A pointer call uses the binding with the
    // array's own number.)
    void setBinding(unsigned loc, unsigned binding) {
        if (loc >= kMaxVertexAttributes || binding >= kMaxVertexAttributes) return;
        mArrays[loc].binding = binding;
        updateInBuffer();
    }
    void setBindingBuffer(unsigned binding, unsigned buffer) {
        if (binding >= kMaxVertexAttributes) return;
        mArrays[binding].buffer = buffer;
        updateInBuffer();
    }

    // The array moves on once per |divisor| instances (0: with each vertex).
    void setDivisor(unsigned loc, unsigned divisor) {
        if (loc < kMaxVertexAttributes) mArrays[loc].divisor = divisor;
    }

    // Deleting a buffer detaches it from the current context's arrays.
    void deleteBuffer(unsigned buffer) {
        if (!buffer) return;
        for (unsigned i = 0; i < kMaxVertexAttributes; i++) {
            if (mArrays[i].buffer == buffer) mArrays[i].buffer = 0;
        }
        updateInBuffer();
    }

    // The arrays belong to the bound vertex array object; 0 is the
    // context's own set.
    void bindVertexArray(unsigned name) {
        if (name == mVertexArray) return;
        mSaved[mVertexArray].arrays = mArrays;
        mSaved[mVertexArray].enabled = mEnabled;
        mSaved[mVertexArray].inBuffer = mInBuffer;
        const Saved& to = mSaved[name];
        mArrays = to.arrays;
        mEnabled = to.enabled;
        mInBuffer = to.inBuffer;
        mVertexArray = name;
    }

    // Deleting the bound one binds 0.
    void deleteVertexArray(unsigned name) {
        if (!name) return;
        if (name == mVertexArray) bindVertexArray(0);
        mSaved.erase(name);
    }

    // A buffer object of our own for the client data of array |loc| while a
    // vertex array object is bound (GLESv2Decoder::clientArray); the caller
    // names it.
    unsigned& ownBuffer(unsigned loc) { return mOwnBuffers[loc]; }
    bool hasVertexArray() const { return mVertexArray != 0; }

    // Is an array enabled whose data did not come from a buffer object?
    bool hasClientArrays() const { return (mEnabled & ~mInBuffer) != 0; }

    // The enabled arrays (a bit each) without data for |vertices| vertices
    // of |instances| instances.
    uint64_t missingArrays(uint64_t vertices, uint64_t instances = 1) const {
        uint64_t out = 0;
        for (uint64_t left = mEnabled & ~mInBuffer; left; left &= left - 1) {
            const unsigned i = __builtin_ctzll(left);
            const uint64_t d = mArrays[i].divisor;
            const uint64_t need = d ? (instances + d - 1) / d : vertices;
            if (mArrays[i].count == 0 || mArrays[i].count < need) out |= bit(i);
        }
        return out;
    }

    // How many vertices a draw with these client indices needs.
    static uint64_t verticesOf(const void* indices, size_t count, unsigned type) {
        uint32_t top = 0;
        for (size_t i = 0; i < count; i++) {
            uint32_t v = type == 0x1401 ? ((const uint8_t*)indices)[i] : 0;
            if (type == 0x1403) memcpy(&v, (const uint8_t*)indices + i * 2, 2);
            if (type == 0x1405) memcpy(&v, (const uint8_t*)indices + i * 4, 4);
            if (v > top) top = v;
        }
        return count ? (uint64_t)top + 1 : 0;
    }

    // GL ES 1: the texture unit glEnableClientState and glTexCoordPointer mean.
    unsigned clientUnit = 0;

private:
    static const int kMaxVertexAttributes = 64;

    struct Array {
        unsigned buffer;   // its buffer object, 0: client data
        size_t element;    // bytes of one vertex's value
        size_t count;      // vertices there is client data for
        unsigned divisor;  // glVertexAttribDivisor
        unsigned binding;  // where its buffer is bound: the array's own number, but for ES 3.1
    };
    struct Arrays {
        Array a[kMaxVertexAttributes];
        Arrays() { for (unsigned i = 0; i < kMaxVertexAttributes; i++) a[i] = Array{0, 0, 0, 0, i}; }
        Array& operator[](unsigned i) { return a[i]; }
        const Array& operator[](unsigned i) const { return a[i]; }
    };
    void updateInBuffer() {
        mInBuffer = 0;
        for (unsigned i = 0; i < kMaxVertexAttributes; i++) {
            if (mArrays[mArrays[i].binding].buffer) mInBuffer |= bit(i);
        }
    }
    static uint64_t bit(unsigned i) { return 1ull << i; }

    Arrays mArrays;
    uint64_t mEnabled = 0;
    uint64_t mInBuffer = 0;

    struct Saved {
        Arrays arrays;
        uint64_t enabled = 0;
        uint64_t inBuffer = 0;
    };
    std::map<unsigned, Saved> mSaved;  // vertex array objects not bound now
    unsigned mVertexArray = 0;
    std::map<unsigned, unsigned> mOwnBuffers;

    std::vector<std::string> mPointerData;
    unsigned mNumLocations = 0;
};
