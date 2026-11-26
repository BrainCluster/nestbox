//! Helpers for on-device test programs. Output follows TAP so that
//! `tools/nb.py test` can parse it.

use std::sync::atomic::{AtomicU32, Ordering};

static COUNT: AtomicU32 = AtomicU32::new(0);
static FAILED: AtomicU32 = AtomicU32::new(0);

/// Report one test point.
pub fn check(ok: bool, name: &str) {
    let n = COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    if ok {
        println!("ok {n} - {name}");
    } else {
        FAILED.fetch_add(1, Ordering::SeqCst);
        println!("not ok {n} - {name}");
    }
}

/// Report an observation that is neither a pass nor a failure. Spikes use this
/// to record what the platform allows.
pub fn fact(name: &str, value: &str) {
    println!("# FACT {name} = {value}");
}

/// Print a diagnostic line.
pub fn note(msg: &str) {
    println!("# {msg}");
}

/// Print the plan line and exit with 0 if every point passed.
pub fn finish() -> ! {
    println!("1..{}", COUNT.load(Ordering::SeqCst));
    std::process::exit(if FAILED.load(Ordering::SeqCst) == 0 {
        0
    } else {
        1
    })
}

/// "ok" or "FAIL <os error>" for a libc-style return value. Must be called
/// immediately after the libc call so errno is still valid.
pub fn describe(ret: i64) -> String {
    if ret >= 0 {
        "ok".to_string()
    } else {
        format!("FAIL {}", std::io::Error::last_os_error())
    }
}
