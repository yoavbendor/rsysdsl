//! A frame that was edited is the frame that would have been built with the new values: every
//! field in its place, every checksum right, and nothing else changed.

use sysml_net::net::packet::Packet;
use sysml_net::net::{Ip, PacketEdit};
use sysml_net::wire;

/// A frame, by its fields.
#[derive(Clone)]
struct Built {
    dst: [u8; 6],
    src: [u8; 6],
    /// PCP, DEI and VLAN.
    tag: Option<(u16, u16, u16)>,
    from: Vec<u8>,
    to: Vec<u8>,
    dscp: u16,
    /// IPv4 options, or an IPv6 fragment header.
    more_header: bool,
    protocol: u8,
    ports: [u16; 2],
    body: Vec<u8>,
    /// Bytes of the datagram that are in its next fragment.
    rest: Vec<u8>,
    padding: Vec<u8>,
}

fn sum_of(b: &[u8]) -> u32 {
    let word = |c: &[u8]| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0));
    b.chunks(2).map(word).sum()
}

impl Built {
    fn new(v4: bool) -> Self {
        let address = |last: u8| match v4 {
            true => vec![10, 0, 0, last],
            false => [&[0xfd, 0, 0, 7][..], &[0; 11], &[last]].concat(),
        };
        Self {
            dst: [2, 0, 0, 0, 0, 1],
            src: [2, 0, 0, 0, 0, 2],
            tag: None,
            from: address(1),
            to: address(2),
            dscp: 0b10_1011,
            more_header: false,
            protocol: 17,
            ports: [5000, 6000],
            body: (0..60).collect(),
            rest: Vec::new(),
            padding: Vec::new(),
        }
    }

    fn v4(&self) -> bool {
        self.from.len() == 4
    }

    /// The UDP or TCP datagram with its checksum.
    fn datagram(&self) -> Vec<u8> {
        let udp = self.protocol == 17;
        let mut d = self.ports.map(u16::to_be_bytes).concat();
        if udp {
            let length = 8 + self.body.len() + self.rest.len();
            d.extend((length as u16).to_be_bytes());
            d.extend([0, 0]);
        } else {
            d.extend([0, 0, 0, 9, 0, 0, 0, 5, 0x50, 0x10, 1, 0, 0, 0, 0, 0]);
        }
        d.extend(self.body.iter().chain(&self.rest));
        let addresses = sum_of(&self.from) + sum_of(&self.to);
        let sum = wire::checksum(&d, addresses + u32::from(self.protocol) + d.len() as u32);
        let sum = if udp && sum == 0 { 0xffff } else { sum };
        let at = if udp { 6 } else { 16 };
        d[at..at + 2].copy_from_slice(&sum.to_be_bytes());
        d.truncate(d.len() - self.rest.len());
        d
    }

    fn bytes(&self) -> Vec<u8> {
        let d = self.datagram();
        let mut b = [self.dst, self.src].concat();
        if let Some((pcp, dei, vid)) = self.tag {
            b.extend([0x81, 0]);
            b.extend((pcp << 13 | dei << 12 | vid).to_be_bytes());
        }
        let fragment = !self.rest.is_empty();
        if self.v4() {
            b.extend([8, 0]);
            let options: &[u8] = if self.more_header { &[1, 1, 1, 0] } else { &[] };
            let length = (20 + options.len() + d.len()) as u16;
            // ECN 2, and a flag in front of the fragment's place.
            let mut ip = vec![0x45 + options.len() as u8 / 4, (self.dscp << 2) as u8 | 2];
            ip.extend(length.to_be_bytes());
            ip.extend([
                0,
                1,
                if fragment { 0x20 } else { 0 },
                0,
                64,
                self.protocol,
                0,
                0,
            ]);
            ip.extend([&self.from, &self.to, options].map(<[u8]>::to_vec).concat());
            let sum = wire::checksum(&ip, 0);
            ip[10..12].copy_from_slice(&sum.to_be_bytes());
            b.extend(ip);
        } else {
            b.extend([0x86, 0xdd]);
            let first = 6 << 28 | u32::from(self.dscp) << 22 | 2 << 20 | 0x1_2345;
            b.extend(first.to_be_bytes());
            let extra: &[u8] = match self.more_header {
                true => &[self.protocol, 0, 0, u8::from(fragment), 0, 0, 0, 9],
                false => &[],
            };
            b.extend(((extra.len() + d.len()) as u16).to_be_bytes());
            b.extend([if self.more_header { 44 } else { self.protocol }, 64]);
            b.extend([&self.from, &self.to, extra].map(<[u8]>::to_vec).concat());
        }
        [&b[..], &d, &self.padding].concat()
    }
}

/// Frames of every make: IPv4 and IPv6, with and without a tag and more header, UDP and TCP, whole
/// and the first of two fragments, of even and odd length.
fn every_frame() -> Vec<Built> {
    let mut all = Vec::new();
    for i in 0..64_u8 {
        let bit = |n: u8| i >> n & 1 == 1;
        let mut f = Built::new(bit(0));
        f.tag = bit(1).then_some((3, 1, 100));
        f.more_header = bit(2);
        f.protocol = if bit(3) { 6 } else { 17 };
        if bit(4) && (f.v4() || f.more_header) {
            f.rest = (100..150).collect();
        } else if bit(5) {
            f.body.truncate(3);
            f.padding = vec![0xaa; 40];
        }
        all.push(f);
    }
    all
}

/// `f` with the edit, however much of it is in the window.
fn edited(f: &Built, edit: &PacketEdit) -> Vec<Vec<u8>> {
    let windows = [0, 77, 1500].map(|depth| Packet::from_external(f.bytes(), depth));
    let whole = Packet::whole(f.bytes());
    let all = windows.into_iter().chain([whole]);
    all.map(|mut packet| {
        assert!(packet.edit(edit, 5), "{edit:?}");
        assert_eq!(packet.bytes().len(), packet.wire_len());
        packet.bytes()
    })
    .collect()
}

#[test]
fn an_edited_frame_is_the_one_with_the_new_value() {
    for f in every_frame() {
        let same = |edit: PacketEdit, change: &dyn Fn(&mut Built)| {
            let mut wanted = f.clone();
            change(&mut wanted);
            for got in edited(&f, &edit) {
                assert_eq!(got, wanted.bytes(), "{edit:?} of {:x?}", f.bytes());
            }
        };
        let mac = [2, 9, 8, 7, 6, 5];
        same(PacketEdit::DstMac(mac), &|f| f.dst = mac);
        same(PacketEdit::SrcMac(mac), &|f| f.src = mac);
        same(PacketEdit::Dscp(0b01_0110), &|f| f.dscp = 0b01_0110);
        same(PacketEdit::SrcPort(0xfedc), &|f| f.ports[0] = 0xfedc);
        same(PacketEdit::DstPort(80), &|f| f.ports[1] = 80);
        let (text, bytes) = match f.v4() {
            true => ("192.168.3.4", vec![192, 168, 3, 4]),
            false => (
                "fe80:102:304:506:708:90a:b0c:d0e",
                vec![0xfe, 0x80, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
            ),
        };
        let ip = || Ip(text.parse().unwrap());
        same(PacketEdit::SrcIp(ip()), &|f| f.from = bytes.clone());
        same(PacketEdit::DstIp(ip()), &|f| f.to = bytes.clone());
        match f.tag {
            // The rest of the tag stays; a new one has the priority of the frame.
            Some((pcp, dei, vid)) => {
                same(PacketEdit::Vlan(4094), &|f| f.tag = Some((pcp, dei, 4094)));
                same(PacketEdit::Pcp(6), &|f| f.tag = Some((6, dei, vid)));
                same(PacketEdit::Untag, &|f| f.tag = None);
            }
            None => same(PacketEdit::Vlan(4094), &|f| f.tag = Some((5, 0, 4094))),
        }
    }
}

/// Padding is no part of the datagram, also not the byte that follows one of odd length.
#[test]
fn a_change_of_the_padding_leaves_the_checksum_alone() {
    for f in every_frame().into_iter().filter(|f| !f.padding.is_empty()) {
        for at in 0..3 {
            let edit = PacketEdit::Bytes {
                offset: (f.bytes().len() - 40 + at) as u16,
                value: vec![0x55],
                mask: vec![0xff],
            };
            let mut wanted = f.clone();
            wanted.padding[at] = 0x55;
            let mut packet = Packet::whole(f.bytes());
            assert!(packet.edit(&edit, 0));
            assert_eq!(packet.bytes(), wanted.bytes(), "{at} of {:x?}", f.bytes());
        }
        // The last byte of the datagram is, and it is the first half of a word.
        let mut wanted = f.clone();
        *wanted.body.last_mut().unwrap() = 0x55;
        let mut packet = Packet::whole(f.bytes());
        let edit = PacketEdit::Bytes {
            offset: (f.bytes().len() - 41) as u16,
            value: vec![0x55],
            mask: vec![0xff],
        };
        assert!(packet.edit(&edit, 0));
        assert_eq!(packet.bytes(), wanted.bytes());
    }
}

/// For TCP a checksum of zero is one as any other.
#[test]
fn a_tcp_checksum_can_become_zero() {
    let mut f = Built::new(true);
    f.protocol = 6;
    f.ports[1] = 0;
    let sum = |f: &Built| u16::from_be_bytes(f.datagram()[16..18].try_into().unwrap());
    let port = sum(&f);
    f.ports[1] = 1;
    let b = &edited(&f, &PacketEdit::DstPort(port))[0];
    assert_eq!(b[50..52], [0, 0]);
}

/// The later fragments of an IPv6 datagram have no ports either.
#[test]
fn a_later_ipv6_fragment_has_no_ports() {
    let mut f = Built::new(false);
    f.more_header = true;
    let mut b = f.bytes();
    // Its place in the datagram: 8 bytes in.
    b[14 + 43] = 8;
    let mut packet = Packet::whole(b.clone());
    assert!(!packet.edit(&PacketEdit::DstPort(80), 0));
    assert_eq!(packet.bytes(), b);
}

/// What was cut off or makes no sense is no reason to stop, nor to write anywhere else.
#[test]
fn frames_that_are_cut_off_are_left_alone() {
    let ip = |v4: bool| Ip(if v4 { "1.2.3.4" } else { "::9" }.parse().unwrap());
    for f in every_frame().into_iter().step_by(3) {
        for length in 0..f.bytes().len() {
            let b = f.bytes()[..length].to_vec();
            let edits = [
                PacketEdit::Vlan(7),
                PacketEdit::Pcp(1),
                PacketEdit::Untag,
                PacketEdit::Dscp(1),
                PacketEdit::DstPort(80),
                PacketEdit::SrcIp(ip(f.v4())),
                PacketEdit::DstMac([9; 6]),
            ];
            for edit in edits {
                let mut packet = Packet::whole(b.clone());
                if !packet.edit(&edit, 0) {
                    assert_eq!(packet.bytes(), b, "{edit:?}");
                }
            }
        }
    }
    // An IPv4 header that says it is shorter than one can be, or longer than the frame.
    for size in [0x44, 0x4f] {
        let mut b = Built::new(true).bytes();
        b[14] = size;
        b.truncate(14 + 40);
        let mut packet = Packet::whole(b.clone());
        assert!(packet.edit(&PacketEdit::Dscp(1), 0));
        assert_eq!(packet.bytes()[24..26], b[24..26]);
    }
}

/// How long a frame must be for its tag to be changed, taken off or put on.
#[test]
fn the_shortest_frames_with_a_tag() {
    let tagged = |length: usize| {
        let mut b = vec![0; length];
        b[12..14].copy_from_slice(&[0x81, 0]);
        Packet::whole(b)
    };
    let works = |packet: Packet, change: fn(&mut Packet) -> bool| change(&mut packet.clone());
    let at_least = |least: usize, change: fn(&mut Packet) -> bool| {
        for length in 14..24 {
            assert_eq!(works(tagged(length), change), length >= least, "{length}");
        }
    };
    at_least(16, |p| p.set_pcp(1));
    at_least(18, |p| p.set_vlan_id(1));
    at_least(18, Packet::remove_vlan);
    assert!(!works(tagged(60), |p| p.set_vlan_id(4095)));

    let untagged = |length: usize| Packet::whole(vec![0; length]);
    assert!(!works(untagged(13), |p| p.insert_vlan(1, 1)));
    assert!(works(untagged(14), |p| p.insert_vlan(1, 1)));
    assert!(works(untagged(60), |p| p.insert_vlan(0, 7)));
    assert!(!works(untagged(60), |p| p.insert_vlan(4095, 1)));
    assert!(!works(untagged(60), |p| p.insert_vlan(1, 8)));
    assert!(!works(untagged(60), |p| p.set_vlan_id(1)));
    assert!(!works(tagged(60), |p| p.insert_vlan(1, 1)));
    // A second tag stays with the first.
    let mut two = tagged(60).bytes();
    two[16..18].copy_from_slice(&[0x81, 0]);
    assert!(!works(Packet::whole(two), Packet::remove_vlan));
    let mut service = vec![0; 60];
    service[12..14].copy_from_slice(&[0x88, 0xa8]);
    assert!(!works(Packet::whole(service), |p| p.insert_vlan(1, 1)));

    // Without its tag, a frame is filled up to the shortest that Ethernet allows.
    for (length, after) in [(60, 60), (63, 60), (64, 60), (65, 61)] {
        let mut packet = tagged(length);
        assert!(packet.remove_vlan());
        assert_eq!((packet.window().len(), packet.wire_len()), (after, after));
    }
}

/// The last byte that a switch looks at can be changed, the next one cannot.
#[test]
fn bytes_are_changed_up_to_the_end_of_the_window() {
    let one = |offset: u16| {
        let edit = PacketEdit::Bytes {
            offset,
            value: vec![0xff],
            mask: vec![0x0f],
        };
        let mut packet = Packet::from_external(vec![0x30; 200], 100);
        packet
            .edit(&edit, 0)
            .then(|| packet.bytes()[offset as usize])
    };
    assert_eq!(one(99), Some(0x3f));
    assert_eq!(one(100), None);
}

/// A switch keeps the headers of a frame, all of them and no more, however few bytes its rules read.
#[test]
fn the_window_holds_the_headers() {
    for f in every_frame() {
        let eth = if f.tag.is_some() { 18 } else { 14 };
        let ip = match (f.v4(), f.more_header) {
            (true, false) => 20,
            (true, true) => 24,
            (false, false) => 40,
            (false, true) => 48,
        };
        let l4 = if f.protocol == 17 { 8 } else { 20 };
        let b = f.bytes();
        let window = |length: usize| {
            let packet = Packet::from_external(b[..length].to_vec(), 0);
            assert_eq!(packet.bytes(), b[..length]);
            packet.window().len()
        };
        assert_eq!(window(b.len()), eth + ip + l4, "{b:x?}");
        // Of a frame that is cut off, what is there. It has ports if it has the first 8 bytes of
        // their header.
        for length in 0..b.len() {
            let mut packet = Packet::whole(b[..length].to_vec());
            let changed = packet.edit(&PacketEdit::DstPort(80), 0);
            assert_eq!(changed, length >= eth + ip + 8, "{length}");
            assert!(window(length) <= eth + ip + l4);
            if length <= 14 {
                assert_eq!(window(length), length);
            }
        }
    }
}
