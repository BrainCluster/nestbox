//! Linux input events for the virtual touch screen (card N1): multitouch
//! protocol B reports, key reports, and the `struct input_event` layouts.
//! Pure functions, unit-tested on the build machine. The app's display
//! produces the same reports in Kotlin (`InputEncoder.kt`).

use nb_abi::devipc::HostEvent;
use nb_abi::devipc::input::*;

const SYN_REPORT: u16 = 0;

fn ev(ty: u16, code: u16, value: i32) -> HostEvent {
    HostEvent { ty, code, value }
}

/// A finger lands in `slot`. `first` when no other finger is down.
pub fn touch_down(slot: i32, id: i32, x: i32, y: i32, first: bool) -> Vec<HostEvent> {
    let mut v = vec![
        ev(EV_ABS, ABS_MT_SLOT, slot),
        ev(EV_ABS, ABS_MT_TRACKING_ID, id),
        ev(EV_ABS, ABS_MT_POSITION_X, x),
        ev(EV_ABS, ABS_MT_POSITION_Y, y),
        ev(EV_ABS, ABS_MT_TOUCH_MAJOR, 8),
        ev(EV_ABS, ABS_MT_PRESSURE, 128),
    ];
    if first {
        v.push(ev(EV_KEY, BTN_TOUCH, 1));
    }
    v.push(ev(EV_SYN, SYN_REPORT, 0));
    v
}

pub fn touch_move(slot: i32, x: i32, y: i32) -> Vec<HostEvent> {
    vec![
        ev(EV_ABS, ABS_MT_SLOT, slot),
        ev(EV_ABS, ABS_MT_POSITION_X, x),
        ev(EV_ABS, ABS_MT_POSITION_Y, y),
        ev(EV_SYN, SYN_REPORT, 0),
    ]
}

/// The finger in `slot` lifts. `last` when no finger stays down.
pub fn touch_up(slot: i32, last: bool) -> Vec<HostEvent> {
    let mut v = vec![
        ev(EV_ABS, ABS_MT_SLOT, slot),
        ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
    ];
    if last {
        v.push(ev(EV_KEY, BTN_TOUCH, 0));
    }
    v.push(ev(EV_SYN, SYN_REPORT, 0));
    v
}

/// A key (Linux key code) goes down or up.
pub fn key(code: u16, down: bool) -> Vec<HostEvent> {
    vec![ev(EV_KEY, code, down as i32), ev(EV_SYN, SYN_REPORT, 0)]
}

/// Encodes events as `struct input_event` of a 64-bit (`wide`) or 32-bit
/// reader, all with the timestamp `(sec, usec)`.
pub fn encode(events: &[HostEvent], wide: bool, sec: i64, usec: i64, out: &mut Vec<u8>) {
    out.clear();
    for e in events {
        if wide {
            out.extend_from_slice(&sec.to_le_bytes());
            out.extend_from_slice(&usec.to_le_bytes());
        } else {
            out.extend_from_slice(&(sec as i32).to_le_bytes());
            out.extend_from_slice(&(usec as i32).to_le_bytes());
        }
        out.extend_from_slice(&e.ty.to_le_bytes());
        out.extend_from_slice(&e.code.to_le_bytes());
        out.extend_from_slice(&e.value.to_le_bytes());
    }
}

/// The wire form of events on the `host` socket: 8 bytes each.
pub fn to_packet(events: &[HostEvent]) -> Vec<u8> {
    let mut out = Vec::with_capacity(events.len() * 8);
    for e in events {
        out.extend_from_slice(&e.ty.to_le_bytes());
        out.extend_from_slice(&e.code.to_le_bytes());
        out.extend_from_slice(&e.value.to_le_bytes());
    }
    out
}

/// Splits a packet from the host into events; trailing bytes are dropped.
pub fn decode(packet: &[u8]) -> Vec<HostEvent> {
    packet
        .as_chunks::<{ size_of::<HostEvent>() }>()
        .0
        .iter()
        .map(|c| HostEvent {
            ty: u16::from_le_bytes([c[0], c[1]]),
            code: u16::from_le_bytes([c[2], c[3]]),
            value: i32::from_le_bytes([c[4], c[5], c[6], c[7]]),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: &[HostEvent]) -> Vec<(u16, u16, i32)> {
        v.iter().map(|e| (e.ty, e.code, e.value)).collect()
    }

    #[test]
    fn a_tap_is_a_protocol_b_contact() {
        assert_eq!(
            flat(&touch_down(0, 7, 100, 200, true)),
            [
                (3, 0x2f, 0),
                (3, 0x39, 7),
                (3, 0x35, 100),
                (3, 0x36, 200),
                (3, 0x30, 8),
                (3, 0x3a, 128),
                (1, 0x14a, 1),
                (0, 0, 0)
            ]
        );
        assert_eq!(
            flat(&touch_up(0, true)),
            [(3, 0x2f, 0), (3, 0x39, -1), (1, 0x14a, 0), (0, 0, 0)]
        );
    }

    #[test]
    fn a_second_finger_does_not_touch_btn_touch() {
        let down = flat(&touch_down(1, 8, 5, 6, false));
        assert!(!down.contains(&(1, 0x14a, 1)));
        assert_eq!(down[0], (3, 0x2f, 1));
        let up = flat(&touch_up(1, false));
        assert_eq!(up, [(3, 0x2f, 1), (3, 0x39, -1), (0, 0, 0)]);
        assert_eq!(
            flat(&touch_move(1, 9, 10)),
            [(3, 0x2f, 1), (3, 0x35, 9), (3, 0x36, 10), (0, 0, 0)]
        );
    }

    #[test]
    fn keys() {
        assert_eq!(flat(&key(158, true)), [(1, 158, 1), (0, 0, 0)]);
        assert_eq!(flat(&key(158, false)), [(1, 158, 0), (0, 0, 0)]);
    }

    #[test]
    fn both_struct_layouts() {
        let events = key(172, true);
        let mut out = Vec::new();
        encode(&events, true, 5, 6, &mut out);
        assert_eq!(out.len(), 48);
        assert_eq!(&out[..8], &5i64.to_le_bytes());
        assert_eq!(&out[8..16], &6i64.to_le_bytes());
        assert_eq!(&out[16..24], &[1, 0, 172, 0, 1, 0, 0, 0]);
        encode(&events, false, 5, 6, &mut out);
        assert_eq!(out.len(), 32);
        assert_eq!(&out[..8], &[5, 0, 0, 0, 6, 0, 0, 0]);
        assert_eq!(&out[8..16], &[1, 0, 172, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn packets_round_trip() {
        let events = touch_down(2, 9, 719, 1279, true);
        let mut p = to_packet(&events);
        p.extend_from_slice(&[1, 2, 3]); // a torn tail is ignored
        assert_eq!(flat(&decode(&p)), flat(&events));
    }
}
