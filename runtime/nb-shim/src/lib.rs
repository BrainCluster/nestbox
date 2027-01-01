//! Syscall shim present in every guest process, linked into nb-loader.
//! Specs: docs/specs/syscalls.md, paths.md, metadb.md, address-space.md.
//!
//! `align`, `bpf`, `elf`, `path` and `vfpvec` are pure logic and are unit-tested
//! on the build machine. The remaining modules issue raw syscalls and only exist on Android.
#![no_std]
// Freestanding: the optimiser must not turn loops into calls to libc
// functions (memcpy, strlen, wcslen) that do not exist here.
#![no_builtins]

pub mod align;
pub mod bpf;
pub mod cpuinfo;
pub mod elf;
pub mod path;
pub mod vfpvec;

#[cfg(target_os = "android")]
pub mod ashmem;
#[cfg(target_os = "android")]
pub mod binder;
#[cfg(target_os = "android")]
pub mod boot;
#[cfg(target_os = "android")]
pub mod brk;
#[cfg(target_os = "android")]
pub mod cgroup;
#[cfg(target_os = "android")]
pub mod dev;
#[cfg(target_os = "android")]
pub mod ebpf;
#[cfg(target_os = "android")]
pub mod exec;
#[cfg(target_os = "android")]
pub mod fbdev;
#[cfg(target_os = "android")]
pub mod fs;
#[cfg(target_os = "android")]
pub mod gfas;
#[cfg(target_os = "android")]
pub mod gfpipe;
#[cfg(target_os = "android")]
pub mod ion;
#[cfg(target_os = "android")]
pub mod loopdev;
#[cfg(target_os = "android")]
pub mod net;
#[cfg(target_os = "android")]
pub mod sys;
#[cfg(target_os = "android")]
pub mod trap;
