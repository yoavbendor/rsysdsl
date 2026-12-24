//! Blocks of the PCAPNG capture format, read and written. The one place that knows their bytes: used by
//! the capture writer, by the traffic feed and by `net-serve`.
//!
//! Format: <https://www.ietf.org/archive/id/draft-ietf-opsawg-pcapng-06.html>

use std::io::{Error, ErrorKind, Result as IoResult, Write};

pub const SECTION: u32 = 0x0A0D_0D0A;
pub const INTERFACE: u32 = 1;
pub const SIMPLE_PACKET: u32 = 3;
pub const PACKET: u32 = 6;
pub const LINKTYPE_ETHERNET: u16 = 1;

const MAGIC: u32 = 0x1A2B_3C4D;
/// A longer block is damage, not data: nobody should wait for the rest of it.
const MAX_BLOCK_BYTES: usize = 64 * 1024 * 1024;

const OPTION_END: u16 = 0;
const OPTION_COMMENT: u16 = 1;
const IF_NAME: u16 = 2;
const IF_TSRESOL: u16 = 9;
const IF_TSOFFSET: u16 = 14;

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

/// The bytes of one number at `at`, in the order of the section. The caller has checked the length.
fn number<const N: usize>(bytes: &[u8], at: usize, little_endian: bool) -> [u8; N] {
    let mut n: [u8; N] = bytes[at..at + N].try_into().unwrap();
    if !little_endian {
        n.reverse();
    }
    n
}

fn u16_at(bytes: &[u8], at: usize, little_endian: bool) -> u16 {
    u16::from_le_bytes(number(bytes, at, little_endian))
}

fn u32_at(bytes: &[u8], at: usize, little_endian: bool) -> u32 {
    u32::from_le_bytes(number(bytes, at, little_endian))
}

/// One block, without its type and lengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block<'a> {
    pub kind: u32,
    pub little_endian: bool,
    pub body: &'a [u8],
}

/// The first block of `bytes` and its length there; `None` while it is not complete.
///
/// `section` is the byte order of the current section (little endian?), `None` before the first.
pub fn next_block<'a>(
    bytes: &'a [u8],
    section: &mut Option<bool>,
) -> Result<Option<(Block<'a>, usize)>, String> {
    if bytes.len() < 12 {
        return Ok(None);
    }
    // The type of a section reads the same in both orders.
    if u32_at(bytes, 0, true) == SECTION {
        let magic = u32_at(bytes, 8, true);
        *section = match magic {
            MAGIC => Some(true),
            _ if magic == MAGIC.swap_bytes() => Some(false),
            _ => return Err(format!("invalid PCAPNG SHB byte-order magic 0x{magic:08x}")),
        };
    }
    let little_endian = section.ok_or("PCAPNG stream must begin with a Section Header Block")?;
    let kind = u32_at(bytes, 0, little_endian);
    let len = u32_at(bytes, 4, little_endian) as usize;
    if len < 12 || !len.is_multiple_of(4) || len > MAX_BLOCK_BYTES {
        return Err(format!(
            "invalid PCAPNG block length {len} for block type 0x{kind:08x}"
        ));
    }
    if bytes.len() < len {
        return Ok(None);
    }
    let end = u32_at(bytes, len - 4, little_endian) as usize;
    if end != len {
        return Err(format!(
            "PCAPNG block trailing length mismatch ({end} != {len})"
        ));
    }
    let body = &bytes[8..len - 4];
    if kind == SECTION && body.len() < 16 {
        return Err(format!("truncated PCAPNG SHB ({} bytes)", body.len()));
    }
    let block = Block {
        kind,
        little_endian,
        body,
    };
    Ok(Some((block, len)))
}

/// Where packets were captured, and how their times are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub linktype: u16,
    pub snaplen: u32,
    pub name: Option<String>,
    pub tsresol: u8,
    pub tsoffset_s: i64,
}

impl Interface {
    /// From the body of an [`INTERFACE`] block.
    pub fn read(block: &Block) -> Result<Self, String> {
        let (body, le) = (block.body, block.little_endian);
        if body.len() < 8 {
            return Err(format!("truncated PCAPNG IDB ({} bytes)", body.len()));
        }
        let mut found = Self {
            linktype: u16_at(body, 0, le),
            snaplen: u32_at(body, 4, le),
            name: None,
            tsresol: 6,
            tsoffset_s: 0,
        };
        let mut at = 8;
        while at + 4 <= body.len() {
            let (code, len) = (u16_at(body, at, le), u16_at(body, at + 2, le) as usize);
            at += 4;
            let value = body
                .get(at..at + len)
                .ok_or("truncated PCAPNG IDB option")?;
            match code {
                OPTION_END => break,
                IF_NAME => {
                    let name = String::from_utf8_lossy(value);
                    let name = name.trim_end_matches('\0');
                    found.name = (!name.is_empty()).then(|| name.to_string());
                }
                IF_TSRESOL if len >= 1 => found.tsresol = value[0],
                IF_TSOFFSET if len >= 8 => {
                    found.tsoffset_s = i64::from_le_bytes(number(value, 0, le));
                }
                _ => {}
            }
            at += len.next_multiple_of(4);
        }
        Ok(found)
    }

    /// `raw` time of a packet of this interface, in ns.
    pub fn time_ns(&self, raw: u64) -> Result<i128, String> {
        crate::feed::convert_timestamp_ns(raw, self.tsresol, self.tsoffset_s)
    }
}

/// A captured packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedPacket<'a> {
    /// The interface: its position among those of the section.
    pub interface: u32,
    /// In units of the interface; see [`Interface::time_ns`].
    pub raw_time: u64,
    pub original_len: u32,
    pub bytes: &'a [u8],
}

impl<'a> CapturedPacket<'a> {
    /// From the body of a [`PACKET`] block.
    pub fn read(block: &Block<'a>) -> Result<Self, String> {
        let (body, le) = (block.body, block.little_endian);
        if body.len() < 20 {
            return Err(format!("truncated PCAPNG EPB ({} bytes)", body.len()));
        }
        let len = u32_at(body, 12, le) as usize;
        let bytes = body[20..].get(..len).ok_or_else(|| {
            format!(
                "PCAPNG EPB captured length {len} exceeds body length {}",
                body.len() - 20
            )
        })?;
        Ok(Self {
            interface: u32_at(body, 0, le),
            raw_time: (u32_at(body, 4, le) as u64) << 32 | u32_at(body, 8, le) as u64,
            original_len: u32_at(body, 16, le),
            bytes,
        })
    }

    /// The bytes of a [`SIMPLE_PACKET`] block, which has no time and belongs to the first interface.
    pub fn read_simple(block: &Block<'a>, first: &Interface) -> Result<&'a [u8], String> {
        let body = block.body;
        if body.len() < 4 {
            return Err(format!("truncated PCAPNG SPB ({} bytes)", body.len()));
        }
        let original = u32_at(body, 0, block.little_endian) as usize;
        let limit = match first.snaplen {
            0 => original,
            snaplen => original.min(snaplen as usize),
        };
        Ok(&body[4..4 + limit.min(body.len() - 4)])
    }
}

// ---------------------------------------------------------------------------------------------
// Writing (little endian, times in ns)
// ---------------------------------------------------------------------------------------------

fn too_long(what: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, format!("{what} too long"))
}

fn pad(body: &mut Vec<u8>) {
    body.resize(body.len().next_multiple_of(4), 0);
}

pub fn write_block(out: &mut impl Write, kind: u32, body: &[u8]) -> IoResult<()> {
    let len = u32::try_from(body.len())
        .ok()
        .and_then(|n| n.checked_add(12));
    let len = len.ok_or_else(|| too_long("PCAPNG block"))?.to_le_bytes();
    out.write_all(&kind.to_le_bytes())?;
    out.write_all(&len)?;
    out.write_all(body)?;
    out.write_all(&len)
}

fn option(body: &mut Vec<u8>, code: u16, value: &[u8]) -> IoResult<()> {
    let len = u16::try_from(value.len()).map_err(|_| too_long("PCAPNG option"))?;
    body.extend(code.to_le_bytes());
    body.extend(len.to_le_bytes());
    body.extend(value);
    pad(body);
    Ok(())
}

/// Options and the end of them; none at all without any.
fn options(body: &mut Vec<u8>, list: &[(u16, &[u8])]) -> IoResult<()> {
    for (code, value) in list {
        option(body, *code, value)?;
    }
    match list {
        [] => Ok(()),
        _ => option(body, OPTION_END, &[]),
    }
}

pub fn write_section(out: &mut impl Write, comment: Option<&str>) -> IoResult<()> {
    let mut body = Vec::new();
    body.extend(MAGIC.to_le_bytes());
    body.extend(1u16.to_le_bytes());
    body.extend(0u16.to_le_bytes());
    body.extend(u64::MAX.to_le_bytes()); // length not given
    let comment = comment.map(|c| (OPTION_COMMENT, c.as_bytes()));
    options(&mut body, comment.as_slice())?;
    write_block(out, SECTION, &body)
}

/// An interface whose times are in ns. `more` are options beside its name and resolution.
pub fn write_interface(
    out: &mut impl Write,
    (linktype, snaplen): (u16, u32),
    name: &str,
    more: &[(u16, &[u8])],
) -> IoResult<()> {
    let mut body = Vec::new();
    body.extend(linktype.to_le_bytes());
    body.extend(0u16.to_le_bytes());
    body.extend(snaplen.to_le_bytes());
    let mut list = vec![(IF_NAME, name.as_bytes()), (IF_TSRESOL, &[9][..])];
    list.extend(more);
    options(&mut body, &list)?;
    write_block(out, INTERFACE, &body)
}

pub fn write_packet(
    out: &mut impl Write,
    packet: &CapturedPacket,
    list: &[(u16, &[u8])],
) -> IoResult<()> {
    let captured = u32::try_from(packet.bytes.len()).map_err(|_| too_long("packet"))?;
    let mut body = Vec::with_capacity(packet.bytes.len() + 64);
    body.extend(packet.interface.to_le_bytes());
    body.extend(time_bytes(packet.raw_time));
    body.extend(captured.to_le_bytes());
    body.extend(packet.original_len.to_le_bytes());
    body.extend(packet.bytes);
    pad(&mut body);
    options(&mut body, list)?;
    write_block(out, PACKET, &body)
}

fn time_bytes(ns: u64) -> [u8; 8] {
    // The upper half first, each half little endian.
    ns.rotate_left(32).to_le_bytes()
}

/// Change the time of a packet block written by [`write_packet`].
pub fn set_packet_time(block: &mut [u8], ns: u64) {
    block[12..20].copy_from_slice(&time_bytes(ns));
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: CapturedPacket = CapturedPacket {
        interface: 0,
        raw_time: 0x0000_0002_0000_0001,
        original_len: 99,
        bytes: b"hello",
    };

    fn written() -> Vec<u8> {
        let mut out = Vec::new();
        write_section(&mut out, Some("why")).unwrap();
        write_interface(&mut out, (LINKTYPE_ETHERNET, 0), "eth0", &[]).unwrap();
        write_packet(&mut out, &DATA, &[]).unwrap();
        out
    }

    #[test]
    fn what_is_written_is_read() {
        let (out, mut section, mut at) = (written(), None, 0);
        let mut next = || {
            let (block, len) = next_block(&out[at..], &mut section).unwrap().unwrap();
            at += len;
            block
        };
        assert_eq!(next().kind, SECTION);
        let interface = Interface::read(&next()).unwrap();
        assert_eq!(
            (interface.name.as_deref(), interface.tsresol),
            (Some("eth0"), 9)
        );
        let packet = next();
        assert_eq!(CapturedPacket::read(&packet), Ok(DATA));
        assert_eq!(interface.time_ns(DATA.raw_time), Ok(0x0000_0002_0000_0001));
        assert_eq!(at, out.len());

        let mut block = out[out.len() - 40..].to_vec();
        set_packet_time(&mut block, 7);
        let (changed, _) = next_block(&block, &mut Some(true)).unwrap().unwrap();
        assert_eq!(CapturedPacket::read(&changed).unwrap().raw_time, 7);
    }

    #[test]
    fn a_part_of_a_block_is_none_and_damage_is_an_error() {
        let out = written();
        let (_, first) = next_block(&out, &mut None).unwrap().unwrap();
        for part in 0..first {
            assert_eq!(next_block(&out[..part], &mut None), Ok(None), "{part}");
        }
        // Each byte that says how to read the block.
        for (at, said) in [
            (0, "begin with"),
            (4, "length"),
            (8, "magic"),
            (first - 4, "mismatch"),
        ] {
            let mut bad = out.clone();
            bad[at] ^= 1;
            let error = next_block(&bad, &mut None).unwrap_err();
            assert!(error.contains(said), "{at}: {error}");
        }
        // An endless wait for a block of 2 GB.
        let mut bad = out.clone();
        bad[7] = 0x7f;
        assert!(next_block(&bad, &mut None).unwrap_err().contains("length"));
    }
}
