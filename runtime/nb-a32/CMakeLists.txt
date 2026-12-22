# nb-a32 (card Y0 spike, docs/specs/arm32-translation.md): runs a 32-bit
# ARM Linux program in a 64-bit process with Dynarmic.
#
# Configure with the NDK's toolchain for arm64-v8a, and point
# NB_DYNARMIC_DIR at a Dynarmic checkout and Boost_INCLUDE_DIR at Boost's
# headers (tools/a32.py does this).
cmake_minimum_required(VERSION 3.22)
project(nb_a32 CXX C ASM)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE OFF)

set(NB_DYNARMIC_DIR "" CACHE PATH "Dynarmic source checkout")
if (NOT EXISTS "${NB_DYNARMIC_DIR}/CMakeLists.txt")
    message(FATAL_ERROR "NB_DYNARMIC_DIR does not point at Dynarmic")
endif()

set(DYNARMIC_FRONTENDS "A32" CACHE STRING "" FORCE)
set(DYNARMIC_TESTS OFF CACHE BOOL "" FORCE)
set(DYNARMIC_USE_BUNDLED_EXTERNALS ON CACHE BOOL "" FORCE)
set(DYNARMIC_WARNINGS_AS_ERRORS OFF CACHE BOOL "" FORCE)
set(DYNARMIC_USE_PRECOMPILED_HEADERS OFF CACHE BOOL "" FORCE)
# Inlined across files: Dynarmic's IR accessors are small functions in files
# of their own, called for every instruction it translates (spec section 9.8).
add_compile_options(-flto=thin)
add_link_options(-flto=thin)
add_subdirectory(${NB_DYNARMIC_DIR} dynarmic EXCLUDE_FROM_ALL)

# The program: static, not position independent, at its own zone (spec
# section 3.7), so that a seccomp filter can allow syscalls from it alone.
add_executable(nb-a32 src/main.cpp src/memory.cpp src/elf.cpp src/filter.cpp src/signals.cpp src/thread.cpp src/syscalls.cpp src/ahead.cpp src/quirks.cpp src/no_systrace.cpp)
target_link_libraries(nb-a32 PRIVATE dynarmic)
target_compile_options(nb-a32 PRIVATE -O2 -fno-pic -Wall)
target_link_options(nb-a32 PRIVATE -static -no-pie -Wl,--image-base=0x3000000000 -Wl,--wrap=__open_2)
