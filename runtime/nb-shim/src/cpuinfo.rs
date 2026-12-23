//! `/proc/cpuinfo` for 32-bit guest programs: an ARMv7 processor's.
//!
//! A 64-bit kernel shows a 32-bit process its features under their 32-bit
//! names, but still an "ARMv8 Processor ... (v8l)" of architecture 8, and
//! not the "Processor" line that 32-bit kernels had. Programs from before
//! 64-bit phones look for "(v7" in that line and otherwise take the
//! processor for an ARMv4: the Mono in old Unity games then generates code
//! that its own limits do not allow for ("wrong maximal instruction length
//! of instruction r4const") and aborts.

/// The line that 32-bit kernels print first.
pub const FIRST: &[u8] = b"Processor\t: ARMv7 Processor rev 1 (v7l)\n";

/// Makes the kernel's text an ARMv7 processor's, in place.
pub fn to_armv7(text: &mut [u8]) {
    for (from, to) in [
        (b"ARMv8 " as &[u8], b"ARMv7 " as &[u8]),
        (b"(v8l)", b"(v7l)"),
        (b"CPU architecture: 8", b"CPU architecture: 7"),
    ] {
        let mut i = 0;
        while i + from.len() <= text.len() {
            if &text[i..i + from.len()] == from {
                text[i..i + to.len()].copy_from_slice(to);
                i += to.len();
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_armv8_block_becomes_armv7() {
        let mut t = *b"processor\t: 0\nmodel name\t: ARMv8 Processor rev 0 (v8l)\n\
            Features\t: half thumb vfp neon\nCPU implementer\t: 0x41\nCPU architecture: 8\n\
            CPU part\t: 0xd0d\n";
        to_armv7(&mut t);
        assert_eq!(
            &t[..],
            b"processor\t: 0\nmodel name\t: ARMv7 Processor rev 0 (v7l)\n\
            Features\t: half thumb vfp neon\nCPU implementer\t: 0x41\nCPU architecture: 7\n\
            CPU part\t: 0xd0d\n"
        );
    }

    #[test]
    fn short_text_is_left_alone() {
        let mut t = *b"ARM";
        to_armv7(&mut t);
        assert_eq!(&t, b"ARM");
    }
}
