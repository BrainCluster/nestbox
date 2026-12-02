cmake_minimum_required(VERSION 3.22)
project(hello32 C)

add_library(hello32 SHARED hello32.c)
target_compile_options(hello32 PRIVATE -Wall -O2)
target_link_libraries(hello32 GLESv2 log)
