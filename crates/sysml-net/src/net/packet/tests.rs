//! The header window, and the changes of a frame that only the simulator makes.

use super::*;

#[test]
fn headroom_overflow_falls_back_to_heap_preserving_shared_payload() {
    let mut raw = vec![0u8; 1540];
    raw[0..6].copy_from_slice(&[0x01, 0x00, 0x5e, 1, 2, 3]);
    raw[6..12].copy_from_slice(&[0x02, 0, 0, 0, 0, 1]);
    raw[12..14].copy_from_slice(&[0x08, 0x00]);
    for (i, b) in raw[14..].iter_mut().enumerate() {
        *b = i as u8;
    }
    let pool = BufferPool::new(4);
    let mut buf = pool.acquire(raw.len());
    buf.extend_from_slice(&raw);
    let shared = pool.wrap(buf);
    let mut pkt = Packet::from_shared(Arc::clone(&shared), 0..raw.len(), DEFAULT_WINDOW).unwrap();
    assert!(matches!(pkt.window, Window::Inline { .. }));
    // Grow by 5 * 4 = 20 B (> HEADROOM = 16 B) to force Inline -> Heap fallback.
    for tag in 1u16..=5 {
        pkt.window.splice_at_12(0, &[0x81, 0x00, 0x00, tag as u8]);
        pkt.wire_len += 4;
        assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
    }
    assert!(matches!(pkt.window, Window::Heap { .. }));
    assert_eq!(pkt.wire_len(), raw.len() + 20);
    let out = pkt.bytes();
    assert_eq!(&out[0..12], &raw[0..12]);
    assert_eq!(&out[32..], &raw[12..]);
    // Trigger a second Heap overflow (> HEADROOM again) and verify it re-allocates cleanly.
    for tag in 6u16..=10 {
        pkt.window.splice_at_12(0, &[0x81, 0x00, 0x00, tag as u8]);
        pkt.wire_len += 4;
        assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
    }
    assert_eq!(pkt.wire_len(), raw.len() + 40);
    let out2 = pkt.bytes();
    assert_eq!(&out2[52..], &raw[12..]);
    drop((pkt, shared));
    assert_eq!(pool.stats().recycled, 1);
}

/// What `splice_at_12` and `pad_tail_zeros` do, on plain bytes.
#[test]
fn a_window_changes_like_plain_bytes() {
    for len in [14, 22, 60, 110, 127, 128, 129, 300] {
        let bytes: Vec<u8> = (0..len).map(|i| (i % 250) as u8 + 1).collect();
        for of in [Window::from_vec, |b: Vec<u8>| Window::from_slice(&b)] {
            let (mut window, mut plain) = (of(bytes.clone()), bytes.clone());
            // In and out, over the headroom several times, and padded in between.
            for step in 0..60usize {
                let insert: Vec<u8> = (0..[4, 8, 4, 0][step % 4]).map(|i| 200 + i).collect();
                let remove = [0, 4, 4, 2, 8, 0, 8][step % 7].min(plain.len() - 12);
                window.splice_at_12(remove, &insert);
                plain.splice(12..12 + remove, insert);
                assert_eq!(*window, plain[..], "{len}, step {step}");
                if step % 9 == 8 {
                    let to = plain.len() + step % 5;
                    window.pad_tail_zeros(to);
                    window.pad_tail_zeros(to - 1);
                    plain.resize(to, 0);
                    assert_eq!(*window, plain[..], "{len}, step {step}, padded");
                }
            }
        }
    }
}

#[test]
fn padding_covers_what_was_there_before() {
    for len in [100, 200] {
        let mut window = Window::from_vec(vec![7; len]);
        // 20 bytes are taken out in front, and the end is cut off.
        window.splice_at_12(20, &[]);
        match &mut window {
            Window::Inline { len, .. } => *len -= 10,
            Window::Heap { len, .. } => *len -= 10,
        }
        for to in [len - 25, len - 15, len + 100] {
            window.pad_tail_zeros(to);
            let mut want = vec![7; len - 30];
            want.resize(to, 0);
            assert_eq!(*window, want[..], "{len} to {to}");
        }
    }
}

/// Four tags of four bytes go in without a new buffer.
#[test]
fn the_headroom_is_used_up_to_its_last_byte() {
    let mut window = Window::from_slice(&[1; 60]);
    for _ in 0..4 {
        window.splice_at_12(0, &[2; 4]);
        assert!(matches!(window, Window::Inline { .. }));
    }
    assert_eq!(window.start(), 0);
    window.splice_at_12(0, &[2; 4]);
    assert!(matches!(window, Window::Heap { .. }));
}

/// An Ethernet frame of `len` bytes with this EtherType.
fn frame(ethertype: u16, len: usize) -> Vec<u8> {
    let mut bytes: Vec<u8> = (1..=len as u8).collect();
    bytes[12..14].copy_from_slice(&ethertype.to_be_bytes());
    bytes
}

#[test]
fn a_service_tag_goes_around_ordinary_frames_only() {
    for (ethertype, vid, goes) in [
        (0x0800, 300, true),
        (0x0800, 1, true),
        (0x0800, 4094, true),
        (0x0800, 0, false),
        (0x0800, 4095, false),
        (0x88a8, 300, false),
        (0x9100, 300, false),
        (0, 300, false),
    ] {
        for len in [14, 60] {
            let bytes = frame(ethertype, len);
            let tagged = Packet::whole(bytes.clone()).with_service_tag(vid);
            let want = goes.then(|| {
                let [hi, lo] = vid.to_be_bytes();
                let mut want = bytes.clone();
                want.splice(12..12, [0x88, 0xa8, hi, lo]);
                want
            });
            let got = tagged.map(|p| p.bytes());
            assert_eq!(got, want, "{ethertype:04x} {vid} {len}");
        }
    }
    // Not around a second tag, and not where the header is cut off.
    let mut twice = frame(0x8100, 60);
    twice[16..18].copy_from_slice(&[0x81, 0]);
    assert!(Packet::whole(twice).with_service_tag(300).is_none());
    assert!(Packet::whole(vec![1; 13]).with_service_tag(300).is_none());
}

const PREFIX: [u8; 6] = [0x88, 0xb5, 0xaa, 0xbb, 0xcc, 0xdd];

#[test]
fn a_mirror_envelope_takes_the_place_of_the_tag() {
    for len in [14, 60] {
        let bytes = frame(0x0800, len);
        let mut packet = Packet::whole(bytes.clone());
        assert!(packet.wrap_mirror_envelope(PREFIX));
        let mut want = bytes;
        want.splice(12..12, [&PREFIX[..], &[0, 0]].concat());
        assert_eq!((packet.bytes(), packet.wire_len()), (want.clone(), len + 8));
    }
    let tagged = |tci: [u8; 2]| {
        let mut bytes = frame(0x8100, 60);
        bytes[14..18].copy_from_slice(&[tci[0], tci[1], 8, 0]);
        bytes
    };
    let mut packet = Packet::whole(tagged([0x60, 7]));
    assert!(packet.wrap_mirror_envelope(PREFIX));
    assert_eq!(packet.wire_len(), 64);
    assert_eq!(
        packet.bytes()[12..22],
        [&PREFIX[..], &[0x60, 7, 8, 0]].concat()
    );

    // A tag of priority only has no VLAN to restore; other tags are not understood.
    let mut other = tagged([0x60, 7]);
    other[16..18].copy_from_slice(&[0x81, 0]);
    for refused in [
        tagged([0x60, 0]),
        other,
        frame(0x88a8, 60),
        frame(0x9100, 60),
        vec![1; 13],
    ] {
        let mut packet = Packet::whole(refused.clone());
        assert!(!packet.wrap_mirror_envelope(PREFIX), "{refused:x?}");
        assert_eq!(packet.bytes(), refused);
    }
}

#[test]
fn what_was_in_an_envelope_comes_out_again() {
    let enveloped = |tci: [u8; 2], len: usize| {
        let mut bytes = frame(0, len);
        bytes[12..18].copy_from_slice(&PREFIX);
        bytes[18..20].copy_from_slice(&tci);
        bytes[20..22].copy_from_slice(&[8, 0]);
        bytes
    };
    for (tci, tag) in [
        ([0x60, 7], &[0x81, 0, 0x60, 7][..]),
        ([0, 1], &[0x81, 0, 0, 1]),
        ([0x6f, 0], &[0x81, 0, 0x6f, 0]),
        // A priority without a VLAN is no tag.
        ([0x60, 0], &[]),
        ([0, 0], &[]),
    ] {
        for len in [22, 64, 68, 100] {
            let bytes = enveloped(tci, len);
            let mut packet = Packet::whole(bytes.clone());
            let key = packet.unwrap_mirror_envelope(PREFIX).unwrap();
            assert_eq!(key, [&bytes[..12], &bytes[16..]].concat());
            let mut want = [&bytes[..12], tag, &bytes[20..]].concat();
            want.resize(want.len().max(60), 0);
            assert_eq!(packet.window(), want, "{tci:x?} {len}");
            assert_eq!((packet.wire_len(), packet.bytes()), (want.len(), want));
        }
    }
    let mut other = enveloped([0, 1], 60);
    other[17] ^= 1;
    for refused in [other, enveloped([0, 1], 60)[..21].to_vec()] {
        let mut packet = Packet::whole(refused.clone());
        assert_eq!(packet.unwrap_mirror_envelope(PREFIX), None);
        assert_eq!(packet.bytes(), refused);
    }
}

/// Where the bytes are in the buffer, and in which kind of buffer, makes no difference.
#[test]
fn windows_are_equal_if_their_bytes_are() {
    let window = Window::from_slice(&[1; 60]);
    let mut moved = Window::from_slice(&[1; 64]);
    moved.splice_at_12(4, &[]);
    let mut heap = window.clone();
    heap.move_to_heap();
    assert!(window == moved && window == heap);
    heap[59] = 2;
    assert!(window != heap && window != Window::from_slice(&[1; 59]));
}
