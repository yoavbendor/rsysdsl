//! Packet capture from a simulation run: full wire bytes at selected ports, in time order, and
//! capturing never changes the run.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use sysml_net::capture::{
    CaptureRecord, CaptureSink, CaptureTimebase, CaptureTimes, Direction, PcapNgWriter,
};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::sim::{simulate_with_capture, CaptureRequest};
use sysml_net::spec::NetSpec;
use sysml_net::wire;

fn spec(sets: &[&str]) -> NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

const SHORT: [&str; 2] = ["sim.duration=0.3", "sim.warmup=0.1"];

#[derive(Clone, Default)]
struct Collect(Rc<RefCell<Vec<CaptureRecord>>>);

impl CaptureSink for Collect {
    fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
        self.0.borrow_mut().push(r.clone());
        Ok(())
    }
}

fn capture(globs: &[&str]) -> (serde_json::Value, Vec<String>, Vec<CaptureRecord>) {
    let sink = Collect::default();
    let req = CaptureRequest {
        ports: globs.iter().map(|s| s.to_string()).collect(),
        sink: Box::new(sink.clone()),
    };
    let (sum, _, res) = simulate_with_capture(spec(&SHORT), None, Some(req)).unwrap();
    let res = res.unwrap();
    let recs = sink.0.borrow().clone();
    assert_eq!(res.records as usize, recs.len());
    (serde_json::to_value(&sum).unwrap(), res.ports, recs)
}

/// EtherType and the offset of the payload after an optional 802.1Q tag.
fn ethertype(b: &[u8]) -> (u16, usize) {
    let t = u16::from_be_bytes([b[12], b[13]]);
    if t == 0x8100 {
        (u16::from_be_bytes([b[16], b[17]]), 18)
    } else {
        (t, 14)
    }
}

#[test]
fn capturing_does_not_change_the_run() {
    let (plain, _) = sysml_net::sim::simulate(spec(&SHORT)).unwrap();
    let (with, ports, recs) = capture(&[]);
    assert_eq!(serde_json::to_value(&plain).unwrap(), with);
    assert!(ports.len() > 10 && !recs.is_empty());
}

#[test]
fn records_are_time_ordered_with_valid_headers_and_paired_ptp_messages() {
    let (_, ports, recs) = capture(&["*.sw1.*"]);
    assert!(!ports.is_empty() && ports.iter().all(|p| p.contains(".sw1.")));
    assert!(
        recs.windows(2).all(|w| w[0].time <= w[1].time),
        "time order"
    );
    let (mut v4, mut ptp, mut dirs) = (0, 0, [0, 0]);
    // (port, source port identity, seq) of each two-step event message awaiting its follow-up.
    let mut open: HashMap<(String, Vec<u8>, u16, u8), u64> = HashMap::new();
    for r in &recs {
        assert!(ports.contains(&r.port));
        dirs[(r.direction == Direction::Egress) as usize] += 1;
        let b = r.packet.bytes();
        assert!(b.len() >= 60);
        match ethertype(b) {
            (wire::ETH_IPV4, o) => {
                v4 += 1;
                assert_eq!(wire::checksum(&b[o..o + 20], 0), 0, "IPv4 header checksum");
                let total = u16::from_be_bytes([b[o + 2], b[o + 3]]) as usize;
                assert!(o + total <= b.len());
            }
            (wire::ETH_PTP, o) => {
                ptp += 1;
                assert_eq!(&b[..6], &wire::GPTP_MAC);
                assert_eq!(o, 14, "802.1AS frames are untagged");
                let m = &b[o..];
                assert_eq!((m[0] >> 4, m[1]), (1, 0x12), "majorSdoId 1 (gPTP), PTP 2.1");
                // PTP timescale: seconds near the configured epoch (2026), never 1970.
                if matches!(m[0] & 0xf, 8 | 3 | 0xa) {
                    let mut sec = [0u8; 8];
                    sec[2..].copy_from_slice(&m[34..40]);
                    let sec = u64::from_be_bytes(sec);
                    let epoch = sysml_net::spec::DEFAULT_PTP_EPOCH_S;
                    assert!(
                        sec + 2 >= epoch && sec < epoch + 2,
                        "timestamp seconds {sec}"
                    );
                }
                let (kind, seq) = (m[0] & 0xf, u16::from_be_bytes([m[30], m[31]]));
                let len = u16::from_be_bytes([m[2], m[3]]) as usize;
                assert_eq!(len, [44, 0, 54, 54, 0, 0, 0, 0, 76, 0, 54][kind as usize]);
                let key = |k| (r.port.clone(), m[20..30].to_vec(), seq, k);
                match kind {
                    0 | 3 => {
                        open.insert(key(kind), r.time.0);
                    }
                    8 | 0xa => {
                        let t0 = open.remove(&key(if kind == 8 { 0 } else { 3 }));
                        assert!(
                            t0.is_some_and(|t| t <= r.time.0),
                            "{kind:#x} without its event"
                        );
                    }
                    _ => {}
                }
            }
            (wire::ETH_IPV6, _) => {}
            (t, _) => panic!("unexpected EtherType {t:#06x}"),
        }
    }
    assert!(
        v4 > 100 && ptp > 10 && dirs[0] > 0 && dirs[1] > 0,
        "{v4} {ptp} {dirs:?}"
    );
}

#[test]
fn fragmented_datagrams_reassemble_with_a_valid_udp_checksum() {
    let (_, _, recs) = capture(&["*.sw1.*"]);
    // One direction at one port sees every fragment of a datagram exactly once.
    type Key = (String, bool, [u8; 8], u16);
    let mut parts: HashMap<Key, Vec<(usize, bool, Vec<u8>)>> = HashMap::new();
    for r in &recs {
        let b = r.packet.bytes();
        let (t, o) = ethertype(b);
        if t != wire::ETH_IPV4 {
            continue;
        }
        let ip = &b[o..];
        let total = u16::from_be_bytes([ip[2], ip[3]]) as usize;
        let ff = u16::from_be_bytes([ip[6], ip[7]]);
        let key = (
            r.port.clone(),
            r.direction == Direction::Egress,
            ip[12..20].try_into().unwrap(),
            u16::from_be_bytes([ip[4], ip[5]]),
        );
        parts.entry(key).or_default().push((
            (ff & 0x1fff) as usize * 8,
            ff & 0x2000 != 0,
            ip[20..total].to_vec(),
        ));
    }
    let mut checked = 0;
    for ((_, _, addrs, _), mut p) in parts {
        p.sort_by_key(|x| x.0);
        if p[0].0 != 0 || p.last().unwrap().1 {
            continue; // cut by the capture window
        }
        let udp: Vec<u8> = p.iter().flat_map(|x| x.2.clone()).collect();
        assert_eq!(u16::from_be_bytes([udp[4], udp[5]]) as usize, udp.len());
        let mut pseudo: u32 = 17 + udp.len() as u32;
        for c in addrs.chunks(2) {
            pseudo += u32::from(c[0]) << 8 | u32::from(c[1]);
        }
        assert_eq!(wire::checksum(&udp, pseudo), 0, "UDP checksum");
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn pcapng_file_has_an_interface_per_port_and_every_record() {
    let w = PcapNgWriter::new(Vec::new()).unwrap();
    struct Shared(Rc<RefCell<Option<PcapNgWriter<Vec<u8>>>>>);
    impl CaptureSink for Shared {
        fn record(&mut self, r: &CaptureRecord) -> std::io::Result<()> {
            self.0.borrow_mut().as_mut().unwrap().record(r)
        }
    }
    let cell = Rc::new(RefCell::new(Some(w)));
    let req = CaptureRequest {
        ports: vec!["*.sw1.*".into()],
        sink: Box::new(Shared(cell.clone())),
    };
    let (_, _, res) = simulate_with_capture(spec(&SHORT), None, Some(req)).unwrap();
    let bytes = cell.borrow_mut().take().unwrap().finish().unwrap();
    // Walk the blocks: 1 = interface description, 6 = enhanced packet.
    let (mut at, mut idb, mut epb) = (0, 0, 0);
    while at < bytes.len() {
        let kind = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        idb += (kind == 1) as usize;
        epb += (kind == 6) as u64;
        at += len;
    }
    // An interface is described when its port first carries a frame (unconnected ports never do).
    let res = res.unwrap();
    assert!(
        idb > 0 && idb <= res.ports.len(),
        "{idb} of {}",
        res.ports.len()
    );
    assert_eq!(epb, res.records);
}

#[test]
fn a_glob_that_matches_no_port_is_an_error() {
    let req = CaptureRequest {
        ports: vec!["no.such.port".into()],
        sink: Box::new(Collect::default()),
    };
    let err = simulate_with_capture(spec(&SHORT), None, Some(req))
        .err()
        .unwrap();
    assert!(err.contains("no port matches"), "{err}");
}

/// The times beside each record of a run, as a sink that writes `base` gets them.
struct Times(Rc<RefCell<Vec<(u64, CaptureTimes)>>>, bool);

impl CaptureSink for Times {
    fn record(&mut self, _: &CaptureRecord) -> std::io::Result<()> {
        unreachable!("the run gives the times")
    }
    fn wants_host_time(&self) -> bool {
        self.1
    }
    fn record_with_times(&mut self, r: &CaptureRecord, t: CaptureTimes) -> std::io::Result<()> {
        self.0.borrow_mut().push((r.time.0, t));
        Ok(())
    }
}

/// The computer's time would make two equal runs differ, so it is only read when it is wanted.
#[test]
fn a_record_has_the_time_of_its_port_and_on_request_that_of_the_computer() {
    let times = |host: bool| {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let req = CaptureRequest {
            ports: vec!["*.sw1.*".into()],
            sink: Box::new(Times(seen.clone(), host)),
        };
        simulate_with_capture(spec(&SHORT), None, Some(req)).unwrap();
        seen.take()
    };
    let spec = spec(&SHORT);
    let epoch = spec.gptp.ptp_epoch_s * 1_000_000_000;
    let seen = times(false);
    assert!(!seen.is_empty());
    for (at, t) in &seen {
        let (domain, tai) = t.port_tai.unwrap();
        assert_eq!(domain, spec.gptp.profile.domain_number);
        // The clock of the port, which is some microseconds off at most.
        assert!((epoch + at).abs_diff(tai) < 1_000_000, "{at} {tai}");
        assert_eq!(t.host_utc_ns, None);
    }
    assert!(seen
        .iter()
        .any(|(at, t)| t.port_tai.unwrap().1 != epoch + at));
    let year_2020 = 1_577_836_800_000_000_000;
    let host = times(true);
    assert_eq!(host.len(), seen.len());
    assert!(host.iter().all(|(_, t)| t.host_utc_ns.unwrap() > year_2020));
    let wants = |base| {
        PcapNgWriter::with_timebase(Vec::new(), base)
            .unwrap()
            .wants_host_time()
    };
    assert!(wants(CaptureTimebase::Host));
    assert!(!wants(CaptureTimebase::Elapsed) && !wants(CaptureTimebase::Port));
}

#[test]
fn a_clock_that_a_port_does_not_have_is_an_error() {
    let mut writer = PcapNgWriter::with_timebase(Vec::new(), CaptureTimebase::Port).unwrap();
    let (_, _, records) = capture(&["*.sw1.*"]);
    let e = writer.record(&records[0]).unwrap_err().to_string();
    let expected = format!("requested capture clock unavailable on {}", records[0].port);
    assert_eq!(e, expected);
}
